//! Yapp's speech engine and audio processing. No UI or OS dependencies, so it
//! builds and tests on any platform.

pub mod audio;
pub mod cleanup;
pub mod decode;
pub mod engine;
pub mod file;
pub mod lab;
pub mod pipeline;
pub mod score;
pub mod style;
pub mod vocab;
pub mod wav;

pub use engine::{Engine, MODEL_FILES};

/// Sample rate the engine expects.
pub const SAMPLE_RATE: u32 = 16_000;
