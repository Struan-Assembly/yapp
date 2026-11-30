//! Decodes audio and video files (m4a, mp3, wav, mp4) to mono 16 kHz samples
//! with Symphonia, in pure Rust.

use std::fs::File;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::{audio, SAMPLE_RATE};

/// File types Yapp can transcribe, for error messages.
pub const FORMATS: &str = "m4a, mp3, wav or mp4";

/// Reads the first audio track of `path` and returns it as mono 16 kHz
/// samples. Packets are downmixed and resampled as they are decoded, so only
/// the 16 kHz result is held in memory, not the file's own rate and channels.
pub fn decode_file(path: &Path) -> Result<Vec<f32>> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let file = File::open(path).with_context(|| format!("opening {name}"))?;
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| match e {
            Error::IoError(e) if e.kind() != std::io::ErrorKind::UnexpectedEof => anyhow!("reading {name}: {e}"),
            _ => anyhow!("{name} is not a file Yapp can read: use {FORMATS}"),
        })?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| anyhow!("{name} has no audio track"))?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| anyhow!("{name} has no audio track"))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|_| anyhow!("the audio in {name} uses a codec Yapp cannot decode: use {FORMATS}"))?;

    let mut out = Vec::new();
    let mut stream: Option<Stream16k> = None;
    let mut planes: Vec<Vec<f32>> = Vec::new();
    let mut mono: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            // A file cut short ends where it ends.
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => bail!("reading {name}: {e}"),
        };
        if packet.track_id != track_id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(b) => b,
            // One damaged frame is skipped, as players do.
            Err(Error::DecodeError(_)) => continue,
            Err(e) => bail!("decoding {name}: {e}"),
        };
        let rate = buf.spec().rate();
        if rate == 0 {
            bail!("{name} has a sample rate of 0");
        }
        let s = stream.get_or_insert_with(|| Stream16k::new(rate));
        if s.from_rate != rate {
            bail!("{name} changes sample rate partway through");
        }
        buf.copy_to_vecs_planar::<f32>(&mut planes);
        let n = buf.frames();
        let live = &planes[..buf.num_planes().max(1).min(planes.len())];
        mono.clear();
        mono.extend((0..n).map(|i| live.iter().map(|p| p[i]).sum::<f32>() / live.len() as f32));
        s.push(&mono, &mut out);
    }
    match stream {
        Some(s) => s.finish(&mut out),
        None => bail!("{name} has no audio to decode"),
    }
    if out.is_empty() {
        bail!("{name} has no audio to decode");
    }
    Ok(out)
}

/// Resamples a stream to 16 kHz block by block with [`audio::resample`],
/// giving the same samples as resampling the whole stream at once.
///
/// Output sample `j` sits at input position `j * down / up`. Each block starts
/// at an output index that is a multiple of `up`, so its input position is a
/// whole sample, and the input slice carries a margin of whole `down` steps on
/// each side wider than the filter, so every output sees the same taps.
struct Stream16k {
    from_rate: u32,
    up: usize,
    down: usize,
    /// Input margin in samples, a multiple of `down`.
    margin: usize,
    /// Outputs per block, a multiple of `up`.
    block: usize,
    /// Input not yet dropped; `buf[0]` is input sample `offset`.
    buf: Vec<f32>,
    offset: usize,
    /// Outputs written so far.
    emitted: usize,
}

impl Stream16k {
    fn new(from_rate: u32) -> Self {
        let g = gcd(from_rate, SAMPLE_RATE);
        let (up, down) = ((SAMPLE_RATE / g) as usize, (from_rate / g) as usize);
        // The resampler's filter reaches 16 / cutoff input samples each side.
        let ratio = from_rate as f64 / SAMPLE_RATE as f64;
        let reach = (16.0 * ratio.max(1.0) / 0.97).ceil() as usize + 2;
        let margin = reach.div_ceil(down) * down;
        // About ten seconds of output per block.
        let block = (SAMPLE_RATE as usize * 10).div_ceil(up) * up;
        Self { from_rate, up, down, margin, block, buf: Vec::new(), offset: 0, emitted: 0 }
    }

    /// Input position of output `j`, for `j` a multiple of `up`.
    fn input_at(&self, j: usize) -> usize {
        j / self.up * self.down
    }

    fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.buf.extend_from_slice(input);
        loop {
            let (j0, j1) = (self.emitted, self.emitted + self.block);
            let end = self.input_at(j1) + self.margin;
            if end > self.offset + self.buf.len() {
                return;
            }
            let start = self.input_at(j0).saturating_sub(self.margin).max(self.offset);
            let res = audio::resample(&self.buf[start - self.offset..end - self.offset], self.from_rate, SAMPLE_RATE);
            let skip = (self.input_at(j0) - start) / self.down * self.up;
            out.extend_from_slice(&res[skip..skip + self.block]);
            self.emitted = j1;
            // Keep the left margin of the next block.
            let keep_from = self.input_at(j1).saturating_sub(self.margin).max(self.offset);
            self.buf.drain(..keep_from - self.offset);
            self.offset = keep_from;
        }
    }

    fn finish(self, out: &mut Vec<f32>) {
        let start = self.input_at(self.emitted).saturating_sub(self.margin).max(self.offset);
        let res = audio::resample(&self.buf[start - self.offset..], self.from_rate, SAMPLE_RATE);
        let skip = (self.input_at(self.emitted) - start) / self.down * self.up;
        if res.len() > skip {
            out.extend_from_slice(&res[skip..]);
        }
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Block-by-block resampling leaves no seams: it matches resampling the
    /// whole signal, whatever sizes the decoder's packets come in.
    #[test]
    fn streamed_resample_matches_whole_buffer() {
        for rate in [44_100u32, 48_000, 8_000, 22_050] {
            let n = rate as usize * 23 + 777;
            let input: Vec<f32> = (0..n)
                .map(|i| {
                    let t = i as f32 / rate as f32;
                    0.4 * (2.0 * std::f32::consts::PI * 300.0 * t).sin() + 0.2 * (2.0 * std::f32::consts::PI * 2_100.0 * t).sin()
                })
                .collect();
            let whole = audio::resample(&input, rate, SAMPLE_RATE);
            let mut s = Stream16k::new(rate);
            let mut out = Vec::new();
            for packet in input.chunks(1_152) {
                s.push(packet, &mut out);
            }
            s.finish(&mut out);
            assert_eq!(out.len(), whole.len(), "{rate} Hz");
            let worst = out.iter().zip(&whole).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(worst < 1e-6, "{rate} Hz: differs by {worst}");
        }
    }
}
