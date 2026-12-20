//! Transcribes a WAV file:
//! `cargo run --release --example transcribe -- <model dir> <file.wav> [--word W]... [--words FILE] [--bonus S:N:C,...] [--project DIR] [heard=written...]`
//!
//! Each `heard=written` is a vocabulary rule; with rules it also prints the
//! corrected text. `--word` (or `--words`, one per line) gives words that steer
//! the decoder, as Vocabulary written forms do in the app; with words it
//! prints the transcript without them, then with them. `--bonus start:next:cost[,...]`
//! changes the boost, for measuring it, with one transcript per pair.
//! `--project DIR` links a code folder as the app would: its words steer the
//! decoder and the text is shaped in each style with and without it.

use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (mut pos, mut words, mut bonus, mut project) = (Vec::new(), Vec::new(), None, None);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or_else(|| anyhow::anyhow!("{a} needs a value"));
        match a.as_str() {
            "--word" => words.push(value()?),
            "--words" => words.extend(std::fs::read_to_string(value()?)?.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from)),
            "--bonus" => bonus = Some(value()?),
            "--project" => project = Some(value()?),
            _ => pos.push(a),
        }
    }
    if pos.len() < 2 {
        anyhow::bail!("usage: transcribe <model dir> <file.wav> [--word W]... [--words FILE] [--bonus S:N:C,...] [--project DIR] [heard=written...]");
    }
    let rules = pos[2..]
        .iter()
        .map(|a| match a.split_once('=') {
            Some((heard, written)) => Ok(yapp_core::vocab::Rule { heard: heard.into(), written: written.into() }),
            None => anyhow::bail!("a rule is heard=written, got {a}"),
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let t0 = Instant::now();
    let mut engine = yapp_core::Engine::load(pos[0].as_ref())?;
    // start:next pairs, comma separated: one transcript per pair.
    let bonuses = match &bonus {
        Some(list) => list
            .split(',')
            .map(|p| {
                let v: Vec<f32> = p.split(':').map(str::parse).collect::<Result<_, _>>()?;
                let d = yapp_core::bias::BONUS;
                Ok(yapp_core::bias::Bonus {
                    start: v.first().copied().unwrap_or(d.start),
                    next: v.get(1).copied().unwrap_or(d.next),
                    cost: v.get(2).copied().unwrap_or(d.cost),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?,
        None => vec![yapp_core::bias::BONUS],
    };
    println!("load: {:.2}s", t0.elapsed().as_secs_f32());

    let (samples, rate) = yapp_core::wav::read_mono(pos[1].as_ref())?;
    let audio = yapp_core::audio::resample(&samples, rate, yapp_core::SAMPLE_RATE);
    let audio = yapp_core::audio::trim_silence(&audio, yapp_core::SAMPLE_RATE, 200).unwrap_or(audio);
    let secs = audio.len() as f32 / yapp_core::SAMPLE_RATE as f32;

    let t1 = Instant::now();
    let text = engine.transcribe(&audio)?;
    let took = t1.elapsed().as_secs_f32();
    println!("audio: {secs:.2}s, transcribe: {took:.2}s ({:.1}x realtime)", secs / took);
    println!("{text}");
    for b in bonuses.iter().filter(|_| !words.is_empty()) {
        engine.set_bias_bonus(*b);
        let mut t = yapp_core::pipeline::Timings::default();
        let biased = engine.transcribe_timed(&audio, &words, &mut t)?;
        let same = if biased == text { "same" } else { "differs" };
        println!("with {} words, bonus {}:{}:{} ({same}, decode {}): {biased}", words.len(), b.start, b.next, b.cost, yapp_core::pipeline::ms(t.decode));
    }
    let (cleaned, action) = yapp_core::cleanup::clean_with_action(&text, true, true);
    println!("cleaned: {cleaned:?}, key: {action:?}");
    if let Some(dir) = project {
        use yapp_core::{pipeline, project, style::Style};
        let clock = Instant::now();
        let index = project::scan(dir.as_ref());
        println!("project: {} files, {} code names, scanned in {}", index.file_count(), index.ident_count(), pipeline::ms(clock.elapsed()));
        println!("project steering: {}", index.steering_phrases(project::STEERING).join(", "));
        let phrases = pipeline::steering(&rules, &[], Some(&index));
        let mut t = pipeline::Timings::default();
        let steered = engine.transcribe_timed(&audio, &phrases, &mut t)?;
        println!("steered by {} phrases: {steered}", phrases.len());
        for style in [None, Some(Style::Sentences), Some(Style::Casual), Some(Style::Plain)] {
            for (label, p) in [("without project", None), ("with project", Some(&index))] {
                let opts = pipeline::Options { remove_fillers: true, spoken_commands: true, rules: &rules, snippets: &[], style, tidy: None, project: p };
                let shaped = pipeline::shape(if p.is_some() { &steered } else { &text }, &opts, &mut t, &mut None);
                println!("{style:?} {label}: {}", shaped.unwrap_or_default());
            }
        }
    }
    if !rules.is_empty() {
        println!("with vocabulary: {}", yapp_core::vocab::apply(&text, &rules));
    }
    Ok(())
}
