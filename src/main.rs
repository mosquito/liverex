use std::io::Write;
// A closed output pipe must not interrupt capture.
macro_rules! report {
    ($($arg:tt)*) => {{
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

mod capture;

use anyhow::{Result, bail, ensure};
use cpal::traits::{DeviceTrait, HostTrait};
use liverex::{
    audio::Format,
    project::{self, Project, Settings},
};
use std::path::Path;

fn main() -> Result<()> {
    let host = cpal::default_host();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (path, id, bits, saved) = match args.as_slice() {
        [cmd] if cmd == "list" => {
            for device in host.input_devices()? {
                match (device.id(), device.description()) {
                    (Ok(id), Ok(desc)) => report!("{id}\t{}", desc.name()),
                    _ => {
                        let _ = writeln!(std::io::stderr(), "Cannot identify an input");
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
    let device = host
        .device_by_id(&id.parse()?)
        .ok_or_else(|| anyhow::anyhow!("Input unavailable"))?;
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
    capture::run(device, input, || match saved {
        Some(_) => Project::resume(path),
        None => Project::create(path, &Settings { device: id, format }),
    })
}
