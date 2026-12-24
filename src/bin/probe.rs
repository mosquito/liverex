use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

fn update_peaks(samples: &[f32], peaks: &mut [f32]) {
    for frame in samples.chunks_exact(peaks.len()) {
        for (peak, sample) in peaks.iter_mut().zip(frame) {
            *peak = peak.max(sample.abs());
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let host = cpal::default_host();
    println!("Host: {:?}", host.id());
    let mut mixer = None;
    for device in host.input_devices()? {
        let description = device.description()?;
        let name = description.name();
        println!("Input: {name}");
        if name.contains("XR18") && mixer.replace(device).is_some() {
            return Err("More than one XR18 is connected.".into());
        }
    }
    let device = mixer.ok_or("No XR18 input found.")?;
    for mode in device.supported_input_configs()? {
        println!(
            "XR18: {} channels, {}-{} Hz, {}, buffer {:?} frames",
            mode.channels(),
            mode.min_sample_rate(),
            mode.max_sample_rate(),
            mode.sample_format(),
            mode.buffer_size()
        );
    }
    let config = device.default_input_config()?;
    println!(
        "Selected: {} channels, {} Hz, {}",
        config.channels(),
        config.sample_rate(),
        config.sample_format()
    );
    if config.sample_format() != cpal::SampleFormat::F32 {
        return Err("The peak meter requires an f32 input.".into());
    }

    let channels = usize::from(config.channels());
    let peaks: Arc<[AtomicU32]> = (0..channels).map(|_| AtomicU32::new(0)).collect();
    let meters = peaks.clone();
    let mut block = vec![0.0; channels];
    let frames = Arc::new(AtomicUsize::new(0));
    let count = frames.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let stream = device.build_input_stream(
        config.config(),
        move |samples: &[f32], _| {
            block.fill(0.0);
            update_peaks(samples, &mut block);
            for (meter, peak) in meters.iter().zip(&block) {
                // Positive f32 values have the same order as their unsigned bits.
                meter.fetch_max(peak.to_bits(), Relaxed);
            }
            count.store(samples.len() / channels, Relaxed);
        },
        move |err| {
            let _ = tx.send(err);
        },
        None,
    )?;
    stream.play()?;
    println!("Peak levels in dBFS. A dash indicates digital silence.");
    for _ in 0..5 {
        std::thread::sleep(Duration::from_secs(1));
        if let Ok(err) = rx.try_recv() {
            return Err(err.into());
        }
        let size = frames.swap(0, Relaxed);
        if size == 0 {
            return Err("No input frames received. Check microphone access.".into());
        }
        println!("Last block: {size} frames");
        for (index, meter) in peaks.iter().enumerate() {
            let peak = f32::from_bits(meter.swap(0, Relaxed));
            print!(" {:02}:", index + 1);
            if peak == 0.0 {
                print!("     -");
            } else {
                print!("{:6.1}", 20.0 * peak.log10());
            }
            if (index + 1) % 6 == 0 || index + 1 == channels {
                println!();
            }
        }
    }
    Ok(())
}

#[test]
fn peaks_keep_channel_order_across_blocks() {
    let mut peaks = [0.0; 3];
    update_peaks(&[-0.8, 0.1, 0.0, 0.2, 0.3, 0.0], &mut peaks);
    update_peaks(&[0.4, -0.5, 0.0], &mut peaks);
    assert_eq!(peaks, [0.8, 0.5, 0.0]);
}
