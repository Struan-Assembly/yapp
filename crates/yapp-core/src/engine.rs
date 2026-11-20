//! Speech-to-text with NVIDIA Parakeet TDT 0.6B v3 exported to ONNX.
//!
//! The model is three graphs:
//! - preprocessor: 16 kHz waveform -> 128-bin log-mel features
//! - encoder: features -> one acoustic embedding per 80 ms frame
//! - decoder + joint: (embedding, previous token, LSTM state) -> token logits
//!   followed by duration logits
//!
//! Decoding is greedy Token-and-Duration Transducer (TDT) search: at each frame
//! the joint picks a token and how many frames to advance.

use std::path::Path;
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::{TensorElementType, ValueType};
use ort::value::Tensor;

use crate::pipeline::Timings;
use crate::SAMPLE_RATE;

/// Files that make up a model directory.
pub const MODEL_FILES: [&str; 4] = [
    "nemo128.onnx",
    "encoder-model.int8.onnx",
    "decoder_joint-model.int8.onnx",
    "vocab.txt",
];

/// Most tokens the decoder may emit without advancing a frame.
const MAX_SYMBOLS_PER_FRAME: usize = 10;

pub struct Engine {
    _env: Environment,
    preprocessor: Session,
    encoder: Session,
    decoder: Session,
    vocab: Vec<String>,
    blank: usize,
    state_dims: [[usize; 3]; 2],
    int_inputs_i64: bool,
}

fn ort_err<E: std::fmt::Display>(e: E) -> anyhow::Error {
    anyhow!("ONNX Runtime: {e}")
}

impl Engine {
    /// Loads the model from a directory holding [`MODEL_FILES`].
    pub fn load(dir: &Path) -> Result<Self> {
        for f in MODEL_FILES {
            if !dir.join(f).is_file() {
                bail!("model file missing: {f}");
            }
        }
        let env = ort::init().with_name("yapp").build().map_err(ort_err)?;
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8);
        let open = |file: &str| -> Result<Session> {
            Session::builder(&env)
                .map_err(ort_err)?
                .with_optimization_level(GraphOptimizationLevel::All)
                .map_err(ort_err)?
                .with_intra_threads(threads)
                .map_err(ort_err)?
                .commit_from_file(dir.join(file))
                .map_err(ort_err)
                .with_context(|| format!("loading {file}"))
        };
        let preprocessor = open(MODEL_FILES[0])?;
        let encoder = open(MODEL_FILES[1])?;
        let decoder = open(MODEL_FILES[2])?;

        let vocab = load_vocab(&dir.join(MODEL_FILES[3]))?;
        let blank = vocab
            .iter()
            .position(|t| t == "<blk>")
            .context("vocab has no <blk> token")?;

        let dims_of = |name: &str| -> Result<[usize; 3]> {
            let outlet = decoder
                .inputs()
                .iter()
                .find(|o| o.name() == name)
                .with_context(|| format!("decoder input {name} missing"))?;
            match outlet.dtype() {
                ValueType::Tensor { shape, .. } if shape.len() == 3 => {
                    Ok([shape[0].max(1) as usize, 1, shape[2].max(1) as usize])
                }
                other => bail!("unexpected shape for {name}: {other:?}"),
            }
        };
        let state_dims = [dims_of("input_states_1")?, dims_of("input_states_2")?];
        let int_inputs_i64 = decoder.inputs().iter().any(|o| {
            o.name() == "targets"
                && matches!(o.dtype(), ValueType::Tensor { ty: TensorElementType::Int64, .. })
        });

        Ok(Self {
            _env: env,
            preprocessor,
            encoder,
            decoder,
            vocab,
            blank,
            state_dims,
            int_inputs_i64,
        })
    }

    /// Runs the model once on a second of generated audio, so the first real
    /// dictation does not pay ONNX Runtime's first-run setup (measured on an
    /// M4: the first 1.7 s dictation took 206 ms without it, 99 ms with it).
    pub fn warm_up(&mut self) -> Result<()> {
        let n = SAMPLE_RATE as usize;
        // Quiet noise rather than silence, so every graph runs on real values.
        let mut seed = 0x2545_f491_u32;
        let audio: Vec<f32> = (0..n)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.01
            })
            .collect();
        self.transcribe(&audio).map(|_| ())
    }

    /// Transcribes mono 16 kHz audio.
    pub fn transcribe(&mut self, samples: &[f32]) -> Result<String> {
        self.transcribe_timed(samples, &mut Timings::default())
    }

    /// Transcribes mono 16 kHz audio, recording how long the preprocess,
    /// encode and decode stages took in `t`.
    pub fn transcribe_timed(&mut self, samples: &[f32], t: &mut Timings) -> Result<String> {
        if samples.len() < SAMPLE_RATE as usize / 10 {
            return Ok(String::new());
        }

        // 1. Waveform -> features.
        let clock = Instant::now();
        let n = samples.len();
        let out = self
            .preprocessor
            .run(ort::inputs![
                "waveforms" => Tensor::from_array(([1usize, n], samples.to_vec())).map_err(ort_err)?,
                "waveforms_lens" => Tensor::from_array(([1usize], vec![n as i64])).map_err(ort_err)?,
            ])
            .map_err(ort_err)?;
        let (fshape, features) = out["features"].try_extract_tensor::<f32>().map_err(ort_err)?;
        let fshape: Vec<usize> = fshape.iter().map(|&d| d as usize).collect();
        let features = features.to_vec();
        let (_, flens) = out["features_lens"].try_extract_tensor::<i64>().map_err(ort_err)?;
        let flen = flens[0];
        drop(out);
        t.preprocess = clock.elapsed();

        // 2. Features -> encoder frames, laid out [1, dim, frames].
        let clock = Instant::now();
        let out = self
            .encoder
            .run(ort::inputs![
                "audio_signal" => Tensor::from_array((fshape, features)).map_err(ort_err)?,
                "length" => Tensor::from_array(([1usize], vec![flen])).map_err(ort_err)?,
            ])
            .map_err(ort_err)?;
        let (eshape, enc) = out["outputs"].try_extract_tensor::<f32>().map_err(ort_err)?;
        let (dim, frames) = (eshape[1] as usize, eshape[2] as usize);
        let enc = enc.to_vec();
        let (_, elens) = out["encoded_lengths"].try_extract_tensor::<i64>().map_err(ort_err)?;
        let valid = (elens[0] as usize).min(frames);
        drop(out);
        t.encode = clock.elapsed();

        // 3. Greedy TDT decoding.
        let clock = Instant::now();
        let tokens = self.decode(&enc, dim, frames, valid)?;
        let text = detokenize(&self.vocab, &tokens);
        t.decode = clock.elapsed();
        Ok(text)
    }

    fn decode(&mut self, enc: &[f32], dim: usize, frames: usize, valid: usize) -> Result<Vec<usize>> {
        let zeros = |d: [usize; 3]| vec![0f32; d[0] * d[1] * d[2]];
        let mut state = (zeros(self.state_dims[0]), zeros(self.state_dims[1]));
        let mut tokens: Vec<usize> = Vec::new();
        let mut frame_vec = vec![0f32; dim];
        let vocab_len = self.vocab.len();

        let mut t = 0usize;
        let mut emitted_here = 0usize;
        while t < valid {
            for (d, v) in frame_vec.iter_mut().enumerate() {
                *v = enc[d * frames + t];
            }
            let prev = tokens.last().copied().unwrap_or(self.blank);
            let (logits, new_state) = self.joint(&frame_vec, prev, &state)?;
            if logits.len() <= vocab_len {
                bail!("joint output has no duration logits");
            }
            let token = argmax(&logits[..vocab_len]);
            let skip = argmax(&logits[vocab_len..]);

            if token != self.blank {
                state = new_state;
                tokens.push(token);
                emitted_here += 1;
            }
            if skip > 0 {
                t += skip;
                emitted_here = 0;
            } else if token == self.blank || emitted_here >= MAX_SYMBOLS_PER_FRAME {
                t += 1;
                emitted_here = 0;
            }
        }
        Ok(tokens)
    }

    /// One decoder + joint step. Returns logits and the decoder state after
    /// consuming `prev`.
    fn joint(
        &mut self,
        frame: &[f32],
        prev: usize,
        state: &(Vec<f32>, Vec<f32>),
    ) -> Result<(Vec<f32>, (Vec<f32>, Vec<f32>))> {
        let [s1, s2] = self.state_dims;
        let enc_in = Tensor::from_array(([1usize, frame.len(), 1], frame.to_vec())).map_err(ort_err)?;
        let st1 = Tensor::from_array((s1, state.0.clone())).map_err(ort_err)?;
        let st2 = Tensor::from_array((s2, state.1.clone())).map_err(ort_err)?;
        let out = if self.int_inputs_i64 {
            self.decoder.run(ort::inputs![
                "encoder_outputs" => enc_in,
                "targets" => Tensor::from_array(([1usize, 1], vec![prev as i64])).map_err(ort_err)?,
                "target_length" => Tensor::from_array(([1usize], vec![1i64])).map_err(ort_err)?,
                "input_states_1" => st1,
                "input_states_2" => st2,
            ])
        } else {
            self.decoder.run(ort::inputs![
                "encoder_outputs" => enc_in,
                "targets" => Tensor::from_array(([1usize, 1], vec![prev as i32])).map_err(ort_err)?,
                "target_length" => Tensor::from_array(([1usize], vec![1i32])).map_err(ort_err)?,
                "input_states_1" => st1,
                "input_states_2" => st2,
            ])
        }
        .map_err(ort_err)?;
        let (_, logits) = out["outputs"].try_extract_tensor::<f32>().map_err(ort_err)?;
        let (_, o1) = out["output_states_1"].try_extract_tensor::<f32>().map_err(ort_err)?;
        let (_, o2) = out["output_states_2"].try_extract_tensor::<f32>().map_err(ort_err)?;
        Ok((logits.to_vec(), (o1.to_vec(), o2.to_vec())))
    }
}

fn argmax(v: &[f32]) -> usize {
    let mut best = 0;
    for (i, &x) in v.iter().enumerate() {
        if x > v[best] {
            best = i;
        }
    }
    best
}

/// Reads `token id` lines into a table indexed by id.
fn load_vocab(path: &Path) -> Result<Vec<String>> {
    let text = std::fs::read_to_string(path)?;
    let mut entries: Vec<(usize, String)> = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let (tok, id) = line.rsplit_once(' ').context("bad vocab line")?;
        entries.push((id.parse()?, tok.to_string()));
    }
    let size = entries.iter().map(|(i, _)| i + 1).max().unwrap_or(0);
    let mut vocab = vec![String::new(); size];
    for (i, t) in entries {
        vocab[i] = t;
    }
    Ok(vocab)
}

/// Joins SentencePiece tokens: "▁" marks a word start.
fn detokenize(vocab: &[String], tokens: &[usize]) -> String {
    let mut s = String::new();
    for &t in tokens {
        let piece = &vocab[t];
        if piece.starts_with("<") && piece.ends_with(">") {
            continue;
        }
        s.push_str(&piece.replace('\u{2581}', " "));
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detokenize_joins_word_pieces() {
        let vocab: Vec<String> = ["<blk>", "\u{2581}hel", "lo", "\u{2581}world", "."]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(detokenize(&vocab, &[1, 2, 3, 4]), "hello world.");
    }
}
