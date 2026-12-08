//! System-wide Look Up (PRD §9, S8): the `lookup` hotkey reads the word selected in the
//! foreground app through UI Automation, falls back to reading the clipboard **without touching
//! it**, and opens the popup pre-filled. Nothing here injects input (no Ctrl+C, no `SendInput`):
//! a synthetic keystroke is exactly what froze the app on 2026-11-29.
//!
//! Both probes are cross-process calls to code we do not own, so each runs on its own short-lived
//! STA thread and the caller waits with a hard deadline — the `shell::on_menu_thread` lesson. A
//! target app that is hung costs one parked thread and a clipboard fallback, never the UI.

use std::sync::mpsc;
use std::time::Duration;

use serde::Serialize;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId,
};

use crate::shell;

/// How long the selection probe may take before we stop waiting. UIA's own provider timeout is
/// about two seconds, so this only cuts shorts hangs it already bounds.
const UIA_DEADLINE: Duration = Duration::from_millis(1500);
/// The clipboard can be held open by another process; `open_clipboard` retries for ~200 ms.
const CLIPBOARD_DEADLINE: Duration = Duration::from_millis(700);
/// A search box is not a document: a long selection is cut to this many characters.
const MAX_CHARS: usize = 120;
/// Quotation marks a selection arrives wrapped in ("“bank”", "'bank'", «bank»).
const EDGE_QUOTES: [char; 8] = ['"', '\'', '‘', '’', '“', '”', '«', '»'];

/// Where the looked-up word came from, shown as a chip on the definition card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Selection,
    Clipboard,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Selection => "selection",
            Origin::Clipboard => "clipboard",
        }
    }
}

/// One successful probe: the cleaned query and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub text: String,
    pub origin: Origin,
}

/// Collapse whitespace, strip the quotes a selection is dragged in with, and cap the length.
/// `None` means there is nothing worth searching for.
pub fn clean(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len().min(MAX_CHARS * 4));
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() || ch.is_control() {
            if space || out.is_empty() {
                continue;
            }
            out.push(' ');
            space = true;
        } else {
            out.push(ch);
            space = false;
        }
    }
    let mut out = out.trim().trim_matches(is_edge_quote).trim().to_string();
    if out.chars().count() > MAX_CHARS {
        out = out.chars().take(MAX_CHARS).collect();
        out = out
            .trim_end()
            .trim_matches(is_edge_quote)
            .trim()
            .to_string();
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn is_edge_quote(c: char) -> bool {
    c == ' ' || EDGE_QUOTES.contains(&c)
}

/// The focused element's text selection, via UI Automation. Must run on an STA thread with COM
/// initialised (the caller does both). `Ok(None)` = the control has no text pattern or an empty
/// selection; `Err` = UIA itself failed (cross-integrity target, no desktop, …).
fn uia_selection() -> Result<Option<String>, String> {
    // SAFETY: COM is STA-initialised by the caller; every interface is released on drop.
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| e.to_string())?;
        let element = uia.GetFocusedElement().map_err(|e| e.to_string())?;
        let text: IUIAutomationTextPattern = element
            .GetCurrentPatternAs(UIA_TextPatternId)
            .map_err(|e| format!("the focused control has no text pattern ({e})"))?;
        let ranges = text.GetSelection().map_err(|e| e.to_string())?;
        let count = ranges.Length().map_err(|e| e.to_string())?;
        if count <= 0 {
            return Ok(None);
        }
        // maxLength is in characters; +1 so a cap-sized selection is recognised, not fetched whole.
        let mut out = String::new();
        for i in 0..count.min(8) {
            let range = ranges.GetElement(i).map_err(|e| e.to_string())?;
            let part = range
                .GetText((MAX_CHARS + 1) as i32)
                .map_err(|e| e.to_string())?;
            out.push_str(&part.to_string());
            if out.chars().count() > MAX_CHARS {
                break;
            }
        }
        Ok(Some(out))
    }
}

/// Run `f` on its own thread and wait at most `deadline`. `None` = timed out, panicked, or the
/// thread could not start; every case is logged because it changes what the user sees next.
fn on_worker<T: Send + 'static>(
    name: &str,
    deadline: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    if let Err(e) = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let _ = tx.send(f());
        })
    {
        eprintln!("winseek: look-up could not start {name} ({e}); trying the next source");
        return None;
    }
    match rx.recv_timeout(deadline) {
        Ok(v) => Some(v),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            eprintln!(
                "winseek: look-up: {name} did not answer within {} ms; trying the next source",
                deadline.as_millis()
            );
            None
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            eprintln!("winseek: look-up: {name} ended without an answer; trying the next source");
            None
        }
    }
}

/// Selection first, clipboard second, each under its own deadline. The two sources are injected
/// so the deadline and fallback rules can be tested without a desktop.
fn probe_with<U, C>(
    uia: U,
    clipboard: C,
    uia_deadline: Duration,
    clipboard_deadline: Duration,
) -> Option<Probe>
where
    U: FnOnce() -> Result<Option<String>, String> + Send + 'static,
    C: FnOnce() -> Option<String> + Send + 'static,
{
    match on_worker("lookup-uia", uia_deadline, uia) {
        Some(Ok(Some(raw))) => {
            if let Some(text) = clean(&raw) {
                eprintln!(
                    "winseek: look-up read {} character(s) from the focused selection",
                    text.chars().count()
                );
                return Some(Probe {
                    text,
                    origin: Origin::Selection,
                });
            }
            eprintln!("winseek: look-up: the selection is blank; reading the clipboard");
        }
        Some(Ok(None)) => {
            eprintln!(
                "winseek: look-up: the focused control has nothing selected; reading the clipboard"
            )
        }
        Some(Err(e)) => {
            eprintln!("winseek: look-up: no selection available ({e}); reading the clipboard")
        }
        None => {}
    }
    let raw = on_worker("lookup-clipboard", clipboard_deadline, clipboard)?;
    match raw.and_then(|t| clean(&t)) {
        Some(text) => {
            eprintln!(
                "winseek: look-up read {} character(s) from the clipboard",
                text.chars().count()
            );
            Some(Probe {
                text,
                origin: Origin::Clipboard,
            })
        }
        None => {
            eprintln!("winseek: look-up found no selection and no clipboard text");
            None
        }
    }
}

/// The real probe: UIA on an STA thread, then the clipboard read-only (no owner window, no
/// `EmptyClipboard` — a read never assigns ownership).
pub fn probe() -> Option<Probe> {
    probe_with(
        || {
            let _com = shell::ComGuard::init();
            uia_selection()
        },
        shell::clipboard_text_any_thread,
        UIA_DEADLINE,
        CLIPBOARD_DEADLINE,
    )
}

/// The `lookup` hotkey: probe first (the popup must not take focus before UIA reads it), then show
/// the popup and pre-fill it. Both happen off the hotkey thread, so its queue never waits on
/// another app.
pub fn show_with_lookup(app: &tauri::AppHandle) {
    use std::time::Instant;
    use tauri::Emitter;
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("lookup".into())
        .spawn(move || {
            let started = Instant::now();
            let probe = probe();
            eprintln!(
                "winseek: look-up probe took {} ms",
                started.elapsed().as_millis()
            );
            // The probe runs BEFORE the popup is shown: our own window taking focus would make
            // UI Automation report the search box instead of the app the user selected in.
            crate::popup::show(&handle);
            match probe {
                Some(p) => {
                    eprintln!(
                        "winseek: look-up opened from the {} ({} characters)",
                        p.origin.as_str(),
                        p.text.chars().count()
                    );
                    let _ = handle.emit_to(
                        crate::popup::LABEL,
                        "set-query",
                        serde_json::json!({ "query": p.text, "origin": p.origin }),
                    );
                }
                None => {
                    let _ = handle.emit_to(crate::popup::LABEL, "lookup-empty", ());
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("winseek: look-up could not start its worker ({e})");
        crate::popup::show(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn clean_collapses_whitespace_and_strips_edge_quotes() {
        assert_eq!(clean("  bank \r\n"), Some("bank".into()));
        assert_eq!(clean("“bank”"), Some("bank".into()));
        assert_eq!(clean("'bank'"), Some("bank".into()));
        assert_eq!(clean("ice   cream"), Some("ice cream".into()));
        assert_eq!(clean("don't"), Some("don't".into()));
        assert_eq!(clean(" \t\r\n "), None);
        assert_eq!(clean(""), None);
    }

    #[test]
    fn clean_caps_a_long_selection_on_a_character_boundary() {
        let long = "日".repeat(MAX_CHARS + 50);
        let got = clean(&long).expect("a capped word");
        assert_eq!(got.chars().count(), MAX_CHARS);
        assert!(got.chars().all(|c| c == '日'));
    }

    #[test]
    fn selection_wins_over_the_clipboard() {
        let clip = Arc::new(AtomicBool::new(false));
        let c = clip.clone();
        let got = probe_with(
            || Ok(Some("  bank  ".into())),
            move || {
                c.store(true, Ordering::SeqCst);
                Some("house".into())
            },
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        assert_eq!(
            got,
            Some(Probe {
                text: "bank".into(),
                origin: Origin::Selection
            })
        );
        assert!(
            !clip.load(Ordering::SeqCst),
            "the clipboard is not read when a selection exists"
        );
    }

    #[test]
    fn an_empty_or_unsupported_selection_falls_back_to_the_clipboard() {
        for uia in [
            (|| Ok(None)) as fn() -> Result<Option<String>, String>,
            || Err("no text pattern".to_string()),
            || Ok(Some("   ".to_string())),
        ] {
            let got = probe_with(
                uia,
                || Some("house".into()),
                Duration::from_secs(1),
                Duration::from_secs(1),
            );
            assert_eq!(
                got,
                Some(Probe {
                    text: "house".into(),
                    origin: Origin::Clipboard
                })
            );
        }
    }

    #[test]
    fn a_hung_selection_probe_times_out_and_the_clipboard_answers() {
        let got = probe_with(
            || {
                std::thread::sleep(Duration::from_millis(400));
                Ok(Some("late".into()))
            },
            || Some("house".into()),
            Duration::from_millis(30),
            Duration::from_secs(1),
        );
        assert_eq!(
            got,
            Some(Probe {
                text: "house".into(),
                origin: Origin::Clipboard
            })
        );
    }

    #[test]
    fn nothing_selected_and_nothing_copied_is_none() {
        assert_eq!(
            probe_with(
                || Ok(None),
                || None,
                Duration::from_secs(1),
                Duration::from_secs(1)
            ),
            None
        );
        assert_eq!(
            probe_with(
                || Ok(None),
                || {
                    std::thread::sleep(Duration::from_millis(300));
                    Some("late".into())
                },
                Duration::from_secs(1),
                Duration::from_millis(20),
            ),
            None
        );
    }

    #[test]
    fn origin_is_the_tag_the_card_shows() {
        assert_eq!(
            serde_json::to_string(&Origin::Selection).unwrap(),
            "\"selection\""
        );
        assert_eq!(
            serde_json::to_string(&Origin::Clipboard).unwrap(),
            "\"clipboard\""
        );
        assert_eq!(Origin::Selection.as_str(), "selection");
        assert_eq!(Origin::Clipboard.as_str(), "clipboard");
    }
}
