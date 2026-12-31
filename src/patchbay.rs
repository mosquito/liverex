//! Plays any input on any output through PipeWire, with or without a project.
//!
//! Every route is a node of its own between the ports of the devices. It only
//! changes the volume. PipeWire mixes what comes to one channel, also with the
//! metronome, and adapts cards that have different clocks.
use pipewire as pw;
use pw::spa::{sys as spa, utils::dict::DictRef};
use pw::sys;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_void};
use std::ptr::{self, NonNull};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

/// PipeWire takes the shortest block that anybody asks for. The recorder asks for
/// more, so its start and end do not change the blocks of a route.
const LATENCY: &str = "1024/48000";
const TICK: Duration = Duration::from_millis(100);
const RETRY: Duration = Duration::from_secs(1);
/// How fast the volume follows, for one sample. It arrives after about 20 ms.
const FOLLOW: f32 = 0.004;

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub id: u64,
    /// Names of the nodes.
    pub from: String,
    pub to: String,
    /// The first channel, from 0.
    pub from_channel: usize,
    pub to_channel: usize,
    pub pair: bool,
    /// The factor for the samples.
    pub gain: f32,
}
impl Route {
    fn width(&self) -> usize {
        1 + usize::from(self.pair)
    }
    /// Whether the node of the other route can do the work of this one.
    fn fits(&self, other: &Self) -> bool {
        let gain = self.gain;
        *self
            == Self {
                gain,
                ..other.clone()
            }
    }
}

#[derive(Default)]
struct Shared {
    routes: Vec<Route>,
    /// The routes that sound now.
    active: Vec<u64>,
}

/// Lives as long as the program. Without routes it has no connection.
pub struct Patchbay {
    shared: Arc<Mutex<Shared>>,
    worker: Thread,
}
impl Patchbay {
    pub fn start() -> Self {
        let shared = Arc::<Mutex<Shared>>::default();
        let weak = Arc::downgrade(&shared);
        let worker = thread::spawn(move || {
            while let Some(shared) = weak.upgrade() {
                if shared.lock().unwrap().routes.is_empty() {
                    drop(shared);
                    thread::park();
                    continue;
                }
                // PipeWire may be restarting.
                let _ = serve(&shared);
                shared.lock().unwrap().active.clear();
                drop(shared);
                thread::park_timeout(RETRY);
            }
        });
        Self {
            shared,
            worker: worker.thread().clone(),
        }
    }
    pub fn set(&self, routes: Vec<Route>) {
        self.shared.lock().unwrap().routes = routes;
        self.worker.unpark();
    }
    pub fn active(&self) -> Vec<u64> {
        self.shared.lock().unwrap().active.clone()
    }
}
impl Drop for Patchbay {
    fn drop(&mut self) {
        self.set(vec![]);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Port {
    node: u32,
    place: u32,
    input: bool,
}

/// What PipeWire has now.
#[derive(Default)]
struct Graph {
    nodes: HashMap<u32, String>,
    ports: HashMap<u32, Port>,
    /// The output port and the input port.
    links: HashMap<u32, (u32, u32)>,
}
impl Graph {
    fn add(&mut self, id: u32, kind: &pw::types::ObjectType, props: &DictRef) {
        let number = |key| props.get(key).and_then(|v| v.parse::<u32>().ok());
        match kind {
            pw::types::ObjectType::Node => {
                // The streams of programs may have the name of a device.
                let class = props.get("media.class").unwrap_or_default();
                if class.starts_with("Audio/")
                    && let Some(name) = props.get("node.name")
                {
                    self.nodes.insert(id, name.into());
                }
            }
            pw::types::ObjectType::Port => {
                // An output shows what it plays on more ports.
                if props.get("port.monitor") != Some("true")
                    && let (Some(node), Some(place)) = (number("node.id"), number("port.id"))
                {
                    let input = props.get("port.direction") == Some("in");
                    self.ports.insert(id, Port { node, place, input });
                }
            }
            pw::types::ObjectType::Link => {
                if let (Some(from), Some(to)) =
                    (number("link.output.port"), number("link.input.port"))
                {
                    self.links.insert(id, (from, to));
                }
            }
            _ => (),
        }
    }
    fn remove(&mut self, id: u32) {
        self.nodes.remove(&id);
        self.ports.remove(&id);
        self.links.remove(&id);
    }
    fn node(&self, name: &str) -> Option<u32> {
        // PipeWire puts a new number after the name of a phone.
        let same_phone = |n: &str| {
            name.starts_with("bluez_input.")
                && n.strip_prefix(name)
                    .is_some_and(|rest| rest.starts_with('.'))
        };
        let mut same = (self.nodes.iter()).filter(|(_, n)| *n == name || same_phone(n));
        // A returning device can be there twice for a moment. The newer one stays.
        same.by_ref().map(|(id, _)| *id).max()
    }
    /// The port of one channel.
    fn port(&self, node: u32, input: bool, channel: usize) -> Option<u32> {
        let mut ports: Vec<_> = self
            .ports
            .iter()
            .filter(|(_, p)| p.node == node && p.input == input)
            .map(|(id, p)| (p.place, *id))
            .collect();
        ports.sort_unstable();
        ports.get(channel).map(|(_, id)| *id)
    }
    /// The connections that a route needs, or none while a port is missing.
    fn wires(&self, route: &Route, node: u32) -> Option<Vec<Wire>> {
        let from = self.node(&route.from)?;
        let to = self.node(&route.to)?;
        let mut wires = vec![];
        for i in 0..route.width() {
            wires.push(Wire {
                nodes: (from, node),
                ports: (
                    self.port(from, false, route.from_channel + i)?,
                    self.port(node, true, i)?,
                ),
            });
            wires.push(Wire {
                nodes: (node, to),
                ports: (
                    self.port(node, false, i)?,
                    self.port(to, true, route.to_channel + i)?,
                ),
            });
        }
        Some(wires)
    }
}

#[derive(Debug, PartialEq)]
struct Wire {
    nodes: (u32, u32),
    ports: (u32, u32),
}

/// What the audio thread works with.
struct Channels {
    ports: Vec<(*mut c_void, *mut c_void)>,
    gain: Arc<AtomicU32>,
    current: f32,
}

/// Follows the wanted volume without a jump.
fn amplify(from: &[f32], to: &mut [f32], mut current: f32, gain: f32) -> f32 {
    for (from, to) in from.iter().zip(to) {
        current += (gain - current) * FOLLOW;
        // The steps of a loud sample are larger, and the last ones would be lost.
        if (gain - current).abs() < 2e-5 * gain.max(1.) {
            current = gain;
        }
        *to = from * current;
    }
    current
}

unsafe extern "C" fn process(data: *mut c_void, position: *mut spa::spa_io_position) {
    // SAFETY: PipeWire calls this only between the start and the end of the node, and
    // the channels live longer. A DSP buffer has a sample for each frame of the block.
    unsafe {
        let (Some(channels), Some(position)) =
            (data.cast::<Channels>().as_mut(), position.as_ref())
        else {
            return;
        };
        let frames = position.clock.duration as usize;
        let gain = f32::from_bits(channels.gain.load(Relaxed));
        let start = channels.current;
        for &(input, output) in &channels.ports {
            let from = sys::pw_filter_get_dsp_buffer(input, frames as u32).cast::<f32>();
            let to = sys::pw_filter_get_dsp_buffer(output, frames as u32).cast::<f32>();
            if to.is_null() {
                continue;
            }
            let to = std::slice::from_raw_parts_mut(to, frames);
            if from.is_null() {
                to.fill(0.);
            } else {
                let from = std::slice::from_raw_parts(from, frames);
                channels.current = amplify(from, to, start, gain);
            }
        }
    }
}

static EVENTS: sys::pw_filter_events = sys::pw_filter_events {
    version: sys::PW_VERSION_FILTER_EVENTS,
    destroy: None,
    state_changed: None,
    io_changed: None,
    param_changed: None,
    add_buffer: None,
    remove_buffer: None,
    process: Some(process),
    drained: None,
    command: None,
};

fn properties(list: &[(&str, &str)]) -> *mut sys::pw_properties {
    let mut properties = pw::properties::PropertiesBox::new();
    for (key, value) in list {
        properties.insert(*key, *value);
    }
    properties.into_raw()
}

struct Node {
    route: Route,
    filter: NonNull<sys::pw_filter>,
    listener: Box<spa::spa_hook>,
    channels: *mut Channels,
    gain: Arc<AtomicU32>,
    links: Vec<((u32, u32), pw::link::Link)>,
    tried: Option<Instant>,
}
impl Node {
    fn new(core: &pw::core::CoreRc, route: Route) -> Option<Self> {
        let gain = Arc::new(AtomicU32::new(route.gain.to_bits()));
        let name = format!("liverex-route-{}", route.id);
        let title = CString::new(name.as_str()).ok()?;
        // SAFETY: PipeWire takes over the properties. The listener and the channels stay
        // where they are until the filter is gone.
        unsafe {
            let filter = NonNull::new(sys::pw_filter_new(
                core.as_raw_ptr(),
                title.as_ptr(),
                properties(&[
                    ("node.name", &name),
                    ("media.type", "Audio"),
                    ("media.category", "Filter"),
                    ("media.role", "DSP"),
                    ("node.description", "LiveRex route"),
                    ("node.latency", LATENCY),
                    // The card never waits for a route. When its output runs dry, its input
                    // can lose sound too. This costs one period.
                    ("node.async", "true"),
                ]),
            ))?;
            let port = |direction, name: String| {
                sys::pw_filter_add_port(
                    filter.as_ptr(),
                    direction,
                    sys::pw_filter_port_flags_PW_FILTER_PORT_FLAG_MAP_BUFFERS,
                    size_of::<usize>(),
                    properties(&[
                        ("format.dsp", "32 bit float mono audio"),
                        ("port.name", &name),
                    ]),
                    ptr::null_mut(),
                    0,
                )
            };
            let ports: Vec<_> = (1..=route.width())
                .map(|i| {
                    (
                        port(spa::SPA_DIRECTION_INPUT, format!("input_{i}")),
                        port(spa::SPA_DIRECTION_OUTPUT, format!("output_{i}")),
                    )
                })
                .collect();
            let complete = ports.iter().all(|(a, b)| !a.is_null() && !b.is_null());
            let mut node = Self {
                route,
                filter,
                listener: Box::new(std::mem::zeroed()),
                channels: Box::into_raw(Box::new(Channels {
                    ports,
                    gain: gain.clone(),
                    // A new route fades in.
                    current: 0.,
                })),
                gain,
                links: vec![],
                tried: None,
            };
            sys::pw_filter_add_listener(
                filter.as_ptr(),
                &mut *node.listener,
                &EVENTS,
                node.channels.cast(),
            );
            let flags = sys::pw_filter_flags_PW_FILTER_FLAG_RT_PROCESS;
            let started = sys::pw_filter_connect(filter.as_ptr(), flags, ptr::null_mut(), 0);
            (complete && started >= 0).then_some(node)
        }
    }
    /// Connects what is not connected yet. Returns whether the route is complete.
    fn connect(&mut self, core: &pw::core::CoreRc, graph: &Graph) -> bool {
        // SAFETY: the filter lives as long as the node.
        let id = unsafe { sys::pw_filter_get_node_id(self.filter.as_ptr()) };
        let Some(wires) = graph.wires(&self.route, id) else {
            self.links.clear();
            self.tried = None;
            return false;
        };
        let there = |ports| graph.links.values().any(|l| *l == ports);
        if wires.iter().all(|w| there(w.ports)) {
            return true;
        }
        if self.tried.is_some_and(|t| t.elapsed() < RETRY) {
            return false;
        }
        self.tried = Some(Instant::now());
        self.links.retain(|(ports, _)| there(*ports));
        for Wire { nodes, ports } in wires.into_iter().filter(|w| !there(w.ports)) {
            let link = core.create_object::<pw::link::Link>(
                "link-factory",
                &pw::properties::properties! {
                    "link.output.node" => nodes.0.to_string(),
                    "link.output.port" => ports.0.to_string(),
                    "link.input.node" => nodes.1.to_string(),
                    "link.input.port" => ports.1.to_string(),
                },
            );
            // The connection ends together with this object.
            self.links.extend(link.ok().map(|link| (ports, link)));
        }
        false
    }
}
impl Drop for Node {
    fn drop(&mut self) {
        self.links.clear();
        // SAFETY: after the filter is gone nobody uses the channels.
        unsafe {
            sys::pw_filter_destroy(self.filter.as_ptr());
            drop(Box::from_raw(self.channels));
        }
    }
}

/// Names of the nodes that belong to programs that play or record. A program that
/// records is an input for cpal, as if one could record from it.
pub fn programs() -> Result<HashSet<String>, pw::Error> {
    // Not pw::init(), as below.
    unsafe { sys::pw_init(ptr::null_mut(), ptr::null_mut()) };
    let main = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main, None)?;
    let core = context.connect_rc(None)?;
    let found = Rc::<RefCell<HashSet<String>>>::default();
    let names = found.clone();
    let registry = core.get_registry_rc()?;
    let _globals = registry
        .add_listener_local()
        .global(move |object| {
            if let Some(props) = object.props
                && (props.get("media.class")).is_some_and(|class| class.starts_with("Stream/"))
                && let Some(name) = props.get("node.name")
            {
                names.borrow_mut().insert(name.into());
            }
        })
        .register();
    let complete = Rc::new(Cell::new(false));
    let done = complete.clone();
    let _done = core
        .add_listener_local()
        .done(move |_, _| done.set(true))
        .register();
    core.sync(0)?;
    let end = Instant::now() + RETRY;
    while !complete.get() && Instant::now() < end {
        main.loop_().iterate(pw::loop_::Timeout::Finite(TICK));
    }
    Ok(found.take())
}

/// Works until there are no routes or PipeWire is gone.
fn serve(shared: &Mutex<Shared>) -> Result<(), pw::Error> {
    // Not pw::init(): cpal closes the library after its last stream.
    unsafe { sys::pw_init(ptr::null_mut(), ptr::null_mut()) };
    let main = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main, None)?;
    let core = context.connect_rc(None)?;
    let lost = Rc::new(Cell::new(false));
    let gone = lost.clone();
    let _errors = core
        .add_listener_local()
        .error(move |id, _, result, _| {
            // Any other error belongs to one link, and that is tried again.
            if id == pw::core::PW_ID_CORE && result == -libc::EPIPE {
                gone.set(true);
            }
        })
        .register();
    let graph = Rc::<RefCell<Graph>>::default();
    let (added, removed) = (graph.clone(), graph.clone());
    let registry = core.get_registry_rc()?;
    let _globals = registry
        .add_listener_local()
        .global(move |object| {
            if let Some(props) = object.props {
                added.borrow_mut().add(object.id, &object.type_, props);
            }
        })
        .global_remove(move |id| removed.borrow_mut().remove(id))
        .register();
    let mut nodes: Vec<Node> = vec![];
    while !lost.get() {
        let wanted = shared.lock().unwrap().routes.clone();
        if wanted.is_empty() {
            break;
        }
        nodes.retain(|n| wanted.iter().any(|r| r.fits(&n.route)));
        for route in wanted {
            match nodes.iter_mut().find(|n| route.fits(&n.route)) {
                Some(node) => node.gain.store(route.gain.to_bits(), Relaxed),
                None => nodes.extend(Node::new(&core, route)),
            }
        }
        let mut active = vec![];
        for node in &mut nodes {
            if node.connect(&core, &graph.borrow()) {
                active.push(node.route.id);
            }
        }
        shared.lock().unwrap().active = active;
        main.loop_().iterate(pw::loop_::Timeout::Finite(TICK));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route() -> Route {
        Route {
            id: 1,
            from: "mixer.in".into(),
            to: "speakers".into(),
            from_channel: 2,
            to_channel: 0,
            pair: true,
            gain: 1.,
        }
    }

    #[test]
    fn a_route_connects_its_own_channels() {
        let nodes = [(10, "mixer.in"), (20, "speakers"), (30, "liverex-route-1")];
        let mut graph = Graph {
            nodes: nodes.map(|(id, name)| (id, name.into())).into(),
            ..Graph::default()
        };
        let mut add = |id, node, place, input| {
            graph.ports.insert(id, Port { node, place, input });
        };
        // The numbers of the ports do not follow the channels.
        for channel in 0..4 {
            add(109 - channel, 10, channel, false);
        }
        for channel in 0..2 {
            add(200 + channel, 20, channel, true);
            add(300 + channel, 30, channel, true);
            add(310 + channel, 30, channel, false);
        }
        let wires = graph.wires(&route(), 30).unwrap();
        let ports: Vec<_> = wires.iter().map(|w| w.ports).collect();
        assert_eq!(ports, [(107, 300), (310, 200), (106, 301), (311, 201)]);
        assert_eq!(wires[0].nodes, (10, 30));
        assert_eq!(wires[1].nodes, (30, 20));
        // A route never takes other channels in place of missing ones.
        let far = Route {
            from_channel: 3,
            ..route()
        };
        assert_eq!(graph.wires(&far, 30), None);
        graph.remove(20);
        assert_eq!(graph.wires(&route(), 30), None);
    }

    #[test]
    fn a_phone_is_found_without_its_number() {
        let nodes = [(10, "bluez_input.AA_11.2"), (20, "mixer.in")];
        let graph = Graph {
            nodes: nodes.map(|(id, name)| (id, name.into())).into(),
            ..Graph::default()
        };
        assert_eq!(graph.node("bluez_input.AA_11"), Some(10));
        assert_eq!(graph.node("bluez_input.AA_1"), None);
        assert_eq!(graph.node("mixer"), None);
    }

    #[test]
    fn the_volume_changes_without_a_jump() {
        let from = [1.; 4800];
        let mut to = [0.; 4800];
        let last = amplify(&from, &mut to, 1., 0.1);
        assert_eq!(last, 0.1);
        assert_eq!(to[4799], 0.1);
        assert!(to.windows(2).all(|w| (w[0] - w[1]).abs() < 0.004));
        // At full volume the samples stay exactly the same.
        let last = amplify(&from, &mut to, last, 1.);
        amplify(&[0.123], &mut to, last, 1.);
        assert_eq!(to[0], 0.123);
        // 20 dB more.
        let mut to = [0.; 9600];
        assert_eq!(amplify(&[0.01; 9600], &mut to, 1., 10.), 10.);
        assert_eq!(to[9599], 0.01 * 10.);
    }

    #[test]
    fn only_the_volume_keeps_the_node() {
        let quiet = Route {
            gain: 0.5,
            ..route()
        };
        assert!(quiet.fits(&route()));
        let other = Route {
            to_channel: 2,
            ..route()
        };
        assert!(!other.fits(&route()));
    }
}
