//! Curated system-cache cleanup.
//!
//! Everything here is driven by a fixed, allowlisted catalog of rules (`catalog.rs`): each rule
//! resolves its own paths from the user's environment / the owning tool's documented env override,
//! measures them on disk, and — only when the user explicitly confirms — permanently removes the
//! contents of those folders. There is no arbitrary path input anywhere in this crate.
//!
//! `Machine` is injectable so the whole catalog, scanner, previewer and deleter can be unit-tested
//! against a temp directory tree without touching the real user profile.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub mod catalog;
mod fsops;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// Regenerates automatically (shader caches, package caches, old temp files).
    Safe,
    /// Frees space now; apps/models must download or rebuild it on next use.
    Rebuildable,
    /// Microsoft's own maintenance tools, run elevated and permanently.
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleKind {
    /// Permanently delete the contents of the rule's allowlisted roots.
    Cache,
    /// Open Windows Disk Cleanup (elevated).
    Cleanmgr,
    /// Run DISM component-store cleanup (elevated).
    Dism,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideCommand {
    pub label: String,
    pub text: String,
}

/// One cleanup target as shown in the UI. `size` / `count` are measured at scan time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleDto {
    pub id: String,
    pub title: String,
    pub tier: Tier,
    pub kind: RuleKind,
    pub summary: String,
    /// What happens if this is deleted (re-download / slower first launch / permanent).
    pub impact: String,
    /// What winseek is allowed to touch for this rule.
    pub why: String,
    pub docs: String,
    /// Resolved allowlisted roots on this machine (existing ones are included; system rules: empty).
    pub roots: Vec<String>,
    pub size: u64,
    pub count: u64,
    pub available: bool,
    pub commands: Vec<GuideCommand>,
    pub needs_admin: bool,
    /// Exact command the elevated system action runs (system rules only).
    pub action: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupReport {
    pub rules: Vec<RuleDto>,
    pub total_safe: u64,
    pub total_rebuildable: u64,
    pub scanned_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewEntry {
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub files: u64,
    pub modified: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupPreview {
    pub rule_id: String,
    pub entries: Vec<PreviewEntry>,
    pub total: u64,
    pub count: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleResult {
    pub rule_id: String,
    pub title: String,
    /// Bytes of files actually removed.
    pub freed: u64,
    /// Entries (files and links) actually removed.
    pub deleted: u64,
    /// Files that could not be removed because another program had them open.
    pub skipped: u64,
    /// Files/entries that failed for another reason.
    pub errors: u64,
    pub skipped_samples: Vec<String>,
    pub error_samples: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupRun {
    pub results: Vec<RuleResult>,
    pub freed: u64,
    pub disk_free_before: Option<u64>,
    pub disk_free_after: Option<u64>,
    /// `after - before` when both were measured (can be negative: other apps wrote meanwhile).
    pub verified_freed: Option<i64>,
    pub elapsed_ms: u64,
}

/// Internal rule definition (before measuring). Public so tests and the app can inspect the catalog.
#[derive(Debug, Clone)]
pub struct RuleSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub tier: Tier,
    pub kind: RuleKind,
    pub summary: &'static str,
    pub impact: &'static str,
    pub why: &'static str,
    pub docs: &'static str,
    pub roots: Vec<PathBuf>,
    /// Only delete files modified more than this many days ago (user Temp rule).
    pub age_days: Option<u32>,
    pub needs_admin: bool,
    pub commands: Vec<GuideCommand>,
}

#[derive(Debug, Clone, Default)]
pub struct Tools {
    pub py: bool,
    pub python: bool,
    pub npm: bool,
    pub yarn: bool,
    pub pnpm: bool,
    pub dotnet: bool,
    pub hf: bool,
    pub npx: bool,
    pub avdmanager: bool,
    pub gradle: bool,
}

/// The machine view the catalog resolves paths against. Built from the real environment in the
/// app; built from a temp directory in tests.
#[derive(Debug, Clone)]
pub struct Machine {
    pub local_app_data: PathBuf,
    pub user_profile: PathBuf,
    pub temp: PathBuf,
    pub windows_dir: PathBuf,
    /// System drive letter (the drive cleaned by `cleanmgr /d`).
    pub system_drive: char,
    /// Cache-affecting env overrides (PIP_CACHE_DIR, HF_HOME, ...), only when absolute.
    pub overrides: HashMap<String, PathBuf>,
    pub tools: Tools,
    /// Seconds since the Unix epoch; injectable for age-threshold tests.
    pub now_unix: u64,
}

fn env_abs_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn tool_on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let candidates = [
        name.to_string(),
        format!("{name}.exe"),
        format!("{name}.cmd"),
        format!("{name}.bat"),
    ];
    std::env::split_paths(&path).any(|dir| candidates.iter().any(|file| dir.join(file).is_file()))
}

pub fn detect_tools() -> Tools {
    Tools {
        py: tool_on_path("py"),
        python: tool_on_path("python"),
        npm: tool_on_path("npm"),
        yarn: tool_on_path("yarn"),
        pnpm: tool_on_path("pnpm"),
        dotnet: tool_on_path("dotnet"),
        hf: tool_on_path("hf"),
        npx: tool_on_path("npx"),
        avdmanager: tool_on_path("avdmanager"),
        gradle: tool_on_path("gradle"),
    }
}

impl Machine {
    pub fn from_env() -> Result<Machine, String> {
        let local_app_data = env_abs_dir("LOCALAPPDATA")
            .ok_or("LOCALAPPDATA is not set; cannot locate your user caches")?;
        let user_profile = env_abs_dir("USERPROFILE")
            .ok_or("USERPROFILE is not set; cannot locate your user caches")?;
        let temp = env_abs_dir("TEMP").unwrap_or_else(|| local_app_data.join("Temp"));
        let windows_dir = env_abs_dir("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let system_drive = std::env::var("SystemDrive")
            .ok()
            .and_then(|s| s.chars().next())
            .filter(|c| c.is_ascii_alphabetic())
            .unwrap_or('C')
            .to_ascii_uppercase();
        let names = [
            "PIP_CACHE_DIR",
            "NPM_CONFIG_CACHE",
            "YARN_CACHE_FOLDER",
            "HF_HOME",
            "HF_HUB_CACHE",
            "GRADLE_USER_HOME",
            "CARGO_HOME",
            "NUGET_PACKAGES",
            "PLAYWRIGHT_BROWSERS_PATH",
            "ANDROID_AVD_HOME",
            "ANDROID_USER_HOME",
        ];
        let mut overrides = HashMap::new();
        for name in names {
            if let Some(p) = env_abs_dir(name) {
                overrides.insert(name.to_string(), p);
            }
        }
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Ok(Machine {
            local_app_data,
            user_profile,
            temp,
            windows_dir,
            system_drive,
            overrides,
            tools: detect_tools(),
            now_unix,
        })
    }

    /// A machine rooted at `root` with no env overrides — for tests.
    pub fn for_test(root: &Path, tools: Tools, now_unix: u64) -> Machine {
        let local = root.join("AppData").join("Local");
        let profile = root.join("User");
        Machine {
            local_app_data: local.clone(),
            user_profile: profile,
            temp: local.join("Temp"),
            windows_dir: root.join("Windows"),
            system_drive: 'C',
            overrides: HashMap::new(),
            tools,
            now_unix,
        }
    }

    pub fn local(&self, rel: &str) -> PathBuf {
        join_rel(&self.local_app_data, rel)
    }

    pub fn profile(&self, rel: &str) -> PathBuf {
        join_rel(&self.user_profile, rel)
    }

    /// Env override when set (absolute), else the documented default.
    pub fn override_or(&self, name: &str, fallback: PathBuf) -> PathBuf {
        self.overrides
            .get(name)
            .filter(|p| p.is_absolute())
            .cloned()
            .unwrap_or(fallback)
    }
}

fn join_rel(base: &Path, rel: &str) -> PathBuf {
    let mut p = base.to_path_buf();
    for seg in rel.split(['\\', '/']).filter(|s| !s.is_empty()) {
        p.push(seg);
    }
    p
}

fn normal_count(p: &Path) -> usize {
    p.components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count()
}

fn path_key(p: &Path) -> Vec<String> {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

/// True when `root` is `base` itself or one of its ancestors (case-insensitive per component —
/// Windows paths compare case-insensitively, and env overrides may use different casing).
fn same_or_ancestor(root: &Path, base: &Path) -> bool {
    let r = path_key(root);
    let b = path_key(base);
    !r.is_empty() && r.len() <= b.len() && r.iter().zip(b.iter()).all(|(x, y)| x == y)
}

/// A root is safe only if it is absolute and never the profile / local app data / temp / Windows
/// folder themselves or one of their ancestors. Catalog roots are built from fixed subpaths, so
/// this catches coding mistakes and hostile env overrides before anything is deleted.
pub fn is_safe_root(root: &Path, m: &Machine) -> bool {
    if !root.is_absolute() || normal_count(root) == 0 {
        return false;
    }
    // The user Temp folder itself is a valid rule root (the Temp rule only removes files older
    // than 7 days); profile / local app data / Windows are never valid cleanup roots.
    let protected = [
        m.user_profile.as_path(),
        m.local_app_data.as_path(),
        m.windows_dir.as_path(),
    ];
    for base in protected {
        if same_or_ancestor(root, base) {
            return false;
        }
    }
    // Never a drive root itself (C:\).
    !root
        .components()
        .all(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
}

/// Build the UI view of one catalog rule with the given measured size / file count. Every
/// entry point (`scan`, `catalog_view`, `measure_rule`) goes through here so the DTO fields can
/// never drift between the full scan and the progressive per-rule scan.
fn rule_dto(spec: &RuleSpec, m: &Machine, size: u64, count: u64) -> RuleDto {
    let roots: Vec<String> = spec
        .roots
        .iter()
        .filter(|r| r.exists())
        .map(|r| r.to_string_lossy().into_owned())
        .collect();
    let available = match spec.kind {
        RuleKind::Cache => size > 0 || !roots.is_empty(),
        _ => true,
    };
    RuleDto {
        id: spec.id.to_string(),
        title: spec.title.to_string(),
        tier: spec.tier,
        kind: spec.kind,
        summary: spec.summary.to_string(),
        impact: spec.impact.to_string(),
        why: spec.why.to_string(),
        docs: spec.docs.to_string(),
        roots,
        size,
        count,
        available,
        commands: spec.commands.clone(),
        needs_admin: spec.needs_admin,
        action: match spec.kind {
            RuleKind::Cleanmgr => Some(format!("cleanmgr.exe /d {}:", m.system_drive)),
            RuleKind::Dism => {
                Some("Dism.exe /Online /Cleanup-Image /StartComponentCleanup".to_string())
            }
            RuleKind::Cache => None,
        },
    }
}

/// The whole catalog as UI metadata without measuring any cache folder (sizes stay 0). The UI
/// renders this immediately, then fills each row as `measure_rule` finishes.
pub fn catalog_view(m: &Machine) -> Vec<RuleDto> {
    catalog::catalog(m)
        .iter()
        .map(|spec| rule_dto(spec, m, 0, 0))
        .collect()
}

/// Measure one rule (read-only) and return its complete UI DTO. Unknown ids are rejected.
pub fn measure_rule(rule_id: &str, m: &Machine) -> Result<RuleDto, String> {
    let specs = catalog::catalog(m);
    let spec = specs
        .iter()
        .find(|r| r.id == rule_id)
        .ok_or_else(|| format!("Unknown cleanup rule: {rule_id}"))?;
    let (size, count) = fsops::rule_stats(spec, m);
    Ok(rule_dto(spec, m, size, count))
}

/// Measure every rule and return the UI report.
pub fn scan(m: &Machine) -> CleanupReport {
    let started = std::time::Instant::now();
    let specs = catalog::catalog(m);
    // Rules are independent folders: measure them in parallel (scoped threads, no extra deps).
    // The biggest dev caches hold 100k+ files, so sequential walking made the first scan slow.
    let stats: Vec<(u64, u64)> = std::thread::scope(|scope| {
        let handles: Vec<_> = specs
            .iter()
            .map(|spec| scope.spawn(|| fsops::rule_stats(spec, m)))
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| {
                    eprintln!("cleanup: a scan worker panicked; that rule is reported empty");
                    (0, 0)
                })
            })
            .collect()
    });
    let mut rules = Vec::with_capacity(specs.len());
    let mut total_safe = 0u64;
    let mut total_rebuildable = 0u64;
    for (spec, (size, count)) in specs.iter().zip(stats) {
        if spec.kind == RuleKind::Cache {
            match spec.tier {
                Tier::Safe => total_safe += size,
                Tier::Rebuildable => total_rebuildable += size,
                Tier::System => {}
            }
        }
        rules.push(rule_dto(spec, m, size, count));
    }
    CleanupReport {
        rules,
        total_safe,
        total_rebuildable,
        scanned_ms: started.elapsed().as_millis() as u64,
    }
}

/// Exact contents a cache rule would delete right now (capped at `limit` entries for the UI).
pub fn preview(rule_id: &str, m: &Machine, limit: usize) -> Result<CleanupPreview, String> {
    let specs = catalog::catalog(m);
    let spec = specs
        .iter()
        .find(|r| r.id == rule_id)
        .ok_or_else(|| format!("Unknown cleanup rule: {rule_id}"))?;
    if spec.kind != RuleKind::Cache {
        return Ok(CleanupPreview {
            rule_id: rule_id.to_string(),
            entries: Vec::new(),
            total: 0,
            count: 0,
            truncated: false,
        });
    }
    Ok(fsops::rule_preview(spec, m, limit))
}

/// Permanently delete the contents of the selected cache rules. System rules are rejected here
/// (they are launched explicitly through `cleanup_run_system`).
pub fn delete_rules(rule_ids: &[String], m: &Machine) -> Result<CleanupRun, String> {
    if rule_ids.is_empty() {
        return Err("No cleanup categories selected".into());
    }
    let started = std::time::Instant::now();
    let specs = catalog::catalog(m);
    let mut unique: Vec<&String> = Vec::new();
    for id in rule_ids {
        if !unique.contains(&id) {
            unique.push(id);
        }
    }
    let mut results = Vec::new();
    let mut freed = 0u64;
    for id in unique {
        let spec = specs
            .iter()
            .find(|r| r.id == id.as_str())
            .ok_or_else(|| format!("Unknown cleanup rule: {id}"))?;
        if spec.kind != RuleKind::Cache {
            return Err(format!(
                "\"{}\" runs a Windows system tool and must be started from its own action",
                spec.title
            ));
        }
        let outcome = fsops::delete_rule(spec, m);
        freed += outcome.freed;
        results.push(RuleResult {
            rule_id: spec.id.to_string(),
            title: spec.title.to_string(),
            freed: outcome.freed,
            deleted: outcome.deleted,
            skipped: outcome.skipped,
            errors: outcome.errors,
            skipped_samples: outcome.skipped_samples,
            error_samples: outcome.error_samples,
        });
    }
    Ok(CleanupRun {
        results,
        freed,
        disk_free_before: None,
        disk_free_after: None,
        verified_freed: None,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests;
