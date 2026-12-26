//! Project metadata and durable media, on a thread of their own.
//!
//! Neither SQLite nor fsync may hold up capture: a busy database or a slow card
//! costs this thread time and nobody else. Callers only queue a job.

use crate::audio::{Format, Segment};
use crate::recovery::Prefix;
use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Local};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// How often open media reaches the disk. A power cut costs at most this, the
/// WavPack block being filled, and the time the disk takes to sync.
const SYNC: Duration = Duration::from_secs(1);
/// Memory that jobs waiting for a busy database may take, in bytes.
const BACKLOG: usize = 64 * 1024 * 1024;
/// How long finishing waits for somebody else's lock on the database.
const PATIENCE: Duration = Duration::from_secs(30);

pub(crate) struct MidiRow {
    pub segment: i64,
    pub frame: u64,
    pub port: String,
    pub message: Vec<u8>,
}

enum Job {
    Open {
        id: i64,
        started: String,
        device: String,
        path: String,
        start: u64,
        opened: Instant,
        /// Taken by the store thread as soon as it sees the job.
        file: Option<Media>,
    },
    /// Without a count, take what the file itself proves.
    Close {
        id: i64,
        frames: Option<u64>,
    },
    Event {
        id: i64,
        segment: Option<i64>,
        frame: u64,
        kind: String,
        data: String,
    },
    Amend {
        id: i64,
        data: String,
    },
    Midi(Vec<MidiRow>),
    TakeStart {
        id: i64,
        segment: i64,
        frame: u64,
    },
    TakeEnd {
        id: i64,
        frame: u64,
    },
    Precision(u8),
    Check(mpsc::Sender<()>),
    Finish {
        frames: u64,
        failure: Option<String>,
    },
    Quit,
}

impl Job {
    /// Rough size in memory. The rows of a batch count one by one.
    fn cost(&self) -> usize {
        256 + match self {
            Job::Event { kind, data, .. } => kind.len() + data.len(),
            Job::Amend { data, .. } => data.len(),
            Job::Midi(rows) => rows
                .iter()
                .map(|r| 128 + r.port.len() + r.message.len())
                .sum(),
            _ => 0,
        }
    }

    /// Jobs that end something already on record. There are few of them, and
    /// refusing one would damage what was accepted before.
    fn closing(&self) -> bool {
        matches!(
            self,
            Job::Close { .. }
                | Job::TakeEnd { .. }
                | Job::Amend { .. }
                | Job::Finish { .. }
                | Job::Quit
        )
    }
}

struct Media {
    /// Shares its offset with the encoder, so it may sync but never seek.
    sync: File,
    reader: File,
    prefix: Prefix,
}

struct State {
    dir: PathBuf,
    /// Bytes in jobs that are not committed yet.
    backlog: AtomicUsize,
    limit: usize,
    epoch: Instant,
    /// When everything was last durable, in milliseconds since the epoch.
    saved: AtomicU64,
    broken: AtomicBool,
    failure: Mutex<Option<String>>,
    space: AtomicU64,
    frames: AtomicU64,
    segments: AtomicI64,
    events: AtomicI64,
    takes: AtomicI64,
    folders: Mutex<Vec<(String, String)>>,
    /// Seconds by which a test has set the clock.
    #[cfg(test)]
    shift: AtomicI64,
}

impl State {
    fn wall(&self) -> DateTime<Local> {
        let now = Local::now();
        #[cfg(test)]
        let now = now + chrono::Duration::seconds(self.shift.load(Relaxed));
        now
    }
}

#[derive(Clone)]
pub struct Store {
    tx: Sender<Job>,
    state: Arc<State>,
}

/// Lies next to a new media file until its row is committed. If the recorder
/// dies in between, this is what recovery finds the file by.
pub(crate) struct Claim {
    pub id: i64,
    pub started: String,
    pub device: String,
    pub path: String,
    pub start: u64,
}

impl Claim {
    pub const SUFFIX: &str = ".open";

    fn write(&self, dir: &Path) -> Result<()> {
        let Self {
            id,
            started,
            device,
            path,
            start,
        } = self;
        let data = serde_json::json!([id, started, device, path, start]);
        std::fs::write(claim_path(dir, path), data.to_string())?;
        Ok(())
    }

    pub fn read(file: &Path) -> Result<Self> {
        let (id, started, device, path, start) = serde_json::from_slice(&std::fs::read(file)?)?;
        Ok(Self {
            id,
            started,
            device,
            path,
            start,
        })
    }
}

pub(crate) fn claim_path(dir: &Path, path: &str) -> PathBuf {
    dir.join(format!("{path}{}", Claim::SUFFIX))
}

/// Makes the names in a directory durable, where the filesystem can do that.
/// Windows does not open a directory as a file. NTFS keeps names in its journal.
fn sync_dir(dir: &Path) -> Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    use std::io::ErrorKind::{InvalidInput, Unsupported};
    match File::open(dir)?.sync_all() {
        Err(e) if !matches!(e.kind(), InvalidInput | Unsupported) => Err(e.into()),
        _ => Ok(()),
    }
}

/// Ends the thread. Dropped without finish(), it leaves the project active, the
/// way a crash would.
pub(crate) struct Owner {
    tx: Sender<Job>,
    worker: Option<JoinHandle<Result<()>>>,
}

pub(crate) fn start(db: Connection, dir: &Path, frames: u64) -> Result<(Store, Owner)> {
    start_with(db, dir, frames, BACKLOG)
}

fn start_with(db: Connection, dir: &Path, frames: u64, limit: usize) -> Result<(Store, Owner)> {
    // Short, because media is not synced while SQLite waits. A busy database is
    // simply tried again.
    db.busy_timeout(Duration::from_millis(500))?;
    let last = |table: &str| -> Result<AtomicI64> {
        Ok(AtomicI64::new(db.query_row(
            &format!("SELECT coalesce(max(id),0) FROM {table}"),
            [],
            |r| r.get(0),
        )?))
    };
    let state = Arc::new(State {
        dir: dir.to_owned(),
        backlog: AtomicUsize::new(0),
        limit,
        epoch: Instant::now(),
        saved: AtomicU64::new(0),
        broken: AtomicBool::new(false),
        failure: Mutex::default(),
        space: AtomicU64::new(fs2::available_space(dir)?),
        frames: AtomicU64::new(frames),
        segments: last("segments")?,
        events: last("events")?,
        takes: last("takes")?,
        folders: Mutex::new(crate::project::folders(&db)?),
        #[cfg(test)]
        shift: AtomicI64::new(0),
    });
    let (tx, rx) = mpsc::channel();
    let shared = state.clone();
    let worker = std::thread::Builder::new()
        .name("store".into())
        .spawn(move || work(db, rx, &shared))?;
    Ok((
        Store {
            tx: tx.clone(),
            state,
        },
        Owner {
            tx,
            worker: Some(worker),
        },
    ))
}

impl Store {
    fn send(&self, job: Job) -> Result<()> {
        let cost = job.cost();
        if !job.closing() && self.state.backlog.load(Relaxed) + cost > self.state.limit {
            // Capture ends here, but everything accepted so far stays queued and
            // is still saved.
            self.fail("Project database is too slow");
            bail!("Project database is too slow");
        }
        self.state.backlog.fetch_add(cost, Relaxed);
        self.tx.send(job).map_err(|_| anyhow!("Project is closed"))
    }

    /// Storage every input depends on is gone: capture as a whole has to end.
    pub fn fail(&self, reason: &str) {
        fail(&self.state, reason);
    }

    pub fn failure(&self) -> Option<String> {
        if !self.state.broken.load(Relaxed) {
            return None;
        }
        self.state.failure.lock().unwrap().clone()
    }

    /// Free bytes, as of the last sync.
    pub fn space(&self) -> u64 {
        self.state.space.load(Relaxed)
    }

    /// How long ago the whole project was last durable.
    pub fn age(&self) -> Duration {
        let saved = Duration::from_millis(self.state.saved.load(Relaxed));
        self.state.epoch.elapsed().saturating_sub(saved)
    }

    pub fn dir(&self) -> &Path {
        &self.state.dir
    }

    pub(crate) fn position(&self, frame: u64) {
        self.state.frames.store(frame, Relaxed);
    }

    /// Starts a media file whose first frame sits at `start` on the timeline.
    pub fn open(
        &self,
        name: &str,
        device: &str,
        format: Format,
        start: u64,
    ) -> Result<(i64, Segment)> {
        let started = crate::project::stamp();
        let folder =
            crate::project::assign_folder(&mut self.state.folders.lock().unwrap(), device, name);
        let (segment, path) =
            crate::project::create_segment(&self.state.dir, &started, &folder, format)?;
        let file = Media {
            sync: segment.handle()?,
            reader: File::open(self.state.dir.join(&path))?,
            prefix: Prefix::default(),
        };
        let id = self.state.segments.fetch_add(1, Relaxed) + 1;
        let claim = Claim {
            id,
            started: started.clone(),
            device: device.to_owned(),
            path: path.clone(),
            start,
        };
        claim.write(&self.state.dir)?;
        self.send(Job::Open {
            id,
            started,
            device: device.to_owned(),
            path,
            start,
            opened: Instant::now(),
            file: Some(file),
        })?;
        Ok((id, segment))
    }

    pub fn close(&self, id: i64, frames: Option<u64>) -> Result<()> {
        self.send(Job::Close { id, frames })
    }

    pub fn event(&self, segment: Option<i64>, frame: u64, kind: &str, data: &str) -> Result<i64> {
        let id = self.state.events.fetch_add(1, Relaxed) + 1;
        self.send(Job::Event {
            id,
            segment,
            frame,
            kind: kind.to_owned(),
            data: data.to_owned(),
        })?;
        Ok(id)
    }

    /// Replaces the data of an event, once its end is known.
    pub fn amend(&self, id: i64, data: &str) -> Result<()> {
        self.send(Job::Amend {
            id,
            data: data.to_owned(),
        })
    }

    pub(crate) fn midi(&self, rows: Vec<MidiRow>) -> Result<()> {
        self.send(Job::Midi(rows))
    }

    pub(crate) fn take_start(&self, segment: i64, frame: u64) -> Result<i64> {
        let id = self.state.takes.fetch_add(1, Relaxed) + 1;
        self.send(Job::TakeStart { id, segment, frame })?;
        Ok(id)
    }

    pub(crate) fn take_end(&self, id: i64, frame: u64) -> Result<()> {
        self.send(Job::TakeEnd { id, frame })
    }

    pub(crate) fn precision(&self, bits: u8) -> Result<()> {
        self.send(Job::Precision(bits))
    }

    /// Waits until everything queued so far is durable.
    pub fn check(&self) -> Result<()> {
        let (tx, rx) = mpsc::channel();
        self.send(Job::Check(tx))?;
        rx.recv()
            .map_err(|_| anyhow!(self.failure().unwrap_or("Project is closed".into())))
    }
}

impl Owner {
    pub fn finish(mut self, frames: u64, failure: Option<String>) -> Result<()> {
        let _ = self.tx.send(Job::Finish { frames, failure });
        self.join()
    }

    fn join(&mut self) -> Result<()> {
        self.worker.take().map_or(Ok(()), |w| {
            w.join()
                .unwrap_or_else(|_| Err(anyhow!("Project database thread failed")))
        })
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if self.worker.is_some() {
            let _ = self.tx.send(Job::Quit);
            let _ = self.join();
        }
    }
}

fn fail(state: &State, reason: &str) {
    state
        .failure
        .lock()
        .unwrap()
        .get_or_insert_with(|| reason.to_owned());
    state.broken.store(true, Relaxed);
}

struct Open {
    id: i64,
    path: String,
    media: Media,
    /// Frames known to be on the disk, until the database knows it too.
    synced: Option<u64>,
    closed: bool,
}

impl Open {
    /// Media first, metadata second: the database never claims frames that are
    /// not on the disk yet.
    fn sync(&mut self, frames: Option<u64>) -> Result<()> {
        let media = &mut self.media;
        let frames = match frames {
            Some(n) => n,
            None => {
                media.prefix.scan(&mut media.reader)?;
                media.prefix.frames
            }
        };
        media.sync.sync_all()?;
        self.synced = Some(frames);
        Ok(())
    }
}

/// Somebody else holds the database. Nothing is lost, it only takes longer.
fn busy(e: &anyhow::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
    e.downcast_ref::<rusqlite::Error>()
        .and_then(rusqlite::Error::sqlite_error_code)
        .is_some_and(|code| matches!(code, DatabaseBusy | DatabaseLocked))
}

/// Keeps the start times of this session right when somebody sets the clock.
///
/// Audio never looks at the time of day. It only says when the session began,
/// and a clock that was wrong then can be corrected while it lasts.
struct Starts {
    /// Every file of the session, and when it was opened.
    files: Vec<(i64, Instant)>,
    /// When the store started, by the clock the rows were written with.
    epoch: DateTime<Local>,
}

impl Starts {
    /// Rows count in seconds, so a smaller step changes nothing.
    const STEP: i64 = 1000;

    /// The epoch by the clock as it is now, if that has moved.
    fn moved(&self, state: &State) -> Option<DateTime<Local>> {
        let epoch = state.wall() - state.epoch.elapsed();
        let step = (epoch - self.epoch).num_milliseconds().abs();
        (step >= Self::STEP).then_some(epoch)
    }

    fn correct(&self, tx: &Transaction, epoch: DateTime<Local>, state: &State) -> Result<()> {
        for (id, opened) in &self.files {
            let started = epoch + opened.saturating_duration_since(state.epoch);
            tx.execute(
                "UPDATE segments SET started=?1 WHERE id=?2",
                params![crate::project::stamp_at(started), id],
            )?;
        }
        Ok(())
    }
}

fn work(mut db: Connection, rx: Receiver<Job>, state: &State) -> Result<()> {
    let mut files: Vec<Open> = Vec::new();
    let mut starts = Starts {
        files: Vec::new(),
        epoch: state.wall() - state.epoch.elapsed(),
    };
    // Jobs stay here until a commit has them.
    let mut pending: Vec<Job> = Vec::new();
    let mut dead = false;
    let mut tick = Instant::now() + SYNC;
    loop {
        let first = match rx.recv_timeout(tick.saturating_duration_since(Instant::now())) {
            Ok(job) => Some(job),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let mut end = None;
        let mut due = Instant::now() >= tick;
        for mut job in first.into_iter().chain(rx.try_iter()) {
            let prepared = match &mut job {
                Job::Open {
                    id,
                    path,
                    file,
                    opened,
                    ..
                } => {
                    starts.files.push((*id, *opened));
                    let path = path.clone();
                    let synced = register(&state.dir, &path);
                    files.extend(file.take().map(|media| Open {
                        id: *id,
                        path,
                        media,
                        synced: None,
                        closed: false,
                    }));
                    synced
                }
                Job::Close { id, frames } => match files.iter_mut().find(|f| f.id == *id) {
                    Some(file) => {
                        file.closed = true;
                        file.sync(*frames)
                    }
                    None => Ok(()),
                },
                _ => Ok(()),
            };
            if let Err(e) = prepared {
                fail(state, &format!("Cannot save the audio: {e}"));
            }
            due |= matches!(job, Job::Check(_));
            if matches!(job, Job::Finish { .. } | Job::Quit) {
                end = Some(job);
                break;
            }
            pending.push(job);
        }
        if due {
            for file in files.iter_mut().filter(|f| !f.closed) {
                if let Err(e) = file.sync(None) {
                    fail(state, &format!("Cannot save the audio: {e}"));
                }
            }
            if let Ok(space) = fs2::available_space(&state.dir) {
                state.space.store(space, Relaxed);
            }
            tick = Instant::now() + SYNC;
        }
        let deadline = Instant::now() + PATIENCE;
        let saved = loop {
            // A database that failed for good gets one more chance at the end.
            if dead && end.is_none() {
                break Ok(());
            }
            let due = due || end.is_some();
            match save(&mut db, &mut pending, &mut files, &mut starts, state, due) {
                Err(e) if busy(&e) && end.is_some() && Instant::now() < deadline => (),
                result => break result,
            }
        };
        if let Err(e) = &saved {
            // Whoever waits for durability has to hear that there is none.
            pending.retain(|j| !matches!(j, Job::Check(_)));
            if !busy(e) {
                dead = true;
                fail(state, &format!("Cannot save the project: {e}"));
            }
        }
        match end {
            Some(Job::Finish { frames, failure }) => {
                let broken = state.failure.lock().unwrap().clone();
                let unsaved = saved.as_ref().err().map(|e| e.to_string());
                let reason = failure.clone().or(broken).or(unsaved);
                seal(&mut db, &mut files, frames, reason.as_ref())?;
                return match reason {
                    Some(e) if failure.is_none() => Err(anyhow!(e)),
                    _ => Ok(()),
                };
            }
            Some(_) => return Ok(()),
            None => (),
        }
    }
}

/// Makes a new media file findable, with or without the database.
fn register(dir: &Path, path: &str) -> Result<()> {
    // Windows syncs only what is open for writing.
    File::options()
        .write(true)
        .open(claim_path(dir, path))?
        .sync_all()?;
    let folder = dir.join(path);
    for dir in folder.ancestors().skip(1).take(3) {
        sync_dir(dir)?;
    }
    Ok(())
}

fn save(
    db: &mut Connection,
    pending: &mut Vec<Job>,
    files: &mut Vec<Open>,
    starts: &mut Starts,
    state: &State,
    due: bool,
) -> Result<()> {
    if pending.is_empty() && !due && files.iter().all(|f| f.synced.is_none()) {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for job in pending.iter() {
        apply(&tx, job)?;
    }
    settle(&tx, files)?;
    let moved = due.then(|| starts.moved(state)).flatten();
    if let Some(epoch) = moved {
        starts.correct(&tx, epoch, state)?;
    }
    if due {
        // Where the recorder was, which is further than what is safe on disk.
        // Recovery tells the two apart by the frame count of the segments.
        tx.execute(
            "UPDATE project SET frames=?1",
            [i64::try_from(state.frames.load(Relaxed))?],
        )?;
    }
    tx.commit()?;
    starts.epoch = moved.unwrap_or(starts.epoch);
    if due {
        let now = state.epoch.elapsed().as_millis() as u64;
        state.saved.store(now, Relaxed);
    }
    for file in files.iter_mut() {
        file.synced = None;
    }
    files.retain(|f| !f.closed);
    let mut done = 0;
    for job in pending.drain(..) {
        done += job.cost();
        match job {
            Job::Open { path, .. } => {
                let _ = std::fs::remove_file(claim_path(&state.dir, &path));
            }
            Job::Check(reply) => {
                let _ = reply.send(());
            }
            _ => (),
        }
    }
    state.backlog.fetch_sub(done, Relaxed);
    Ok(())
}

fn settle(tx: &Transaction, files: &[Open]) -> Result<()> {
    for file in files {
        if let Some(frames) = file.synced {
            tx.execute(
                "UPDATE segments SET frame_count=?1 WHERE path=?2",
                params![i64::try_from(frames)?, file.path],
            )?;
        }
    }
    Ok(())
}

fn apply(tx: &Transaction, job: &Job) -> Result<()> {
    match job {
        Job::Open {
            id,
            started,
            device,
            path,
            start,
            ..
        } => {
            tx.execute(
                "INSERT INTO segments(id,started,device,path,start_frame) VALUES(?1,?2,?3,?4,?5)",
                params![id, started, device, path, i64::try_from(*start)?],
            )?;
        }
        Job::Event {
            id,
            segment,
            frame,
            kind,
            data,
        } => {
            tx.prepare_cached(
                "INSERT INTO events(id,segment,frame,kind,data) VALUES(?1,?2,?3,?4,?5)",
            )?
            .execute(params![id, segment, i64::try_from(*frame)?, kind, data])?;
        }
        Job::Amend { id, data } => {
            tx.execute("UPDATE events SET data=?1 WHERE id=?2", params![data, id])?;
        }
        Job::Midi(rows) => {
            let mut insert = tx.prepare_cached(
                "INSERT INTO midi(segment,frame,port,message) VALUES(?1,?2,?3,?4)",
            )?;
            for r in rows {
                insert.execute(params![
                    r.segment,
                    i64::try_from(r.frame)?,
                    r.port,
                    r.message
                ])?;
            }
        }
        Job::TakeStart { id, segment, frame } => {
            tx.execute(
                "INSERT INTO takes(id,segment,start_frame) VALUES(?1,?2,?3)",
                params![id, segment, i64::try_from(*frame)?],
            )?;
        }
        Job::TakeEnd { id, frame } => {
            tx.execute(
                "UPDATE takes SET end_frame=max(start_frame,?1) WHERE id=?2",
                params![i64::try_from(*frame)?, id],
            )?;
        }
        Job::Precision(bits) => {
            tx.execute("UPDATE project SET bits=?1", [bits])?;
        }
        // Closed files are settled by path, the rest has no row of its own.
        Job::Close { .. } | Job::Check(_) | Job::Finish { .. } | Job::Quit => (),
    }
    Ok(())
}

fn seal(
    db: &mut Connection,
    files: &mut [Open],
    frames: u64,
    failure: Option<&String>,
) -> Result<()> {
    let tx = db.transaction()?;
    for file in files.iter_mut() {
        // Closed ones are settled already.
        if !file.closed
            && let Err(e) = file.sync(None)
            && failure.is_none()
        {
            return Err(e);
        }
    }
    settle(&tx, files)?;
    tx.execute(
        "UPDATE project SET frames=?1,status=?2,error=?3 WHERE id=1",
        params![
            i64::try_from(frames)?,
            if failure.is_some() {
                "incomplete"
            } else {
                "finished"
            },
            failure
        ],
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Project, Settings, open};

    const FORMAT: Format = Format {
        channels: 2,
        rate: 48000,
        bits: 24,
    };

    fn project() -> Result<(tempfile::TempDir, Project)> {
        let dir = tempfile::tempdir()?;
        let device = "main".into();
        let format = FORMAT;
        let project = Project::create(dir.path(), &Settings { device, format })?;
        Ok((dir, project))
    }

    fn count(db: &Connection, sql: &str) -> Result<i64> {
        Ok(db.query_row(sql, [], |r| r.get(0))?)
    }

    #[test]
    fn a_locked_database_delays_nobody_and_loses_nothing() -> Result<()> {
        let (_dir, mut project) = project()?;
        let path = project.path().to_owned();
        let other = open(&path)?;
        other.execute_batch("BEGIN IMMEDIATE")?;
        let start = Instant::now();
        project.rec()?;
        for i in 0..300 {
            project.write(&[0.25; 2 * 480])?;
            project.event("note", &i.to_string())?;
        }
        project.change_precision(32)?;
        project.write(&[0.25; 2 * 480])?;
        project.stop()?;
        assert!(start.elapsed() < Duration::from_millis(500));
        std::thread::sleep(Duration::from_millis(2500));
        assert!(project.store().failure().is_none());
        assert!(project.store().age() > Duration::from_secs(2));
        assert_eq!(count(&other, "SELECT count(*) FROM takes")?, 0);
        // The audio itself is synced all the same.
        let wav = path.join(count_claims(&path)?.pop().unwrap());
        assert!(wav.exists());
        other.execute_batch("COMMIT")?;
        project.finish(None)?;
        assert_eq!(
            count(&other, "SELECT count(*) FROM events WHERE kind='note'")?,
            300
        );
        assert_eq!(count(&other, "SELECT end_frame FROM takes")?, 144480);
        assert_eq!(
            count(&other, "SELECT sum(frame_count) FROM segments")?,
            144480
        );
        assert!(count_claims(&path)?.is_empty());
        Ok(())
    }

    fn count_claims(dir: &Path) -> Result<Vec<String>> {
        let mut found = vec![];
        for folder in std::fs::read_dir(dir.join("media"))? {
            for file in std::fs::read_dir(folder?.path())? {
                let path = file?.path();
                if path.extension().is_some_and(|e| e == "open") {
                    found.push(Claim::read(&path)?.path);
                }
            }
        }
        found.sort();
        Ok(found)
    }

    #[test]
    fn setting_the_clock_corrects_only_the_start_of_this_session() -> Result<()> {
        let (_dir, mut project) = project()?;
        let path = project.path().to_owned();
        project.write(&[0.25; 2 * 480])?;
        project.finish(None)?;
        let db = open(&path)?;
        let rows = || -> Result<Vec<(String, String, i64)>> {
            Ok(db
                .prepare("SELECT started,path,start_frame FROM segments ORDER BY id")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?)
        };
        let mut project = Project::resume(&path)?;
        project.write(&[0.25; 2 * 480])?;
        project.change_precision(32)?;
        project.checkpoint()?;
        let before = rows()?;
        assert_eq!(before.len(), 3);
        let day = 86400;
        project.store().state.shift.store(day, Relaxed);
        project.checkpoint()?;
        let after = rows()?;
        let time = |s: &str| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d_%H-%M-%S");
        assert_eq!(after[0], before[0]);
        for (a, b) in after.iter().zip(&before).skip(1) {
            let moved = (time(&a.0)? - time(&b.0)?).num_seconds();
            assert!((day - 1..=day + 1).contains(&moved), "{moved}");
            assert_eq!((&a.1, a.2), (&b.1, b.2));
        }
        // The last moment counts too.
        project.store().state.shift.store(0, Relaxed);
        project.write(&[0.25; 2 * 480])?;
        project.finish(None)?;
        let last = rows()?;
        assert!(
            (time(&last[2].0)? - time(&before[2].0)?)
                .num_seconds()
                .abs()
                <= 1
        );
        assert_eq!(count(&db, "SELECT frames FROM project")?, 1440);
        Ok(())
    }

    #[test]
    fn overload_ends_capture_but_keeps_everything_accepted() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Connection::open(dir.path().join("project.sqlite3"))?;
        db.execute_batch("CREATE TABLE project(id INTEGER PRIMARY KEY,frames,status,error); INSERT INTO project(id) VALUES(1); CREATE TABLE segments(id INTEGER PRIMARY KEY,started,device,path,start_frame,frame_count); CREATE TABLE takes(id INTEGER PRIMARY KEY,segment,start_frame,end_frame);")?;
        db.execute_batch(include_str!("events.sql"))?;
        let other = Connection::open(dir.path().join("project.sqlite3"))?;
        let (store, owner) = start_with(db, dir.path(), 0, 100_000)?;
        other.execute_batch("BEGIN IMMEDIATE")?;
        let (id, mut file) = store.open("main", "main", FORMAT, 0)?;
        file.write(&[0.5; 2 * 100])?;
        let take = store.take_start(id, 0)?;
        let mut accepted = 0;
        // Few jobs, much data: the limit counts bytes.
        while store
            .midi(vec![MidiRow {
                segment: id,
                frame: 1,
                port: "keys".into(),
                message: vec![0; 10_000],
            }])
            .is_ok()
        {
            accepted += 1;
        }
        assert!((5..10).contains(&accepted), "{accepted}");
        assert_eq!(
            store.failure().as_deref(),
            Some("Project database is too slow")
        );
        // What ends the recording still gets through.
        store.take_end(take, 100)?;
        store.close(id, Some(file.close()?))?;
        other.execute_batch("COMMIT")?;
        assert!(owner.finish(100, None).is_err());
        assert_eq!(count(&other, "SELECT count(*) FROM midi")?, accepted);
        assert_eq!(count(&other, "SELECT end_frame FROM takes")?, 100);
        assert_eq!(count(&other, "SELECT frame_count FROM segments")?, 100);
        let status: String = other.query_row("SELECT status FROM project", [], |r| r.get(0))?;
        assert_eq!(status, "incomplete");
        Ok(())
    }
}
