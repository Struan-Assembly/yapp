//! Runs the tidy model on a test set and reports how many lines come out
//! exactly right, and how long each took.
//!
//! `cargo run --release -p yapp-core --example tidy -- <tidy model dir> <set.jsonl>`
//!
//! Each line of the set is `{"in": "what Parakeet wrote", "out": "the clean text"}`.
//! `out` may hold paragraphs (blank line), `- ` bullets and `1. ` numbered items
//! (Tidy v3), so this also scores `structure-handset.jsonl`. The summary adds
//! break precision and recall: a break counts when it is the same kind before
//! the same word.

use std::path::Path;
use std::time::Instant;

use yapp_core::tidy::{self, Tidy};

/// The breaks in clean text as (words before it, kind): `p` after a blank line,
/// `b` for a bullet, `n` for a numbered item.
fn breaks(text: &str) -> Vec<(usize, char)> {
    let (mut found, mut words, mut blank) = (Vec::new(), 0, false);
    for line in text.lines() {
        if line.trim().is_empty() {
            blank = true;
            continue;
        }
        let digits = line.chars().take_while(char::is_ascii_digit).count();
        let (kind, rest) = if let Some(rest) = line.strip_prefix("- ") {
            ('b', rest)
        } else if digits > 0 && line[digits..].starts_with(". ") {
            ('n', &line[digits + 2..])
        } else if blank {
            ('p', line)
        } else {
            (' ', line)
        };
        if kind != ' ' {
            found.push((words, kind));
        }
        words += rest.split_whitespace().count();
        blank = false;
    }
    found
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        anyhow::bail!("usage: tidy <tidy model dir> <set.jsonl>");
    }
    let mut model = Tidy::load(Path::new(&args[1]))?;
    let set = std::fs::read_to_string(&args[2])?;
    let (mut right, mut total, mut slowest) = (0, 0, 0u128);
    let mut time = 0u128;
    let (mut break_hit, mut break_got, mut break_want) = (0, 0, 0);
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
        let (g, w) = (breaks(&got), breaks(want));
        break_hit += g.iter().filter(|b| w.contains(b)).count();
        break_got += g.len();
        break_want += w.len();
        if got == want {
            right += 1;
        } else {
            println!("MISS {said}\n  got  {got:?}\n  want {want:?}");
        }
    }
    let ratio = |n: usize, d: usize| if d == 0 { "n/a".to_string() } else { format!("{:.1}%", 100.0 * n as f64 / d as f64) };
    println!("\nbreaks: precision {}, recall {} ({break_hit} right of {break_got} made, {break_want} wanted)", ratio(break_hit, break_got), ratio(break_hit, break_want));
    println!("{right}/{total} right, {:.1} ms average, {:.1} ms slowest", time as f64 / total.max(1) as f64 / 1000.0, slowest as f64 / 1000.0);
    Ok(())
}
