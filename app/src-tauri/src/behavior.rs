//! Window behavior settings: how the winseek window acts on screen.
//!
//! Two presets ship — `Popup` (the Spotlight-style box winseek has always been) and `Normal`
//! (a regular Windows window) — plus the individual switches underneath so hybrids work. The
//! saved choice lives in `ui.json` (see `view.rs`); this module owns the preset definitions and
//! applies a `Behavior` to the live popup window.
//!
//! Windows only snaps / maximises a window that owns the resize + min/max styles, so the popup
//! keeps `resizable` enabled (Popup default) and `view.rs` reacts to the OS resizing it: Win+Up
//! gives the full layout, Win+Left/Right snaps with the full layout, Win+Down restores the compact
//! popup. `apply_to_window` is the single place that pushes these flags into Tauri/tao.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, WebviewWindow};

use crate::{popup, view};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Behavior {
    /// Hide when the window loses focus (Spotlight behaviour).
    pub hide_on_blur: bool,
    /// Keep the window above other apps.
    pub always_on_top: bool,
    /// Show a taskbar button (false = skip taskbar).
    pub taskbar: bool,
    /// Let Windows resize / snap / maximize / minimize the window (Win+Arrow, edge drag).
    pub resizable: bool,
    /// Reopen the window where it was last placed (normal-window behaviour).
    pub remember_bounds: bool,
    /// Close button hides to the tray (true) or quits winseek (false).
    pub close_to_tray: bool,
    /// Stay open after opening / copying a result and after a top-level Escape.
    pub stay_open: bool,
}

impl Default for Behavior {
    fn default() -> Self {
        Behavior::popup()
    }
}

impl Behavior {
    /// The Spotlight popup: hides on blur, no taskbar button, stays on top, opens centred at
    /// 780x560 every time, close hides to tray. Resizing/snapping stays enabled at the OS level
    /// so Win+Arrow still works — `view.rs` switches to the full layout when the OS resizes it.
    pub fn popup() -> Self {
        Behavior {
            hide_on_blur: true,
            always_on_top: true,
            taskbar: false,
            resizable: true,
            remember_bounds: false,
            close_to_tray: true,
            stay_open: false,
        }
    }

    /// A normal Windows window: stays open when you click away, taskbar button, normal z-order,
    /// resizable/snappable, remembers size and place, close quits.
    pub fn normal() -> Self {
        Behavior {
            hide_on_blur: false,
            always_on_top: false,
            taskbar: true,
            resizable: true,
            remember_bounds: true,
            close_to_tray: false,
            stay_open: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    Popup,
    Normal,
}

#[derive(Debug, Clone, Serialize)]
pub struct Presets {
    pub popup: Behavior,
    pub normal: Behavior,
}

/// What the Settings UI needs: the current toggles, which preset (if any) they match exactly
/// (`null` = a custom mix), and both preset definitions (the single source of truth for the
/// preset buttons, so the UI never duplicates the defaults).
#[derive(Debug, Clone, Serialize)]
pub struct BehaviorState {
    pub behavior: Behavior,
    pub preset: Option<Preset>,
    pub presets: Presets,
}

pub fn preset_of(b: &Behavior) -> Option<Preset> {
    if *b == Behavior::popup() {
        Some(Preset::Popup)
    } else if *b == Behavior::normal() {
        Some(Preset::Normal)
    } else {
        None
    }
}

pub fn state() -> BehaviorState {
    let behavior = view::current_behavior();
    BehaviorState {
        preset: preset_of(&behavior),
        behavior,
        presets: Presets {
            popup: Behavior::popup(),
            normal: Behavior::normal(),
        },
    }
}

/// Push the behavior flags into the live popup window. Every Tauri call is logged on failure:
/// a flag that silently did not apply would leave the window in a half-popup state.
pub fn apply_to_window(w: &WebviewWindow, b: &Behavior) {
    if let Err(e) = w.set_always_on_top(b.always_on_top) {
        eprintln!(
            "winseek: could not set always-on-top={} ({e})",
            b.always_on_top
        );
    }
    if let Err(e) = w.set_skip_taskbar(!b.taskbar) {
        eprintln!("winseek: could not set skip-taskbar={} ({e})", !b.taskbar);
    }
    // Turning resizability off must clear the maximize/minimize styles first (Tauri ignores
    // `set_maximizable` while the window is non-resizable).
    let result = if b.resizable {
        w.set_resizable(true)
            .and_then(|_| w.set_maximizable(true))
            .and_then(|_| w.set_minimizable(true))
    } else {
        w.set_maximizable(false)
            .and_then(|_| w.set_minimizable(false))
            .and_then(|_| w.set_resizable(false))
    };
    if let Err(e) = result {
        eprintln!(
            "winseek: could not set resizable/snap={} ({e})",
            b.resizable
        );
    }
    eprintln!(
        "winseek: window behavior applied (hide_on_blur={}, topmost={}, taskbar={}, resizable={}, remember_bounds={}, close_to_tray={}, stay_open={})",
        b.hide_on_blur,
        b.always_on_top,
        b.taskbar,
        b.resizable,
        b.remember_bounds,
        b.close_to_tray,
        b.stay_open
    );
}

#[tauri::command]
pub fn behavior_get() -> BehaviorState {
    state()
}

#[tauri::command]
pub fn behavior_set(app: AppHandle, behavior: Behavior) -> Result<BehaviorState, String> {
    eprintln!(
        "winseek: saving window behavior (preset={:?})",
        preset_of(&behavior)
    );
    let cfg = view::update_cfg(|c| c.behavior = behavior)?;
    if let Some(w) = popup::window(&app) {
        apply_to_window(&w, &cfg.behavior);
    }
    let st = state();
    if let Err(e) = app.emit_to(popup::LABEL, "behavior-changed", &st) {
        eprintln!("winseek: could not announce the behavior change ({e})");
    }
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_distinct_and_roundtrip() {
        assert_eq!(preset_of(&Behavior::popup()), Some(Preset::Popup));
        assert_eq!(preset_of(&Behavior::normal()), Some(Preset::Normal));
        let custom = Behavior {
            taskbar: true,
            ..Behavior::popup()
        };
        assert_eq!(preset_of(&custom), None);
        assert_eq!(Behavior::default(), Behavior::popup());
        let json = serde_json::to_string(&Behavior::normal()).unwrap();
        let back: Behavior = serde_json::from_str(&json).unwrap();
        assert_eq!(back, Behavior::normal());
        assert_eq!(
            serde_json::to_string(&Preset::Normal).unwrap(),
            "\"normal\""
        );
    }

    #[test]
    fn fields_missing_from_an_older_behavior_object_fall_back_to_popup_defaults() {
        let b: Behavior = serde_json::from_str(r#"{"taskbar":true,"stay_open":true}"#).unwrap();
        assert!(b.taskbar);
        assert!(b.stay_open);
        assert!(b.hide_on_blur);
        assert!(b.always_on_top);
        assert!(b.resizable);
        assert!(!b.remember_bounds);
        assert!(b.close_to_tray);
    }

    #[test]
    fn popup_keeps_snap_enabled_for_win_arrow() {
        assert!(Behavior::popup().resizable);
        assert!(Behavior::popup().hide_on_blur);
        assert!(!Behavior::popup().taskbar);
        assert!(Behavior::popup().always_on_top);
        assert!(!Behavior::popup().remember_bounds);
        assert!(Behavior::popup().close_to_tray);
        assert!(!Behavior::popup().stay_open);
    }

    #[test]
    fn normal_is_a_regular_windows_window() {
        let n = Behavior::normal();
        assert!(!n.hide_on_blur);
        assert!(!n.always_on_top);
        assert!(n.taskbar);
        assert!(n.resizable);
        assert!(n.remember_bounds);
        assert!(!n.close_to_tray);
        assert!(n.stay_open);
    }
}
