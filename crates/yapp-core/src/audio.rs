//! Resampling and silence trimming for recorded speech.

use std::f64::consts::PI;

/// Resamples mono audio from `from_rate` to `to_rate` with a windowed-sinc filter.
/// Runs on a whole buffer after recording, so quality matters more than latency.
pub fn resample(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from_rate as f64 / to_rate as f64;
    // Low-pass at the lower of the two Nyquist frequencies.
    let cutoff = if ratio > 1.0 { 1.0 / ratio } else { 1.0 } * 0.97;
    let half_taps: f64 = 16.0 / cutoff;
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    let last = input.len() as i64 - 1;

    for j in 0..out_len {
        let center = j as f64 * ratio;
        let start = (center - half_taps).ceil().max(0.0) as i64;
        let end = ((center + half_taps).floor() as i64).min(last);
        let mut acc = 0.0f64;
        let mut norm = 0.0f64;
        for k in start..=end {
            let x = k as f64 - center;
            let w = sinc(x * cutoff) * blackman(x / half_taps);
            acc += input[k as usize] as f64 * w;
            norm += w;
        }
        out.push(if norm.abs() > 1e-9 { (acc / norm) as f32 } else { 0.0 });
    }
    out
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

/// Blackman window over x in [-1, 1].
fn blackman(x: f64) -> f64 {
    if x.abs() > 1.0 {
        return 0.0;
    }
    let n = (x + 1.0) / 2.0;
    0.42 - 0.5 * (2.0 * PI * n).cos() + 0.08 * (4.0 * PI * n).cos()
}

/// Root mean square level of a block of samples.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Cuts leading and trailing silence, keeping a little padding around speech.
/// Returns `None` when there is less than `min_speech_ms` of speech.
pub fn trim_silence(samples: &[f32], rate: u32, min_speech_ms: u32) -> Option<Vec<f32>> {
    let frame = (rate as usize * 20) / 1000; // 20 ms frames
    if frame == 0 || samples.len() < frame {
        return None;
    }
    let levels: Vec<f32> = samples.chunks(frame).map(rms).collect();

    // Noise floor: a low percentile of frame levels.
    let mut sorted = levels.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let floor = sorted[sorted.len() / 10];
    let threshold = (floor * 3.0).max(0.006);

    let voiced: Vec<bool> = levels.iter().map(|&l| l > threshold).collect();
    let speech_frames = voiced.iter().filter(|&&v| v).count();
    if (speech_frames * 20) < min_speech_ms as usize {
        return None;
    }
    let first = voiced.iter().position(|&v| v)?;
    let last = voiced.iter().rposition(|&v| v)?;

    let pad = (rate as usize * 250) / 1000;
    let start = (first * frame).saturating_sub(pad);
    let end = ((last + 1) * frame + pad).min(samples.len());
    Some(samples[start..end].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, rate: u32, secs: f32, amp: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize)
            .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn resample_keeps_length_ratio_and_level() {
        let input = tone(440.0, 48_000, 1.0, 0.5);
        let out = resample(&input, 48_000, 16_000);
        assert_eq!(out.len(), 16_000);
        let level = rms(&out[1000..15000]);
        assert!((level - 0.5 / 2f32.sqrt()).abs() < 0.01, "level {level}");
    }

    #[test]
    fn resample_removes_content_above_new_nyquist() {
        let input = tone(12_000.0, 48_000, 1.0, 0.5);
        let out = resample(&input, 48_000, 16_000);
        assert!(rms(&out[1000..15000]) < 0.01);
    }

    #[test]
    fn trim_finds_speech_and_rejects_silence() {
        let rate = 16_000;
        let mut audio = vec![0.0005f32; rate as usize];
        audio.extend(tone(300.0, rate, 1.0, 0.3));
        audio.extend(vec![0.0005f32; rate as usize]);
        let trimmed = trim_silence(&audio, rate, 200).unwrap();
        let secs = trimmed.len() as f32 / rate as f32;
        assert!(secs > 1.0 && secs < 1.6, "kept {secs}s");

        assert!(trim_silence(&vec![0.0005f32; rate as usize * 2], rate, 200).is_none());
    }
}
