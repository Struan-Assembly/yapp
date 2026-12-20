//! Scores the full pipeline on real speech clips with human transcripts,
//! stage by stage, so each miss can be traced to the stage that caused it.
//!
//! `cargo run --release -p yapp-core --example eval -- <model dir> <tidy dir> <clips folder> [results.jsonl]`
//!
//! The clips come from `training/eval/fetch.py`. Each folder holds
//! `recording.wav` and `ref.json`: "verbatim", word for word, and "clean",
//! with fillers dropped and repeats said once. Three scores:
//! - speech: Parakeet's raw text against the verbatim transcript, fillers
//!   ignored on both sides. Misses here are recognition misses.
//! - rules: the output with tidy off.
//! - tidy: the output with tidy on. This is what users get.
//!
//! Rules and tidy are scored against both references, and each clip counts
//! the closer one: dropping "all the" from "all the all the" is right, and so
//! is leaving "much much easier" alone. Clips whose references differ are
//! marked `*`, and the totals also show each reference on its own.
//!
//! `--copied <source>` simulates copied text: its names ([`yapp_core::copied`])
//! steer the decoder for every clip, as Vocabulary words do. Sources: `own`
//! (the clip's own transcript, the best case), `other` (a clip from another
//! call or meeting, so unrelated names), or a file path (one copy for all).

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use yapp_core::pipeline::{self, Options, Timings, Trace};
use yapp_core::style::Style;
use yapp_core::tidy::Tidy;
use yapp_core::{score, wav, Engine};

const FILLERS: &[&str] = &["uh", "um", "uhm", "umm", "er", "erm", "ah", "hmm", "mm", "mm-hmm", "uh-huh"];

fn no_fillers(text: &str) -> String {
    score::words(text).into_iter().filter(|w| !FILLERS.contains(&w.as_str())).collect::<Vec<_>>().join(" ")
}

#[derive(serde::Deserialize)]
struct Ref {
    source: String,
    verbatim: String,
    clean: String,
}

fn main() -> anyhow::Result<()> {
    let mut args: Vec<String> = std::env::args().collect();
    let copied = args.iter().position(|a| a == "--copied").map(|i| {
        let v = args.get(i + 1).cloned().unwrap_or_default();
        args.drain(i..(i + 2).min(args.len()));
        v
    });
    if args.len() < 4 {
        anyhow::bail!("usage: eval <model dir> <tidy dir> <clips folder> [results.jsonl] [--copied own|other|<file>]");
    }
    let mut engine = Engine::load(Path::new(&args[1]))?;
    let tidy = Mutex::new(Tidy::load(Path::new(&args[2]))?);
    let root = Path::new(&args[3]);
    let mut out = args.get(4).map(std::fs::File::create).transpose()?;

    let mut ids: Vec<String> = std::fs::read_dir(root)?.filter_map(|e| Some(e.ok()?.file_name().to_str()?.to_string())).collect();
    ids.sort();
    let refs_by_id: Vec<(String, Ref)> = ids
        .iter()
        .filter_map(|id| Some((id.clone(), serde_json::from_str(&std::fs::read_to_string(root.join(id).join("ref.json")).ok()?).ok()?)))
        .collect();
    // The copy for each clip, by the --copied source.
    let copy_for = |id: &str| -> anyhow::Result<String> {
        let Some(source) = copied.as_deref() else { return Ok(String::new()) };
        let group = |i: &str| i.rsplitn(2, '-').nth(1).unwrap_or(i).to_string();
        Ok(match source {
            "own" => refs_by_id.iter().find(|(i, _)| i == id).map(|(_, r)| r.verbatim.clone()).unwrap_or_default(),
            "other" => {
                // The clip at the same place among those of other calls.
                let others: Vec<&(String, Ref)> =
                    refs_by_id.iter().filter(|(i, r)| r.source == "earnings" && group(i) != group(id)).collect();
                let k = refs_by_id.iter().position(|(i, _)| i == id).unwrap_or(0);
                others.get(k % others.len().max(1)).map(|(_, r)| r.verbatim.clone()).unwrap_or_default()
            }
            path => std::fs::read_to_string(path)?,
        })
    };
    let mut decode_time = std::time::Duration::ZERO;
    let mut phrase_count = 0;
    // errors and words per score, per source and in total
    let mut totals: std::collections::BTreeMap<String, [(usize, usize); 3]> = Default::default();
    // rules and tidy against clean, then against verbatim
    let mut refs: std::collections::BTreeMap<String, [(usize, usize); 4]> = Default::default();
    println!("{:<44} {:>6} {:>6} {:>6}", "clip", "speech", "rules", "tidy");
    for id in ids {
        let dir = root.join(&id);
        let Ok(text) = std::fs::read_to_string(dir.join("ref.json")) else { continue };
        let r: Ref = serde_json::from_str(&text)?;
        let (samples, rate) = wav::read_mono(&dir.join("recording.wav"))?;

        let steer: Vec<yapp_core::vocab::Rule> = yapp_core::copied::phrases(&copy_for(&id)?)
            .into_iter()
            .map(|p| yapp_core::vocab::Rule { heard: String::new(), written: p })
            .collect();
        phrase_count += steer.len();
        let opts = |tidy| Options { remove_fillers: true, spoken_commands: true, rules: &steer, snippets: &[], style: Some(Style::Sentences), tidy, project: None };
        let mut trace = Trace::default();
        let mut t = Timings::default();
        pipeline::run_traced(&samples, rate, &opts(None), || Ok(&mut engine), &mut t, &mut trace)?;
        let raw = trace.transcript.clone();
        decode_time += t.decode;
        let rules = pipeline::shape(&raw, &opts(None), &mut Timings::default(), &mut None).unwrap_or_default();
        let tidied = pipeline::shape(&raw, &opts(Some(&tidy)), &mut Timings::default(), &mut None).unwrap_or_default();

        let verbatim = no_fillers(&r.verbatim);
        let differ = score::words(&verbatim) != score::words(&r.clean);
        let both = |out: &str| (score::errors(&r.clean, out), score::errors(&verbatim, out));
        let closer = |(c, v): ((usize, usize), (usize, usize))| if v.0 < c.0 { v } else { c };
        let (rules_both, tidy_both) = (both(&rules), both(&tidied));
        let scores = [score::errors(&verbatim, &no_fillers(&raw)), closer(rules_both), closer(tidy_both)];
        let pct = |(e, w): (usize, usize)| format!("{:.0}%", e as f32 / w.max(1) as f32 * 100.0);
        let mark = if differ { "*" } else { " " };
        println!("{id:<43}{mark} {:>6} {:>6} {:>6}", pct(scores[0]), pct(scores[1]), pct(scores[2]));
        let by_ref = [rules_both.0, tidy_both.0, rules_both.1, tidy_both.1];
        for (i, s) in by_ref.iter().enumerate() {
            let tot = refs.entry(r.source.clone()).or_default();
            tot[i].0 += s.0;
            tot[i].1 += s.1;
            let tot = refs.entry("all".to_string()).or_default();
            tot[i].0 += s.0;
            tot[i].1 += s.1;
        }
        for key in [r.source.clone(), "all".to_string()] {
            let tot = totals.entry(key).or_default();
            for (i, (e, w)) in scores.iter().enumerate() {
                tot[i].0 += e;
                tot[i].1 += w;
            }
        }
        if let Some(f) = out.as_mut() {
            let row = serde_json::json!({
                "id": id, "verbatim": r.verbatim, "clean": r.clean,
                "raw": raw, "rules": rules, "tidy": tidied,
                "steer": steer.iter().map(|r| r.written.clone()).collect::<Vec<_>>(),
                "speech_errors": scores[0], "rules_errors": scores[1], "tidy_errors": scores[2],
            });
            writeln!(f, "{row}")?;
        }
    }
    println!("\n{:<44} {:>6} {:>6} {:>6}", "word error rate", "speech", "rules", "tidy");
    for (k, tot) in &totals {
        let pct = |(e, w): (usize, usize)| format!("{:.1}%", e as f32 / w.max(1) as f32 * 100.0);
        println!("{k:<44} {:>6} {:>6} {:>6}", pct(tot[0]), pct(tot[1]), pct(tot[2]));
    }
    println!("\ncopied phrases {phrase_count}, decode {:.0} ms in all", decode_time.as_secs_f64() * 1000.0);
    println!("\n{:<44} {:>6} {:>6}", "each reference alone", "rules", "tidy");
    for (k, tot) in &refs {
        let pct = |(e, w): (usize, usize)| format!("{:.1}%", e as f32 / w.max(1) as f32 * 100.0);
        println!("{:<44} {:>6} {:>6}", format!("{k} vs clean"), pct(tot[0]), pct(tot[1]));
        println!("{:<44} {:>6} {:>6}", format!("{k} vs verbatim"), pct(tot[2]), pct(tot[3]));
    }
    Ok(())
}
