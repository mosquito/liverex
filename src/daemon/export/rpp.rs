use super::*;
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use std::fmt::Write;
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace(['"', '\n', '\r'], "'"))
}
fn device_label(name: &str) -> &str {
    let model = name
        .split_once(", USB Audio")
        .map_or(name, |(model, _)| model.trim());
    match model {
        "X18/XR18" | "BEHRINGER X18/XR18" => "XR18",
        "" => name,
        _ => model,
    }
}

fn item(
    out: &mut String,
    rate: f64,
    pos: i64,
    count: i64,
    skip: i64,
    source: (&str, &str),
    channel: (usize, i8),
) -> Result<()> {
    writeln!(
        out,
        "    <ITEM\n      POSITION {:.10}\n      LENGTH {:.10}\n      LOOP 0\n      BEAT 0\n      SOFFS {:.10}\n      PLAYRATE 1 1 0 -1 0 0.0025\n      VOLPAN 1 {} 1 -1\n      CHANMODE {}\n      <SOURCE {}\n        FILE {}\n      >\n    >",
        pos as f64 / rate,
        count as f64 / rate,
        skip as f64 / rate,
        channel.1,
        channel.0,
        source.0,
        quote(source.1)
    )?;
    Ok(())
}
/// A track with an empty item for each event. REAPER shows its notes as text.
fn comments(out: &mut String, events: &[log::Entry], end: f64) -> Result<()> {
    let mut placed: Vec<_> = events
        .iter()
        .filter_map(|e| Some((e.position?, e.short())))
        .collect();
    placed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut items: Vec<(f64, Vec<String>)> = vec![];
    for (at, text) in placed {
        // Close ones share an item, or nobody could read them.
        match items.last_mut().filter(|(start, _)| at < start + 1.) {
            Some((_, lines)) => lines.push(text),
            None => items.push((at, vec![text])),
        }
    }
    out.push_str("  <TRACK\n    NAME \"Events\"\n");
    for (i, (at, lines)) in items.iter().enumerate() {
        let next = items.get(i + 1).map_or(end, |(next, _)| *next);
        let length = (next - at).clamp(1., 10.);
        writeln!(
            out,
            "    <ITEM\n      POSITION {at:.10}\n      LENGTH {length:.10}\n      <NOTES"
        )?;
        for line in lines {
            writeln!(out, "        |{line}")?
        }
        out.push_str("      >\n    >\n")
    }
    out.push_str("  >\n");
    Ok(())
}
/// `media` has the file of each track by its first channel, if the project does
/// not use the recorded files themselves.
pub(super) fn write(
    w: &Work,
    plan: &Plan,
    midi: Vec<(String, String)>,
    media: Option<HashMap<usize, String>>,
) -> Result<()> {
    let kind = match w.options["media"].as_str() {
        Some("FLAC") => "FLAC",
        Some("Opus") => "OPUS",
        Some("Vorbis") => "VORBIS",
        // REAPER reads MP4 files with its video decoder.
        Some("ALAC") => "VIDEO",
        _ => "WAVPACK",
    };
    let rate = plan.rate as f64;
    let mut out = format!(
        "<REAPER_PROJECT 0.1 \"7.0\" 0\n  TIMELOCKMODE 0\n  TEMPO 120 4 4\n  SAMPLERATE {} 1 0\n",
        plan.rate
    );
    let events = if w.options["events"] != false {
        log::entries(w, plan)?
    } else {
        vec![]
    };
    if !events.is_empty() {
        // The bar keeps REAPER from reading a line as a part of the project.
        out.push_str("  <NOTES 0 2\n");
        for line in log::lines(w, &events)? {
            writeln!(out, "    |{line}")?
        }
        out.push_str("  >\n")
    }
    for (i, &(a, b)) in plan.takes.iter().enumerate() {
        let id = i + 1;
        writeln!(
            out,
            "  MARKER {id} {:.10} \"Take {id}\" 1 0 1\n  MARKER {id} {:.10} \"\" 1 0 1",
            a as f64 / rate,
            b as f64 / rate
        )?
    }
    if w.options["markers"] != false {
        let own = plan.events.iter().filter(|e| e.kind == "marker.add");
        let own = own
            .enumerate()
            .map(|(i, e)| (e, format!("Marker {}", i + 1)));
        for (i, (e, label)) in own.chain(plan.marked(w)).enumerate() {
            writeln!(
                out,
                "  MARKER {} {:.10} {} 0 0 1",
                plan.takes.len() + i + 1,
                e.frame as f64 / rate,
                quote(&label)
            )?
        }
    }
    let mut tempo = plan.events.iter().filter(|e| e.kind == "metro").peekable();
    if let Some(first) = tempo.peek() {
        out.push_str("  <TEMPOENVEX\n    ACT 1 -1\n");
        if first.frame != 0 {
            out.push_str("    PT 0 120 1 262148 0 1\n")
        }
        // The last field says that the point sets a time signature. REAPER shows
        // none without it.
        for e in tempo {
            let (n, d) = signature(string(&e.data["metro"]["signature"])?)?;
            writeln!(
                out,
                "    PT {:.10} {} 1 {} 0 1",
                e.frame as f64 / rate,
                e.data["bpm"],
                65536 * d + n
            )?
        }
        out.push_str("  >\n")
    }
    fs::create_dir(w.out.join("icons"))?;
    let mut images = HashMap::new();
    let banks = array(&w.project["banks"]);
    for (index, bank) in banks.iter().enumerate() {
        let label = device_label(string(&bank["name"])?);
        let duplicate = banks.iter().enumerate().any(|(i, other)| {
            i != index && other["name"].as_str().map(device_label) == Some(label)
        });
        let device = if duplicate {
            format!("{label} #{}", index + 1)
        } else {
            label.to_owned()
        };
        for track in tracks(&w.project, bank)? {
            w.check()?;
            let preset = &track.preset;
            let icon = &icons()[preset];
            let path = string(&icon[0])?;
            let color = string(&icon[1])?.replace("var(--mint)", "#82edbf");
            let rgb = hex::decode(&color[1..])?;
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 24 24"><path d="{path}" fill="none" stroke="{color}" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
            );
            if !images.contains_key(&svg) {
                let file = format!(
                    "icons/{}.png",
                    if preset == "Aux" { "Aux_" } else { preset }
                );
                let tree = usvg::Tree::from_str(&svg, &usvg::Options::default())?;
                let mut image = tiny_skia::Pixmap::new(96, 96).context("Cannot allocate icon")?;
                resvg::render(&tree, tiny_skia::Transform::default(), &mut image.as_mut());
                w.write(&file, &image.encode_png()?)?;
                images.insert(svg.clone(), file);
            }
            writeln!(
                out,
                "  <TRACK\n    NAME {}\n    TRACKIMGFN {}\n    PEAKCOL {}",
                quote(&format!("{device} {}", track.name)),
                quote(&images[&svg]),
                u32::from_le_bytes([rgb[0], rgb[1], rgb[2], 1])
            )?;
            plan.blocks(bank, false, |pos, count, segment, armed| {
                let Some(file) = segment else { return Ok(()) };
                let l = armed[track.left];
                let r = track.right.is_some_and(|j| armed[j]);
                if !l && !r {
                    return Ok(());
                }
                let side = if track.right.is_none() || l == r {
                    0
                } else if l {
                    -1
                } else {
                    1
                };
                if let Some(media) = &media {
                    let own = &media[&(num(&bank["offset"]) as usize + track.left)];
                    // One side of a pair, or the file as it is.
                    let mode = match (track.right, l, r) {
                        (Some(_), true, false) => 3,
                        (Some(_), false, true) => 4,
                        _ => 0,
                    };
                    return item(&mut out, rate, pos, count, pos, (kind, own), (mode, side));
                }
                let channel = if l { track.left } else { track.left + 1 };
                ensure!(channel < 128, "Unsupported REAPER channel");
                let mode = 3 + channel + 64 * usize::from(channel >= 64) + 64 * usize::from(l && r);
                item(
                    &mut out,
                    rate,
                    pos,
                    count,
                    pos - file.start,
                    (kind, &file.target),
                    (mode, side),
                )
            })?;
            out.push_str("  >\n")
        }
    }
    for (file, port) in midi {
        writeln!(out, "  <TRACK\n    NAME {}", quote(&format!("MIDI {port}")))?;
        item(&mut out, rate, 0, plan.frames, 0, ("MIDI", &file), (0, 0))?;
        out.push_str("  >\n")
    }
    if !events.is_empty() {
        comments(&mut out, &events, plan.frames as f64 / rate)?
    }
    out.push_str(">\n");
    w.write("session.rpp", out.as_bytes())
}

#[test]
fn short_device_labels() {
    assert_eq!(device_label("X18/XR18, USB Audio 6"), "XR18");
    assert_eq!(device_label("BEHRINGER X18/XR18"), "XR18");
    assert_eq!(device_label("Zoom R16, USB Audio"), "Zoom R16");
    assert_eq!(device_label("MacBook Microphone"), "MacBook Microphone");
}
