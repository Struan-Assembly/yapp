//! Transcribes a WAV file: `cargo run --release --example transcribe -- <model dir> <file.wav>`

use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        anyhow::bail!("usage: transcribe <model dir> <file.wav>");
    }
    let t0 = Instant::now();
    let mut engine = yapp_core::Engine::load(args[1].as_ref())?;
    println!("load: {:.2}s", t0.elapsed().as_secs_f32());

    let (samples, rate) = yapp_core::wav::read_mono(args[2].as_ref())?;
    let audio = yapp_core::audio::resample(&samples, rate, yapp_core::SAMPLE_RATE);
    let audio = yapp_core::audio::trim_silence(&audio, yapp_core::SAMPLE_RATE, 200).unwrap_or(audio);
    let secs = audio.len() as f32 / yapp_core::SAMPLE_RATE as f32;

    let t1 = Instant::now();
    let text = engine.transcribe(&audio)?;
    let took = t1.elapsed().as_secs_f32();
    println!("audio: {secs:.2}s, transcribe: {took:.2}s ({:.1}x realtime)", secs / took);
    println!("{text}");
    Ok(())
}
