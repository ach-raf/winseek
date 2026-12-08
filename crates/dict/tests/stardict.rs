//! StarDict import against real files on disk: a three-word dictionary, its dictzip twin, and
//! every refusal the importer promises (64-bit offsets, a missing index, a wordcount that lies,
//! MDict, Apple bundles, a dictionary with no text).
//!
//! The four files under `tests/fixtures/stardict/` are produced by [`sample`] in this file and
//! checked byte-for-byte by `committed_fixtures_match_their_helper` — no third-party blob is
//! checked in. Run `cargo test -p winseek-dict --test stardict regenerate -- --ignored` to
//! rewrite them after changing the helper.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};

use common::{EntrySpec, PackSpec, TmpDir};
use winseek_dict::stardict::{self, Report};
use winseek_dict::Engine;

/// One synthetic dictionary: header text, index, entry blob and its gzip twin.
struct Sample {
    ifo: String,
    idx: Vec<u8>,
    dict: Vec<u8>,
    dz: Vec<u8>,
}

/// Build the fixture dictionary. `words` is `(headword, entry text)`; `extra` adds `.ifo` lines
/// (for the 64-bit refusal), `wordcount` lies about the record count when set.
fn build(words: &[(&str, &str)], bookname: &str, extra: &str, wordcount: Option<u64>) -> Sample {
    let mut idx = Vec::new();
    let mut dict = Vec::new();
    for (word, text) in words {
        let offset = dict.len() as u32;
        dict.extend_from_slice(text.as_bytes());
        let size = text.len() as u32;
        idx.extend_from_slice(word.as_bytes());
        idx.push(0);
        idx.extend_from_slice(&offset.to_be_bytes());
        idx.extend_from_slice(&size.to_be_bytes());
    }
    let count = wordcount.unwrap_or(words.len() as u64);
    let ifo = format!(
        "StarDict's dict ifo file\nversion=2.4.2\nwordcount={count}\nidxfilesize={}\n\
         bookname={bookname}\nsametypesequence=m\n\
         description=Sample dictionary for the winseek importer tests.\nFree to use.\n\
         website=https://example.org/sample\n{extra}",
        idx.len()
    );
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&dict).expect("gzip fixture");
    let dz = encoder.finish().expect("gzip fixture");
    Sample { ifo, idx, dict, dz }
}

/// The committed fixture: three words, one with two definition lines, one with a pos marker,
/// one non-ASCII headword with HTML markup and a line that only repeats the headword.
fn sample() -> Sample {
    build(
        &[
            ("apple", "a round fruit\n(Rosaceae family)"),
            ("bank", "n. sloping land beside a body of water"),
            ("猫", "<b>猫</b><br>cat"),
        ],
        "Sample Dictionary",
        "",
        None,
    )
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/stardict")
}

/// Copy the committed dictionary into a temp folder (optionally only the `.dict.dz` form).
fn stage(dir: &Path, dagz: bool) {
    let src = fixture_dir();
    std::fs::copy(src.join("sample.ifo"), dir.join("sample.ifo")).expect("copy ifo");
    std::fs::copy(src.join("sample.idx"), dir.join("sample.idx")).expect("copy idx");
    let dict = if dagz {
        "sample.dict.dz"
    } else {
        "sample.dict"
    };
    std::fs::copy(src.join(dict), dir.join(dict)).expect("copy dict");
}

/// A built-in English pack next to the import, so the engine has its two-source case.
fn builtin(dir: &Path) -> PathBuf {
    PackSpec::new("en", "English", "builtin")
        .entry(EntrySpec::new("run", "v").sense("move fast"))
        .write(dir)
}

fn import_ok(dir: &Path, lang: &str) -> Report {
    stardict::import(&dir.join("sample.ifo"), lang, dir).expect("import")
}

#[test]
fn committed_fixtures_match_their_helper() {
    let sample = sample();
    let dir = fixture_dir();
    assert_eq!(
        std::fs::read(dir.join("sample.ifo")).expect("read ifo"),
        sample.ifo.as_bytes(),
        "sample.ifo drifted from the helper; regenerate the fixtures"
    );
    assert_eq!(
        std::fs::read(dir.join("sample.idx")).expect("read idx"),
        sample.idx
    );
    assert_eq!(
        std::fs::read(dir.join("sample.dict")).expect("read dict"),
        sample.dict
    );
    assert_eq!(
        std::fs::read(dir.join("sample.dict.dz")).expect("read dict.dz"),
        sample.dz
    );
}

/// Not a gate: rewrites the committed fixtures from [`sample`]. Run explicitly.
#[test]
#[ignore]
fn regenerate_fixtures() {
    let sample = sample();
    let dir = fixture_dir();
    std::fs::create_dir_all(&dir).expect("fixture dir");
    std::fs::write(dir.join("sample.ifo"), &sample.ifo).expect("write ifo");
    std::fs::write(dir.join("sample.idx"), &sample.idx).expect("write idx");
    std::fs::write(dir.join("sample.dict"), &sample.dict).expect("write dict");
    std::fs::write(dir.join("sample.dict.dz"), &sample.dz).expect("write dict.dz");
}

#[test]
fn imports_a_plain_stardict_dictionary_and_it_answers_lookups() {
    let dir = TmpDir::new();
    stage(&dir.path, false);
    let report = import_ok(&dir.path, "fr");

    assert_eq!(report.file, "dict-imp-sample-dictionary.db");
    assert_eq!(report.name, "Sample Dictionary");
    assert_eq!(report.lang, "fr");
    assert_eq!(report.entries, 3);
    // apple has two lines, bank one, 猫 one ("猫" alone is dropped).
    assert_eq!(report.senses, 4);
    assert_eq!(report.skipped, 0);
    assert!(report.bytes > 0);

    let en = builtin(&dir.path);
    let engine = Engine::open(&dir.path, &en);
    let catalog = engine.catalog();
    let imported = catalog
        .sources
        .iter()
        .find(|r| r.kind == "imported")
        .expect("the import is a catalog source");
    assert_eq!(imported.id, "dict-imp-sample-dictionary");
    assert_eq!(imported.lang, "fr");
    assert_eq!(imported.name, "Sample Dictionary");
    // The engine enables a new source on first sight (no dicts.json yet).
    assert!(imported.enabled);

    let apple = engine.lookup("apple");
    assert_eq!(apple.sources.len(), 1);
    let hit = &apple.sources[0];
    assert_eq!(hit.kind, "imported");
    assert_eq!(hit.name, "Sample Dictionary");
    assert_eq!(hit.entries.len(), 1);
    assert_eq!(hit.entries[0].pos, "other");
    let glosses: Vec<&str> = hit.entries[0]
        .senses
        .iter()
        .map(|s| s.gloss.as_str())
        .collect();
    assert_eq!(glosses, ["a round fruit", "(Rosaceae family)"]);

    let bank = engine.lookup("bank");
    assert_eq!(bank.sources[0].entries[0].pos, "n");

    let cat = engine.lookup("猫");
    assert_eq!(cat.sources.len(), 1);
    assert_eq!(cat.sources[0].entries[0].senses[0].gloss, "cat");
}

#[test]
fn imports_a_dictzip_with_the_same_result() {
    let dir = TmpDir::new();
    stage(&dir.path, true);
    let report = import_ok(&dir.path, "de");
    assert_eq!(report.entries, 3);
    assert_eq!(report.senses, 4);
    // The unpacked temp file is gone: an import leaves exactly one pack behind.
    let leftovers: Vec<String> = std::fs::read_dir(&dir.path)
        .expect("dir")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );
}

#[test]
fn a_second_import_of_the_same_bookname_is_refused() {
    let dir = TmpDir::new();
    stage(&dir.path, false);
    import_ok(&dir.path, "fr");
    let err =
        stardict::import(&dir.path.join("sample.ifo"), "fr", &dir.path).expect_err("second import");
    assert!(
        err.contains("already imported as dict-imp-sample-dictionary.db"),
        "{err}"
    );
}

#[test]
fn merges_two_records_for_the_same_headword_into_one_entry() {
    let dir = TmpDir::new();
    let s = build(
        &[("bank", "money\0"), ("bank", "river\0")],
        "Merged",
        "",
        None,
    );
    std::fs::write(dir.path.join("m.ifo"), &s.ifo).expect("ifo");
    std::fs::write(dir.path.join("m.idx"), &s.idx).expect("idx");
    std::fs::write(dir.path.join("m.dict"), &s.dict).expect("dict");

    let report = stardict::import(&dir.path.join("m.ifo"), "en", &dir.path).expect("import");
    assert_eq!(report.entries, 1);
    assert_eq!(report.senses, 2);
    let en = builtin(&dir.path);
    let engine = Engine::open(&dir.path, &en);
    let hit = engine.lookup("bank");
    assert_eq!(hit.sources.len(), 1);
    assert_eq!(hit.sources[0].entries.len(), 1);
    assert_eq!(hit.sources[0].entries[0].senses.len(), 2);
}

#[test]
fn refuses_64_bit_offsets() {
    let dir = TmpDir::new();
    let s = build(&[("a", "x")], "Wide", "idxoffsetbits=64\n", None);
    std::fs::write(dir.path.join("w.ifo"), &s.ifo).expect("ifo");
    std::fs::write(dir.path.join("w.idx"), &s.idx).expect("idx");
    std::fs::write(dir.path.join("w.dict"), &s.dict).expect("dict");
    let err = stardict::import(&dir.path.join("w.ifo"), "en", &dir.path).expect_err("64-bit");
    assert!(err.contains("idxoffsetbits=64"), "{err}");
}

#[test]
fn refuses_a_missing_index() {
    let dir = TmpDir::new();
    let s = build(&[("a", "x")], "No Index", "", None);
    std::fs::write(dir.path.join("n.ifo"), &s.ifo).expect("ifo");
    std::fs::write(dir.path.join("n.dict"), &s.dict).expect("dict");
    let err = stardict::import(&dir.path.join("n.ifo"), "en", &dir.path).expect_err("no idx");
    assert!(err.contains("has no .idx"), "{err}");
}

#[test]
fn imports_a_gzipped_index_the_way_freedict_ships_it() {
    let dir = TmpDir::new();
    stage(&dir.path, false);
    let idx = std::fs::read(dir.path.join("sample.idx")).expect("idx");
    std::fs::remove_file(dir.path.join("sample.idx")).expect("drop plain idx");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&idx).expect("gzip idx");
    std::fs::write(
        dir.path.join("sample.idx.gz"),
        encoder.finish().expect("gzip"),
    )
    .expect("write idx.gz");

    let report = import_ok(&dir.path, "fr");
    assert_eq!(report.entries, 3);
    assert_eq!(report.senses, 4);
}

#[test]
fn refuses_a_wordcount_that_does_not_match_the_index() {
    let dir = TmpDir::new();
    stage(&dir.path, false);
    let ifo = std::fs::read_to_string(dir.path.join("sample.ifo")).expect("ifo");
    std::fs::write(
        dir.path.join("sample.ifo"),
        ifo.replace("wordcount=3", "wordcount=5"),
    )
    .expect("rewrite ifo");
    let err =
        stardict::import(&dir.path.join("sample.ifo"), "fr", &dir.path).expect_err("mismatch");
    assert!(
        err.contains("3 records but its .ifo says wordcount=5"),
        "{err}"
    );
    assert!(!dir.path.join("dict-imp-sample-dictionary.db").exists());
}

#[test]
fn refuses_mdict_and_apple_bundles_by_name() {
    let dir = TmpDir::new();
    let mdx = dir.path.join("dictionary.mdx");
    std::fs::write(&mdx, b"not a stardict file").expect("mdx");
    let err = stardict::import(&mdx, "en", &dir.path).expect_err("mdict");
    assert!(err.contains("MDict"), "{err}");

    let bundle = dir.path.join("Oxford.dictionary");
    std::fs::write(&bundle, b"bundle").expect("bundle");
    let err = stardict::import(&bundle, "en", &dir.path).expect_err("apple");
    assert!(err.contains("Apple dictionary bundle"), "{err}");
}

#[test]
fn refuses_a_dictionary_with_no_usable_text() {
    let dir = TmpDir::new();
    let s = build(
        &[("empty", ""), ("markup", "<b></b><br>")],
        "Hollow",
        "",
        None,
    );
    std::fs::write(dir.path.join("h.ifo"), &s.ifo).expect("ifo");
    std::fs::write(dir.path.join("h.idx"), &s.idx).expect("idx");
    std::fs::write(dir.path.join("h.dict"), &s.dict).expect("dict");
    let err = stardict::import(&dir.path.join("h.ifo"), "en", &dir.path).expect_err("no text");
    assert!(err.contains("no entry in"), "{err}");
    assert!(!dir.path.join("dict-imp-hollow.db").exists());
}

#[test]
fn accepts_a_folder_or_a_sibling_file() {
    let dir = TmpDir::new();
    stage(&dir.path, false);
    // The folder holds exactly one .ifo.
    let report = stardict::import(&dir.path, "fr", &dir.path).expect("folder import");
    assert_eq!(report.entries, 3);
    std::fs::remove_file(dir.path.join(report.file.as_str())).expect("remove pack");

    // ...and the .idx resolves to its .ifo.
    let report =
        stardict::import(&dir.path.join("sample.idx"), "fr", &dir.path).expect("idx import");
    assert_eq!(report.entries, 3);
}
