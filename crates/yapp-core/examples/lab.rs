//! Runs every marked test lab clip through the full pipeline and reports the
//! word error rate per clip and in total.
//!
//! `cargo run --release -p yapp-core --example lab -- <model dir> <clips folder> [tidy model dir]`
//!
//! The clips folder is `crates/yapp-core/testdata/clips` or a folder saved by
//! Yapp's Test lab. Clips without `expected` are skipped. A clip whose
//! `expected` is empty passes only when Yapp finds no speech.

use std::path::Path;

use yapp_core::lab;
use yapp_core::pipeline::Options;
use yapp_core::Engine;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        anyhow::bail!("usage: lab <model dir> <clips folder>");
    }
    let mut engine = Engine::load(Path::new(&args[1]))?;
    let root = Path::new(&args[2]);
    let tidy = args.get(3).map(|d| yapp_core::tidy::Tidy::load(Path::new(d))).transpose()?.map(std::sync::Mutex::new);
    let (mut errors, mut words, mut failed) = (0, 0, 0);
    println!("{:<28} {:>6} {:>7}  output", "clip", "WER", "speech");
    for (id, info) in lab::list(root) {
        let Some(expected) = info.expected.clone() else { continue };
        let opts = Options { remove_fillers: true, spoken_commands: true, rules: &[], snippets: &[], style: info.style, tidy: tidy.as_ref(), project: None };
        let (output, t) = lab::rerun(&root.join(&id), &opts, || Ok(&mut engine))?;
        let (e, w) = yapp_core::score::errors(&expected, output.as_deref().unwrap_or(""));
        let shown = output.as_deref().unwrap_or("(no speech)");
        let wer = if w == 0 {
            if output.is_none() { "pass".to_string() } else { "FAIL".to_string() }
        } else {
            format!("{:.0}%", e as f32 / w as f32 * 100.0)
        };
        if w == 0 && output.is_some() {
            failed += 1;
        }
        println!("{id:<28} {wer:>6} {:>6.1}s  {shown}", t.speech.as_secs_f32());
        errors += e;
        words += w;
    }
    if words > 0 {
        println!("\ntotal word error rate {:.1}% ({errors} errors in {words} words)", errors as f32 / words as f32 * 100.0);
    }
    if failed > 0 {
        println!("{failed} no-speech clip(s) produced text");
    }
    Ok(())
}
