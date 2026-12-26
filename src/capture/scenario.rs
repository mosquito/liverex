//! Whole sessions with devices played by hand, checked by what is on disk.

use super::{secondary::Manual, tap::tests::Device, *};
use liverex::project::Settings;
use std::path::Path;

const PERIOD: u64 = 512;

fn open(dir: &Path) -> Result<rusqlite::Connection> {
    Ok(rusqlite::Connection::open(dir.join("project.sqlite3"))?)
}

fn format(channels: u16) -> Format {
    Format {
        channels,
        rate: 48000,
        bits: 24,
    }
}

/// Without gates, so that every sample comes out as it went in.
fn layout(count: usize) -> String {
    let channel = serde_json::json!({"gate": -100, "dynamics": {"enabled": false}});
    serde_json::json!(vec![channel; count]).to_string()
}

struct Stage {
    dir: tempfile::TempDir,
    session: Session,
    main: Device,
    midi: mpsc::SyncSender<(u64, String, Vec<u8>)>,
}

fn stage(ring: usize) -> Result<Stage> {
    let dir = tempfile::tempdir()?;
    let mut project = Project::create(
        dir.path(),
        &Settings {
            device: "main".into(),
            format: format(1),
        },
    )?;
    project.event("gates.set", &layout(1))?;
    project.rec()?;
    project.store().check()?;
    let epoch = Instant::now();
    let (main, tap) = Device::new(epoch, ring, 1, 0);
    let (inputs, midi) = crate::midi::Inputs::manual();
    let session = Session {
        context: Context {
            store: project.store().clone(),
            epoch,
            master: main.shared.clone(),
            start: project.frame(),
        },
        project,
        device: "main".into(),
        shared: main.shared.clone(),
        tap,
        watch: Watch::new(Instant::now()),
        buffer: vec![],
        meter: None,
        channels: 1,
        rate: 48000,
        format: format(1),
        sources: vec![],
        inactive: vec![],
        layout: layout(2),
        others: vec![],
        closing: vec![],
        recording: true,
        midi: inputs,
        clicks: Default::default(),
        click: None,
        click_start: 0,
    };
    Ok(Stage {
        dir,
        session,
        main,
        midi,
    })
}

/// Identifies a frame, and survives 24 bits exactly.
fn stamp(frame: u64) -> f32 {
    (frame % 4000 + 1) as f32 / 8192.
}

fn click(frame: u64) -> f32 {
    if frame % 5000 == 2500 { 0.5 } else { 0. }
}

struct Row {
    device: String,
    start: u64,
    audio: Vec<f32>,
}

fn media(dir: &Path) -> Result<Vec<Row>> {
    let db = open(dir)?;
    let rows = db
        .prepare("SELECT device,path,start_frame,frame_count FROM segments ORDER BY id")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(device, path, start, count)| {
            let mut reader = wavpack::WavpackReader::open(dir.join(path))?.build()?;
            let float = reader.get_bits_per_sample()? == 32;
            let mut raw = vec![0; count as usize * reader.get_num_channels()? as usize];
            let read = reader.unpack_samples(&mut raw)?;
            assert_eq!(i64::from(read), count);
            Ok(Row {
                device,
                start: start as u64,
                audio: raw
                    .into_iter()
                    .map(|s| {
                        if float {
                            f32::from_bits(s as u32)
                        } else {
                            s as f32 / 8_388_608.
                        }
                    })
                    .collect(),
            })
        })
        .collect()
}

fn gaps(dir: &Path, source: &str) -> Result<Vec<(u64, Option<u64>, String)>> {
    let db = open(dir)?;
    let rows = db
        .prepare("SELECT frame,data FROM events WHERE kind='gap' ORDER BY frame,id")?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(frame, data)| {
            let data: serde_json::Value = serde_json::from_str(&data).unwrap();
            (data["source"] == source).then(|| {
                (
                    frame as u64,
                    data["frames"].as_u64(),
                    data["cause"].as_str().unwrap().to_owned(),
                )
            })
        })
        .collect())
}

/// Compares the clock source with what was played, sample by sample. The holes
/// come from the test, never from the recording under test. Returns the frames
/// covered.
fn compare(rows: &[Row], holes: &[(u64, u64)]) -> std::result::Result<u64, String> {
    let mut at = 0;
    for row in rows.iter().filter(|r| r.device == "main") {
        if row.start != at {
            return Err(format!("a period starts at {} instead of {at}", row.start));
        }
        for &sample in &row.audio {
            let lost = holes.iter().any(|&(a, n)| (a..a + n).contains(&at));
            let expected = if lost { 0. } else { stamp(at) };
            if sample != expected {
                return Err(format!("frame {at} is {sample} instead of {expected}"));
            }
            at += 1;
        }
    }
    Ok(at)
}

fn check_main(dir: &Path, holes: &[(u64, u64)]) -> Result<u64> {
    compare(&media(dir)?, holes).map_err(anyhow::Error::msg)
}

#[test]
fn the_comparison_notices_a_single_wrong_frame() {
    let row = |start: u64, end: u64| Row {
        device: "main".into(),
        start,
        audio: (start..end)
            .map(|f| {
                if (300..400).contains(&f) {
                    0.
                } else {
                    stamp(f)
                }
            })
            .collect(),
    };
    let holes = [(300, 100)];
    let good = || vec![row(0, 1000), row(1000, 2000)];
    assert_eq!(compare(&good(), &holes), Ok(2000));
    // Silence where sound survived, at the edges of the hole and far from it.
    for (period, frame) in [(0, 0), (0, 299), (0, 400), (0, 999), (1, 0), (1, 700)] {
        let mut rows = good();
        rows[period].audio[frame] = 0.;
        assert!(compare(&rows, &holes).is_err(), "{period} {frame}");
    }
    let mut rows = good();
    rows[0].audio[350] = 0.1;
    assert!(compare(&rows, &holes).is_err());
    let mut rows = good();
    rows[1].start += 1;
    assert!(compare(&rows, &holes).is_err());
}

/// Clicks of a secondary, on the timeline of the project.
fn clicks(dir: &Path, device: &str) -> Result<Vec<u64>> {
    let mut found = vec![];
    for row in media(dir)?.iter().filter(|r| r.device == device) {
        for (i, w) in row.audio.windows(3).enumerate() {
            if w[1] > 0.3 && w[1] >= w[0] && w[1] > w[2] {
                found.push(row.start + i as u64 + 1);
            }
        }
    }
    Ok(found)
}

/// The scenario from the review of #3367: a stuck database, a full ring, an
/// overrun during the backlog, a change of precision, and a finish with queues.
fn ordeal(crash: bool) -> Result<()> {
    let Stage {
        dir: _dir,
        mut session,
        mut main,
        midi,
    } = stage(16 * PERIOD as usize)?;
    let path = session.project.path().to_owned();
    let mut other = Manual::new(
        "aux",
        1,
        format(1),
        session.context.clone(),
        &session.layout,
    );
    // The second device starts 480 frames later.
    let (mut aux, tap) = Device::new(session.context.epoch, 48000, 1, 10_000_000);
    other.plug(tap, aux.shared.clone());
    let mut truth = vec![];
    let mut keys =
        crate::midi::Port::new("keys".into(), main.shared.clone(), midi, Default::default());
    // When each key was pressed and how much later its message arrived, in frames.
    let mut pressed: Vec<(u64, u64)> = vec![];
    let mut press = |frame: u64, delay: u64| {
        let time = (i128::from(frame + delay) * 1_000_000_000 / 48000) as i64;
        keys.receive(time, &[0x90, pressed.len() as u8, 100]);
        pressed.push((frame, delay));
    };
    let mut play = |main: &mut Device, aux: &mut Device, blocks: u64| {
        for _ in 0..blocks {
            main.play(PERIOD, stamp);
            for f in aux.played..aux.played + PERIOD {
                if click(f) > 0. {
                    truth.push(f + 480);
                }
            }
            aux.play(PERIOD, click);
        }
    };
    for _ in 0..12 {
        play(&mut main, &mut aux, 8);
        while session.pump()? > 0 {}
        other.pump();
    }
    press(main.played - 100, 0);
    let lock = rusqlite::Connection::open(path.join("project.sqlite3"))?;
    lock.execute_batch("BEGIN IMMEDIATE")?;
    // Sixteen periods fit, eight are lost; then an overrun in the middle of it.
    play(&mut main, &mut aux, 16);
    // The recorder gets no further than this before the change of files below, so
    // these two end up on either side of it.
    let edge = main.played;
    press(edge - 1, 0);
    press(edge, 0);
    play(&mut main, &mut aux, 4);
    // In the middle of the overflow, and inside the overrun, before any block has
    // told how long it is.
    press(main.played - 700, 0);
    main.xrun(1000);
    aux.xrun(3000);
    press(main.played - 500, 0);
    press(main.played - 400, 144);
    play(&mut main, &mut aux, 4);
    while session.pump()? > 0 {}
    other.pump();
    session.project.change_precision(32)?;
    other.precision(32);
    for _ in 0..12 {
        play(&mut main, &mut aux, 8);
        while session.pump()? > 0 {}
        other.pump();
    }
    press(main.played - 3000, 480);
    std::thread::sleep(Duration::from_millis(45));
    session.midi.flush(&mut session.project, false)?;
    // Finish with a full queue on both sides.
    play(&mut main, &mut aux, 14);
    let played = main.played;
    // Pressed while the recording was being closed.
    press(played + 900, 0);
    let lost = 12 * 8 + 16;
    let holes = [(lost * PERIOD, 8 * PERIOD + 1000)];
    let expected = [(
        lost * PERIOD,
        Some(8 * PERIOD + 1000),
        "xrun+overflow".to_owned(),
    )];
    let target = if crash {
        // What a crash leaves, taken while the database is still locked.
        while session.pump()? > 0 {}
        other.pump();
        std::thread::sleep(Duration::from_millis(1200));
        let copy = path.with_extension("crashed");
        copy_project(&path, &copy)?;
        liverex::recovery::recover(&copy)?;
        copy
    } else {
        path.clone()
    };
    lock.execute_batch("COMMIT")?;
    drop((main, aux));
    other.finish();
    session.finish(Ok(()))?;
    if crash {
        // The gap itself was in the queue of the locked database and is not on
        // record, so nothing but the test knows where silence belongs.
        assert!(gaps(&target, "main")?.is_empty());
        let end = check_main(&target, &holes)?;
        assert!(end > (lost + 8) * PERIOD, "recovered {end} of {played}");
    } else {
        assert_eq!(gaps(&target, "main")?, expected);
        assert_eq!(check_main(&target, &holes)?, played);
        let db = open(&target)?;
        let stored = db
            .prepare(
                "SELECT m.frame,s.start_frame,s.start_frame+s.frame_count FROM midi m
                 JOIN segments s ON s.id=m.segment ORDER BY m.id",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<(i64, i64, i64)>>>()?;
        assert_eq!(stored.len(), pressed.len());
        for (&(at, from, to), &(frame, delay)) in stored.iter().zip(&pressed) {
            // Off by the delay of its delivery and nothing else.
            let expected = (frame + delay).min(played);
            assert!(
                (at as u64).abs_diff(expected) <= 1,
                "pressed at {frame}, {delay} late, stored at {at}"
            );
            assert!(from <= at && at <= to, "{at} is not in {from}..{to}");
        }
        assert_eq!(stored[1].2, edge as i64);
        assert_eq!(stored[2].1, edge as i64);
        let end: i64 = db.query_row("SELECT end_frame FROM takes", [], |r| r.get(0))?;
        assert_eq!(end as u64, played);
        let found = gaps(&target, "aux")?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, Some(3000));
    }
    let found = clicks(&target, "aux")?;
    assert!(found.len() > 15, "{found:?}");
    for at in &found {
        let error = truth.iter().map(|t| t.abs_diff(*at)).min().unwrap();
        assert!(error <= 1, "a click at {at} is off by {error}");
    }
    // And the other way round: none of those that survived may be missing.
    let end = media(&target)?
        .iter()
        .filter(|r| r.device == "aux")
        .map(|r| r.start + r.audio.len() as u64)
        .max()
        .unwrap();
    for at in truth.iter().filter(|at| **at + 2 < end) {
        assert!(
            found.iter().any(|f| f.abs_diff(*at) <= 1),
            "the click at {at} is gone, {end} frames on record"
        );
    }
    Ok(())
}

#[test]
fn nothing_moves_through_a_stuck_database_overflow_overrun_and_finish() -> Result<()> {
    ordeal(false)
}

#[test]
fn nothing_moves_if_the_process_dies_in_the_middle_of_it() -> Result<()> {
    ordeal(true)
}

/// What another process would find now. Windows does not let it read the lock.
fn copy_project(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_project(&entry.path(), &target)?;
        } else if entry.file_name() != ".capture.lock" {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Runs itself again under a file size limit, the closest thing to a failing
/// disk that needs no privileges: write() returns an error, for large files only.
/// Windows has no such limit.
#[cfg(unix)]
#[test]
fn a_write_error_of_one_input_leaves_the_others_alone() -> Result<()> {
    const CHILD: &str = "LIVEREX_TEST_LIMITED";
    if std::env::var_os(CHILD).is_none() {
        let name = "capture::scenario::a_write_error_of_one_input_leaves_the_others_alone";
        let output = std::process::Command::new("sh")
            .args([
                "-c",
                "trap '' XFSZ; ulimit -f 800; exec \"$0\" --exact \"$1\" --nocapture",
            ])
            .arg(std::env::current_exe()?)
            .arg(name)
            .env(CHILD, "1")
            .output()?;
        let log = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{log}");
        assert!(log.contains("1 passed"), "{log}");
        return Ok(());
    }
    let Stage {
        dir: _dir,
        mut session,
        mut main,
        ..
    } = stage(48000)?;
    let path = session.project.path().to_owned();
    let mut other = Manual::new("aux", 1, format(8), session.context.clone(), &layout(9));
    let noise = |f: u64| ((f as u32).wrapping_mul(2_654_435_761) >> 16) as f32 / 65_536. - 0.5;
    let mut links = 0;
    for _ in 0..4 {
        let start = main.played * 1_000_000_000 / 48000;
        let (mut aux, tap) = Device::new(session.context.epoch, 48000, 8, start as i64);
        other.plug(tap, aux.shared.clone());
        links += 1;
        for _ in 0..400 {
            main.play(PERIOD, |_| 0.25);
            while session.pump()? > 0 {}
            aux.play(PERIOD, noise);
            other.pump();
            if !other.linked() {
                break;
            }
        }
        assert!(!other.linked(), "the limit must have been hit");
    }
    // The last one fails while finishing.
    let start = main.played * 1_000_000_000 / 48000;
    let (mut aux, tap) = Device::new(session.context.epoch, 96000, 8, start as i64);
    other.plug(tap, aux.shared.clone());
    for _ in 0..180 {
        aux.play(PERIOD, noise);
        main.play(PERIOD, |_| 0.25);
        while session.pump()? > 0 {}
    }
    drop(aux);
    other.finish();
    let played = main.played;
    drop(main);
    session.finish(Ok(()))?;
    let found = gaps(&path, "aux")?;
    assert_eq!(found.len(), links + 1, "{found:?}");
    assert!(found.iter().all(|g| g.2 == "error" && g.1.is_some()));
    let rows = media(&path)?;
    assert_eq!(rows[0].audio.len() as u64, played);
    let db = open(&path)?;
    let status: String = db.query_row("SELECT status FROM project", [], |r| r.get(0))?;
    assert_eq!(status, "finished");
    let kept: i64 = db.query_row(
        "SELECT min(frame_count) FROM segments WHERE device='aux'",
        [],
        |r| r.get(0),
    )?;
    assert!(kept > 0, "complete blocks must stay on record");
    Ok(())
}

#[test]
fn an_unplugged_input_leaves_a_gap_and_comes_back_in_place() -> Result<()> {
    let Stage {
        dir: _dir,
        mut session,
        mut main,
        ..
    } = stage(48000)?;
    let path = session.project.path().to_owned();
    let mut other = Manual::new("aux", 1, format(1), session.context.clone(), &layout(2));
    let mut lost_at = 0;
    for round in 0..2 {
        let start = main.played * 1_000_000_000 / 48000;
        let (mut aux, tap) = Device::new(session.context.epoch, 48000, 1, start as i64);
        let shared = aux.shared.clone();
        other.plug(tap, shared.clone());
        for _ in 0..100 {
            main.play(PERIOD, stamp);
            aux.play(PERIOD, click);
            while session.pump()? > 0 {}
            other.pump();
        }
        if round == 0 {
            lost_at = main.played;
            shared.fault.store(tap::LOST, Relaxed);
            other.pump();
            assert!(!other.linked());
            for _ in 0..50 {
                main.play(PERIOD, stamp);
                while session.pump()? > 0 {}
            }
        }
    }
    let back = lost_at + 50 * PERIOD;
    let played = main.played;
    drop(main);
    other.finish();
    session.finish(Ok(()))?;
    let found = gaps(&path, "aux")?;
    assert_eq!(found.len(), 1, "{found:?}");
    let (frame, length, cause) = &found[0];
    assert_eq!(cause, "disconnect");
    assert!(frame.abs_diff(lost_at) <= 1 && (frame + length.unwrap()).abs_diff(back) <= 1);
    assert_eq!(check_main(&path, &[])?, played);
    let rows = media(&path)?;
    assert_eq!(rows.iter().filter(|r| r.device == "aux").count(), 2);
    for at in clicks(&path, "aux")? {
        let own = if at < back { at } else { at - back };
        assert!((own % 5000).abs_diff(2500) <= 1, "a click at {at}");
    }
    Ok(())
}

#[test]
fn losing_the_clock_source_closes_everything_with_its_reason() -> Result<()> {
    let Stage {
        dir: _dir,
        mut session,
        mut main,
        ..
    } = stage(48000)?;
    let path = session.project.path().to_owned();
    for _ in 0..50 {
        main.play(PERIOD, stamp);
    }
    main.shared.fault.store(tap::LOST, Relaxed);
    let (_commands, rx) = mpsc::sync_channel(1);
    let outcome = session.capture(&rx);
    assert!(outcome.is_err());
    let played = main.played;
    drop(main);
    assert!(session.finish(outcome).is_err());
    let db = open(&path)?;
    let project: (i64, String, String) =
        db.query_row("SELECT frames,status,error FROM project", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    assert_eq!(
        project,
        (played as i64, "incomplete".into(), "Input lost".into())
    );
    let end: i64 = db.query_row("SELECT end_frame FROM takes", [], |r| r.get(0))?;
    assert_eq!(end as u64, played);
    assert_eq!(check_main(&path, &[])?, played);
    Ok(())
}

#[test]
fn an_input_that_cannot_create_its_file_tries_again() -> Result<()> {
    let Stage {
        dir: _dir,
        mut session,
        mut main,
        ..
    } = stage(48000)?;
    let path = session.project.path().to_owned();
    let mut other = Manual::new("aux", 1, format(1), session.context.clone(), &layout(2));
    let obstacle = path.join("media/aux_");
    std::fs::write(&obstacle, "")?;
    for round in 0..2 {
        let start = main.played * 1_000_000_000 / 48000;
        let (mut aux, tap) = Device::new(session.context.epoch, 48000, 1, start as i64);
        other.plug(tap, aux.shared.clone());
        for _ in 0..80 {
            main.play(PERIOD, stamp);
            aux.play(PERIOD, click);
            while session.pump()? > 0 {}
            other.pump();
        }
        assert_eq!(other.linked(), round == 1);
        if round == 0 {
            std::fs::remove_file(&obstacle)?;
        }
    }
    let played = main.played;
    drop(main);
    other.finish();
    session.finish(Ok(()))?;
    let found = gaps(&path, "aux")?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].2, "error");
    assert!((found[0].0 + found[0].1.unwrap()).abs_diff(80 * PERIOD) <= 1);
    assert_eq!(check_main(&path, &[])?, played);
    Ok(())
}
