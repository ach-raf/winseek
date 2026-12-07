//! The schema-v3 dictionary pack: one SQLite file per source, read-only at runtime.
//!
//! Every pack — the bundled English WordNet core, a downloaded language pack, an imported
//! StarDict dictionary — uses this exact shape. `tools/dictpack` writes it, [`Engine`] reads
//! it. A pack built before schema 3 has no `meta.schema = "3"` and is refused by
//! [`check`], never opened "because the file exists".
//!
//! The DDL is the contract from `docs/specs/2026-12-07-dictionary-spotlight-prd.md` §4.3.
//! Changing a column means changing the PRD and the fixture tests in the same commit.
//!
//! [`Engine`]: crate::Engine

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::path::Path;

/// The only pack schema this build reads.
pub const SCHEMA_VERSION: &str = "3";

/// Keys every pack carries in `meta`. `license_text` may be empty for a licence whose text
/// does not need to travel (WordNet's notice does), but the row itself must exist so the
/// catalog never has to guess.
pub const META_KEYS: &[&str] = &[
    "schema",
    "schema_version",
    "lang",
    "name",
    "kind",
    "source",
    "source_url",
    "license",
    "license_text",
    "built",
    "entries",
    "senses",
    "forms",
];

/// The complete schema-v3 DDL, in the order the writer applies it.
pub const SCHEMA_SQL: &str = r#"
PRAGMA page_size = 8192;
CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL) WITHOUT ROWID;

CREATE TABLE entry (
  id       INTEGER PRIMARY KEY,
  headword TEXT NOT NULL,
  norm     TEXT NOT NULL,
  pos      TEXT NOT NULL,
  ipa      TEXT,
  freq     INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX entry_norm ON entry(norm);
CREATE UNIQUE INDEX entry_ident ON entry(norm, pos, headword);

CREATE TABLE sense (
  entry_id   INTEGER NOT NULL,
  ord        INTEGER NOT NULL,
  gloss      TEXT NOT NULL,
  gloss_lang TEXT NOT NULL,
  tags       TEXT NOT NULL DEFAULT '',
  examples   TEXT NOT NULL DEFAULT '',
  synset     TEXT,
  PRIMARY KEY (entry_id, ord)
) WITHOUT ROWID;

CREATE TABLE form (
  norm     TEXT NOT NULL,
  entry_id INTEGER NOT NULL,
  display  TEXT NOT NULL
);
CREATE INDEX form_norm ON form(norm);

CREATE TABLE translation (
  entry_id    INTEGER NOT NULL,
  target_lang TEXT NOT NULL,
  lemma       TEXT NOT NULL,
  norm        TEXT NOT NULL
);
CREATE INDEX translation_lookup ON translation(target_lang, norm);
CREATE INDEX translation_entry ON translation(entry_id);

CREATE TABLE related (
  entry_id INTEGER NOT NULL,
  kind     TEXT NOT NULL,
  lemma    TEXT NOT NULL,
  norm     TEXT NOT NULL
);
CREATE INDEX related_entry ON related(entry_id);

CREATE TABLE synset_translation (
  synset TEXT NOT NULL,
  lemma  TEXT NOT NULL,
  norm   TEXT NOT NULL,
  PRIMARY KEY (synset, lemma)
) WITHOUT ROWID;
CREATE INDEX synset_translation_synset ON synset_translation(synset);
"#;

/// What a pack says about itself. Built from `meta` by [`check`]; the catalog and the
/// verifier both read this, so there is one interpretation of a pack header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackInfo {
    pub schema: String,
    pub lang: String,
    pub name: String,
    pub kind: String,
    pub source: String,
    pub source_url: String,
    pub license: String,
    pub license_text: String,
    pub built: String,
    /// Counts as the writer recorded them. `--verify` compares them with the real tables.
    pub entries: u64,
    pub senses: u64,
    pub forms: u64,
}

/// Read one `meta` value.
pub fn meta_value(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row("SELECT v FROM meta WHERE k = ?1", [key], |r| r.get(0))
        .optional()
        .map_err(|e| format!("read meta.{key}: {e}"))
}

fn required(conn: &Connection, key: &str) -> Result<String, String> {
    meta_value(conn, key)?.ok_or_else(|| format!("pack has no meta.{key}"))
}

fn count(conn: &Connection, key: &str) -> Result<u64, String> {
    required(conn, key)?
        .parse()
        .map_err(|e| format!("meta.{key} is not a number: {e}"))
}

/// Refuse anything that is not a schema-v3 pack, with a message that says what to do.
///
/// This is the only gate the engine opens a file through: a v2 file is reported as
/// `Update` by the catalog, never queried, so a half-working pack cannot answer.
pub fn check(conn: &Connection) -> Result<PackInfo, String> {
    let schema = conn
        .query_row("SELECT v FROM meta WHERE k = 'schema'", [], |r| {
            r.get::<_, String>(0)
        })
        .optional()
        .map_err(|e| format!("pack has no readable meta table: {e}"))?
        .ok_or_else(|| {
            format!(
                "pack has no meta.schema: it predates schema {SCHEMA_VERSION} and must be rebuilt"
            )
        })?;
    if schema != SCHEMA_VERSION {
        return Err(format!(
            "pack schema {schema} is not schema {SCHEMA_VERSION}: rebuild or update the pack"
        ));
    }
    Ok(PackInfo {
        schema,
        lang: required(conn, "lang")?,
        name: required(conn, "name")?,
        kind: required(conn, "kind")?,
        source: required(conn, "source")?,
        source_url: meta_value(conn, "source_url")?.unwrap_or_default(),
        license: required(conn, "license")?,
        license_text: meta_value(conn, "license_text")?.unwrap_or_default(),
        built: meta_value(conn, "built")?.unwrap_or_default(),
        entries: count(conn, "entries")?,
        senses: count(conn, "senses")?,
        forms: count(conn, "forms")?,
    })
}

/// Actual row counts, independent of what `meta` claims. Used by `--verify` and by the
/// engine's startup log so a truncated pack is visible instead of quietly answering less.
pub fn row_counts(conn: &Connection) -> Result<(u64, u64, u64, u64, u64), String> {
    let one = |sql: &str| -> Result<u64, String> {
        conn.query_row(sql, [], |r| r.get::<_, i64>(0))
            .map(|n| n as u64)
            .map_err(|e| format!("count: {e}"))
    };
    Ok((
        one("SELECT COUNT(*) FROM entry")?,
        one("SELECT COUNT(*) FROM sense")?,
        one("SELECT COUNT(*) FROM form")?,
        one("SELECT COUNT(*) FROM related")?,
        one("SELECT COUNT(*) FROM entry WHERE ipa IS NOT NULL AND ipa <> ''")?,
    ))
}

/// Open a pack read-only and [`check`] it. The catalog and `--verify` both come through here.
pub fn check_file(path: &Path) -> Result<PackInfo, String> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open {}: {e}", path.display()))?;
    check(&conn)
}
