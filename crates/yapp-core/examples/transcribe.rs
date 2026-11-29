//! Transcribes a WAV file: `cargo run --release --example transcribe -- <model dir> <file.wav> [heard=written...]`
//! Each `heard=written` is a vocabulary rule; with rules it also prints the corrected text.

use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        anyhow::bail!("usage: transcribe <model dir> <file.wav> [heard=written...]");
    }
    let rules = args[3..]
        .iter()
        .map(|a| match a.split_once('=') {
            Some((heard, written)) => Ok(yapp_core::vocab::Rule { heard: heard.into(), written: written.into() }),
            None => anyhow::bail!("a rule is heard=written, got {a}"),
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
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
    let (cleaned, action) = yapp_core::cleanup::clean_with_action(&text, true, true);
    println!("cleaned: {cleaned:?}, key: {action:?}");
    if !rules.is_empty() {
        println!("with vocabulary: {}", yapp_core::vocab::apply(&text, &rules));
    }
    Ok(())
}
