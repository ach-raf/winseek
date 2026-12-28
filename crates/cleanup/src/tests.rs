use super::catalog::catalog;
use super::fsops::delete_rule;
use super::*;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

fn write(p: &Path, bytes: &[u8]) {
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, bytes).unwrap();
}

fn machine(root: &Path) -> Machine {
    Machine::for_test(root, Tools::default(), 1_800_000_000)
}

fn rule<'a>(report: &'a CleanupReport, id: &str) -> &'a RuleDto {
    report.rules.iter().find(|r| r.id == id).unwrap()
}

#[test]
fn catalog_ids_are_unique_and_roots_are_safe() {
    let dir = tempfile::tempdir().unwrap();
    let m = machine(dir.path());
    let specs = catalog(&m);
    let mut ids: Vec<&str> = specs.iter().map(|s| s.id).collect();
    ids.sort_unstable();
    let before = ids.len();
    ids.dedup();
    assert_eq!(before, ids.len(), "duplicate rule id");
    assert!(specs.len() >= 20);

    for s in &specs {
        assert!(!s.title.is_empty());
        assert!(!s.summary.is_empty());
        assert!(!s.impact.is_empty());
        assert!(!s.why.is_empty());
        assert!(s.docs.starts_with("https://"), "{} docs", s.id);
        assert!(!s.commands.is_empty(), "{} has no guide commands", s.id);
        for c in &s.commands {
            assert!(!c.label.is_empty() && !c.text.is_empty(), "{}", s.id);
        }
        match s.kind {
            RuleKind::Cache => {
                assert!(!s.roots.is_empty(), "{} has no roots", s.id);
                assert!(!s.needs_admin);
                for r in &s.roots {
                    assert!(
                        is_safe_root(r, &m),
                        "{} root is unsafe: {}",
                        s.id,
                        r.display()
                    );
                    let under_base = r.starts_with(&m.local_app_data)
                        || r.starts_with(&m.user_profile)
                        || r.starts_with(&m.temp);
                    assert!(
                        under_base,
                        "{} root escaped its base: {}",
                        s.id,
                        r.display()
                    );
                }
            }
            RuleKind::Cleanmgr | RuleKind::Dism => {
                assert!(s.needs_admin);
                assert!(s.roots.is_empty());
            }
        }
    }
}

#[test]
fn scan_on_empty_machine_marks_only_system_rules_available() {
    let dir = tempfile::tempdir().unwrap();
    let m = machine(dir.path());
    let report = scan(&m);
    assert_eq!(report.total_safe, 0);
    assert_eq!(report.total_rebuildable, 0);
    for r in &report.rules {
        match r.kind {
            RuleKind::Cache => assert!(!r.available, "{} should be absent", r.id),
            _ => assert!(r.available),
        }
    }
    let cleanmgr = rule(&report, "windows-cleanmgr");
    assert!(cleanmgr.needs_admin);
    assert_eq!(cleanmgr.action.as_deref(), Some("cleanmgr.exe /d C:"));
    let dism = rule(&report, "winsxs-dism");
    assert!(dism.needs_admin);
    assert_eq!(
        dism.action.as_deref(),
        Some("Dism.exe /Online /Cleanup-Image /StartComponentCleanup")
    );
    assert!(rule(&report, "nvidia-dxcache").action.is_none());
}

/// Read-only smoke test against the real user profile (run with `--ignored --nocapture` to see
/// what the catalog finds on this machine). Never deletes anything.
#[test]
#[ignore]
fn smoke_real_machine_scan() {
    let m = Machine::from_env().unwrap();
    let started = std::time::Instant::now();
    let report = scan(&m);
    eprintln!(
        "real scan: {} rules in {:?} — safe {} B, rebuildable {} B",
        report.rules.len(),
        started.elapsed(),
        report.total_safe,
        report.total_rebuildable
    );
    for r in &report.rules {
        if r.available && (r.kind != RuleKind::Cache || r.size > 100 * 1024 * 1024) {
            eprintln!(
                "  {:<22} {:<11} {:>10} B  {:>8} files  roots={}",
                r.id,
                format!("{:?}", r.tier).to_lowercase(),
                r.size,
                r.count,
                r.roots.len()
            );
        }
    }
    assert!(report.rules.iter().any(|r| r.id == "temp"));
    assert!(rule(&report, "windows-cleanmgr").available);
}

#[test]
fn scan_measures_cache_sizes_and_counts() {
    let dir = tempfile::tempdir().unwrap();
    let m = machine(dir.path());
    write(&m.local("NVIDIA\\DXCache\\a.bin"), &[7u8; 2000]);
    write(&m.profile(".cache\\lm-studio\\models\\m.bin"), &[1u8; 1000]);
    write(&m.profile(".cache\\lm-studio\\tiny.txt"), b"12");
    write(&m.profile("Documents\\thesis.docx"), b"keep me");

    let report = scan(&m);
    let nv = rule(&report, "nvidia-dxcache");
    assert_eq!((nv.size, nv.count, nv.available), (2000, 1, true));
    let lm = rule(&report, "lm-studio");
    assert_eq!((lm.size, lm.count, lm.available), (1002, 2, true));
    assert_eq!(report.total_safe, 2000);
    assert_eq!(report.total_rebuildable, 1002);
    // The document is never part of any rule root.
    assert!(!report
        .rules
        .iter()
        .any(|r| r.roots.iter().any(|p| p.contains("thesis"))));
}

#[test]
fn catalog_view_is_metadata_only_and_measure_rule_matches_scan() {
    let dir = tempfile::tempdir().unwrap();
    let m = machine(dir.path());
    write(&m.local("NVIDIA\\DXCache\\a.bin"), &[7u8; 2000]);
    write(&m.profile(".cache\\lm-studio\\models\\m.bin"), &[1u8; 1000]);

    let full = scan(&m);
    let catalog = catalog_view(&m);
    assert_eq!(catalog.len(), full.rules.len());
    for (meta, scanned) in catalog.iter().zip(&full.rules) {
        assert_eq!(meta.id, scanned.id);
        assert_eq!(meta.tier, scanned.tier);
        assert_eq!(meta.kind, scanned.kind);
        assert_eq!(meta.title, scanned.title);
        assert_eq!(meta.summary, scanned.summary);
        assert_eq!(meta.impact, scanned.impact);
        assert_eq!(meta.why, scanned.why);
        assert_eq!(meta.docs, scanned.docs);
        assert_eq!(meta.roots, scanned.roots);
        assert_eq!(meta.commands, scanned.commands);
        assert_eq!(meta.needs_admin, scanned.needs_admin);
        assert_eq!(meta.action, scanned.action);
        if meta.kind == RuleKind::Cache {
            assert_eq!(
                (meta.size, meta.count),
                (0, 0),
                "{} must not be measured in the catalog view",
                meta.id
            );
        }
        assert_eq!(
            measure_rule(&meta.id, &m).unwrap(),
            *scanned,
            "{} per-rule measurement differs from the full scan",
            meta.id
        );
    }
    let nv = measure_rule("nvidia-dxcache", &m).unwrap();
    assert_eq!((nv.size, nv.count, nv.available), (2000, 1, true));
    let lm = measure_rule("lm-studio", &m).unwrap();
    assert_eq!((lm.size, lm.count, lm.available), (1000, 1, true));
    let empty = measure_rule("gradle-caches", &m).unwrap();
    assert_eq!((empty.size, empty.count, empty.available), (0, 0, false));
    assert!(measure_rule("no-such-rule", &m).is_err());
}

#[test]
fn env_override_redirects_rule_root() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = machine(dir.path());
    let custom = dir.path().join("custom-pip");
    write(&custom.join("wheel.whl"), &[3u8; 500]);
    m.overrides.insert("PIP_CACHE_DIR".into(), custom.clone());

    let specs = catalog(&m);
    let pip = specs.iter().find(|s| s.id == "pip-cache").unwrap();
    assert_eq!(pip.roots, vec![custom.clone()]);
    let report = scan(&m);
    assert_eq!(rule(&report, "pip-cache").size, 500);
    let pv = preview("pip-cache", &m, 50).unwrap();
    assert_eq!(pv.total, 500);
    assert_eq!(pv.entries.len(), 1);
    assert!(pv.entries[0].path.ends_with("wheel.whl"));
    // Guide commands use the resolved override path, not the default.
    assert!(pip.commands.iter().any(|c| c.text.contains("custom-pip")));
}

#[test]
fn preview_lists_biggest_children_and_truncates() {
    let dir = tempfile::tempdir().unwrap();
    let m = machine(dir.path());
    write(&m.profile(".cache\\torch\\small.bin"), &[1u8; 100]);
    write(&m.profile(".cache\\torch\\big.bin"), &[2u8; 900]);
    write(&m.profile(".cache\\torch\\sub\\nested.bin"), &[3u8; 200]);

    let pv = preview("cache-torch", &m, 2).unwrap();
    assert_eq!(pv.total, 1200);
    assert_eq!(pv.count, 3);
    assert!(pv.truncated);
    assert_eq!(pv.entries.len(), 2);
    assert!(pv.entries[0].path.ends_with("big.bin"));
    assert!(pv.entries[1].path.ends_with("sub"));
    assert!(pv.entries[1].is_dir);
    assert_eq!(pv.entries[1].files, 1);

    let full = preview("cache-torch", &m, 50).unwrap();
    assert!(!full.truncated);
    assert_eq!(full.entries.len(), 3);
}

#[test]
fn preview_temp_lists_only_old_files() {
    let dir = tempfile::tempdir().unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let m = Machine::for_test(dir.path(), Tools::default(), now);
    let old = m.temp.join("old.tmp");
    write(&old, &[1u8; 400]);
    let old_time = SystemTime::now() - std::time::Duration::from_secs(10 * 86_400);
    fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(old_time))
        .unwrap();
    write(&m.temp.join("fresh.tmp"), b"new");

    let pv = preview("temp", &m, 100).unwrap();
    assert_eq!(pv.total, 400);
    assert_eq!(pv.count, 1);
    assert_eq!(pv.entries.len(), 1);
    assert!(pv.entries[0].path.ends_with("old.tmp"));
}

#[test]
fn delete_removes_only_selected_rule_contents() {
    let dir = tempfile::tempdir().unwrap();
    let m = machine(dir.path());
    let model = m.profile(".cache\\lm-studio\\models\\m.bin");
    let keep_cache = m.profile(".cache\\other\\keep.txt");
    let keep_doc = m.profile("Documents\\keep.txt");
    write(&model, &[1u8; 1000]);
    write(&keep_cache, b"other cache");
    write(&keep_doc, b"my document");

    let run = delete_rules(&["lm-studio".into()], &m).unwrap();
    assert_eq!(run.freed, 1000);
    assert_eq!(run.results.len(), 1);
    assert_eq!(run.results[0].deleted, 1);
    assert_eq!(run.results[0].skipped, 0);
    assert_eq!(run.results[0].errors, 0);
    assert!(!model.exists());
    assert!(
        m.profile(".cache\\lm-studio").exists(),
        "root folder itself stays"
    );
    assert!(keep_cache.exists(), "sibling cache untouched");
    assert!(keep_doc.exists(), "user file untouched");
}

#[test]
fn delete_batches_dedupes_and_ignores_unknown_rules() {
    let dir = tempfile::tempdir().unwrap();
    let m = machine(dir.path());
    write(&m.profile(".cache\\clip\\a.bin"), &[0u8; 300]);
    write(&m.profile(".cache\\torch\\b.bin"), &[0u8; 200]);
    let run = delete_rules(
        &[
            "cache-clip".into(),
            "cache-torch".into(),
            "cache-clip".into(),
        ],
        &m,
    )
    .unwrap();
    assert_eq!(run.results.len(), 2);
    assert_eq!(run.freed, 500);

    let err = delete_rules(&["nope".into()], &m).unwrap_err();
    assert!(err.contains("Unknown cleanup rule"));
    let err = delete_rules(&["winsxs-dism".into()], &m).unwrap_err();
    assert!(err.contains("system tool"));
    assert!(delete_rules(&[], &m).is_err());
}

#[test]
fn delete_temp_removes_old_files_and_empty_dirs_but_keeps_fresh() {
    let dir = tempfile::tempdir().unwrap();
    let now_u = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let m = Machine::for_test(dir.path(), Tools::default(), now_u);
    let old_file = m.temp.join("old.tmp");
    let old_nested = m.temp.join("olddir\\nested.tmp");
    let fresh = m.temp.join("fresh.tmp");
    write(&old_file, &[1u8; 100]);
    write(&old_nested, &[2u8; 200]);
    write(&fresh, b"fresh");
    let old_time = SystemTime::now() - std::time::Duration::from_secs(10 * 86_400);
    for p in [&old_file, &old_nested] {
        fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(old_time))
            .unwrap();
    }

    let report = scan(&m);
    assert_eq!(rule(&report, "temp").size, 300);
    assert_eq!(rule(&report, "temp").count, 2);

    let run = delete_rules(&["temp".into()], &m).unwrap();
    assert_eq!(run.freed, 300);
    assert!(!old_file.exists());
    assert!(!old_nested.exists());
    assert!(!m.temp.join("olddir").exists(), "emptied folder removed");
    assert!(fresh.exists(), "recent file kept");
    assert!(m.temp.exists());
}

#[test]
fn delete_refuses_profile_root_and_unsafe_roots() {
    let dir = tempfile::tempdir().unwrap();
    let m = machine(dir.path());
    let doc = m.profile("Documents\\important.txt");
    write(&doc, b"do not delete");

    let evil = RuleSpec {
        id: "evil",
        title: "Evil",
        tier: Tier::Safe,
        kind: RuleKind::Cache,
        summary: "",
        impact: "",
        why: "",
        docs: "",
        roots: vec![m.user_profile.clone()],
        age_days: None,
        needs_admin: false,
        commands: vec![],
    };
    let out = delete_rule(&evil, &m);
    assert_eq!(out.deleted, 0);
    assert!(out.errors > 0);
    assert!(out.freed == 0);
    assert!(doc.exists(), "profile root must never be cleaned");
    assert!(!is_safe_root(&m.user_profile, &m));
    assert!(!is_safe_root(&m.local_app_data, &m));
    assert!(!is_safe_root(Path::new(r"C:\"), &m));
    // Case-insensitive on Windows: an override with different casing is still the profile root.
    let upper = PathBuf::from(m.user_profile.to_string_lossy().to_uppercase());
    assert!(!is_safe_root(&upper, &m));
    // A dedicated folder under Temp is valid (the Temp rule cleans old files there).
    assert!(is_safe_root(&m.temp, &m));
}

#[test]
fn delete_survives_readonly_files() {
    let dir = tempfile::tempdir().unwrap();
    let m = machine(dir.path());
    let f = m.profile(".cache\\whisper\\ro.bin");
    write(&f, &[9u8; 250]);
    let mut perms = fs::metadata(&f).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&f, perms).unwrap();

    let run = delete_rules(&["cache-whisper".into()], &m).unwrap();
    assert_eq!(run.freed, 250);
    assert_eq!(run.results[0].deleted, 1);
    assert!(!f.exists());
}
