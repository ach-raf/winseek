//! "Check for updates" — manual only, never automatic.
//!
//! The user clicks the button in Settings › Updates. winseek asks GitHub for the public releases
//! list; when the newest release is newer than this build it says so and offers to download its
//! installer. Nothing is downloaded until the user says so, and the installer only runs when the
//! user asks: winseek verifies the download against the release's published SHA-256, starts the
//! installer (Windows asks for permission), and exits so it can replace the app's files. The
//! installer starts winseek again when it is done.
//!
//! The request is a plain anonymous GET of the public releases list: no version, no machine or
//! user id, a generic User-Agent. GitHub of course sees the IP address, like any web request.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};

const API: &str = "https://api.github.com/repos/ach-raf/winseek/releases?per_page=10";
const PAGE_PREFIX: &str = "https://github.com/ach-raf/winseek/";
const RELEASES_PAGE: &str = "https://github.com/ach-raf/winseek/releases";
const UA: &str = "winseek-update-check";
/// One progress event per read chunk is plenty for a ~10 MB installer.
const CHUNK: usize = 64 * 1024;
/// True while a download/install runs: a second click must not start a parallel one.
static INSTALLING: AtomicBool = AtomicBool::new(false);

/// `v0.2.19`, `0.2.19-beta.1`, `0.3` -> a semver Version. A pre-release orders BELOW its
/// release (0.3.0-beta.1 < 0.3.0), so a beta build is told about the final 0.3.0 — the old
/// tuple compare called them equal and never notified.
pub fn parse_version(s: &str) -> Option<semver::Version> {
    let t = s.trim().trim_start_matches(['v', 'V']);
    // Two-part tags like `0.3` (or a bare `2`) are padded: semver demands three numbers.
    // The pre-release / build suffix (if any) rides along unchanged.
    let (core, suffix) = match t.find(['-', '+']) {
        Some(i) => (&t[..i], &t[i..]),
        None => (t, ""),
    };
    let padded = match core.split('.').count() {
        1 => format!("{core}.0.0"),
        2 => format!("{core}.0"),
        3 => core.to_string(),
        _ => return None, // four-part tags never parsed
    };
    semver::Version::parse(&format!("{padded}{suffix}")).ok()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// The installer attached to a release. `bytes` is GitHub's own size for the asset: the download
/// must be exactly that long before anything is run.
#[derive(Debug, Clone, PartialEq)]
struct Asset {
    name: String,
    url: String,
    bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: semver::Version,
    pub tag: String,
    /// The release page on GitHub (never a URL from the payload that points elsewhere).
    pub url: String,
    installer: Option<Asset>,
    /// The `<installer>.sha256` asset the release workflow publishes beside the installer.
    checksum_url: Option<String>,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    browser_download_url: String,
}

/// Highest-versioned non-draft release in a GitHub releases list, with the Windows installer and
/// its checksum when the release carries them. URLs are only trusted when they point at this
/// project; anything else falls back to the generic releases page and offers no installer.
pub fn pick_release(body: &str) -> Option<Release> {
    let list: Vec<GhRelease> = serde_json::from_str(body).ok()?;
    let best = list
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| parse_version(&r.tag_name).map(|v| (v, r)))
        .max_by(|a, b| a.0.cmp(&b.0))?
        .1;
    let url = if best.html_url.starts_with(PAGE_PREFIX) {
        best.html_url
    } else {
        RELEASES_PAGE.to_string()
    };
    // The NSIS setup exe; x64 first if a release ever ships more than one.
    let mut setups: Vec<&GhAsset> = best
        .assets
        .iter()
        .filter(|a| {
            a.name.to_ascii_lowercase().ends_with("-setup.exe")
                && a.browser_download_url.starts_with(PAGE_PREFIX)
        })
        .collect();
    setups.sort_by_key(|a| !a.name.to_ascii_lowercase().contains("x64"));
    let installer = setups.first().map(|a| Asset {
        name: a.name.clone(),
        url: a.browser_download_url.clone(),
        bytes: a.size,
    });
    let checksum_url = installer.as_ref().and_then(|i| {
        let want = format!("{}.sha256", i.name);
        best.assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&want))
            .filter(|a| a.browser_download_url.starts_with(PAGE_PREFIX))
            .map(|a| a.browser_download_url.clone())
    });
    Some(Release {
        version: parse_version(&best.tag_name)?,
        tag: best.tag_name,
        url,
        installer,
        checksum_url,
    })
}

fn agent(timeout: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(timeout)
        .build()
        .into()
}

fn fetch() -> Result<Release, String> {
    let body = agent(Some(Duration::from_secs(20)))
        .get(API)
        .header("User-Agent", UA)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("could not reach the release list ({e})"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("could not read the release list ({e})"))?;
    pick_release(&body).ok_or_else(|| "the release list has no usable release".to_string())
}

/// The first token of a `.sha256` file, lower-cased. Anything that is not 64 hex digits is not a
/// checksum.
fn parse_checksum(text: &str) -> Option<String> {
    let first = text.split_whitespace().next()?;
    (first.len() == 64 && first.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| first.to_ascii_lowercase())
}

fn fetch_checksum(url: &str) -> Result<String, String> {
    let text = agent(Some(Duration::from_secs(20)))
        .get(url)
        .header("User-Agent", UA)
        .call()
        .map_err(|e| format!("could not read the installer checksum ({e})"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("could not read the installer checksum ({e})"))?;
    parse_checksum(&text).ok_or_else(|| format!("{url} does not hold a SHA-256 checksum"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What the UI shows after a check.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    /// The release version, without the leading `v` (e.g. `0.5.0`).
    pub version: String,
    /// The release page, for the release notes / a manual download.
    pub page: String,
    /// The installer's size in bytes (0 when the release has no Windows installer).
    pub bytes: u64,
    /// False when the release carries no installer we can run (the release page is the way in).
    pub installable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckResult {
    pub current: String,
    pub update: Option<UpdateInfo>,
}

/// Download / verify / launch steps the row shows while they run.
#[derive(Debug, Clone, Serialize)]
struct Progress {
    /// `download` | `verify` | `launch`
    phase: &'static str,
    got: u64,
    total: u64,
}

fn info(r: &Release) -> UpdateInfo {
    UpdateInfo {
        version: r.version.to_string(),
        page: r.url.clone(),
        bytes: r.installer.as_ref().map_or(0, |a| a.bytes),
        installable: r.installer.is_some(),
    }
}

fn check(current: &str) -> Result<Option<UpdateInfo>, String> {
    let r = fetch()?;
    // A build whose own version does not parse would make every comparison a silent "no", so it
    // is an error here instead.
    parse_version(current)
        .ok_or_else(|| format!("this build's version does not parse: {current}"))?;
    if !is_newer(&r.tag, current) {
        eprintln!(
            "winseek: update check: {} is the newest release; this build is {current}",
            r.tag
        );
        return Ok(None);
    }
    eprintln!(
        "winseek: update check: {} is available ({}, installer {} bytes); this build is {current}",
        r.tag,
        if r.installer.is_some() {
            "installable"
        } else {
            "no installer attached"
        },
        r.installer.as_ref().map_or(0, |a| a.bytes)
    );
    Ok(Some(info(&r)))
}

fn download_dir() -> Option<PathBuf> {
    crate::tier1::data_root().map(|d| d.join("updates"))
}

/// One installer at a time: a leftover from an earlier attempt is never reused or run.
fn clear_downloads(dir: &Path) -> Result<(), String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("cannot read {} ({e})", dir.display())),
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let ours = p
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| x.eq_ignore_ascii_case("exe") || x.eq_ignore_ascii_case("tmp"));
        if !ours {
            continue;
        }
        if let Err(e) = std::fs::remove_file(&p) {
            eprintln!("winseek: could not remove {} ({e})", p.display());
        }
    }
    Ok(())
}

/// Download the installer into memory, checking its size and SHA-256 on the way in. Nothing is
/// written to disk until both match, so a failed download never leaves a runnable file behind.
/// `emit` is the row's progress feed (a no-op in tests).
fn download(emit: &dyn Fn(Progress), asset: &Asset, want_sha: &str) -> Result<Vec<u8>, String> {
    // No global timeout: the body IS the download. A dead connection is caught by the per-read
    // receive timeout instead.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(None)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .build()
        .into();
    let mut resp = agent
        .get(&asset.url)
        .header("User-Agent", UA)
        .call()
        .map_err(|e| format!("could not download the installer ({e})"))?;
    let total = resp.body().content_length().unwrap_or(asset.bytes);
    let mut buf: Vec<u8> = Vec::with_capacity(asset.bytes as usize);
    let mut chunk = vec![0u8; CHUNK];
    let mut reader = resp.body_mut().as_reader();
    loop {
        let n = reader
            .read(&mut chunk)
            .map_err(|e| format!("could not read the installer download ({e})"))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        // A body larger than the release says it is gets cut here, not buffered to death.
        if buf.len() as u64 > asset.bytes {
            return Err(format!(
                "the installer download is longer than the release says ({} > {} bytes)",
                buf.len(),
                asset.bytes
            ));
        }
        emit(Progress {
            phase: "download",
            got: buf.len() as u64,
            total: total.max(asset.bytes),
        });
    }
    if buf.len() as u64 != asset.bytes {
        return Err(format!(
            "the installer download is {} bytes, the release says {}",
            buf.len(),
            asset.bytes
        ));
    }
    emit(Progress {
        phase: "verify",
        got: buf.len() as u64,
        total: buf.len() as u64,
    });
    let sha = hex(&Sha256::digest(&buf));
    if sha != want_sha {
        return Err(format!(
            "the installer failed its SHA-256 check ({sha} instead of {want_sha}); nothing was run"
        ));
    }
    Ok(buf)
}

/// Hand the verified installer to Windows. The NSIS installer is per-machine
/// (`RequestExecutionLevel admin`), so ShellExecute is what raises the UAC prompt — the app itself
/// keeps running as the ordinary user.
///
/// `/P` passive (one progress bar, one UAC prompt), `/UPDATE` an upgrade rather than a fresh
/// install, `/R` start winseek again when the installer is done.
#[cfg(windows)]
fn launch_installer(exe: &Path) -> Result<(), String> {
    use windows::core::{w, HSTRING};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from("/P /UPDATE /R");
    let r = unsafe { ShellExecuteW(None, w!("open"), &file, &params, None, SW_SHOWNORMAL) };
    // ShellExecute's HINSTANCE is only a success code: > 32 started, <= 32 is the error.
    let code = r.0 as isize;
    if code <= 32 {
        return Err(format!(
            "the installer did not start (Windows returned {code}); it was not run"
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch_installer(_exe: &Path) -> Result<(), String> {
    Err("updates are Windows-only".to_string())
}

fn install(app: &AppHandle, wanted: &str) -> Result<(), String> {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("an update is already downloading".to_string());
    }
    // The flag is cleared on every early return; the process exits on success, so it never
    // matters there.
    let result = install_inner(app, wanted);
    INSTALLING.store(false, Ordering::SeqCst);
    result
}

fn install_inner(app: &AppHandle, wanted: &str) -> Result<(), String> {
    // Never trust the version string from the UI on its own: the release list is read again and
    // every URL comes from GitHub, so a stale or hand-made request cannot point the download
    // somewhere else, and a release replaced since the check is noticed here.
    let r = fetch()?;
    let wanted_v = parse_version(wanted).ok_or_else(|| format!("not a version: {wanted}"))?;
    if r.version != wanted_v {
        return Err(format!(
            "the newest release is now {} — check again",
            r.version
        ));
    }
    let asset = r
        .installer
        .clone()
        .ok_or("this release has no Windows installer attached")?;
    let sha_url = r
        .checksum_url
        .clone()
        .ok_or("this release has no SHA-256 checksum beside its installer")?;
    let want_sha = fetch_checksum(&sha_url)?;
    let dir = download_dir().ok_or("no %LOCALAPPDATA% to download into")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    clear_downloads(&dir)?;

    eprintln!(
        "winseek: downloading {} ({} bytes) from {}",
        asset.name, asset.bytes, asset.url
    );
    let buf = download(
        &|p| {
            let _ = app.emit("update-progress", p);
        },
        &asset,
        &want_sha,
    )?;
    let exe = dir.join(&asset.name);
    let tmp = dir.join(format!("{}.tmp", asset.name));
    std::fs::write(&tmp, &buf).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &exe).map_err(|e| format!("install {}: {e}", exe.display()))?;
    eprintln!(
        "winseek: verified {} (sha256 {want_sha}) at {}",
        asset.name,
        exe.display()
    );

    let _ = app.emit(
        "update-progress",
        Progress {
            phase: "launch",
            got: 1,
            total: 1,
        },
    );
    launch_installer(&exe)?;
    eprintln!("winseek: installer started; exiting so it can replace this build");
    // The installer overwrites this build's files: get out of its way before it starts copying,
    // exactly as the official Tauri updater does. `/R` brings winseek back when it is done.
    std::process::exit(0);
}

/// "Check now": the only way an update is ever looked for. Nothing calls this on its own.
#[tauri::command]
pub async fn updates_check(app: AppHandle) -> Result<CheckResult, String> {
    let current = app.package_info().version.to_string();
    let c = current.clone();
    let update = crate::commands::blocking(move || check(&c)).await??;
    Ok(CheckResult { current, update })
}

/// "Download and install": the user's decision, made after the offer. Verifies the download and
/// starts the installer; on success this process exits (the installer restarts winseek).
#[tauri::command]
pub async fn updates_install(app: AppHandle, version: String) -> Result<(), String> {
    let a = app.clone();
    crate::commands::blocking(move || install(&a, &version)).await?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release_json(tag: &str, extra_assets: &str) -> String {
        format!(
            r#""tag_name":"{tag}","html_url":"https://github.com/ach-raf/winseek/releases/tag/{tag}",
               "draft":false,"assets":[{{"name":"winseek_0.4.1_x64-setup.exe","size":1234,
               "browser_download_url":"https://github.com/ach-raf/winseek/releases/download/{tag}/winseek_0.4.1_x64-setup.exe"}},
               {{"name":"winseek_0.4.1_x64-setup.exe.sha256","size":80,
               "browser_download_url":"https://github.com/ach-raf/winseek/releases/download/{tag}/winseek_0.4.1_x64-setup.exe.sha256"}}{extra_assets}]"#
        )
    }

    #[test]
    fn versions_parse_and_compare() {
        assert_eq!(
            parse_version("v0.2.19"),
            Some(semver::Version::new(0, 2, 19))
        );
        assert_eq!(parse_version("0.3"), Some(semver::Version::new(0, 3, 0)));
        // A pre-release orders below its release...
        let rc = parse_version("1.0.0-rc.1").unwrap();
        assert!(rc < semver::Version::new(1, 0, 0));
        // ...which is the whole point: a build on 0.3.0-beta.1 must be told about 0.3.0
        // (the old tuple compare called them equal and never notified).
        assert!(is_newer("0.3.0", "0.3.0-beta.1"));
        assert!(!is_newer("0.3.0-beta.1", "0.3.0"));
        assert_eq!(parse_version("nightly"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert!(is_newer("v0.2.19", "0.2.18"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("0.2.18", "0.2.18"));
        assert!(!is_newer("0.2.17", "0.2.18"));
        assert!(!is_newer("junk", "0.2.18"));
    }

    #[test]
    fn picks_the_highest_non_draft_release_and_its_installer() {
        let body = format!(
            r#"[{{{}}},
                {{"tag_name":"v0.9.0","html_url":"https://github.com/ach-raf/winseek/releases/tag/v0.9.0","draft":true,"assets":[]}},
                {{"tag_name":"nightly","html_url":"https://github.com/x","draft":false,"assets":[]}}]"#,
            release_json("v0.4.1", "")
        );
        let r = pick_release(&body).unwrap();
        assert_eq!(r.tag, "v0.4.1");
        assert_eq!(
            r.url,
            "https://github.com/ach-raf/winseek/releases/tag/v0.4.1"
        );
        let a = r.installer.expect("the setup exe is picked");
        assert_eq!(a.name, "winseek_0.4.1_x64-setup.exe");
        assert_eq!(a.bytes, 1234);
        assert!(r.checksum_url.unwrap().ends_with("-setup.exe.sha256"));
    }

    #[test]
    fn a_release_without_an_installer_is_still_reported() {
        let body = r#"[{"tag_name":"v0.5.0","html_url":"https://github.com/ach-raf/winseek/releases/tag/v0.5.0","draft":false}]"#;
        let r = pick_release(body).unwrap();
        assert_eq!(r.version, semver::Version::new(0, 5, 0));
        assert!(r.installer.is_none() && r.checksum_url.is_none());
    }

    #[test]
    fn a_foreign_url_is_replaced_and_never_downloaded() {
        let body = r#"[{"tag_name":"v9.0.0","html_url":"https://evil.example/x","draft":false,
            "assets":[{"name":"winseek_9_x64-setup.exe","size":10,
            "browser_download_url":"https://evil.example/setup.exe"}]}]"#;
        let r = pick_release(body).unwrap();
        assert_eq!(r.url, RELEASES_PAGE);
        assert!(
            r.installer.is_none(),
            "an asset hosted off this project is not offered as an installer"
        );
        assert_eq!(pick_release("[]"), None);
        assert_eq!(pick_release("not json"), None);
    }

    #[test]
    fn checksums_are_only_64_hex_digits() {
        let sha = "a".repeat(64);
        assert_eq!(
            parse_checksum(&format!("{sha}  winseek_0.4.1_x64-setup.exe")),
            Some(sha.clone())
        );
        assert_eq!(parse_checksum(&"A".repeat(64)), Some(sha));
        assert_eq!(parse_checksum(""), None);
        assert_eq!(parse_checksum("abc  file"), None);
        assert_eq!(parse_checksum(&"g".repeat(64)), None);
    }
}
