//! Engine behaviour against fixture packs: exact hit, homographs, inflected forms, English
//! morphy, suggestions, refusal of a v2 pack, source order and the enabled set.

mod common;

use common::{write_cfg, EntrySpec, PackSpec, TmpDir};
use winseek_dict::{Engine, SourceCfg};

fn empty_pack() -> PackSpec {
    PackSpec::new("en", "English", "builtin")
}

/// The bundled English pack for tests that only care about other sources.
fn builtin(dir: &TmpDir) -> std::path::PathBuf {
    empty_pack().write(&dir.path)
}

#[test]
fn exact_hit_returns_every_sense_in_order() {
    let dir = TmpDir::new();
    let en = builtin(&dir);
    PackSpec::new("fr", "French", "language")
        .entry(
            EntrySpec::new("cheval", "n")
                .sense("a large domesticated animal")
                .sense("a horse in chess"),
        )
        .write(&dir.path);

    let engine = Engine::open(&dir.path, &en);
    let result = engine.lookup("cheval");

    assert_eq!(result.norm, "cheval");
    assert_eq!(result.sources.len(), 1);
    let hit = &result.sources[0];
    assert_eq!(hit.lang, "fr");
    assert_eq!(hit.name, "French");
    assert!(hit.via_form.is_none());
    assert_eq!(hit.entries.len(), 1);
    assert_eq!(hit.entries[0].headword, "cheval");
    assert_eq!(hit.entries[0].senses.len(), 2);
    assert_eq!(
        hit.entries[0].senses[0].gloss,
        "a large domesticated animal"
    );
    assert_eq!(hit.entries[0].senses[1].ord, 1);
    assert!(result.suggestions.is_empty());
}

#[test]
fn homographs_sort_by_part_of_speech_then_frequency() {
    let dir = TmpDir::new();
    let en = PackSpec::new("en", "English", "builtin")
        .entry(EntrySpec::new("bank", "v").sense("to tilt").freq(1))
        .entry(
            EntrySpec::new("bank", "n")
                .sense("a financial institution")
                .freq(9),
        )
        .write(&dir.path);

    let engine = Engine::open(&dir.path, &en);
    let result = engine.lookup("bank");
    let entries = &result.sources[0].entries;

    assert_eq!(entries.len(), 2);
    // Nouns answer before verbs, even though the verb has the better frequency rank.
    assert_eq!(entries[0].pos, "n");
    assert_eq!(entries[0].senses[0].gloss, "a financial institution");
    assert_eq!(entries[1].pos, "v");
}

#[test]
fn an_inflected_form_hit_marks_via_form() {
    let dir = TmpDir::new();
    let en = builtin(&dir);
    PackSpec::new("fr", "French", "language")
        .entry(
            EntrySpec::new("cheval", "n")
                .sense("a horse")
                .form("chevaux"),
        )
        .write(&dir.path);

    let engine = Engine::open(&dir.path, &en);
    let result = engine.lookup("chevaux");

    assert_eq!(result.sources.len(), 1);
    let hit = &result.sources[0];
    assert_eq!(hit.via_form.as_deref(), Some("chevaux"));
    assert_eq!(hit.entries[0].headword, "cheval");
}

#[test]
fn english_morphy_finds_the_lemma() {
    let dir = TmpDir::new();
    let en = PackSpec::new("en", "English", "builtin")
        .entry(EntrySpec::new("run", "v").sense("move fast on foot"))
        .write(&dir.path);

    let engine = Engine::open(&dir.path, &en);
    let result = engine.lookup("ran");

    assert_eq!(result.sources.len(), 1, "ran must lemmatize to run");
    assert_eq!(result.sources[0].entries[0].headword, "run");

    // The typed word is normalised before morphy: "Ran" is the same lookup.
    let upper = engine.lookup("Ran");
    assert_eq!(upper.sources[0].entries[0].headword, "run");
}

#[test]
fn a_repeated_lookup_comes_back_identical_from_the_cache() {
    let dir = TmpDir::new();
    let en = builtin(&dir);
    PackSpec::new("fr", "French", "language")
        .entry(EntrySpec::new("cheval", "n").sense("a horse"))
        .write(&dir.path);

    let engine = Engine::open(&dir.path, &en);
    let first = engine.lookup("cheval");
    let second = engine.lookup("cheval");

    assert_eq!(first.sources.len(), 1);
    assert_eq!(
        serde_json::to_string(&first).unwrap(),
        serde_json::to_string(&second).unwrap()
    );
}

#[test]
fn suggestions_are_prefix_matches_ordered_and_deduped_across_sources() {
    let dir = TmpDir::new();
    let en = PackSpec::new("en", "English", "builtin")
        .entry(EntrySpec::new("running", "v").sense("moving").freq(5))
        .entry(EntrySpec::new("runner", "n").sense("one who runs").freq(0))
        .write(&dir.path);
    PackSpec::new("fr", "French", "language")
        .entry(EntrySpec::new("runner", "n").sense("courir").freq(1))
        .entry(EntrySpec::new("runny", "a").sense("fluide").freq(2))
        .write(&dir.path);

    let engine = Engine::open(&dir.path, &en);
    let result = engine.lookup("runn");

    assert!(result.sources.is_empty());
    let words: Vec<&str> = result.suggestions.iter().map(|s| s.word.as_str()).collect();
    assert_eq!(words, vec!["running", "runner", "runny"]);
    // `runner` exists in both sources but is offered once.
    assert_eq!(words.iter().filter(|w| **w == "runner").count(), 1);
}

#[test]
fn a_word_no_source_knows_returns_empty_sources_and_no_suggestions() {
    let dir = TmpDir::new();
    let en = builtin(&dir);

    let engine = Engine::open(&dir.path, &en);
    let result = engine.lookup("zzzzqq");

    assert!(result.sources.is_empty());
    assert!(result.suggestions.is_empty());
}

#[test]
fn a_v2_pack_is_refused_by_schema_not_by_file_presence() {
    let dir = TmpDir::new();
    let en = builtin(&dir);
    let mut old = PackSpec::new("fr", "French", "language");
    old.schema = "2".to_string();
    let old_path = old
        .entry(EntrySpec::new("cheval", "n").sense("a horse"))
        .write(&dir.path);

    let engine = Engine::open(&dir.path, &en);

    assert!(
        !engine.catalog().sources.iter().any(|s| s.lang == "fr"),
        "a schema-2 pack must not appear as installed"
    );
    assert!(engine.lookup("cheval").sources.is_empty());

    let err = winseek_dict::schema::check_file(&old_path).unwrap_err();
    assert!(err.contains("schema 3"), "unhelpful refusal: {err}");
}

#[test]
fn sources_answer_in_the_users_order() {
    let dir = TmpDir::new();
    let en = builtin(&dir);
    PackSpec::new("fr", "French", "language")
        .entry(EntrySpec::new("gift", "n").sense("poison"))
        .write(&dir.path);
    PackSpec::new("de", "German", "language")
        .entry(EntrySpec::new("gift", "n").sense("poison (German)"))
        .write(&dir.path);
    write_cfg(&dir.path, &["en", "de", "fr"], &["en", "de", "fr"]);

    let engine = Engine::open(&dir.path, &en);
    let result = engine.lookup("gift");

    assert_eq!(result.sources.len(), 2);
    assert_eq!(result.sources[0].lang, "de");
    assert_eq!(result.sources[1].lang, "fr");
}

#[test]
fn a_disabled_source_is_not_queried() {
    let dir = TmpDir::new();
    let en = builtin(&dir);
    PackSpec::new("fr", "French", "language")
        .entry(EntrySpec::new("gift", "n").sense("poison"))
        .write(&dir.path);
    PackSpec::new("de", "German", "language")
        .entry(EntrySpec::new("gift", "n").sense("poison (German)"))
        .write(&dir.path);
    write_cfg(&dir.path, &["en", "fr", "de"], &["fr"]);

    let engine = Engine::open(&dir.path, &en);
    let result = engine.lookup("gift");

    assert_eq!(result.sources.len(), 1);
    assert_eq!(result.sources[0].lang, "fr");
    let catalog = engine.catalog();
    let de = catalog.sources.iter().find(|s| s.lang == "de").unwrap();
    assert!(!de.enabled);
}

#[test]
fn set_sources_persists_and_reorders() {
    let dir = TmpDir::new();
    let en = PackSpec::new("en", "English", "builtin")
        .entry(EntrySpec::new("gift", "n").sense("a present"))
        .write(&dir.path);
    PackSpec::new("fr", "French", "language")
        .entry(EntrySpec::new("gift", "n").sense("poison"))
        .write(&dir.path);
    PackSpec::new("de", "German", "language")
        .entry(EntrySpec::new("gift", "n").sense("poison (German)"))
        .write(&dir.path);

    let mut engine = Engine::open(&dir.path, &en);
    let catalog = engine.set_sources(SourceCfg {
        version: 1,
        order: vec!["de".into(), "fr".into(), "en".into()],
        enabled: vec!["de".into(), "fr".into()],
    });
    assert_eq!(catalog.cfg.order, vec!["de", "fr", "en"]);
    assert_eq!(catalog.cfg.enabled, vec!["de", "fr"]);

    // A second engine reads the file the first one wrote.
    let reopened = Engine::open(&dir.path, &en);
    let result = reopened.lookup("gift");
    assert_eq!(result.sources[0].lang, "de");
    assert_eq!(
        result.sources.len(),
        2,
        "en is disabled in the saved config"
    );
}

#[test]
fn translations_are_attached_in_both_directions() {
    let dir = TmpDir::new();
    let en = PackSpec::new("en", "English", "builtin")
        .entry(EntrySpec::new("horse", "n").sense_with(
            "a large animal",
            &["the horse ran"],
            "00001740-n",
        ))
        .write(&dir.path);
    PackSpec::new("fr", "French", "language")
        .entry(
            EntrySpec::new("cheval", "n")
                .sense("a horse")
                .translation("en", "horse"),
        )
        .synset_translation("00001740-n", "cheval")
        .write(&dir.path);
    write_cfg(&dir.path, &["en", "fr"], &["en", "fr"]);

    let engine = Engine::open(&dir.path, &en);

    // English headword: the French lemma from the pack's translation table and OMW row.
    let english = engine.lookup("horse");
    let translations = &english.sources[0].entries[0].translations;
    assert!(translations
        .iter()
        .any(|t| t.target_lang == "fr" && t.lemma == "cheval"));
    assert_eq!(
        translations
            .iter()
            .filter(|t| t.target_lang == "fr" && t.lemma == "cheval")
            .count(),
        1,
        "the same lemma must not be listed twice"
    );

    // Foreign headword: its own translation rows point at English.
    let french = engine.lookup("cheval");
    let translations = &french.sources[0].entries[0].translations;
    assert!(translations
        .iter()
        .any(|t| t.target_lang == "en" && t.lemma == "horse"));
}

#[test]
fn related_words_and_examples_survive_the_read_path() {
    let dir = TmpDir::new();
    let en = PackSpec::new("en", "English", "builtin")
        .entry(
            EntrySpec::new("run", "v")
                .sense_with("move fast", &["she ran home", "run!"], "00001740-v")
                .related("synonym", "sprint")
                .ipa("rʌn"),
        )
        .write(&dir.path);

    let engine = Engine::open(&dir.path, &en);
    let entry = &engine.lookup("run").sources[0].entries[0];

    assert_eq!(entry.ipa.as_deref(), Some("rʌn"));
    assert_eq!(entry.senses[0].examples, vec!["she ran home", "run!"]);
    assert_eq!(entry.senses[0].synset.as_deref(), Some("00001740-v"));
    assert_eq!(entry.related[0].kind, "synonym");
    assert_eq!(entry.related[0].lemma, "sprint");
}

#[test]
fn gloss_words_that_are_headwords_come_back_as_cross_references() {
    let dir = TmpDir::new();
    let en = PackSpec::new("en", "English", "builtin")
        .entry(EntrySpec::new("bank", "n").sense("a financial institution that holds money"))
        .entry(EntrySpec::new("financial", "a").sense("about money"))
        .entry(EntrySpec::new("money", "n").sense("coins and notes"))
        .write(&dir.path);

    let engine = Engine::open(&dir.path, &en);
    let hit = &engine.lookup("bank").sources[0];

    // Words the pack answers for, in gloss order; ordinary words and stopwords stay plain.
    assert_eq!(hit.linked, vec!["financial", "money"]);
    assert!(!hit.linked.iter().any(|w| w == "that" || w == "a"));
}

#[test]
fn a_gloss_with_no_known_words_has_no_cross_references() {
    let dir = TmpDir::new();
    let en = PackSpec::new("en", "English", "builtin")
        .entry(EntrySpec::new("zzz", "n").sense("qwerty uiop"))
        .write(&dir.path);

    let engine = Engine::open(&dir.path, &en);
    assert!(engine.lookup("zzz").sources[0].linked.is_empty());
}

#[test]
fn the_word_of_the_day_is_stable_for_a_date_and_part_of_the_common_words() {
    let mut pack = PackSpec::new("en", "English", "builtin");
    for i in 1..=60 {
        pack = pack.entry(EntrySpec::new(&format!("w{i:02}"), "n").freq(i));
    }
    let dir = TmpDir::new();
    let en = pack.write(&dir.path);
    let engine = Engine::open(&dir.path, &en);

    let first = engine.word_of_day("2026-12-08").expect("a word of the day");
    assert_eq!(
        engine.word_of_day("2026-12-08").as_deref(),
        Some(first.as_str())
    );
    assert!(
        first.starts_with('w'),
        "picked from the fixture's common words: {first}"
    );

    // Walk a year of dates: the hash must spread over more than one word.
    let mut seen = std::collections::HashSet::new();
    for day in 1..=28 {
        let d = format!("2026-12-{day:02}");
        seen.insert(engine.word_of_day(&d).expect("a word"));
    }
    assert!(seen.len() > 1, "one word for every day of the month");
}
