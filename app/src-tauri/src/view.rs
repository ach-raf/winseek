//! View mode of the popup window and the saved window configuration (`ui.json`).
//!
//! Three modes: `compact` (the 780x560 Spotlight popup), `full` (the 1280x800 full-window
//! layout) and `fullscreen` (true borderless full screen on the current monitor). F11 cycles
//! them; the saved default lives in `%LOCALAPPDATA%\winseek\ui.json`
//! (`{ "default_view": "compact" | "full" | "fullscreen", "behavior": {...}, "bounds": {...} }`).
//!
//! # OS-driven resizing (Win+Arrow while the window is a popup)
//!
//! The popup window has the resize / maximize styles Windows needs, so Win+Up, Win+Left/Right,
//! edge drags and drag-to-edge snapping all move it like a normal window. When the OS resizes
//! the window away from the compact box, `sync_os_layout` switches the app to the full layout
//! (Win+Up / maximize / snap / larger resize) and emits `view-changed`, so the UI is never a
//! stretched compact popup. Win+Down / restoring back to the compact size returns the compact
//! layout. Programmatic resizes (`apply`, bound restore) are ignored via the time guard.
//!
//! In the `Normal` behavior with `remember_bounds`, the window's last position/size/maximized
//! state is saved to `ui.json` (debounced after OS `Resized`/`Moved` events) and restored on show.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, LogicalSize, PhysicalPosition, PhysicalSize, WebviewWindow};

use crate::behavior::Behavior;
use crate::{popup, tier1};

pub const COMPACT_W: f64 = 780.0;
pub const COMPACT_H: f64 = 560.0;
pub const FULL_W: f64 = 1280.0;
pub const FULL_H: f64 = 800.0;

const MODE_COMPACT: u8 = 0;
const MODE_FULL: u8 = 1;
const MODE_FULLSCREEN: u8 = 2;

/// What is on screen right now.
static CURRENT: AtomicU8 = AtomicU8::new(MODE_COMPACT);
/// True while the current `Full` layout came from the OS maximizing / snapping / resizing the
/// popup (not from F11 or an `Open as` choice): restoring the window to the compact size then
/// returns to the compact layout.
static AUTO_FULL: AtomicBool = AtomicBool::new(false);
/// When the last programmatic resize/placement happened, so its `Resized` events are not
/// mistaken for the user/OS doing Win+Arrow.
static PROGRAMMATIC_AT_MS: AtomicU64 = AtomicU64::new(0);
/// Debounce sequence for OS `Resized`/`Moved` events.
static EVENT_SEQ: AtomicU64 = AtomicU64::new(0);
/// Serialises read-modify-write updates of `ui.json` (behavior changes, saved bounds).
static CFG_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Compact,
    Full,
    Fullscreen,
}

/// Last windowed rectangle (physical pixels) remembered in the Normal behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    #[serde(default)]
    pub maximized: bool,
    /// The last layout shown in this rectangle: full layout vs compact popup, so a reopened
    /// normal window keeps the layout the user left it in.
    #[serde(default)]
    pub full_layout: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UiCfg {
    #[serde(default)]
    pub default_view: Mode,
    #[serde(default)]
    pub behavior: Behavior,
    #[serde(default)]
    pub bounds: Option<Bounds>,
}

/// The state the UI needs: the saved default and what the window currently is.
#[derive(Debug, Clone, Serialize)]
pub struct ViewState {
    pub default_view: Mode,
    pub current: Mode,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn path(root: &std::path::Path) -> std::path::PathBuf {
    root.join("ui.json")
}

/// Missing or corrupt file -> defaults (compact popup + Popup behavior): a broken file must not
/// change how the window opens.
pub fn load_from(root: &std::path::Path) -> UiCfg {
    match std::fs::read(path(root)) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            eprintln!("winseek: ui.json is not valid ({e}); using the default window settings");
            UiCfg::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => UiCfg::default(),
        Err(e) => {
            eprintln!("winseek: ui.json unreadable ({e}); using the default window settings");
            UiCfg::default()
        }
    }
}

pub fn save_to(root: &std::path::Path, c: &UiCfg) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let json = serde_json::to_vec_pretty(c).map_err(|e| e.to_string())?;
    std::fs::write(path(root), json).map_err(|e| e.to_string())
}

pub fn load() -> UiCfg {
    tier1::data_root()
        .map(|r| load_from(&r))
        .unwrap_or_default()
}

/// The behavior settings in effect (re-read per call: blur / close / dismiss handlers need the
/// user's latest choice without a restart).
pub fn current_behavior() -> Behavior {
    load().behavior
}

/// Locked read-modify-write of `ui.json`. Returns the saved config.
pub fn update_cfg(f: impl FnOnce(&mut UiCfg)) -> Result<UiCfg, String> {
    let _g = CFG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = tier1::data_root().ok_or_else(|| "no data dir".to_string())?;
    let mut c = load_from(&root);
    f(&mut c);
    save_to(&root, &c)?;
    Ok(c)
}

fn set_current(m: Mode) {
    CURRENT.store(
        match m {
            Mode::Compact => MODE_COMPACT,
            Mode::Full => MODE_FULL,
            Mode::Fullscreen => MODE_FULLSCREEN,
        },
        Ordering::Relaxed,
    );
}

fn current() -> Mode {
    match CURRENT.load(Ordering::Relaxed) {
        MODE_FULL => Mode::Full,
        MODE_FULLSCREEN => Mode::Fullscreen,
        _ => Mode::Compact,
    }
}

fn mark_programmatic() {
    PROGRAMMATIC_AT_MS.store(now_ms(), Ordering::Relaxed);
}

fn is_programmatic() -> bool {
    now_ms().saturating_sub(PROGRAMMATIC_AT_MS.load(Ordering::Relaxed)) < 400
}

/// The demo scales its prototype down to fit the screen with 48 px margins on each side
/// (`min(1, (avail_w - 96) / W, (avail_h - 96) / H)`); the real window does the same, so the
/// full window always floats with the desktop visible around it instead of covering the screen.
fn fitted_size(w: &WebviewWindow, ww: f64, hh: f64) -> (f64, f64) {
    let Some(mon) = w
        .cursor_position()
        .ok()
        .and_then(|c| w.monitor_from_point(c.x, c.y).ok().flatten())
    else {
        return (ww, hh);
    };
    let scale = mon.scale_factor();
    let area = mon.work_area();
    let avail_w = area.size.width as f64 / scale - 96.0;
    let avail_h = area.size.height as f64 / scale - 96.0;
    let sc = 1.0f64.min(avail_w / ww).min(avail_h / hh).max(0.5);
    ((ww * sc).floor(), (hh * sc).floor())
}

/// The physical size a compact popup would have on the monitor under the cursor.
fn compact_target_physical(w: &WebviewWindow) -> (f64, f64) {
    let (lw, lh) = fitted_size(w, COMPACT_W, COMPACT_H);
    let scale = w.scale_factor().unwrap_or(1.0);
    (lw * scale, lh * scale)
}

/// Does the window's actual outer size match the compact popup box (within a small tolerance)?
fn matches_compact(w: &WebviewWindow) -> bool {
    let Ok(size) = w.outer_size() else {
        return false;
    };
    let (tw, th) = compact_target_physical(w);
    (size.width as f64 - tw).abs() <= 32.0 && (size.height as f64 - th).abs() <= 32.0
}

/// Pure decision for OS-driven window changes: given the current mode and what the OS window
/// actually is, which mode should the UI show (and should it be marked auto-full)?
fn os_layout_step(
    cur: Mode,
    maximized: bool,
    fullscreen: bool,
    near_compact: bool,
    auto_full: bool,
) -> Option<(Mode, bool)> {
    if fullscreen {
        return if cur != Mode::Fullscreen {
            Some((Mode::Fullscreen, false))
        } else {
            None
        };
    }
    if cur == Mode::Fullscreen {
        // Full screen was left outside our own F11 path: follow the restored window.
        return Some((
            if near_compact {
                Mode::Compact
            } else {
                Mode::Full
            },
            false,
        ));
    }
    if maximized {
        // Win+Up / drag-to-top / double-click: the popup fills the screen → give it the full layout.
        return if cur == Mode::Compact {
            Some((Mode::Full, true))
        } else {
            None
        };
    }
    if cur == Mode::Compact && !near_compact {
        // Win+Left/Right snap or an edge drag took the popup off its compact box → full layout.
        return Some((Mode::Full, true));
    }
    if cur == Mode::Full && auto_full && near_compact {
        // Win+Down / restore brought the popup back to its compact box → compact layout again.
        return Some((Mode::Compact, false));
    }
    None
}

/// Resizes and places the window for `mode`. Explicit mode changes only (open, F11, Settings);
/// OS-driven snaps/maximizes are left in the rectangle Windows gave them.
fn apply(w: &WebviewWindow, mode: Mode) {
    mark_programmatic();
    let was_fullscreen = w.is_fullscreen().unwrap_or(false);
    if was_fullscreen && mode != Mode::Fullscreen {
        if let Err(e) = w.set_fullscreen(false) {
            eprintln!("winseek: could not leave full screen ({e})");
        }
    }
    if w.is_maximized().unwrap_or(false) {
        if let Err(e) = w.unmaximize() {
            eprintln!("winseek: could not unmaximize the window ({e})");
        }
    }
    match mode {
        Mode::Fullscreen => {
            if let Err(e) = w.set_fullscreen(true) {
                eprintln!("winseek: could not enter full screen ({e})");
            }
        }
        Mode::Compact | Mode::Full => {
            let (ww, hh) = if mode == Mode::Full {
                (FULL_W, FULL_H)
            } else {
                (COMPACT_W, COMPACT_H)
            };
            let (ww, hh) = fitted_size(w, ww, hh);
            if let Err(e) = w.set_size(LogicalSize::new(ww, hh)) {
                eprintln!("winseek: could not size the window ({e})");
            }
            popup::place_centered_on_cursor_monitor(w);
        }
    }
    mark_programmatic();
}

/// Restores a remembered window rectangle, or returns false when the saved spot is no longer on
/// any monitor (a disconnected display must not open the window off-screen).
fn restore_bounds(w: &WebviewWindow, b: &Bounds) -> bool {
    let cx = b.x as f64 + b.w as f64 / 2.0;
    let cy = b.y as f64 + b.h as f64 / 2.0;
    if !matches!(w.monitor_from_point(cx, cy), Ok(Some(_))) {
        return false;
    }
    mark_programmatic();
    if w.is_fullscreen().unwrap_or(false) {
        if let Err(e) = w.set_fullscreen(false) {
            eprintln!("winseek: could not leave full screen before restoring the window ({e})");
        }
    }
    if w.is_maximized().unwrap_or(false) {
        if let Err(e) = w.unmaximize() {
            eprintln!("winseek: could not unmaximize before restoring the window ({e})");
        }
    }
    let (ww, hh) = (b.w.max(200), b.h.max(150));
    if let Err(e) = w.set_size(PhysicalSize::new(ww, hh)) {
        eprintln!("winseek: could not restore the window size ({e})");
    }
    if let Err(e) = w.set_position(PhysicalPosition::new(b.x, b.y)) {
        eprintln!("winseek: could not restore the window position ({e})");
    }
    if b.maximized {
        if let Err(e) = w.maximize() {
            eprintln!("winseek: could not re-maximize the restored window ({e})");
        }
    }
    mark_programmatic();
    true
}

/// Called by `popup::show` before the window is shown: applies the user's default view, or the
/// remembered rectangle in the Normal behavior, and announces the mode to the UI.
pub fn begin_show(app: &AppHandle, w: &WebviewWindow) {
    let cfg = load();
    AUTO_FULL.store(false, Ordering::Relaxed);
    let mode = if cfg.default_view == Mode::Fullscreen {
        apply(w, Mode::Fullscreen);
        Mode::Fullscreen
    } else if cfg.behavior.remember_bounds {
        match cfg.bounds.as_ref().filter(|b| restore_bounds(w, b)) {
            Some(b) => {
                if b.maximized || b.full_layout {
                    Mode::Full
                } else {
                    Mode::Compact
                }
            }
            None => {
                apply(w, cfg.default_view);
                cfg.default_view
            }
        }
    } else {
        apply(w, cfg.default_view);
        cfg.default_view
    };
    set_current(mode);
    eprintln!("winseek: showing the window in view {mode:?}");
    if let Err(e) = app.emit_to(popup::LABEL, "view-changed", mode) {
        eprintln!("winseek: could not announce the view ({e})");
    }
}

#[tauri::command]
pub fn view_get() -> ViewState {
    ViewState {
        default_view: load().default_view,
        current: current(),
    }
}

/// Saves the default view (what the shortcut opens next time).
#[tauri::command]
pub fn view_set_default(mode: Mode) -> Result<ViewState, String> {
    update_cfg(|c| c.default_view = mode)?;
    Ok(view_get())
}

/// Flips (or sets) the mode in use right now; the saved default is untouched.
#[tauri::command]
pub fn view_set_current(app: AppHandle, mode: Mode) -> Mode {
    if let Some(w) = popup::window(&app) {
        AUTO_FULL.store(false, Ordering::Relaxed);
        apply(&w, mode);
        set_current(mode);
        if let Err(e) = w.set_focus() {
            eprintln!("winseek: could not focus the window after a view change ({e})");
        }
    } else {
        set_current(mode);
    }
    if let Err(e) = app.emit_to(popup::LABEL, "view-changed", mode) {
        eprintln!("winseek: could not announce the view change ({e})");
    }
    mode
}

/// Debounce a layout sync after an OS `Resized`/`Moved` event: the last event within 140 ms wins.
fn schedule_sync(app: &AppHandle) {
    let seq = EVENT_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("winseek-view-sync".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(140));
            if EVENT_SEQ.load(Ordering::SeqCst) != seq {
                return;
            }
            let a = app.clone();
            if let Err(e) = app.run_on_main_thread(move || sync_os_layout(&a)) {
                eprintln!("winseek: could not schedule the window layout sync ({e})");
            }
        });
    if let Err(e) = spawned {
        eprintln!("winseek: could not spawn the window layout sync ({e})");
    }
}

pub fn on_resized(app: &AppHandle) {
    schedule_sync(app);
}

pub fn on_moved(app: &AppHandle) {
    schedule_sync(app);
}

/// Saves the current window rectangle when `remember_bounds` is on. While maximized the
/// remembered restore rectangle is kept (only the `maximized` flag flips), so Win+Down later
/// returns to the user's real window size instead of the full work area.
fn save_bounds(w: &WebviewWindow, maximized: bool, full_layout: bool) {
    let (Ok(pos), Ok(size)) = (w.outer_position(), w.outer_size()) else {
        return;
    };
    if size.width == 0 || size.height == 0 {
        return;
    }
    let prev = load().bounds;
    let b = if maximized {
        match &prev {
            Some(p) => Bounds {
                maximized: true,
                full_layout,
                ..p.clone()
            },
            None => Bounds {
                x: pos.x,
                y: pos.y,
                w: size.width,
                h: size.height,
                maximized: true,
                full_layout,
            },
        }
    } else {
        Bounds {
            x: pos.x,
            y: pos.y,
            w: size.width,
            h: size.height,
            maximized: false,
            full_layout,
        }
    };
    if prev.as_ref() == Some(&b) {
        return;
    }
    if let Err(e) = update_cfg(|c| c.bounds = Some(b)) {
        eprintln!("winseek: could not save the window bounds ({e})");
    }
}

/// Runs on the main thread after a debounced OS resize/move: switches the layout when Win+Arrow
/// / maximize / snap moved the popup off its compact box (or restored it), and saves bounds in
/// the Normal behavior.
fn sync_os_layout(app: &AppHandle) {
    let Some(w) = popup::window(app) else {
        return;
    };
    if !w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(false) {
        return;
    }
    let cfg = load();
    let cur = current();
    let maximized = w.is_maximized().unwrap_or(false);
    let fullscreen = w.is_fullscreen().unwrap_or(false);
    if !is_programmatic() {
        let near_compact = !fullscreen && !maximized && matches_compact(&w);
        let auto = AUTO_FULL.load(Ordering::Relaxed);
        if let Some((next, next_auto)) =
            os_layout_step(cur, maximized, fullscreen, near_compact, auto)
        {
            AUTO_FULL.store(next_auto, Ordering::Relaxed);
            set_current(next);
            eprintln!(
                "winseek: OS window change switched the view {cur:?} -> {next:?} (maximized={maximized}, fullscreen={fullscreen}, near_compact={near_compact})"
            );
            if let Err(e) = app.emit_to(popup::LABEL, "view-changed", next) {
                eprintln!("winseek: could not announce the OS-driven view change ({e})");
            }
        }
    }
    if cfg.behavior.remember_bounds && !fullscreen {
        save_bounds(&w, maximized, current() != Mode::Compact);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_compact_and_roundtrips() {
        let dir = std::env::temp_dir().join(format!("winseek-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load_from(&dir).default_view, Mode::Compact);
        assert_eq!(load_from(&dir).behavior, Behavior::default());
        assert_eq!(load_from(&dir).bounds, None);
        let cfg = UiCfg {
            default_view: Mode::Full,
            behavior: Behavior::normal(),
            bounds: Some(Bounds {
                x: -1200,
                y: 40,
                w: 900,
                h: 640,
                maximized: false,
                full_layout: true,
            }),
        };
        save_to(&dir, &cfg).unwrap();
        assert_eq!(load_from(&dir), cfg);
        std::fs::write(path(&dir), b"{ nope").unwrap();
        assert_eq!(load_from(&dir), UiCfg::default());
        std::fs::write(path(&dir), b"{}").unwrap();
        assert_eq!(load_from(&dir), UiCfg::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_ui_json_without_behavior_still_loads_popup_defaults() {
        let dir = std::env::temp_dir().join(format!("winseek-view-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(path(&dir), br#"{ "default_view": "full" }"#).unwrap();
        let cfg = load_from(&dir);
        assert_eq!(cfg.default_view, Mode::Full);
        assert_eq!(cfg.behavior, Behavior::popup());
        assert_eq!(cfg.bounds, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mode_serialises_lowercase() {
        assert_eq!(serde_json::to_string(&Mode::Full).unwrap(), "\"full\"");
        assert_eq!(
            serde_json::to_string(&Mode::Fullscreen).unwrap(),
            "\"fullscreen\""
        );
        assert_eq!(
            serde_json::from_str::<Mode>("\"compact\"").unwrap(),
            Mode::Compact
        );
        assert_eq!(
            serde_json::from_str::<Mode>("\"fullscreen\"").unwrap(),
            Mode::Fullscreen
        );
    }

    #[test]
    fn full_window_is_the_demo_size_not_true_fullscreen() {
        // The demo's only difference between popup and full window is the size (1280x800 vs 780x560).
        assert_eq!((FULL_W, FULL_H), (1280.0, 800.0));
        assert_eq!((COMPACT_W, COMPACT_H), (780.0, 560.0));
        assert_ne!((FULL_W, FULL_H), (COMPACT_W, COMPACT_H));
    }

    /// The demo's fit rule: the prototype scales down to leave 48 px of desktop on each side.
    /// Mirrors `fitted_size`'s maths so the window can never cover the screen.
    #[test]
    fn demo_fit_rule_never_exceeds_the_work_area() {
        for &(screen_w, screen_h, full) in &[
            (1920.0, 1040.0, true),  // big desktop: full size, floating
            (1366.0, 728.0, true),   // small laptop: scaled down
            (1280.0, 720.0, true),   // barely fits at all
            (1920.0, 1040.0, false), // popup on a big desktop
            (1024.0, 600.0, false),  // popup on a tiny screen
        ] {
            let (ww, hh) = if full {
                (1280.0, 800.0)
            } else {
                (780.0, 560.0)
            };
            let avail_w = screen_w - 96.0;
            let avail_h = screen_h - 96.0;
            let sc = 1.0f64.min(avail_w / ww).min(avail_h / hh).max(0.5);
            let (w, h) = ((ww * sc).floor(), (hh * sc).floor());
            assert!(
                w <= avail_w && h <= avail_h,
                "{w}x{h} covers {avail_w}x{avail_h}"
            );
            assert!(sc == 1.0 || w >= 390.0, "never smaller than half the popup");
        }
    }

    #[test]
    fn os_maximize_or_snap_of_the_popup_switches_to_the_full_layout() {
        // Win+Up: the popup is now maximized.
        assert_eq!(
            os_layout_step(Mode::Compact, true, false, false, false),
            Some((Mode::Full, true))
        );
        // Win+Left/Right snap or an edge drag: the window is no longer the compact box.
        assert_eq!(
            os_layout_step(Mode::Compact, false, false, false, false),
            Some((Mode::Full, true))
        );
        // An ordinary compact show / tiny jitter stays compact.
        assert_eq!(
            os_layout_step(Mode::Compact, false, false, true, false),
            None
        );
        // Maximized while already full (F11) stays full.
        assert_eq!(os_layout_step(Mode::Full, true, false, false, false), None);
    }

    #[test]
    fn win_down_restores_the_compact_popup_only_when_the_os_drove_the_full_layout() {
        // Full layout came from Win+Arrow; restoring the compact size goes back to compact.
        assert_eq!(
            os_layout_step(Mode::Full, false, false, true, true),
            Some((Mode::Compact, false))
        );
        // Full layout came from F11 / self-resize: do not collapse it on a compact-sized window.
        assert_eq!(os_layout_step(Mode::Full, false, false, true, false), None);
        // Still snapped/maximized: stay full.
        assert_eq!(os_layout_step(Mode::Full, true, false, false, true), None);
        assert_eq!(os_layout_step(Mode::Full, false, false, false, true), None);
    }

    #[test]
    fn fullscreen_state_follows_the_os() {
        assert_eq!(
            os_layout_step(Mode::Compact, false, true, false, false),
            Some((Mode::Fullscreen, false))
        );
        assert_eq!(
            os_layout_step(Mode::Fullscreen, false, true, false, false),
            None
        );
        // Leaving full screen outside F11: follow the restored window size.
        assert_eq!(
            os_layout_step(Mode::Fullscreen, false, false, true, false),
            Some((Mode::Compact, false))
        );
        assert_eq!(
            os_layout_step(Mode::Fullscreen, false, false, false, false),
            Some((Mode::Full, false))
        );
        // Exiting full screen into a maximized window keeps the full layout.
        assert_eq!(
            os_layout_step(Mode::Fullscreen, true, false, false, false),
            Some((Mode::Full, false))
        );
        assert_eq!(
            os_layout_step(Mode::Compact, true, false, false, false),
            Some((Mode::Full, true))
        );
    }
}
