#[cfg(test)]
mod scenario;
mod secondary;
mod tap;
use crate::{backend::Stream, output};
use anyhow::{Result, bail, ensure};
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, SupportedStreamConfig, traits::DeviceTrait,
};
use liverex::{audio::Format, project::Project, store::Store};
use rtrb::{Consumer, Producer, RingBuffer};
use secondary::{Context, Secondary};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
pub use tap::Shared;
use tap::{Gap, Tap, Watch};

const TIMEOUT: Duration = Duration::from_secs(5);
/// Frames of the clock source handled before commands get their turn.
const PORTION: usize = 16384;

struct Meter {
    peaks: Vec<f32>,
    offset: usize,
    last: Instant,
}

impl Meter {
    fn new(channels: usize) -> Self {
        Self {
            peaks: vec![0.; channels],
            offset: 0,
            last: Instant::now(),
        }
    }

    fn update(&mut self, data: &[f32], position: u64) {
        // Nothing new says nothing about the level. Blocks come less often than
        // the meter reports, and a zero in between makes it flicker.
        if data.is_empty() {
            return;
        }
        for frame in data.chunks_exact(self.peaks.len()) {
            for (peak, sample) in self.peaks.iter_mut().zip(frame) {
                *peak = peak.max(sample.abs());
            }
        }
        if self.last.elapsed() >= Duration::from_millis(33) {
            let levels: Vec<u8> = self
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
            let levels = serde_json::json!(levels).to_string();
            if self.offset == 0 {
                output::state("LEVEL", format!("{position} {levels}"));
            } else {
                output::state(format!("AUX {}", self.offset), levels);
            }
            self.peaks.fill(0.);
            self.last = Instant::now();
        }
    }
}

/// What the project keeps about a gap. Without `frames` its end is unknown.
fn gap_data(source: &str, cause: &str, frames: Option<u64>, gap: Option<&Gap>) -> String {
    serde_json::json!({
        "source": source,
        "cause": cause,
        "frames": frames,
        "estimated": gap.is_some_and(Gap::estimated),
        "spread": gap.map_or(0, |g| g.spread),
        "count": gap.map_or(1, |g| g.count),
    })
    .to_string()
}

/// The regulator follows such a step only slowly, so somebody should know.
fn report_skew(source: &str, shared: &Shared) {
    let skew = shared.skew.swap(0, Relaxed);
    if skew > 0 {
        output::note(format!(
            "Input {source}: its clock stepped back by {} ms",
            skew / 1_000_000
        ));
    }
}

fn record_gap(store: &Store, frame: u64, data: &str) -> Result<i64> {
    let id = store.event(None, frame, "gap", data)?;
    output::event(format!("GAP {frame} {data}"));
    Ok(id)
}

/// Period size for the capture and playback streams.
///
/// By default cpal leaves the choice to the driver, and snd-usb-audio picks a
/// 241-frame period with two periods: 10 ms for the whole buffer. Any scheduler
/// delay longer than 5 ms overruns it, the stream dies, and the recording ends
/// with "Input lost". Latency does not matter for a recorder and robustness does,
/// so ask for the period explicitly. cpal makes the buffer twice the period.
pub fn period() -> u32 {
    std::env::var("LIVEREX_PERIOD")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4096)
}

/// Averaging window for an input's zero-frame estimate (origin).
///
/// Every origin value estimates one and the same quantity, the instant of frame
/// zero, with independent scheduler noise and timestamp quantisation. The old
/// filter took the first estimate raw and smoothed on from there as
/// old + (origin - old) / 32. The anchor between devices (initial in
/// secondary.rs) latches on the very first poll, that is on exactly that single
/// estimate, and carries all of its noise; the gap between it and the settled
/// value then reaches the control loop as drift and gets baked in as a shift of
/// the track against its neighbours.
///
/// So for the first `window` callbacks origin is a running mean, and the latch
/// waits for the window to close. 0 keeps the old behaviour: a fixed filter and
/// an immediate latch.
fn warmup() -> u32 {
    std::env::var("LIVEREX_WARMUP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(32)
}

/// The next origin estimate from the previous one: a mean inside the window,
/// an exponential filter past it.
fn blend(old: i64, measured: i64, k: u32, window: u32) -> i64 {
    if k == 0 {
        return measured;
    }
    let n = i64::from(if window == 0 { 32 } else { (k + 1).min(window) });
    old + (measured - old) / n
}

/// Total memory all input rings may take together, in bytes.
///
/// The ceiling used to be 256 MiB per ring with nothing summing across inputs,
/// so ten multichannel devices could ask for 2.5 GiB on a host that has one or
/// two gigabytes, and nothing would have said so. The budget is shared out
/// instead: every input gets an equal slice and depth() shrinks to fit it.
fn budget() -> usize {
    std::env::var("LIVEREX_RINGS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(512)
        * 1024
        * 1024
}

/// Rings this run will hold: the primary plus every configured secondary.
///
/// Sources listed as inactive are counted too. They allocate nothing until a
/// CONFIG turns them on, but counting them keeps every ring the same size for
/// the whole take instead of handing a smaller one to whoever arrives late. A
/// CONFIG that adds a source beyond the launch list does overrun the budget, by
/// that source's own share.
fn inputs() -> usize {
    let sources: Vec<(String, u16)> = std::env::var("LIVEREX_INPUTS")
        .ok()
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default();
    1 + sources.len()
}

/// Frames one ring holds, from the wanted depth and the share of the budget.
///
/// Never below a second or four periods: a smaller ring absorbs nothing, and one
/// shorter than a period takes no block at all. If the budget has no room for
/// that, tap::fit refuses the input rather than overrun it.
fn ring_frames(
    rate: u32,
    channels: usize,
    seconds: usize,
    budget: usize,
    inputs: usize,
    period: u32,
) -> usize {
    let share = budget / inputs.max(1) / channels.max(1) / size_of::<f32>();
    (rate as usize * seconds)
        .min(share)
        .max(least(rate, period))
}

fn least(rate: u32, period: u32) -> usize {
    (rate as usize).max(period as usize * 4)
}

/// Frames of input one ring holds before it starts to drop blocks.
///
/// The ring is the entire margin between a recording thread falling behind and
/// frames going missing. It also bounds how long a secondary may wait for
/// warmup() before it latches its anchor. The price is memory, and it is linear: a channel costs 187.5 KiB per
/// second of depth, so an 18-channel input at 48 kHz costs 3.5 MB per second.
/// Hosts give liverex a gigabyte or two, which makes depth cheap next to a lost
/// take, so ask for ten seconds and let the budget cut it back when the run has
/// many inputs.
fn depth(rate: u32, channels: usize) -> usize {
    let seconds = std::env::var("LIVEREX_DEPTH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10);
    ring_frames(rate, channels, seconds, budget(), inputs(), period())
}

/// Stream configuration with an explicit period size.
pub fn buffered(config: &SupportedStreamConfig) -> cpal::StreamConfig {
    let mut cfg = config.config();
    if let n @ 1.. = period() {
        let limits = crate::backend::shared().then_some(config.buffer_size());
        cfg.buffer_size = cpal::BufferSize::Fixed(within(n, limits));
    }
    cfg
}

/// PipeWire refuses a period longer than its own limit instead of taking the
/// limit. It reports zeros while it does not know them.
fn within(period: u32, limits: Option<&cpal::SupportedBufferSize>) -> u32 {
    match limits {
        Some(&cpal::SupportedBufferSize::Range { min, max }) if (1..=max).contains(&min) => {
            period.clamp(min, max)
        }
        _ => period,
    }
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

struct Session {
    project: Project,
    device: String,
    shared: Arc<Shared>,
    tap: Tap,
    watch: Watch,
    buffer: Vec<f32>,
    meter: Option<Meter>,
    context: Context,
    channels: usize,
    rate: u32,
    format: Format,
    sources: Sources,
    inactive: Vec<String>,
    layout: String,
    others: Vec<Option<Secondary>>,
    /// Inputs that were switched off and still have audio to write.
    closing: Vec<(String, Secondary)>,
    recording: bool,
    midi: crate::midi::Inputs,
    clicks: crate::click::Samples,
    click: Option<Stream>,
    click_start: u64,
}

impl Session {
    /// The project frame being played now. A backlog holds back what is written,
    /// not what a command refers to.
    fn now(&self) -> u64 {
        self.context.now().max(self.project.frame())
    }

    /// Writes one portion of the clock source. Returns the frames it had.
    fn pump(&mut self) -> Result<usize> {
        self.buffer.clear();
        let mut gaps = vec![];
        let count = self.tap.read(PORTION, &mut self.buffer, &mut gaps);
        for (at, gap) in &gaps {
            record_gap(
                &self.context.store,
                self.project.frame() + *at as u64,
                &gap_data(&self.device, &gap.cause(), gap.length(), Some(gap)),
            )?;
        }
        self.project.write(&self.buffer)?;
        if let Some(meter) = &mut self.meter {
            meter.update(&self.buffer, self.project.frame());
        }
        Ok(count)
    }

    /// Starts the inputs that should run and do not.
    fn add_inputs(&mut self) -> Result<()> {
        let mut offset = self.channels;
        self.others.resize_with(self.sources.len(), || None);
        for (i, (id, count)) in self.sources.iter().enumerate() {
            let broken = self.others[i].take_if(|s| s.ended()).map(|s| {
                s.join();
                output::note(format!("Input {id} restarted"));
                self.context.now()
            });
            if self.others[i].is_none() && !self.inactive.contains(id) {
                let format = Format {
                    channels: *count,
                    ..self.format
                };
                format.validate()?;
                let previous = self
                    .closing
                    .iter()
                    .position(|(old, _)| old == id)
                    .map(|i| self.closing.remove(i).1);
                self.others[i] = Some(Secondary::start(
                    id.clone(),
                    offset,
                    format,
                    &self.layout,
                    self.context.clone(),
                    previous,
                    broken,
                )?);
            }
            offset += usize::from(*count);
        }
        Ok(())
    }

    /// Records until told to stop. The error is the reason capture had to end.
    fn capture(&mut self, commands: &mpsc::Receiver<io::Result<String>>) -> Result<()> {
        let mut checked = Instant::now();
        loop {
            let lost = self.shared.fault.load(Relaxed) != 0
                || self
                    .watch
                    .stalled(self.shared.rounds.load(Relaxed), Instant::now());
            ensure!(!lost, "Input lost");
            if let Some(e) = self.project.store().failure() {
                bail!(e);
            }
            let count = self.pump()?;
            if checked.elapsed() >= Duration::from_secs(1) {
                checked = Instant::now();
                let space = self.project.store().space();
                ensure!(space >= self.reserve(), "Low disk space");
                if space < 5_000_000_000 {
                    output::note("Low disk space");
                }
                let age = self.project.store().age();
                if age > Duration::from_secs(5) {
                    output::note(format!("Last durable save was {} s ago", age.as_secs()));
                }
                report_skew(&self.device, &self.shared);
                if self.others.iter().flatten().any(Secondary::ended) {
                    self.add_inputs()?;
                }
                for i in (0..self.closing.len()).rev() {
                    if self.closing[i].1.ended() {
                        self.closing.swap_remove(i).1.join();
                    }
                }
            }
            self.midi.flush(&mut self.project, false)?;
            match commands.try_recv() {
                Ok(Err(_)) => bail!("Cannot read commands"),
                Ok(Ok(line)) if line.trim().eq_ignore_ascii_case("finish") => return Ok(()),
                // A command that makes no sense is no reason to end a take.
                Ok(Ok(line)) => {
                    if let Err(e) = self.command(&line) {
                        output::note(format!("Command failed: {e}"));
                        if self.meter.is_some() {
                            output::reply(format!("ERROR {e}"));
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                Err(mpsc::TryRecvError::Empty) if count == 0 => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
    }

    /// Disk space needed to close every input: a full ring each, and a margin.
    fn reserve(&self) -> u64 {
        let ring = |n: usize| (depth(self.rate, n) * n * 5) as u64;
        let extra: u64 = self.sources.iter().map(|(_, n)| ring((*n).into())).sum();
        (ring(self.channels) + extra + 64 * 1024 * 1024).max(256 * 1024 * 1024)
    }

    fn command(&mut self, line: &str) -> Result<()> {
        if self.meter.is_some() {
            if let Some(data) = line.strip_prefix("CONFIG ") {
                self.select(data)?;
                output::reply(format!("CONFIG {}", self.now()));
                return Ok(());
            }
            if let Some(event) = line.strip_prefix("EVENT ") {
                let (kind, data) = event.split_once(' ').unwrap_or((event, "null"));
                let frame = self.event(kind, data)?;
                output::reply(format!("EVENT {frame}"));
                return Ok(());
            }
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "rec" if !self.recording => {
                let frame = self.now();
                self.project.rec_at(frame)?;
                self.recording = true;
                output::reply(format!("REC {frame}"));
            }
            "stop" if self.recording => {
                let frame = self.now();
                self.project.stop_at(frame)?;
                self.recording = false;
                output::reply(format!("STOP {frame}"));
            }
            _ => bail!(
                "Use {} or finish",
                if self.recording { "stop" } else { "rec" }
            ),
        }
        Ok(())
    }

    fn select(&mut self, data: &str) -> Result<()> {
        let (bits, next, inactive, ports, layout): Selection = serde_json::from_str(data)?;
        ensure!(next.starts_with(&self.sources), "Input slots changed");
        ensure!(
            layout.len()
                == self.channels + next.iter().map(|(_, n)| usize::from(*n)).sum::<usize>(),
            "Invalid layout size"
        );
        Format {
            bits,
            ..self.format
        }
        .validate()?;
        self.layout = serde_json::to_string(&layout)?;
        for (i, input) in self.others.iter_mut().enumerate() {
            if inactive.contains(&self.sources[i].0)
                && let Some(input) = input.take()
            {
                input.stop();
                self.closing.push((self.sources[i].0.clone(), input));
            }
        }
        if self.format.bits != bits {
            for input in self.others.iter().flatten() {
                input.change_precision(bits);
            }
            self.project.change_precision(bits)?;
            self.format.bits = bits;
        }
        if self.sources != next {
            self.project
                .event("inputs", &serde_json::to_string(&next)?)?;
            self.project.event("layout", &self.layout)?;
            self.sources = next;
        }
        self.inactive = inactive;
        self.add_inputs()?;
        self.project
            .event("inactive", &serde_json::to_string(&self.inactive)?)?;
        self.project
            .event("midi.ports", &serde_json::to_string(&ports)?)?;
        self.midi.select(ports);
        Ok(())
    }

    fn event(&mut self, kind: &str, data: &str) -> Result<u64> {
        let value: serde_json::Value = serde_json::from_str(data)?;
        let frame = self.now();
        if matches!(kind, "metro.mix" | "preview.mix") {
            let elapsed = (frame - self.click_start) as f64 / f64::from(self.rate);
            self.clicks.update(&value, elapsed)?;
        } else if matches!(kind, "metro" | "preview") {
            drop(self.click.take());
            self.click_start = frame;
            let clock = (
                self.shared.frames.clone(),
                self.rate,
                frame - self.context.start,
            );
            match crate::click::start(&mut self.clicks, data, Some(clock)) {
                Ok(stream) => self.click = stream,
                Err(e) => {
                    output::note(e.to_string());
                    output::event("CLICK_ERROR");
                }
            }
        }
        if matches!(kind, "channel.set" | "gates.set") {
            self.layout = data.to_owned();
            for input in self.others.iter().flatten() {
                input.configure(data);
            }
        }
        if !matches!(kind, "preview" | "preview.mix") {
            let kind = if kind == "metro.mix" { "metro" } else { kind };
            self.project.event_at(frame, kind, data)?;
        }
        Ok(frame)
    }

    /// Writes what is still queued, closes every input, then the project. The
    /// clock source must have been dropped.
    fn finish(mut self, mut outcome: Result<()>) -> Result<()> {
        drop(self.click.take());
        for input in self.others.iter().flatten() {
            input.stop();
        }
        loop {
            match self.pump() {
                Ok(0) => break,
                Ok(_) => (),
                Err(e) => {
                    outcome = outcome.and(Err(e));
                    break;
                }
            }
        }
        let closing = self.closing.into_iter().map(|(_, input)| input);
        for input in self.others.into_iter().flatten().chain(closing) {
            input.join();
        }
        outcome = outcome.and(self.midi.flush(&mut self.project, true));
        let frames = self.project.frame();
        let reason = outcome.as_ref().err().map(|e| e.to_string());
        let closed = self.project.finish(reason.as_deref());
        output::event(format!("Project frames: {frames}"));
        outcome.and(closed)
    }
}

pub fn run(
    device: Device,
    config: SupportedStreamConfig,
    new_project: bool,
    open: impl FnOnce() -> Result<Project>,
) -> Result<()> {
    let result = record(device, config, new_project, open);
    output::flush();
    result
}

fn record(
    device: Device,
    config: SupportedStreamConfig,
    new_project: bool,
    open: impl FnOnce() -> Result<Project>,
) -> Result<()> {
    let channels = usize::from(config.channels());
    let rate = config.sample_rate();
    let epoch = Instant::now();
    let shared = Shared::new(epoch, rate);
    let (input, tap) = tap::fit(rate, channels, &shared)?;
    let stream = input.build(&device, &config)?;
    let ids: Vec<String> =
        serde_json::from_str(&std::env::var("LIVEREX_MIDI").unwrap_or_else(|_| "[]".into()))?;
    let midi = crate::midi::Inputs::start(ids.clone(), shared.clone());
    stream.play()?;
    let waiting = Instant::now();
    while !tap.started() {
        ensure!(
            waiting.elapsed() < TIMEOUT && shared.fault.load(Relaxed) == 0,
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
    let sources: Sources =
        serde_json::from_str(&std::env::var("LIVEREX_INPUTS").unwrap_or_else(|_| "[]".into()))?;
    let inactive: Vec<String> =
        serde_json::from_str(&std::env::var("LIVEREX_INACTIVE").unwrap_or_else(|_| "[]".into()))?;
    let settings = liverex::project::settings(project.path())?;
    let count = channels + sources.iter().map(|(_, n)| usize::from(*n)).sum::<usize>();
    let saved = project
        .layout()
        .or_else(|| std::env::var("LIVEREX_LAYOUT").ok());
    let layout = initial_layout(saved, count)?;
    project.event("inputs", &serde_json::to_string(&sources)?)?;
    project.event("inactive", &serde_json::to_string(&inactive)?)?;
    project.event("capture.start", &settings.format.bits.to_string())?;
    project.event("gates.set", &layout)?;
    if new_project {
        project.rec()?;
    }
    let mut session = Session {
        context: Context {
            store: project.store().clone(),
            epoch,
            master: shared.clone(),
            start: project.frame(),
        },
        project,
        device: settings.device,
        shared,
        tap,
        watch: Watch::new(Instant::now()),
        buffer: Vec::with_capacity(PORTION * channels),
        meter: std::env::var_os("LIVEREX_METERS").map(|_| Meter::new(channels)),
        channels,
        rate,
        format: settings.format,
        sources,
        inactive,
        layout,
        others: vec![],
        closing: vec![],
        recording: new_project,
        midi,
        clicks: Default::default(),
        click: None,
        click_start: 0,
    };
    let started = session.add_inputs().and_then(|_| {
        // Whoever waits for READY reads the database next.
        session.project.store().check()
    });
    let name = session.project.path();
    if session.meter.is_some() {
        output::reply(format!(
            "READY {}",
            name.file_name().unwrap().to_string_lossy()
        ));
    } else {
        output::event(format!(
            "Project: {}\nCommands: rec, stop, finish",
            name.display()
        ));
    }
    let (tx, rx) = mpsc::sync_channel(16);
    let mut remote = session.midi.remote();
    thread::spawn(move || {
        for line in io::stdin().lines() {
            if let Ok(line) = &line
                && let Some(message) = line.strip_prefix("MIDI ")
            {
                if let Some(remote) = &mut remote {
                    remote.receive(message);
                }
                continue;
            }
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let outcome = started.and_then(|_| session.capture(&rx));
    // Joins the callback: from here on the ring only empties.
    drop(stream);
    session.finish(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_period_stays_within_the_limits_of_pipewire() {
        let range = |min, max| cpal::SupportedBufferSize::Range { min, max };
        assert_eq!(within(4096, Some(&range(32, 2048))), 2048);
        assert_eq!(within(1024, Some(&range(32, 2048))), 1024);
        assert_eq!(within(4096, Some(&range(0, 0))), 4096);
        assert_eq!(within(4096, None), 4096);
    }

    #[test]
    fn the_meter_waits_for_sound_between_blocks() {
        let mut meter = Meter::new(1);
        meter.update(&[0.5], 1);
        meter.last -= Duration::from_secs(1);
        let last = meter.last;
        meter.update(&[], 1);
        assert_eq!((meter.peaks[0], meter.last), (0.5, last));
        meter.update(&[0.1], 2);
        assert!(meter.peaks[0] == 0. && meter.last > last);
    }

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

    /// The budget is shared out across inputs, and the floor outranks it.
    #[test]
    fn the_ring_budget_is_shared_out_across_the_inputs() {
        let mib = 1024 * 1024;
        // One 18-channel input at ten seconds is nowhere near the budget.
        assert_eq!(ring_frames(48000, 18, 10, 512 * mib, 1, 4096), 480_000);
        // Eight of them still fit, so the depth they asked for stands.
        assert_eq!(ring_frames(48000, 18, 10, 512 * mib, 8, 4096), 480_000);
        // A lone 128-channel device at thirty seconds does not: 512 MiB / 128 / 4.
        assert_eq!(ring_frames(48000, 128, 30, 512 * mib, 1, 4096), 1_048_576);
        // Ten of those get a tenth each, a bit over two seconds.
        assert_eq!(ring_frames(48000, 128, 30, 512 * mib, 10, 4096), 104_857);
        // And a budget too small for them loses to the one-second floor.
        assert_eq!(ring_frames(48000, 128, 30, 16 * mib, 10, 4096), 48_000);
    }

    /// How much of one bad timestamp survives into the anchor.
    ///
    /// Each callback estimates the same instant, frame zero, with independent
    /// noise. The old filter seeded itself with a single raw estimate and only
    /// forgot it over three time constants, so the anchor that secondary.rs
    /// latches carried that one estimate's full error. A running mean over the
    /// window weighs it as one sample among many.
    #[test]
    fn warmup_averages_the_anchor_instead_of_trusting_one_sample() {
        // +-1 ms of scheduler noise around a true offset, deterministic.
        let truth = 500_000i64;
        let noise = |k: i64| (k * 7919 % 2001 - 1000) * 1000;
        let estimate = |phase: i64, window: u32| {
            let mut o = 0;
            for k in 0..32 {
                let m = truth + noise(phase * 32 + k);
                o = if k == 0 {
                    m
                } else {
                    blend(o, m, k as u32, window)
                };
            }
            o
        };
        let (mut stale, mut mean) = (0i64, 0i64);
        for phase in 0..64 {
            stale += (estimate(phase, 0) - truth).abs();
            mean += (estimate(phase, 32) - truth).abs();
        }
        eprintln!(
            "anchor error after 32 callbacks: fixed filter {} ns, window 32 {} ns",
            stale / 64,
            mean / 64
        );
        assert!(mean * 2 < stale, "the mean must land markedly closer");
    }
}
