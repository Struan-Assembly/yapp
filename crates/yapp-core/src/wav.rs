//! Minimal WAV reader for tests and diagnostics (PCM 16-bit and 32-bit float).

use anyhow::{bail, Context, Result};

/// Reads a WAV file and returns mono samples and the sample rate.
pub fn read_mono(path: &std::path::Path) -> Result<(Vec<f32>, u32)> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        bail!("not a WAV file");
    }
    let mut pos = 12;
    let mut format: Option<(u16, u16, u32, u16)> = None;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into()?) as usize;
        let body = &data[pos + 8..(pos + 8 + size).min(data.len())];
        if id == b"fmt " {
            if body.len() < 16 {
                bail!("WAV format chunk is too short");
            }
            let tag = u16::from_le_bytes(body[0..2].try_into()?);
            let channels = u16::from_le_bytes(body[2..4].try_into()?);
            let rate = u32::from_le_bytes(body[4..8].try_into()?);
            let bits = u16::from_le_bytes(body[14..16].try_into()?);
            format = Some((tag, channels, rate, bits));
        } else if id == b"data" {
            let (tag, channels, rate, bits) = format.context("data chunk before fmt chunk")?;
            if rate == 0 {
                bail!("WAV file has a sample rate of 0");
            }
            let samples: Vec<f32> = match (tag, bits) {
                (1, 16) => body
                    .chunks_exact(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                    .collect(),
                (3, 32) => body
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect(),
                _ => bail!("unsupported WAV format {tag}/{bits}-bit"),
            };
            let ch = channels.max(1) as usize;
            let mono = samples
                .chunks(ch)
                .map(|f| f.iter().sum::<f32>() / f.len() as f32)
                .collect();
            return Ok((mono, rate));
        }
        pos += 8 + size + (size & 1);
    }
    bail!("no audio data in WAV file")
}

/// Writes mono samples as a 16-bit PCM WAV file.
pub fn write_mono16(path: &std::path::Path, samples: &[f32], rate: u32) -> Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
    }
    std::fs::write(path, out).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_what_it_reads() {
        let path = std::env::temp_dir().join(format!("yapp-wav-{}.wav", std::process::id()));
        let samples: Vec<f32> = (0..800).map(|i| (i as f32 / 40.0).sin() * 0.5).collect();
        super::write_mono16(&path, &samples, 16_000).unwrap();
        let (back, rate) = super::read_mono(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(back.len(), samples.len());
        assert!(back.iter().zip(&samples).all(|(a, b)| (a - b).abs() < 1e-4));
    }
}
