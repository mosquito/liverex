//! Output of the capture process, written by a thread of its own.
//!
//! A reader that stops reading fills the pipe, and a write to a full pipe
//! blocks. Capture must never wait for that, so nothing here waits: every queue
//! is bounded, and what does not fit is counted.

use std::{
    collections::VecDeque,
    io::Write,
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::{Duration, Instant},
};

const REPLIES: usize = 1024;
const EVENTS: usize = 256;

enum Line {
    Out(String),
    Err(String),
}

#[derive(Default)]
struct Queue {
    /// Answers to commands. They go first.
    replies: VecDeque<String>,
    /// Only the latest value of each key matters: levels, online inputs.
    states: Vec<(String, String)>,
    events: VecDeque<Line>,
    lost: u64,
    writing: bool,
}

impl Queue {
    fn next(&mut self) -> Option<Line> {
        if let Some(line) = self.replies.pop_front() {
            return Some(Line::Out(line));
        }
        if let Some(line) = self.events.pop_front() {
            return Some(line);
        }
        if !self.states.is_empty() {
            let (key, value) = self.states.remove(0);
            return Some(Line::Out(format!("{key} {value}")));
        }
        (self.lost > 0).then(|| Line::Err(format!("Lost {} lines", std::mem::take(&mut self.lost))))
    }
}

struct Output {
    queue: Mutex<Queue>,
    changed: Condvar,
}

impl Output {
    fn new(mut sink: impl FnMut(Line) + Send + 'static) -> Arc<Self> {
        let output = Arc::new(Self {
            queue: Mutex::default(),
            changed: Condvar::new(),
        });
        let source = output.clone();
        std::thread::spawn(move || {
            let mut queue = source.queue.lock().unwrap();
            loop {
                if let Some(line) = queue.next() {
                    queue.writing = true;
                    drop(queue);
                    sink(line);
                    queue = source.queue.lock().unwrap();
                    queue.writing = false;
                } else {
                    source.changed.notify_all();
                    queue = source.changed.wait(queue).unwrap();
                }
            }
        });
        output
    }

    fn push(&self, add: impl FnOnce(&mut Queue)) {
        add(&mut self.queue.lock().unwrap());
        self.changed.notify_all();
    }

    fn reply(&self, line: String) {
        self.push(|q| {
            if q.replies.len() < REPLIES {
                q.replies.push_back(line);
            } else {
                q.lost += 1;
            }
        });
    }

    fn state(&self, key: String, value: String) {
        self.push(
            |q| match q.states.iter_mut().find(|(known, _)| *known == key) {
                Some((_, old)) => *old = value,
                None => q.states.push((key, value)),
            },
        );
    }

    fn event(&self, line: Line) {
        self.push(|q| {
            if q.events.len() < EVENTS {
                q.events.push_back(line);
            } else {
                q.lost += 1;
            }
        });
    }

    fn flush(&self, limit: Duration) {
        let end = Instant::now() + limit;
        let mut queue = self.queue.lock().unwrap();
        while queue.writing
            || !queue.replies.is_empty()
            || !queue.events.is_empty()
            || !queue.states.is_empty()
        {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            queue = self.changed.wait_timeout(queue, left).unwrap().0;
        }
    }
}

fn output() -> &'static Output {
    static OUTPUT: OnceLock<Arc<Output>> = OnceLock::new();
    OUTPUT.get_or_init(|| {
        // A closed output pipe must not interrupt capture.
        Output::new(|line| {
            let _ = match line {
                Line::Out(s) => writeln!(std::io::stdout(), "{s}"),
                Line::Err(s) => writeln!(std::io::stderr(), "{s}"),
            };
        })
    })
}

/// Answers a command.
pub fn reply(line: impl Into<String>) {
    output().reply(line.into());
}

/// Publishes a value that replaces its predecessor.
pub fn state(key: impl Into<String>, value: impl Into<String>) {
    output().state(key.into(), value.into());
}

/// Reports something that happened once.
pub fn event(line: impl Into<String>) {
    output().event(Line::Out(line.into()));
}

/// Writes to the service log.
pub fn note(line: impl Into<String>) {
    output().event(Line::Err(line.into()));
}

/// Gives the reader a last chance before the process ends.
pub fn flush() {
    output().flush(Duration::from_secs(2));
}

#[test]
fn a_stuck_reader_never_blocks_and_never_hides_state() {
    let (gate, wait) = std::sync::mpsc::channel::<()>();
    let (tx, rx) = std::sync::mpsc::channel();
    let output = Output::new(move |line| {
        let _ = wait.recv();
        let (Line::Out(s) | Line::Err(s)) = line;
        let _ = tx.send(s);
    });
    let start = Instant::now();
    for i in 0..100_000 {
        output.state("LEVEL".into(), i.to_string());
        output.event(Line::Out("GAP".into()));
    }
    output.state("SOURCE 18".into(), "true".into());
    output.state("SOURCE 18".into(), "false".into());
    output.reply("REC 5".into());
    output.flush(Duration::from_millis(50));
    assert!(start.elapsed() < Duration::from_secs(5));
    drop(gate);
    output.flush(Duration::from_secs(5));
    let lines: Vec<String> = rx.try_iter().collect();
    // One line can already be in the writer's hands when the reader gets stuck.
    assert!(lines.iter().position(|l| l == "REC 5").unwrap() <= 1);
    assert!(lines.contains(&"LEVEL 99999".into()));
    assert!(lines.contains(&"SOURCE 18 false".into()));
    assert!(!lines.contains(&"SOURCE 18 true".into()));
    assert!(lines.iter().filter(|l| *l == "GAP").count() <= EVENTS + 1);
}
