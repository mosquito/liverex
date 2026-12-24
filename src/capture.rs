mod secondary;
use anyhow::{Result, bail, ensure};
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, SupportedStreamConfig,
    traits::{DeviceTrait, StreamTrait},
};
use liverex::project::Project;
use rtrb::{Consumer, Producer, RingBuffer};
use std::io::Write;
use std::sync::atomic::AtomicI64;
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const LOST: u8 = 1;
const FULL: u8 = 2;
const CONTROL: u8 = 3;
const DISK: u8 = 4;
const TIMEOUT: Duration = Duration::from_secs(5);

struct Input {
    queue: Producer<f32>,
    channels: usize,
    fault: Arc<AtomicU8>,
    clock: Arc<AtomicU64>,
    origin: Arc<AtomicI64>,
    epoch: Instant,
}

impl Input {
    fn push<T: SizedSample>(&mut self, data: &[T])
    where
        f32: FromSample<T>,
    {
        if self.fault.load(Relaxed) != 0 {
            return;
        }
        if !data.len().is_multiple_of(self.channels) {
            self.fault.store(LOST, Relaxed);
            return;
        }
        match self.queue.write_chunk_uninit(data.len()) {
            Ok(chunk) => {
                self.clock
                    .fetch_add((data.len() / self.channels) as u64, Relaxed);
                chunk.fill_from_iter(data.iter().map(|s| s.to_sample::<f32>()));
            }
            Err(_) => self.fault.store(FULL, Relaxed),
        }
    }

    fn build(self, device: &Device, config: &SupportedStreamConfig) -> Result<Stream> {
        match config.sample_format() {
            SampleFormat::F32 => self.stream::<f32>(device, config),
            SampleFormat::I16 => self.stream::<i16>(device, config),
            SampleFormat::I24 => self.stream::<cpal::I24>(device, config),
            SampleFormat::I32 => self.stream::<i32>(device, config),
            other => bail!("Unsupported input format {other}"),
        }
    }
    fn stream<T: SizedSample>(
        mut self,
        device: &Device,
        config: &SupportedStreamConfig,
    ) -> Result<Stream>
    where
        f32: FromSample<T>,
    {
        let fault = self.fault.clone();
        let rate = config.sample_rate() as i64;
        Ok(device.build_input_stream(
            config.config(),
            move |data: &[T], info| {
                let ts = info.timestamp();
                let elapsed = self.epoch.elapsed().as_nanos() as i64
                    - ts.callback.duration_since(ts.capture).as_nanos() as i64;
                let frames = self.clock.load(Relaxed);
                let origin = elapsed - (frames as i128 * 1_000_000_000 / rate as i128) as i64;
                let old = self.origin.load(Relaxed);
                self.origin.store(
                    if frames == 0 {
                        origin
                    } else {
                        old + (origin - old) / 32
                    },
                    Relaxed,
                );
                self.push(data);
            },
            move |_| fault.store(LOST, Relaxed),
            None,
        )?)
    }
}

struct Meter {
    peaks: Vec<f32>,
    offset: usize,
    last: Instant,
    tx: mpsc::SyncSender<(usize, u64, Vec<u8>)>,
}

impl Meter {
    fn new(channels: usize) -> Self {
        let (tx, rx) = mpsc::sync_channel::<(usize, u64, Vec<u8>)>(1);
        thread::spawn(move || {
            for (offset, frame, levels) in rx {
                if offset == 0 {
                    report!("LEVEL {frame} {}", serde_json::json!(levels));
                } else {
                    report!("AUX {offset} {}", serde_json::json!(levels));
                }
            }
        });
        Self {
            peaks: vec![0.; channels],
            offset: 0,
            last: Instant::now(),
            tx,
        }
    }

    fn update(&mut self, data: &[f32], position: u64) {
        for frame in data.chunks_exact(self.peaks.len()) {
            for (peak, sample) in self.peaks.iter_mut().zip(frame) {
                *peak = peak.max(sample.abs());
            }
        }
        if self.last.elapsed() >= Duration::from_millis(33) {
            let levels = self
                .peaks
                .iter()
                .map(|&peak| {
                    if peak == 0. {
                        0
                    } else {
                        1 + ((100. + 20. * peak.log10()).clamp(0., 100.) * 2.54).round() as u8
                    }
                })
                .collect();
            // Discard a late meter update. Keep all audio frames.
            let _ = self.tx.try_send((self.offset, position, levels));
            self.peaks.fill(0.);
            self.last = Instant::now();
        }
    }
}

fn drain(
    queue: &mut Consumer<f32>,
    project: &mut Project,
    mut meter: Option<&mut Meter>,
) -> Result<bool> {
    let n = queue.slots();
    if n == 0 {
        return Ok(false);
    }
    let block = queue.read_chunk(n)?;
    let (head, tail) = block.as_slices();
    for samples in [head, tail] {
        project.write(samples)?;
        if let Some(ref mut meter) = meter {
            meter.update(samples, project.frame());
        }
    }
    block.commit_all();
    Ok(true)
}

fn finish(mut queue: Consumer<f32>, mut project: Project, fault: u8) -> Result<()> {
    drain(&mut queue, &mut project, None)?;
    let reason = match fault {
        0 => None,
        DISK => Some("Low disk space"),
        FULL => Some("Input queue full"),
        CONTROL => Some("Cannot read commands"),
        _ => Some("Input lost"),
    };
    let frames = project.frame();
    project.finish(reason)?;
    report!("Project frames: {frames}");
    if let Some(error) = reason {
        bail!(error);
    }
    Ok(())
}

fn initial_layout(saved: Option<String>, count: usize) -> Result<String> {
    let template: serde_json::Value = serde_json::from_str(include_str!("channel.json"))?;
    let mut channels: Vec<serde_json::Value> =
        serde_json::from_str(saved.as_deref().unwrap_or("[]"))?;
    ensure!(channels.len() <= count, "Missing saved input");
    channels.resize(count, template);
    for channel in &mut channels {
        if channel["dynamics"]["enabled"] == false {
            channel["gate"] = (-100).into();
            channel["dynamics"]["enabled"] = true.into();
        }
    }
    Ok(serde_json::to_string(&channels)?)
}

type Sources = Vec<(String, u16)>;
type Selection = (
    u8,
    Sources,
    Vec<String>,
    Vec<String>,
    Vec<serde_json::Value>,
);
fn add_inputs(
    others: &mut Vec<Option<secondary::Secondary>>,
    sources: &Sources,
    inactive: &[String],
    format: liverex::audio::Format,
    layout: &str,
) -> Result<()> {
    let mut offset = usize::from(format.channels);
    others.resize_with(sources.len(), || None);
    for (i, (id, count)) in sources.iter().enumerate() {
        if others[i].is_none() && !inactive.contains(id) {
            let config = liverex::audio::Format {
                channels: *count,
                ..format
            };
            config.validate()?;
            let mut aux = secondary::Secondary::new(id.clone(), offset, config);
            aux.configure(layout)?;
            others[i] = Some(aux);
        }
        offset += usize::from(*count);
    }
    Ok(())
}

pub fn run(
    device: Device,
    config: SupportedStreamConfig,
    new_project: bool,
    open: impl FnOnce() -> Result<Project>,
) -> Result<()> {
    let channels = usize::from(config.channels());
    // Limit the five-second queue to 256 MiB. Keep complete frames at the wrap point.
    let frames = (config.sample_rate() as usize * 5).min(64 * 1024 * 1024 / channels);
    let (queue, mut reader) = RingBuffer::new(frames * channels);
    let fault = Arc::new(AtomicU8::new(0));
    let clock = Arc::new(AtomicU64::new(0));
    let epoch = Instant::now();
    let origin = Arc::new(AtomicI64::new(0));
    let input = Input {
        epoch,
        origin: origin.clone(),
        clock: clock.clone(),
        queue,
        channels,
        fault: fault.clone(),
    };
    let stream = input.build(&device, &config)?;
    let ids: Vec<String> =
        serde_json::from_str(&std::env::var("LIVEREX_MIDI").unwrap_or_else(|_| "[]".into()))?;
    let mut midi = crate::midi::Inputs::start(ids.clone(), clock.clone());
    let mut output = None;
    let mut click_start = 0;
    let mut clicks = crate::click::Samples::default();
    stream.play()?;
    let mut last = Instant::now();
    while reader.is_empty() {
        ensure!(
            last.elapsed() < TIMEOUT && fault.load(Relaxed) == 0,
            "No input frames"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let mut project = open()?;
    if std::env::var_os("LIVEREX_MIDI").is_some() {
        project.event("midi.ports", &serde_json::to_string(&ids)?)?;
    }
    if let Ok(data) = std::env::var("LIVEREX_METRO") {
        let _: serde_json::Value = serde_json::from_str(&data)?;
        project.event("metro", &data)?;
    }
    if new_project && let Ok(data) = std::env::var("LIVEREX_TEMPLATE") {
        project.event("template", &data)?;
    }
    let start_frame = project.frame();
    let mut sources: Vec<(String, u16)> =
        serde_json::from_str(&std::env::var("LIVEREX_INPUTS").unwrap_or_else(|_| "[]".into()))?;
    let inactive: Vec<String> =
        serde_json::from_str(&std::env::var("LIVEREX_INACTIVE").unwrap_or_else(|_| "[]".into()))?;
    let mut format = liverex::project::settings(project.path())?.format;
    let count = channels + sources.iter().map(|(_, n)| usize::from(*n)).sum::<usize>();
    let saved = project
        .layout()?
        .or_else(|| std::env::var("LIVEREX_LAYOUT").ok());
    let layout = initial_layout(saved, count)?;
    project.event("inputs", &serde_json::to_string(&sources)?)?;
    project.event("inactive", &serde_json::to_string(&inactive)?)?;
    project.event("capture.start", &format.bits.to_string())?;
    project.event("gates.set", &layout)?;
    let mut others = Vec::new();
    add_inputs(&mut others, &sources, &inactive, format, &layout)?;
    let mut recording = new_project;
    if recording {
        project.rec()?;
    }
    let mut meter = std::env::var_os("LIVEREX_METERS").map(|_| Meter::new(channels));
    if meter.is_some() {
        report!(
            "READY {}",
            project.path().file_name().unwrap().to_string_lossy()
        );
    } else {
        report!(
            "Project: {}\nCommands: rec, stop, finish",
            project.path().display()
        );
    }
    let (tx, rx) = mpsc::sync_channel(16);
    thread::spawn(move || {
        for line in io::stdin().lines() {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let reserve = (frames as u64 * channels as u64 * 5 + 64 * 1024 * 1024).max(256 * 1024 * 1024);
    let mut checked = Instant::now();
    while fault.load(Relaxed) == 0 {
        let cmd = rx.try_recv();
        if drain(&mut reader, &mut project, meter.as_mut())? {
            last = Instant::now();
        } else if last.elapsed() >= TIMEOUT {
            fault.store(LOST, Relaxed);
            break;
        }
        if checked.elapsed() >= Duration::from_secs(1) {
            let space = project.checkpoint()?;
            if space < reserve {
                fault.store(DISK, Relaxed);
                break;
            }
            if space < 5_000_000_000 {
                eprintln!("Low disk space");
            }
            checked = Instant::now();
        }
        for aux in others.iter_mut().flatten() {
            aux.poll(
                &mut project,
                epoch,
                origin.load(Relaxed),
                start_frame,
                false,
            )?;
        }
        midi.flush(&mut project, false)?;
        match cmd {
            Ok(Err(_)) => {
                fault.store(CONTROL, Relaxed);
                break;
            }
            Ok(Ok(line)) if meter.is_some() && line.starts_with("CONFIG ") => {
                let (bits, next, inactive, ports, layout): Selection =
                    serde_json::from_str(&line[7..])?;
                ensure!(next.starts_with(&sources), "Input slots changed");
                ensure!(
                    layout.len()
                        == channels + next.iter().map(|(_, n)| usize::from(*n)).sum::<usize>(),
                    "Invalid layout size"
                );
                let layout = serde_json::to_string(&layout)?;
                for (i, aux) in others.iter_mut().enumerate() {
                    if inactive.contains(&sources[i].0)
                        && let Some(mut input) = aux.take()
                    {
                        input.poll(&mut project, epoch, origin.load(Relaxed), start_frame, true)?;
                    }
                }
                if format.bits != bits {
                    for aux in others.iter_mut().flatten() {
                        aux.change_precision(&project, bits)?;
                    }
                    project.change_precision(bits)?;
                    format.bits = bits;
                }
                if sources != next {
                    project.event("inputs", &serde_json::to_string(&next)?)?;
                    project.event("layout", &layout)?;
                    sources = next;
                }
                add_inputs(&mut others, &sources, &inactive, format, &layout)?;
                project.event("inactive", &serde_json::to_string(&inactive)?)?;
                project.event("midi.ports", &serde_json::to_string(&ports)?)?;
                midi.select(ports);
                report!("CONFIG {}", project.frame());
            }
            Ok(Ok(line)) if meter.is_some() && line.starts_with("EVENT ") => {
                if let Some((kind, data)) = line[6..].split_once(' ') {
                    if matches!(kind, "metro.mix" | "preview.mix") {
                        let elapsed =
                            (project.frame() - click_start) as f64 / config.sample_rate() as f64;
                        clicks.update(&serde_json::from_str(data)?, elapsed)?;
                    } else if matches!(kind, "metro" | "preview") {
                        drop(output.take());
                        click_start = project.frame();
                        match crate::click::start(
                            &mut clicks,
                            data,
                            Some((
                                clock.clone(),
                                config.sample_rate(),
                                click_start - start_frame,
                            )),
                        ) {
                            Ok(stream) => output = stream,
                            Err(e) => {
                                eprintln!("{e}");
                                report!("CLICK_ERROR");
                            }
                        }
                    }
                    if matches!(kind, "channel.set" | "gates.set") {
                        for aux in others.iter_mut().flatten() {
                            aux.configure(data)?;
                        }
                    }
                    if !matches!(kind, "preview" | "preview.mix") {
                        project.event(if kind == "metro.mix" { "metro" } else { kind }, data)?;
                    }
                    report!("EVENT {}", project.frame());
                }
            }
            Ok(Ok(line)) => match line.trim().to_ascii_lowercase().as_str() {
                "rec" if !recording => {
                    project.rec()?;
                    recording = true;
                    report!("REC {}", project.frame());
                }
                "stop" if recording => {
                    project.stop()?;
                    recording = false;
                    report!("STOP {}", project.frame());
                }
                "finish" => break,
                _ => {
                    let _ = writeln!(
                        io::stderr(),
                        "Use {} or finish",
                        if recording { "stop" } else { "rec" }
                    );
                }
            },
            Err(mpsc::TryRecvError::Disconnected) => break,
            Err(mpsc::TryRecvError::Empty) => thread::sleep(Duration::from_millis(2)),
        }
    }
    drop(stream);
    for aux in others.iter_mut().flatten() {
        aux.poll(&mut project, epoch, origin.load(Relaxed), start_frame, true)?;
    }
    midi.flush(&mut project, true)?;
    finish(reader, project, fault.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use liverex::{audio::Format, project::Settings};
    use rusqlite::Connection;
    use wavpack::WavpackReader;

    #[test]
    fn migrate_disabled_gates_and_preserve_thresholds() -> Result<()> {
        let saved = r#"[{"gate":-54,"dynamics":{"enabled":false}},{"gate":-40,"dynamics":{"enabled":true}}]"#;
        let layout: serde_json::Value =
            serde_json::from_str(&initial_layout(Some(saved.into()), 3)?)?;
        for (i, db) in [-100, -40, -100].into_iter().enumerate() {
            assert_eq!(layout[i]["gate"], db);
            assert_eq!(layout[i]["dynamics"]["enabled"], true);
        }
        Ok(())
    }

    #[test]
    fn drain_wrapped_frames_and_close_take_on_exit() -> Result<()> {
        for failure in [0, FULL, LOST] {
            let root = tempfile::tempdir()?;
            let mut project = Project::create(
                root.path(),
                &Settings {
                    device: "test".into(),
                    format: Format {
                        channels: 2,
                        rate: 48000,
                        bits: 32,
                    },
                },
            )?;
            let path = project.path().to_owned();
            let (queue, mut reader) = RingBuffer::new(6);
            let mut input = Input {
                queue,
                channels: 2,
                fault: Arc::default(),
                clock: Arc::default(),
                epoch: Instant::now(),
                origin: Arc::default(),
            };
            input.push(&[1i16, 2, 3, 4]);
            assert!(drain(&mut reader, &mut project, None)?);
            assert_eq!(project.frame(), 2);
            project.rec()?;
            input.push(&[5i16, 6, 7, 8]);
            match failure {
                FULL => input.push(&[9i16, 10, 11, 12]),
                LOST => input.fault.store(LOST, Relaxed),
                _ => (),
            }
            if failure != 0 {
                input.push(&[13i16, 14]);
            }
            assert_eq!(input.fault.load(Relaxed), failure);
            assert_eq!(finish(reader, project, failure).is_err(), failure != 0);
            let db = Connection::open(path.join("project.sqlite3"))?;
            let (file,status):(String,String)=db.query_row(
                "SELECT path,status FROM segments,project,takes WHERE frames=4 AND frame_count=4 AND takes.start_frame=2 AND end_frame=4",
                [],|r|Ok((r.get(0)?,r.get(1)?)))?;
            assert_eq!(
                status,
                if failure == 0 {
                    "finished"
                } else {
                    "incomplete"
                }
            );
            let mut data = [0; 10];
            let mut decoder = WavpackReader::open(path.join(file))?.build()?;
            assert_eq!(decoder.unpack_samples(&mut data)?, 4);
            for (i, sample) in data[..8].iter().enumerate() {
                assert_eq!(f32::from_bits(*sample as u32), (i + 1) as f32 / 32768.);
            }
        }
        Ok(())
    }
}
