//! The sound system that LiveRex records and plays through.
//!
//! On Linux there are two: PipeWire, which other programs can use at the same
//! time, and ALSA, which hands the interface to LiveRex alone.

use crate::cards;
use anyhow::{Context, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, Host, HostId};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

/// Does the same as `--backend`, for a service. The option goes first.
const VARIABLE: &str = "LIVEREX_BACKEND";
/// Tells a process that LiveRex starts for itself what to use. Such a process
/// never falls back: its devices would have names that the service cannot match.
const FIXED: &str = "LIVEREX_HOST";

static WANTED: OnceLock<HostId> = OnceLock::new();
static CHOICE: OnceLock<Choice> = OnceLock::new();

#[derive(Clone, Copy)]
struct Choice {
    id: HostId,
    fallback: bool,
}

/// Takes `--backend` out of the arguments.
pub fn select(args: &mut Vec<String>) -> Result<()> {
    let variable = || std::env::var(VARIABLE).ok().filter(|v| !v.is_empty());
    if let Some(name) = option(args)?.or_else(variable) {
        let _ = WANTED.set(parse(&name)?);
    }
    Ok(())
}

fn option(args: &mut Vec<String>) -> Result<Option<String>> {
    const NAME: &str = "--backend";
    let Some(i) = args
        .iter()
        .position(|a| a == NAME || a.strip_prefix(NAME).is_some_and(|a| a.starts_with('=')))
    else {
        return Ok(None);
    };
    let arg = args.remove(i);
    match arg.split_once('=') {
        Some((_, name)) => Ok(Some(name.into())),
        None if i < args.len() => Ok(Some(args.remove(i))),
        None => bail!("{NAME} needs a name"),
    }
}

#[cfg(target_os = "linux")]
fn parse(name: &str) -> Result<HostId> {
    match name {
        "pipewire" => Ok(HostId::PipeWire),
        "alsa" => Ok(HostId::Alsa),
        _ => bail!("Unknown backend {name}: use pipewire or alsa"),
    }
}

#[cfg(not(target_os = "linux"))]
fn parse(_: &str) -> Result<HostId> {
    bail!("--backend is available only on Linux")
}

#[cfg(target_os = "linux")]
fn resolve() -> Choice {
    use std::time::{Duration, Instant};
    /// PipeWire answers before its session manager has found the interfaces.
    const PATIENCE: Duration = Duration::from_secs(5);
    let settled = |id| Choice {
        id,
        fallback: false,
    };
    if let Some(id) = std::env::var(FIXED).ok().and_then(|v| parse(&v).ok()) {
        return settled(id);
    }
    let id = WANTED.get().copied().unwrap_or(HostId::PipeWire);
    if id != HostId::PipeWire {
        return settled(id);
    }
    let start = Instant::now();
    loop {
        match cpal::host_from_id(id) {
            Ok(_) => return settled(id),
            // Without a socket there is nobody to wait for.
            Err(_) if cpal::available_hosts().contains(&id) && start.elapsed() < PATIENCE => {
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e) => {
                eprintln!("Warning: {e}. LiveRex uses ALSA.");
                return Choice {
                    id: HostId::Alsa,
                    fallback: true,
                };
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn resolve() -> Choice {
    Choice {
        id: cpal::default_host().id(),
        fallback: false,
    }
}

fn choice() -> Choice {
    *CHOICE.get_or_init(resolve)
}

/// What is in use, in lower case.
pub fn name() -> String {
    choice().id.to_string()
}

/// Whether ALSA stands in for a PipeWire that is not there.
pub fn fallback() -> bool {
    choice().fallback
}

/// Makes a child process use the same sound system.
pub fn pass_on(cmd: &mut std::process::Command) {
    if cfg!(target_os = "linux") && CHOICE.get().is_some() {
        cmd.env(FIXED, name());
    }
}

pub fn host() -> Result<Host> {
    let id = choice().id;
    cpal::host_from_id(id).with_context(|| format!("{id} is unavailable"))
}

pub fn device(id: &str) -> Result<Option<Device>> {
    Ok(host()?.device_by_id(&id.parse()?))
}

/// The input with this ID. A project may have it from the other sound system.
pub fn input(id: &str) -> Result<Option<Device>> {
    if let Some(device) = device(id)? {
        return Ok(Some(device));
    }
    let mut list = inputs()?;
    let ids: Vec<_> = list
        .iter()
        .map(|d| d.id().map(|id| id.to_string()).unwrap_or_default())
        .collect();
    let ids: Vec<_> = ids.iter().map(String::as_str).collect();
    Ok(match cards::find(id, &ids, &cards::cards()) {
        cards::Match::Found(i) => Some(list.swap_remove(i)),
        _ => None,
    })
}

pub fn inputs() -> Result<Vec<Device>> {
    let devices = host()?.input_devices()?;
    let programs = programs();
    let program = |d: &Device| d.id().is_ok_and(|id| programs.contains(id.id()));
    Ok(devices
        .filter(|d| offered(d) && !(shared() && d.supports_output()) && !program(d))
        .collect())
}

/// The place where a program such as an AirPlay receiver plays into LiveRex. It is the
/// other end of an input, and nothing else belongs there.
fn private(d: &Device) -> bool {
    d.id().is_ok_and(|id| id.id().starts_with("liverex-in."))
}

/// Programs that record look like inputs.
#[cfg(target_os = "linux")]
fn programs() -> HashSet<String> {
    match shared() {
        true => crate::patchbay::programs().unwrap_or_default(),
        false => HashSet::new(),
    }
}
#[cfg(not(target_os = "linux"))]
fn programs() -> HashSet<String> {
    HashSet::new()
}

pub fn outputs() -> Result<Vec<Device>> {
    let devices = host()?.output_devices()?;
    // A program that plays something looks like an output. A real one can also be
    // listened to.
    Ok(devices
        .filter(|d| offered(d) && (!shared() || d.supports_input() && !private(d)))
        .collect())
}

/// A running stream. PipeWire reports a stream that LiveRex closes like a device
/// that was pulled out, so nobody may listen to its errors any more by then.
pub struct Stream {
    closed: Arc<AtomicBool>,
    stream: cpal::Stream,
}

impl Stream {
    /// `build` makes the stream. It must send the errors through the filter.
    pub fn new<E>(build: impl FnOnce(Filter) -> Result<cpal::Stream, E>) -> Result<Self, E> {
        let closed = Arc::new(AtomicBool::new(false));
        let stream = build(Filter(closed.clone()))?;
        Ok(Self { closed, stream })
    }

    pub fn play(&self) -> Result<(), cpal::Error> {
        cpal::traits::StreamTrait::play(&self.stream)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.closed.store(true, Relaxed);
    }
}

pub struct Filter(Arc<AtomicBool>);

impl Filter {
    pub fn errors(self, mut report: impl FnMut(cpal::Error)) -> impl FnMut(cpal::Error) {
        move |e| {
            if !self.0.load(Relaxed) {
                report(e);
            }
        }
    }
}

/// Called on the thread of a stream, from its callback. A busy computer must not
/// push this thread aside. The number is the one PipeWire gives to its clients,
/// below its own server. Threads that write files or encode stay as they are.
#[cfg(target_os = "linux")]
pub fn urgent() {
    use std::{cell::Cell, sync::Once};
    const PRIORITY: i32 = 83;
    static WARNED: Once = Once::new();
    thread_local!(static DONE: Cell<bool> = const { Cell::new(false) });
    if DONE.replace(true) || !shared() {
        return;
    }
    // SAFETY: all of it are numbers. Some systems have more of them than the priority.
    let mut param: libc::sched_param = unsafe { std::mem::zeroed() };
    param.sched_priority = PRIORITY;
    let policy = libc::SCHED_FIFO | libc::SCHED_RESET_ON_FORK;
    // Not sched_setscheduler, which always fails with the C library of Alpine.
    // SAFETY: it reads `param` and changes only the calling thread.
    let failed = unsafe { libc::pthread_setschedparam(libc::pthread_self(), policy, &param) };
    if failed != 0 {
        let e = std::io::Error::from_raw_os_error(failed);
        WARNED.call_once(|| {
            eprintln!("No realtime priority for the sound, a busy computer can interrupt it: {e}")
        });
    }
}
#[cfg(not(target_os = "linux"))]
pub fn urgent() {}

/// Whether other programs share the devices with LiveRex.
pub fn shared() -> bool {
    #[cfg(target_os = "linux")]
    return choice().id == HostId::PipeWire;
    #[cfg(not(target_os = "linux"))]
    false
}

fn offered(device: &Device) -> bool {
    !shared()
        || device.id().is_ok_and(|id| {
            device
                .description()
                .is_ok_and(|d| real(&id.to_string(), d.name()))
        })
}

/// Tells a device of PipeWire from the default ones, which repeat another, and
/// from the streams of programs, which do not describe themselves.
fn real(id: &str, name: &str) -> bool {
    !matches!(
        id,
        "pipewire:sink_default" | "pipewire:input_default" | "pipewire:output_default"
    ) && name != "unknown"
}

/// PipeWire has this function since 0.3.50, and Ubuntu 22.04 has 0.3.48. Without
/// a stand-in the program does not even start there. The older function fills the
/// first fields of the same structure.
#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
unsafe extern "C" fn pw_stream_get_time_n(
    stream: *mut libc::c_void,
    time: *mut libc::c_void,
    size: usize,
) -> libc::c_int {
    type Newer = unsafe extern "C" fn(*mut libc::c_void, *mut libc::c_void, usize) -> libc::c_int;
    unsafe extern "C" {
        fn pw_stream_get_time(stream: *mut libc::c_void, time: *mut libc::c_void) -> libc::c_int;
    }
    static NEWER: OnceLock<Option<Newer>> = OnceLock::new();
    // SAFETY: the library declares the function with these arguments, and the caller
    // passes a structure of `size` bytes, which is not smaller than the old one.
    unsafe {
        let newer = NEWER.get_or_init(|| {
            let found = libc::dlsym(libc::RTLD_NEXT, c"pw_stream_get_time_n".as_ptr());
            (!found.is_null()).then(|| std::mem::transmute::<*mut libc::c_void, Newer>(found))
        });
        match newer {
            Some(newer) => newer(stream, time, size),
            None => {
                time.cast::<u8>().write_bytes(0, size);
                pw_stream_get_time(stream, time)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_option_may_stand_anywhere_and_leaves_the_rest() {
        for line in [
            &["--backend=alsa", "new", "/srv", "id"][..],
            &["new", "--backend", "alsa", "/srv", "id"],
            &["new", "/srv", "id", "--backend=alsa"],
        ] {
            let mut line = args(line);
            assert_eq!(option(&mut line).unwrap().as_deref(), Some("alsa"));
            assert_eq!(line, ["new", "/srv", "id"]);
        }
        let mut line = args(&["serve"]);
        assert_eq!(option(&mut line).unwrap(), None);
        assert!(option(&mut args(&["serve", "--backend"])).is_err());
        assert!(parse("jack").is_err());
    }

    #[test]
    fn streams_and_default_devices_are_not_offered() {
        assert!(real(
            "pipewire:alsa_input.usb-XR18-00.pro-input-0",
            "X18/XR18 Pro"
        ));
        assert!(!real("pipewire:pw-record", "unknown"));
        assert!(!real("pipewire:output_default", "default_output"));
    }
}
