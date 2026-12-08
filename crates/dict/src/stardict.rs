//! StarDict importer: a user's own `.ifo` + `.idx` + `.dict` (or `.dict.dz`) becomes one
//! schema-v3 pack, so a dictionary they downloaded answers a lookup like any other source.
//!
//! StarDict is the format GoldenDict and most free dictionary sites publish:
//!
//! - `.ifo` — a small header (`bookname`, `wordcount`, `idxfilesize`, `sametypesequence`,
//!   `idxoffsetbits`, `description`, …), first line optionally NUL-terminated.
//! - `.idx` — one record per word: UTF-8 word, NUL, 4-byte big-endian offset, 4-byte
//!   big-endian size. `idxoffsetbits=64` is refused: this reader has no 64-bit variant.
//!   FreeDict ships the index gzipped (`.idx.gz`); that is unpacked once, at import.
//! - `.dict` — the entry blobs the offsets point into; `.dict.dz` is the same bytes as a
//!   dictzip (gzip with a chunk table). The gzip is decompressed **once, at import**, into a
//!   temp file: a lookup never seeks inside a compressed stream.
//!
//! What StarDict cannot give us: IPA, inflected forms and structured translations. The card
//! simply shows fewer sections (PRD §8). Entries also carry no part of speech, so the pos is
//! `other` unless the definition opens with an obvious `n.` / `verb:` marker.
//!
//! The importer refuses with a named reason rather than importing something half-usable: an
//! MDict `.mdx`, an Apple `.dictionary` bundle, a missing `.idx`/`.dict`, a wordcount that does
//! not match the index, or a dictionary whose entries carry no text at all.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};

use crate::schema::{self, SCHEMA_SQL};

/// `meta.kind` of a pack the user imported, as opposed to `builtin` / `language`.
pub const IMPORT_KIND: &str = "imported";

/// Longest definition text read for one record. A corrupt offset must not allocate a gigabyte.
const MAX_RECORD_BYTES: u64 = 4 * 1024 * 1024;
/// Senses one headword keeps; no real dictionary entry needs more, and it bounds a card.
const MAX_SENSES: usize = 64;
/// A StarDict word longer than this means the index is not a StarDict index.
const MAX_WORD_BYTES: usize = 4096;

/// What an import did. `file` is the pack's file name inside the dictionary folder; the engine
/// derives the source id from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub file: String,
    pub name: String,
    pub lang: String,
    pub entries: u64,
    pub senses: u64,
    /// Records with no usable text (empty, binary-only, HTML with nothing but markup).
    pub skipped: u64,
    pub bytes: u64,
}

/// The `.ifo` header, as far as the importer needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ifo {
    pub name: String,
    pub wordcount: u64,
    pub idxfilesize: Option<u64>,
    pub sametypesequence: Option<String>,
    pub idxoffsetbits: u32,
    pub description: String,
    pub website: String,
    pub license: String,
}

/// Import the StarDict dictionary described by `path` (an `.ifo`, or any sibling file, or the
/// directory holding them) into `out_dir` as `dict-imp-<slug>.db`.
///
/// The pack is written to a temp file, verified through [`schema::check_file`], and only then
/// renamed: a failed import leaves no file the catalog would offer.
pub fn import(path: &Path, lang: &str, out_dir: &Path) -> Result<Report, String> {
    let lang = check_lang(lang)?;
    let ifo_path = resolve_ifo(path)?;
    let ifo = parse_ifo(&ifo_path)?;
    if ifo.idxoffsetbits != 32 {
        return Err(format!(
            "{} uses idxoffsetbits={}; only 32-bit StarDict indexes can be imported",
            ifo_path.display(),
            ifo.idxoffsetbits
        ));
    }
    if ifo.wordcount == 0 {
        return Err(format!(
            "{} says wordcount=0; there is nothing to import",
            ifo_path.display()
        ));
    }

    let base = ifo_path.with_extension("");
    let plain_idx = base.with_extension("idx");
    let idx_gz = PathBuf::from(format!("{}.gz", plain_idx.display()));
    let (idx_path, _unpacked_idx) = if plain_idx.is_file() {
        (plain_idx, None)
    } else if idx_gz.is_file() {
        // FreeDict (and some GoldenDict downloads) ship the index gzipped: unpack it once,
        // exactly like `.dict.dz`, and read the plain file.
        let tmp = TmpPath::new(out_dir.join(format!(".{}.idx.tmp", file_stem(&ifo_path))));
        let bytes = gunzip(&idx_gz, tmp.path(), "gzip index")?;
        log::info!(
            "dict: unpacked {} ({bytes} bytes) for import",
            idx_gz.display()
        );
        let path = tmp.path().to_path_buf();
        (path, Some(tmp))
    } else {
        return Err(format!(
            "{} has no .idx (or .idx.gz) beside it; a StarDict dictionary needs the .ifo, .idx \
             and .dict (or .dict.dz) in one folder",
            ifo_path.display()
        ));
    };

    let dict_plain = base.with_extension("dict");
    let dict_dz = PathBuf::from(format!("{}.dz", dict_plain.display()));
    let (dict_path, _unpacked) = if dict_dz.is_file() {
        let tmp = TmpPath::new(out_dir.join(format!(".{}.dict.tmp", file_stem(&ifo_path))));
        let bytes = gunzip(&dict_dz, tmp.path(), "dictzip file")?;
        log::info!(
            "dict: unpacked {} ({} bytes) for import",
            dict_dz.display(),
            bytes
        );
        let path = tmp.path().to_path_buf();
        (path, Some(tmp))
    } else if dict_plain.is_file() {
        (dict_plain, None)
    } else {
        return Err(format!(
            "{} has no .dict or .dict.dz beside it; the .ifo and .idx alone carry no definitions",
            ifo_path.display()
        ));
    };

    if let Some(want) = ifo.idxfilesize {
        let got = fs::metadata(&idx_path).map(|m| m.len()).unwrap_or(0);
        if want != got {
            log::warn!(
                "dict: {} says idxfilesize={want} but the file is {got} bytes; reading it anyway",
                idx_path.display()
            );
        }
    }

    let slug = slug(&ifo.name);
    let file = format!("dict-imp-{slug}.db");
    fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;
    let final_path = out_dir.join(&file);
    if final_path.exists() {
        return Err(format!(
            "“{}” is already imported as {file}; remove it in Settings before importing it again",
            ifo.name
        ));
    }

    let mut tmp_db = TmpPath::new(out_dir.join(format!("{file}.tmp")));
    let counts = build_pack(&tmp_db, &ifo, &idx_path, &dict_path, &lang, &ifo_path)?;
    if counts.entries == 0 {
        return Err(format!(
            "no entry in {} carried usable text; nothing was imported",
            ifo_path.display()
        ));
    }

    let info = schema::check_file(tmp_db.path()).map_err(|e| {
        format!("the imported pack failed its own verification ({e}); nothing was imported")
    })?;
    if info.entries != counts.entries || info.senses != counts.senses {
        return Err(format!(
            "the imported pack records {} entries / {} senses but its tables hold {} / {}; \
             nothing was imported",
            info.entries, info.senses, counts.entries, counts.senses
        ));
    }
    fs::rename(tmp_db.path(), &final_path)
        .map_err(|e| format!("install {}: {e}", final_path.display()))?;
    // The rename already moved the temp file away; forget it so Drop does not race it.
    tmp_db.disarm();

    let bytes = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
    log::info!(
        "dict: imported “{}” ({lang}) as {file}: {} entries, {} senses, {} skipped, {bytes} bytes",
        ifo.name,
        counts.entries,
        counts.senses,
        counts.skipped
    );
    Ok(Report {
        file,
        name: ifo.name,
        lang,
        entries: counts.entries,
        senses: counts.senses,
        skipped: counts.skipped,
        bytes,
    })
}

#[derive(Default)]
struct Counts {
    entries: u64,
    senses: u64,
    skipped: u64,
}

/// Write the pack body and its `meta`, in one transaction. Returns what it wrote.
fn build_pack(
    tmp_db: &TmpPath,
    ifo: &Ifo,
    idx_path: &Path,
    dict_path: &Path,
    lang: &str,
    ifo_path: &Path,
) -> Result<Counts, String> {
    let conn = Connection::open(tmp_db.path())
        .map_err(|e| format!("create {}: {e}", tmp_db.path().display()))?;
    conn.execute_batch(SCHEMA_SQL)
        .map_err(|e| format!("pack schema: {e}"))?;
    // The file is a temp that is either verified-and-renamed or deleted: journaling buys
    // nothing, and one transaction is what keeps a big dictionary fast to import.
    conn.execute_batch(
        "PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF; PRAGMA cache_size = -65536;",
    )
    .map_err(|e| format!("pack pragmas: {e}"))?;

    let seq = ifo.sametypesequence.clone().filter(|s| !s.is_empty());
    let mut data =
        File::open(dict_path).map_err(|e| format!("open {}: {e}", dict_path.display()))?;
    let data_len = data
        .metadata()
        .map(|m| m.len())
        .map_err(|e| format!("{}: {e}", dict_path.display()))?;
    let mut index = BufReader::new(
        File::open(idx_path).map_err(|e| format!("open {}: {e}", idx_path.display()))?,
    );

    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("pack transaction: {e}"))?;
    let mut counts = Counts::default();
    let mut ids: HashMap<(String, String, String), i64> = HashMap::new();
    let mut ords: HashMap<i64, i64> = HashMap::new();
    let mut records: u64 = 0;

    {
        let mut ins_entry = tx
            .prepare("INSERT INTO entry (id, headword, norm, pos, ipa, freq) VALUES (?1, ?2, ?3, ?4, NULL, 0)")
            .map_err(|e| e.to_string())?;
        let mut ins_sense = tx
            .prepare(
                "INSERT INTO sense (entry_id, ord, gloss, gloss_lang, tags, examples, synset)
                 VALUES (?1, ?2, ?3, ?4, '', '', NULL)",
            )
            .map_err(|e| e.to_string())?;

        let mut word = Vec::new();
        let mut head = [0u8; 8];
        loop {
            word.clear();
            let n = index
                .read_until(0, &mut word)
                .map_err(|e| format!("read {}: {e}", idx_path.display()))?;
            if n == 0 {
                break;
            }
            if !word.ends_with(&[0]) {
                return Err(format!(
                    "{} ends in the middle of a word ({} bytes without a terminator)",
                    idx_path.display(),
                    word.len()
                ));
            }
            word.pop();
            if word.len() > MAX_WORD_BYTES {
                return Err(format!(
                    "{} has a {}-byte word; it is not a StarDict index",
                    idx_path.display(),
                    word.len()
                ));
            }
            index.read_exact(&mut head).map_err(|e| {
                format!(
                    "{}: a record ends before its offset and size ({e})",
                    idx_path.display()
                )
            })?;
            let offset = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as u64;
            let size = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as u64;
            records += 1;

            let headword = String::from_utf8_lossy(&word).trim().to_string();
            if headword.is_empty() || size == 0 || size > MAX_RECORD_BYTES {
                counts.skipped += 1;
                continue;
            }
            if offset.saturating_add(size) > data_len {
                counts.skipped += 1;
                log::warn!(
                    "dict: {headword:?} points past the end of {} ({offset}+{size} > {data_len}); skipped",
                    dict_path.display()
                );
                continue;
            }
            let mut buf = vec![0u8; size as usize];
            if let Err(e) = data
                .seek(SeekFrom::Start(offset))
                .and_then(|_| data.read_exact(&mut buf))
            {
                counts.skipped += 1;
                log::warn!(
                    "dict: could not read {headword:?} from {}: {e}",
                    dict_path.display()
                );
                continue;
            }

            let fields = match split_fields(&buf, seq.as_deref()) {
                Ok(f) => f,
                Err(e) => {
                    counts.skipped += 1;
                    log::warn!("dict: {headword:?} has an unreadable record: {e}");
                    continue;
                }
            };
            let text = fields
                .iter()
                .filter(|(t, _)| is_text_type(*t))
                .map(|(_, bytes)| strip_markup(&String::from_utf8_lossy(bytes)))
                .collect::<Vec<_>>()
                .join("\n");
            let norm = crate::key(&headword);
            let mut lines: Vec<String> = Vec::new();
            for line in text.split('\n') {
                let line = clean_line(line);
                if line.is_empty() || crate::key(&line) == norm {
                    continue;
                }
                lines.push(line);
                if lines.len() == MAX_SENSES {
                    break;
                }
            }
            if lines.is_empty() {
                counts.skipped += 1;
                continue;
            }

            let pos = lines
                .iter()
                .find_map(|l| pos_hint(l))
                .unwrap_or("other")
                .to_string();
            let key = (norm, pos.clone(), headword.clone());
            let id = match ids.get(&key) {
                Some(id) => *id,
                None => {
                    let id = ids.len() as i64 + 1;
                    ins_entry
                        .execute(params![id, headword, key.0, pos])
                        .map_err(|e| format!("insert {headword:?}: {e}"))?;
                    ids.insert(key.clone(), id);
                    counts.entries += 1;
                    id
                }
            };
            for line in lines {
                let ord = ords.entry(id).or_insert(0);
                ins_sense
                    .execute(params![id, *ord, line, lang])
                    .map_err(|e| format!("insert sense: {e}"))?;
                *ord += 1;
                counts.senses += 1;
            }
        }
    }

    if records != ifo.wordcount {
        return Err(format!(
            "{} has {records} records but its .ifo says wordcount={}; the files do not belong together",
            idx_path.display(),
            ifo.wordcount
        ));
    }

    let license = if ifo.license.is_empty() {
        "user-supplied".to_string()
    } else {
        ifo.license.clone()
    };
    let mut license_text = ifo.description.trim().to_string();
    if !ifo.website.is_empty() {
        if !license_text.is_empty() {
            license_text.push('\n');
        }
        license_text.push_str(&format!("Website: {}", ifo.website));
    }
    let source = ifo_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let meta = [
        ("schema", schema::SCHEMA_VERSION.to_string()),
        ("schema_version", schema::SCHEMA_VERSION.to_string()),
        ("lang", lang.to_string()),
        ("name", ifo.name.clone()),
        ("kind", IMPORT_KIND.to_string()),
        ("source", source),
        ("source_url", ifo.website.clone()),
        ("license", license),
        ("license_text", license_text),
        ("built", today_utc()),
        ("entries", counts.entries.to_string()),
        ("senses", counts.senses.to_string()),
        ("forms", "0".to_string()),
    ];
    for (k, v) in meta {
        tx.execute("INSERT INTO meta (k, v) VALUES (?1, ?2)", params![k, v])
            .map_err(|e| format!("meta {k}: {e}"))?;
    }
    tx.commit().map_err(|e| format!("commit pack: {e}"))?;
    Ok(counts)
}

/// Resolve what the user pointed at to a `.ifo`: the file itself, a sibling of the same
/// dictionary, or the folder it lives in. MDict and Apple bundles get a reason, not a shrug.
fn resolve_ifo(path: &Path) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err(format!("nothing at {}", path.display()));
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if path.is_dir() {
        let mut found: Vec<PathBuf> = fs::read_dir(path)
            .map_err(|e| format!("read {}: {e}", path.display()))?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ifo")))
            .collect();
        found.sort();
        return match found.len() {
            1 => Ok(found.remove(0)),
            0 => Err(format!(
                "{} holds no .ifo file; a StarDict dictionary needs the .ifo, .idx and .dict \
                 (or .dict.dz) together",
                path.display()
            )),
            _ => Err(format!(
                "{} holds {} .ifo files; point at the one you want to import",
                path.display(),
                found.len()
            )),
        };
    }
    match ext.as_str() {
        "ifo" => Ok(path.to_path_buf()),
        "idx" => Ok(path.with_extension("ifo")),
        "dict" => Ok(path.with_extension("ifo")),
        "dz" => {
            // x.dict.dz -> x.ifo (a plain with_extension would give x.dict.ifo).
            let stem = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let stem = stem.strip_suffix(".dz").unwrap_or(&stem);
            let stem = stem.strip_suffix(".dict").unwrap_or(stem);
            Ok(path.with_file_name(format!("{stem}.ifo")))
        }
        "mdx" | "mdd" => Err(format!(
            "{} is an MDict file; winseek imports StarDict dictionaries (.ifo, .idx and \
             .dict or .dict.dz)",
            path.display()
        )),
        "dictionary" => Err(format!(
            "{} is an Apple dictionary bundle; winseek imports StarDict dictionaries",
            path.display()
        )),
        _ => Err(format!(
            "{} is not a StarDict .ifo file; point at the dictionary's .ifo (its .idx and \
             .dict or .dict.dz must sit beside it)",
            path.display()
        )),
    }
}

/// Parse the `.ifo` header. The first line is `StarDict's dict ifo file` and may end in NUL;
/// `description` may continue over several lines.
pub fn parse_ifo(path: &Path) -> Result<Ifo, String> {
    let raw = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&raw);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut fields: Vec<(String, String)> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\u{0}').trim_end_matches('\r');
        if i == 0 && line.starts_with("StarDict's dict ifo file") {
            continue;
        }
        if line.is_empty() {
            continue;
        }
        match line.find('=') {
            Some(at) => fields.push((
                line[..at].trim().to_lowercase(),
                line[at + 1..].trim_start().to_string(),
            )),
            // Only the free-text keys may continue on the next line.
            None => {
                let continues = fields
                    .last()
                    .is_some_and(|(k, _)| matches!(k.as_str(), "description" | "author" | "email"));
                if continues {
                    if let Some((_, v)) = fields.last_mut() {
                        v.push('\n');
                        v.push_str(line.trim());
                    }
                } else {
                    log::warn!(
                        "dict: {} line {i} is not key=value: {line:?}",
                        path.display()
                    );
                }
            }
        }
    }
    let get = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    };
    let name = get("bookname")
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| {
            format!(
                "{} has no bookname; it is not a StarDict .ifo header",
                path.display()
            )
        })?;
    let wordcount: u64 = get("wordcount")
        .ok_or_else(|| format!("{} has no wordcount", path.display()))?
        .trim()
        .parse()
        .map_err(|e| format!("{}: wordcount is not a number ({e})", path.display()))?;
    let idxfilesize = match get("idxfilesize") {
        Some(v) => Some(
            v.trim()
                .parse()
                .map_err(|e| format!("{}: idxfilesize is not a number ({e})", path.display()))?,
        ),
        None => None,
    };
    let idxoffsetbits = match get("idxoffsetbits") {
        Some(v) => v
            .trim()
            .parse()
            .map_err(|e| format!("{}: idxoffsetbits is not a number ({e})", path.display()))?,
        None => 32,
    };
    Ok(Ifo {
        name: name.trim().to_string(),
        wordcount,
        idxfilesize,
        sametypesequence: get("sametypesequence").filter(|v| !v.is_empty()),
        idxoffsetbits,
        description: get("description").unwrap_or_default(),
        website: get("website").unwrap_or_default(),
        license: get("license").unwrap_or_default(),
    })
}

/// The fields of one entry blob: `(type, bytes)`.
///
/// With `sametypesequence` the record carries no per-field type letters and the sequence names
/// them; a lowercase type ends at NUL except the last field, which runs to the record's end.
/// Without it every field starts with its type letter. Uppercase types are binary and carry a
/// 4-byte big-endian length.
fn split_fields(data: &[u8], seq: Option<&str>) -> Result<Vec<(char, Vec<u8>)>, String> {
    let mut out = Vec::new();
    let mut at = 0usize;
    match seq {
        Some(seq) => {
            let types: Vec<char> = seq.chars().collect();
            for (i, ty) in types.iter().enumerate() {
                if at >= data.len() {
                    return Err(format!("record ends before field {} ({ty})", i + 1));
                }
                if ty.is_ascii_lowercase() {
                    let last = i + 1 == types.len();
                    let end = if last {
                        data.len()
                    } else {
                        match data[at..].iter().position(|b| *b == 0) {
                            Some(n) => at + n,
                            None => data.len(),
                        }
                    };
                    out.push((*ty, trim_nul(data[at..end].to_vec())));
                    at = (end + 1).min(data.len());
                } else {
                    if at + 4 > data.len() {
                        return Err(format!("binary field {} ({ty}) has no length", i + 1));
                    }
                    let n = u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
                        as usize;
                    at += 4;
                    if at + n > data.len() {
                        return Err(format!(
                            "binary field {} ({ty}) runs past the record",
                            i + 1
                        ));
                    }
                    out.push((*ty, data[at..at + n].to_vec()));
                    at += n;
                }
            }
        }
        None => loop {
            if at >= data.len() {
                break;
            }
            let ty = data[at] as char;
            at += 1;
            if ty.is_ascii_lowercase() {
                let end = match data[at..].iter().position(|b| *b == 0) {
                    Some(n) => at + n,
                    None => data.len(),
                };
                out.push((ty, trim_nul(data[at..end].to_vec())));
                at = (end + 1).min(data.len());
            } else {
                if at + 4 > data.len() {
                    return Err("binary field has no length".to_string());
                }
                let n = u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
                    as usize;
                at += 4;
                if at + n > data.len() {
                    return Err("binary field runs past the record".to_string());
                }
                out.push((ty, data[at..at + n].to_vec()));
                at += n;
            }
        },
    }
    Ok(out)
}

/// Field bytes without the record's trailing NUL padding.
fn trim_nul(mut bytes: Vec<u8>) -> Vec<u8> {
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    bytes
}

/// Field types that carry a definition. `t` is the phonetic string (PRD §8: no IPA from
/// StarDict) and `r`/uppercase types are resources, not text.
fn is_text_type(ty: char) -> bool {
    matches!(ty, 'm' | 'l' | 'g' | 'x' | 'y' | 'k' | 'w' | 'h' | 'n')
}

/// StarDict markup to plain text: HTML/XDXF/Pango tags removed (`<br>`, `<tr>`, `<ref …>`,
/// `<k>`, `<c>`, … become line breaks or the text they wrap), entities decoded.
pub fn strip_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        // A '<' followed by whitespace or a digit is text ("2 < 3"), not a tag. Dictionary
        // markup escapes those as `&lt;`; prose that does not must survive.
        let tag_start = tail
            .as_bytes()
            .get(1)
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'!' | b'?'));
        if !tag_start {
            out.push('<');
            rest = &tail[1..];
            continue;
        }
        match tail.find('>') {
            Some(close) => {
                let tag = &tail[1..close];
                let name = tag
                    .trim_start_matches('/')
                    .trim_end_matches('/')
                    .split(|c: char| c.is_whitespace() || c == '=')
                    .next()
                    .unwrap_or("")
                    .to_lowercase();
                if matches!(
                    name.as_str(),
                    "br" | "tr" | "p" | "div" | "li" | "ul" | "ol" | "" | "/"
                ) {
                    out.push('\n');
                }
                rest = &tail[close + 1..];
            }
            None => {
                // A stray '<' is text, not a tag that swallowed the definition.
                out.push_str(tail);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    decode_entities(&out)
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let (decoded, used) = match tail.find(';').filter(|semi| *semi <= 10) {
            Some(semi) => {
                let name = &tail[1..semi];
                let ch = match name {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ => numeric_entity(name),
                };
                match ch {
                    Some(c) => (c, semi + 1),
                    None => ('&', 1),
                }
            }
            None => ('&', 1),
        };
        out.push(decoded);
        rest = &tail[used..];
    }
    out.push_str(rest);
    out
}

fn numeric_entity(name: &str) -> Option<char> {
    let n = name
        .strip_prefix("#x")
        .or_else(|| name.strip_prefix("#X"))
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))?;
    char::from_u32(n)
}

/// One definition line: runs of whitespace collapse to one space.
fn clean_line(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The part of speech a definition opens with, when it opens with one. StarDict stores no pos,
/// so this is the one honest source of one: `n. sloping land`, `verb: to …`.
fn pos_hint(line: &str) -> Option<&'static str> {
    const HINTS: &[(&str, &str)] = &[
        ("n.", "n"),
        ("noun", "n"),
        ("v.", "v"),
        ("verb", "v"),
        ("adj.", "a"),
        ("adjective", "a"),
        ("adv.", "r"),
        ("adverb", "r"),
    ];
    let lower = line.trim_start().to_lowercase();
    for (marker, pos) in HINTS {
        let Some(rest) = lower.strip_prefix(marker) else {
            continue;
        };
        // `n.` / `noun:` / `noun ` / `noun)` — but not `nothing` and not `nouns`.
        let boundary = rest.is_empty()
            || rest.starts_with(':')
            || rest.starts_with(')')
            || marker.ends_with('.')
            || rest.starts_with(char::is_whitespace);
        if boundary {
            return Some(pos);
        }
    }
    None
}

fn check_lang(lang: &str) -> Result<String, String> {
    let lang = lang.trim().to_lowercase();
    let ok = !lang.is_empty()
        && lang.len() <= 12
        && lang
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        return Err(
            "choose a short language code for this dictionary (for example fr, ja or pt-BR)"
                .to_string(),
        );
    }
    Ok(lang)
}

/// A file-name-safe, lowercase form of the bookname: `Webster's 1913` → `websters-1913`.
/// A name with no ASCII letters (a CJK title) keeps a short hash so two imports cannot
/// collide on the same file name.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if matches!(c, '\'' | '\u{2019}') {
            // `Webster's` is one word; an apostrophe must not become a separator.
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let mut out = out.trim_matches('-').to_string();
    if out.is_empty() {
        out = format!("dict-{:08x}", fnv(name));
    }
    out.truncate(48);
    out.trim_end_matches('-').to_string()
}

fn fnv(text: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for b in text.as_bytes() {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "stardict".to_string())
}

/// Stream a gzip (dictzip is gzip with a chunk table) into `out`; `what` names the kind of file
/// in the error the user sees.
fn gunzip(src_path: &Path, out: &Path, what: &str) -> Result<u64, String> {
    let src = File::open(src_path).map_err(|e| format!("open {}: {e}", src_path.display()))?;
    let mut decoder = flate2::read::GzDecoder::new(BufReader::new(src));
    let mut dst =
        BufWriter::new(File::create(out).map_err(|e| format!("create {}: {e}", out.display()))?);
    let bytes = std::io::copy(&mut decoder, &mut dst).map_err(|e| {
        format!(
            "{} is not a readable {what} ({e}); an uncompressed .dict or .idx works too",
            src_path.display()
        )
    })?;
    dst.flush()
        .map_err(|e| format!("write {}: {e}", out.display()))?;
    Ok(bytes)
}

/// `YYYY-MM-DD`, UTC: `meta.built` without a date dependency.
fn today_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    civil_date((secs / 86_400) as i64)
}

/// Days since 1970-01-01 → `YYYY-MM-DD` (Howard Hinnant's civil_from_days).
fn civil_date(days: i64) -> String {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// A path removed on drop unless it was disarmed: a failed import must not leave a temp file
/// (or a decompressed dictionary) behind.
struct TmpPath {
    path: PathBuf,
    armed: bool,
}

impl TmpPath {
    fn new(path: PathBuf) -> TmpPath {
        let _ = fs::remove_file(&path);
        TmpPath { path, armed: true }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TmpPath {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_becomes_plain_lines() {
        assert_eq!(
            strip_markup("<b>bank</b><br>sloping land<br/>a place for money"),
            "bank\nsloping land\na place for money"
        );
        assert_eq!(
            strip_markup("<k>see</k> <c c=\"red\">red</c> <ref id=\"1\">other</ref>"),
            "see red other"
        );
        assert_eq!(
            strip_markup("a &amp; b &lt;c&gt; &#233; &#x41;"),
            "a & b <c> é A"
        );
        assert_eq!(strip_markup("2 < 3 and 4 > 1"), "2 < 3 and 4 > 1");
    }

    #[test]
    fn pos_comes_from_an_obvious_marker_only() {
        assert_eq!(pos_hint("n. sloping land"), Some("n"));
        assert_eq!(pos_hint("Noun: a place"), Some("n"));
        assert_eq!(pos_hint("verb: to put money in"), Some("v"));
        assert_eq!(pos_hint("adj. sloping"), Some("a"));
        assert_eq!(pos_hint("adverb of time"), Some("r"));
        assert_eq!(pos_hint("nothing to see"), None);
        assert_eq!(pos_hint("a bank"), None);
    }

    #[test]
    fn fields_split_with_and_without_a_sequence() {
        let seq = split_fields(b"bank\0money\0", Some("mm")).expect("sequence");
        assert_eq!(seq, vec![('m', b"bank".to_vec()), ('m', b"money".to_vec())]);

        let last_runs_to_the_end = split_fields(b"plain text", Some("m")).expect("last field");
        assert_eq!(last_runs_to_the_end, vec![('m', b"plain text".to_vec())]);

        let typed = split_fields(b"mplain\0t/pl\xc3\xa6n/", None).expect("typed");
        assert_eq!(
            typed,
            vec![('m', b"plain".to_vec()), ('t', b"/pl\xc3\xa6n/".to_vec())]
        );

        let binary = split_fields(b"mtext\0W\0\0\0\x02ok", None).expect("binary");
        assert_eq!(binary[1], ('W', b"ok".to_vec()));
    }

    #[test]
    fn slugs_are_file_safe_and_unique_enough() {
        assert_eq!(slug("Webster's 1913"), "websters-1913");
        assert_eq!(slug("Le  Petit   Robert"), "le-petit-robert");
        assert!(slug("日本語辞典").starts_with("dict-"));
        assert_eq!(slug("日本語辞典"), slug("日本語辞典"));
        assert_ne!(slug("日本語辞典"), slug("한국어사전"));
    }

    #[test]
    fn language_codes_are_short_and_safe() {
        assert_eq!(check_lang(" FR ").expect("fr"), "fr");
        assert_eq!(check_lang("pt-BR").expect("pt-br"), "pt-br");
        assert!(check_lang("").is_err());
        assert!(check_lang("../en").is_err());
        assert!(check_lang("english language").is_err());
    }

    #[test]
    fn dates_are_civil() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(20_727), "2026-10-01");
        assert_eq!(civil_date(-1), "1969-12-31");
    }
}
