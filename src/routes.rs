//! Sends MIDI from any input to any output, with or without a project.
//!
//! The recorder process has its own connections to the ports of the system. A
//! Bluetooth device talks to one partner only, so its messages come here first and go
//! on to the recorder.
use crate::{bluetooth, midi};
use std::collections::HashMap;
use std::io::Write;
use std::process::ChildStdin;
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

/// No instrument sends more messages in a second. A loop does.
const LOOP: u32 = 5000;
/// The hardest note there is.
pub const AS_PLAYED: u16 = 127;

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    /// Keys of the ports.
    pub from: String,
    pub to: String,
    /// Only this channel, from 0, or all of them.
    pub from_channel: Option<u8>,
    /// The channel for all notes and controllers, from 0, or as they are played.
    pub channel: Option<u8>,
    /// How hard the notes are played. `AS_PLAYED` leaves them alone, twice as much
    /// doubles them.
    pub velocity: u16,
}
impl Route {
    /// Whether the wire of the other route can go on for this one.
    fn fits(&self, other: &Self) -> bool {
        let velocity = self.velocity;
        *self
            == Self {
                velocity,
                ..other.clone()
            }
    }
}
/// A note never becomes silent, because that would end it.
fn scale(value: u8, velocity: u16) -> u8 {
    let full = u32::from(AS_PLAYED);
    ((u32::from(value) * u32::from(velocity) + full / 2) / full).clamp(1, 127) as u8
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Active,
    Offline,
    Loop,
}
#[derive(Default)]
pub struct Wanted {
    pub routes: Vec<Route>,
    /// Bluetooth ports that are recorded now, and who records them.
    pub recorded: Vec<String>,
    pub recorder: Weak<Mutex<ChildStdin>>,
}
#[derive(Clone, Default, PartialEq)]
pub struct Status {
    pub routes: Vec<(Route, State)>,
    /// Bluetooth ports that are connected.
    pub ready: Vec<String>,
}

/// Lives as long as the program.
pub struct Router {
    wanted: mpsc::Sender<Wanted>,
    status: Arc<Mutex<Status>>,
    worker: Thread,
}
impl Router {
    pub fn start() -> Self {
        let (wanted, updates) = mpsc::channel();
        let status = Arc::<Mutex<Status>>::default();
        let shown = status.clone();
        let worker = thread::spawn(move || {
            let mut table = Table::default();
            let mut wanted = Wanted::default();
            loop {
                match updates.try_iter().last() {
                    Some(next) => wanted = next,
                    None if matches!(updates.try_recv(), Err(mpsc::TryRecvError::Disconnected)) => {
                        break;
                    }
                    None => (),
                }
                table.update(&wanted);
                *shown.lock().unwrap() = table.status(&wanted);
                if wanted.routes.is_empty() && wanted.recorded.is_empty() {
                    thread::park();
                } else {
                    thread::park_timeout(Duration::from_secs(1));
                }
            }
        });
        Self {
            wanted,
            status,
            worker: worker.thread().clone(),
        }
    }
    pub fn set(&self, wanted: Wanted) {
        let _ = self.wanted.send(wanted);
        self.worker.unpark();
    }
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}

#[derive(Clone)]
enum Sink {
    System(Arc<Mutex<midir::MidiOutputConnection>>),
    Bluetooth(bluetooth::Writer),
}
impl Sink {
    fn send(&self, message: &[u8]) {
        match self {
            Self::System(port) => {
                let _ = port.lock().unwrap().send(message);
            }
            Self::Bluetooth(device) => device.send(message),
        }
    }
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::System(a), Self::System(b)) => Arc::ptr_eq(a, b),
            (Self::Bluetooth(_), Self::Bluetooth(_)) => true,
            _ => false,
        }
    }
}

/// One route at work. It knows what sounds because of it, and ends that with itself.
struct Wire {
    route: Route,
    sink: Sink,
    /// Several routes can join the same two ports. The clock and other messages without
    /// a channel take the first one only.
    first: bool,
    held: [u128; 16],
    pedal: u16,
    second: Instant,
    count: u32,
    looped: bool,
}
impl Wire {
    fn new(route: Route, sink: Sink) -> Self {
        Self {
            route,
            sink,
            first: false,
            held: [0; 16],
            pedal: 0,
            second: Instant::now(),
            count: 0,
            looped: false,
        }
    }
    fn pass(&mut self, message: &[u8]) {
        let passes = match message.first() {
            Some(status @ 0x80..=0xef) => self
                .route
                .from_channel
                .is_none_or(|only| only == status & 15),
            _ => self.first,
        };
        if self.looped || !passes {
            return;
        }
        if self.second.elapsed() >= Duration::from_secs(1) {
            self.second = Instant::now();
            self.count = 0;
        }
        self.count += 1;
        if self.count > LOOP {
            self.looped = true;
            self.release();
            return;
        }
        let Some(&status @ 0x80..=0xef) = message.first() else {
            return self.sink.send(message);
        };
        let channel = self.route.channel.unwrap_or(status & 15);
        let mut changed = [0; 3];
        let Some(changed) = changed.get_mut(..message.len()) else {
            return;
        };
        changed.copy_from_slice(message);
        changed[0] = status & 0xf0 | channel;
        if let [_, key, value] = *changed {
            let held = &mut self.held[usize::from(channel)];
            let note = 1u128 << (key & 0x7f);
            match status & 0xf0 {
                0x90 if value > 0 => {
                    *held |= note;
                    changed[2] = scale(value, self.route.velocity);
                }
                0x80 | 0x90 => *held &= !note,
                0xb0 if key == 64 && value >= 64 => self.pedal |= 1 << channel,
                0xb0 if key == 64 => self.pedal &= !(1 << channel),
                _ => (),
            }
        }
        self.sink.send(changed);
    }
    fn release(&mut self) {
        for channel in 0..16u8 {
            let held = std::mem::take(&mut self.held[usize::from(channel)]);
            for key in (0..128u8).filter(|key| held >> key & 1 == 1) {
                self.sink.send(&[0x80 | channel, key, 0]);
            }
            if self.pedal >> channel & 1 == 1 {
                self.sink.send(&[0xb0 | channel, 64, 0]);
            }
        }
        self.pedal = 0;
    }
}
impl Drop for Wire {
    fn drop(&mut self) {
        self.release();
    }
}

type Wires = Arc<Mutex<Vec<Wire>>>;
type Tape = Arc<Mutex<(Vec<String>, Weak<Mutex<ChildStdin>>)>>;

/// Everything that is connected at the moment. The wires go first, because they still
/// have something to say to the outputs.
#[derive(Default)]
struct Table {
    wires: HashMap<String, Wires>,
    inputs: HashMap<String, (String, midir::MidiInputConnection<()>)>,
    outputs: HashMap<String, (String, Sink)>,
    links: HashMap<String, bluetooth::Link>,
    tape: Tape,
}
impl Table {
    fn update(&mut self, wanted: &Wanted) {
        *self.tape.lock().unwrap() = (wanted.recorded.clone(), wanted.recorder.clone());
        let from: Vec<_> = wanted.routes.iter().map(|r| r.from.as_str()).collect();
        let to: Vec<_> = wanted.routes.iter().map(|r| r.to.as_str()).collect();
        let wireless = |key: &&str| key.starts_with(bluetooth::PREFIX);
        let needed = |id: &str| {
            from.contains(&id) || to.contains(&id) || wanted.recorded.iter().any(|r| r == id)
        };

        // Which outputs are there. Those that went away are dropped after the wires.
        let system: Vec<_> = to.iter().copied().filter(|key| !wireless(key)).collect();
        let present = if system.is_empty() {
            vec![]
        } else {
            midi::outputs()
        };
        let mut gone = vec![];
        self.outputs.retain(|key, (id, sink)| {
            let stays = system.contains(&key.as_str())
                && present.iter().any(|p| p.key == *key && p.id == *id);
            if !stays {
                gone.push(sink.clone());
            }
            stays
        });
        for port in present {
            if system.contains(&port.key.as_str())
                && !self.outputs.contains_key(&port.key)
                && let Some(output) = midi::open_output(&port.id)
            {
                let sink = Sink::System(Arc::new(Mutex::new(output)));
                self.outputs.insert(port.key, (port.id, sink));
            }
        }

        for key in from.iter().copied().chain(to.iter().copied()) {
            if !self.wires.contains_key(key) {
                self.wires.insert(key.to_owned(), Wires::default());
            }
        }
        for id in &wanted.recorded {
            self.wires.entry(id.clone()).or_default();
        }
        let all = from.iter().chain(&to).copied();
        for id in all
            .chain(wanted.recorded.iter().map(String::as_str))
            .filter(wireless)
        {
            if !self.links.contains_key(id) {
                let link = self.link(id);
                self.links.insert(id.to_owned(), link);
            }
        }

        let system: Vec<_> = from.iter().copied().filter(|key| !wireless(key)).collect();
        let present = if system.is_empty() {
            vec![]
        } else {
            midi::inputs()
        };
        self.inputs.retain(|key, (id, _)| {
            system.contains(&key.as_str()) && present.iter().any(|p| p.key == *key && p.id == *id)
        });
        for port in present {
            if system.contains(&port.key.as_str()) && !self.inputs.contains_key(&port.key) {
                let wires = self.wires[&port.key].clone();
                let pass = move |data: &[u8]| {
                    for wire in wires.lock().unwrap().iter_mut() {
                        wire.pass(data);
                    }
                };
                if let Some(input) = midi::open_input(&port.id, pass) {
                    self.inputs.insert(port.key, (port.id, input));
                }
            }
        }

        for (key, wires) in &self.wires {
            let connected = self.inputs.contains_key(key) || self.ready(key);
            let next: Vec<_> = wanted
                .routes
                .iter()
                .filter(|r| r.from == *key && connected)
                .filter_map(|r| Some((r, self.sink(&r.to)?)))
                .collect();
            let mut wires = wires.lock().unwrap();
            wires.retain(|w| (next.iter()).any(|(r, s)| r.fits(&w.route) && s.same(&w.sink)));
            for (route, sink) in next {
                // A new velocity must not cut the notes that sound.
                match wires.iter_mut().find(|w| route.fits(&w.route)) {
                    Some(wire) => wire.route = route.clone(),
                    None => wires.push(Wire::new(route.clone(), sink)),
                }
            }
            for wire in wires.iter_mut() {
                let same = |r: &&Route| r.from == wire.route.from && r.to == wire.route.to;
                wire.first = wanted.routes.iter().find(same) == Some(&wire.route);
            }
        }
        self.wires.retain(|key, _| needed(key));
        self.links.retain(|id, _| needed(id));
    }
    fn ready(&self, id: &str) -> bool {
        self.links.get(id).is_some_and(bluetooth::Link::ready)
    }
    fn sink(&self, key: &str) -> Option<Sink> {
        match self.links.get(key) {
            Some(link) => link.ready().then(|| Sink::Bluetooth(link.writer())),
            None => self.outputs.get(key).map(|(_, sink)| sink.clone()),
        }
    }
    fn link(&self, id: &str) -> bluetooth::Link {
        let (wires, tape, id) = (self.wires[id].clone(), self.tape.clone(), id.to_owned());
        let address = id[bluetooth::PREFIX.len()..].to_owned();
        bluetooth::Link::start(address, move |time, data| {
            for wire in wires.lock().unwrap().iter_mut() {
                wire.pass(data);
            }
            let recorder = {
                let tape = tape.lock().unwrap();
                tape.0.contains(&id).then(|| tape.1.upgrade()).flatten()
            };
            if let Some(recorder) = recorder {
                let line = format!("MIDI {}\n", midi::pack(&id, time, data));
                let _ = recorder.lock().unwrap().write_all(line.as_bytes());
            }
        })
    }
    fn status(&self, wanted: &Wanted) -> Status {
        let state = |route: &Route| {
            let wires = self.wires.get(&route.from)?.lock().unwrap();
            let wire = wires.iter().find(|w| w.route == *route)?;
            Some(if wire.looped {
                State::Loop
            } else {
                State::Active
            })
        };
        let mut ready: Vec<_> = self
            .links
            .iter()
            .filter(|(_, link)| link.ready())
            .map(|(id, _)| id.clone())
            .collect();
        ready.sort();
        Status {
            routes: wanted
                .routes
                .iter()
                .map(|r| (r.clone(), state(r).unwrap_or(State::Offline)))
                .collect(),
            ready,
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use midir::os::unix::{VirtualInput, VirtualOutput};
    use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

    const WAIT: Duration = Duration::from_secs(5);

    fn keys(name: &str) -> MidiOutputConnection {
        let output = MidiOutput::new(name).unwrap();
        output.create_virtual("Keys").unwrap()
    }
    fn synth(name: &str) -> (MidiInputConnection<()>, mpsc::Receiver<Vec<u8>>) {
        let (tx, rx) = mpsc::channel();
        let receive = move |_, data: &[u8], _: &mut ()| {
            let _ = tx.send(data.to_vec());
        };
        let input = MidiInput::new(name).unwrap();
        (input.create_virtual("Synth", receive, ()).unwrap(), rx)
    }
    fn until(router: &Router, states: &[State]) {
        let end = Instant::now() + WAIT;
        while router
            .status()
            .routes
            .iter()
            .map(|r| r.1)
            .ne(states.iter().copied())
        {
            assert!(Instant::now() < end, "{:?}", router.status().routes);
            thread::sleep(Duration::from_millis(10));
        }
    }
    fn route(from: &str, to: &str, channel: Option<u8>) -> Route {
        Route {
            from: format!("{from}:Keys"),
            to: format!("{to}:Synth"),
            from_channel: None,
            channel,
            velocity: AS_PLAYED,
        }
    }

    #[test]
    fn a_softer_note_still_sounds() {
        assert!((1..=127).all(|value| scale(value, AS_PLAYED) == value));
        assert_eq!(scale(100, 64), 50);
        assert_eq!(scale(1, 1), 1);
        assert_eq!(scale(20, 255), 40);
        assert_eq!(scale(100, 255), 127);
    }

    #[test]
    fn channels_take_their_own_ways() {
        if MidiInput::new("LiveRex").is_err() {
            eprintln!("no ALSA sequencer");
            return;
        }
        let (mut keys, (_synth, heard)) = (keys("RtSplit"), synth("RtBoth"));
        let router = Router::start();
        let only = |from_channel, channel| Route {
            from_channel: Some(from_channel),
            ..route("RtSplit", "RtBoth", Some(channel))
        };
        let both = [only(0, 4), only(1, 5)];
        let set = |routes: &[Route]| {
            router.set(Wanted {
                routes: routes.to_vec(),
                ..Wanted::default()
            })
        };
        let expect = |messages: &[&[u8]]| {
            for message in messages {
                assert_eq!(heard.recv_timeout(WAIT).unwrap(), *message);
            }
            assert!(heard.recv_timeout(Duration::from_millis(100)).is_err());
        };
        set(&both);
        until(&router, &[State::Active; 2]);
        for message in [&[0x90, 60, 9][..], &[0x91, 61, 9], &[0x92, 62, 9], &[0xf8]] {
            keys.send(message).unwrap();
        }
        // The third channel has no route, and the clock comes once.
        expect(&[&[0x94, 60, 9], &[0x95, 61, 9], &[0xf8]]);
        // The other route goes on, now also with the clock.
        set(&both[1..]);
        expect(&[&[0x84, 60, 0]]);
        until(&router, &[State::Active]);
        for message in [&[0x90, 60, 9][..], &[0x81, 61, 0], &[0xf8]] {
            keys.send(message).unwrap();
        }
        expect(&[&[0x85, 61, 0], &[0xf8]]);
    }

    #[test]
    fn routes_follow_the_ports_and_leave_no_notes() {
        if MidiInput::new("LiveRex").is_err() {
            eprintln!("no ALSA sequencer");
            return;
        }
        let (mut a, (one, first), (_two, second)) = (keys("RtA"), synth("RtOne"), synth("RtTwo"));
        let router = Router::start();
        let set = |routes: &[Route]| {
            router.set(Wanted {
                routes: routes.to_vec(),
                ..Wanted::default()
            })
        };
        let both = [route("RtA", "RtOne", Some(4)), route("RtA", "RtTwo", None)];
        set(&both);
        until(&router, &[State::Active; 2]);
        let exclusive = [0xf0, 1, 2, 3, 0xf7];
        for message in [
            &[0x92, 60, 100][..],
            &[0xb2, 64, 127],
            &exclusive,
            &[0xc2, 7],
        ] {
            a.send(message).unwrap();
        }
        let next = |rx: &mpsc::Receiver<Vec<u8>>| rx.recv_timeout(WAIT).unwrap();
        for expected in [
            &[0x94, 60, 100][..],
            &[0xb4, 64, 127],
            &exclusive,
            &[0xc4, 7],
        ] {
            assert_eq!(next(&first), expected);
        }
        for expected in [
            &[0x92, 60, 100][..],
            &[0xb2, 64, 127],
            &exclusive,
            &[0xc2, 7],
        ] {
            assert_eq!(next(&second), expected);
        }

        // Another velocity is for the next notes. Those that sound go on.
        let softer = Route {
            velocity: 64,
            ..both[0].clone()
        };
        set(&[softer, both[1].clone()]);
        let end = Instant::now() + WAIT;
        while router.status().routes[0].0.velocity != 64 {
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(5));
        }
        a.send(&[0x92, 70, 100]).unwrap();
        a.send(&[0x82, 70, 100]).unwrap();
        assert_eq!(next(&first), [0x94, 70, 50]);
        assert_eq!(next(&first), [0x84, 70, 100]);
        assert_eq!(next(&second), [0x92, 70, 100]);
        assert_eq!(next(&second), [0x82, 70, 100]);
        set(&both);

        // Without the route the note ends, and only there.
        set(&both[1..]);
        assert_eq!(next(&first), [0x84, 60, 0]);
        assert_eq!(next(&first), [0xb4, 64, 0]);
        until(&router, &[State::Active]);
        assert!(second.try_recv().is_err());

        // The keyboard goes and comes back with another number.
        drop(a);
        until(&router, &[State::Offline]);
        assert_eq!(next(&second), [0x82, 60, 0]);
        assert_eq!(next(&second), [0xb2, 64, 0]);
        let _taken = keys("RtOther");
        let mut a = keys("RtA");
        set(&both);
        until(&router, &[State::Active; 2]);
        a.send(&[0x90, 61, 1]).unwrap();
        assert_eq!(next(&second), [0x90, 61, 1]);
        assert_eq!(next(&first), [0x94, 61, 1]);

        // So does the instrument.
        drop(one);
        until(&router, &[State::Offline, State::Active]);
        let (_one, first) = synth("RtOne");
        until(&router, &[State::Active; 2]);
        a.send(&[0x80, 61, 0]).unwrap();
        assert_eq!(next(&first), [0x84, 61, 0]);

        // A flood stops only its own route, and the last word is that the note ends.
        set(&both[1..]);
        until(&router, &[State::Active]);
        while second.try_recv().is_ok() {}
        a.send(&[0x90, 62, 1]).unwrap();
        for i in 0..LOOP {
            a.send(&[0xe0, 0, (i % 128) as u8]).unwrap();
            if i % 100 == 0 {
                thread::sleep(Duration::from_millis(2));
            }
        }
        until(&router, &[State::Loop]);
        let mut last = vec![];
        while let Ok(message) = second.recv_timeout(Duration::from_millis(200)) {
            last = message;
        }
        assert_eq!(last, [0x80, 62, 0]);
    }
}
