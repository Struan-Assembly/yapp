//! Resampling and silence trimming for recorded speech.

use std::f64::consts::PI;

/// Resamples mono audio from `from_rate` to `to_rate` with a windowed-sinc filter.
/// Runs on a whole buffer after recording, so quality matters more than latency.
pub fn resample(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate || input.is_empty() {
        return input.to_vec();
    }
    // A rate of 0 comes only from a broken file or device; it has no audio.
    if from_rate == 0 || to_rate == 0 {
        return Vec::new();
    }
    let ratio = from_rate as f64 / to_rate as f64;
    // Low-pass at the lower of the two Nyquist frequencies.
    let cutoff = if ratio > 1.0 { 1.0 / ratio } else { 1.0 } * 0.97;
    let half_taps: f64 = 16.0 / cutoff;
    let weight = |x: f64| sinc(x * cutoff) * blackman(x / half_taps);
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    let last = input.len() as i64 - 1;

    // Output sample j sits at input position j * down / up. With the rates
    // reduced by their gcd there are only `up` distinct fractional positions,
    // so the filter weights for each are computed once instead of per sample.
    let g = gcd(from_rate, to_rate);
    let (up, down) = ((to_rate / g) as usize, (from_rate / g) as usize);
    if up > MAX_PHASES {
        return resample_direct(input, out_len, ratio, half_taps, weight);
    }
    let first = (-half_taps).ceil() as i64;
    let taps = (2.0 * half_taps).floor() as usize + 2;
    let table: Vec<Vec<f64>> = (0..up)
        .map(|phase| {
            let frac = phase as f64 / up as f64;
            (0..taps).map(|i| weight(first as f64 + i as f64 - frac)).collect()
        })
        .collect();

    let mut out = Vec::with_capacity(out_len);
    for j in 0..out_len {
        let pos = j * down;
        let (base, phase) = ((pos / up) as i64, pos % up);
        let center = base as f64 + phase as f64 / up as f64;
        // Same tap range as computing each weight on the fly: within half_taps of center.
        let start = (center - half_taps).ceil().max(0.0) as i64;
        let end = ((center + half_taps).floor() as i64).min(last);
        let w = &table[phase];
        let mut acc = 0.0f64;
        let mut norm = 0.0f64;
        for k in start..=end {
            let wk = w[(k - base - first) as usize];
            acc += input[k as usize] as f64 * wk;
            norm += wk;
        }
        out.push(if norm.abs() > 1e-9 { (acc / norm) as f32 } else { 0.0 });
    }
    out
}

/// Above this many filter phases (unusual rate pairs) the table would be too
/// large, and weights are computed per sample instead.
const MAX_PHASES: usize = 4096;

fn resample_direct(
    input: &[f32],
    out_len: usize,
    ratio: f64,
    half_taps: f64,
    weight: impl Fn(f64) -> f64,
) -> Vec<f32> {
    let last = input.len() as i64 - 1;
    let mut out = Vec::with_capacity(out_len);
    for j in 0..out_len {
        let center = j as f64 * ratio;
        let start = (center - half_taps).ceil().max(0.0) as i64;
        let end = ((center + half_taps).floor() as i64).min(last);
        let mut acc = 0.0f64;
        let mut norm = 0.0f64;
        for k in start..=end {
            let w = weight(k as f64 - center);
            acc += input[k as usize] as f64 * w;
            norm += w;
        }
        out.push(if norm.abs() > 1e-9 { (acc / norm) as f32 } else { 0.0 });
    }
    out
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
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

/// Quietest frame level (RMS) that can count as speech, about -54 dBFS.
pub const MIN_SPEECH_RMS: f32 = 0.002;

/// Whether any 20 ms frame is loud enough to count as speech.
pub fn has_sound(samples: &[f32], rate: u32) -> bool {
    let frame = ((rate as usize * 20) / 1000).max(1);
    samples.chunks(frame).any(|f| rms(f) > MIN_SPEECH_RMS)
}

/// Level of the loudest 20 ms frame, in dBFS, for logs.
pub fn loudest_db(samples: &[f32], rate: u32) -> f32 {
    let frame = ((rate as usize * 20) / 1000).max(1);
    let peak = samples.chunks(frame).map(rms).fold(0.0f32, f32::max);
    20.0 * peak.max(1e-6).log10()
}

/// Cuts leading and trailing silence, keeping a little padding around speech.
/// Returns `None` when there is less than `min_speech_ms` of speech.
pub fn trim_silence(samples: &[f32], rate: u32, min_speech_ms: u32) -> Option<Vec<f32>> {
    let frame = (rate as usize * 20) / 1000; // 20 ms frames
    if frame == 0 || samples.len() < frame {
        return None;
    }
    let levels: Vec<f32> = samples.chunks(frame).map(rms).collect();

    // Noise floor: a low percentile of frame levels. Whether there is speech
    // at all is judged against it, so a noisy room with nobody talking is
    // dropped instead of sent to the model.
    let mut sorted = levels.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let floor = sorted[sorted.len() / 10];
    // Speech must be 6 dB over the floor. 10 dB dropped a quiet one-word
    // dictation from a USB mic whose speech was only 10 dB over its noise.
    // The absolute minimum is -54 dBFS: a USB microphone at a low input level
    // put whole spoken sentences under the old -44 dBFS bar.
    let speech = (floor * 2.0).max(MIN_SPEECH_RMS);
    let speech_frames = levels.iter().filter(|&&l| l > speech).count();
    if (speech_frames * 20) < min_speech_ms as usize {
        return None;
    }
    // Where speech starts and ends uses a lower bar, capped at -40 dBFS: when
    // speech fills the whole recording the floor is speech, not noise, and a
    // quiet first or last word must not be cut.
    let edge = speech.min(0.01);
    let first = levels.iter().position(|&l| l > edge)?;
    let last = levels.iter().rposition(|&l| l > edge)?;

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
    fn resample_table_matches_per_sample_weights() {
        let input: Vec<f32> = tone(440.0, 44_100, 0.5, 0.4).iter().zip(tone(3_000.0, 44_100, 0.5, 0.2)).map(|(a, b)| a + b).collect();
        let fast = resample(&input, 44_100, 16_000);
        let ratio = 44_100.0 / 16_000.0;
        let cutoff = 0.97 / ratio;
        let half = 16.0 / cutoff;
        let slow = resample_direct(&input, fast.len(), ratio, half, |x| sinc(x * cutoff) * blackman(x / half));
        assert_eq!(fast.len(), slow.len());
        let worst = fast.iter().zip(&slow).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(worst < 1e-5, "differs by {worst}");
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

    #[test]
    fn trim_keeps_speech_from_a_quiet_microphone() {
        // Speech around -46 dBFS over a -66 dBFS floor, as a low input gain gives.
        let rate = 16_000;
        let floor = vec![0.0005f32; rate as usize];
        let speech = tone(220.0, rate, 2.0, 0.007);
        let audio = [floor.clone(), speech, floor].concat();
        let secs = trim_silence(&audio, rate, 200).unwrap().len() as f32 / rate as f32;
        assert!(secs >= 2.0, "kept {secs}s");
    }

    /// Uniform noise with the given RMS, the same every run.
    fn noise(n: usize, rms_level: f32) -> Vec<f32> {
        let mut x: u32 = 7;
        let amp = rms_level * 3f32.sqrt();
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((x >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) * amp
            })
            .collect()
    }

    #[test]
    fn trim_keeps_one_quiet_word_over_mic_noise() {
        // From a real miss: "Test." in 1.6 s, loudest -38 dBFS, over a
        // noise floor around -48 dBFS. The word rises and falls over 0.35 s.
        let rate = 16_000;
        let n = (rate as f32 * 1.6) as usize;
        let mut audio = noise(n, 0.004);
        let (start, len) = (rate as usize / 2, (rate as f32 * 0.35) as usize);
        for i in 0..len {
            let env = (std::f32::consts::PI * i as f32 / len as f32).sin();
            let t = i as f32 / rate as f32;
            audio[start + i] += env * 0.017 * (2.0 * std::f32::consts::PI * 180.0 * t).sin();
        }
        assert!(trim_silence(&audio, rate, 200).is_some(), "the word was dropped as silence");
    }

    #[test]
    fn trim_drops_a_noisy_room_with_nobody_talking() {
        // Steady noise around -36 dBFS, above the edge bar but with no speech in it.
        let mut x: u32 = 1;
        let noise: Vec<f32> = (0..32_000)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 8) as f32 / (1u32 << 24) as f32 * 0.054 - 0.027
            })
            .collect();
        assert!(rms(&noise) > 0.01);
        assert!(trim_silence(&noise, 16_000, 200).is_none());
    }

    #[test]
    fn trim_keeps_quiet_first_and_last_words() {
        let rate = 16_000;
        let quiet = || tone(200.0, rate, 0.4, 0.02);
        let speech = [quiet(), tone(300.0, rate, 1.0, 0.3), quiet()].concat();

        // Speech touching both ends of the recording is kept whole.
        assert_eq!(trim_silence(&speech, rate, 200).unwrap().len(), speech.len());

        // With silence around it, only the silence beyond the padding goes.
        let silence = vec![0.0005f32; rate as usize];
        let audio = [silence.clone(), speech.clone(), silence].concat();
        let trimmed = trim_silence(&audio, rate, 200).unwrap();
        let secs = trimmed.len() as f32 / rate as f32;
        assert!(secs >= 1.8 && secs < 2.4, "kept {secs}s");
    }
}
