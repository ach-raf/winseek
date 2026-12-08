//! Windows shell integration for the popup: icons/thumbnails, clipboard, file ops, context menu, drag.
//! Drag/clipboard/file-op COM work runs on the main (STA) thread; the shell context menu runs on a
//! dedicated STA thread of its own; icon work never blocks anything.

mod clipboard;
pub mod deeplink;
mod drag;
mod fileop;
pub mod icons;
mod menu;
pub mod thumbstream;

use std::sync::mpsc;
use tauri::{AppHandle, WebviewWindow};
use windows::core::{w, HRESULT, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    IShellItem, SHCreateItemFromParsingName, SHObjectProperties, ShellExecuteExW,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOP_FILEPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SW_SHOWNORMAL, WS_EX_TOOLWINDOW, WS_POPUP,
};

/// Per-thread COM STA init; uninitialises on drop only if this call initialised it.
pub(crate) struct ComGuard(bool);

impl ComGuard {
    pub fn init() -> Self {
        // SAFETY: plain COM init; a failure (e.g. changed mode) just means we don't uninit.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx in `init`.
            unsafe { CoUninitialize() };
        }
    }
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Hand a file/URI to the shell's default handler (`ShellExecuteExW`; `verb` "runas" elevates).
/// The caller owns COM init for this thread (`ComGuard`). Launch items and external links share
/// this one call — there is no second place that starts a shell target.
pub(crate) fn shell_execute(file: &str, params: &str, verb: Option<&str>) -> Result<(), String> {
    let file_w = wide(file);
    let params_w = wide(params);
    let verb_w = verb.map(wide);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb_w
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        lpFile: PCWSTR(file_w.as_ptr()),
        lpParameters: if params.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(params_w.as_ptr())
        },
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: all pointed-to strings outlive the call (`*_w` bindings above).
    match unsafe { ShellExecuteExW(&mut sei) } {
        Ok(()) => Ok(()),
        // The user answered No to the UAC prompt: not an error, and nothing launched.
        Err(e) if e.code() == HRESULT(0x8007_04C7u32 as i32) => {
            eprintln!("winseek: shell action cancelled by the user (UAC)");
            Ok(())
        }
        Err(e) => Err(format!("start {file}: {e}")),
    }
}

/// The schemes a link inside previewed content may hand to the shell: web and mail only.
/// Anything else (`file:`, `javascript:`, relative paths) is refused, so a document can never
/// pick an arbitrary local target for the app to launch.
fn external_link(url: &str) -> Result<&str, String> {
    let t = url.trim();
    let lower = t.to_ascii_lowercase();
    const SCHEMES: [&str; 3] = ["http://", "https://", "mailto:"];
    match SCHEMES.iter().find(|s| lower.starts_with(*s)) {
        Some(s) if t.len() > s.len() => Ok(t),
        _ => Err(format!("not an external web link: {url}")),
    }
}

/// Open a web or mail link from previewed content in the default browser. The webview itself
/// never navigates away from the app (before this, a Markdown/Word link replaced the whole UI).
#[tauri::command(async)]
pub fn open_external(url: String) -> Result<(), String> {
    let url = external_link(&url)?;
    eprintln!("winseek: open external link {url}");
    let _com = ComGuard::init();
    shell_execute(url, "", None)
}

#[cfg(test)]
mod tests {
    use super::external_link;

    #[test]
    fn external_links_are_web_or_mail_only() {
        assert_eq!(
            external_link("https://example.com/a?b=1").unwrap(),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            external_link("  HTTP://EXAMPLE.COM  ").unwrap(),
            "HTTP://EXAMPLE.COM"
        );
        assert_eq!(
            external_link("mailto:someone@example.com").unwrap(),
            "mailto:someone@example.com"
        );
        for bad in [
            "",
            "example.com",
            "./notes.md",
            "#heading",
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            "https://",
            "mailto:",
            "ftp://example.com",
        ] {
            assert!(external_link(bad).is_err(), "{bad:?} must be refused");
        }
    }
}

pub(crate) fn shell_item(path: &str) -> Result<IShellItem, String> {
    let w = wide(path);
    // SAFETY: `w` is NUL-terminated and outlives the call.
    unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) }
        .map_err(|e| format!("{path}: {e}"))
}

pub(crate) fn popup_hwnd(app: &AppHandle) -> Result<(HWND, WebviewWindow), String> {
    let w = crate::popup::window(app).ok_or("popup window missing")?;
    let h = w.hwnd().map_err(|e| e.to_string())?;
    Ok((h, w))
}

/// HWND of the window that invoked a command (popup or library).
pub(crate) fn window_hwnd(w: &WebviewWindow) -> Result<HWND, String> {
    w.hwnd().map_err(|e| e.to_string())
}

/// Run `f` on the main thread (COM STA, message pump) and wait for its result.
pub(crate) fn on_main<T: Send + 'static>(
    app: &AppHandle,
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let _com = ComGuard::init();
        let _ = tx.send(f());
    })
    .map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())?
}

/// Run `f` on a short-lived STA thread that owns a hidden message window, and wait for the result.
/// The shell context menu runs here, NOT on the main thread: building a shell menu loads every
/// registered handler DLL (OneDrive, Adobe, WinCDEmu, …) into this process, and one of those
/// stalling used to freeze the main loop — Windows then killed the whole app as AppHangB1
/// (2026-11-27 crash report). On its own thread the worst case is one parked thread and a stuck
/// menu; the app itself keeps running.
pub(crate) fn on_menu_thread<T: Send + 'static>(
    f: impl FnOnce(HWND) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("shell-menu".into())
        .spawn(move || {
            let _com = ComGuard::init();
            let host = match menu_host_window() {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("winseek: menu host window failed: {e}");
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            let r = f(host);
            // SAFETY: window created by this very thread; the menu work finished before this.
            unsafe {
                let _ = DestroyWindow(host);
            }
            let _ = tx.send(r);
        });
    spawned.map_err(|e| format!("spawning shell-menu thread: {e}"))?;
    // Blocks until the menu is dismissed — that is already the frontend's promise semantics.
    rx.recv()
        .map_err(|e| format!("shell-menu thread lost: {e}"))?
}

/// A hidden STATIC window on the calling thread: TrackPopupMenu's owner. The menu needs a window
/// on its own thread to receive WM_MEASUREITEM / WM_DRAWITEM / WM_INITMENUPOPUP / WM_MENUCHAR
/// (the subclass forwards them to the shell's IContextMenu2/3); the system STATIC class spares us
/// a window-class registration of our own, and WS_EX_TOOLWINDOW keeps it out of alt-tab.
fn menu_host_window() -> Result<HWND, String> {
    // SAFETY: plain window creation; STATIC is a system class, no registration needed.
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
    }
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn copy_files(
    app: AppHandle,
    window: WebviewWindow,
    paths: Vec<String>,
) -> Result<(), String> {
    on_main(&app.clone(), move || {
        let hwnd = window_hwnd(&window)?;
        clipboard::copy_files(hwnd, &paths)
    })
}

/// Text (and optionally an HTML twin, e.g. a table) to the clipboard.
#[tauri::command]
pub async fn copy_text_html(
    app: AppHandle,
    window: WebviewWindow,
    text: String,
    html: Option<String>,
) -> Result<(), String> {
    on_main(&app.clone(), move || {
        let hwnd = window_hwnd(&window)?;
        clipboard::copy_text_html(hwnd, &text, html.as_deref())
    })
}

/// A path on the clipboard as plain text — the one writer for every copy-path route
/// (commands::copy_path, launch_copy). The in-app Win32 writer with its bounded open retry,
/// never the old clip.exe subprocess whose wait blocked the UI thread.
pub(crate) fn copy_path_text(hwnd: HWND, path: &str) -> Result<(), String> {
    clipboard::copy_text_html(hwnd, path, None)
}

#[tauri::command]
pub async fn recycle(
    app: AppHandle,
    window: WebviewWindow,
    paths: Vec<String>,
) -> Result<(), String> {
    on_main(&app.clone(), move || {
        let hwnd = window_hwnd(&window)?;
        fileop::recycle(hwnd, &paths)
    })
}

#[tauri::command]
pub async fn restore_recycled(app: AppHandle, paths: Vec<String>) -> Result<usize, String> {
    on_main(&app, move || fileop::restore_recycled(&paths))
}

#[tauri::command]
pub async fn rename_path(app: AppHandle, path: String, new_name: String) -> Result<String, String> {
    on_main(&app.clone(), move || {
        let (hwnd, _) = popup_hwnd(&app)?;
        fileop::rename(hwnd, &path, &new_name)
    })
}

#[tauri::command]
pub async fn show_context_menu(
    window: WebviewWindow,
    path: String,
    x: f64,
    y: f64,
) -> Result<String, String> {
    let hwnd = window_hwnd(&window)?;
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    // Held from before the menu opens until its result is back: while the hidden menu host owns
    // the foreground, a blur must not hide the popup underneath.
    let _modal = crate::popup::ModalGuard::new();
    eprintln!("winseek: shell menu on its own thread for {path}");
    // HWND is a raw pointer (not Send); the handle value crosses the thread boundary as isize.
    let origin_addr = hwnd.0 as isize;
    let r = on_menu_thread(move |host| {
        // SAFETY: same handle value, borrowed for the menu's lifetime on the menu thread.
        menu::show(
            host,
            HWND(origin_addr as *mut _),
            &path,
            x * scale,
            y * scale,
        )
    });
    match &r {
        Ok(result) => eprintln!("winseek: shell menu -> {result}"),
        Err(e) => eprintln!("winseek: shell menu failed: {e}"),
    }
    r
}

#[tauri::command]
pub async fn start_drag(app: AppHandle, paths: Vec<String>) -> Result<String, String> {
    on_main(&app.clone(), move || {
        let (hwnd, _) = popup_hwnd(&app)?;
        let _modal = crate::popup::ModalGuard::new();
        drag::start(hwnd, &paths)
    })
}

/// The Windows Properties sheet for `path`. It is modeless and lives on the calling thread's
/// message loop, so it must be opened on the main thread — a worker thread would close it
/// the moment the call returns (PRD B3).
/// The plain-text clipboard contents, if any (for the clipboard hotkey).
pub fn clipboard_text(hwnd: HWND) -> Option<String> {
    clipboard::read_text(hwnd)
}

/// The clipboard text from any thread, with no owner window (reading never assigns ownership).
/// Used by the Look Up probe, which runs before the popup exists.
pub(crate) fn clipboard_text_any_thread() -> Option<String> {
    clipboard::read_text(HWND::default())
}

#[tauri::command]
pub async fn show_properties(
    app: AppHandle,
    window: WebviewWindow,
    path: String,
) -> Result<(), String> {
    on_main(&app, move || {
        let hwnd = window_hwnd(&window)?;
        let w = crate::shell::wide(&path);
        // SAFETY: NUL-terminated name; the sheet stays up on this thread's message pump.
        let ok = unsafe {
            SHObjectProperties(
                Some(hwnd),
                SHOP_FILEPATH,
                PCWSTR(w.as_ptr()),
                PCWSTR::null(),
            )
        };
        if ok.as_bool() {
            Ok(())
        } else {
            Err(format!("Cannot open Properties for {path}"))
        }
    })
}

/// Destroys an HMENU on drop.
pub(crate) struct MenuGuard(pub windows::Win32::UI::WindowsAndMessaging::HMENU);

impl Drop for MenuGuard {
    fn drop(&mut self) {
        // SAFETY: owned menu handle, destroyed once.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyMenu(self.0);
        }
    }
}
