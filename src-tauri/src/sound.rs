//! A short, soft tone that marks the moment the microphone is live.

use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

/// Plays the start tone on a background thread. Failures are only logged.
pub fn play_start() {
    std::thread::spawn(|| {
        if let Err(e) = play() {
            log::warn!("start sound failed: {e:#}");
        }
    });
}

fn play() -> anyhow::Result<()> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("no output device"))?;
    let supported = device.default_output_config()?;
    if supported.sample_format() != cpal::SampleFormat::F32 {
        anyhow::bail!("output format {:?} not supported", supported.sample_format());
    }
    let rate = supported.sample_rate() as f32;
    let channels = supported.channels() as usize;
    let mut n = 0usize;
    let stream = device.build_output_stream::<f32, _, _>(
        supported.config(),
        move |out: &mut [f32], _| {
            for frame in out.chunks_mut(channels.max(1)) {
                let t = n as f32 / rate;
                // Two quick notes rising a fifth, each with a fast decay.
                let (freq, start) = if t < 0.045 { (880.0, 0.0) } else { (1318.5, 0.045) };
                let local = t - start;
                let env = if t < 0.14 { (-local * 55.0).exp() * (local * 900.0).min(1.0) } else { 0.0 };
                let s = 0.09 * env * (2.0 * std::f32::consts::PI * freq * t).sin();
                for x in frame.iter_mut() {
                    *x = s;
                }
                n += 1;
            }
        },
        |e| log::warn!("output stream error: {e}"),
        None,
    )?;
    stream.play()?;
    std::thread::sleep(Duration::from_millis(220));
    Ok(())
}
