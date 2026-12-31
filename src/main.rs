// A closed output pipe must not interrupt capture.
macro_rules! report {
    ($($arg:tt)*) => {{
        let _ = std::io::Write::write_fmt(&mut std::io::stdout(), format_args!("{}\n", format_args!($($arg)*)));
    }};
}

mod backend;
#[cfg_attr(not(target_os = "linux"), path = "bluetooth/none.rs")]
mod bluetooth;
mod capture;
mod cards;
mod click;
mod daemon;
mod midi;
mod output;
#[cfg(target_os = "linux")]
mod patchbay;
mod routes;

use anyhow::{Result, bail, ensure};
use cpal::traits::DeviceTrait;
use liverex::{
    audio::Format,
    project::{self, Project, Settings},
};
use std::path::Path;

/// The kernel joins the memory of a program into huge pages every ten seconds. The
/// thread that does it has the lowest priority and locks the memory meanwhile, so
/// on a busy computer the sound waits for it for 100 ms and more. The processes
/// that start from here inherit this.
#[cfg(target_os = "linux")]
fn keep_small_pages() {
    // SAFETY: it only sets a flag of this process. Without it everything works.
    unsafe { libc::prctl(libc::PR_SET_THP_DISABLE, 1, 0, 0, 0) };
}

fn main() -> Result<()> {
    #[cfg(target_os = "linux")]
    keep_small_pages();
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    backend::select(&mut args)?;
    if args == ["serve"] {
        return daemon::run();
    }
    if args == ["--version"] {
        println!("liverex {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let (path, id, bits, saved) = match args.as_slice() {
        [cmd, path] if cmd == "recover" => return liverex::recovery::recover(Path::new(path)),
        [cmd] if cmd == "outputs" => return click::list(),
        [cmd] if cmd == "midi" => {
            midi::list();
            return Ok(());
        }
        [cmd] if cmd == "midi-outputs" => {
            midi::list_outputs();
            return Ok(());
        }
        [cmd] if cmd == "inputs" => {
            for device in backend::inputs()? {
                if let (Ok(id), Ok(name), Ok(input)) = (
                    device.id(),
                    device.description(),
                    device.default_input_config(),
                ) && matches!(
                    input.sample_format(),
                    cpal::SampleFormat::F32
                        | cpal::SampleFormat::I16
                        | cpal::SampleFormat::I24
                        | cpal::SampleFormat::I32
                ) {
                    report!(
                        "{}",
                        serde_json::json!({"id":id.to_string(),"name":name.name(),"count":input.channels(),"rate":input.sample_rate()})
                    );
                }
            }
            return Ok(());
        }
        [cmd] if cmd == "list" => {
            for device in backend::inputs()? {
                match (device.id(), device.description()) {
                    (Ok(id), Ok(desc)) => report!("{id}\t{}", desc.name()),
                    _ => {
                        eprintln!("Cannot identify an input");
                    }
                }
            }
            return Ok(());
        }
        [cmd, root, id, rest @ ..] if cmd == "new" && rest.len() <= 1 => (
            Path::new(root),
            id.clone(),
            rest.first().map(|b| b.parse()).transpose()?.unwrap_or(18),
            None,
        ),
        [cmd, dir] if cmd == "resume" => {
            let path = Path::new(dir);
            let config = project::settings(path)?;
            (path, config.device, config.format.bits, Some(config.format))
        }
        _ => bail!("Use list, new ROOT INPUT_ID [BITS], or resume PROJECT"),
    };
    let device = backend::input(&id)?.ok_or_else(|| anyhow::anyhow!("Input unavailable"))?;
    let input = device.default_input_config()?;
    let format = Format {
        channels: input.channels(),
        rate: input.sample_rate(),
        bits,
    };
    format.validate()?;
    ensure!(saved.is_none_or(|f| f == format), "Input format changed");
    report!(
        "{} channels at {} Hz, {} bits",
        format.channels,
        format.rate,
        bits
    );
    let name = device
        .description()
        .map(|d| d.name().to_owned())
        .unwrap_or_default();
    capture::run(device, input, saved.is_none(), || match saved {
        Some(_) => Project::resume(path),
        None => Project::create_named(path, &Settings { device: id, format }, &name),
    })
}
