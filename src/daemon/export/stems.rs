use super::*;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::{Child, Stdio};
use wavpack::WavpackReader;
struct Pipe(Child);
impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
/// FFmpeg takes every core it can get, and a recording that runs meanwhile goes
/// first. On Linux it inherits the low priority of the export thread.
fn ffmpeg() -> Command {
    #[cfg(not(target_os = "macos"))]
    let mut cmd = command("ffmpeg");
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut cmd = command("nice");
        cmd.args(["-n", "19", "ffmpeg"]);
        cmd
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const IDLE_PRIORITY_CLASS: u32 = 0x40;
        cmd.creation_flags(IDLE_PRIORITY_CLASS);
    }
    cmd.args(["-nostdin", "-v", "error", "-xerror", "-n"]);
    cmd
}

/// Homebrew, for one, builds FFmpeg without Vorbis.
pub(super) fn can_write(codec: &str) -> Result<bool> {
    let encoder = match codec {
        "Opus" => "libopus",
        "Vorbis" => "libvorbis",
        // The others are part of every FFmpeg.
        _ => return Ok(true),
    };
    let mut cmd = command("ffmpeg");
    cmd.args(["-hide_banner", "-v", "error", "-h"]);
    let answer = cmd.arg(format!("encoder={encoder}")).output();
    let answer = answer.context("Cannot start FFmpeg")?;
    // It reports success for an unknown encoder too.
    Ok(answer.stdout.starts_with(b"Encoder "))
}

/// One recorded file, read from its start.
enum Source {
    /// Decodes on several cores.
    Ffmpeg(Pipe),
    /// FFmpeg refuses three to eight channels: WavPack does not store their
    /// count for a layout without speakers, and an interface has none.
    Library(WavpackReader, Vec<i32>),
}
impl Source {
    fn open(path: &Path, channels: usize, format: &str) -> Result<Self> {
        if (3..=8).contains(&channels) {
            return Ok(Self::Library(WavpackReader::open(path)?.build()?, vec![]));
        }
        let mut cmd = ffmpeg();
        cmd.arg("-i").arg(path);
        cmd.args(["-map", "0:a", "-f", format, "pipe:1"]);
        Ok(Self::Ffmpeg(Pipe(cmd.stdout(Stdio::piped()).spawn()?)))
    }

    /// Fills `data` with whole frames, `bytes` for each sample.
    fn read(&mut self, data: &mut [u8], bytes: usize) -> Result<()> {
        match self {
            Self::Ffmpeg(pipe) => pipe
                .0
                .stdout
                .as_mut()
                .unwrap()
                .read_exact(data)
                .context("Short WavPack segment"),
            Self::Library(reader, samples) => {
                samples.resize(data.len() / bytes, 0);
                let frames = reader.unpack_samples(samples)? as usize;
                let channels = reader.get_num_channels()? as usize;
                ensure!(frames * channels == samples.len(), "Short WavPack segment");
                // A damaged block comes out as silence.
                ensure!(reader.get_num_errors()? == 0, "Cannot decode WavPack");
                for (out, sample) in data.chunks_exact_mut(bytes).zip(samples) {
                    out.copy_from_slice(&sample.to_le_bytes()[..bytes]);
                }
                Ok(())
            }
        }
    }

    fn close(self, w: &Work) -> Result<()> {
        if let Self::Ffmpeg(mut pipe) = self {
            let mut buf = [0; 65536];
            while pipe.0.stdout.as_mut().unwrap().read(&mut buf)? > 0 {
                w.check()?
            }
            ensure!(pipe.0.wait()?.success(), "Cannot decode WavPack")
        }
        Ok(())
    }
}
/// Writes one file for each track, all of one length, and names them by the first
/// channel of the track in the project.
pub(super) fn write(
    w: &Work,
    plan: &Plan,
    folder: &str,
    codec: &str,
    raw: bool,
) -> Result<HashMap<usize, String>> {
    let bytes = if w.project["bits"] == 32 { 4 } else { 3 };
    let format = if bytes == 4 { "f32le" } else { "s24le" };
    let extension = match codec {
        "WAV" => "wav",
        "Opus" => "opus",
        "Vorbis" => "ogg",
        "AAC" | "ALAC" => "m4a",
        _ => "flac",
    };
    let banks = array(&w.project["banks"]);
    let length = plan.spans.iter().map(|(a, b)| b - a).sum::<i64>();
    ensure!(length > 0, "Empty selection");
    ensure!(
        can_write(codec)?,
        "FFmpeg on this computer cannot write {codec}. Choose another format."
    );
    fs::create_dir_all(w.out.join(folder))?;
    let mut names = HashMap::new();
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
            let offset = num(&bank["offset"]) as usize;
            let name = format!("{folder}{:02} {name}.{extension}", i + 1 + offset);
            let file = w.out.join(&name);
            names.insert(offset + t.left, name);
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
                "Vorbis" => {
                    // It has no such bitrates for a higher rate.
                    let rate = if plan.rate == 44100 { "44100" } else { "48000" };
                    cmd.args(["libvorbis", "-ar", rate, "-b:a", &bitrate])
                }
                "ALAC" => cmd.arg("alac"),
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
        let mut reader: Option<Source> = None;
        let mut current = None;
        let mut cursor = 0;
        let mut written = 0;
        let mut buf = vec![0; stride * 4096];
        plan.blocks(bank, raw, |start, count, segment, armed| {
            if let Some(s) = segment
                && current != Some(s.id)
            {
                if let Some(done) = reader.take() {
                    done.close(w)?;
                }
                reader = Some(Source::open(&w.dir.join(&s.path), channels, format)?);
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
                    reader.as_mut().unwrap().read(data, bytes)?;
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
        })?;
        drop(encoder.0.stdin.take());
        ensure!(encoder.0.wait()?.success(), "Cannot encode STEMS");
        if let Some(done) = reader {
            done.close(w)?;
        }
        for file in files {
            fs::OpenOptions::new().write(true).open(file)?.sync_all()?
        }
    }
    Ok(names)
}
