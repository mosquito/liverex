use super::*;
use std::io::{Read, Write};
use std::process::{Child, Stdio};
struct Pipe(Child);
impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn ffmpeg() -> Command {
    // It takes every core it can get, and would inherit the priority of the
    // recorder. A recording that runs meanwhile goes first.
    #[cfg(unix)]
    let mut cmd = {
        let mut cmd = command("nice");
        cmd.args(["-n", "39", "ffmpeg"]);
        cmd
    };
    #[cfg(not(unix))]
    let mut cmd = command("ffmpeg");
    cmd.args(["-nostdin", "-v", "error", "-xerror", "-n"]);
    cmd
}
fn close(reader: &mut Option<Pipe>, w: &Work) -> Result<()> {
    if let Some(mut pipe) = reader.take() {
        let mut buf = [0; 65536];
        while pipe.0.stdout.as_mut().unwrap().read(&mut buf)? > 0 {
            w.check()?
        }
        ensure!(pipe.0.wait()?.success(), "Cannot decode WavPack")
    }
    Ok(())
}
pub(super) fn write(w: &Work, plan: &Plan) -> Result<()> {
    let bytes = if w.project["bits"] == 32 { 4 } else { 3 };
    let format = if bytes == 4 { "f32le" } else { "s24le" };
    let codec = string(&w.options["codec"])?;
    let extension = match codec {
        "WAV" => "wav",
        "Opus" => "opus",
        "AAC" => "m4a",
        _ => "flac",
    };
    let banks = array(&w.project["banks"]);
    let length = plan.spans.iter().map(|(a, b)| b - a).sum::<i64>();
    ensure!(length > 0, "Empty selection");
    for (index, bank) in banks.iter().enumerate() {
        let channels = num(&bank["count"]) as usize;
        let stride = bytes * channels;
        let mut cmd = ffmpeg();
        cmd.args([
            "-f",
            format,
            "-ar",
            &plan.rate.to_string(),
            "-ac",
            &channels.to_string(),
            "-i",
            "pipe:0",
        ]);
        let mut files = vec![];
        for (i, t) in tracks(&w.project, bank)?.iter().enumerate() {
            let name = t
                .name
                .replace(|c: char| c.is_control() || "\\/:*?\"<>|".contains(c), "_");
            let file = w.out.join(format!(
                "{:02} {name}.{}",
                i + 1 + num(&bank["offset"]) as usize,
                extension
            ));
            let filter = if let Some(r) = t.right {
                format!("pan=stereo|c0=c{}|c1=c{r}", t.left)
            } else {
                format!("pan=mono|c0=c{}", t.left)
            };
            cmd.args(["-map", "0:a", "-af", &filter, "-c:a"]);
            let width = if t.right.is_some() { 2 } else { 1 };
            let bitrate = format!("{}k", num(&w.options["bitrate"]) * width);
            match codec {
                "WAV" => cmd.arg(format!("pcm_{format}")).args(["-rf64", "auto"]),
                // Opus knows no other rate that keeps the whole range.
                "Opus" => cmd.args(["libopus", "-vbr", "on", "-ar", "48000", "-b:a", &bitrate]),
                "AAC" => {
                    let rate = plan.rate.min(96000).to_string();
                    cmd.args(["aac", "-ar", &rate, "-b:a", &bitrate])
                }
                _ => cmd.args(["flac", "-frame_size", "4096"]),
            };
            cmd.arg(&file);
            files.push(file);
        }
        let mut encoder = Pipe(cmd.stdin(Stdio::piped()).spawn()?);
        let mut reader = None;
        let mut current = None;
        let mut cursor = 0;
        let mut written = 0;
        let mut buf = vec![0; stride * 4096];
        plan.blocks(
            bank,
            w.options["raw"] == true,
            |start, count, segment, armed| {
                if let Some(s) = segment
                    && current != Some(s.id)
                {
                    close(&mut reader, w)?;
                    reader = Some(Pipe(
                        ffmpeg()
                            .arg("-i")
                            .arg(w.dir.join(&s.path))
                            .args(["-map", "0:a", "-f", format, "pipe:1"])
                            .stdout(Stdio::piped())
                            .spawn()?,
                    ));
                    cursor = s.start;
                    current = Some(s.id);
                }
                let mut pos = start;
                while pos < start + count {
                    w.check()?;
                    let skip = segment.is_some() && cursor < pos;
                    let n = if skip {
                        pos - cursor
                    } else {
                        start + count - pos
                    }
                    .min(4096);
                    let data = &mut buf[..n as usize * stride];
                    if segment.is_some() {
                        reader
                            .as_mut()
                            .unwrap()
                            .0
                            .stdout
                            .as_mut()
                            .unwrap()
                            .read_exact(data)
                            .context("Short WavPack segment")?;
                        cursor += n;
                        if skip {
                            continue;
                        }
                        for (i, on) in armed.iter().enumerate() {
                            if !on {
                                for frame in data.chunks_exact_mut(stride) {
                                    frame[i * bytes..(i + 1) * bytes].fill(0)
                                }
                            }
                        }
                    } else {
                        data.fill(0)
                    }
                    encoder.0.stdin.as_mut().unwrap().write_all(data)?;
                    pos += n;
                    written += n;
                    w.advance(
                        (index as i64 * length + written) as u64,
                        length as u64 * banks.len() as u64,
                    )
                }
                Ok(())
            },
        )?;
        drop(encoder.0.stdin.take());
        ensure!(encoder.0.wait()?.success(), "Cannot encode STEMS");
        close(&mut reader, w)?;
        for file in files {
            fs::OpenOptions::new().write(true).open(file)?.sync_all()?
        }
    }
    Ok(())
}
