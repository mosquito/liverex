//! The way from an audio callback to the thread that records it.
//!
//! Frames an input loses never vanish from its count. The callback leaves a
//! mark where they are missing, the reader puts silence there, and everything
//! after the hole stays where it was played.

use super::*;

pub const LOST: u8 = 1;
const OVERFLOW: u8 = 1;
const XRUN: u8 = 2;
const JUMP: u8 = 4;
const MARKS: usize = 1024;
/// Late blocks in a row that prove a loss. They are held back until then, since
/// the silence belongs in front of the first one.
const PROOF: usize = 4;
/// Frames that can be held back.
const HELD: usize = PROOF * 8192;
/// Callbacks before a step in time means anything: streams start unevenly.
const STEADY: u32 = 4;
/// The smallest step forward that is taken for lost audio. Sound servers are
/// known to drop some without a word. Anything below is left to the resampler,
/// which cannot tell it from drift.
const STEP: i64 = 10_000_000;

/// Bytes in the rings of all inputs, whenever they were added.
static RINGS: AtomicUsize = AtomicUsize::new(0);

/// A share of the budget. It returns once both ends of the ring are gone.
struct Reserved {
    pool: &'static AtomicUsize,
    bytes: usize,
}

impl Reserved {
    /// Takes `want` bytes, or what is left if that is at least `least`. Inputs
    /// connect at the same time, so looking and taking must be one step.
    fn take(pool: &'static AtomicUsize, limit: usize, want: usize, least: usize) -> Result<Self> {
        let mut bytes = 0;
        pool.try_update(Relaxed, Relaxed, |used| {
            bytes = want.max(least).min(limit.saturating_sub(used));
            (bytes >= least).then_some(used + bytes)
        })
        .map_err(|used| {
            anyhow::anyhow!(
                "No buffer memory: {} of {} MiB in use, {} MiB needed",
                used >> 20,
                limit >> 20,
                least.div_ceil(1 << 20)
            )
        })?;
        Ok(Self { pool, bytes })
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        self.pool.fetch_sub(self.bytes, Relaxed);
    }
}

/// A ring for one input, within what the others left of the budget. An input
/// that does not even get the least useful ring is refused: those already
/// recording keep their memory.
pub fn fit(rate: u32, channels: usize, shared: &Arc<Shared>) -> Result<(Input, Tap)> {
    let frame = channels * size_of::<f32>();
    let cost = |frames: usize| (frames + HELD) * frame;
    let want = depth(rate, channels);
    let memory = Reserved::take(&RINGS, budget(), cost(want), cost(least(rate, period())))?;
    let frames = memory.bytes / frame - HELD;
    let (mut input, mut tap) = ring(frames, channels, shared);
    let memory = Arc::new(memory);
    input.memory = Some(memory.clone());
    tap.memory = Some(memory);
    Ok((input, tap))
}

/// What the threads of one input know about each other.
pub struct Shared {
    epoch: Instant,
    rate: i64,
    pub fault: AtomicU8,
    /// Stream breaks the callback has not looked at yet.
    pub breaks: AtomicU32,
    /// Position of the input: every frame it played, the lost ones included.
    pub frames: Arc<AtomicU64>,
    /// When frame zero was played, in nanoseconds since the epoch.
    pub origin: AtomicI64,
    /// Callbacks so far. This is the sign of life, whatever the reader does.
    pub rounds: AtomicU32,
    /// The largest step back of the clock, in nanoseconds. Nothing is missing
    /// then, but either the clock or an earlier estimate was wrong.
    pub skew: AtomicI64,
}

impl Shared {
    pub fn new(epoch: Instant, rate: u32) -> Arc<Self> {
        Arc::new(Self {
            epoch,
            rate: rate.into(),
            fault: AtomicU8::new(0),
            breaks: AtomicU32::new(0),
            frames: Arc::default(),
            origin: AtomicI64::new(0),
            rounds: AtomicU32::new(0),
            skew: AtomicI64::new(0),
        })
    }

    /// The frame being played at `time`. Unlike `frames` it does not move in
    /// steps of a period, and it keeps going through a dropout.
    pub fn playing_at(&self, time: i64) -> u64 {
        if self.rounds.load(Relaxed) == 0 {
            return 0;
        }
        self.frame_at(time)
    }

    fn frame_at(&self, time: i64) -> u64 {
        let elapsed = i128::from(time - self.origin.load(Relaxed)).max(0);
        ((elapsed * i128::from(self.rate) + 500_000_000) / 1_000_000_000) as u64
    }

    pub fn since(&self) -> i64 {
        self.epoch.elapsed().as_nanos() as i64
    }
}

/// A run of missing frames.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gap {
    /// Frames received before it.
    at: u64,
    pub frames: u64,
    /// Blocks dropped and stream breaks that make it up.
    pub count: u32,
    /// Typical error of the length, in frames. Only an xrun has one.
    pub spread: u64,
    cause: u8,
    /// The stream ended before another block could tell the length.
    open: bool,
}

impl Gap {
    fn add(&mut self, frames: u64, count: u32, spread: u64, cause: u8) {
        self.frames += frames;
        self.count += count;
        self.spread = self.spread.max(spread);
        self.cause |= cause;
    }

    /// The length, if it is known.
    pub fn length(&self) -> Option<u64> {
        (!self.open).then_some(self.frames)
    }

    /// Dropped blocks are counted exactly. What the driver lost is measured by
    /// the clock.
    pub fn estimated(&self) -> bool {
        self.cause & (XRUN | JUMP) != 0
    }

    pub fn cause(&self) -> String {
        [(XRUN, "xrun"), (JUMP, "unreported"), (OVERFLOW, "overflow")]
            .into_iter()
            .filter(|(bit, _)| self.cause & bit != 0)
            .map(|(_, name)| name)
            .collect::<Vec<_>>()
            .join("+")
    }
}

/// The callback's end.
pub struct Input {
    queue: Producer<f32>,
    marks: Producer<Gap>,
    channels: usize,
    shared: Arc<Shared>,
    window: u32,
    breaks: u32,
    accepted: u64,
    pending: Gap,
    /// Mean deviation of the origin, in nanoseconds.
    spread: i64,
    /// Blocks that came late for no known reason.
    held: Vec<f32>,
    late: Vec<Late>,
    memory: Option<Arc<Reserved>>,
}

/// A block held back: its samples, its time, and how late it was.
#[derive(Clone, Copy)]
struct Late {
    len: usize,
    time: i64,
    error: i64,
}

/// The recording thread's end.
pub struct Tap {
    queue: Consumer<f32>,
    marks: Consumer<Gap>,
    channels: usize,
    taken: u64,
    next: Option<Gap>,
    silence: u64,
    memory: Option<Arc<Reserved>>,
}

pub fn ring(frames: usize, channels: usize, shared: &Arc<Shared>) -> (Input, Tap) {
    let (mut queue, mut reader) = RingBuffer::new(frames * channels);
    // Touch every page now: a page fault in the callback costs time, and memory
    // the host does not have should be missed before the take, not during it.
    if let Ok(chunk) = queue.write_chunk(frames * channels) {
        chunk.commit_all();
    }
    if let Ok(chunk) = reader.read_chunk(frames * channels) {
        chunk.commit_all();
    }
    let (marks, holes) = RingBuffer::new(MARKS);
    (
        Input {
            queue,
            marks,
            channels,
            shared: shared.clone(),
            window: warmup(),
            breaks: 0,
            accepted: 0,
            pending: Gap::default(),
            spread: 0,
            held: Vec::with_capacity(HELD * channels),
            late: Vec::with_capacity(PROOF),
            memory: None,
        },
        Tap {
            queue: reader,
            marks: holes,
            channels,
            taken: 0,
            next: None,
            silence: 0,
            memory: None,
        },
    )
}

impl Input {
    /// Takes a block whose first frame was played at `time`.
    pub fn accept<T: SizedSample>(&mut self, data: &[T], time: i64)
    where
        f32: FromSample<T>,
    {
        let shared = self.shared.clone();
        if shared.fault.load(Relaxed) != 0 {
            return;
        }
        if !data.len().is_multiple_of(self.channels) {
            shared.fault.store(LOST, Relaxed);
            return;
        }
        let k = shared.rounds.load(Relaxed);
        let breaks = shared.breaks.load(Relaxed);
        let count = breaks.wrapping_sub(self.breaks);
        if count > 0 {
            self.release(true);
            self.breaks = breaks;
            // Before the first block there is nothing yet to interrupt.
            let cause = if k > 0 { XRUN } else { 0 };
            self.place(data, time, cause, None, count);
        } else {
            let frames = shared.frames.load(Relaxed) + (self.held.len() / self.channels) as u64;
            let error = self.measure(time, frames) - shared.origin.load(Relaxed);
            let late = k >= STEADY && error > self.step();
            if late && self.held.len() + data.len() <= self.held.capacity() {
                self.held.extend(data.iter().map(|s| s.to_sample::<f32>()));
                self.late.push(Late {
                    len: data.len(),
                    time,
                    error,
                });
                if self.late.len() == PROOF {
                    self.release(true);
                }
            } else {
                // One block on time clears those before it.
                self.release(late);
                self.place(data, time, 0, None, 0);
            }
        }
        shared.rounds.fetch_add(1, Relaxed);
    }

    /// How late a block must be to look like a loss. A noisy clock needs more.
    fn step(&self) -> i64 {
        STEP.max(self.spread * 8)
    }

    /// The loss that the blocks held back agree on, and how far they differ.
    fn verdict(&self) -> Option<(i64, i64)> {
        let errors = self.late.iter().map(|l| l.error);
        let (min, max) = (errors.clone().min()?, errors.max()?);
        // A lost piece delays all that follows by the same time. A backlog that is
        // being worked off does not. Scheduling only ever adds, so the least is
        // the closest.
        (self.late.len() > 1 && max - min <= self.step() / 2).then_some((min, max - min))
    }

    /// Lets go of the blocks held back, behind a hole if they prove one.
    fn release(&mut self, suspect: bool) {
        if self.late.is_empty() {
            return;
        }
        let mut loss = self.verdict().filter(|_| suspect);
        let held = std::mem::take(&mut self.held);
        let mut late = std::mem::take(&mut self.late);
        let mut rest = &held[..];
        for block in late.drain(..) {
            let (data, next) = rest.split_at(block.len);
            rest = next;
            let cause = if loss.is_some() { JUMP } else { 0 };
            self.place::<f32>(data, block.time, cause, loss.take(), 1);
        }
        // Back in place with their memory: the callback must not allocate.
        self.held = held;
        self.held.clear();
        self.late = late;
    }

    /// Where frame zero must have been, if this frame was played at `time`.
    fn measure(&self, time: i64, frame: u64) -> i64 {
        time - (i128::from(frame) * 1_000_000_000 / i128::from(self.shared.rate)) as i64
    }

    /// Puts a block on the timeline, after the hole that `cause` says is there.
    /// Its length and error come from `loss`, or else from the time of the block.
    fn place<T: SizedSample>(
        &mut self,
        data: &[T],
        time: i64,
        cause: u8,
        loss: Option<(i64, i64)>,
        count: u32,
    ) where
        f32: FromSample<T>,
    {
        let shared = self.shared.clone();
        let k = shared.rounds.load(Relaxed);
        let mut frames = shared.frames.load(Relaxed);
        if cause != 0 {
            // Frames went missing below us, and only the clock can tell how many.
            // Counting them here keeps origin where it was, so the resampler sees
            // no step and has nothing to stretch.
            let frames_in = |time: i64| {
                (i128::from(time) * i128::from(shared.rate) + 500_000_000) / 1_000_000_000
            };
            let missing = loss.map_or_else(
                || shared.frame_at(time).saturating_sub(frames),
                |(length, _)| frames_in(length) as u64,
            );
            let spread = frames_in(self.spread.max(loss.map_or(0, |l| l.1)));
            self.pending.add(missing, count, spread as u64, cause);
            frames += missing;
        }
        let measured = self.measure(time, frames);
        let old = shared.origin.load(Relaxed);
        if k > 0 {
            let error = measured - old;
            let step = self.step();
            if k >= STEADY && error < -step {
                shared.skew.fetch_max(-error, Relaxed);
            }
            // One bad timestamp must not drag the origin along.
            let error = error.clamp(-step, step);
            self.spread += (error.abs() - self.spread) / i64::from(k.min(32));
            shared
                .origin
                .store(blend(old, old + error, k, self.window), Relaxed);
        } else {
            shared.origin.store(measured, Relaxed);
        }
        let count = (data.len() / self.channels) as u64;
        shared.frames.store(frames + count, Relaxed);
        self.push(data, count);
    }

    fn push<T: SizedSample>(&mut self, data: &[T], count: u64)
    where
        f32: FromSample<T>,
    {
        // The last mark is kept for the gap that is still open at the end.
        let marked = self.pending == Gap::default() || self.marks.slots() > 1;
        if !marked || self.queue.slots() < data.len() {
            self.pending.add(count, 1, 0, OVERFLOW);
            return;
        }
        // The mark goes first, so whoever sees the block sees the hole before it.
        self.mark();
        if let Ok(chunk) = self.queue.write_chunk_uninit(data.len()) {
            chunk.fill_from_iter(data.iter().map(|s| s.to_sample::<f32>()));
            self.accepted += count;
        }
    }

    fn mark(&mut self) {
        if self.pending != Gap::default() {
            self.pending.at = self.accepted;
            let _ = self.marks.push(std::mem::take(&mut self.pending));
        }
    }

    pub fn build(self, device: &Device, config: &SupportedStreamConfig) -> Result<Stream> {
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
        let shared = self.shared.clone();
        Ok(Stream::new(|filter| {
            device.build_input_stream(
                buffered(config),
                move |data: &[T], info| {
                    crate::backend::urgent();
                    let ts = info.timestamp();
                    let age = ts.callback.duration_since(ts.capture).as_nanos() as i64;
                    self.accept(data, self.shared.since() - age);
                },
                // This runs before cpal restarts the stream, so every microsecond
                // here is lost audio: count, and leave the reporting to the reader.
                filter.errors(move |e| match e.kind() {
                    // cpal calls prepare() itself after an overrun and carries on
                    // (host/alsa/mod.rs, the ErrorKind::Xrun branch), so the stream
                    // stays alive.
                    cpal::ErrorKind::Xrun | cpal::ErrorKind::DeviceChanged => {
                        shared.breaks.fetch_add(1, Relaxed);
                    }
                    // the device is gone, there is nothing to continue with
                    _ => shared.fault.store(LOST, Relaxed),
                }),
                None,
            )
        })?)
    }
}

impl Drop for Input {
    /// The stream has ended. Whatever was missing at that point has no block
    /// after it to carry the mark.
    fn drop(&mut self) {
        if self.verdict().is_none() && !self.late.is_empty() {
            // Something may be missing here, but one late block proves neither that
            // nor how much. Say so, and invent no silence.
            self.pending.add(0, 1, 0, JUMP);
            self.pending.open = true;
        }
        self.release(true);
        let breaks = self.shared.breaks.load(Relaxed);
        if breaks != self.breaks && self.accepted > 0 {
            self.pending
                .add(0, breaks.wrapping_sub(self.breaks), 0, XRUN);
            self.pending.open = true;
        }
        self.mark();
    }
}

impl Tap {
    pub fn started(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Whether less than half of the ring is waiting.
    pub fn roomy(&self) -> bool {
        self.queue.slots() < self.queue.buffer().capacity() / 2
    }

    /// Frames ready to read, silence included.
    pub fn ready(&mut self) -> u64 {
        let received = (self.queue.slots() / self.channels) as u64;
        let mut total = self.silence + received + self.next.map_or(0, |g| g.frames);
        let marks = self.marks.slots();
        if let Ok(chunk) = self.marks.read_chunk(marks) {
            let (a, b) = chunk.as_slices();
            total += a.iter().chain(b).map(|g| g.frames).sum::<u64>();
        }
        total
    }

    /// Fills `out` up to `max` frames. Gaps come with the frame of `out` they
    /// start at.
    pub fn read(&mut self, max: usize, out: &mut Vec<f32>, gaps: &mut Vec<(usize, Gap)>) -> usize {
        let n = self.channels;
        loop {
            let done = out.len() / n;
            let left = max - done;
            if left == 0 {
                return done;
            }
            if self.silence > 0 {
                let count = self.silence.min(left as u64);
                out.resize(out.len() + count as usize * n, 0.);
                self.silence -= count;
                continue;
            }
            // Look at the queue before the marks: a mark is written before the
            // block that follows it.
            let mut count = (self.queue.slots() / n).min(left);
            if self.next.is_none() {
                self.next = self.marks.pop().ok();
            }
            if let Some(gap) = self.next {
                if gap.at == self.taken {
                    gaps.push((done, gap));
                    self.silence = gap.frames;
                    self.next = None;
                    continue;
                }
                count = count.min((gap.at - self.taken) as usize);
            }
            if count == 0 {
                return done;
            }
            if let Ok(chunk) = self.queue.read_chunk(count * n) {
                let (a, b) = chunk.as_slices();
                out.extend_from_slice(a);
                out.extend_from_slice(b);
                chunk.commit_all();
            }
            self.taken += count as u64;
        }
    }
}

/// Tells a dead input from a busy recorder.
///
/// Only the callback counter is evidence, and only time this thread was around
/// to see it stand still: a recorder held up for ten seconds knows nothing about
/// the input yet.
pub struct Watch {
    rounds: u32,
    idle: Duration,
    checked: Instant,
}

impl Watch {
    pub fn new(now: Instant) -> Self {
        Self {
            rounds: 0,
            idle: Duration::ZERO,
            checked: now,
        }
    }

    pub fn stalled(&mut self, rounds: u32, now: Instant) -> bool {
        let step = now.saturating_duration_since(self.checked);
        self.checked = now;
        if rounds != self.rounds {
            self.rounds = rounds;
            self.idle = Duration::ZERO;
        } else {
            self.idle += step.min(Duration::from_millis(250));
        }
        self.idle >= TIMEOUT
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// One device, driven by hand on a clock of its own.
    pub struct Device {
        pub input: Input,
        pub shared: Arc<Shared>,
        pub played: u64,
        channels: usize,
        start: i64,
    }

    impl Device {
        pub fn new(epoch: Instant, frames: usize, channels: usize, start: i64) -> (Self, Tap) {
            let shared = Shared::new(epoch, 48000);
            let (input, tap) = ring(frames, channels, &shared);
            let device = Self {
                input,
                shared,
                played: 0,
                channels,
                start,
            };
            (device, tap)
        }

        /// Plays a block. Each sample carries its frame number, scaled.
        pub fn play(&mut self, count: u64, value: impl Fn(u64) -> f32) {
            let data: Vec<f32> = (self.played..self.played + count)
                .flat_map(|f| std::iter::repeat_n(value(f), self.channels))
                .collect();
            let time = self.start + (self.played as i128 * 1_000_000_000 / 48000) as i64;
            self.input.accept(&data, time);
            self.played += count;
        }

        /// Loses frames in the driver, the way an overrun does.
        pub fn xrun(&mut self, count: u64) {
            self.shared.breaks.fetch_add(1, Relaxed);
            self.played += count;
        }
    }

    fn number(f: u64) -> f32 {
        (f + 1) as f32
    }

    fn all(tap: &mut Tap, max: usize) -> (Vec<f32>, Vec<(u64, Gap)>) {
        let (mut out, mut gaps) = (vec![], vec![]);
        loop {
            let (mut part, mut found) = (vec![], vec![]);
            let base = (out.len() / tap.channels) as u64;
            if tap.read(max, &mut part, &mut found) == 0 && found.is_empty() {
                return (out, gaps);
            }
            out.extend(part);
            gaps.extend(found.into_iter().map(|(i, g)| (base + i as u64, g)));
        }
    }

    /// Every frame that survived sits at its own number, holes are silent.
    fn check(out: &[f32], holes: &[(u64, u64)]) {
        for (i, s) in out.as_chunks::<2>().0.iter().enumerate() {
            let i = i as u64;
            let lost = holes.iter().any(|&(a, n)| (a..a + n).contains(&i));
            assert_eq!(*s, [if lost { 0. } else { number(i) }; 2], "frame {i}");
        }
    }

    #[test]
    fn repeated_overflow_keeps_every_later_frame_in_place() {
        // A ring that is no multiple of the block, so blocks cross its end.
        let (mut device, mut tap) = Device::new(Instant::now(), 250, 2, 0);
        let (mut out, mut gaps) = (vec![], vec![]);
        for _ in 0..7 {
            for _ in 0..5 {
                device.play(64, number);
            }
            let base = out.len() as u64 / 2;
            let (part, found) = all(&mut tap, 50);
            out.extend(part);
            gaps.extend(found.into_iter().map(|(i, g)| (base + i, g)));
        }
        let shared = device.shared.clone();
        drop(device);
        let base = out.len() as u64 / 2;
        let (part, found) = all(&mut tap, 50);
        out.extend(part);
        gaps.extend(found.into_iter().map(|(i, g)| (base + i, g)));
        // Three blocks of five fit each time, and the last hole has no successor.
        let holes: Vec<_> = gaps.iter().map(|(at, g)| (*at, g.frames)).collect();
        assert_eq!(
            holes,
            (0..7).map(|i| (i * 320 + 192, 128)).collect::<Vec<_>>()
        );
        assert!(gaps.iter().all(|(_, g)| !g.estimated() && g.count == 2));
        assert_eq!(out.len() / 2, 7 * 320);
        assert_eq!(shared.frames.load(Relaxed), 7 * 320);
        assert_eq!(shared.fault.load(Relaxed), 0);
        check(&out, &holes);
    }

    #[test]
    fn an_xrun_is_measured_by_the_clock_even_while_warming_up() {
        for before in [1, 5, 100] {
            let (mut device, mut tap) = Device::new(Instant::now(), 48000 * 20, 2, 7_000_000);
            for _ in 0..before {
                device.play(4096, number);
            }
            device.xrun(8192);
            device.play(4096, number);
            // A series without a single block in between is one hole.
            device.xrun(100);
            device.xrun(200);
            device.play(4096, number);
            let origin = device.shared.origin.load(Relaxed);
            drop(device);
            let (out, gaps) = all(&mut tap, 1000);
            let holes: Vec<_> = gaps.iter().map(|(at, g)| (*at, g.frames)).collect();
            let first = before * 4096;
            assert_eq!(holes, [(first, 8192), (first + 12288, 300)]);
            assert_eq!(gaps[1].1.count, 2);
            assert!(gaps.iter().all(|(_, g)| g.estimated()));
            check(&out, &holes);
            // No step is left for the resampler to stretch away.
            assert!((origin - 7_000_000).abs() < 1000, "origin {origin}");
        }
    }

    #[test]
    fn a_noisy_clock_does_not_add_up_over_a_series_of_xruns() {
        let (mut device, mut tap) = Device::new(Instant::now(), 48000 * 20, 2, 0);
        let mut noise = 0i64;
        for i in 0..200 {
            noise = (noise * 7919 + 104_729) % 1_000_003;
            device.start = noise % 1_000_000 - 500_000;
            if i % 10 == 9 {
                device.xrun(512);
            }
            device.play(1024, |_| 0.5);
        }
        let counted = device.shared.frames.load(Relaxed);
        let error = counted as i64 - device.played as i64;
        eprintln!("20 xruns, clock noise +-0.5 ms: off by {error} frames");
        assert!(error.abs() <= 48, "off by {error} frames");
        drop(device);
        let (_, gaps) = all(&mut tap, 4096);
        assert!(gaps.iter().all(|(_, g)| g.spread > 0));
    }

    #[test]
    fn the_moment_of_an_event_is_finer_than_a_period() {
        let (mut device, _tap) = Device::new(Instant::now(), 48000, 2, 0);
        for _ in 0..4 {
            device.play(4096, number);
        }
        assert_eq!(device.shared.frame_at(100_000_000), 4800);
        device.xrun(4096);
        device.play(4096, number);
        assert_eq!(device.shared.frame_at(500_000_000), 24000);
    }

    #[test]
    fn running_out_of_marks_joins_gaps_but_loses_no_frame() {
        let (mut device, mut tap) = Device::new(Instant::now(), 48000, 2, 0);
        let gaps = MARKS as u64 + 300;
        for _ in 0..gaps {
            device.play(8, number);
            device.xrun(8);
        }
        let played = device.played;
        drop(device);
        let (out, found) = all(&mut tap, 4096);
        // Past the last free slot everything becomes one hole. The overrun after
        // the last block has no successor to measure it by.
        assert_eq!(found.len(), MARKS);
        let (last, before) = found.split_last().unwrap();
        assert!(before.iter().all(|(_, g)| g.length() == Some(8)));
        assert_eq!(last.1.length(), None);
        assert_eq!(out.len() as u64 / 2, played - 8);
        let holes: Vec<_> = found.iter().map(|(at, g)| (*at, g.frames)).collect();
        check(&out, &holes);
    }

    #[test]
    fn an_overrun_with_nothing_after_it_has_no_length() {
        let (mut device, mut tap) = Device::new(Instant::now(), 48000, 2, 0);
        device.play(480, number);
        device.xrun(480);
        drop(device);
        let (out, gaps) = all(&mut tap, 4096);
        assert_eq!(out.len() / 2, 480);
        assert_eq!((gaps.len(), gaps[0].0, gaps[0].1.length()), (1, 480, None));
    }

    /// The reader takes the queue and the marks at different moments. Whatever
    /// the writer does in between, a mark must never arrive after its block.
    #[test]
    fn marks_keep_up_with_blocks_across_threads() {
        let (mut device, mut tap) = Device::new(Instant::now(), 700, 2, 0);
        let writer = thread::spawn(move || {
            for i in 0..60_000u64 {
                device.play(1 + i % 61, |f| (f % 65_536 + 1) as f32);
                if i % 7 == 0 {
                    device.xrun(i % 90);
                }
            }
            device.played
        });
        let (mut at, mut holes) = (0u64, 0u64);
        loop {
            let ended = writer.is_finished();
            let (mut out, mut gaps) = (vec![], vec![]);
            let count = tap.read(97, &mut out, &mut gaps);
            holes += gaps.iter().map(|(_, g)| g.frames).sum::<u64>();
            for s in out.as_chunks::<2>().0 {
                assert!(s[0] == 0. || s[0] == (at % 65_536 + 1) as f32, "frame {at}");
                at += 1;
            }
            if ended && count == 0 {
                break;
            }
        }
        assert!(holes > 0);
        assert!(writer.join().unwrap() - at < 90);
    }

    /// What an overrun leaves behind at once, and after a minute of drift.
    #[test]
    fn a_drifting_clock_costs_microseconds_not_periods() {
        for ppm in [-100i64, 100] {
            let (mut device, _tap) = Device::new(Instant::now(), 48000, 2, 0);
            let start = |played: u64| played as i64 * 1_000_000 / 48 * ppm / 1_000_000 / 1000;
            let run = |device: &mut Device, blocks: u32| {
                for _ in 0..blocks {
                    device.start = start(device.played * 1000);
                    device.play(512, |_| 0.);
                }
            };
            run(&mut device, 5625);
            device.xrun(4096);
            run(&mut device, 1);
            let error = |d: &Device| d.shared.frames.load(Relaxed) as i64 - d.played as i64;
            let first = error(&device);
            run(&mut device, 5625);
            let later = error(&device);
            eprintln!("{ppm} ppm: {first} frames at once, {later} after a minute");
            assert!(first.abs() <= 2 && later == first);
        }
    }

    #[test]
    fn a_loss_the_driver_did_not_report_is_found() {
        for (blocks, after) in [(5, 5), (100, 100), (100, 2)] {
            let (mut device, mut tap) = Device::new(Instant::now(), 48000 * 5, 2, 0);
            for _ in 0..blocks {
                device.play(512, number);
            }
            device.played += 24_000;
            for _ in 0..after {
                device.play(512, number);
            }
            let end = device.played;
            drop(device);
            let (out, gaps) = all(&mut tap, 4096);
            assert_eq!(gaps.len(), 1);
            assert_eq!(
                (gaps[0].0, gaps[0].1.length()),
                (blocks * 512, Some(24_000))
            );
            assert_eq!(gaps[0].1.cause(), "unreported");
            assert_eq!(out.len() as u64 / 2, end);
            check(&out, &[(blocks * 512, 24_000)]);
        }
    }

    #[test]
    fn one_late_block_at_the_end_keeps_its_sound_and_adds_no_silence() {
        // A bad timestamp and a loss look the same here, so neither gets a length.
        for lost in [0, 4800] {
            let (mut device, mut tap) = Device::new(Instant::now(), 48000, 1, 0);
            for _ in 0..10 {
                device.play(512, number);
            }
            device.start = 100_000_000 - lost as i64 * 1_000_000_000 / 48000;
            device.played += lost;
            device.play(512, |_| 0.5);
            drop(device);
            assert_eq!(tap.ready(), 5632);
            let (out, gaps) = all(&mut tap, 4096);
            assert_eq!(out.len(), 5632);
            assert!(out[5120..].iter().all(|s| *s == 0.5));
            assert_eq!((gaps.len(), gaps[0].0, gaps[0].1.length()), (1, 5120, None));
        }
    }

    #[test]
    fn a_short_loss_is_found_down_to_the_threshold() {
        // 480 frames are 10 ms.
        for (lost, found) in [(1920, true), (500, true), (460, false)] {
            let (mut device, mut tap) = Device::new(Instant::now(), 96000, 1, 0);
            for _ in 0..10 {
                device.play(512, number);
            }
            device.played += lost;
            for _ in 0..100 {
                device.play(512, number);
            }
            // An event goes by the same clock, before and after.
            let time = device.played as i64 * 1_000_000_000 / 48000;
            let stamp = device.shared.frame_at(time);
            let end = device.played;
            drop(device);
            let (out, gaps) = all(&mut tap, 4096);
            if found {
                assert_eq!(gaps.len(), 1);
                assert_eq!((gaps[0].0, gaps[0].1.length()), (5120, Some(lost)));
                assert_eq!(out.len() as u64, end);
                assert!(stamp.abs_diff(end) <= 1);
                for (i, s) in out.iter().enumerate() {
                    let i = i as u64;
                    let hole = (5120..5120 + lost).contains(&i);
                    assert_eq!(*s, if hole { 0. } else { number(i) }, "frame {i}");
                }
            } else {
                assert!(gaps.is_empty());
                assert_eq!(out.len() as u64, end - lost);
            }
        }
    }

    #[test]
    fn jitter_and_a_shrinking_backlog_are_no_loss() {
        let mut jitter = 1u32;
        for case in 0..2 {
            let (mut device, mut tap) = Device::new(Instant::now(), 480_000, 1, 0);
            for i in 0..790i64 {
                jitter = jitter.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                device.start = match case {
                    // Up to 8 ms, and now and then a much later block.
                    0 if i % 50 == 49 => 60_000_000,
                    0 => i64::from(jitter >> 9),
                    // 100 ms late, catching up by 8 ms with every block.
                    _ => (100 - (i % 200) * 8).max(0) * 1_000_000,
                };
                device.play(512, number);
            }
            drop(device);
            let (out, gaps) = all(&mut tap, 4096);
            assert!(gaps.is_empty(), "case {case}: {gaps:?}");
            assert_eq!(out.len(), 790 * 512);
        }
    }

    #[test]
    fn one_bad_timestamp_puts_no_hole_into_the_audio() {
        for error in [-80_000_000, 80_000_000] {
            let (mut device, mut tap) = Device::new(Instant::now(), 48000, 2, 0);
            for i in 0..60 {
                device.start = if i == 40 { error } else { 0 };
                device.play(512, number);
            }
            assert!(device.shared.origin.load(Relaxed).abs() < 2_000_000);
            drop(device);
            let (out, gaps) = all(&mut tap, 4096);
            assert!(gaps.is_empty());
            assert_eq!(out.len() / 2, 60 * 512);
            check(&out, &[]);
        }
    }

    #[test]
    fn inputs_connecting_at_once_stay_within_the_budget() {
        static POOL: AtomicUsize = AtomicUsize::new(0);
        const LIMIT: usize = 1000;
        let recording = Reserved::take(&POOL, LIMIT, 300, 100).unwrap();
        for _ in 0..50 {
            let start = std::sync::Barrier::new(16);
            let taken: Vec<_> = thread::scope(|s| {
                let threads: Vec<_> = (0..16)
                    .map(|_| {
                        s.spawn(|| {
                            start.wait();
                            let taken = Reserved::take(&POOL, LIMIT, 250, 100);
                            assert!(POOL.load(Relaxed) <= LIMIT);
                            taken
                        })
                    })
                    .collect();
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
            // 700 are left: twice 250, then the remaining 200, and no more.
            let mut sizes: Vec<_> = taken.iter().flatten().map(|r| r.bytes).collect();
            sizes.sort();
            assert_eq!(sizes, [200, 250, 250]);
            assert_eq!(POOL.load(Relaxed), LIMIT);
            drop(taken);
            assert_eq!(POOL.load(Relaxed), recording.bytes);
        }
        let most = Reserved::take(&POOL, LIMIT, 650, 100).unwrap();
        assert!(Reserved::take(&POOL, LIMIT, 250, 100).is_err());
        assert_eq!(POOL.load(Relaxed), 950);
        // Reconnecting gets the place the lost connection gave up.
        drop(most);
        assert_eq!(Reserved::take(&POOL, LIMIT, 650, 100).unwrap().bytes, 650);
        assert_eq!(POOL.load(Relaxed), 300);
    }

    #[test]
    fn memory_stays_reserved_until_both_ends_are_gone() {
        static POOL: AtomicUsize = AtomicUsize::new(0);
        let shared = Shared::new(Instant::now(), 48000);
        let (mut input, mut tap) = ring(1000, 2, &shared);
        let memory = Arc::new(Reserved::take(&POOL, 9000, 8000, 8000).unwrap());
        input.memory = Some(memory.clone());
        tap.memory = Some(memory);
        drop(input);
        assert_eq!(POOL.load(Relaxed), 8000);
        drop(tap);
        assert_eq!(POOL.load(Relaxed), 0);
    }

    #[test]
    fn only_a_silent_input_counts_as_lost() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut watch = Watch::new(start);
        assert!(!watch.stalled(1, at(10)));
        // The recorder was away for a minute, the input was not.
        assert!(!watch.stalled(700, at(60_000)));
        // Both were away, as after a suspended process.
        assert!(!watch.stalled(700, at(120_000)));
        let mut dead = None;
        for ms in (120_002..130_000).step_by(2) {
            if watch.stalled(700, at(ms)) {
                dead = Some(ms);
                break;
            }
        }
        assert!((124_000..=125_010).contains(&dead.unwrap()), "{dead:?}");
    }
}
