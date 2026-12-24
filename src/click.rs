use anyhow::{Context, Result, ensure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde_json::Value;
use std::{
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

pub fn list() -> Result<()> {
    for d in cpal::default_host().output_devices()? {
        if let (Ok(id), Ok(name), Ok(config)) = (d.id(), d.description(), d.default_output_config())
            && config.sample_format() == cpal::SampleFormat::F32
        {
            report!(
                "{}",
                serde_json::json!({"id":id.to_string(),"name":name.name(),"count":config.channels(),"rate":config.sample_rate()})
            );
        }
    }
    Ok(())
}

pub fn start(
    data: &str,
    clock: Arc<AtomicU64>,
    rate: u32,
    origin: u64,
) -> Result<Option<cpal::Stream>> {
    let v: Value = serde_json::from_str(data)?;
    if v["click"] != true || v["device"].is_null() {
        return Ok(None);
    }
    let d = cpal::default_host()
        .device_by_id(&v["device"].as_str().context("Missing output")?.parse()?)
        .context("Output unavailable")?;
    let cfg = d.default_output_config()?;
    ensure!(
        cfg.sample_rate() == rate && cfg.sample_format() == cpal::SampleFormat::F32,
        "Output format mismatch"
    );
    let n = cfg.channels() as usize;
    let m = &v["metro"];
    let first = m["first"].as_u64().context("Invalid output")? as usize;
    let width = if m["pair"] == true { 2 } else { 1 };
    ensure!(first > 0 && first + width <= n + 1, "Invalid output");
    let dir = std::env::var("LIVEREX_SAMPLES")?;
    let mut samples = Vec::new();
    for key in ["accent", "beat", "sub"] {
        let mut wav =
            hound::WavReader::open(std::path::Path::new(&dir).join(format!("{key}.wav")))?;
        let spec = wav.spec();
        ensure!(
            spec.channels == 1
                && spec.sample_rate == rate
                && spec.bits_per_sample == 16
                && wav.duration() > 0
                && wav.duration() <= rate * 5,
            "Use a mono PCM16 click at the project rate"
        );
        let gain = 10f32.powf(
            (m["level"].as_f64().unwrap_or(-60.)
                + m[format!("{key}Level")].as_f64().unwrap_or(-60.)) as f32
                / 20.,
        ) / 32768.;
        samples.push(
            wav.samples::<i16>()
                .map(|x| x.map(|s| gain * s as f32))
                .collect::<Result<Vec<_>, _>>()?,
        );
    }
    let (beats, unit) = m["signature"]
        .as_str()
        .and_then(|s| s.split_once('/'))
        .context("Missing meter")?;
    let beats = beats.parse::<usize>()?;
    let unit = unit.parse::<u32>()?;
    ensure!(unit.is_power_of_two() && unit <= 32, "Invalid beat unit");
    let division = m["division"].as_u64().context("Missing division")? as usize;
    let bpm = v["bpm"].as_f64().context("Missing tempo")?;
    ensure!(
        (1..=32).contains(&beats) && (1..=4).contains(&division) && (40.0..=240.0).contains(&bpm),
        "Invalid tempo"
    );
    let period = step_frames(rate, bpm, unit, division);
    let pattern: Vec<usize> = (0..beats * division)
        .map(|i| {
            if i % division != 0 {
                2
            } else if m["accents"]
                .as_array()
                .is_some_and(|a| a.iter().any(|b| b == (i / division)))
            {
                0
            } else {
                1
            }
        })
        .collect();
    let mut pos = 0usize;
    let mut voice = 0;
    let mut index = samples[0].len();
    let mut step = 0;
    let stream = d.build_output_stream(
        cfg.config(),
        move |out: &mut [f32], _| {
            let target = clock.load(Relaxed).saturating_sub(origin) as usize;
            if pos.abs_diff(target) > rate as usize / 10 {
                pos = target;
                step = (pos as f64 / period).ceil() as usize;
            } else if target > pos {
                pos += 1;
            } else if pos > target {
                pos -= 1;
            }
            out.fill(0.);
            for frame in out.chunks_exact_mut(n) {
                if pos >= (step as f64 * period).round() as usize {
                    voice = pattern[step % pattern.len()];
                    index = 0;
                    step += 1;
                }
                if let Some(&sample) = samples[voice].get(index) {
                    frame[first - 1..first - 1 + width].fill(sample);
                    index += 1;
                }
                pos += 1;
            }
        },
        |_| report!("CLICK_ERROR"),
        None,
    )?;
    stream.play()?;
    Ok(Some(stream))
}

fn step_frames(rate: u32, bpm: f64, unit: u32, division: usize) -> f64 {
    rate as f64 * 60. / bpm * 4. / unit as f64 / division as f64
}

#[test]
fn quarter_note_tempo_matches_the_export_clock() {
    assert_eq!(step_frames(48000, 120., 4, 1), 24000.);
    assert_eq!(step_frames(48000, 120., 16, 2), 3000.);
}
