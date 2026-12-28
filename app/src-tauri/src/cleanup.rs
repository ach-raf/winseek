//! Tauri commands for Clean up → Caches & system.
//!
//! Nothing here deletes anything on its own: the UI sends explicit rule ids after the user
//! confirms, and every deletion uses the fixed allowlisted catalog in `winseek-cleanup`. Everything
//! is logged to `%LOCALAPPDATA%\winseek\cleanup-log.jsonl` for an auditable trail.

use crate::commands::{blocking, space_of};
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use winseek_cleanup::{CleanupPreview, CleanupRun, Machine, RuleDto};

const PREVIEW_LIMIT: usize = 250;

#[derive(Debug, Clone, Serialize)]
pub struct SystemRun {
    pub ok: bool,
    pub message: String,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn system_drive() -> char {
    std::env::var("SystemDrive")
        .ok()
        .and_then(|s| s.chars().next())
        .filter(|c| c.is_ascii_alphabetic())
        .unwrap_or('C')
        .to_ascii_uppercase()
}

fn disk_free_bytes(drive: char) -> Option<u64> {
    space_of(drive).map(|s| s.free)
}

/// Append one JSON line to the cleanup audit log. Failure to write the log is reported on stderr
/// but never hides the cleanup result itself.
fn append_audit(entry: &serde_json::Value) {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        eprintln!("cleanup: LOCALAPPDATA not set; audit log skipped");
        return;
    };
    let dir = local.join("winseek");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("cleanup: cannot create audit dir {}: {e}", dir.display());
        return;
    }
    let file = dir.join("cleanup-log.jsonl");
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
    {
        Ok(mut f) => {
            if let Err(e) = writeln!(f, "{entry}") {
                eprintln!("cleanup: cannot write audit log {}: {e}", file.display());
            }
        }
        Err(e) => eprintln!("cleanup: cannot open audit log {}: {e}", file.display()),
    }
}

/// The cleanup catalog without measuring any folder: the UI renders rows immediately, then
/// requests each cache rule's size through `cleanup_scan_rule` in parallel so rows fill in as
/// their folders finish being measured.
#[tauri::command]
pub async fn cleanup_catalog() -> Result<Vec<RuleDto>, String> {
    blocking(|| {
        let started = Instant::now();
        let m = Machine::from_env()?;
        let rules = winseek_cleanup::catalog_view(&m);
        eprintln!(
            "cleanup: catalog {} rules in {} ms",
            rules.len(),
            started.elapsed().as_millis()
        );
        Ok(rules)
    })
    .await?
}

/// Measure one cleanup rule (read-only). Runs on its own blocking worker, so the UI can issue
/// every rule at once and update each row as soon as its measurement lands.
#[tauri::command]
pub async fn cleanup_scan_rule(rule_id: String) -> Result<RuleDto, String> {
    blocking(move || {
        let started = Instant::now();
        let m = Machine::from_env()?;
        let rule = winseek_cleanup::measure_rule(&rule_id, &m)?;
        eprintln!(
            "cleanup: measured {} — {} files, {} B ({} ms)",
            rule.id,
            rule.count,
            rule.size,
            started.elapsed().as_millis()
        );
        Ok(rule)
    })
    .await?
}

#[tauri::command]
pub async fn cleanup_preview(rule_id: String) -> Result<CleanupPreview, String> {
    blocking(move || {
        let m = Machine::from_env()?;
        let pv = winseek_cleanup::preview(&rule_id, &m, PREVIEW_LIMIT)?;
        eprintln!(
            "cleanup: preview {} — {} entries, {} files, {} B{}",
            rule_id,
            pv.entries.len(),
            pv.count,
            pv.total,
            if pv.truncated { " (truncated)" } else { "" }
        );
        Ok(pv)
    })
    .await?
}

#[tauri::command]
pub async fn cleanup_delete(rule_ids: Vec<String>) -> Result<CleanupRun, String> {
    blocking(move || {
        let m = Machine::from_env()?;
        let drive = system_drive();
        let before = disk_free_bytes(drive);
        eprintln!("cleanup: deleting rules {rule_ids:?} (drive {drive}: free before {before:?})");
        let mut run = winseek_cleanup::delete_rules(&rule_ids, &m)?;
        let after = disk_free_bytes(drive);
        run.disk_free_before = before;
        run.disk_free_after = after;
        run.verified_freed = match (before, after) {
            (Some(b), Some(a)) => Some(a as i64 - b as i64),
            _ => None,
        };
        for r in &run.results {
            eprintln!(
                "cleanup: {} — freed {} B, deleted {}, skipped {}, errors {}",
                r.rule_id, r.freed, r.deleted, r.skipped, r.errors
            );
        }
        append_audit(&serde_json::json!({
            "ts": now_unix(),
            "action": "delete",
            "rules": rule_ids,
            "freed": run.freed,
            "verified_freed": run.verified_freed,
            "results": run.results.iter().map(|r| serde_json::json!({
                "rule": r.rule_id,
                "freed": r.freed,
                "deleted": r.deleted,
                "skipped": r.skipped,
                "errors": r.errors,
            })).collect::<Vec<_>>(),
        }));
        Ok(run)
    })
    .await?
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Start an executable elevated (UAC). When `wait` is false the process handle is closed and the
/// call returns immediately; when true it waits for the program to exit and returns its exit code.
fn run_elevated(exe: &Path, params: &str, wait: bool) -> Result<Option<u32>, String> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let exe_s = exe.to_string_lossy();
    let file = wide(&exe_s);
    let par = wide(params);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(par.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: wide strings are NUL-terminated and outlive the call; `info` is a valid
    // SHELLEXECUTEINFOW with cbSize set.
    unsafe {
        if ShellExecuteExW(&mut info).is_err() {
            let err = GetLastError();
            return Err(if err == ERROR_CANCELLED {
                "Administrator permission was cancelled".to_string()
            } else {
                format!("Could not start {} (error {})", exe.display(), err.0)
            });
        }
        let proc = info.hProcess;
        if !wait {
            if !proc.is_invalid() {
                let _ = CloseHandle(proc);
            }
            return Ok(None);
        }
        if proc.is_invalid() {
            return Err(format!("{} did not start", exe.display()));
        }
        // Server-side maintenance can take a while; the user sees DISM's own console window.
        let waited = WaitForSingleObject(proc, 0xFFFF_FFFF);
        let mut code = 0u32;
        let got = if waited == windows::Win32::Foundation::WAIT_FAILED {
            Err(windows::core::Error::from_thread())
        } else {
            GetExitCodeProcess(proc, &mut code)
        };
        let _ = CloseHandle(proc);
        got.map_err(|e| format!("{} did not finish cleanly: {e}", exe.display()))?;
        Ok(Some(code))
    }
}

#[tauri::command]
pub async fn cleanup_run_system(rule_id: String) -> Result<SystemRun, String> {
    blocking(move || {
        let m = Machine::from_env()?;
        let sys32 = m.windows_dir.join("System32");
        let drive = system_drive();
        let (out, exe, params) = match rule_id.as_str() {
            "windows-cleanmgr" => {
                let exe = sys32.join("cleanmgr.exe");
                if !exe.is_file() {
                    return Err(format!("Windows Disk Cleanup was not found at {}", exe.display()));
                }
                let params = format!("/d {drive}:");
                eprintln!("cleanup: opening Disk Cleanup: {} {params}", exe.display());
                run_elevated(&exe, &params, false)?;
                (
                    SystemRun {
                        ok: true,
                        message: "Windows Disk Cleanup was opened. Choose the categories there; Windows shows the sizes and asks before deleting anything. Run the scan again afterwards to see the updated space.".into(),
                    },
                    exe,
                    params,
                )
            }
            "winsxs-dism" => {
                let exe = sys32.join("Dism.exe");
                if !exe.is_file() {
                    return Err(format!("DISM was not found at {}", exe.display()));
                }
                let params = "/Online /Cleanup-Image /StartComponentCleanup";
                eprintln!("cleanup: running DISM cleanup: {} {params}", exe.display());
                let code = run_elevated(&exe, params, true)?;
                let ok = code == Some(0);
                let message = match code {
                    Some(0) => "DISM finished cleaning superseded Windows components. Run the scan again to see the updated space.".to_string(),
                    Some(c) => format!("DISM finished with exit code {c}. Nothing else was changed; run the scan again to see the current space."),
                    None => "DISM returned without an exit code.".to_string(),
                };
                (
                    SystemRun { ok, message },
                    exe,
                    params.to_string(),
                )
            }
            other => return Err(format!("Unknown system cleanup action: {other}")),
        };
        append_audit(&serde_json::json!({
            "ts": now_unix(),
            "action": "system",
            "rule": rule_id,
            "exe": exe.to_string_lossy(),
            "params": params,
            "ok": out.ok,
        }));
        Ok(out)
    })
    .await?
}
