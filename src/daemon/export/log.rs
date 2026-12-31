//! What happened to the project, as text for a person.
use super::*;
use chrono::{Local, NaiveDateTime, TimeDelta};

const TIME: &str = "%Y-%m-%d %H:%M:%S";

fn local(ms: &V) -> Option<NaiveDateTime> {
    let ms = ms.as_i64().filter(|ms| *ms > 0)?;
    Some(
        chrono::DateTime::from_timestamp_millis(ms)?
            .with_timezone(&Local)
            .naive_local(),
    )
}
fn stamp(s: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d_%H-%M-%S").ok()
}
/// Names and reasons come from outside, and each entry is one line.
fn line(s: &str) -> String {
    s.split(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) struct Entry {
    at: Option<NaiveDateTime>,
    /// Seconds from the beginning of the exported files.
    pub position: Option<f64>,
    text: String,
}
impl Entry {
    /// With the time of the day.
    pub fn short(&self) -> String {
        let at = self.at.map(|t| t.format("%H:%M:%S ").to_string());
        at.unwrap_or_default() + &self.text
    }
}

/// The dropouts and the starts are from the project itself, which keeps all of
/// them. The rest is from the events of the recorder, as far as it still has them.
pub(super) fn entries(w: &Work, plan: &Plan) -> Result<Vec<Entry>> {
    let id = string(&w.project["id"])?;
    let main: Vec<_> = plan
        .segments
        .iter()
        .filter(|s| s.device == w.project["device"])
        .collect();
    let clock = |frame: i64| {
        let s = main
            .iter()
            .rev()
            .find(|s| s.start <= frame)
            .or(main.first())?;
        stamp(&s.started)?.checked_add_signed(TimeDelta::milliseconds(
            (frame - s.start).saturating_mul(1000) / plan.rate,
        ))
    };
    // The recorder knows only the time of the day, to about a second.
    let frame = |at: NaiveDateTime| {
        main.iter().rev().find_map(|s| {
            let ms = (at - stamp(&s.started)?).num_milliseconds();
            let frame = s.start + ms.saturating_mul(plan.rate) / 1000;
            (ms >= 0).then_some(frame).filter(|f| *f < s.end)
        })
    };
    let mut list = vec![];
    let mut add = |at, position, text: String| {
        list.push(Entry {
            at,
            position,
            text: line(&text),
        })
    };
    if let Some(first) = main.first() {
        add(
            clock(first.start),
            plan.position(first.start, 0),
            "Started".into(),
        );
    }
    let mut resumed = false;
    for (e, label) in plan.notes() {
        let gap = e.kind == "gap";
        resumed |= !gap;
        let length = if gap {
            num(&e.data["frames"]) as i64
        } else {
            0
        };
        let label = if gap { label } else { "Resumed".into() };
        add(clock(e.frame), plan.position(e.frame, length), label);
    }
    for e in array(&w.project["journal"]) {
        let message = e["message"].as_str().unwrap_or_default();
        if e["project"] != id && !message.ends_with(id)
            || !e["gap"].is_null()
            || message == format!("Started {id}")
            || resumed && message == format!("Resumed {id}")
        {
            continue;
        }
        let mut text = message
            .strip_suffix(id)
            .unwrap_or(message)
            .trim()
            .to_owned();
        if let Some(reason) = e["reason"].as_str().filter(|r| !r.is_empty()) {
            text.push_str(&format!(". {reason}"));
        }
        if let Some(until) = local(&e["until"]) {
            text.push_str(&format!(" (until {})", until.format(TIME)));
        }
        let at = local(&e["at"]);
        let position = at.and_then(frame).and_then(|f| plan.position(f, 0));
        add(at, position, text);
    }
    list.sort_by_key(|e| e.at);
    Ok(list)
}

pub(super) fn lines(w: &Work, list: &[Entry]) -> Result<Vec<String>> {
    let id = string(&w.project["id"])?;
    let mut out = vec![
        format!("LiveRex project {id}"),
        "Date and time, position in the export, event".into(),
        String::new(),
    ];
    for Entry { at, position, text } in list {
        let at = at.map_or("-".into(), |t| t.format(TIME).to_string());
        let position = position.map_or("-".into(), |s| {
            let ms = (s * 1000.).round() as i64;
            format!(
                "{}:{:02}:{:02}.{:03}",
                ms / 3_600_000,
                ms / 60_000 % 60,
                ms / 1000 % 60,
                ms % 1000
            )
        });
        out.push(format!("{at:<19}  {position:<11}  {text}"));
    }
    Ok(out)
}
