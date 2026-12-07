//! Headless lookup against a real pack — the S1 "20 real lookups" gate and a quick way to
//! inspect any later pack without the app.
//!
//! ```text
//! cargo run -p winseek-dict --example lookup -- target/dicts-v3/dict-en.db run bank gift
//! ```

use std::path::PathBuf;

use winseek_dict::Engine;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(db) = args.next().map(PathBuf::from) else {
        eprintln!("usage: lookup <pack.db> <word> [word...]");
        std::process::exit(2);
    };
    let words: Vec<String> = args.collect();
    if words.is_empty() {
        eprintln!("usage: lookup <pack.db> <word> [word...]");
        std::process::exit(2);
    }
    let root = db.parent().map(PathBuf::from).unwrap_or_default();
    let engine = Engine::open(&root, &db);

    for word in words {
        let result = engine.lookup(&word);
        if result.sources.is_empty() {
            let suggestions: Vec<&str> =
                result.suggestions.iter().map(|s| s.word.as_str()).collect();
            println!("{word} | MISS | suggestions={suggestions:?}");
            continue;
        }
        for hit in &result.sources {
            for entry in &hit.entries {
                let gloss = entry.senses.first().map(|s| s.gloss.as_str()).unwrap_or("");
                println!(
                    "{word} | {} | {} | {} | senses={} | via_form={} | ipa={} | {gloss}",
                    hit.lang,
                    entry.headword,
                    entry.pos,
                    entry.senses.len(),
                    hit.via_form.as_deref().unwrap_or("-"),
                    entry.ipa.as_deref().unwrap_or("-")
                );
            }
        }
    }
}
