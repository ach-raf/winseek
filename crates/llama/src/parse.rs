//! Blocking client for PaddleOCR-VL-1.8 on llama-server's `POST /v1/chat/completions`: one
//! recognition call per layout region, OTSL tables converted to HTML, and the pure output
//! handling: plain text for FTS/embedding, markdown, tables and the stored bbox locator.
//!
//! Bboxes are normalised to 0-1000, not in pixels.

use std::any::Any;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{Error, Result};

/// Version recorded on pages parsed by the two-stage pipeline (layout + per-region recognition).
pub const REGION_PROMPT_VERSION: &str = "paddle-region-v1";
/// Tokens allowed for one recognised region: a text block is a paragraph, a table needs more,
/// a formula is a line or two.
pub const REGION_MAX_TOKENS: [(&str, u32); 3] = [
    ("OCR:", 1024),
    ("Table Recognition:", 4096),
    ("Formula Recognition:", 1024),
];
/// Boxes kept in a stored locator.
pub const MAX_LOCATOR_BOXES: usize = 300;
/// Characters of element text kept per stored box.
const BOX_TEXT_CHARS: usize = 200;
/// Categories that go after the body in plain text (page furniture).
const FURNITURE: [&str; 3] = ["header", "footer", "page_footnote"];

fn parse_err(msg: impl Into<String>) -> Error {
    Error::Parse(msg.into())
}

/// The message of an uncaught panic, for reporting instead of propagating.
fn panic_text(p: &(dyn Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// One layout element. `bbox` is `[x1, y1, x2, y2]` in 0-1000, clamped and ordered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub bbox: Option<[f32; 4]>,
    pub category: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Parsed {
    pub elements: Vec<Element>,
    pub prompt_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Table {
    pub html: String,
    pub tsv: String,
}

/// `choices[0].message.content` of a chat completion.
pub fn response_content(resp: &Value) -> Result<&str> {
    resp.pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .ok_or_else(|| parse_err("response has no choices[0].message.content"))
}

/// The recognition prompt for one PP-DocLayoutV4 class: `None` means the region is kept as a
/// figure and never sent to the recogniser (chart / seal recognition is off, as upstream).
pub fn prompt_for(label: &str) -> Option<&'static str> {
    Some(match label {
        "text" | "vertical_text" | "abstract" | "content" | "reference" | "reference_content"
        | "table_of_contents" | "algorithm" | "aside_text" | "number" | "formula_number"
        | "footnote" | "vision_footnote" | "header" | "footer" | "doc_title"
        | "paragraph_title" | "figure_title" => "OCR:",
        "table" => "Table Recognition:",
        "display_formula" | "inline_formula" => "Formula Recognition:",
        "image" | "chart" | "header_image" | "footer_image" | "seal" => return None,
        _ => return None,
    })
}

/// Our stored category for one PP-DocLayoutV4 class (the 13 categories the prompt used).
pub fn category_for(label: &str) -> &'static str {
    match label {
        "doc_title" | "paragraph_title" => "title",
        "table" => "table",
        "display_formula" | "inline_formula" => "formula",
        "figure_title" => "figure_caption",
        "footnote" | "vision_footnote" => "page_footnote",
        "header" => "header",
        "footer" => "footer",
        "image" | "chart" | "header_image" | "footer_image" | "seal" => "figure",
        _ => "text",
    }
}

/// The recognition token budget for a prompt.
pub fn max_tokens_for(prompt: &str) -> u32 {
    REGION_MAX_TOKENS
        .iter()
        .find(|(p, _)| *p == prompt)
        .map_or(1024, |(_, n)| *n)
}

/// One recognised region before assembly: the layout box in page pixels, its class, its text.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionOutput {
    pub bbox_px: [i64; 4],
    pub label: &'static str,
    pub text: String,
}

/// Request body for one region crop (pure).
pub fn region_request_body(jpeg: &[u8], prompt: &str, max_tokens: u32) -> Value {
    json!({
        "messages": [{"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg))}},
            {"type": "text", "text": prompt}
        ]}],
        "temperature": 0,
        "top_p": 1,
        "max_tokens": max_tokens,
        "chat_template_kwargs": {"enable_thinking": false}
    })
}

/// Strip a whole-output code fence (```` ```html ```` / ```` ``` ````), the prompt echo the model
/// sometimes repeats, and surrounding whitespace.
pub fn clean_region_output(prompt: &str, out: &str) -> String {
    let mut s = out.trim();
    if let Some(rest) = s.strip_prefix("```") {
        s = rest.split_once('\n').map_or("", |(_, body)| body);
    }
    s = s.trim().strip_suffix("```").unwrap_or(s).trim();
    if let Some(rest) = s.strip_prefix(prompt) {
        s = rest.trim();
    }
    s.to_string()
}

fn has_table_html(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    l.contains("<table") || l.contains("<tr")
}

/// The OTSL tags PaddleOCR-VL's table recogniser emits (PaddleX `uilts.py`).
const OTSL_TAGS: [&str; 6] = ["<nl>", "<fcel>", "<ecel>", "<lcel>", "<ucel>", "<xcel>"];

fn is_otsl_tag(s: &str) -> bool {
    OTSL_TAGS.contains(&s)
}

/// Split an OTSL table into tags and text runs, whitespace-only runs dropped (PaddleX
/// `otsl_extract_tokens_and_text`).
fn otsl_parts(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        if let Some(tag) = OTSL_TAGS.iter().find(|t| rest.starts_with(**t)) {
            parts.push((*tag).to_string());
            rest = &rest[tag.len()..];
        } else {
            let next = OTSL_TAGS
                .iter()
                .filter_map(|t| rest.find(t))
                .min()
                .unwrap_or(rest.len());
            let text = &rest[..next];
            if !text.trim().is_empty() {
                parts.push(text.to_string());
            }
            rest = &rest[next..];
        }
    }
    parts
}

/// One table cell: text, spans, and where it starts (0-based).
#[derive(Debug, Clone, PartialEq)]
struct OtslCell {
    text: String,
    row_span: usize,
    col_span: usize,
    row: usize,
    col: usize,
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

/// Convert PaddleOCR-VL's OTSL table markup (`<fcel>cell<fcel>cell<nl>...`) to the HTML table
/// our parser contract stores, including row/col spans — the port of PaddleX's
/// `otsl_extract_tokens_and_text` / `otsl_parse_texts` / `export_to_html`. `None` when the
/// input holds no OTSL cell (not a table).
pub fn otsl_to_html(s: &str) -> Option<String> {
    let parts = otsl_parts(s);
    if !parts.iter().any(|p| p == "<fcel>" || p == "<ecel>") {
        return None;
    }
    // Rows of tokens (PaddleX's split_row_tokens), padded to the widest row.
    let mut rows: Vec<Vec<&str>> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for p in &parts {
        if !is_otsl_tag(p) {
            continue;
        }
        if p == "<nl>" {
            if !cur.is_empty() {
                rows.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(p.as_str());
        }
    }
    if !cur.is_empty() {
        rows.push(cur);
    }
    if rows.is_empty() {
        return None;
    }
    let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
    for row in &mut rows {
        while row.len() < ncols {
            row.push("<ecel>");
        }
    }
    let count_right = |r: usize, c: usize, which: &[&str]| -> usize {
        let mut n = 0;
        let mut j = c;
        while j < rows[r].len() && which.contains(&rows[r][j]) {
            n += 1;
            j += 1;
        }
        n
    };
    let count_down = |r: usize, c: usize, which: &[&str]| -> usize {
        let mut n = 0;
        let mut i = r;
        while i < rows.len() && c < rows[i].len() && which.contains(&rows[i][c]) {
            n += 1;
            i += 1;
        }
        n
    };
    // Walk the token/text stream: a cell token consumes its following text run (if any).
    let mut cells: Vec<OtslCell> = Vec::new();
    let (mut r_idx, mut c_idx) = (0usize, 0usize);
    let mut i = 0usize;
    while i < parts.len() {
        let p = parts[i].as_str();
        if p == "<fcel>" || p == "<ecel>" {
            let cell_text = if p == "<fcel>" && i + 1 < parts.len() && !is_otsl_tag(&parts[i + 1]) {
                parts[i + 1].trim().to_string()
            } else {
                String::new()
            };
            let mut col_span = 1;
            if c_idx + 1 < rows[r_idx].len()
                && matches!(rows[r_idx][c_idx + 1], "<lcel>" | "<xcel>")
            {
                col_span += count_right(r_idx, c_idx + 1, &["<lcel>", "<xcel>"]);
            }
            let mut row_span = 1;
            if r_idx + 1 < rows.len()
                && c_idx < rows[r_idx + 1].len()
                && matches!(rows[r_idx + 1][c_idx], "<ucel>" | "<xcel>")
            {
                row_span += count_down(r_idx + 1, c_idx, &["<ucel>", "<xcel>"]);
            }
            cells.push(OtslCell {
                text: cell_text,
                row_span,
                col_span,
                row: r_idx,
                col: c_idx,
            });
        }
        if p == "<nl>" {
            r_idx += 1;
            c_idx = 0;
        } else if is_otsl_tag(p) {
            c_idx += 1;
        }
        i += 1;
    }
    if cells.is_empty() {
        return None;
    }
    // Grid export: only the cell that starts at a position emits it.
    let mut out = String::from("<table>");
    for r in 0..rows.len() {
        out.push_str("<tr>");
        for c in 0..ncols {
            let Some(cell) = cells.iter().find(|x| x.row == r && x.col == c) else {
                continue;
            };
            out.push_str("<td");
            if cell.row_span > 1 {
                out.push_str(&format!(" rowspan=\"{}\"", cell.row_span));
            }
            if cell.col_span > 1 {
                out.push_str(&format!(" colspan=\"{}\"", cell.col_span));
            }
            out.push('>');
            out.push_str(&html_escape(cell.text.trim()));
            out.push_str("</td>");
        }
        out.push_str("</tr>");
    }
    out.push_str("</table>");
    Some(out)
}

/// Assemble recognised regions (already in reading order) into the stored contract. Boxes become
/// 0-1000 of the page. A table prompt that came back without table HTML is stored as `text`
/// (a recogniser failure, not a table), and is logged.
pub fn assemble(
    regions: &[RegionOutput],
    page_w: u32,
    page_h: u32,
    prompt_version: &str,
) -> Parsed {
    let norm = |v: i64, span: u32| -> f32 {
        if span == 0 {
            return 0.0;
        }
        ((v as f64 / span as f64) * 1000.0).clamp(0.0, 1000.0) as f32
    };
    let mut elements = Vec::with_capacity(regions.len());
    for r in regions {
        let mut category = category_for(r.label).to_string();
        let mut text = r.text.trim().to_string();
        if category == "table" {
            if !has_table_html(&text) {
                // The recogniser speaks OTSL, not HTML: convert it, and keep the table only when
                // the conversion yields real table HTML.
                if let Some(html) = otsl_to_html(&text) {
                    text = html;
                }
            }
            if !has_table_html(&text) {
                eprintln!(
                    "winseek: parser: table region {:?} came back without a usable table; stored as text",
                    r.bbox_px
                );
                category = "text".into();
            }
        }
        if category == "figure" {
            text.clear(); // figures carry no text, as before
        }
        let [x1, y1, x2, y2] = r.bbox_px;
        let (x1, x2) = (x1.min(x2), x1.max(x2));
        let (y1, y2) = (y1.min(y2), y1.max(y2));
        elements.push(Element {
            bbox: Some([
                norm(x1, page_w),
                norm(y1, page_h),
                norm(x2, page_w),
                norm(y2, page_h),
            ]),
            category,
            text,
        });
    }
    Parsed {
        elements,
        prompt_version: prompt_version.to_string(),
    }
}

pub struct ParseClient {
    base_url: String,
    api_key: String,
    agent: ureq::Agent,
}

impl ParseClient {
    pub fn new(base_url: &str, api_key: &str) -> ParseClient {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_per_read(Some(Duration::from_secs(300)))
            .build()
            .into();
        ParseClient {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
            agent,
        }
    }

    /// Run one region prompt over one crop.
    pub fn recognize_region(&self, jpeg: &[u8], prompt: &str, max_tokens: u32) -> Result<String> {
        let mut resp = self
            .agent
            .post(&format!("{}/v1/chat/completions", self.base_url))
            .header("Authorization", &format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .send(region_request_body(jpeg, prompt, max_tokens).to_string())
            .map_err(|e| Error::Http(e.to_string()))?;
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| Error::Http(e.to_string()))?;
        let v: Value =
            serde_json::from_str(&text).map_err(|e| parse_err(format!("bad json: {e}")))?;
        Ok(clean_region_output(prompt, response_content(&v)?))
    }

    /// Recognise several crops at once across `slots` workers (the server's `-np` slots), keeping
    /// the result order. A failed or panicking crop is that crop's error; the rest still return.
    pub fn recognize_regions(&self, jobs: &[(&[u8], &str)], slots: usize) -> Vec<Result<String>> {
        let workers = jobs.len().min(slots.max(1));
        let next = AtomicUsize::new(0);
        let results: Mutex<Vec<Option<Result<String>>>> =
            Mutex::new((0..jobs.len()).map(|_| None).collect());
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= jobs.len() {
                        break;
                    }
                    let (jpeg, prompt) = jobs[i];
                    let r = match catch_unwind(AssertUnwindSafe(|| {
                        self.recognize_region(jpeg, prompt, max_tokens_for(prompt))
                    })) {
                        Ok(r) => r,
                        Err(p) => Err(parse_err(format!(
                            "region {} call panicked: {}",
                            i + 1,
                            panic_text(&p)
                        ))),
                    };
                    results.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
                });
            }
        });
        results
            .into_inner()
            .unwrap_or_else(|e| e.into_inner())
            .into_iter()
            .map(|slot| slot.unwrap_or_else(|| Err(parse_err("region was never picked up"))))
            .collect()
    }
}

/// Decode the handful of entities the parser emits; unknown ones stay verbatim.
fn decode_entities(s: &str) -> String {
    const TABLE: [(&str, &str); 6] = [
        ("&amp;", "&"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&nbsp;", " "),
    ];
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        match TABLE.iter().find(|(e, _)| rest.starts_with(e)) {
            Some((e, r)) => {
                out.push_str(r);
                rest = &rest[e.len()..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Rows of cell texts from table HTML (tags stripped, entities decoded, whitespace collapsed).
pub fn table_rows(html: &str) -> Vec<Vec<String>> {
    fn close_cell(cell: &mut Option<String>, row: &mut Vec<String>) {
        if let Some(c) = cell.take() {
            row.push(decode_entities(
                &c.split_whitespace().collect::<Vec<_>>().join(" "),
            ));
        }
    }
    let (mut rows, mut row, mut cell): (Vec<Vec<String>>, Vec<String>, Option<String>) =
        (Vec::new(), Vec::new(), None);
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        if let Some(c) = cell.as_mut() {
            c.push_str(&rest[..lt]);
        }
        let Some(gt) = rest[lt..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[lt + 1..lt + gt].trim().to_ascii_lowercase();
        rest = &rest[lt + gt + 1..];
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        let closing = tag.starts_with('/');
        match (name.as_str(), closing) {
            ("td" | "th", false) => {
                close_cell(&mut cell, &mut row);
                cell = Some(String::new());
            }
            ("td" | "th", true) => close_cell(&mut cell, &mut row),
            ("tr", _) => {
                close_cell(&mut cell, &mut row);
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
            }
            ("br", _) => {
                if let Some(c) = cell.as_mut() {
                    c.push(' ');
                }
            }
            _ => {}
        }
    }
    if let Some(c) = cell.as_mut() {
        c.push_str(rest);
    }
    close_cell(&mut cell, &mut row);
    if !row.is_empty() {
        rows.push(row);
    }
    rows
}

fn tsv_of(rows: &[Vec<String>]) -> String {
    rows.iter()
        .map(|r| r.join("\t"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// GitHub pipe table (first row is the header). `None` when there are no rows.
fn pipe_table(rows: &[Vec<String>]) -> Option<String> {
    let cols = rows.iter().map(Vec::len).max().filter(|c| *c > 0)?;
    let line = |r: &Vec<String>| {
        let cells: Vec<String> = (0..cols)
            .map(|i| r.get(i).map_or(String::new(), |c| c.replace('|', "\\|")))
            .collect();
        format!("| {} |", cells.join(" | "))
    };
    let mut out = vec![line(&rows[0]), format!("|{}", " --- |".repeat(cols))];
    out.extend(rows[1..].iter().map(line));
    Some(out.join("\n"))
}

fn has_spans(html: &str) -> bool {
    let h = html.to_ascii_lowercase();
    h.contains("rowspan") || h.contains("colspan")
}

impl Parsed {
    /// Reading-order text for FTS / embedding: tables as TSV rows, figures skipped,
    /// header / footer / page footnote last.
    pub fn plain_text(&self) -> String {
        let piece = |e: &Element| -> String {
            match e.category.as_str() {
                "figure" => String::new(),
                "table" => tsv_of(&table_rows(&e.text)),
                _ => e.text.trim().to_string(),
            }
        };
        let furniture = |e: &&Element| FURNITURE.contains(&e.category.as_str());
        let body = self.elements.iter().filter(|e| !furniture(e));
        let tail = self.elements.iter().filter(furniture);
        body.chain(tail)
            .map(piece)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Elements joined by blank lines; tables as pipe tables (raw HTML when they use spans).
    pub fn markdown(&self) -> String {
        let piece = |e: &Element| -> String {
            match e.category.as_str() {
                "figure" => String::new(),
                "table" if has_spans(&e.text) => e.text.trim().to_string(),
                "table" => {
                    pipe_table(&table_rows(&e.text)).unwrap_or_else(|| e.text.trim().to_string())
                }
                _ => e.text.trim().to_string(),
            }
        };
        self.elements
            .iter()
            .map(piece)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub fn tables(&self) -> Vec<Table> {
        self.elements
            .iter()
            .filter(|e| e.category == "table")
            .map(|e| Table {
                html: e.text.clone(),
                tsv: tsv_of(&table_rows(&e.text)),
            })
            .collect()
    }

    /// The stored parser locator (see the spec): `{"page":N?,"parser":{"v","boxes":[{b,c,t}]}}`.
    /// Only elements with a bbox are kept (at most [`MAX_LOCATOR_BOXES`]).
    pub fn locator_json(&self, page: Option<u32>) -> String {
        let boxes: Vec<Value> = self
            .elements
            .iter()
            .filter_map(|e| {
                let b = e.bbox?;
                let t: String = e.text.chars().take(BOX_TEXT_CHARS).collect();
                Some(json!({"b": b, "c": e.category, "t": t}))
            })
            .take(MAX_LOCATOR_BOXES)
            .collect();
        let mut v = json!({"parser": {"v": self.prompt_version, "boxes": boxes}});
        if let Some(p) = page {
            v["page"] = json!(p);
        }
        v.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The five-element fixture the text/markdown/locator tests share.
    fn arr_elements() -> Vec<Element> {
        vec![
            Element {
                bbox: Some([100.0, 50.0, 900.0, 120.0]),
                category: "title".into(),
                text: "# Quarterly Invoice 4471".into(),
            },
            Element {
                bbox: Some([100.0, 200.0, 900.0, 400.0]),
                category: "table".into(),
                text: "<table><tr><th>Item</th><th>Qty</th></tr><tr><td>R&amp;D card</td><td>1</td></tr></table>".into(),
            },
            Element {
                bbox: Some([100.0, 950.0, 300.0, 990.0]),
                category: "footer".into(),
                text: "Page 1 of 1".into(),
            },
            Element {
                bbox: Some([100.0, 130.0, 900.0, 180.0]),
                category: "text".into(),
                text: "Billed by Winseek.".into(),
            },
            Element {
                bbox: Some([10.0, 10.0, 20.0, 20.0]),
                category: "figure".into(),
                text: String::new(),
            },
        ]
    }

    #[test]
    fn every_layout_label_has_a_prompt_and_category() {
        const LABELS: [&str; 25] = [
            "abstract",
            "algorithm",
            "aside_text",
            "chart",
            "content",
            "display_formula",
            "doc_title",
            "figure_title",
            "footer",
            "footer_image",
            "footnote",
            "formula_number",
            "header",
            "header_image",
            "image",
            "inline_formula",
            "number",
            "paragraph_title",
            "reference",
            "reference_content",
            "seal",
            "table",
            "text",
            "vertical_text",
            "vision_footnote",
        ];
        let figures = ["image", "chart", "header_image", "footer_image", "seal"];
        for label in LABELS {
            let cat = category_for(label);
            assert!(
                [
                    "title",
                    "text",
                    "figure",
                    "table",
                    "formula",
                    "figure_caption",
                    "page_footnote",
                    "header",
                    "footer"
                ]
                .contains(&cat),
                "{label} -> {cat}"
            );
            match prompt_for(label) {
                None => assert!(figures.contains(&label), "{label} has no call"),
                Some(p) => {
                    assert!(
                        REGION_MAX_TOKENS.iter().any(|(q, _)| *q == p),
                        "{label} -> {p}"
                    );
                    assert!(max_tokens_for(p) >= 1024);
                }
            }
        }
        assert_eq!(prompt_for("no_such_label"), None);
        assert_eq!(category_for("no_such_label"), "text");
        assert_eq!(category_for("table"), "table");
        assert_eq!(category_for("image"), "figure");
    }

    #[test]
    fn region_output_is_cleaned() {
        assert_eq!(clean_region_output("OCR:", "  hello\n"), "hello");
        assert_eq!(clean_region_output("OCR:", "OCR: hello"), "hello");
        assert_eq!(
            clean_region_output(
                "Table Recognition:",
                "```html\n<table><tr><td>a</td></tr></table>\n```"
            ),
            "<table><tr><td>a</td></tr></table>"
        );
        assert_eq!(clean_region_output("OCR:", "```\nplain\n```"), "plain");
        assert_eq!(clean_region_output("Formula Recognition:", "x^2"), "x^2");
    }

    #[test]
    fn assemble_normalises_boxes_and_guards_tables() {
        let regions = vec![
            RegionOutput {
                bbox_px: [100, 200, 500, 600],
                label: "text",
                text: " hello ".into(),
            },
            RegionOutput {
                bbox_px: [0, 0, 1000, 2000],
                label: "table",
                text: "<table><tr><td>a</td></tr></table>".into(),
            },
            RegionOutput {
                bbox_px: [600, 100, 500, 50], // reversed: normalised to x1<=x2, y1<=y2
                label: "table",
                text: "not a table".into(),
            },
            RegionOutput {
                bbox_px: [10, 10, 20, 20],
                label: "image",
                text: "ignored".into(),
            },
        ];
        let p = assemble(&regions, 1000, 2000, "paddle-region-v1");
        assert_eq!(p.prompt_version, "paddle-region-v1");
        assert_eq!(p.elements.len(), 4);
        assert_eq!(p.elements[0].text, "hello");
        assert_eq!(p.elements[0].bbox, Some([100.0, 100.0, 500.0, 300.0]));
        assert_eq!(p.elements[1].category, "table");
        // [600,100,500,50] -> x 500..600, y 50..100 -> 500..600 / 25..50
        assert_eq!(p.elements[2].category, "text");
        assert_eq!(p.elements[2].bbox, Some([500.0, 25.0, 600.0, 50.0]));
        assert_eq!(p.elements[3].category, "figure");
        assert_eq!(p.elements[3].text, "");
        // a zero-size page never panics or divides by zero
        let p = assemble(&regions[..1], 0, 0, "v");
        assert_eq!(p.elements[0].bbox, Some([0.0; 4]));
    }

    #[test]
    fn region_request_body_shape() {
        let b = region_request_body(&[0xff, 0xd8, 0xff], "OCR:", 1024);
        assert_eq!(
            b["messages"][0]["content"][0]["image_url"]["url"],
            "data:image/jpeg;base64,/9j/"
        );
        assert_eq!(b["messages"][0]["content"][1]["text"], "OCR:");
        assert_eq!(
            (b["temperature"].clone(), b["max_tokens"].clone()),
            (json!(0), json!(1024))
        );
        assert_eq!(b["chat_template_kwargs"], json!({"enable_thinking": false}));
    }

    #[test]
    fn region_batch_survives_a_dead_server() {
        let c = ParseClient::new("http://127.0.0.1:1", "k");
        let jobs: Vec<(&[u8], &str)> = (0..5).map(|_| (&b"x"[..], "OCR:")).collect();
        let out = c.recognize_regions(&jobs, 2);
        assert_eq!(out.len(), 5);
        assert!(out.iter().all(|r| r.is_err()));
    }

    #[test]
    fn otsl_tables_become_html_with_spans() {
        assert_eq!(
            otsl_to_html("<fcel>a<fcel>b<nl><fcel>c<fcel>d<nl>").unwrap(),
            "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>"
        );
        // horizontal merge: the row above spans two columns
        assert_eq!(
            otsl_to_html("<fcel>head<lcel><nl><fcel>x<fcel>y<nl>").unwrap(),
            "<table><tr><td colspan=\"2\">head</td></tr><tr><td>x</td><td>y</td></tr></table>"
        );
        // vertical merge
        assert_eq!(
            otsl_to_html("<fcel>a<fcel>b<nl><ucel><fcel>c<nl>").unwrap(),
            "<table><tr><td rowspan=\"2\">a</td><td>b</td></tr><tr><td>c</td></tr></table>"
        );
        // cross merge
        assert_eq!(
            otsl_to_html("<fcel>a<xcel><nl><xcel><xcel><nl>").unwrap(),
            "<table><tr><td rowspan=\"2\" colspan=\"2\">a</td></tr><tr></tr></table>"
        );
        // empty cells and escaping
        assert_eq!(
            otsl_to_html("<fcel>a &amp; b<ecel><nl>").unwrap(),
            "<table><tr><td>a &amp;amp; b</td><td></td></tr></table>"
        );
        assert_eq!(otsl_to_html("plain text, no table"), None);
        assert_eq!(otsl_to_html(""), None);
    }

    #[test]
    fn assemble_converts_otsl_tables() {
        let regions = vec![RegionOutput {
            bbox_px: [0, 0, 100, 100],
            label: "table",
            text: "<fcel>dim<fcel>value<nl><fcel>768<fcel>64<nl>".into(),
        }];
        let p = assemble(&regions, 100, 100, "v");
        assert_eq!(p.elements[0].category, "table");
        assert!(p.elements[0].text.starts_with("<table><tr><td>dim</td>"));
        assert!(p.plain_text().contains("dim\tvalue"));
    }

    #[test]
    fn plain_text_order_and_tables() {
        let p = Parsed {
            elements: arr_elements(),
            prompt_version: REGION_PROMPT_VERSION.into(),
        };
        assert_eq!(
            p.plain_text(),
            "# Quarterly Invoice 4471\n\nItem\tQty\nR&D card\t1\n\nBilled by Winseek.\n\nPage 1 of 1"
        );
    }

    #[test]
    fn markdown_pipe_tables_and_span_fallback() {
        let p = Parsed {
            elements: arr_elements(),
            prompt_version: "v".into(),
        };
        assert_eq!(
            p.markdown(),
            "# Quarterly Invoice 4471\n\n| Item | Qty |\n| --- | --- |\n| R&D card | 1 |\n\nPage 1 of 1\n\nBilled by Winseek."
        );
        let span =
            "<table><tr><td colspan=\"2\">Head</td></tr><tr><td>a</td><td>b</td></tr></table>";
        let p = Parsed {
            elements: vec![Element {
                bbox: None,
                category: "table".into(),
                text: span.into(),
            }],
            prompt_version: "v".into(),
        };
        assert_eq!(p.markdown(), span);
        // pipes in cells are escaped, short rows padded
        let t = table_rows("<tr><td>a|b</td><td>c</td></tr><tr><td>d</td></tr>");
        assert_eq!(
            pipe_table(&t).unwrap(),
            "| a\\|b | c |\n| --- | --- |\n| d |  |"
        );
    }

    #[test]
    fn tables_and_entities() {
        let html = "<table>\n<tr><td> a &lt;b&gt;\n x </td><td>&quot;q&quot; &#39;s&#39;&nbsp;z</td></tr><tr><td>1<br>2</td><td>&unknown; &amp;amp;</td></tr></table>";
        let p = Parsed {
            elements: vec![Element {
                bbox: None,
                category: "table".into(),
                text: html.into(),
            }],
            prompt_version: "v".into(),
        };
        let t = p.tables();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].html, html);
        assert_eq!(t[0].tsv, "a <b> x\t\"q\" 's' z\n1 2\t&unknown; &amp;");
        assert!(table_rows("not a table").is_empty());
    }

    #[test]
    fn locator_shape_and_caps() {
        let p = Parsed {
            elements: arr_elements(),
            prompt_version: REGION_PROMPT_VERSION.into(),
        };
        let v: Value = serde_json::from_str(&p.locator_json(Some(3))).unwrap();
        assert_eq!(v["page"], 3);
        assert_eq!(v["parser"]["v"], "paddle-region-v1");
        assert_eq!(v["parser"]["boxes"].as_array().unwrap().len(), 5);
        assert_eq!(v["parser"]["boxes"][0]["c"], "title");
        assert_eq!(
            v["parser"]["boxes"][0]["b"],
            json!([100.0, 50.0, 900.0, 120.0])
        );
        assert!(serde_json::from_str::<Value>(&p.locator_json(None))
            .unwrap()
            .get("page")
            .is_none());
        let many = Parsed {
            elements: (0..400)
                .map(|i| Element {
                    bbox: Some([0.0; 4]),
                    category: "text".into(),
                    text: format!("{i}{}", "x".repeat(500)),
                })
                .collect(),
            prompt_version: "v".into(),
        };
        let v: Value = serde_json::from_str(&many.locator_json(None)).unwrap();
        assert_eq!(
            v["parser"]["boxes"].as_array().unwrap().len(),
            MAX_LOCATOR_BOXES
        );
        assert_eq!(
            v["parser"]["boxes"][0]["t"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            200
        );
    }
}
