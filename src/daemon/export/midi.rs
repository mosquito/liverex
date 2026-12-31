use super::*;
fn variable(data: &mut Vec<u8>, n: usize) {
    if n >= 128 {
        variable(data, n >> 7);
        *data.last_mut().unwrap() |= 128
    }
    data.push((n & 127) as u8)
}
type Point = (i64, Vec<u8>, Option<u32>);
fn save(w: &Work, plan: &Plan, file: &str, mut events: Vec<Point>) -> Result<()> {
    for e in plan.events.iter().filter(|e| e.kind == "metro") {
        let (beats, unit) = signature(string(&e.data["metro"]["signature"])?)?;
        let tempo = (60000000. / num(&e.data["bpm"]) as f64).round() as u32;
        let mut bytes = vec![255, 81, 3];
        bytes.extend(&tempo.to_be_bytes()[1..]);
        bytes.extend([
            0,
            255,
            88,
            4,
            beats as u8,
            unit.checked_ilog2().context("Invalid time signature")? as u8,
            24,
            8,
        ]);
        let label = if e.data["click"] == true {
            "Click on"
        } else {
            "Click off"
        };
        bytes.extend([0, 255, 1, label.len() as u8]);
        bytes.extend(label.as_bytes());
        events.push((e.frame, bytes, Some(tempo)))
    }
    events.sort_by_key(|e| (e.0, e.2.is_none()));
    let mut data = b"MThd\0\0\0\x06\0\0\0\x01\x25\x80MTrk\0\0\0\0".to_vec();
    let mut ticks = 0.;
    let mut written = 0;
    let mut tempo = 500000;
    let mut delta = |data: &mut Vec<u8>, frames: i64, t: u32| {
        ticks += frames as f64 * 9600e6 / (plan.rate as f64 * t as f64);
        let mut n = ticks.round() as usize - written;
        written += n;
        while n > 0xfffffff {
            data.extend([255, 255, 255, 127, 255, 1, 0]);
            n -= 0xfffffff
        }
        variable(data, n)
    };
    let mut pending = events.iter().peekable();
    let mut carry = None;
    for &(a, b) in &plan.spans {
        while let Some(e) = pending.next_if(|e| e.0 < a) {
            if e.2.is_some() {
                carry = Some(e)
            }
        }
        let mut pos = a;
        if let Some(e) = carry
            && pending.peek().is_none_or(|v| v.0 != a || v.2.is_none())
        {
            delta(&mut data, 0, tempo);
            data.extend(&e.1);
            tempo = e.2.unwrap()
        }
        while let Some(e) = pending.next_if(|e| e.0 < b) {
            delta(&mut data, e.0 - pos, tempo);
            data.extend(&e.1);
            pos = e.0;
            if let Some(t) = e.2 {
                tempo = t;
                carry = Some(e)
            }
        }
        delta(&mut data, b - pos, tempo);
        data.extend([255, 1, 0]);
    }
    data.extend([0, 255, 47, 0]);
    let len = u32::try_from(data.len() - 22)?;
    data[18..22].copy_from_slice(&len.to_be_bytes());
    w.write(file, &data)
}
pub(super) fn write(
    w: &Work,
    plan: &Plan,
    db: &rusqlite::Connection,
) -> Result<Vec<(String, String)>> {
    let mut files = vec![];
    if w.options["metronome"] == true {
        save(w, plan, "metronome.mid", vec![])?
    }
    if w.options["format"] == "STEMS" && w.options["markers"] == true {
        let marker = |frame, label: String| {
            let mut bytes = vec![255, 6];
            variable(&mut bytes, label.len());
            bytes.extend(label.as_bytes());
            (frame, bytes, None)
        };
        let events = plan
            .events
            .iter()
            .filter(|e| e.kind == "marker.add")
            .enumerate()
            .map(|(i, e)| marker(e.frame, format!("Marker {}", i + 1)))
            .chain(plan.marked(w).map(|(e, label)| marker(e.frame, label)))
            .collect();
        save(w, plan, "markers.mid", events)?
    }
    if db.table_exists(None, "midi")? {
        for port in db
            .prepare("SELECT DISTINCT port FROM midi ORDER BY port")?
            .query_map([], |r| r.get::<_, String>(0))?
        {
            let port = port?;
            let mut events = vec![];
            for row in db
                .prepare("SELECT frame,message FROM midi WHERE port=? ORDER BY frame,id")?
                .query_map([&port], |r| Ok((r.get(0)?, r.get::<_, Vec<u8>>(1)?)))?
            {
                w.check()?;
                let (frame, msg) = row?;
                let Some(&status) = msg.first() else { continue };
                let bytes = if status < 240 {
                    msg
                } else {
                    let mut b = vec![if status == 240 { 240 } else { 247 }];
                    let rest = &msg[usize::from(status == 240)..];
                    variable(&mut b, rest.len());
                    b.extend(rest);
                    b
                };
                events.push((frame, bytes, None))
            }
            let file = format!("MIDI {:02}.mid", files.len() + 1);
            save(w, plan, &file, events)?;
            files.push((file, port))
        }
    }
    Ok(files)
}
