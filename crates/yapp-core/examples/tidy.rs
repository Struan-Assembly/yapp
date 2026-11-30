//! Runs the tidy model on a test set and reports how many lines come out
//! exactly right, and how long each took.
//!
//! `cargo run --release -p yapp-core --example tidy -- <tidy model dir> <set.jsonl>`
//!
//! Each line of the set is `{"in": "what Parakeet wrote", "out": "the clean text"}`.

use std::path::Path;
use std::time::Instant;

use yapp_core::tidy::{self, Tidy};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        anyhow::bail!("usage: tidy <tidy model dir> <set.jsonl>");
    }
    let mut model = Tidy::load(Path::new(&args[1]))?;
    let set = std::fs::read_to_string(&args[2])?;
    let (mut right, mut total, mut slowest) = (0, 0, 0u128);
    let mut time = 0u128;
    for line in set.lines().filter(|l| !l.trim().is_empty()) {
        let row: serde_json::Value = serde_json::from_str(line)?;
        let said = row["in"].as_str().unwrap_or_default();
        let want = row["out"].as_str().unwrap_or_default();
        let clock = Instant::now();
        let words: Vec<&str> = said.split_whitespace().collect();
        let mut labels = model.tag(&words)?;
        tidy::guard(&words, &mut labels);
        tidy::mend_seams(&words, &mut labels);
        let got = if tidy::acceptable(&words, &labels) { tidy::apply(&words, &labels) } else { said.to_string() };
        let us = clock.elapsed().as_micros();
        time += us;
        slowest = slowest.max(us);
        total += 1;
        if got == want {
            right += 1;
        } else {
            println!("MISS {said}\n  got  {got}\n  want {want}");
        }
    }
    println!("\n{right}/{total} right, {:.1} ms average, {:.1} ms slowest", time as f64 / total.max(1) as f64 / 1000.0, slowest as f64 / 1000.0);
    Ok(())
}
