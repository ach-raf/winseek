//! Read-side SQL for one pack. Private to the engine: the app never sees SQL, so the query
//! shapes and the ordering rules live in exactly one place.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::engine::{pos_rank, DictEntry, Related, Sense, Translation};

pub(crate) struct EntryRow {
    id: i64,
    headword: String,
    pos: String,
    ipa: Option<String>,
    freq: i64,
}

/// `(entries, via_form)`: the entries that matched and, when the match was an inflected form,
/// the form that was typed.
pub(crate) type PackHit = (Vec<DictEntry>, Option<String>);

/// A pack is opened read-only and without a mutex: one connection per source, owned by the
/// engine, so SQLite cannot start a writer or a lock race from a lookup.
pub(crate) fn open_read(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open {}: {e}", path.display()))
}

/// The answer for one source, or `None` when the word is not there.
///
/// Exact headwords win over inflected forms; the candidates are tried in order (the word
/// itself, then WordNet morphy for English). `via_form` is the display form that matched.
pub(crate) fn hit(conn: &Connection, candidates: &[String]) -> Result<Option<PackHit>, String> {
    for norm in candidates {
        let rows = entries_by_norm(conn, norm)?;
        if !rows.is_empty() {
            return Ok(Some((build_entries(conn, rows)?, None)));
        }
    }
    for norm in candidates {
        if let Some((row, display)) = entry_by_form(conn, norm)? {
            return Ok(Some((build_entries(conn, vec![row])?, Some(display))));
        }
    }
    Ok(None)
}

fn entries_by_norm(conn: &Connection, norm: &str) -> Result<Vec<EntryRow>, String> {
    let mut st = conn
        .prepare("SELECT id, headword, pos, ipa, freq FROM entry WHERE norm = ?1")
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([norm], row_from)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

fn entry_by_form(conn: &Connection, norm: &str) -> Result<Option<(EntryRow, String)>, String> {
    conn.query_row(
        "SELECT e.id, e.headword, e.pos, e.ipa, e.freq, f.display
         FROM form f JOIN entry e ON e.id = f.entry_id
         WHERE f.norm = ?1
         ORDER BY (e.freq = 0), e.freq, e.headword
         LIMIT 1",
        [norm],
        |r| {
            Ok((
                EntryRow {
                    id: r.get(0)?,
                    headword: r.get(1)?,
                    pos: r.get(2)?,
                    ipa: r.get(3)?,
                    freq: r.get(4)?,
                },
                r.get(5)?,
            ))
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn row_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<EntryRow> {
    Ok(EntryRow {
        id: r.get(0)?,
        headword: r.get(1)?,
        pos: r.get(2)?,
        ipa: r.get(3)?,
        freq: r.get(4)?,
    })
}

fn build_entries(conn: &Connection, rows: Vec<EntryRow>) -> Result<Vec<DictEntry>, String> {
    let mut rows = rows;
    rows.sort_by(|a, b| {
        (pos_rank(&a.pos), a.freq == 0, a.freq, &a.headword).cmp(&(
            pos_rank(&b.pos),
            b.freq == 0,
            b.freq,
            &b.headword,
        ))
    });
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(DictEntry {
            headword: row.headword,
            pos: row.pos,
            ipa: row.ipa.filter(|s| !s.is_empty()),
            senses: senses_for(conn, row.id)?,
            related: related_for(conn, row.id)?,
            translations: translations_for(conn, row.id)?,
        });
    }
    Ok(out)
}

fn senses_for(conn: &Connection, entry_id: i64) -> Result<Vec<Sense>, String> {
    let mut st = conn
        .prepare(
            "SELECT ord, gloss, gloss_lang, tags, examples, synset
             FROM sense WHERE entry_id = ?1 ORDER BY ord",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([entry_id], |r| {
            let examples: String = r.get(4)?;
            Ok(Sense {
                ord: r.get(0)?,
                gloss: r.get(1)?,
                gloss_lang: r.get(2)?,
                tags: r.get(3)?,
                examples: examples
                    .split('\n')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect(),
                synset: r.get(5)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

fn related_for(conn: &Connection, entry_id: i64) -> Result<Vec<Related>, String> {
    let mut st = conn
        .prepare("SELECT kind, lemma FROM related WHERE entry_id = ?1 ORDER BY kind, lemma")
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([entry_id], |r| {
            Ok(Related {
                kind: r.get(0)?,
                lemma: r.get(1)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

fn translations_for(conn: &Connection, entry_id: i64) -> Result<Vec<Translation>, String> {
    let mut st = conn
        .prepare(
            "SELECT target_lang, lemma FROM translation
             WHERE entry_id = ?1 ORDER BY target_lang, lemma",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([entry_id], |r| {
            Ok(Translation {
                target_lang: r.get(0)?,
                lemma: r.get(1)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

/// A foreign lemma this pack translates an English word to (`translation.target_lang = en`).
pub(crate) fn english_translations(
    conn: &Connection,
    norm: &str,
    limit: usize,
) -> Result<Vec<String>, String> {
    let mut st = conn
        .prepare(
            "SELECT e.headword FROM translation t JOIN entry e ON e.id = t.entry_id
             WHERE t.target_lang = 'en' AND t.norm = ?1
             ORDER BY (e.freq = 0), e.freq, e.headword
             LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(rusqlite::params![norm, limit as i64], |r| {
            r.get::<_, String>(0)
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

/// OMW lemmas aligned to one WordNet synset.
pub(crate) fn synset_translations(
    conn: &Connection,
    synset: &str,
    limit: usize,
) -> Result<Vec<String>, String> {
    let mut st = conn
        .prepare(
            "SELECT lemma FROM synset_translation
             WHERE synset = ?1 ORDER BY lemma LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(rusqlite::params![synset, limit as i64], |r| {
            r.get::<_, String>(0)
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

/// Prefix suggestions for a miss: most common first (`freq = 0` last), then shorter, then
/// alphabetical. Returns `(word, norm)`.
pub(crate) fn suggest(
    conn: &Connection,
    prefix: &str,
    limit: usize,
) -> Result<Vec<(String, String)>, String> {
    let mut escaped = String::with_capacity(prefix.len());
    for ch in prefix.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped.push('%');
    let mut st = conn
        .prepare(
            "SELECT headword, norm FROM entry
             WHERE norm LIKE ?1 ESCAPE '\\'
             ORDER BY (freq = 0), freq, length(headword), headword
             LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(rusqlite::params![escaped, limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}
