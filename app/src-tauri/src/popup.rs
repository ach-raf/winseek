//! Popup window lifecycle: pre-warmed hidden, shown on the monitor under the cursor.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow};

pub const LABEL: &str = "popup";
static SHOWN_AT_MS: AtomicU64 = AtomicU64::new(0);
static MODAL: AtomicBool = AtomicBool::new(false);
/// When the current window drag was started, so the blur it triggers does not hide the popup.
static DRAG_AT_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Arms the blur guard: a reposition/resize we do ourselves (view switch) must not hide the popup.
pub fn mark_programmatic_move() {
    SHOWN_AT_MS.store(now_ms(), Ordering::Relaxed);
}

pub fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(LABEL)
}

/// Dead centre of the work area on the monitor under the cursor — where every window opens
/// (compact popup, full-mode window, library window), every time, no matter which screen or taskbar.
pub(crate) fn place_centered_on_cursor_monitor(w: &WebviewWindow) {
    let Ok(cursor) = w.cursor_position() else {
        return;
    };
    let mon = w
        .monitor_from_point(cursor.x, cursor.y)
        .ok()
        .flatten()
        .or_else(|| w.primary_monitor().ok().flatten());
    let (Some(mon), Ok(size)) = (mon, w.outer_size()) else {
        return;
    };
    let area = mon.work_area();
    let (aw, ah) = (area.size.width as i32, area.size.height as i32);
    let (ww, wh) = (size.width as i32, size.height as i32);
    let x = area.position.x + ((aw - ww) / 2).max(0);
    let y = area.position.y + ((ah - wh) / 2).max(0);
    mark_programmatic_move(); // the focus churn from our own move must not hide the popup
    let _ = w.set_position(PhysicalPosition::new(x, y));
}

/// Starts a native window drag from the search bar (UI command, invoked as `move_popup`). The
/// drag loop can fire a transient focus loss on Windows, so the time is armed for the blur guard.
#[tauri::command]
pub fn move_popup(w: WebviewWindow) {
    DRAG_AT_MS.store(now_ms(), Ordering::Relaxed);
    let _ = w.start_dragging();
}

/// UI command, invoked as `minimize_popup`: the full window's minimize button.
#[tauri::command]
pub fn minimize_popup(w: WebviewWindow) {
    let _ = w.minimize();
}

/// UI command, invoked as `toggle_maximize`: the titlebar's Maximize/Restore button (and a
/// double-click on the titlebar). The OS-driven layout switch in `view.rs` follows the window.
#[tauri::command]
pub fn toggle_maximize(w: WebviewWindow) {
    let maximized = w.is_maximized().unwrap_or(false);
    let result = if maximized {
        w.unmaximize()
    } else {
        w.maximize()
    };
    if let Err(e) = result {
        eprintln!(
            "winseek: could not {} the window ({e})",
            if maximized { "unmaximize" } else { "maximize" }
        );
    }
}

pub fn show(app: &AppHandle) {
    let Some(w) = window(app) else { return };
    let was_visible = w.is_visible().unwrap_or(false);
    if !was_visible {
        crate::view::begin_show(app, &w); // default view / remembered bounds: size + placement
    }
    let _ = w.unminimize(); // minimized (minimize button or Win+Down): SW_SHOW alone would leave it hidden
    SHOWN_AT_MS.store(now_ms(), Ordering::Relaxed);
    // Tell the UI first: the (already-running, hidden) page focuses its input while the OS is still
    // mapping the window, so the caret is live the moment the first frame appears.
    let _ = app.emit_to(LABEL, "popup-shown", ());
    let _ = w.show();
    let _ = w.set_focus();
}

pub fn hide(app: &AppHandle) {
    if let Some(w) = window(app) {
        let _ = w.hide();
    }
}

/// "Get out of the way" after opening/copying a result or pressing Escape at the top level:
/// the Popup behavior hides, a Normal window stays open.
pub fn dismiss(app: &AppHandle) {
    if crate::view::current_behavior().stay_open {
        return;
    }
    hide(app);
}

/// The close button / Alt+F4 / taskbar close: hide to the tray (Popup) or quit winseek (Normal).
pub fn on_close_requested(app: &AppHandle) {
    if crate::view::current_behavior().close_to_tray {
        hide(app);
    } else {
        app.exit(0);
    }
}

/// UI command, invoked as `dismiss_popup`: the frontend's post-action / root-Escape dismiss.
#[tauri::command]
pub fn dismiss_popup(app: AppHandle) {
    dismiss(&app);
}

/// UI command, invoked as `close_popup`: the titlebar's close button (same rule as the OS close).
#[tauri::command]
pub fn close_popup(app: AppHandle) {
    on_close_requested(&app);
}

/// UI command, invoked as `open_popup`: the library's back button returns to the popup
/// (the library window then hides itself, mirroring how the popup hides on open_library).
#[tauri::command]
pub fn open_popup(app: AppHandle) {
    show(&app);
}

pub fn toggle(app: &AppHandle) {
    let Some(w) = window(app) else { return };
    if !w.is_visible().unwrap_or(false) {
        show(app);
        return;
    }
    let focused = w.is_focused().unwrap_or(false);
    if focused || crate::view::current_behavior().hide_on_blur {
        hide(app);
    } else {
        // Normal window: the shortcut raises an unfocused window instead of hiding it.
        show(app);
    }
}

/// Suppress hide-on-blur while a shell context menu or drag owns the foreground.
pub fn set_modal(on: bool) {
    MODAL.store(on, Ordering::Relaxed);
}

/// Clears the blur guard on drop (all exit paths).
pub struct ModalGuard;

impl ModalGuard {
    pub fn new() -> Self {
        set_modal(true);
        Self
    }
}

impl Drop for ModalGuard {
    fn drop(&mut self) {
        set_modal(false);
    }
}

/// Focus loss hides the popup, except for the brief window right after showing
/// (the OS may bounce focus while the window is being activated) and unless the behavior
/// turned "hide when I click another app" off (Normal window).
pub fn on_blur(app: &AppHandle) {
    if !crate::view::current_behavior().hide_on_blur {
        return;
    }
    if MODAL.load(Ordering::Relaxed) {
        return;
    }
    if now_ms().saturating_sub(DRAG_AT_MS.load(Ordering::Relaxed)) <= 400 {
        return;
    }
    if now_ms().saturating_sub(SHOWN_AT_MS.load(Ordering::Relaxed)) > 250 {
        hide(app);
    }
}
