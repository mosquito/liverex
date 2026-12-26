use anyhow::{Context, Result, ensure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use serde_json::Value;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};

pub fn list() -> Result<()> {
    for d in cpal::default_host().output_devices()? {
        if let (Ok(id), Ok(name), Ok(config)) = (d.id(), d.description(), d.default_output_config())
            && matches!(
                config.sample_format(),
                SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I24 | SampleFormat::I32
            )
        {
            report!(
                "{}",
                serde_json::json!({"id":id.to_string(),"name":name.name(),"count":config.channels(),"rate":config.sample_rate()})
            );
        }
    }
    Ok(())
}

const KEYS: [&str; 3] = ["accent", "beat", "sub"];
/// The recorded clicks, in the order of `KEYS`.
const CLICKS: [&[u8]; 3] = [
    include_bytes!("../samples/accent.wav"),
    include_bytes!("../samples/beat.wav"),
    include_bytes!("../samples/sub.wav"),
];
// A checkout without Git LFS has text pointers in place of the sound.
const _: () = {
    let mut i = 0;
    while i < CLICKS.len() {
        assert!(
            matches!(CLICKS[i], [b'R', b'I', b'F', b'F', ..]),
            "samples/*.wav are not audio: run `git lfs pull`"
        );
        i += 1;
    }
};

#[derive(Default)]
pub struct Samples {
    pub failed: Arc<AtomicBool>,
    mix: Arc<Mutex<Mix>>,
    rate: u32,
    clips: Arc<Vec<Vec<f32>>>,
}

fn resample(mut input: Vec<f32>, from: u32, to: u32) -> Result<Vec<f32>> {
    if from == to {
        return Ok(input);
    }
    let ratio = to as f64 / from as f64;
    let len = (input.len() as f64 * ratio).round() as usize;
    let params = SincInterpolationParameters {
        sinc_len: 128,
        f_cutoff: 0.94,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };
    let mut converter = SincFixedIn::<f32>::new(ratio, 1., params, 1024, 1)?;
    // SincFixedIn returns a short first block. Append zeros to flush the tail.
    input.resize((input.len() + 128).div_ceil(1024) * 1024, 0.);
    let mut output = Vec::with_capacity(len + converter.output_frames_max());
    for block in input.as_chunks::<1024>().0 {
        output.extend_from_slice(&converter.process(&[block.as_slice()], None)?[0]);
    }
    // The first output point is one output interval after the preceding input frame.
    let offset = (ratio.round() as usize).saturating_sub(1);
    ensure!(output.len() >= len + offset, "Incomplete click");
    output.drain(..offset);
    output.truncate(len);
    Ok(output)
}

#[derive(Default)]
struct Mix {
    bpm: f64,
    origin: f64,
    gains: [f32; 3],
    pattern: Vec<usize>,
}

impl Samples {
    pub fn update(&self, v: &Value, elapsed: f64) -> Result<()> {
        let bpm = v["bpm"].as_f64().context("Missing tempo")?;
        ensure!((40.0..=240.0).contains(&bpm), "Invalid tempo");
        let m = &v["metro"];
        let beats = m["signature"]
            .as_str()
            .and_then(|s| s.split_once('/'))
            .context("Missing meter")?
            .0
            .parse::<usize>()?;
        let division = m["division"].as_u64().context("Missing division")? as usize;
        ensure!(
            (1..=32).contains(&beats) && (1..=4).contains(&division),
            "Invalid meter"
        );
        let gains = KEYS.map(|key| {
            10f32.powf(
                (m["level"].as_f64().unwrap_or(-60.)
                    + m[format!("{key}Level")].as_f64().unwrap_or(-60.)) as f32
                    / 20.,
            )
        });
        let pattern: Vec<usize> = (0..beats * division)
            .map(|i| {
                if i % division != 0 {
                    2
                } else if m["accents"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|b| b == (i / division)))
                {
                    0
                } else {
                    1
                }
            })
            .collect();

        let mut mix = self.mix.lock().unwrap();
        let origin = retime(mix.origin, elapsed, mix.bpm, bpm);
        *mix = Mix {
            gains,
            pattern,
            origin,
            bpm,
        };
        Ok(())
    }

    fn load(&mut self, rate: u32) -> Result<Arc<Vec<Vec<f32>>>> {
        if self.rate != rate {
            let mut clips = Vec::new();
            for click in CLICKS {
                let mut wav = hound::WavReader::new(click)?;
                let spec = wav.spec();
                ensure!(
                    spec.channels == 1
                        && (8000..=768000).contains(&spec.sample_rate)
                        && spec.bits_per_sample == 16
                        && (1..=spec.sample_rate * 5).contains(&wav.duration()),
                    "Use a mono PCM16 click of up to five seconds"
                );
                let input = wav
                    .samples::<i16>()
                    .map(|x| x.map(|s| s as f32 / 32768.))
                    .collect::<Result<Vec<_>, _>>()?;
                let clip = resample(input, spec.sample_rate, rate)?;
                ensure!(!clip.is_empty(), "Empty click");
                clips.push(clip);
            }
            self.clips = Arc::new(clips);
            self.rate = rate;
        }
        Ok(self.clips.clone())
    }
}

pub fn start(
    cache: &mut Samples,
    data: &str,
    capture: Option<(Arc<AtomicU64>, u32, u64)>,
) -> Result<Option<cpal::Stream>> {
    let v: Value = serde_json::from_str(data)?;
    if v["click"] != true || v["device"].is_null() {
        return Ok(None);
    }
    let d = cpal::default_host()
        .device_by_id(&v["device"].as_str().context("Missing output")?.parse()?)
        .context("Output unavailable")?;
    let cfg = d.default_output_config()?;
    let rate = cfg.sample_rate();
    let n = cfg.channels() as usize;
    let m = &v["metro"];
    let first = m["first"].as_u64().context("Invalid output")? as usize;
    let width = if m["pair"] == true { 2 } else { 1 };
    ensure!(first > 0 && first + width <= n + 1, "Invalid output");
    let samples = cache.load(rate)?;
    let (beats, unit) = m["signature"]
        .as_str()
        .and_then(|s| s.split_once('/'))
        .context("Missing meter")?;
    let beats = beats.parse::<usize>()?;
    let unit = unit.parse::<u32>()?;
    ensure!(unit.is_power_of_two() && unit <= 32, "Invalid beat unit");
    let division = m["division"].as_u64().context("Missing division")? as usize;
    let bpm = v["bpm"].as_f64().context("Missing tempo")?;
    ensure!(
        (1..=32).contains(&beats) && (1..=4).contains(&division) && (40.0..=240.0).contains(&bpm),
        "Invalid tempo"
    );
    let period = step_frames(rate, bpm, unit, division);
    cache.mix = Arc::default();
    cache.update(&v, 0.)?;
    let mix = cache.mix.clone();
    let initial = mix.lock().unwrap();
    let mut player = Player {
        origin: 0.,
        period,
        pattern: initial.pattern.clone(),
        pending: vec![0.; samples.iter().map(Vec::len).max().unwrap()],
        samples,
        gains: initial.gains,
        cursor: 0,
        pos: 0,
        step: 0,
        route: first - 1..first - 1 + width,
    };
    drop(initial);
    let idle = capture.is_none();
    let failed = cache.failed.clone();
    failed.store(false, Relaxed);
    macro_rules! output {
        ($sample:ty) => {
            d.build_output_stream(
                {
                    let mut c = cfg.config();
                    if let n @ 1.. = crate::capture::period() {
                        c.buffer_size = cpal::BufferSize::Fixed(n);
                    }
                    c
                },
                move |out: &mut [$sample], _| {
                    if let Ok(current) = mix.try_lock() {
                        player.period = step_frames(rate, current.bpm, unit, division);
                        player.origin = current.origin * rate as f64;
                        player.gains = current.gains;
                        player.pattern.copy_from_slice(&current.pattern);
                    }
                    let target = if let Some((clock, clock_rate, origin)) = &capture {
                        let frames = clock.load(Relaxed).saturating_sub(*origin);
                        (frames as f64 * rate as f64 / *clock_rate as f64).round() as usize
                    } else {
                        player.pos
                    };
                    player.render(out, n, target, rate);
                },
                move |e| {
                    crate::output::note(format!("Click output failed: {e}"));
                    if idle {
                        failed.store(true, Relaxed);
                    } else {
                        crate::output::event("CLICK_ERROR");
                    }
                },
                None,
            )?
        };
    }
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => output!(f32),
        SampleFormat::I16 => output!(i16),
        SampleFormat::I24 => output!(cpal::I24),
        SampleFormat::I32 => output!(i32),
        _ => anyhow::bail!("Unsupported click output format"),
    };
    stream.play()?;
    Ok(Some(stream))
}

// Keep the number of elapsed beats, including the fraction of the current beat.
pub fn retime(origin: f64, now: f64, old: f64, new: f64) -> f64 {
    if old == new {
        origin
    } else {
        now - (now - origin) * old / new
    }
}

struct Player {
    origin: f64,
    period: f64,
    pattern: Vec<usize>,
    samples: Arc<Vec<Vec<f32>>>,
    gains: [f32; 3],
    pending: Vec<f32>,
    cursor: usize,
    pos: usize,
    step: usize,
    route: std::ops::Range<usize>,
}

impl Player {
    fn render<T: SizedSample + FromSample<f32>>(
        &mut self,
        out: &mut [T],
        channels: usize,
        target: usize,
        rate: u32,
    ) {
        if self.pos.abs_diff(target) > rate as usize / 10 {
            self.pos = target;
            self.step = ((target as f64 - self.origin) / self.period).ceil() as usize;
            self.pending.fill(0.);
        } else if target > self.pos {
            self.pos += 1;
        } else if self.pos > target {
            self.pos -= 1;
        }
        out.fill(T::EQUILIBRIUM);
        for frame in out.chunks_exact_mut(channels) {
            if self.pos >= (self.origin + self.step as f64 * self.period).round() as usize {
                // Mix the full click with the tails of previous clicks.
                let voice = self.pattern[self.step % self.pattern.len()];
                let sample = &self.samples[voice];
                let (head, tail) = self.pending.split_at_mut(self.cursor);
                for (dst, value) in tail.iter_mut().chain(head).zip(sample) {
                    *dst += value * self.gains[voice];
                }
                self.step += 1;
            }
            let value = std::mem::take(&mut self.pending[self.cursor]);
            frame[self.route.clone()].fill(T::from_sample(value.clamp(-1., 1. - f32::EPSILON)));
            self.cursor = (self.cursor + 1) % self.pending.len();
            self.pos += 1;
        }
    }
}

fn step_frames(rate: u32, bpm: f64, unit: u32, division: usize) -> f64 {
    rate as f64 * 60. / bpm * 4. / unit as f64 / division as f64
}

#[test]
fn tempo_change_keeps_the_next_click_and_accent() {
    // At 120 BPM, frame 750 is halfway through the second beat at 1 kHz.
    let mut player = Player {
        origin: retime(0., 750., 120., 60.),
        period: step_frames(1000, 60., 4, 1),
        pattern: vec![0, 1, 1],
        samples: Arc::new(vec![vec![0.75], vec![0.25]]),
        gains: [1.; 3],
        pending: vec![0.],
        cursor: 0,
        pos: 750,
        step: 2,
        route: 0..1,
    };
    let mut out = [0f32; 1501];
    player.render(&mut out, 1, 750, 1000);
    assert_eq!(out.iter().filter(|x| **x != 0.).count(), 2);
    assert_eq!(out[500], 0.25);
    assert_eq!(out[1500], 0.75);
    assert_eq!(retime(player.origin, 2250., 60., 120.), 750.);
}

#[test]
fn quarter_note_tempo_matches_the_export_clock() {
    assert_eq!(step_frames(48000, 120., 4, 1), 24000.);
    assert_eq!(step_frames(48000, 120., 16, 2), 3000.);
}

#[test]
fn the_built_in_clicks_decode_at_every_rate() -> Result<()> {
    let mut samples = Samples::default();
    for rate in [44100, 48000, 96000] {
        let clips = samples.load(rate)?;
        assert_eq!(clips.len(), KEYS.len());
        for (key, clip) in KEYS.iter().zip(clips.iter()) {
            let peak = clip.iter().fold(0f32, |m, s| m.max(s.abs()));
            assert!(peak > 0.05, "{key} is silent at {rate}: {peak}");
            assert_eq!(clip.len(), (14440. * rate as f64 / 48000.).round() as usize);
        }
        // Three different sounds, and the second load comes from the cache.
        assert!(clips[0] != clips[1] && clips[1] != clips[2] && clips[0] != clips[2]);
        assert!(Arc::ptr_eq(&clips, &samples.load(rate)?));
    }
    Ok(())
}

#[test]
fn keep_click_position_and_duration() -> Result<()> {
    for rate in [44100, 48000, 88200, 96000, 192000] {
        let mut input = vec![0.; 14440];
        input[4800] = 1.;
        let result = resample(input, 48000, rate)?;
        assert_eq!(
            result.len(),
            (14440. * rate as f64 / 48000.).round() as usize
        );
        let peak = result
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert!(
            peak.abs_diff(rate as usize / 10) <= 1,
            "{rate} Hz, peak at {peak}"
        );
    }
    Ok(())
}

#[test]
fn route_complete_clicks_to_the_selected_channels() {
    let mut player = Player {
        samples: Arc::new(vec![vec![0.5, 0.25], vec![0.125]]),
        gains: [1., 1., 1.],
        pending: vec![0.; 2],
        cursor: 0,
        origin: 0.,
        period: 1.,
        pattern: vec![0, 1],
        step: 0,
        pos: 0,
        route: 16..18,
    };
    let mut out = [1i32; 36];
    player.render(&mut out, 18, 0, 48000);
    assert_eq!(&out[16..18], &[1 << 30; 2]);
    assert_eq!(&out[34..36], &[3 << 28; 2]);
    assert!(out[..16].iter().chain(&out[18..34]).all(|x| *x == 0));
    player.route = 17..18;
    player.render(&mut out, 18, 2, 48000);
    assert_eq!(&out[16..18], &[0, 1 << 30]);
}
