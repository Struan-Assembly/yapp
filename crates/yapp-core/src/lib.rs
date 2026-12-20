//! Yapp's speech engine and audio processing. No UI or OS dependencies, so it
//! builds and tests on any platform. Snippets (`snippet`) and vocabulary (`vocab`) are the user's own text rules.

pub mod audio;
pub mod bias;
pub mod cleanup;
pub mod copied;
pub mod decode;
pub mod engine;
pub mod file;
pub mod lab;
pub mod live;
pub mod numbers;
pub mod project;
pub mod pipeline;
pub mod score;
pub mod snippet;
pub mod style;
pub mod tidy;
pub mod vocab;
pub mod wav;

pub use engine::{Engine, MODEL_FILES};

/// The process's ONNX Runtime environment, shared by the speech engine and
/// the tidy model: ONNX Runtime allows only one per process.
pub(crate) fn ort_env() -> anyhow::Result<ort::environment::Environment> {
    static ENV: std::sync::Mutex<Option<ort::environment::Environment>> = std::sync::Mutex::new(None);
    let mut env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    if env.is_none() {
        *env = Some(ort::init().with_name("yapp").build().map_err(|e| anyhow::anyhow!("ONNX Runtime: {e}"))?);
    }
    Ok(env.clone().expect("set above"))
}

/// Sample rate the engine expects.
pub const SAMPLE_RATE: u32 = 16_000;
