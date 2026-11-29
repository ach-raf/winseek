use crate::source::{Hit, NameSource, SearchResult, VolumeStatus};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

impl AppState {
    pub fn new(source: Arc<dyn NameSource>) -> Self {
        AppState {
            source: RwLock::new(source),
            paused: AtomicBool::new(false),
            latest_search: Arc::default(),
            search_gates: Default::default(),
        }
    }
    pub fn source(&self) -> Arc<dyn NameSource> {
        self.source
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn set_source(&self, s: Arc<dyn NameSource>) {
        *self.source.write().unwrap_or_else(|e| e.into_inner()) = s;
    }
}

pub struct AppState {
    pub source: RwLock<Arc<dyn NameSource>>,
    pub paused: AtomicBool,
    /// The newest `search` call of each stream. Searches of one stream queue behind each other on
    /// that stream's gate, and a queued search the user has already typed past is dropped instead
    /// of run (typing "report" must not run "r", "re", "rep", ... one after another). Different
    /// streams run at the same time, each on its own pooled pipe connection.
    latest_search: Arc<Mutex<LatestSearch>>,
    search_gates: Mutex<std::collections::HashMap<String, Arc<Mutex<()>>>>,
}

/// The newest search key of each *stream* (the result list, the picture grid, ...). A search is superseded
/// only by a newer one of its own stream: the tab counts, the picture grid and the list all search at the
/// same time, and none of them may cancel another (a cancelled search answers "0 results").
/// A request without a stream (counts) is never superseded.
#[derive(Default)]
pub struct LatestSearch(std::collections::HashMap<String, String>);

impl LatestSearch {
    pub fn begin(&mut self, stream: Option<&str>, key: &str) {
        if let Some(s) = stream {
            self.0.insert(s.to_string(), key.to_string());
        }
    }
    pub fn superseded(&self, stream: Option<&str>, key: &str) -> bool {
        stream.is_some_and(|s| self.0.get(s).is_some_and(|k| k != key))
    }
}

/// Run blocking work off the main thread. A plain (non-async) Tauri command runs *on* it, so a
/// slow pipe or store call would freeze the whole window, typing included.
pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn empty() -> SearchResult {
    SearchResult {
        total: 0,
        hits: vec![],
        elapsed_us: 0,
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // a Tauri command's arguments are the UI's named fields
pub async fn search(
    state: tauri::State<'_, AppState>,
    tier1: tauri::State<'_, crate::tier1::Handle>,
    query: String,
    offset: usize,
    limit: usize,
    sort: Option<String>,
    filter: Option<String>,
    stream: Option<String>,
    exclude: Option<Vec<String>>,
) -> Result<SearchResult, String> {
    let src = state.source();
    let filter = filter.unwrap_or_else(|| "all".into());
    let sort = sort.unwrap_or_else(|| "rel".into());
    let mut exclude = exclude.unwrap_or_default();
    // Skipped folders ride along on every name search, whatever the UI asked to leave out for
    // this one query (searchd treats each entry as the path and everything under it). Without
    // tier 1 there is no skip list — the name search still works.
    if let Ok(t) = tier1.get() {
        exclude.extend(t.snapshot().scopes.exclude);
    }
    // Windows of one stream with another exclude list address another sequence: a newer list
    // supersedes the queued windows of the old one, like a newer query does.
    let key = format!(
        "{query}\u{1}{filter}\u{1}{sort}\u{1}{:x}",
        exclude_fingerprint(&exclude)
    );
    lock(&state.latest_search).begin(stream.as_deref(), &key);
    let latest = state.latest_search.clone();
    let gate = stream.as_deref().map(|s| {
        lock(&state.search_gates)
            .entry(s.to_string())
            .or_default()
            .clone()
    });
    blocking(move || {
        // Superseded before it even queued: drop it without waiting for the gate.
        if lock(&latest).superseded(stream.as_deref(), &key) {
            return empty();
        }
        let _turn = gate.as_deref().map(lock);
        if lock(&latest).superseded(stream.as_deref(), &key) {
            return empty();
        }
        src.search_excluding(&query, &filter, offset, limit.min(5000), &sort, &exclude)
    })
    .await
}

fn exclude_fingerprint(exclude: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    exclude.hash(&mut h);
    h.finish()
}

/// Totals of the query per type chip, in the order of `kinds` — one searchd call for all of them.
/// With skipped folders in play the chips shrink with the list: each kind then goes through a
/// count-only search (total only, exclusion applied, nothing cached), so chips and list agree.
#[tauri::command]
pub async fn kind_counts(
    state: tauri::State<'_, AppState>,
    tier1: tauri::State<'_, crate::tier1::Handle>,
    query: String,
    kinds: Vec<String>,
) -> Result<Vec<u64>, String> {
    let src = state.source();
    let skip = tier1
        .get()
        .map(|t| t.snapshot().scopes.exclude)
        .unwrap_or_default();
    blocking(move || {
        if skip.is_empty() {
            return src.kind_counts(&query, &kinds);
        }
        kinds
            .iter()
            .map(|k| src.search_excluding(&query, k, 0, 0, "rel", &skip).total)
            .collect()
    })
    .await
}

#[tauri::command]
pub async fn status(state: tauri::State<'_, AppState>) -> Result<Vec<VolumeStatus>, String> {
    let src = state.source();
    let paused = state.paused.load(Ordering::Relaxed);
    blocking(move || {
        let mut v = src.status();
        if paused {
            for s in &mut v {
                s.state = "paused".into();
            }
        }
        v
    })
    .await
}

/// Capacity of one drive, for the sidebar's "what is left on each drive" card.
#[derive(serde::Serialize)]
pub struct DriveSpace {
    pub letter: String,
    pub total: u64,
    pub free: u64,
    /// The volume label ("" when the drive has none).
    pub label: String,
}

fn volume_label(root: &[u16]) -> String {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
    let mut buf = [0u16; 261];
    // SAFETY: `root` is NUL-terminated and outlives the call; `buf` is a valid writable buffer.
    let ok = unsafe {
        GetVolumeInformationW(
            PCWSTR(root.as_ptr()),
            Some(&mut buf),
            None,
            None,
            None,
            None,
        )
    }
    .is_ok();
    if !ok {
        return String::new();
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

fn space_of(letter: char) -> Option<DriveSpace> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    if !letter.is_ascii_alphabetic() {
        return None;
    }
    let root: Vec<u16> = format!("{}:\\", letter.to_ascii_uppercase())
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: `root` is NUL-terminated and outlives the call; the out pointers are valid u64s.
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(root.as_ptr()),
            Some(&mut free),
            Some(&mut total),
            None,
        )
    }
    .ok()?;
    (total > 0).then(|| DriveSpace {
        letter: letter.to_ascii_uppercase().to_string(),
        total,
        free,
        label: volume_label(&root),
    })
}

/// Free and total bytes of the given drive letters (a drive that does not answer is left out).
#[tauri::command]
pub async fn drive_space(letters: Vec<String>) -> Result<Vec<DriveSpace>, String> {
    blocking(move || {
        letters
            .iter()
            .filter_map(|l| l.chars().next().and_then(space_of))
            .collect()
    })
    .await
}

/// A folder's disk usage plus, for the drive list and a drive root, what the drives themselves have free.
#[derive(serde::Serialize)]
pub struct DiskUsage {
    #[serde(flatten)]
    pub tree: winseek_ipc::UsageTree,
    pub drives: Vec<DriveSpace>,
}

/// What each child of `path` holds (empty path: every indexed drive), from the name index.
#[tauri::command]
pub async fn disk_usage(
    state: tauri::State<'_, AppState>,
    path: String,
    limit: Option<u32>,
) -> Result<DiskUsage, String> {
    let src = state.source();
    blocking(move || {
        let tree = src.usage(&path, limit.unwrap_or(0))?;
        let at_top = path.trim_end_matches(['\\', '/']).len() <= 2;
        let drives = if path.trim().is_empty() {
            tree.entries
                .iter()
                .filter_map(|e| e.name.chars().next().and_then(space_of))
                .collect()
        } else if at_top {
            path.chars().next().and_then(space_of).into_iter().collect()
        } else {
            vec![]
        };
        Ok(DiskUsage { tree, drives })
    })
    .await?
}

/// File types and biggest files under `path`.
#[tauri::command]
pub async fn disk_usage_detail(
    state: tauri::State<'_, AppState>,
    path: String,
    top_files: Option<u32>,
) -> Result<winseek_ipc::UsageDetail, String> {
    let src = state.source();
    blocking(move || src.usage_detail(&path, top_files.unwrap_or(100))).await?
}

#[tauri::command]
pub async fn recent(state: tauri::State<'_, AppState>, limit: usize) -> Result<Vec<Hit>, String> {
    let src = state.source();
    blocking(move || src.recent(limit.min(500))).await
}

#[tauri::command(async)]
pub fn open_path(path: String) -> Result<(), String> {
    // `explorer <path>` opens files with the default handler and folders in Explorer.
    Command::new("explorer.exe")
        .arg(&path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn reveal_path(path: String) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    // raw_arg: explorer wants `/select,"C:\a b\c"` verbatim.
    Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Windows Terminal in `dir` (Ctrl+Shift+T). `wt.exe` from PATH; a plain `cmd.exe` keeping the
/// directory when it is not installed. Both are spawned as argv arrays, never a shell string.
#[tauri::command(async)]
pub fn open_terminal(dir: String) -> Result<(), String> {
    match Command::new("wt.exe").args(["-d", &dir]).spawn() {
        Ok(_) => Ok(()),
        Err(wt_err) => Command::new("cmd.exe")
            .args(["/K", "cd", "/d", &dir])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("no terminal: wt.exe ({wt_err}) and cmd.exe ({e}) both failed")),
    }
}

#[tauri::command]
pub fn copy_path(path: String) -> Result<(), String> {
    // clip.exe accepts UTF-16LE with BOM on stdin.
    let mut child = Command::new("clip.exe")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut buf: Vec<u8> = vec![0xFF, 0xFE];
    for u in path.encode_utf16() {
        buf.extend_from_slice(&u.to_le_bytes());
    }
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(&buf)
        .map_err(|e| e.to_string())?;
    child.wait().map_err(|e| e.to_string())?;
    Ok(())
}

/// The running app's version (Settings › General): the workspace/Cargo version the exe was built from.
#[tauri::command]
pub fn app_version(app: tauri::AppHandle) -> String {
    app.package_info().version.to_string()
}

#[cfg(test)]
mod search_stream_tests {
    use super::LatestSearch;

    #[test]
    fn searches_only_supersede_their_own_stream() {
        let mut l = LatestSearch::default();
        l.begin(Some("list"), "cat|all");
        // the tab counts and the picture grid run at the same moment: the list must still be answered
        l.begin(Some("pics"), "cat|images");
        l.begin(None, "cat|audio");
        assert!(!l.superseded(Some("list"), "cat|all"));
        assert!(!l.superseded(None, "cat|audio"));
        l.begin(Some("list"), "cats|all");
        assert!(l.superseded(Some("list"), "cat|all"));
        assert!(!l.superseded(Some("list"), "cats|all"));
        assert!(!l.superseded(Some("pics"), "cat|images"));
    }
}
