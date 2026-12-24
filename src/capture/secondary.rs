use super::*;
use cpal::traits::HostTrait;
use liverex::{
    audio::{Format, Segment},
    gate::Bank,
};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::sync::atomic::AtomicI64;
const BLOCK: usize = 1024;

struct Sync {
    resampler: SincFixedIn<f32>,
    input: Vec<Vec<f32>>,
    step: f64,
    expected: f64,
    consumed: u64,
    produced: u64,
    rate: f64,
    correction: f64,
}
impl Sync {
    fn new(rate: u32, source: u32, n: usize) -> Result<Self> {
        let step = rate as f64 / source as f64;
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: 0.94,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };
        let resampler = SincFixedIn::<f32>::new(step, 1.01, params, BLOCK, n)?;
        Ok(Self {
            resampler,
            input: vec![vec![0.; BLOCK]; n],
            step,
            expected: 0.,
            consumed: 0,
            produced: 0,
            rate: rate as f64,
            correction: 0.,
        })
    }

    fn convert(&mut self, raw: &[f32], shift: f64, last: bool) -> Result<Vec<f32>> {
        let n = self.input.len();
        let frames = raw.len() / n;
        for (i, c) in self.input.iter_mut().enumerate() {
            c.fill(0.);
            for (dest, sample) in c.iter_mut().zip(raw.iter().skip(i).step_by(n)) {
                *dest = *sample;
            }
        }
        let error = self.consumed as f64 * self.step + shift - self.expected;
        let dt = frames as f64 * self.step / self.rate;
        self.correction = (self.correction + error * dt / self.rate * 0.05).clamp(-0.002, 0.002);
        let adjustment = (self.correction + error / self.rate * 0.5).clamp(-0.003, 0.003);
        let ratio = self.step * (1. + adjustment);
        self.resampler.set_resample_ratio(ratio, true)?;
        self.expected += frames as f64 * ratio;
        self.consumed += frames as u64;
        let mut out = Vec::new();
        loop {
            let block = self.resampler.process(&self.input, None)?;
            for i in 0..block[0].len() {
                if last && self.produced >= self.expected.round() as u64 {
                    break;
                }
                for channel in &block {
                    out.push(channel[i]);
                }
                self.produced += 1;
            }
            if !last || self.produced >= self.expected.round() as u64 {
                break;
            }
            for c in &mut self.input {
                c.fill(0.);
            }
        }
        Ok(out)
    }
}

struct Link {
    name: String,
    stream: Stream,
    reader: Consumer<f32>,
    fault: Arc<AtomicU8>,
    origin: Arc<AtomicI64>,
    sync: Sync,
    last: Instant,
    file: Option<(i64, Segment)>,
    offset: Option<f64>,
    trim: usize,
    written: u64,
}
pub struct Secondary {
    id: String,
    base: usize,
    format: Format,
    link: Option<Link>,
    retry: Instant,
    gates: Bank,
    meter: Meter,
}

impl Secondary {
    pub fn new(id: String, base: usize, format: Format) -> Self {
        let mut meter = Meter::new(format.channels as usize);
        meter.offset = base;
        Self {
            id,
            base,
            format,
            link: None,
            retry: Instant::now(),
            gates: Bank::new(format),
            meter,
        }
    }

    fn connect(&self, epoch: Instant) -> Result<Link> {
        let device = cpal::default_host()
            .device_by_id(&self.id.parse()?)
            .ok_or_else(|| anyhow::anyhow!("Input offline"))?;
        let config = device.default_input_config()?;
        ensure!(
            config.channels() == self.format.channels,
            "Input channel count changed"
        );
        let channels = config.channels() as usize;
        let (queue, reader) = RingBuffer::new(
            (config.sample_rate() as usize * 5).min(64 * 1024 * 1024 / channels) * channels,
        );
        let fault = Arc::new(AtomicU8::new(0));
        let origin = Arc::new(AtomicI64::new(0));
        let input = Input {
            queue,
            channels,
            clock: Arc::default(),
            fault: fault.clone(),
            origin: origin.clone(),
            epoch,
        };
        let stream = input.build(&device, &config)?;
        let sync = Sync::new(self.format.rate, config.sample_rate(), channels)?;
        stream.play()?;
        Ok(Link {
            name: device
                .description()
                .map(|d| d.name().to_owned())
                .unwrap_or_default(),
            stream,
            reader,
            fault,
            origin,
            sync,
            last: Instant::now(),
            file: None,
            offset: None,
            trim: 0,
            written: 0,
        })
    }

    pub fn change_precision(&mut self, project: &Project, bits: u8) -> Result<()> {
        if self.format.bits != bits {
            if let Some(link) = &mut self.link
                && let Some((id, mut file)) = link.file.take()
            {
                self.gates.write(&mut file, &[], true)?;
                let frames = file.finish()?;
                project.close_input(id, frames)?;
                link.written += frames;
            }
            self.format.bits = bits;
        }
        Ok(())
    }

    pub fn configure(&mut self, data: &str) -> Result<()> {
        if let Some((_, file)) = self.link.as_mut().and_then(|l| l.file.as_mut()) {
            self.gates.write(file, &[], true)?;
        }
        self.gates.configure_at(data, self.base)
    }

    pub fn poll(
        &mut self,
        project: &mut Project,
        epoch: Instant,
        master: i64,
        start: u64,
        stop: bool,
    ) -> Result<()> {
        if self.link.is_none() && !stop && Instant::now() >= self.retry {
            self.retry = Instant::now() + Duration::from_secs(2);
            self.link = self.connect(epoch).ok();
            report!("SOURCE {} {}", self.base, self.link.is_some());
        }
        let Some(link) = &mut self.link else {
            return Ok(());
        };
        let n = self.format.channels as usize;
        let lost = link.fault.load(Relaxed) != 0 || link.last.elapsed() >= TIMEOUT;
        let close = stop || lost;
        if close {
            let _ = link.stream.pause();
        }
        while link.reader.slots() >= BLOCK * n || close {
            let count = (link.reader.slots() / n).min(BLOCK);
            if count == 0 && link.offset.is_none() {
                break;
            }
            let last = close && link.reader.slots() <= BLOCK * n;
            let mut raw = vec![0.; count * n];
            link.reader.pop_entire_slice(&mut raw)?;
            link.last = Instant::now();
            let shift = (link.origin.load(Relaxed) - master) as f64 * self.format.rate as f64 / 1e9;
            let initial = *link.offset.get_or_insert_with(|| {
                link.trim = (-shift).max(0.).round() as usize;
                shift
            });
            let data = link.sync.convert(&raw, shift - initial, last)?;
            let skip = link.trim.min(data.len() / n);
            link.trim -= skip;
            let data = &data[skip * n..];
            if !data.is_empty() {
                if link.file.is_none() {
                    link.file = Some(project.add_input(
                        &link.name,
                        &self.id,
                        self.format,
                        start + initial.max(0.).round() as u64 + link.written,
                    )?);
                }
                let (_, file) = link.file.as_mut().unwrap();
                self.meter.update(data, project.frame());
                self.gates.write(file, data, false)?;
            }
            if last {
                break;
            }
        }
        if close {
            if let Some((id, mut file)) = link.file.take() {
                self.gates.write(&mut file, &[], true)?;
                project.close_input(id, file.finish()?)?;
            }
            self.link = None;
            report!("SOURCE {} false", self.base);
        }
        Ok(())
    }
}

#[test]
fn drift_in_both_directions() -> Result<()> {
    for ppm in [-150., 150.] {
        let mut sync = Sync::new(48000, 48000, 2)?;
        let block = vec![0.1; BLOCK * 2];
        for i in 0..1000 {
            let drift = i as f64 * BLOCK as f64 * ppm / 1e6;
            let out = sync.convert(&block, drift, i == 999)?;
            assert!(out.as_chunks::<2>().0.iter().all(|s| s[0] == s[1]));
        }
        assert!((sync.produced as f64 - 1000. * BLOCK as f64 * (1. + ppm / 1e6)).abs() < 4.);
    }
    Ok(())
}
