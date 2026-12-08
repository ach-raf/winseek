//! Headless gate for the StarDict importer: import a real dictionary into a scratch folder and
//! print what it answers, so the importer can be checked without the app.
//!
//! ```text
//! cargo run -p winseek-dict --example stardict -- <dict.ifo> <lang> <dicts-dir> [word ...]
//! ```

use std::path::Path;

use winseek_dict::{stardict, Engine};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: stardict <dictionary.ifo> <lang> <dicts-dir> [word ...]");
        std::process::exit(2);
    }
    let ifo = Path::new(&args[0]);
    let lang = &args[1];
    let root = Path::new(&args[2]);

    let report = match stardict::import(ifo, lang, root) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("import failed: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "imported {:?} ({}) as {}: {} entries, {} senses, {} skipped, {} bytes",
        report.name,
        report.lang,
        report.file,
        report.entries,
        report.senses,
        report.skipped,
        report.bytes
    );

    let builtin =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/resources/dict-en.db");
    let engine = Engine::open(root, &builtin);
    println!("sources:");
    for row in engine.catalog().sources {
        println!(
            "  {:<32} {:<4} {:<10} {} bytes  {}",
            row.id, row.lang, row.kind, row.bytes, row.name
        );
    }

    let words: Vec<String> = if args.len() > 3 {
        args[3..].to_vec()
    } else {
        vec!["bank".to_string(), "house".to_string(), "water".to_string()]
    };
    println!("lookups:");
    for word in words {
        let hit = engine.lookup(&word);
        if hit.sources.is_empty() {
            println!(
                "  {word:<12} MISS ({} suggestion(s))",
                hit.suggestions.len()
            );
            continue;
        }
        println!("  {word:<12} {} source(s)", hit.sources.len());
        for s in &hit.sources {
            let entry = &s.entries[0];
            let gloss: Vec<&str> = entry
                .senses
                .iter()
                .take(2)
                .map(|s| s.gloss.as_str())
                .collect();
            println!(
                "      {:<48} {} [{}] — {}",
                s.name,
                entry.headword,
                s.lang,
                gloss.join(" | ")
            );
        }
    }
}
