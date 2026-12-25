//! Virtualized tiled model browser with 4–20 selectable columns, model-order scroll anchor
//! preservation, rich filtering & sorting, predictive directional prefetch, early-abort multi-core
//! loading, and byte-budgeted GPU VRAM LRU residency.

use crate::gfx::{RigDrawItem, RigTextureSetId};
use crate::player::{self, LoadedRig};
use crate::scanner::{self, ModelEntry, ModelFileKind, ScanEngine, ScanSummary};
use p2l_runtime::ffi;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

/// Computes the optimal texture resolution cap (pixels) for the current physical tile width so
/// every screen pixel stays razor-sharp while keeping VRAM & PCIe upload bandwidth compact even
/// at 12–20 columns (200+ simultaneous visible tiles):
/// - `<= 160` physical px (12–20 cols): `512px` (16× less VRAM than 2048px, still 3–6× oversampled)
/// - `<= 300` physical px (7–11 cols):  `1024px` (4× less VRAM, crisp facial details)
/// - `>  300` physical px (4–6 cols):   `2048px` (native Live2D atlas resolution)
#[inline]
pub fn ideal_grid_tex_dim(tile_phys_w: f32) -> u32 {
    if tile_phys_w <= 160.0 {
        512
    } else if tile_phys_w <= 300.0 {
        1024
    } else {
        2048
    }
}

/// Soft GPU VRAM budget for resident grid models (1 GiB). Keeps 60–384 visited models warm in
/// VRAM so scrolling up and down revisits them in 0 ms while bounding peak memory on huge folders.
pub const MAX_GRID_VRAM_BYTES: usize = 1024 * 1024 * 1024;
pub const MAX_GRID_SLOTS: usize = 384;

pub const MIN_GRID_COLS: usize = 4;
pub const MAX_GRID_COLS: usize = 20;
pub const DEFAULT_GRID_COLS: usize = 6;

pub const KIND_BIT_P2LRT: u8 = 1 << 0;
pub const KIND_BIT_MODEL3: u8 = 1 << 1;
pub const KIND_BIT_MOC3: u8 = 1 << 2;
pub const KIND_BIT_QDP: u8 = 1 << 3;
pub const KIND_MASK_ALL: u8 = KIND_BIT_P2LRT | KIND_BIT_MODEL3 | KIND_BIT_MOC3 | KIND_BIT_QDP;

#[inline]
pub fn kind_bit(kind: ModelFileKind) -> u8 {
    match kind {
        ModelFileKind::P2lrt => KIND_BIT_P2LRT,
        ModelFileKind::Model3Json => KIND_BIT_MODEL3,
        ModelFileKind::Moc3 => KIND_BIT_MOC3,
        ModelFileKind::QdPreview => KIND_BIT_QDP,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridSortBy {
    Name,
    Path,
    Kind,
    Modified,
    Size,
}

impl GridSortBy {
    pub const ALL: [GridSortBy; 5] = [
        Self::Name,
        Self::Path,
        Self::Kind,
        Self::Modified,
        Self::Size,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridLoadFilter {
    All,
    LoadedOnly,
    FailedOnly,
}

impl GridLoadFilter {
    pub const ALL: [GridLoadFilter; 3] = [Self::All, Self::LoadedOnly, Self::FailedOnly];
}

#[derive(Clone, Copy, Debug)]
pub struct VisibleTilePlacement {
    pub entry_idx: usize,
    /// Pixel-snapped model area rect in exact integer physical pixels `[x, y, w, h]`.
    pub dst_rect_phys: [f32; 4],
    /// Scroll viewport clip rect in physical pixels `[left, top, right, bottom]`.
    pub clip_rect_phys: [i32; 4],
    /// Normalized cursor offset inside this tile (`[-1, 1]`) when hovered.
    pub hover_gaze: Option<(f32, f32)>,
}

/// Maximum number of visible grid tiles stepped & re-rendered through `p2l_gpu_draw_rig` in a
/// single frame. Staying strictly below `p2l_gpu`'s D3D12 `MAX_FRAMES_IN_FLIGHT = 3` guarantees
/// zero synchronous CPU-GPU fence stalls while all other visible tiles blit straight from their
/// persistent cached 4× MSAA GPU textures at 240–600+ FPS.
const STEADY_TILE_UPDATES_PER_FRAME: usize = 2;
const BURST_TILE_UPDATES_PER_FRAME: usize = 3;

pub enum GridSlot {
    Ready {
        rig: LoadedRig,
        tex_set: RigTextureSetId,
        /// Texture edge cap (`512` / `1024` / `2048`) this slot was loaded with.
        tex_max_dim: u32,
        vram_bytes: usize,
        last_used_frame: u64,
        last_step_at: Instant,
        pose_gen: u64,
        rendered_once: bool,
        settled: bool,
    },
    Failed(String),
}

/// Result returned by a background grid loader worker.
pub struct GridTileLoadMsg {
    pub scan_gen: u64,
    pub entry_idx: usize,
    pub tex_max_dim: u32,
    pub result: Result<LoadedRig, String>,
}

struct LoaderQueue {
    pending: VecDeque<(u64, usize, u32, PathBuf)>,
    in_flight: HashSet<(u64, usize, u32)>,
    shutdown: bool,
}

/// Multi-core background loader pool with lock-free generation fast-path, read-shared desired set
/// (zero worker-to-worker contention during `still_needed()` checks), and early-abort for stale
/// off-screen requests.
pub struct GridLoaderPool {
    shared: Arc<(Mutex<LoaderQueue>, Condvar)>,
    desired: Arc<RwLock<HashSet<(u64, usize, u32)>>>,
    active_gen: Arc<AtomicU64>,
    shutdown_flag: Arc<AtomicBool>,
    _workers: Vec<std::thread::JoinHandle<()>>,
}

impl GridLoaderPool {
    pub fn new<F>(on_loaded: F) -> Self
    where
        F: Fn(GridTileLoadMsg) + Send + Sync + 'static,
    {
        let on_loaded = Arc::new(on_loaded);
        let shared = Arc::new((
            Mutex::new(LoaderQueue {
                pending: VecDeque::new(),
                in_flight: HashSet::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let desired = Arc::new(RwLock::new(HashSet::new()));
        let active_gen = Arc::new(AtomicU64::new(0));
        let shutdown_flag = Arc::new(AtomicBool::new(false));

        // Reserve 2 CPU cores for the main render/compositor thread so UI/animation pacing stays
        // butter-smooth while keeping workers at normal OS priority so hybrid CPUs (e.g. Intel
        // Thread Director P+E cores) grant full P-core Turbo Boost during heavy 8K/16K PNG decodes.
        let worker_count = std::thread::available_parallelism()
            .map_or(4, |n| n.get().saturating_sub(2).clamp(4, 22));
        let mut workers = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let shared = shared.clone();
            let desired = desired.clone();
            let active_gen = active_gen.clone();
            let shutdown_flag = shutdown_flag.clone();
            let cb = on_loaded.clone();
            let handle = std::thread::spawn(move || {
                let _ = player::init_cubism_core_auto();
                loop {
                    if shutdown_flag.load(Ordering::Acquire) {
                        return;
                    }
                    let (job, parallel_pages) = {
                        let (lock, cv) = &*shared;
                        let Ok(mut q) = lock.lock() else { return };
                        loop {
                            if q.shutdown || shutdown_flag.load(Ordering::Acquire) {
                                return;
                            }
                            if let Some((gen, idx, max_dim, path)) = q.pending.pop_front() {
                                if active_gen.load(Ordering::Acquire) != gen {
                                    continue;
                                }
                                let wanted = desired
                                    .read()
                                    .map(|d| d.contains(&(gen, idx, max_dim)))
                                    .unwrap_or(false);
                                if !wanted {
                                    continue;
                                }
                                q.in_flight.insert((gen, idx, max_dim));
                                // Fan out multi-page 8K/16K models across idle cores whenever
                                // pending work is smaller than the worker pool, eliminating
                                // single-model multi-page decode tail latency.
                                let par_pages = q.pending.len() < worker_count;
                                break ((gen, idx, max_dim, path), par_pages);
                            }
                            let Ok(next_q) = cv.wait(q) else { return };
                            q = next_q;
                        }
                    };

                    let (gen, idx, max_dim, path) = job;
                    let desired_check = desired.clone();
                    let gen_check = active_gen.clone();
                    let shutdown_check = shutdown_flag.clone();
                    let still_needed = move || -> bool {
                        if shutdown_check.load(Ordering::Acquire) {
                            return false;
                        }
                        if gen_check.load(Ordering::Acquire) != gen {
                            return false;
                        }
                        desired_check
                            .read()
                            .map(|d| d.contains(&(gen, idx, max_dim)))
                            .unwrap_or(false)
                    };

                    let load_res = LoadedRig::load_for_grid(
                        &path,
                        Some(max_dim),
                        parallel_pages,
                        &still_needed,
                    );

                    if shutdown_flag.load(Ordering::Acquire) {
                        return;
                    }

                    {
                        let (lock, _) = &*shared;
                        if let Ok(mut q) = lock.lock() {
                            q.in_flight.remove(&(gen, idx, max_dim));
                        }
                    }

                    match load_res {
                        Ok(Some(rig)) => {
                            if !shutdown_flag.load(Ordering::Acquire) {
                                cb(GridTileLoadMsg {
                                    scan_gen: gen,
                                    entry_idx: idx,
                                    tex_max_dim: max_dim,
                                    result: Ok(rig),
                                });
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            if !shutdown_flag.load(Ordering::Acquire) {
                                cb(GridTileLoadMsg {
                                    scan_gen: gen,
                                    entry_idx: idx,
                                    tex_max_dim: max_dim,
                                    result: Err(err),
                                });
                            }
                        }
                    }
                }
            });
            workers.push(handle);
        }

        Self {
            shared,
            desired,
            active_gen,
            shutdown_flag,
            _workers: workers,
        }
    }

    pub fn sync_requests(&self, scan_gen: u64, desired_items: &[(usize, u32, PathBuf)]) {
        if self.shutdown_flag.load(Ordering::Acquire) {
            return;
        }
        self.active_gen.store(scan_gen, Ordering::Release);
        if let Ok(mut d) = self.desired.write() {
            d.clear();
            for &(idx, max_dim, _) in desired_items {
                d.insert((scan_gen, idx, max_dim));
            }
        }
        let (lock, cv) = &*self.shared;
        if let Ok(mut q) = lock.lock() {
            if q.shutdown {
                return;
            }
            q.pending.clear();
            for (idx, max_dim, path) in desired_items {
                let key = (scan_gen, *idx, *max_dim);
                if !q.in_flight.contains(&key) {
                    q.pending.push_back((scan_gen, *idx, *max_dim, path.clone()));
                }
            }
            if !q.pending.is_empty() {
                cv.notify_all();
            }
        }
    }

    pub fn clear(&self) {
        self.active_gen.store(0, Ordering::Release);
        if let Ok(mut d) = self.desired.write() {
            d.clear();
        }
        let (lock, _) = &*self.shared;
        if let Ok(mut q) = lock.lock() {
            q.pending.clear();
        }
    }

    /// Immediately aborts queued and in-flight tile decodes, marks shutdown, wakes all sleeping
    /// workers, and detaches worker handles cleanly without blocking the main thread.
    pub fn shutdown_now(&mut self) {
        self.shutdown_flag.store(true, Ordering::Release);
        self.active_gen.store(0, Ordering::Release);
        if let Ok(mut d) = self.desired.write() {
            d.clear();
        }
        let (lock, cv) = &*self.shared;
        if let Ok(mut q) = lock.lock() {
            q.shutdown = true;
            q.pending.clear();
        }
        cv.notify_all();
        self._workers.clear();
    }
}

impl Drop for GridLoaderPool {
    fn drop(&mut self) {
        self.shutdown_now();
    }
}

/// Complete state of the virtualized batch model wall.
pub struct GridBrowser {
    pub root_dir: Option<PathBuf>,
    pub entries: Vec<ModelEntry>,
    pub filtered: Vec<usize>,

    // Search, detailed filtering, and sorting
    pub search_query: String,
    pub kind_mask: u8,
    pub folder_filter: Option<String>,
    pub load_filter: GridLoadFilter,
    pub sort_by: GridSortBy,
    pub sort_desc: bool,
    pub top_folders: Vec<(String, usize)>,
    pub kind_counts: [usize; 4],
    filter_dirty: bool,
    last_filter_query: String,
    last_filter_len: usize,

    /// Explicit column count (`4..=20`), selectable via dropdown or `Ctrl+Wheel`.
    pub columns: usize,
    /// Current target texture LOD tier (`512` / `1024` / `2048`) derived from live physical tile width.
    pub current_tex_dim: u32,
    /// Pending scroll anchor `(anchor_filtered_idx, row_frac)` applied on the next layout pass
    /// whenever column count changes so the exact same model stays at the top of the viewport.
    pub pending_scroll_anchor: Option<(usize, f32)>,
    pub last_row_stride: f32,
    /// Cached signature of the last request list pushed to `GridLoaderPool` so steady frames
    /// perform ZERO PathBuf clones and ZERO Mutex locks!
    last_sync_gen: u64,
    last_sync_keys: Vec<(usize, u32)>,

    pub scanning: bool,
    pub scan_gen: u64,
    pub scan_cancel: Arc<AtomicBool>,
    pub scan_engine: Option<ScanEngine>,
    pub scan_elapsed_ms: f32,

    /// Resident rigs & failure markers keyed by `entry_idx`.
    slots: HashMap<usize, GridSlot>,
    ready_count: usize,
    resident_vram_bytes: usize,
    frame_seq: u64,

    /// Directional scroll tracking for predictive multi-row lookahead prefetch.
    pub last_scroll_y: f32,
    pub scroll_dir: i8,

    /// Visible tile rects collected during this frame's egui layout pass (zero 1-frame scroll lag).
    pub visible_placements: Vec<VisibleTilePlacement>,
    /// Fast O(1) lookup sets rebuilt in-place each frame (zero heap allocations).
    pub visible_set: HashSet<usize>,
    pub wanted_set: HashSet<usize>,
    /// Priority-ordered prefetch indices (directional lookahead rows + opposite buffer).
    pub prefetch_indices: Vec<usize>,
    /// Round-robin cursor for fair multi-model animation stepping across visible tiles.
    step_cursor: usize,
    /// Texture sets evicted from the LRU cache awaiting `renderer.free_rig_texture_set`.
    pending_free_tex_sets: Vec<RigTextureSetId>,
}

impl Default for GridBrowser {
    fn default() -> Self {
        Self {
            root_dir: None,
            entries: Vec::new(),
            filtered: Vec::new(),
            search_query: String::new(),
            kind_mask: KIND_MASK_ALL,
            folder_filter: None,
            load_filter: GridLoadFilter::All,
            sort_by: GridSortBy::Name,
            sort_desc: false,
            top_folders: Vec::new(),
            kind_counts: [0; 4],
            filter_dirty: true,
            last_filter_query: String::new(),
            last_filter_len: 0,
            columns: DEFAULT_GRID_COLS,
            current_tex_dim: 1024,
            pending_scroll_anchor: None,
            last_row_stride: 240.0,
            last_sync_gen: 0,
            last_sync_keys: Vec::new(),
            scanning: false,
            scan_gen: 0,
            scan_cancel: Arc::new(AtomicBool::new(false)),
            scan_engine: None,
            scan_elapsed_ms: 0.0,
            slots: HashMap::new(),
            ready_count: 0,
            resident_vram_bytes: 0,
            frame_seq: 0,
            last_scroll_y: 0.0,
            scroll_dir: 1,
            visible_placements: Vec::new(),
            visible_set: HashSet::new(),
            wanted_set: HashSet::new(),
            prefetch_indices: Vec::new(),
            step_cursor: 0,
            pending_free_tex_sets: Vec::new(),
        }
    }
}

impl GridBrowser {
    /// Changes the column count (`4..=20`) while anchoring the scrollbar to the exact model
    /// sequence index currently at the top of the viewport (zero model reload!).
    pub fn set_columns(&mut self, new_cols: usize) {
        let clamped = new_cols.clamp(MIN_GRID_COLS, MAX_GRID_COLS);
        if clamped == self.columns {
            return;
        }
        // Preserve existing anchor if multiple rapid column changes happen before next layout.
        if self.pending_scroll_anchor.is_none() && !self.filtered.is_empty() {
            let top_f = if self.last_row_stride > 1.0 {
                (self.last_scroll_y / self.last_row_stride).max(0.0)
            } else {
                0.0
            };
            let top_row = top_f.floor() as usize;
            let row_frac = (top_f - top_row as f32).clamp(0.0, 0.999);
            let anchor_idx = (top_row * self.columns).min(self.filtered.len().saturating_sub(1));
            self.pending_scroll_anchor = Some((anchor_idx, row_frac));
        }
        self.columns = clamped;
    }

    pub fn step_columns(&mut self, delta: isize) {
        let next = (self.columns as isize + delta).clamp(MIN_GRID_COLS as isize, MAX_GRID_COLS as isize) as usize;
        self.set_columns(next);
    }

    pub fn set_sort(&mut self, sort_by: GridSortBy) {
        if self.sort_by == sort_by {
            self.sort_desc = !self.sort_desc;
        } else {
            self.sort_by = sort_by;
            // Newest / Largest first by default for Modified and Size; A->Z for Name/Path/Kind.
            self.sort_desc = matches!(sort_by, GridSortBy::Modified | GridSortBy::Size);
        }
        self.filter_dirty = true;
    }

    pub fn toggle_sort_dir(&mut self) {
        self.sort_desc = !self.sort_desc;
        self.filter_dirty = true;
    }

    pub fn toggle_kind_bit(&mut self, bit: u8) {
        let next = self.kind_mask ^ bit;
        // Keep at least one format selected (or clicking the last active one resets to all).
        self.kind_mask = if next == 0 { KIND_MASK_ALL } else { next };
        self.filter_dirty = true;
    }

    pub fn set_folder_filter(&mut self, folder: Option<String>) {
        if self.folder_filter != folder {
            self.folder_filter = folder;
            self.filter_dirty = true;
        }
    }

    pub fn set_load_filter(&mut self, lf: GridLoadFilter) {
        if self.load_filter != lf {
            self.load_filter = lf;
            self.filter_dirty = true;
        }
    }

    pub fn reset_filters(&mut self) {
        self.search_query.clear();
        self.kind_mask = KIND_MASK_ALL;
        self.folder_filter = None;
        self.load_filter = GridLoadFilter::All;
        self.filter_dirty = true;
    }

    pub fn active_filter_count(&self) -> usize {
        let mut n = 0;
        if self.kind_mask != KIND_MASK_ALL {
            n += 1;
        }
        if self.folder_filter.is_some() {
            n += 1;
        }
        if self.load_filter != GridLoadFilter::All {
            n += 1;
        }
        n
    }

    /// Starts a new folder scan session, returning `(scan_gen, cancel_token)`.
    pub fn begin_scan(&mut self, root: PathBuf) -> (u64, Arc<AtomicBool>) {
        self.scan_cancel.store(true, Ordering::Relaxed);
        self.evict_all_slots();
        self.root_dir = Some(root);
        self.entries.clear();
        self.filtered.clear();
        self.top_folders.clear();
        self.kind_counts = [0; 4];
        self.folder_filter = None;
        self.load_filter = GridLoadFilter::All;
        self.filter_dirty = true;
        self.last_filter_len = 0;
        self.visible_placements.clear();
        self.visible_set.clear();
        self.wanted_set.clear();
        self.prefetch_indices.clear();
        self.step_cursor = 0;
        self.pending_scroll_anchor = None;
        self.last_sync_gen = 0;
        self.last_sync_keys.clear();
        self.last_scroll_y = 0.0;
        self.scroll_dir = 1;
        self.scanning = true;
        self.scan_engine = None;
        self.scan_elapsed_ms = 0.0;
        self.scan_gen = self.scan_gen.wrapping_add(1).max(1);
        let cancel = Arc::new(AtomicBool::new(false));
        self.scan_cancel = cancel.clone();
        (self.scan_gen, cancel)
    }

    pub fn append_scan_batch(&mut self, gen: u64, mut batch: Vec<ModelEntry>) -> bool {
        if gen != self.scan_gen || batch.is_empty() {
            return false;
        }
        self.entries.append(&mut batch);
        self.rebuild_facets();
        self.refresh_filter(true);
        true
    }

    pub fn finish_scan(&mut self, gen: u64, summary: ScanSummary) -> bool {
        if gen != self.scan_gen {
            return false;
        }
        self.scanning = false;
        self.scan_engine = Some(summary.engine);
        self.scan_elapsed_ms = summary.elapsed_ms;
        self.rebuild_facets();
        self.refresh_filter(true);
        true
    }

    fn rebuild_facets(&mut self) {
        let mut kc = [0usize; 4];
        let mut folders: HashMap<&str, usize> = HashMap::new();
        for e in &self.entries {
            match e.kind {
                ModelFileKind::P2lrt => kc[0] += 1,
                ModelFileKind::Model3Json => kc[1] += 1,
                ModelFileKind::Moc3 => kc[2] += 1,
                ModelFileKind::QdPreview => kc[3] += 1,
            }
            *folders.entry(e.top_folder.as_str()).or_insert(0) += 1;
        }
        self.kind_counts = kc;
        let mut list: Vec<(String, usize)> = folders
            .into_iter()
            .filter(|(k, _)| !k.is_empty())
            .map(|(k, c)| (k.to_string(), c))
            .collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        self.top_folders = list;
    }

    pub fn refresh_filter(&mut self, force: bool) {
        if !force
            && !self.filter_dirty
            && self.search_query == self.last_filter_query
            && self.entries.len() == self.last_filter_len
        {
            return;
        }
        self.filter_dirty = false;
        self.last_filter_query = self.search_query.clone();
        self.last_filter_len = self.entries.len();

        // Populate file size / mtime lazily ONLY when sorting by Modified or Size (0 cost otherwise).
        if matches!(self.sort_by, GridSortBy::Modified | GridSortBy::Size) {
            scanner::populate_missing_metadata(&mut self.entries);
        }

        // Everything-style search grammar: space-separated AND keywords, `-term` excludes matches.
        let mut include_terms: Vec<String> = Vec::new();
        let mut exclude_terms: Vec<String> = Vec::new();
        for tok in self.search_query.split_whitespace() {
            let lower = tok.to_ascii_lowercase();
            if let Some(ex) = lower.strip_prefix('-') {
                if !ex.is_empty() {
                    exclude_terms.push(ex.to_string());
                }
            } else if !lower.is_empty() {
                include_terms.push(lower);
            }
        }

        let kind_mask = self.kind_mask;
        let folder_filter = self.folder_filter.as_deref();
        let load_filter = self.load_filter;

        self.filtered.clear();
        for (idx, e) in self.entries.iter().enumerate() {
            if (kind_mask & kind_bit(e.kind)) == 0 {
                continue;
            }
            if let Some(ff) = folder_filter {
                if e.top_folder != ff {
                    continue;
                }
            }
            match load_filter {
                GridLoadFilter::All => {}
                GridLoadFilter::LoadedOnly => {
                    if !matches!(self.slots.get(&idx), Some(GridSlot::Ready { .. })) {
                        continue;
                    }
                }
                GridLoadFilter::FailedOnly => {
                    if !matches!(self.slots.get(&idx), Some(GridSlot::Failed(_))) {
                        continue;
                    }
                }
            }

            if !include_terms.is_empty() || !exclude_terms.is_empty() {
                let name_l = e.display_name.to_ascii_lowercase();
                let dir_l = e.rel_dir.to_ascii_lowercase();
                let badge = e.kind.badge();
                let matches_term = |t: &str| {
                    name_l.contains(t) || dir_l.contains(t) || badge.contains(t)
                };
                if !include_terms.iter().all(|t| matches_term(t)) {
                    continue;
                }
                if exclude_terms.iter().any(|t| matches_term(t)) {
                    continue;
                }
            }

            self.filtered.push(idx);
        }

        // Sort `filtered` indices cleanly without moving `entries` (so `slots` indices remain valid!).
        let entries = &self.entries;
        let sort_by = self.sort_by;
        let desc = self.sort_desc;
        self.filtered.sort_by(|&ai, &bi| {
            let a = &entries[ai];
            let b = &entries[bi];
            let ord = match sort_by {
                GridSortBy::Name => cmp_ascii_ci(&a.display_name, &b.display_name)
                    .then_with(|| cmp_ascii_ci(&a.rel_dir, &b.rel_dir)),
                GridSortBy::Path => cmp_ascii_ci(&a.rel_dir, &b.rel_dir)
                    .then_with(|| cmp_ascii_ci(&a.display_name, &b.display_name)),
                GridSortBy::Kind => a
                    .kind
                    .badge()
                    .cmp(b.kind.badge())
                    .then_with(|| cmp_ascii_ci(&a.display_name, &b.display_name)),
                GridSortBy::Modified => a
                    .modified_secs
                    .cmp(&b.modified_secs)
                    .then_with(|| cmp_ascii_ci(&a.display_name, &b.display_name)),
                GridSortBy::Size => a
                    .file_size
                    .cmp(&b.file_size)
                    .then_with(|| cmp_ascii_ci(&a.display_name, &b.display_name)),
            };
            let ord = if desc { ord.reverse() } else { ord };
            ord.then_with(|| ai.cmp(&bi))
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn install_loaded_tile(
        &mut self,
        gen: u64,
        entry_idx: usize,
        rig: LoadedRig,
        tex_set: RigTextureSetId,
        tex_max_dim: u32,
        vram_bytes: usize,
        blink: bool,
        breath: bool,
        gaze: bool,
        opacity: f32,
    ) -> bool {
        if gen != self.scan_gen || entry_idx >= self.entries.len() {
            self.pending_free_tex_sets.push(tex_set);
            return false;
        }
        // Never downgrade an already-resident higher-resolution texture set!
        if let Some(GridSlot::Ready {
            tex_max_dim: existing_dim,
            ..
        }) = self.slots.get(&entry_idx)
        {
            if *existing_dim >= tex_max_dim {
                self.pending_free_tex_sets.push(tex_set);
                return false;
            }
        }
        let mut rig = rig;
        if let Some(idle_idx) = rig.meta.clips.first().map(|c| c.index as i32) {
            unsafe { ffi::p2l_play(rig.raw_mut(), idle_idx) };
        }
        let mut flags = 0u32;
        if blink {
            flags |= 1;
        }
        if breath {
            flags |= 2;
        }
        if gaze {
            flags |= 4;
        }
        unsafe {
            ffi::p2l_behaviors(rig.raw_mut(), flags);
            ffi::p2l_set_opacity(rig.raw_mut(), opacity.clamp(0.05, 1.0));
            ffi::p2l_evaluate(rig.raw_mut());
        }

        if let Some(GridSlot::Ready {
            tex_set: old,
            vram_bytes: old_bytes,
            pose_gen: old_pose_gen,
            ..
        }) = self.slots.insert(
            entry_idx,
            GridSlot::Ready {
                rig,
                tex_set,
                tex_max_dim,
                vram_bytes,
                last_used_frame: self.frame_seq,
                last_step_at: Instant::now(),
                pose_gen: 1,
                rendered_once: false,
                settled: false,
            },
        ) {
            // Bump pose_gen above old value on seamless LOD upgrade so GPU cache refreshes cleanly.
            if let Some(GridSlot::Ready { pose_gen, .. }) = self.slots.get_mut(&entry_idx) {
                *pose_gen = old_pose_gen.wrapping_add(1).max(1);
            }
            self.resident_vram_bytes = self.resident_vram_bytes.saturating_sub(old_bytes);
            self.pending_free_tex_sets.push(old);
        } else {
            self.ready_count += 1;
        }
        self.resident_vram_bytes = self.resident_vram_bytes.saturating_add(vram_bytes);
        if self.load_filter != GridLoadFilter::All {
            self.filter_dirty = true;
        }
        true
    }

    pub fn mark_tile_failed(&mut self, gen: u64, entry_idx: usize, err: String) {
        if gen != self.scan_gen || entry_idx >= self.entries.len() {
            return;
        }
        if let Some(GridSlot::Ready {
            tex_set,
            vram_bytes,
            ..
        }) = self.slots.insert(entry_idx, GridSlot::Failed(err))
        {
            self.ready_count = self.ready_count.saturating_sub(1);
            self.resident_vram_bytes = self.resident_vram_bytes.saturating_sub(vram_bytes);
            self.pending_free_tex_sets.push(tex_set);
        }
        if self.load_filter != GridLoadFilter::All {
            self.filter_dirty = true;
        }
    }

    /// Clears all failed entries so models can be retried (e.g. after locating Cubism Core DLL).
    pub fn clear_failed_slots(&mut self) {
        self.slots.retain(|_, s| !matches!(s, GridSlot::Failed(_)));
        if self.load_filter != GridLoadFilter::All {
            self.filter_dirty = true;
        }
    }

    pub fn slot_state(&self, entry_idx: usize) -> Option<&GridSlot> {
        self.slots.get(&entry_idx)
    }

    pub fn ready_count(&self) -> usize {
        self.ready_count
    }

    pub fn visible_count(&self) -> usize {
        self.visible_placements.len()
    }

    #[inline]
    pub fn is_entry_visible(&self, entry_idx: usize) -> bool {
        self.visible_set.contains(&entry_idx)
    }

    #[inline]
    pub fn is_entry_wanted(&self, entry_idx: usize) -> bool {
        self.wanted_set.contains(&entry_idx)
    }

    pub fn rebuild_visibility_sets(&mut self) {
        self.visible_set.clear();
        self.wanted_set.clear();
        for p in &self.visible_placements {
            self.visible_set.insert(p.entry_idx);
            self.wanted_set.insert(p.entry_idx);
        }
        for &idx in &self.prefetch_indices {
            self.wanted_set.insert(idx);
        }
    }

    pub fn has_prefetch_headroom(&self) -> bool {
        self.resident_vram_bytes < (MAX_GRID_VRAM_BYTES * 3) / 4
            && self.ready_count < (MAX_GRID_SLOTS * 3) / 4
    }

    pub fn take_pending_free_tex_sets(&mut self) -> Vec<RigTextureSetId> {
        std::mem::take(&mut self.pending_free_tex_sets)
    }

    /// Evicts a single slot (ready or failed) and forces the background loader to resync so the
    /// tile reloads cleanly on the next frame.
    pub fn evict_slot(&mut self, entry_idx: usize) {
        if let Some(slot) = self.slots.remove(&entry_idx) {
            if let GridSlot::Ready {
                tex_set,
                vram_bytes,
                ..
            } = slot
            {
                self.ready_count = self.ready_count.saturating_sub(1);
                self.resident_vram_bytes = self.resident_vram_bytes.saturating_sub(vram_bytes);
                self.pending_free_tex_sets.push(tex_set);
            }
            if self.load_filter != GridLoadFilter::All {
                self.filter_dirty = true;
            }
        }
        self.last_sync_keys.clear();
        self.last_sync_gen = 0;
    }

    /// Finds a currently-resident loaded rig in the grid matching `path`, returning `(&LoadedRig, vram_bytes)`.
    pub fn find_ready_rig_by_path(&self, path: &std::path::Path) -> Option<(&LoadedRig, usize)> {
        let idx = self.entries.iter().position(|e| e.path == path)?;
        match self.slots.get(&idx) {
            Some(GridSlot::Ready {
                rig, vram_bytes, ..
            }) => Some((rig, *vram_bytes)),
            _ => None,
        }
    }

    /// Evicts all resident GPU rigs (e.g. when switching folders or freeing VRAM).
    pub fn evict_all_slots(&mut self) {
        for (_, slot) in self.slots.drain() {
            if let GridSlot::Ready { tex_set, .. } = slot {
                self.pending_free_tex_sets.push(tex_set);
            }
        }
        self.ready_count = 0;
        self.resident_vram_bytes = 0;
        self.last_sync_keys.clear();
        self.last_sync_gen = 0;
    }

    /// Cancels any active folder scan and skips synchronously running hundreds of FFI
    /// `p2l_rig_free` destructors on the UI thread right before process termination.
    /// ONLY call during final application exit when the OS reclaims process memory atomically.
    pub fn prepare_fast_exit(&mut self) {
        self.scan_cancel.store(true, Ordering::Release);
        let slots = std::mem::take(&mut self.slots);
        std::mem::forget(slots);
        self.ready_count = 0;
        self.resident_vram_bytes = 0;
        self.pending_free_tex_sets.clear();
        self.visible_placements.clear();
        self.visible_set.clear();
        self.wanted_set.clear();
        self.prefetch_indices.clear();
    }

    /// Steps a zero-stall budget of visible ready rigs per frame (prioritizing hovered & round-robin
    /// animating tiles with exact accumulated per-tile `dt` so motion speed stays 100% real-time),
    /// updates LRU timestamps, evicts off-screen slots beyond VRAM budget, and returns
    /// `Some(load_queue)` ONLY when the desired load list actually changed (zero steady-frame allocs!).
    pub fn tick_visible_and_evict(
        &mut self,
        playing: bool,
        playback_speed: f32,
        physics_enabled: bool,
        gaze_enabled: bool,
        pending_upload_indices: &HashSet<usize>,
    ) -> (bool, Option<Vec<(usize, u32, PathBuf)>>) {
        self.frame_seq = self.frame_seq.wrapping_add(1);
        let now_frame = self.frame_seq;
        let now = Instant::now();
        let target_dim = self.current_tex_dim;

        let mut stages = ffi::STAGE_CLIPS
            | ffi::STAGE_EXPRESSIONS
            | ffi::STAGE_BEHAVIORS
            | ffi::STAGE_POSES
            | ffi::STAGE_GRAPH;
        if physics_enabled {
            stages |= ffi::STAGE_PHYSICS | ffi::STAGE_SIM;
        }
        let speed = playback_speed.clamp(0.05, 4.0);

        let mut all_settled = true;
        let mut wanted_keys: Vec<(usize, u32)> = Vec::new();
        let mut seen_load: HashSet<usize> = HashSet::new();

        let mut unrendered_count = 0usize;
        let mut hovered_entry: Option<(usize, (f32, f32))> = None;

        // 1. Touch all visible tiles for LRU & queue unloaded (or lower-LOD upgrade) visible tiles FIRST.
        for p in &self.visible_placements {
            match self.slots.get_mut(&p.entry_idx) {
                Some(GridSlot::Ready {
                    last_used_frame,
                    rendered_once,
                    settled,
                    tex_max_dim,
                    ..
                }) => {
                    *last_used_frame = now_frame;
                    if !*rendered_once {
                        unrendered_count += 1;
                        *rendered_once = true;
                        all_settled = false;
                    } else if playing || !*settled {
                        all_settled = false;
                    }
                    if let Some(gaze) = p.hover_gaze {
                        hovered_entry = Some((p.entry_idx, gaze));
                    }
                    // If the user zoomed in (e.g. 20 cols -> 4 cols), seamlessly queue a higher-LOD
                    // upgrade in the background while keeping the existing model visible (zero flash!).
                    if *tex_max_dim < target_dim
                        && !pending_upload_indices.contains(&p.entry_idx)
                        && seen_load.insert(p.entry_idx)
                    {
                        wanted_keys.push((p.entry_idx, target_dim));
                    }
                }
                Some(GridSlot::Failed(_)) => {}
                None => {
                    if !pending_upload_indices.contains(&p.entry_idx)
                        && seen_load.insert(p.entry_idx)
                    {
                        wanted_keys.push((p.entry_idx, target_dim));
                    }
                }
            }
        }

        // Compute remaining zero-stall re-render budget for pose animation this frame.
        let frame_budget = if unrendered_count > 0 {
            BURST_TILE_UPDATES_PER_FRAME.saturating_sub(unrendered_count)
        } else {
            STEADY_TILE_UPDATES_PER_FRAME
        };

        let mut stepped = 0usize;
        let mut stepped_hovered: Option<usize> = None;

        // 2a. Prioritize hovered tile (~80–120 Hz smooth gaze + animation).
        if frame_budget > 0 {
            if let Some((h_idx, (gx, gy))) = hovered_entry {
                if let Some(GridSlot::Ready {
                    rig,
                    last_step_at,
                    pose_gen,
                    settled,
                    ..
                }) = self.slots.get_mut(&h_idx)
                {
                    let elapsed = now.saturating_duration_since(*last_step_at);
                    if elapsed >= Duration::from_millis(8) && (playing || gaze_enabled || !*settled) {
                        if gaze_enabled {
                            unsafe { ffi::p2l_look_at(rig.raw_mut(), gx, gy) };
                        }
                        let step_dt = if playing {
                            elapsed.as_secs_f32().clamp(0.0, 0.05) * speed
                        } else {
                            0.0
                        };
                        unsafe { ffi::p2l_update_stages(rig.raw_mut(), step_dt, stages) };
                        *last_step_at = now;
                        *pose_gen = pose_gen.wrapping_add(1).max(1);
                        let mut rig_settled = false;
                        let mut wakeup = 16u32;
                        unsafe {
                            ffi::p2l_frame_telemetry(
                                rig.raw(),
                                &mut rig_settled,
                                &mut wakeup,
                                std::ptr::null_mut(),
                                std::ptr::null_mut(),
                                std::ptr::null_mut(),
                                std::ptr::null_mut(),
                            );
                        }
                        *settled = rig_settled;
                        stepped += 1;
                        stepped_hovered = Some(h_idx);
                    }
                }
            }
        }

        // 2b. Fair round-robin across remaining visible animating tiles using exact accumulated `dt`.
        let vis_len = self.visible_placements.len();
        if vis_len > 0 && stepped < frame_budget {
            let min_interval = if vis_len <= 12 {
                Duration::from_millis(12)
            } else {
                Duration::from_millis(24)
            };
            let start = self.step_cursor % vis_len;
            let mut visited = 0usize;
            while visited < vis_len && stepped < frame_budget {
                let pos = (start + visited) % vis_len;
                visited += 1;
                let entry_idx = self.visible_placements[pos].entry_idx;
                if stepped_hovered == Some(entry_idx) {
                    continue;
                }
                if let Some(GridSlot::Ready {
                    rig,
                    last_step_at,
                    pose_gen,
                    settled,
                    ..
                }) = self.slots.get_mut(&entry_idx)
                {
                    if !playing && *settled {
                        continue;
                    }
                    let elapsed = now.saturating_duration_since(*last_step_at);
                    if elapsed < min_interval {
                        continue;
                    }
                    if gaze_enabled {
                        unsafe { ffi::p2l_look_at(rig.raw_mut(), 0.0, 0.0) };
                    }
                    let step_dt = if playing {
                        elapsed.as_secs_f32().clamp(0.0, 0.05) * speed
                    } else {
                        0.0
                    };
                    unsafe { ffi::p2l_update_stages(rig.raw_mut(), step_dt, stages) };
                    *last_step_at = now;
                    *pose_gen = pose_gen.wrapping_add(1).max(1);
                    let mut rig_settled = false;
                    let mut wakeup = 16u32;
                    unsafe {
                        ffi::p2l_frame_telemetry(
                            rig.raw(),
                            &mut rig_settled,
                            &mut wakeup,
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                        );
                    }
                    *settled = rig_settled;
                    stepped += 1;
                }
            }
            self.step_cursor = (start + visited) % vis_len;
        }

        // 3. Touch & queue directional lookahead prefetch tiles (lower priority after visible).
        for &idx in &self.prefetch_indices {
            match self.slots.get_mut(&idx) {
                Some(GridSlot::Ready { last_used_frame, .. }) => {
                    *last_used_frame = now_frame;
                }
                Some(GridSlot::Failed(_)) => {}
                None => {
                    if !pending_upload_indices.contains(&idx) && seen_load.insert(idx) {
                        wanted_keys.push((idx, target_dim));
                    }
                }
            }
        }

        // 4. Enforce byte-budgeted LRU VRAM cap (never evicting tiles touched on `now_frame`).
        if self.resident_vram_bytes > MAX_GRID_VRAM_BYTES || self.ready_count > MAX_GRID_SLOTS {
            let mut candidates: Vec<(usize, u64)> = self
                .slots
                .iter()
                .filter_map(|(&idx, slot)| match slot {
                    GridSlot::Ready { last_used_frame, .. } if *last_used_frame < now_frame => {
                        Some((idx, *last_used_frame))
                    }
                    _ => None,
                })
                .collect();
            candidates.sort_by_key(|&(_, f)| f);
            for (idx, _) in candidates {
                if self.resident_vram_bytes <= MAX_GRID_VRAM_BYTES
                    && self.ready_count <= MAX_GRID_SLOTS
                {
                    break;
                }
                if let Some(GridSlot::Ready {
                    tex_set,
                    vram_bytes,
                    ..
                }) = self.slots.remove(&idx)
                {
                    self.ready_count = self.ready_count.saturating_sub(1);
                    self.resident_vram_bytes = self.resident_vram_bytes.saturating_sub(vram_bytes);
                    self.pending_free_tex_sets.push(tex_set);
                }
            }
        }

        // Only push requests to the background loader pool when the desired key list ACTUALLY
        // changed -> zero PathBuf clones and zero lock contention on steady 240+ FPS frames!
        let sync_payload = if self.last_sync_gen != self.scan_gen || self.last_sync_keys != wanted_keys {
            self.last_sync_gen = self.scan_gen;
            let payload: Vec<(usize, u32, PathBuf)> = wanted_keys
                .iter()
                .filter_map(|&(idx, dim)| {
                    self.entries.get(idx).map(|e| (idx, dim, e.path.clone()))
                })
                .collect();
            self.last_sync_keys = wanted_keys;
            Some(payload)
        } else {
            None
        };

        (all_settled && !self.scanning, sync_payload)
    }

    /// Updates behavior flags & opacity across all currently resident grid rigs.
    pub fn apply_settings_to_resident(
        &mut self,
        blink: bool,
        breath: bool,
        gaze: bool,
        opacity: f32,
    ) {
        let mut flags = 0u32;
        if blink {
            flags |= 1;
        }
        if breath {
            flags |= 2;
        }
        if gaze {
            flags |= 4;
        }
        let op = opacity.clamp(0.05, 1.0);
        for slot in self.slots.values_mut() {
            if let GridSlot::Ready {
                rig,
                pose_gen,
                settled,
                ..
            } = slot
            {
                unsafe {
                    ffi::p2l_behaviors(rig.raw_mut(), flags);
                    ffi::p2l_set_opacity(rig.raw_mut(), op);
                }
                *pose_gen = pose_gen.wrapping_add(1).max(1);
                *settled = false;
            }
        }
    }

    /// Builds pixel-exact GPU draw items for EVERY currently-visible ready tile.
    /// Uses 4× MSAA up to 11 columns, switching to ultra-fast 1× MSAA for dense 12–20 column grids
    /// (4× less render-target VRAM and zero MSAA resolve overhead while keeping 4× Aniso + 1:1
    /// physical pixel snapping crisp).
    pub fn collect_draw_items(&self) -> Vec<RigDrawItem<'_>> {
        let samples = if self.columns >= 12 { 1 } else { 4 };
        let mut draws = Vec::with_capacity(self.visible_placements.len());
        for p in &self.visible_placements {
            let Some(GridSlot::Ready {
                rig,
                tex_set,
                pose_gen,
                ..
            }) = self.slots.get(&p.entry_idx)
            else {
                continue;
            };
            let tw = p.dst_rect_phys[2].max(1.0);
            let th = p.dst_rect_phys[3].max(1.0);
            let cw = rig.meta.canvas_width.max(1.0);
            let ch = rig.meta.canvas_height.max(1.0);
            let margin = 0.04;
            let scale = (((tw * (1.0 - margin * 2.0)) / cw)
                .min((th * (1.0 - margin * 2.0)) / ch))
                .max(0.01);
            let offset_x = (tw - cw * scale) * 0.5;
            let offset_y = (th - ch * scale) * 0.5;
            draws.push(RigDrawItem {
                rig,
                texture_set: *tex_set,
                pose_gen: *pose_gen,
                dst_rect: p.dst_rect_phys,
                clip_rect: p.clip_rect_phys,
                draw_scale: scale,
                draw_offset_x: offset_x,
                draw_offset_y: offset_y,
                msaa_samples: samples,
            });
        }
        draws
    }
}

/// Zero-allocation ASCII case-insensitive string comparator for blazing-fast sorting of 10k+ models.
#[inline]
fn cmp_ascii_ci(a: &str, b: &str) -> std::cmp::Ordering {
    for (ca, cb) in a.bytes().zip(b.bytes()) {
        let la = ca.to_ascii_lowercase();
        let lb = cb.to_ascii_lowercase();
        if la != lb {
            return la.cmp(&lb);
        }
    }
    a.len().cmp(&b.len())
}

/// Computes `(cols, gap, tile_w, tile_h, total_rows)` for an explicit column count `4..=20`
/// using flush zero-gap edge-to-edge tiling.
pub fn compute_grid_metrics(
    avail_w: f32,
    columns: usize,
    count: usize,
) -> (usize, f32, f32, f32, usize) {
    let cols = columns.clamp(MIN_GRID_COLS, MAX_GRID_COLS);
    let gap = 0.0;
    let tile_w = (avail_w / cols as f32).floor().max(44.0);
    let tile_h = (tile_w * 1.18).round();
    let total_rows = if count == 0 {
        0
    } else {
        (count + cols - 1) / cols
    };
    (cols, gap, tile_w, tile_h, total_rows)
}

/// Computes the exact vertical scroll offset that keeps `anchor_filtered_idx` at the top of the
/// viewport (preserving fractional row offset) after changing column count.
pub fn compute_anchor_scroll_y(
    anchor_filtered_idx: usize,
    row_frac: f32,
    new_cols: usize,
    new_row_stride: f32,
    total_h: f32,
    viewport_h: f32,
) -> f32 {
    let cols = new_cols.max(1);
    let new_row = anchor_filtered_idx / cols;
    let raw = (new_row as f32 + row_frac.clamp(0.0, 0.999)) * new_row_stride.max(1.0);
    let max_scroll = (total_h - viewport_h).max(0.0);
    raw.clamp(0.0, max_scroll)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(name: &str, dir: &str, kind: ModelFileKind, size: u64, mtime: i64) -> ModelEntry {
        ModelEntry {
            path: PathBuf::from(format!("/root/{dir}/{name}")),
            display_name: name.into(),
            rel_dir: dir.into(),
            top_folder: dir.split('/').next().unwrap_or("").into(),
            kind,
            file_size: size,
            modified_secs: mtime,
        }
    }

    #[test]
    fn grid_metrics_respect_explicit_4_to_20_columns() {
        let (cols, gap, tw, th, rows) = compute_grid_metrics(1200.0, 4, 25);
        assert_eq!(cols, 4);
        assert_eq!(gap, 0.0);
        assert!(tw >= 300.0 && th > tw);
        assert_eq!(rows, 7);

        let (cols20, gap20, tw20, _, rows20) = compute_grid_metrics(1600.0, 20, 100);
        assert_eq!(cols20, 20);
        assert_eq!(gap20, 0.0);
        assert!(tw20 >= 80.0);
        assert_eq!(rows20, 5);

        // Out-of-range inputs clamp cleanly to 4..=20.
        assert_eq!(compute_grid_metrics(800.0, 1, 10).0, 4);
        assert_eq!(compute_grid_metrics(800.0, 99, 10).0, 20);
    }

    #[test]
    fn column_change_preserves_model_order_scroll_position() {
        let mut browser = GridBrowser::default();
        let (gen, _) = browser.begin_scan(PathBuf::from("/root"));
        let items: Vec<ModelEntry> = (0..200)
            .map(|i| mk(&format!("m_{i:03}"), "pack", ModelFileKind::Model3Json, 100, i as i64))
            .collect();
        browser.append_scan_batch(gen, items);
        browser.columns = 5;
        browser.last_row_stride = 200.0;
        // Scrolled to row 10.25 with 5 cols -> model index 50 at top.
        browser.last_scroll_y = 10.25 * 200.0;

        browser.set_columns(10);
        let (anchor_idx, frac) = browser.pending_scroll_anchor.unwrap();
        assert_eq!(anchor_idx, 50);
        assert!((frac - 0.25).abs() < 1e-4);

        // With 10 cols, model index 50 is on row 5 -> scroll_y = 5.25 * new_stride!
        let new_y = compute_anchor_scroll_y(anchor_idx, frac, 10, 120.0, 2400.0, 600.0);
        assert!((new_y - 5.25 * 120.0).abs() < 1e-3);
    }

    #[test]
    fn detailed_filter_exclusion_and_sorting_work() {
        let mut browser = GridBrowser::default();
        let (gen, _) = browser.begin_scan(PathBuf::from("/root"));
        browser.append_scan_batch(
            gen,
            vec![
                mk("beta", "game_a/sub", ModelFileKind::P2lrt, 500, 10),
                mk("alpha_doa", "game_a", ModelFileKind::Model3Json, 200, 30),
                mk("gamma", "game_b", ModelFileKind::Moc3, 900, 20),
            ],
        );

        // Default: Name ascending -> alpha_doa (1), beta (0), gamma (2)
        assert_eq!(browser.filtered, vec![1, 0, 2]);

        // Sort by size descending -> gamma (900), beta (500), alpha_doa (200)
        browser.set_sort(GridSortBy::Size);
        browser.refresh_filter(false);
        assert_eq!(browser.filtered, vec![2, 0, 1]);

        // Exclude `-doa` + filter to `game_a` -> only beta (0)
        browser.set_folder_filter(Some("game_a".into()));
        browser.search_query = "-doa".into();
        browser.refresh_filter(false);
        assert_eq!(browser.filtered, vec![0]);

        // Format filter: only Moc3 after reset -> gamma (2)
        browser.reset_filters();
        browser.kind_mask = KIND_BIT_MOC3;
        browser.filter_dirty = true;
        browser.refresh_filter(false);
        assert_eq!(browser.filtered, vec![2]);
    }

    #[test]
    fn grid_loader_pool_shutdown_now_is_immediate_and_idempotent() {
        let mut pool = GridLoaderPool::new(|_| {});
        let start = Instant::now();
        pool.shutdown_now();
        pool.shutdown_now(); // idempotent
        assert!(start.elapsed() < Duration::from_millis(200));
        // Further requests after shutdown are safely ignored.
        pool.sync_requests(1, &[(0, 512, PathBuf::from("nonexistent.moc3"))]);
    }

    #[test]
    fn grid_browser_prepare_fast_exit_cancels_scan_and_clears_state() {
        let mut browser = GridBrowser::default();
        let (_gen, cancel) = browser.begin_scan(PathBuf::from("/root"));
        assert!(!cancel.load(Ordering::Acquire));
        browser.prepare_fast_exit();
        assert!(cancel.load(Ordering::Acquire));
        assert_eq!(browser.ready_count(), 0);
        assert_eq!(browser.visible_count(), 0);
    }
}
