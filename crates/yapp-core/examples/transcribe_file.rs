//! Transcribes an audio or video file in chunks:
//! `cargo run --release --example transcribe_file -- <model dir> <file> [out.md]`
//! Prints decode and transcription times and the real-time factor, and writes
//! the Markdown to `out.md` (or prints it). For measuring, `YAPP_CHUNK_SECS`
//! overrides the chunk cap and `YAPP_CHUNK_LOG=<file>` writes each chunk's text
//! on its own line.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::Instant;

use yapp_core::file::{self, Outcome};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        anyhow::bail!("usage: transcribe_file <model dir> <file> [out.md]");
    }
    let path = Path::new(&args[2]);
    let mut opts = file::Options::default();
    if let Ok(s) = std::env::var("YAPP_CHUNK_SECS") {
        opts.max_chunk_secs = s.parse()?;
    }

    let t0 = Instant::now();
    let samples = yapp_core::decode::decode_file(path)?;
    let decode = t0.elapsed().as_secs_f32();
    let audio = samples.len() as f32 / yapp_core::SAMPLE_RATE as f32;
    println!("decode: {decode:.2}s, audio: {audio:.1}s ({})", file::timestamp(audio, audio >= 3600.0));

    let t0 = Instant::now();
    let mut engine = yapp_core::Engine::load(args[1].as_ref())?;
    engine.warm_up()?;
    println!("model load: {:.2}s", t0.elapsed().as_secs_f32());

    let chunks = file::chunks(&samples, (opts.max_chunk_secs * yapp_core::SAMPLE_RATE as f32) as usize);
    let lens: Vec<f32> = chunks.iter().map(|c| c.range.len() as f32 / yapp_core::SAMPLE_RATE as f32).collect();
    println!(
        "chunks: {} (cap {}s, shortest {:.1}s, longest {:.1}s)",
        chunks.len(),
        opts.max_chunk_secs,
        lens.iter().cloned().fold(f32::MAX, f32::min),
        lens.iter().cloned().fold(0.0, f32::max)
    );

    // Behind a lock, the way the app holds it.
    let engine = Mutex::new(engine);
    let mut chunk_log = match std::env::var("YAPP_CHUNK_LOG") {
        Ok(p) => Some(std::fs::File::create(p)?),
        Err(_) => None,
    };
    let t0 = Instant::now();
    let mut last_report = 0.0;
    let out = file::transcribe(
        &samples,
        &opts,
        || engine.lock().map_err(|_| anyhow::anyhow!("engine lock poisoned")),
        |p, text| {
            if let Some(f) = chunk_log.as_mut() {
                use std::io::Write;
                let _ = writeln!(f, "{}\t{text}", file::timestamp(p.done_secs, false));
            }
            if p.done_secs - last_report >= 300.0 || p.done_secs >= p.total_secs {
                last_report = p.done_secs;
                eprintln!("progress: {:.0}/{:.0}s after {:.1}s", p.done_secs, p.total_secs, t0.elapsed().as_secs_f32());
            }
        },
        &AtomicBool::new(false),
    )?;
    let took = t0.elapsed().as_secs_f32();
    let Outcome::Done(transcript) = out else { anyhow::bail!("cancelled") };
    println!("transcribe: {took:.2}s, real-time factor {:.4} ({:.1}x realtime)", took / audio, audio / took);

    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let md = file::to_markdown(&transcript, &name);
    match args.get(3) {
        Some(out) => {
            std::fs::write(out, &md)?;
            println!("paragraphs: {}, words: {}, wrote {out}", transcript.paragraphs.len(), md.split_whitespace().count());
        }
        None => print!("{md}"),
    }
    Ok(())
}
