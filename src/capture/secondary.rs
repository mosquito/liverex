//! Inputs besides the clock source.
//!
//! Each one has a thread that connects, resamples, gates and encodes for that
//! device only. A slow, failing or absent device is its own problem.

use super::*;
use liverex::{
    audio::{Format, Segment},
    gate::Bank,
    store::Store,
};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};

use std::collections::VecDeque;

const BLOCK: usize = 1024;
const RETRY: Duration = Duration::from_secs(2);
/// Less than this left, and a failed write is everybody's problem.
const FULL_DISK: u64 = 64 * 1024 * 1024;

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

/// What every input needs to find its place in the project.
#[derive(Clone)]
pub struct Context {
    pub store: Store,
    pub epoch: Instant,
    pub master: Arc<Shared>,
    /// Project frame the session started at.
    pub start: u64,
}

impl Context {
    /// The project frame being played now.
    pub fn now(&self) -> u64 {
        self.start + self.master.frames.load(Relaxed)
    }
}

enum Order {
    Gates(String),
    Precision(u8),
    Stop,
}

pub struct Secondary {
    orders: mpsc::Sender<Order>,
    worker: thread::JoinHandle<()>,
}

impl Secondary {
    /// `previous` still has audio of the same device to write, and may still hold
    /// it open. `broken` is the frame at which an earlier thread failed.
    pub fn start(
        id: String,
        base: usize,
        format: Format,
        layout: &str,
        context: Context,
        previous: Option<Secondary>,
        broken: Option<u64>,
    ) -> Result<Self> {
        let mut gates = Bank::new(format);
        gates.configure_at(layout, base)?;
        let layout = layout.to_owned();
        let (orders, rx) = mpsc::channel();
        Ok(Self {
            orders,
            worker: thread::Builder::new()
                .name(format!("input {base}"))
                .spawn(move || {
                    if let Some(previous) = previous {
                        previous.join();
                    }
                    // The encoder and the stream stay on the thread that made them.
                    let mut worker = Worker::new(id, base, format, context);
                    if let Some(frame) = broken {
                        worker.open_gap(frame, "error");
                    }
                    // Checked above on a bank of the same shape.
                    let _ = worker.configure(&layout);
                    worker.run(&rx);
                })?,
        })
    }

    pub fn configure(&self, layout: &str) {
        let _ = self.orders.send(Order::Gates(layout.to_owned()));
    }

    pub fn change_precision(&self, bits: u8) {
        let _ = self.orders.send(Order::Precision(bits));
    }

    pub fn stop(&self) {
        let _ = self.orders.send(Order::Stop);
    }

    pub fn ended(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn join(self) {
        let _ = self.worker.join();
    }
}

struct Link {
    name: String,
    stream: Option<Stream>,
    tap: Tap,
    shared: Arc<Shared>,
    watch: Watch,
    sync: Sync,
    file: Option<(i64, Segment)>,
    /// Offset from the clock source, latched once origin has settled.
    offset: Option<f64>,
    trim: usize,
    /// Frames handed to the encoder since the link came up.
    emitted: u64,
    /// Frames taken from the input.
    taken: u64,
}

impl Link {
    fn new(name: String, tap: Tap, shared: Arc<Shared>, sync: Sync) -> Self {
        Self {
            name,
            stream: None,
            tap,
            shared,
            watch: Watch::new(Instant::now()),
            sync,
            file: None,
            offset: None,
            trim: 0,
            emitted: 0,
            taken: 0,
        }
    }

    /// Project frame of the next one to be written.
    fn position(&self, start: u64) -> u64 {
        start + self.offset.unwrap_or(0.).max(0.).round() as u64 + self.emitted
    }
}

/// A gap whose end is not known yet.
struct Missing {
    event: Option<i64>,
    frame: u64,
    cause: &'static str,
}

impl Missing {
    fn close(self, source: &str, end: u64, store: &Store) {
        let frames = Some(end.saturating_sub(self.frame));
        let data = gap_data(source, self.cause, frames, None);
        if let Some(event) = self.event
            && store.amend(event, &data).is_ok()
        {
            output::event(format!("GAP {} {data}", self.frame));
        }
    }
}

struct Worker {
    id: String,
    base: usize,
    format: Format,
    context: Context,
    link: Option<Link>,
    gates: Bank,
    meter: Meter,
    retry: Instant,
    delay: Duration,
    missing: Option<Missing>,
    /// Changes, and the input frame each was asked for at. The audio before it
    /// can still be waiting in the ring, for seconds while origin settles.
    changes: VecDeque<(u64, Order)>,
    /// Why the last attempt to connect failed.
    refusal: Option<String>,
}

impl Worker {
    fn new(id: String, base: usize, format: Format, context: Context) -> Self {
        let mut meter = Meter::new(format.channels as usize);
        meter.offset = base;
        Self {
            id,
            base,
            format,
            context,
            link: None,
            gates: Bank::new(format),
            meter,
            retry: Instant::now(),
            delay: RETRY,
            missing: None,
            changes: VecDeque::new(),
            refusal: None,
        }
    }

    fn run(mut self, orders: &mpsc::Receiver<Order>) {
        loop {
            match orders.try_recv() {
                Ok(order @ (Order::Gates(_) | Order::Precision(_))) => self.order(order),
                Ok(Order::Stop) | Err(mpsc::TryRecvError::Disconnected) => break,
                Err(mpsc::TryRecvError::Empty) => {
                    if !self.poll() {
                        thread::sleep(Duration::from_millis(2));
                    }
                }
            }
        }
        self.finish();
    }

    fn order(&mut self, order: Order) {
        let at = self
            .link
            .as_ref()
            .map_or(0, |l| l.shared.frames.load(Relaxed));
        self.changes.push_back((at, order));
        if self.link.is_none() {
            let result = self.apply(u64::MAX);
            self.contain(result);
        }
    }

    /// Makes the changes asked for up to this frame of the input.
    fn apply(&mut self, frame: u64) -> Result<()> {
        while let Some((_, order)) = self.changes.pop_front_if(|(at, _)| *at <= frame) {
            match order {
                Order::Gates(layout) => self.configure(&layout)?,
                Order::Precision(bits) => self.change_precision(bits)?,
                Order::Stop => (),
            }
        }
        Ok(())
    }

    fn finish(&mut self) {
        let result = self.process(true).map(|_| ());
        self.contain(result);
        self.link = None;
        let end = self.context.now();
        self.close_gap(end);
        self.online(Some("The recording ended"));
    }

    /// Does one portion of work. False means there is nothing to do yet.
    fn poll(&mut self) -> bool {
        if self.link.is_none() {
            if Instant::now() < self.retry {
                return false;
            }
            match self.connect() {
                Ok(link) => {
                    self.link = Some(link);
                    self.refusal = None;
                    self.online(None);
                }
                Err(e) => {
                    let reason = e.to_string();
                    self.online(Some(&reason));
                    // Once per outage, not with every attempt.
                    if self.refusal.as_ref() != Some(&reason) {
                        output::note(format!("Input {}: {reason}", self.id));
                        self.refusal = Some(reason);
                    }
                    self.retry = Instant::now() + self.delay;
                    if self.missing.is_none() {
                        let frame = self.context.now();
                        self.open_gap(frame, "offline");
                    }
                }
            }
            return false;
        }
        match self.process(false) {
            Ok(busy) => busy,
            Err(e) => {
                self.contain(Err(e));
                false
            }
        }
    }

    fn online(&self, problem: Option<&str>) {
        let state = match problem {
            None => "true".into(),
            // One line, whatever a driver says.
            Some(e) => format!("false {}", e.replace(['\r', '\n'], " ")),
        };
        output::state(format!("SOURCE {}", self.base), state);
    }

    /// Keeps a failure inside this input, unless the disk itself is the reason.
    fn contain(&mut self, result: Result<()>) {
        let Err(e) = result else { return };
        output::note(format!("Input {} failed: {e}", self.id));
        if fs2::available_space(self.context.store.dir()).is_ok_and(|n| n < FULL_DISK) {
            self.context.store.fail("Low disk space");
        }
        let mut frame = self.context.now();
        if let Some(mut link) = self.link.take() {
            // Nothing of the failed stream may leak into the next one.
            drop(link.stream.take());
            frame = link.position(self.context.start);
            if let Some((id, file)) = link.file.take() {
                let _ = self.context.store.close(id, file.close().ok());
            }
        }
        self.gates.reset();
        // Without a file these cannot fail on one.
        let _ = self.apply(u64::MAX);
        self.open_gap(frame, "error");
        self.online(Some(&e.to_string()));
        self.retry = Instant::now() + self.delay;
        self.delay = (self.delay * 2).min(Duration::from_secs(60));
    }

    /// Records a gap right away, so that a crash does not hide it.
    fn open_gap(&mut self, frame: u64, cause: &'static str) {
        if self.missing.is_some() {
            return;
        }
        let data = gap_data(&self.id, cause, None, None);
        self.missing = Some(Missing {
            event: record_gap(&self.context.store, frame, &data).ok(),
            frame,
            cause,
        });
    }

    fn close_gap(&mut self, end: u64) {
        if let Some(gap) = self.missing.take() {
            gap.close(&self.id, end, &self.context.store);
        }
    }

    fn connect(&self) -> Result<Link> {
        let device = cpal::default_host()
            .device_by_id(&self.id.parse()?)
            .ok_or_else(|| anyhow::anyhow!("The system does not see this device"))?;
        let config = device.default_input_config()?;
        ensure!(
            config.channels() == self.format.channels,
            "Input channel count changed"
        );
        let channels = config.channels() as usize;
        let rate = config.sample_rate();
        let shared = Shared::new(self.context.epoch, rate);
        let (input, tap) = tap::fit(rate, channels, &shared)?;
        let stream = input.build(&device, &config)?;
        let sync = Sync::new(self.format.rate, rate, channels)?;
        stream.play()?;
        let name = device
            .description()
            .map(|d| d.name().to_owned())
            .unwrap_or_default();
        let mut link = Link::new(name, tap, shared, sync);
        link.stream = Some(stream);
        Ok(link)
    }

    fn change_precision(&mut self, bits: u8) -> Result<()> {
        if self.format.bits != bits {
            self.close_file()?;
            self.format.bits = bits;
        }
        Ok(())
    }

    fn close_file(&mut self) -> Result<()> {
        if let Some((id, mut file)) = self.link.as_mut().and_then(|l| l.file.take()) {
            let flushed = self.gates.write(&mut file, &[], true);
            let frames = file.close();
            // Without a count the store takes what the file itself proves.
            self.context
                .store
                .close(id, frames.as_ref().ok().copied())?;
            flushed?;
            frames?;
        }
        Ok(())
    }

    fn configure(&mut self, layout: &str) -> Result<()> {
        if let Some((_, file)) = self.link.as_mut().and_then(|l| l.file.as_mut()) {
            self.gates.write(file, &[], true)?;
        }
        self.gates.configure_at(layout, self.base)
    }

    fn process(&mut self, stop: bool) -> Result<bool> {
        let Some(link) = &mut self.link else {
            return Ok(false);
        };
        let n = self.format.channels as usize;
        let lost = link.shared.fault.load(Relaxed) != 0
            || link
                .watch
                .stalled(link.shared.rounds.load(Relaxed), Instant::now());
        let close = stop || lost;
        report_skew(&self.id, &link.shared);
        if close {
            // Joins the callback thread: after this the ring is complete.
            drop(link.stream.take());
        }
        // The anchor between devices, initial below, latches once and goes into the
        // segment's start_frame. Until origin settles it must not be taken: the error
        // of one estimate leaves as a shift of this track against its neighbours. Wait
        // for the averaging window to close; frames pile up in the ring and are
        // processed afterwards, in their right places. The primary starts first and on
        // the same period, so by then master is averaged over the same window.
        //
        // Half a ring is the most this may take: a shallow ring or a long window would
        // otherwise overrun before the latch.
        if link.offset.is_none()
            && !close
            && settling(link.shared.rounds.load(Relaxed), warmup(), link.tap.roomy())
        {
            return Ok(false);
        }
        // A bounded portion, so orders get through while a backlog is worked off.
        let mut portion = 64;
        let mut busy = false;
        loop {
            let taken = self.link.as_ref().map_or(0, |l| l.taken);
            self.apply(taken)?;
            let Some(link) = &mut self.link else { break };
            if !close && (portion == 0 || link.tap.ready() < BLOCK as u64) {
                break;
            }
            portion -= i32::from(!close);
            let mut raw = Vec::with_capacity(BLOCK * n);
            let mut gaps = vec![];
            let count = link.tap.read(BLOCK, &mut raw, &mut gaps);
            if count == 0 && link.offset.is_none() {
                break;
            }
            busy = true;
            link.taken += count as u64;
            let last = close && link.tap.ready() == 0;
            let shift = (link.shared.origin.load(Relaxed)
                - self.context.master.origin.load(Relaxed)) as f64
                * self.format.rate as f64
                / 1e9;
            let initial = *link.offset.get_or_insert_with(|| {
                link.trim = (-shift).max(0.).round() as usize;
                shift
            });
            for (at, gap) in gaps {
                let place = initial + link.sync.expected + at as f64 * link.sync.step;
                let frame = self.context.start + place.max(0.).round() as u64;
                let length = gap
                    .length()
                    .map(|n| (n as f64 * link.sync.step).round() as u64);
                record_gap(
                    &self.context.store,
                    frame,
                    &gap_data(&self.id, &gap.cause(), length, Some(&gap)),
                )?;
            }
            let data = link.sync.convert(&raw, shift - initial, last)?;
            let skip = link.trim.min(data.len() / n);
            link.trim -= skip;
            let data = &data[skip * n..];
            if !data.is_empty() {
                if link.file.is_none() {
                    let start = link.position(self.context.start);
                    link.file = Some(self.context.store.open(
                        &link.name,
                        &self.id,
                        self.format,
                        start,
                    )?);
                    if let Some(gap) = self.missing.take() {
                        gap.close(&self.id, start, &self.context.store);
                    }
                }
                let (_, file) = link.file.as_mut().unwrap();
                self.meter.update(data, 0);
                self.gates.write(file, data, false)?;
                link.emitted += (data.len() / n) as u64;
                self.delay = RETRY;
            }
            if last {
                break;
            }
        }
        if close && let Some(link) = &self.link {
            let end = link.position(self.context.start);
            let recorded = link.emitted > 0;
            self.close_file()?;
            self.link = None;
            self.apply(u64::MAX)?;
            if lost && !stop {
                let frame = if recorded { end } else { self.context.now() };
                self.open_gap(frame, "disconnect");
                self.online(Some("The device disconnected"));
                self.retry = Instant::now() + self.delay;
            }
        }
        Ok(busy)
    }
}

/// An input fed by hand instead of a sound card.
#[cfg(test)]
pub struct Manual(Worker);

#[cfg(test)]
impl Manual {
    pub fn new(id: &str, base: usize, format: Format, context: Context, layout: &str) -> Self {
        let mut worker = Worker::new(id.into(), base, format, context);
        worker.gates.configure_at(layout, base).unwrap();
        Self(worker)
    }

    pub fn plug(&mut self, tap: Tap, shared: Arc<Shared>) {
        let format = self.0.format;
        let sync = Sync::new(format.rate, format.rate, format.channels.into()).unwrap();
        self.0.link = Some(Link::new(self.0.id.clone(), tap, shared, sync));
    }

    /// Works like the thread does, until there is nothing left to do.
    pub fn pump(&mut self) {
        while self.0.link.is_some() && self.0.poll() {}
    }

    pub fn linked(&self) -> bool {
        self.0.link.is_some()
    }

    pub fn precision(&mut self, bits: u8) {
        self.0.order(Order::Precision(bits));
    }

    pub fn finish(mut self) {
        self.0.finish();
    }
}

/// Whether to keep waiting for origin to settle before latching the anchor.
fn settling(rounds: u32, window: u32, room: bool) -> bool {
    room && rounds < window
}

/// The wait ends with the window, or earlier when the ring runs out of room.
#[test]
fn the_anchor_wait_never_overruns_the_ring() {
    let latch = |capacity: usize, window: u32| {
        (0..)
            .find(|&k| !settling(k, window, (k as usize * 4096) < capacity / 2))
            .unwrap()
    };
    assert_eq!(latch(480_000, 32), 32);
    assert_eq!(latch(480_000, 0), 0);
    for (capacity, window) in [(48_000, 32), (104_857, 32), (480_000, 128)] {
        assert!((latch(capacity, window) as usize + 1) * 4096 < capacity);
    }
}

#[cfg(test)]
impl Sync {
    /// How far the output lags the place the input's own clock gives it.
    fn error(&self, shift: f64) -> f64 {
        self.consumed as f64 * self.step + shift - self.expected
    }

    /// Output frames against input frames. This also counts the frames still
    /// held inside the resampler, so compare two runs instead of reading it raw.
    fn balance(&self) -> f64 {
        self.produced as f64 - self.consumed as f64 * self.step
    }
}

/// Output frame k is input frame k, so a secondary needs no delay compensation.
///
/// SincFixedIn reports output_delay() == 64, but that is the tail it still
/// holds, not a shift of the content: an impulse on input frame 0 comes back out
/// on output frame 0, and convert flushes the tail with zeros once last is set.
/// start_frame therefore describes the first written sample correctly. Should
/// this stop holding, every resampled input moves against the primary.
#[test]
fn the_resampler_does_not_displace_the_content() -> Result<()> {
    let mut sync = Sync::new(48000, 48000, 1)?;
    assert_eq!(sync.resampler.output_delay(), 64);
    let silence = vec![0.; BLOCK];
    let mut impulse = silence.clone();
    impulse[0] = 1.;
    let mut out = sync.convert(&impulse, 0., false)?;
    for _ in 0..3 {
        out.extend(sync.convert(&silence, 0., false)?);
    }
    let peak = out
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .map(|(i, _)| i)
        .unwrap();
    assert_eq!(peak, 0, "the impulse moved off input frame 0");
    Ok(())
}

/// An anchor taken too early leaves as a permanent shift of the whole track.
///
/// The loop drives error to zero, so whatever the first origin estimate got
/// wrong is taken for drift and absorbed, and the track ends up displaced by
/// exactly that much. This is why poll waits the averaging window out before it
/// latches initial.
#[test]
fn an_unsettled_anchor_slides_the_track() -> Result<()> {
    // The input really sits 500 frames from the master, and the filter walks
    // from the first estimate to that truth with a time constant of 32 rounds.
    let run = |raw: f64| -> Result<f64> {
        let mut sync = Sync::new(48000, 48000, 2)?;
        let block = vec![0.1; BLOCK * 2];
        let (mut origin, mut anchor) = (raw, None);
        for _ in 0..4000 {
            let shift = *anchor.get_or_insert(origin);
            sync.convert(&block, origin - shift, false)?;
            origin += (500. - origin) / 32.;
        }
        Ok(sync.balance())
    };
    // The miss is the only difference between the runs, so what it leaves
    // behind is the difference of the two balances.
    let slide = run(700.)? - run(500.)?;
    eprintln!("slide from a 200-frame anchor miss: {slide:.1} frames");
    assert!((slide + 200.).abs() < 2., "the miss leaves in full");
    Ok(())
}

/// How long an input stays out of line with the others after a dropout.
///
/// Lost frames never reach clock, so the device's origin jumps later, shift
/// takes a step, and the loop absorbs it by resampling. The correction is
/// clamped at 0.003 frames per frame, which puts a floor under the recovery
/// time; until it is over, the track is displaced against its neighbours.
#[test]
fn a_dropout_step_recovers_no_faster_than_the_clamp() -> Result<()> {
    let block = vec![0.1; BLOCK * 2];
    for gap in [288., 4096., 8192.] {
        let mut sync = Sync::new(48000, 48000, 2)?;
        for _ in 0..64 {
            sync.convert(&block, 0., false)?;
        }
        assert!(sync.error(0.).abs() < 1., "the loop never reached zero");
        let mut blocks = 0;
        while sync.error(gap).abs() >= 48. {
            sync.convert(&block, gap, false)?;
            blocks += 1;
            assert!(blocks < 200_000, "the {gap}-frame step never came back");
        }
        let seconds = blocks as f64 * BLOCK as f64 / 48000.;
        eprintln!("{gap:>7.0}-frame step: back inside 1 ms after {seconds:>7.2} s");
        assert!(
            seconds >= gap / 0.003 / 48000. * 0.9,
            "recovered faster than the clamp allows"
        );
    }
    Ok(())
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
