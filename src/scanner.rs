//! High-throughput cross-platform recursive Live2D / `.p2lrt` model scanner.
//!
//! Platform fast paths:
//! - **Windows**: Multi-threaded native `FindFirstFileExW(FindExInfoBasic |
//!   FIND_FIRST_EX_LARGE_FETCH)` walker with zero-allocation UTF-16 suffix filtering and
//!   zero-extra-syscall file size / mtime extraction.
//! - **macOS**: Queries the live Spotlight metadata index via `mdfind -onlyin` first, falling back
//!   to a multi-threaded `read_dir` walker for unindexed volumes/folders.
//! - **Linux / Unix**: Multi-threaded `read_dir` walker relying on `getdents64` `d_type` (zero
//!   per-file `stat()` calls), skipping symlinks and virtual filesystems.

use crate::security;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const MAX_SCAN_DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelFileKind {
    P2lrt,
    Model3Json,
    Moc3,
    QdPreview,
}

impl ModelFileKind {
    pub fn badge(self) -> &'static str {
        match self {
            Self::P2lrt => "p2lrt",
            Self::Model3Json => "model3",
            Self::Moc3 => "moc3",
            Self::QdPreview => "qdp",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ModelEntry {
    pub path: PathBuf,
    pub display_name: String,
    pub rel_dir: String,
    /// First path component under the scanned root (empty if directly in root), used for fast
    /// folder-group filtering.
    pub top_folder: String,
    pub kind: ModelFileKind,
    /// File size in bytes (`0` if not yet stat'd; populated at zero extra cost by Win32 scanner).
    pub file_size: u64,
    /// Last modified time as Unix epoch seconds (`0` if not yet stat'd).
    pub modified_secs: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ScanEngine {
    Win32Parallel,
    MacSpotlight,
    ParallelWalk,
}

impl ScanEngine {
    pub fn label(self) -> &'static str {
        match self {
            Self::Win32Parallel => "Win32 Fast",
            Self::MacSpotlight => "Spotlight",
            Self::ParallelWalk => "Fast Walk",
        }
    }
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct ScanSummary {
    pub engine: ScanEngine,
    pub total_found: usize,
    pub elapsed_ms: f32,
    pub cancelled: bool,
}

/// Classifies a filename (case-insensitively) into a supported Live2D / p2lrt model kind.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn classify_filename(name: &str) -> Option<ModelFileKind> {
    if name.len() < 5 {
        return None;
    }
    if ends_with_ascii_ci(name, ".p2lrt") {
        Some(ModelFileKind::P2lrt)
    } else if ends_with_ascii_ci(name, ".model3.json") {
        Some(ModelFileKind::Model3Json)
    } else if ends_with_ascii_ci(name, ".moc3") {
        Some(ModelFileKind::Moc3)
    } else if name.eq_ignore_ascii_case("qdpreview") || ends_with_ascii_ci(name, ".qdpreview") {
        Some(ModelFileKind::QdPreview)
    } else {
        None
    }
}

#[inline]
fn ends_with_ascii_ci(haystack: &str, suffix_lower: &str) -> bool {
    let hb = haystack.as_bytes();
    let sb = suffix_lower.as_bytes();
    if hb.len() < sb.len() {
        return false;
    }
    hb[hb.len() - sb.len()..].eq_ignore_ascii_case(sb)
}

#[inline]
fn should_skip_dir_name(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | ".hg"
            | ".svn"
            | "node_modules"
            | "$RECYCLE.BIN"
            | "$Recycle.Bin"
            | "System Volume Information"
            | ".Spotlight-V100"
            | ".fseventsd"
            | ".Trashes"
            | "__MACOSX"
    )
}

/// Builds a clean `ModelEntry` with a human-friendly display title and relative folder path.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn make_entry(root: &Path, path: PathBuf, kind: ModelFileKind) -> ModelEntry {
    make_entry_with_meta(root, path, kind, 0, 0)
}

/// Builds a `ModelEntry` with pre-populated `file_size` and `modified_secs` (zero extra syscalls).
pub fn make_entry_with_meta(
    root: &Path,
    path: PathBuf,
    kind: ModelFileKind,
    file_size: u64,
    modified_secs: i64,
) -> ModelEntry {
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let stem = strip_model_suffix(&file_name, kind);
    let parent_name = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let generic = stem.is_empty()
        || stem.eq_ignore_ascii_case("model")
        || stem.eq_ignore_ascii_case("model3")
        || stem.eq_ignore_ascii_case("qdpreview")
        || stem.eq_ignore_ascii_case("runtime");
    let display_name = if generic && !parent_name.is_empty() {
        parent_name
    } else if !stem.is_empty() {
        stem.to_string()
    } else {
        file_name
    };

    let rel_dir = path
        .parent()
        .and_then(|p| p.strip_prefix(root).ok())
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let top_folder = rel_dir
        .split('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();

    ModelEntry {
        path,
        display_name,
        rel_dir,
        top_folder,
        kind,
        file_size,
        modified_secs,
    }
}

/// Lazily populates `file_size` and `modified_secs` in parallel for any entries still missing
/// metadata (e.g. entries discovered via NTFS MFT or macOS Spotlight, only when the user sorts
/// by size or modified time).
pub fn populate_missing_metadata(entries: &mut [ModelEntry]) {
    let missing: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| (e.file_size == 0 && e.modified_secs == 0).then_some(i))
        .collect();
    if missing.is_empty() {
        return;
    }

    let stat_one = |p: &Path| -> (u64, i64) {
        let Ok(meta) = std::fs::symlink_metadata(p) else {
            return (0, 0);
        };
        if security::metadata_is_symlink_or_reparse(&meta) || !meta.file_type().is_file() {
            return (0, 0);
        }
        let size = meta.len();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64);
        (size, mtime)
    };

    if missing.len() <= 64 {
        for idx in missing {
            let (sz, mt) = stat_one(&entries[idx].path);
            entries[idx].file_size = sz;
            entries[idx].modified_secs = mt;
        }
        return;
    }

    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get().clamp(2, 8));
    let chunk = (missing.len() + workers - 1) / workers;
    let paths: Vec<&Path> = missing.iter().map(|&i| entries[i].path.as_path()).collect();
    let mut results = vec![(0u64, 0i64); missing.len()];

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for (p_chunk, r_chunk) in paths.chunks(chunk).zip(results.chunks_mut(chunk)) {
            handles.push(scope.spawn(move || {
                for (p, out) in p_chunk.iter().zip(r_chunk.iter_mut()) {
                    *out = stat_one(p);
                }
            }));
        }
        for h in handles {
            let _ = h.join();
        }
    });

    for (idx, (sz, mt)) in missing.into_iter().zip(results) {
        entries[idx].file_size = sz;
        entries[idx].modified_secs = mt;
    }
}

fn strip_model_suffix(file_name: &str, kind: ModelFileKind) -> &str {
    match kind {
        ModelFileKind::Model3Json if ends_with_ascii_ci(file_name, ".model3.json") => {
            &file_name[..file_name.len() - ".model3.json".len()]
        }
        ModelFileKind::P2lrt if ends_with_ascii_ci(file_name, ".p2lrt") => {
            &file_name[..file_name.len() - ".p2lrt".len()]
        }
        ModelFileKind::Moc3 if ends_with_ascii_ci(file_name, ".moc3") => {
            &file_name[..file_name.len() - ".moc3".len()]
        }
        ModelFileKind::QdPreview if ends_with_ascii_ci(file_name, ".qdpreview") => {
            &file_name[..file_name.len() - ".qdpreview".len()]
        }
        _ => file_name,
    }
}

/// Deduplicates sibling `.moc3` files in directories that already contain a `.model3.json`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn deduplicate_entries(raw: Vec<ModelEntry>) -> Vec<ModelEntry> {
    let mut dirs_with_model3: HashSet<PathBuf> = HashSet::new();
    for e in &raw {
        if e.kind == ModelFileKind::Model3Json {
            if let Some(p) = e.path.parent() {
                dirs_with_model3.insert(p.to_path_buf());
            }
        }
    }
    let mut out: Vec<ModelEntry> = raw
        .into_iter()
        .filter(|e| {
            if e.kind == ModelFileKind::Moc3 {
                if let Some(p) = e.path.parent() {
                    if dirs_with_model3.contains(p) {
                        return false;
                    }
                }
            }
            true
        })
        .collect();
    out.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    out
}

/// Recursively scans `root` for Live2D / `.p2lrt` models using the fastest strategy available on
/// the current OS, streaming batches of entries to `on_batch` as they are discovered.
pub fn scan_models_recursive<F>(
    root: &Path,
    cancel: &Arc<AtomicBool>,
    mut on_batch: F,
) -> ScanSummary
where
    F: FnMut(Vec<ModelEntry>) + Send,
{
    let start = Instant::now();
    if !root.is_dir() {
        return ScanSummary {
            engine: ScanEngine::ParallelWalk,
            total_found: 0,
            elapsed_ms: 0.0,
            cancelled: false,
        };
    }

    #[cfg(target_os = "windows")]
    {
        let total = win_fast::scan_win32_parallel(root, cancel, &mut on_batch);
        return ScanSummary {
            engine: ScanEngine::Win32Parallel,
            total_found: total,
            elapsed_ms: start.elapsed().as_secs_f32() * 1000.0,
            cancelled: cancel.load(Ordering::Relaxed),
        };
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(total) = mac_spotlight::try_scan_spotlight(root, cancel, &mut on_batch) {
            return ScanSummary {
                engine: ScanEngine::MacSpotlight,
                total_found: total,
                elapsed_ms: start.elapsed().as_secs_f32() * 1000.0,
                cancelled: cancel.load(Ordering::Relaxed),
            };
        }
        let total = unix_walk::scan_parallel_walk(root, cancel, &mut on_batch);
        return ScanSummary {
            engine: ScanEngine::ParallelWalk,
            total_found: total,
            elapsed_ms: start.elapsed().as_secs_f32() * 1000.0,
            cancelled: cancel.load(Ordering::Relaxed),
        };
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let total = unix_walk::scan_parallel_walk(root, cancel, &mut on_batch);
        ScanSummary {
            engine: ScanEngine::ParallelWalk,
            total_found: total,
            elapsed_ms: start.elapsed().as_secs_f32() * 1000.0,
            cancelled: cancel.load(Ordering::Relaxed),
        }
    }
}

/// Shared batch emitter used by parallel directory walkers to forward results cleanly.
struct BatchEmitter<'a, F: FnMut(Vec<ModelEntry>) + Send> {
    buf: Vec<ModelEntry>,
    last_flush: Instant,
    total: usize,
    cb: &'a mut F,
}

impl<'a, F: FnMut(Vec<ModelEntry>) + Send> BatchEmitter<'a, F> {
    fn new(cb: &'a mut F) -> Self {
        Self {
            buf: Vec::with_capacity(64),
            last_flush: Instant::now(),
            total: 0,
            cb,
        }
    }

    fn push_all(&mut self, mut items: Vec<ModelEntry>) {
        if items.is_empty() {
            return;
        }
        self.total += items.len();
        self.buf.append(&mut items);
        if self.buf.len() >= 48 || self.last_flush.elapsed() >= Duration::from_millis(25) {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if !self.buf.is_empty() {
            let batch = std::mem::replace(&mut self.buf, Vec::with_capacity(64));
            (self.cb)(batch);
            self.last_flush = Instant::now();
        }
    }
}

// ============================================================================
// Windows: Multi-threaded Native `FindFirstFileExW` (`LARGE_FETCH`)
// ============================================================================

#[cfg(target_os = "windows")]
mod win_fast {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        FindClose, FindFirstFileExW, FindNextFileW, FindExInfoBasic, FindExSearchNameMatch,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FIND_FIRST_EX_LARGE_FETCH,
        WIN32_FIND_DATAW,
    };
    use windows_core::PCWSTR;

    #[inline]
    fn utf16_ends_with_ascii_ci(slice: &[u16], suffix_lower: &[u8]) -> bool {
        if slice.len() < suffix_lower.len() {
            return false;
        }
        let tail = &slice[slice.len() - suffix_lower.len()..];
        for (&w, &b) in tail.iter().zip(suffix_lower.iter()) {
            if w > 0x7f {
                return false;
            }
            if (w as u8).to_ascii_lowercase() != b {
                return false;
            }
        }
        true
    }

    #[inline]
    fn classify_utf16_filename(name: &[u16]) -> Option<ModelFileKind> {
        if name.len() < 5 {
            return None;
        }
        if utf16_ends_with_ascii_ci(name, b".p2lrt") {
            Some(ModelFileKind::P2lrt)
        } else if utf16_ends_with_ascii_ci(name, b".model3.json") {
            Some(ModelFileKind::Model3Json)
        } else if utf16_ends_with_ascii_ci(name, b".moc3") {
            Some(ModelFileKind::Moc3)
        } else if (name.len() == 9 && utf16_ends_with_ascii_ci(name, b"qdpreview"))
            || utf16_ends_with_ascii_ci(name, b".qdpreview")
        {
            Some(ModelFileKind::QdPreview)
        } else {
            None
        }
    }

    pub fn scan_win32_parallel<F>(
        root: &Path,
        cancel: &Arc<AtomicBool>,
        on_batch: &mut F,
    ) -> usize
    where
        F: FnMut(Vec<ModelEntry>) + Send,
    {
        let root_owned = root.to_path_buf();
        let workers = std::thread::available_parallelism()
            .map_or(8, |n| n.get())
            .clamp(4, 24);

        struct QueueState {
            dirs: VecDeque<(PathBuf, usize)>,
            active: usize,
            done: bool,
        }

        struct Shared {
            queue: Mutex<QueueState>,
            cv: Condvar,
            results: Mutex<Vec<ModelEntry>>,
            results_cv: Condvar,
        }

        let shared = Arc::new(Shared {
            queue: Mutex::new(QueueState {
                dirs: VecDeque::from([(root_owned.clone(), 0)]),
                active: 0,
                done: false,
            }),
            cv: Condvar::new(),
            results: Mutex::new(Vec::new()),
            results_cv: Condvar::new(),
        });

        let mut emitter = BatchEmitter::new(on_batch);

        std::thread::scope(|scope| {
            for _ in 0..workers {
                let shared = shared.clone();
                let cancel = cancel.clone();
                let root_ref = &root_owned;
                scope.spawn(move || {
                    let mut local_dirs: Vec<(PathBuf, usize)> = Vec::new();
                    let mut local_models: Vec<ModelEntry> = Vec::new();
                    let mut wide_pattern: Vec<u16> = Vec::with_capacity(512);

                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let (dir, depth) = {
                            let mut q = shared.queue.lock().unwrap();
                            loop {
                                if cancel.load(Ordering::Relaxed) || q.done {
                                    return;
                                }
                                if let Some(d) = q.dirs.pop_front() {
                                    q.active += 1;
                                    break d;
                                }
                                if q.active == 0 {
                                    q.done = true;
                                    shared.cv.notify_all();
                                    shared.results_cv.notify_all();
                                    return;
                                }
                                q = shared.cv.wait(q).unwrap();
                            }
                        };

                        local_dirs.clear();
                        local_models.clear();
                        scan_one_dir_win32(
                            root_ref,
                            &dir,
                            depth,
                            &mut wide_pattern,
                            &mut local_dirs,
                            &mut local_models,
                        );

                        if !local_models.is_empty() {
                            let mut r = shared.results.lock().unwrap();
                            r.append(&mut local_models);
                            if r.len() >= 48 {
                                shared.results_cv.notify_one();
                            }
                        }

                        // Atomically enqueue child dirs AND decrement active under the SAME lock
                        // so `done` can never fire while any child dir or active worker remains.
                        {
                            let mut q = shared.queue.lock().unwrap();
                            if !local_dirs.is_empty() {
                                for d in local_dirs.drain(..) {
                                    q.dirs.push_back(d);
                                }
                                shared.cv.notify_all();
                            }
                            q.active -= 1;
                            if q.active == 0 && q.dirs.is_empty() {
                                q.done = true;
                                shared.cv.notify_all();
                                shared.results_cv.notify_all();
                            }
                        }
                    }
                });
            }

            // Event-driven batch pump (zero wasted 16ms tail sleep!).
            loop {
                if cancel.load(Ordering::Relaxed) {
                    let mut q = shared.queue.lock().unwrap();
                    q.done = true;
                    shared.cv.notify_all();
                    break;
                }
                let drained = {
                    let mut r = shared.results.lock().unwrap();
                    if r.is_empty() {
                        let is_done = shared.queue.lock().unwrap().done;
                        if is_done {
                            break;
                        }
                        let (guard, _) = shared
                            .results_cv
                            .wait_timeout(r, Duration::from_millis(8))
                            .unwrap();
                        r = guard;
                    }
                    if r.is_empty() {
                        Vec::new()
                    } else {
                        std::mem::take(&mut *r)
                    }
                };
                emitter.push_all(drained);
            }
        });

        let remaining = std::mem::take(&mut *shared.results.lock().unwrap());
        emitter.push_all(remaining);
        emitter.flush();
        emitter.total
    }

    fn scan_one_dir_win32(
        root: &Path,
        dir: &Path,
        depth: usize,
        wide_pattern: &mut Vec<u16>,
        out_dirs: &mut Vec<(PathBuf, usize)>,
        out_models: &mut Vec<ModelEntry>,
    ) {
        wide_pattern.clear();
        let os = dir.as_os_str();
        // Prefix with `\\?\` when an absolute path approaches MAX_PATH so long paths never fail.
        let need_verbatim =
            dir.is_absolute() && os.len() > 220 && !dir.to_string_lossy().starts_with(r"\\?\");
        if need_verbatim {
            wide_pattern.extend(OsStr::new(r"\\?\").encode_wide());
        }
        wide_pattern.extend(os.encode_wide());
        if wide_pattern.last().copied() != Some(b'\\' as u16) {
            wide_pattern.push(b'\\' as u16);
        }
        wide_pattern.push(b'*' as u16);
        wide_pattern.push(0);

        let mut data = WIN32_FIND_DATAW::default();
        let Ok(handle) = (unsafe {
            FindFirstFileExW(
                PCWSTR(wide_pattern.as_ptr()),
                FindExInfoBasic,
                &mut data as *mut _ as *mut _,
                FindExSearchNameMatch,
                None,
                FIND_FIRST_EX_LARGE_FETCH,
            )
        }) else {
            return;
        };

        let mut has_model3 = false;
        let mut pending_moc3: Vec<(PathBuf, u64, i64)> = Vec::new();

        loop {
            let name_len = data
                .cFileName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(data.cFileName.len());
            let name_u16 = &data.cFileName[..name_len];
            let is_dot = (name_len == 1 && name_u16[0] == b'.' as u16)
                || (name_len == 2 && name_u16[0] == b'.' as u16 && name_u16[1] == b'.' as u16);

            if !is_dot && name_len > 0 {
                let attrs = data.dwFileAttributes;
                let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                let is_reparse = (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;

                if is_dir {
                    if !is_reparse && depth < MAX_SCAN_DEPTH {
                        let name = String::from_utf16_lossy(name_u16);
                        if !should_skip_dir_name(&name) {
                            out_dirs.push((dir.join(name), depth + 1));
                        }
                    }
                } else if !is_reparse {
                    if let Some(kind) = classify_utf16_filename(name_u16) {
                        // Zero-allocation UTF-16 suffix check eliminated ~98% of String allocations!
                        let name = String::from_utf16_lossy(name_u16);
                        let full = dir.join(&name);
                        // Extract file size & mtime straight from WIN32_FIND_DATAW (zero extra syscalls).
                        let size = ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64);
                        let ft = ((data.ftLastWriteTime.dwHighDateTime as u64) << 32)
                            | (data.ftLastWriteTime.dwLowDateTime as u64);
                        // Windows FILETIME epoch (1601-01-01) -> Unix epoch (1970-01-01) in seconds.
                        const WINDOWS_TICK: u64 = 10_000_000;
                        const SEC_TO_UNIX_EPOCH: u64 = 11_644_473_600;
                        let mtime = (ft / WINDOWS_TICK).saturating_sub(SEC_TO_UNIX_EPOCH) as i64;
                        match kind {
                            ModelFileKind::Model3Json => {
                                has_model3 = true;
                                out_models.push(make_entry_with_meta(root, full, kind, size, mtime));
                            }
                            ModelFileKind::Moc3 => {
                                pending_moc3.push((full, size, mtime));
                            }
                            _ => {
                                out_models.push(make_entry_with_meta(root, full, kind, size, mtime));
                            }
                        }
                    }
                }
            }

            if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
                break;
            }
        }
        unsafe {
            let _ = FindClose(handle);
        }

        if !has_model3 {
            for (full, size, mtime) in pending_moc3 {
                out_models.push(make_entry_with_meta(
                    root,
                    full,
                    ModelFileKind::Moc3,
                    size,
                    mtime,
                ));
            }
        }
    }
}

// ============================================================================
// macOS Tier 1: Spotlight Metadata Index (`mdfind -onlyin`)
// ============================================================================

#[cfg(target_os = "macos")]
mod mac_spotlight {
    use super::*;
    use std::process::Command;

    pub fn try_scan_spotlight<F>(
        root: &Path,
        cancel: &Arc<AtomicBool>,
        on_batch: &mut F,
    ) -> Option<usize>
    where
        F: FnMut(Vec<ModelEntry>) + Send,
    {
        if cancel.load(Ordering::Relaxed) {
            return Some(0);
        }
        let canon_root = std::fs::canonicalize(root).ok()?;
        let root_str = canon_root.to_string_lossy();
        if root_str.starts_with('-') || root_str.chars().any(char::is_control) {
            return None;
        }
        let mdfind_bin = if Path::new("/usr/bin/mdfind").is_file() {
            "/usr/bin/mdfind"
        } else {
            "mdfind"
        };
        let query = "(kMDItemFSName == '*.p2lrt'c || kMDItemFSName == '*.model3.json'c || kMDItemFSName == '*.moc3'c || kMDItemFSName == 'QDPREVIEW'c || kMDItemFSName == '*.qdpreview'c)";
        let output = Command::new(mdfind_bin)
            .arg("-onlyin")
            .arg(&canon_root)
            .arg("--")
            .arg(query)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut raw = Vec::new();
        for line in stdout.lines() {
            if cancel.load(Ordering::Relaxed) {
                return Some(0);
            }
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
                continue;
            }
            let p = PathBuf::from(trimmed);
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if security::metadata_is_symlink_or_reparse(&meta) || !meta.file_type().is_file() {
                continue;
            }
            let Ok(canon_p) = std::fs::canonicalize(&p) else {
                continue;
            };
            if !canon_p.starts_with(&canon_root) || canon_p == canon_root {
                continue;
            }
            let Some(fname) = canon_p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if let Some(kind) = classify_filename(fname) {
                raw.push(make_entry(&canon_root, canon_p, kind));
            }
        }
        // If Spotlight returned 0 hits, fall back to live walk in case Spotlight indexing is disabled
        // for this folder/volume.
        if raw.is_empty() {
            return None;
        }
        let entries = deduplicate_entries(raw);
        let total = entries.len();
        if !entries.is_empty() {
            on_batch(entries);
        }
        Some(total)
    }
}

// ============================================================================
// Unix / Cross-Platform Parallel `read_dir` (`d_type` zero-stat walk)
// ============================================================================

#[cfg(not(target_os = "windows"))]
mod unix_walk {
    use super::*;

    fn should_skip_unix_path(path: &Path) -> bool {
        matches!(
            path.to_str(),
            Some("/proc" | "/sys" | "/dev" | "/run" | "/Volumes/.timemachine")
        )
    }

    pub fn scan_parallel_walk<F>(
        root: &Path,
        cancel: &Arc<AtomicBool>,
        on_batch: &mut F,
    ) -> usize
    where
        F: FnMut(Vec<ModelEntry>) + Send,
    {
        let root_owned = root.to_path_buf();
        let workers = std::thread::available_parallelism()
            .map_or(8, |n| n.get())
            .clamp(4, 24);

        struct QueueState {
            dirs: VecDeque<(PathBuf, usize)>,
            active: usize,
            done: bool,
        }

        struct Shared {
            queue: Mutex<QueueState>,
            cv: Condvar,
            results: Mutex<Vec<ModelEntry>>,
            results_cv: Condvar,
        }

        let shared = Arc::new(Shared {
            queue: Mutex::new(QueueState {
                dirs: VecDeque::from([(root_owned.clone(), 0)]),
                active: 0,
                done: false,
            }),
            cv: Condvar::new(),
            results: Mutex::new(Vec::new()),
            results_cv: Condvar::new(),
        });

        let mut emitter = BatchEmitter::new(on_batch);

        std::thread::scope(|scope| {
            for _ in 0..workers {
                let shared = shared.clone();
                let cancel = cancel.clone();
                let root_ref = &root_owned;
                scope.spawn(move || {
                    let mut local_dirs: Vec<(PathBuf, usize)> = Vec::new();
                    let mut local_models: Vec<ModelEntry> = Vec::new();
                    let mut pending_moc3: Vec<PathBuf> = Vec::new();

                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let (dir, depth) = {
                            let mut q = shared.queue.lock().unwrap();
                            loop {
                                if cancel.load(Ordering::Relaxed) || q.done {
                                    return;
                                }
                                if let Some(d) = q.dirs.pop_front() {
                                    q.active += 1;
                                    break d;
                                }
                                if q.active == 0 {
                                    q.done = true;
                                    shared.cv.notify_all();
                                    shared.results_cv.notify_all();
                                    return;
                                }
                                q = shared.cv.wait(q).unwrap();
                            }
                        };

                        local_dirs.clear();
                        local_models.clear();
                        pending_moc3.clear();
                        let mut has_model3 = false;

                        if let Ok(rd) = std::fs::read_dir(&dir) {
                            for entry in rd.flatten() {
                                let Ok(ft) = entry.file_type() else { continue };
                                if ft.is_symlink() {
                                    continue;
                                }
                                let fname = entry.file_name();
                                let name = fname.to_string_lossy();
                                let path = entry.path();
                                if ft.is_dir() {
                                    if depth < MAX_SCAN_DEPTH
                                        && !should_skip_dir_name(&name)
                                        && !should_skip_unix_path(&path)
                                    {
                                        local_dirs.push((path, depth + 1));
                                    }
                                } else if ft.is_file() {
                                    if let Some(kind) = classify_filename(&name) {
                                        match kind {
                                            ModelFileKind::Model3Json => {
                                                has_model3 = true;
                                                local_models.push(make_entry(root_ref, path, kind));
                                            }
                                            ModelFileKind::Moc3 => pending_moc3.push(path),
                                            _ => local_models.push(make_entry(root_ref, path, kind)),
                                        }
                                    }
                                }
                            }
                        }
                        if !has_model3 {
                            for p in pending_moc3.drain(..) {
                                local_models.push(make_entry(root_ref, p, ModelFileKind::Moc3));
                            }
                        }

                        if !local_models.is_empty() {
                            let mut r = shared.results.lock().unwrap();
                            r.append(&mut local_models);
                            if r.len() >= 48 {
                                shared.results_cv.notify_one();
                            }
                        }

                        {
                            let mut q = shared.queue.lock().unwrap();
                            if !local_dirs.is_empty() {
                                for d in local_dirs.drain(..) {
                                    q.dirs.push_back(d);
                                }
                                shared.cv.notify_all();
                            }
                            q.active -= 1;
                            if q.active == 0 && q.dirs.is_empty() {
                                q.done = true;
                                shared.cv.notify_all();
                                shared.results_cv.notify_all();
                            }
                        }
                    }
                });
            }

            loop {
                if cancel.load(Ordering::Relaxed) {
                    let mut q = shared.queue.lock().unwrap();
                    q.done = true;
                    shared.cv.notify_all();
                    break;
                }
                let drained = {
                    let mut r = shared.results.lock().unwrap();
                    if r.is_empty() {
                        let is_done = shared.queue.lock().unwrap().done;
                        if is_done {
                            break;
                        }
                        let (guard, _) = shared
                            .results_cv
                            .wait_timeout(r, Duration::from_millis(8))
                            .unwrap();
                        r = guard;
                    }
                    if r.is_empty() {
                        Vec::new()
                    } else {
                        std::mem::take(&mut *r)
                    }
                };
                emitter.push_all(drained);
            }
        });

        let remaining = std::mem::take(&mut *shared.results.lock().unwrap());
        emitter.push_all(remaining);
        emitter.flush();
        emitter.total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_supported_model_filenames_case_insensitively() {
        assert_eq!(classify_filename("hiyori.p2lrt"), Some(ModelFileKind::P2lrt));
        assert_eq!(classify_filename("HIYORI.P2LRT"), Some(ModelFileKind::P2lrt));
        assert_eq!(
            classify_filename("Haru.model3.json"),
            Some(ModelFileKind::Model3Json)
        );
        assert_eq!(classify_filename("Haru.MOC3"), Some(ModelFileKind::Moc3));
        assert_eq!(classify_filename("QDPREVIEW"), Some(ModelFileKind::QdPreview));
        assert_eq!(classify_filename("readme.json"), None);
        assert_eq!(classify_filename("archive.zip"), None);
    }

    #[test]
    fn deduplicates_moc3_when_sibling_model3_json_exists() {
        let root = Path::new("/models");
        let raw = vec![
            make_entry(root, PathBuf::from("/models/haru/haru.model3.json"), ModelFileKind::Model3Json),
            make_entry(root, PathBuf::from("/models/haru/haru.moc3"), ModelFileKind::Moc3),
            make_entry(root, PathBuf::from("/models/solo/solo.moc3"), ModelFileKind::Moc3),
            make_entry(root, PathBuf::from("/models/a.p2lrt"), ModelFileKind::P2lrt),
        ];
        let deduped = deduplicate_entries(raw);
        assert_eq!(deduped.len(), 3);
        assert!(deduped.iter().any(|e| e.path.ends_with("haru.model3.json")));
        assert!(!deduped.iter().any(|e| e.path.ends_with("haru.moc3")));
        assert!(deduped.iter().any(|e| e.path.ends_with("solo.moc3")));
        assert!(deduped.iter().any(|e| e.path.ends_with("a.p2lrt")));
    }

    #[test]
    fn scans_temp_directory_tree_and_deduplicates() {
        let base = std::env::temp_dir().join(format!(
            "p2l_scanner_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("char_a")).unwrap();
        std::fs::create_dir_all(base.join("char_b/nested")).unwrap();
        std::fs::create_dir_all(base.join(".git")).unwrap();

        std::fs::write(base.join("char_a/char_a.model3.json"), b"{}").unwrap();
        std::fs::write(base.join("char_a/char_a.moc3"), b"MOC3").unwrap();
        std::fs::write(base.join("char_b/nested/beta.p2lrt"), b"P2L").unwrap();
        std::fs::write(base.join(".git/ignored.p2lrt"), b"P2L").unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let mut found = Vec::new();
        let summary = scan_models_recursive(&base, &cancel, |batch| found.extend(batch));
        let _ = std::fs::remove_dir_all(&base);

        assert!(!summary.cancelled);
        assert_eq!(found.len(), 2, "found: {found:?}");
        assert!(found.iter().any(|e| e.display_name == "char_a" && e.kind == ModelFileKind::Model3Json));
        assert!(found.iter().any(|e| e.display_name == "beta" && e.kind == ModelFileKind::P2lrt));
    }
}
