use anyhow::{Context, Result, ensure};
use cpal::{
    SampleFormat,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

fn ppm(reference: f64, other: f64) -> f64 {
    (other / reference - 1.) * 1e6
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(
        args.len() == 2 && args[0] != args[1],
        "Specify two different device IDs"
    );
    let host = cpal::default_host();
    let (tx, rx) = mpsc::sync_channel(64);
    let mut streams = vec![];
    let origin = Instant::now();
    for (i, id) in args.iter().enumerate() {
        let d = host
            .device_by_id(&id.parse()?)
            .context("Input unavailable")?;
        let cfg = d.default_input_config()?;
        ensure!(
            cfg.sample_format() == SampleFormat::F32,
            "The probe requires float input"
        );
        let (rate, n) = (cfg.sample_rate() as u64, cfg.channels() as usize);
        let mut frames = 0u64;
        let mut next = 0;
        let sender = tx.clone();
        let err = tx.clone();
        streams.push(d.build_input_stream(
            cfg.config(),
            move |data: &[f32], info| {
                let ts = info.timestamp();
                let latency = ts.callback.duration_since(ts.capture).as_secs_f64();
                let t = origin.elapsed().as_secs_f64() - latency;
                for (j, frame) in data.chunks_exact(n).enumerate() {
                    if frames >= next && frame[0].abs() >= 0.25 {
                        let _ = sender.try_send(Some((
                            i,
                            frames as f64 / rate as f64,
                            t + j as f64 / rate as f64,
                            latency,
                        )));
                        next = frames + rate;
                    }
                    frames += 1;
                }
            },
            move |_| {
                let _ = err.try_send(None);
            },
            None,
        )?);
    }
    for s in &streams {
        s.play()?;
    }
    let mut first = None;
    let mut events = [None, None];
    println!("seconds,offset_ms,drift_ppm,master_latency_ms,other_latency_ms");
    loop {
        let (i, frame, time, latency) = rx
            .recv_timeout(Duration::from_secs(120))?
            .context("Input lost")?;
        events[i] = Some((frame, time, latency));
        if let [Some(a), Some(b)] = events
            && (a.1 - b.1).abs() < 0.5
        {
            let (x, y) = *first.get_or_insert((a.0, b.0));
            let elapsed = a.0 - x;
            println!(
                "{elapsed:.6},{:.4},{:.4},{:.4},{:.4}",
                (b.1 - a.1) * 1000.,
                if elapsed == 0. {
                    0.
                } else {
                    ppm(elapsed, b.0 - y)
                },
                1000. * a.2,
                1000. * b.2
            );
            events = [None, None];
        }
    }
}
#[test]
fn signed_drift() {
    assert!((ppm(100., 100.01) - 100.).abs() < 1e-6);
    assert!((ppm(100., 99.99) + 100.).abs() < 1e-6);
}
