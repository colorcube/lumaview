//! On-demand directory scanner, natural sorting, prioritized background decoder,
//! RAM LRU cache, and color-managed thumbnail cache for LumaView.
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unimplemented,
        clippy::todo,
        clippy::unreachable
    )
)]

use lumaview_cms::{DisplayColorSpace, RgbaBuffer16};
use lumaview_codecs::{
    CodecError, DecodedImage, ImageFormatKind, is_supported_candidate_path, load_image_file,
    load_thumbnail_file,
};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_RAM_CACHE_IMAGES: usize = 5;
const MAX_RAM_CACHE_BYTES: usize = 768 * 1024 * 1024;
const MAX_THUMB_CACHE_ENTRIES: usize = 512;
pub const THUMBNAIL_MAX_EDGE: u32 = 256;

/// Callback invoked from the worker thread whenever a decode/thumbnail result is ready.
pub type WakeupCallback = Arc<dyn Fn() + Send + Sync>;

/// Structured, locale-independent error codes surfaced across the FFI boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CatalogErrorCode {
    None = 0,
    Io = 1,
    UnsupportedFormat = 2,
    RawRejected = 3,
    DecodeFailed = 4,
}

impl CatalogErrorCode {
    pub fn from_codec_error(err: &CodecError) -> Self {
        match err {
            CodecError::Io { .. } => Self::Io,
            CodecError::UnsupportedRawFormat { .. } => Self::RawRejected,
            CodecError::UnsupportedFormat(_) => Self::UnsupportedFormat,
            CodecError::UnsupportedDimensions { .. } | CodecError::Decode { .. } => {
                Self::DecodeFailed
            }
        }
    }
}

/// Lightweight metadata for a catalog entry (no file decode needed).
#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub path: PathBuf,
    pub file_name: String,
    pub file_size: u64,
    pub mtime_ns: u128,
}

impl CatalogEntry {
    pub fn from_path(path: PathBuf) -> Self {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string());
        let (file_size, mtime_ns) = fs::metadata(&path)
            .ok()
            .map(|m| {
                let sz = m.len();
                let ns = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                (sz, ns)
            })
            .unwrap_or((0, 0));
        Self {
            path,
            file_name,
            file_size,
            mtime_ns,
        }
    }
}

/// Fully rendered thumbnail in the active `DisplayColorSpace` (`RGBA8` for fast GPU upload).
#[derive(Debug, Clone)]
pub struct ThumbnailData {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
    pub display_space: DisplayColorSpace,
    pub generation: u64,
}

/// Lightweight metadata extracted from a decoded image (no source pixel buffer retained).
#[derive(Debug, Clone)]
pub struct ImageMetadata {
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    pub bit_depth_per_channel: u8,
    pub format: ImageFormatKind,
    pub profile_name: String,
    pub exif_orientation: u8,
    pub camera_model: Option<String>,
    pub exposure_info: Option<String>,
}

impl ImageMetadata {
    fn from_decoded(decoded: &DecodedImage) -> Self {
        Self {
            width: decoded.width(),
            height: decoded.height(),
            has_alpha: decoded.has_alpha,
            bit_depth_per_channel: decoded.bit_depth_per_channel,
            format: decoded.format,
            profile_name: decoded.profile_name.clone(),
            exif_orientation: decoded.exif_orientation,
            camera_model: decoded.camera_model.clone(),
            exposure_info: decoded.exposure_info.clone(),
        }
    }
}

#[derive(Debug)]
struct PreparedImage {
    meta: ImageMetadata,
    display_rgba16: Arc<RgbaBuffer16>,
    display_space: DisplayColorSpace,
}

/// Currently active decoded image together with its 16-bit display-transformed texture buffer.
#[derive(Debug)]
pub struct ActiveImageState {
    pub path: PathBuf,
    pub file_name: String,
    pub file_size: u64,
    pub source: ImageMetadata,
    pub display_rgba16: Arc<RgbaBuffer16>,
    pub display_space: DisplayColorSpace,
    pub texture_generation: u64,
}

/// Natural case-insensitive filename comparison (`IMG_2` sorts before `IMG_10`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let (mut i, mut j) = (0usize, 0usize);

    while i < ab.len() && j < bb.len() {
        let ca = ab[i];
        let cb = bb[j];
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let start_a = i;
            let start_b = j;
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let num_a = &ab[start_a..i];
            let num_b = &bb[start_b..j];
            let trim_a = strip_leading_zeros(num_a);
            let trim_b = strip_leading_zeros(num_b);
            match trim_a.len().cmp(&trim_b.len()) {
                Ordering::Equal => match trim_a.cmp(trim_b) {
                    Ordering::Equal => {
                        // Shorter leading-zero count first for determinism.
                        match num_a.len().cmp(&num_b.len()) {
                            Ordering::Equal => continue,
                            ord => return ord,
                        }
                    }
                    ord => return ord,
                },
                ord => return ord,
            }
        } else {
            let la = ca.to_ascii_lowercase();
            let lb = cb.to_ascii_lowercase();
            if la != lb {
                return la.cmp(&lb);
            }
            i += 1;
            j += 1;
        }
    }

    ab.len().cmp(&bb.len()).then_with(|| a.cmp(b))
}

fn strip_leading_zeros(bytes: &[u8]) -> &[u8] {
    let first_nz = bytes.iter().position(|&b| b != b'0').unwrap_or(bytes.len());
    if first_nz == bytes.len() {
        b"0"
    } else {
        &bytes[first_nz..]
    }
}

/// Scans a directory for supported non-RAW image files, sorted naturally.
pub fn scan_directory(dir: &Path) -> std::io::Result<Vec<CatalogEntry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(dir)? {
        let Ok(entry) = item else {
            continue;
        };
        let path = entry.path();
        if !is_supported_candidate_path(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().to_string();
        let file_size = meta.len();
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        entries.push(CatalogEntry {
            path,
            file_name,
            file_size,
            mtime_ns,
        });
    }
    entries.sort_by(|a, b| natural_cmp(&a.file_name, &b.file_name));
    Ok(entries)
}

#[derive(Debug)]
enum CatalogMode {
    Empty,
    /// Strict lazy single-file mode: NO directory scan has occurred!
    SingleUnscanned {
        entry: CatalogEntry,
    },
    /// Directory has been scanned on demand (or opened explicitly).
    ScannedDirectory {
        dir: PathBuf,
        entries: Vec<CatalogEntry>,
        current_index: Option<usize>,
    },
}

struct FullDecodeJob {
    generation: u64,
    path: PathBuf,
    display_space: DisplayColorSpace,
}

struct PreloadJob {
    path: PathBuf,
    display_space: DisplayColorSpace,
}

struct ThumbJob {
    entry: CatalogEntry,
    display_space: DisplayColorSpace,
}

#[derive(Default)]
struct JobQueues {
    shutdown: bool,
    active_job: Option<FullDecodeJob>,
    preload_jobs: VecDeque<PreloadJob>,
    thumb_jobs: VecDeque<ThumbJob>,
}

enum WorkerResult {
    ActiveDecoded {
        generation: u64,
        path: PathBuf,
        prepared: Arc<PreparedImage>,
    },
    ActiveFailed {
        generation: u64,
        code: CatalogErrorCode,
        detail: String,
    },
    Preloaded {
        path: PathBuf,
        prepared: Arc<PreparedImage>,
    },
    ThumbnailReady {
        path: PathBuf,
        thumb: ThumbnailData,
    },
    ThumbnailFailed {
        path: PathBuf,
    },
}

struct SharedWorkerState {
    queues: Mutex<JobQueues>,
    condvar: Condvar,
    active_generation: AtomicU64,
    active_decoding_count: AtomicUsize,
    results: Mutex<Vec<WorkerResult>>,
    wakeup: Mutex<Option<WakeupCallback>>,
    cache_dir: Option<PathBuf>,
    cancel_flag: AtomicBool,
}

struct ActiveBusyGuard<'a>(&'a SharedWorkerState);

impl Drop for ActiveBusyGuard<'_> {
    fn drop(&mut self) {
        self.0
            .active_decoding_count
            .fetch_sub(1, AtomicOrdering::SeqCst);
        self.0.condvar.notify_all();
    }
}

impl SharedWorkerState {
    fn push_result(&self, res: WorkerResult) {
        if let Ok(mut guard) = self.results.lock() {
            guard.push(res);
        }
        if let Ok(cb_guard) = self.wakeup.lock()
            && let Some(ref cb) = *cb_guard
        {
            cb();
        }
    }
}

/// Manages the catalog (lazy single-file or scanned directory), background worker,
/// RAM LRU cache, and persistent XDG thumbnail cache.
pub struct CatalogController {
    mode: CatalogMode,
    display_space: DisplayColorSpace,
    active_image: Option<ActiveImageState>,
    is_loading: bool,
    last_error: Option<(CatalogErrorCode, String)>,
    texture_gen_counter: u64,
    thumb_gen_counter: u64,
    request_gen_counter: u64,
    ram_lru: HashMap<PathBuf, Arc<PreparedImage>>,
    ram_lru_order: VecDeque<PathBuf>,
    ram_lru_bytes: usize,
    thumbs: HashMap<PathBuf, ThumbnailData>,
    thumb_order: VecDeque<PathBuf>,
    thumbs_in_flight: HashSet<PathBuf>,
    thumbs_failed: HashSet<PathBuf>,
    shared: Arc<SharedWorkerState>,
    workers: Vec<JoinHandle<()>>,
}

impl CatalogController {
    pub fn new(display_space: DisplayColorSpace, wakeup: Option<WakeupCallback>) -> Self {
        let cache_dir = resolve_thumbnail_cache_dir();
        let shared = Arc::new(SharedWorkerState {
            queues: Mutex::new(JobQueues::default()),
            condvar: Condvar::new(),
            active_generation: AtomicU64::new(0),
            active_decoding_count: AtomicUsize::new(0),
            results: Mutex::new(Vec::new()),
            wakeup: Mutex::new(wakeup),
            cache_dir,
            cancel_flag: AtomicBool::new(false),
        });
        let mut workers = Vec::new();
        // 2 dedicated interactive threads handle active decodes + preloads (never blocked by thumbnails).
        for i in 0..2 {
            let active_state = Arc::clone(&shared);
            if let Ok(handle) = thread::Builder::new()
                .name(format!("lumaview-active-{i}"))
                .spawn(move || worker_loop(active_state, true))
            {
                workers.push(handle);
            }
        }
        // 2 dedicated thumbnail threads pause automatically whenever an active image is decoding.
        for i in 0..2 {
            let thumb_state = Arc::clone(&shared);
            if let Ok(handle) = thread::Builder::new()
                .name(format!("lumaview-thumb-{i}"))
                .spawn(move || worker_loop(thumb_state, false))
            {
                workers.push(handle);
            }
        }

        Self {
            mode: CatalogMode::Empty,
            display_space,
            active_image: None,
            is_loading: false,
            last_error: None,
            texture_gen_counter: 0,
            thumb_gen_counter: 0,
            request_gen_counter: 0,
            ram_lru: HashMap::new(),
            ram_lru_order: VecDeque::new(),
            ram_lru_bytes: 0,
            thumbs: HashMap::new(),
            thumb_order: VecDeque::new(),
            thumbs_in_flight: HashSet::new(),
            thumbs_failed: HashSet::new(),
            shared,
            workers,
        }
    }

    pub fn set_wakeup_callback(&self, wakeup: Option<WakeupCallback>) {
        if let Ok(mut guard) = self.shared.wakeup.lock() {
            *guard = wakeup;
        }
    }

    pub fn display_space(&self) -> DisplayColorSpace {
        self.display_space
    }

    /// Updates the display handoff color space. Invalidates prepared buffers and re-prepares
    /// the currently open image asynchronously in the background.
    pub fn set_display_space(&mut self, space: DisplayColorSpace) {
        if self.display_space == space {
            return;
        }
        self.display_space = space;
        self.ram_lru.clear();
        self.ram_lru_order.clear();
        self.ram_lru_bytes = 0;
        // Invalidate cached thumbnails so they match the new display space.
        self.thumbs.clear();
        self.thumb_order.clear();
        self.thumbs_in_flight.clear();
        self.thumbs_failed.clear();
        if let Some(path) = self.active_image.as_ref().map(|a| a.path.clone()) {
            self.request_active_decode(&path, false);
        }
    }

    /// Returns `true` if the parent directory has been scanned.
    pub fn is_directory_scanned(&self) -> bool {
        matches!(self.mode, CatalogMode::ScannedDirectory { .. })
    }

    pub fn current_directory(&self) -> Option<&Path> {
        match &self.mode {
            CatalogMode::Empty => None,
            CatalogMode::SingleUnscanned { entry } => entry.path.parent(),
            CatalogMode::ScannedDirectory { dir, .. } => Some(dir.as_path()),
        }
    }

    pub fn entries(&self) -> &[CatalogEntry] {
        match &self.mode {
            CatalogMode::Empty => &[],
            CatalogMode::SingleUnscanned { entry } => std::slice::from_ref(entry),
            CatalogMode::ScannedDirectory { entries, .. } => entries.as_slice(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries().len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries().is_empty()
    }

    pub fn current_index(&self) -> Option<usize> {
        match &self.mode {
            CatalogMode::Empty => None,
            CatalogMode::SingleUnscanned { .. } => Some(0),
            CatalogMode::ScannedDirectory { current_index, .. } => *current_index,
        }
    }

    pub fn current_entry(&self) -> Option<&CatalogEntry> {
        let idx = self.current_index()?;
        self.entries().get(idx)
    }

    pub fn active_image(&self) -> Option<&ActiveImageState> {
        self.active_image.as_ref()
    }

    pub fn is_loading(&self) -> bool {
        self.is_loading
    }

    pub fn last_error(&self) -> Option<(CatalogErrorCode, &str)> {
        self.last_error.as_ref().map(|(c, s)| (*c, s.as_str()))
    }

    pub fn get_thumbnail(&self, index: usize) -> Option<&ThumbnailData> {
        let entry = self.entries().get(index)?;
        self.thumbs.get(&entry.path)
    }

    /// Opens a single file immediately. When `scan_parent_now` is `false` (default for
    /// `ViewMode::Single`), NO directory scan, NO preload, and NO thumbnail work is triggered.
    pub fn open_file(&mut self, path: impl AsRef<Path>, scan_parent_now: bool) {
        let raw_path = path.as_ref();
        let canonical = fs::canonicalize(raw_path).unwrap_or_else(|_| raw_path.to_path_buf());
        let entry = CatalogEntry::from_path(canonical.clone());

        self.last_error = None;
        self.thumbs.clear();
        self.thumb_order.clear();
        self.thumbs_in_flight.clear();
        self.thumbs_failed.clear();
        self.clear_background_queues();

        self.mode = CatalogMode::SingleUnscanned { entry };
        self.request_active_decode(&canonical, false);

        if scan_parent_now {
            self.ensure_directory_scanned();
        }
    }

    /// Explicitly opens and scans a directory (e.g. from File -> Open Folder).
    pub fn open_directory(&mut self, dir: impl AsRef<Path>) -> Result<usize, CatalogErrorCode> {
        let raw_dir = dir.as_ref();
        let canonical = fs::canonicalize(raw_dir).unwrap_or_else(|_| raw_dir.to_path_buf());
        let entries = scan_directory(&canonical).map_err(|e| {
            self.last_error = Some((CatalogErrorCode::Io, e.to_string()));
            CatalogErrorCode::Io
        })?;
        let count = entries.len();
        self.last_error = None;
        self.active_image = None;
        self.is_loading = false;
        self.thumbs.clear();
        self.thumb_order.clear();
        self.thumbs_in_flight.clear();
        self.thumbs_failed.clear();
        self.clear_background_queues();

        self.mode = CatalogMode::ScannedDirectory {
            dir: canonical,
            entries,
            current_index: (count > 0).then_some(0),
        };
        if let Some(first) = self.entries().first().map(|e| e.path.clone()) {
            self.request_active_decode(&first, false);
        }
        Ok(count)
    }

    /// Scans the parent directory on demand if not already scanned.
    /// Returns `true` if a scan was performed during this call.
    pub fn ensure_directory_scanned(&mut self) -> bool {
        let target_path = match &self.mode {
            CatalogMode::SingleUnscanned { entry } => entry.path.clone(),
            CatalogMode::Empty | CatalogMode::ScannedDirectory { .. } => return false,
        };
        let Some(parent) = target_path.parent().map(Path::to_path_buf) else {
            return false;
        };
        let Ok(entries) = scan_directory(&parent) else {
            return false;
        };
        let current_index = entries.iter().position(|e| e.path == target_path);
        self.mode = CatalogMode::ScannedDirectory {
            dir: parent,
            entries,
            current_index,
        };
        true
    }

    /// Selects an image by catalog index (scanning first if needed).
    pub fn select_index(&mut self, index: usize, schedule_preload: bool) -> bool {
        let count = self.len();
        if index >= count {
            return false;
        }
        let target_path = match &mut self.mode {
            CatalogMode::ScannedDirectory {
                entries,
                current_index,
                ..
            } => {
                *current_index = Some(index);
                entries.get(index).map(|e| e.path.clone())
            }
            CatalogMode::SingleUnscanned { entry } if index == 0 => Some(entry.path.clone()),
            _ => None,
        };
        let Some(path) = target_path else {
            return false;
        };
        self.last_error = None;
        self.request_active_decode(&path, schedule_preload);
        true
    }

    pub fn next_image(&mut self) -> bool {
        self.ensure_directory_scanned();
        let Some(cur) = self.current_index() else {
            return false;
        };
        let count = self.len();
        if count <= 1 {
            return false;
        }
        let next = (cur + 1) % count;
        self.select_index(next, true)
    }

    pub fn prev_image(&mut self) -> bool {
        self.ensure_directory_scanned();
        let Some(cur) = self.current_index() else {
            return false;
        };
        let count = self.len();
        if count <= 1 {
            return false;
        }
        let prev = if cur == 0 { count - 1 } else { cur - 1 };
        self.select_index(prev, true)
    }

    pub fn first_image(&mut self) -> bool {
        self.ensure_directory_scanned();
        if self.is_empty() {
            return false;
        }
        self.select_index(0, true)
    }

    pub fn last_image(&mut self) -> bool {
        self.ensure_directory_scanned();
        let count = self.len();
        if count == 0 {
            return false;
        }
        self.select_index(count - 1, true)
    }

    /// Requests background thumbnail decoding for `[first_idx, last_idx]` (inclusive).
    /// Callers only invoke this in Filmstrip or TileGrid mode.
    pub fn request_visible_thumbnails(&mut self, first_idx: usize, last_idx: usize) {
        if !self.is_directory_scanned() || self.is_empty() {
            return;
        }
        let max_idx = self.len().saturating_sub(1);
        let lo = first_idx.min(max_idx);
        let hi = last_idx.min(max_idx);
        let display_space = self.display_space;

        let mut new_jobs = Vec::new();
        for idx in lo..=hi {
            let Some(entry) = self.entries().get(idx).cloned() else {
                continue;
            };
            if self.thumbs.contains_key(&entry.path)
                || self.thumbs_in_flight.contains(&entry.path)
                || self.thumbs_failed.contains(&entry.path)
            {
                continue;
            }
            self.thumbs_in_flight.insert(entry.path.clone());
            new_jobs.push(ThumbJob {
                entry,
                display_space,
            });
        }
        if new_jobs.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.shared.queues.lock() {
            // Keep visible thumbnails prioritized at the front of the queue.
            for job in new_jobs.into_iter().rev() {
                guard.thumb_jobs.push_front(job);
            }
            // Cap queue length without leaking evicted paths in `thumbs_in_flight`.
            while guard.thumb_jobs.len() > 96 {
                if let Some(evicted) = guard.thumb_jobs.pop_back() {
                    self.thumbs_in_flight.remove(&evicted.entry.path);
                }
            }
            self.shared.condvar.notify_all();
        }
    }

    /// Clears the on-disk thumbnail cache under `~/.cache/lumaview/thumbs/`.
    pub fn clear_disk_thumbnail_cache(&self) {
        if let Some(ref dir) = self.shared.cache_dir
            && let Ok(read) = fs::read_dir(dir)
        {
            for entry in read.flatten() {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    /// Drains finished worker results into the controller state.
    /// Returns `true` if any active image or thumbnail state changed.
    pub fn poll_results(&mut self) -> bool {
        let drained: Vec<WorkerResult> = match self.shared.results.lock() {
            Ok(mut guard) => guard.drain(..).collect(),
            Err(_) => return false,
        };
        if drained.is_empty() {
            return false;
        }
        let mut changed = false;
        let active_gen = self.shared.active_generation.load(AtomicOrdering::SeqCst);

        for res in drained {
            match res {
                WorkerResult::ActiveDecoded {
                    generation,
                    path,
                    prepared,
                } => {
                    if prepared.display_space == self.display_space {
                        self.insert_ram_lru(path.clone(), Arc::clone(&prepared));
                    }
                    if generation == active_gen {
                        if prepared.display_space == self.display_space {
                            let meta = CatalogEntry::from_path(path.clone());
                            self.texture_gen_counter = self.texture_gen_counter.wrapping_add(1);
                            self.active_image = Some(ActiveImageState {
                                path,
                                file_name: meta.file_name,
                                file_size: meta.file_size,
                                source: prepared.meta.clone(),
                                display_rgba16: Arc::clone(&prepared.display_rgba16),
                                display_space: prepared.display_space,
                                texture_generation: self.texture_gen_counter,
                            });
                            self.is_loading = false;
                            self.last_error = None;
                            changed = true;
                        } else {
                            self.request_active_decode(&path, false);
                        }
                    }
                }
                WorkerResult::ActiveFailed {
                    generation,
                    code,
                    detail,
                } => {
                    if generation == active_gen {
                        self.active_image = None;
                        self.is_loading = false;
                        self.last_error = Some((code, detail));
                        changed = true;
                    }
                }
                WorkerResult::Preloaded { path, prepared } => {
                    if prepared.display_space == self.display_space {
                        self.insert_ram_lru(path, prepared);
                    }
                }
                WorkerResult::ThumbnailReady { path, mut thumb } => {
                    self.thumbs_in_flight.remove(&path);
                    if thumb.display_space == self.display_space {
                        self.thumb_gen_counter = self.thumb_gen_counter.wrapping_add(1);
                        thumb.generation = self.thumb_gen_counter;
                        self.insert_thumb_cache(path, thumb);
                        changed = true;
                    }
                }
                WorkerResult::ThumbnailFailed { path } => {
                    self.thumbs_in_flight.remove(&path);
                    self.thumbs_failed.insert(path);
                }
            }
        }
        changed
    }

    fn request_active_decode(&mut self, path: &Path, schedule_preload: bool) {
        self.request_gen_counter = self.request_gen_counter.wrapping_add(1);
        let generation = self.request_gen_counter;
        self.shared
            .active_generation
            .store(generation, AtomicOrdering::SeqCst);

        // Serve immediately from RAM LRU cache if already transformed for the active display space.
        if let Some(cached) = self.ram_lru.get(path).cloned()
            && cached.display_space == self.display_space
        {
            let entry = CatalogEntry::from_path(path.to_path_buf());
            self.texture_gen_counter = self.texture_gen_counter.wrapping_add(1);
            self.active_image = Some(ActiveImageState {
                path: path.to_path_buf(),
                file_name: entry.file_name,
                file_size: entry.file_size,
                source: cached.meta.clone(),
                display_rgba16: Arc::clone(&cached.display_rgba16),
                display_space: self.display_space,
                texture_generation: self.texture_gen_counter,
            });
            self.is_loading = false;
            self.last_error = None;
            if let Ok(mut guard) = self.shared.queues.lock() {
                guard.active_job = None;
            }
            if schedule_preload {
                self.enqueue_neighbor_preloads();
            }
            return;
        }

        self.is_loading = true;
        if let Ok(mut guard) = self.shared.queues.lock() {
            guard.active_job = Some(FullDecodeJob {
                generation,
                path: path.to_path_buf(),
                display_space: self.display_space,
            });
            self.shared.condvar.notify_all();
        }
        if schedule_preload {
            self.enqueue_neighbor_preloads();
        }
    }

    fn enqueue_neighbor_preloads(&self) {
        if !self.is_directory_scanned() {
            return;
        }
        let Some(cur) = self.current_index() else {
            return;
        };
        let count = self.len();
        if count <= 1 {
            return;
        }
        let next = (cur + 1) % count;
        let prev = if cur == 0 { count - 1 } else { cur - 1 };

        let mut candidates = Vec::new();
        for idx in [next, prev] {
            if let Some(entry) = self.entries().get(idx)
                && !self
                    .ram_lru
                    .get(&entry.path)
                    .is_some_and(|c| c.display_space == self.display_space)
            {
                candidates.push(PreloadJob {
                    path: entry.path.clone(),
                    display_space: self.display_space,
                });
            }
        }
        if candidates.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.shared.queues.lock() {
            guard.preload_jobs.clear();
            for job in candidates {
                guard.preload_jobs.push_back(job);
            }
            self.shared.condvar.notify_all();
        }
    }

    fn clear_background_queues(&self) {
        if let Ok(mut guard) = self.shared.queues.lock() {
            guard.active_job = None;
            guard.preload_jobs.clear();
            guard.thumb_jobs.clear();
        }
    }

    fn insert_ram_lru(&mut self, path: PathBuf, prepared: Arc<PreparedImage>) {
        let size = prepared.display_rgba16.byte_len();
        if self.ram_lru.contains_key(&path) {
            self.ram_lru_order.retain(|p| p != &path);
            self.ram_lru_order.push_back(path);
            return;
        }
        while self.ram_lru_order.len() >= MAX_RAM_CACHE_IMAGES
            || (self.ram_lru_bytes.saturating_add(size) > MAX_RAM_CACHE_BYTES
                && !self.ram_lru_order.is_empty())
        {
            if let Some(old_path) = self.ram_lru_order.pop_front()
                && let Some(old_img) = self.ram_lru.remove(&old_path)
            {
                self.ram_lru_bytes = self
                    .ram_lru_bytes
                    .saturating_sub(old_img.display_rgba16.byte_len());
            }
        }
        self.ram_lru_bytes = self.ram_lru_bytes.saturating_add(size);
        self.ram_lru_order.push_back(path.clone());
        self.ram_lru.insert(path, prepared);
    }

    fn insert_thumb_cache(&mut self, path: PathBuf, thumb: ThumbnailData) {
        if self.thumbs.contains_key(&path) {
            self.thumb_order.retain(|p| p != &path);
            self.thumb_order.push_back(path.clone());
            self.thumbs.insert(path, thumb);
            return;
        }
        while self.thumb_order.len() >= MAX_THUMB_CACHE_ENTRIES {
            if let Some(old) = self.thumb_order.pop_front() {
                self.thumbs.remove(&old);
            }
        }
        self.thumb_order.push_back(path.clone());
        self.thumbs.insert(path, thumb);
    }
}

impl Drop for CatalogController {
    fn drop(&mut self) {
        self.shared.cancel_flag.store(true, AtomicOrdering::SeqCst);
        if let Ok(mut guard) = self.shared.queues.lock() {
            guard.shutdown = true;
            guard.active_job = None;
            guard.preload_jobs.clear();
            guard.thumb_jobs.clear();
            self.shared.condvar.notify_all();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

enum NextTask {
    Active(FullDecodeJob),
    Preload(PreloadJob),
    Thumb(ThumbJob),
}

fn worker_loop(state: Arc<SharedWorkerState>, is_interactive: bool) {
    loop {
        let task = {
            let Ok(mut guard) = state.queues.lock() else {
                return;
            };
            loop {
                if guard.shutdown {
                    return;
                }
                if is_interactive {
                    if let Some(job) = guard.active_job.take() {
                        state
                            .active_decoding_count
                            .fetch_add(1, AtomicOrdering::SeqCst);
                        break NextTask::Active(job);
                    }
                    if let Some(job) = guard.preload_jobs.pop_front() {
                        break NextTask::Preload(job);
                    }
                } else if guard.active_job.is_none()
                    && state.active_decoding_count.load(AtomicOrdering::Acquire) == 0
                    && let Some(job) = guard.thumb_jobs.pop_front()
                {
                    break NextTask::Thumb(job);
                }
                guard = match state.condvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
        };

        match task {
            NextTask::Active(job) => {
                let _busy = ActiveBusyGuard(&state);
                if job.generation != state.active_generation.load(AtomicOrdering::SeqCst) {
                    continue;
                }
                match load_image_file(&job.path) {
                    Ok(decoded) => {
                        if job.generation != state.active_generation.load(AtomicOrdering::SeqCst) {
                            continue;
                        }
                        let meta = ImageMetadata::from_decoded(&decoded);
                        let display_rgba16 =
                            Arc::new(decoded.into_display_rgba16(job.display_space));
                        state.push_result(WorkerResult::ActiveDecoded {
                            generation: job.generation,
                            path: job.path,
                            prepared: Arc::new(PreparedImage {
                                meta,
                                display_rgba16,
                                display_space: job.display_space,
                            }),
                        });
                    }
                    Err(err) => {
                        let code = CatalogErrorCode::from_codec_error(&err);
                        state.push_result(WorkerResult::ActiveFailed {
                            generation: job.generation,
                            code,
                            detail: err.to_string(),
                        });
                    }
                }
            }
            NextTask::Preload(job) => {
                if state.cancel_flag.load(AtomicOrdering::Relaxed) {
                    return;
                }
                if let Ok(decoded) = load_image_file(&job.path) {
                    let meta = ImageMetadata::from_decoded(&decoded);
                    let display_rgba16 = Arc::new(decoded.into_display_rgba16(job.display_space));
                    state.push_result(WorkerResult::Preloaded {
                        path: job.path,
                        prepared: Arc::new(PreparedImage {
                            meta,
                            display_rgba16,
                            display_space: job.display_space,
                        }),
                    });
                }
            }
            NextTask::Thumb(job) => {
                if state.cancel_flag.load(AtomicOrdering::Relaxed) {
                    return;
                }
                if let Some(cached) = state
                    .cache_dir
                    .as_deref()
                    .and_then(|d| read_disk_thumb(d, &job.entry, job.display_space))
                {
                    state.push_result(WorkerResult::ThumbnailReady {
                        path: job.entry.path,
                        thumb: cached,
                    });
                    continue;
                }
                match load_thumbnail_file(&job.entry.path, THUMBNAIL_MAX_EDGE, job.display_space) {
                    Ok(small) => {
                        let thumb = ThumbnailData {
                            width: small.width,
                            height: small.height,
                            rgba8: small.to_rgba8_vec(),
                            display_space: job.display_space,
                            generation: 0,
                        };
                        if let Some(ref dir) = state.cache_dir {
                            write_disk_thumb(dir, &job.entry, &thumb);
                        }
                        state.push_result(WorkerResult::ThumbnailReady {
                            path: job.entry.path,
                            thumb,
                        });
                    }
                    Err(_) => {
                        state.push_result(WorkerResult::ThumbnailFailed {
                            path: job.entry.path,
                        });
                    }
                }
            }
        }
    }
}

fn resolve_thumbnail_cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    let dir = base.join("lumaview").join("thumbs");
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn thumb_cache_key(entry: &CatalogEntry, space: DisplayColorSpace) -> String {
    // 64-bit FNV-1a hash over path + size + mtime + display color space.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(entry.path.to_string_lossy().as_bytes());
    feed(&entry.file_size.to_le_bytes());
    feed(&entry.mtime_ns.to_le_bytes());
    feed(&[space as u8]);
    format!("{h:016x}.lvt")
}

const THUMB_MAGIC: &[u8; 5] = b"LVTH1";

fn read_disk_thumb(
    cache_dir: &Path,
    entry: &CatalogEntry,
    space: DisplayColorSpace,
) -> Option<ThumbnailData> {
    let path = cache_dir.join(thumb_cache_key(entry, space));
    let bytes = fs::read(path).ok()?;
    if bytes.len() < 14 || bytes.get(0..5) != Some(THUMB_MAGIC) {
        return None;
    }
    let w = u32::from_le_bytes(bytes.get(5..9)?.try_into().ok()?);
    let h = u32::from_le_bytes(bytes.get(9..13)?.try_into().ok()?);
    let sp = *bytes.get(13)?;
    if sp != space as u8 || w == 0 || h == 0 || w > THUMBNAIL_MAX_EDGE || h > THUMBNAIL_MAX_EDGE {
        return None;
    }
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    let rgba8 = bytes.get(14..)?.to_vec();
    if rgba8.len() != expected {
        return None;
    }
    Some(ThumbnailData {
        width: w,
        height: h,
        rgba8,
        display_space: space,
        generation: 0,
    })
}

fn write_disk_thumb(cache_dir: &Path, entry: &CatalogEntry, thumb: &ThumbnailData) {
    let mut buf = Vec::with_capacity(14 + thumb.rgba8.len());
    buf.extend_from_slice(THUMB_MAGIC);
    buf.extend_from_slice(&thumb.width.to_le_bytes());
    buf.extend_from_slice(&thumb.height.to_le_bytes());
    buf.push(thumb.display_space as u8);
    buf.extend_from_slice(&thumb.rgba8);
    let path = cache_dir.join(thumb_cache_key(entry, thumb.display_space));
    let tmp = cache_dir.join(format!(
        "{}.{}.tmp",
        thumb_cache_key(entry, thumb.display_space),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos())
    ));
    if fs::write(&tmp, &buf).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn natural_sort_orders_numeric_suffixes_and_skips_raw() {
        let mut names = vec!["IMG_10.jpg", "IMG_2.jpg", "img_1.avif", "IMG_20.jxl"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec!["img_1.avif", "IMG_2.jpg", "IMG_10.jpg", "IMG_20.jxl"]
        );

        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.png"), b"1").unwrap();
        fs::write(dir.path().join("b.cr3"), b"2").unwrap();
        fs::write(dir.path().join("c.dng"), b"3").unwrap();
        fs::write(dir.path().join("d.avif"), b"4").unwrap();
        fs::write(dir.path().join("e.jxl"), b"5").unwrap();
        fs::write(dir.path().join("notes.txt"), b"6").unwrap();

        let scanned = scan_directory(dir.path()).unwrap();
        let files: Vec<&str> = scanned.iter().map(|e| e.file_name.as_str()).collect();
        assert_eq!(files, vec!["a.png", "d.avif", "e.jxl"]);
    }

    #[test]
    fn opening_single_file_does_not_scan_parent_directory_until_needed() {
        let dir = tempfile::tempdir().unwrap();
        let p1 = dir.path().join("01.png");
        let p2 = dir.path().join("02.png");
        let p3 = dir.path().join("03.cr2");

        std::fs::write(&p1, create_tiny_png(255, 0, 0)).unwrap();
        std::fs::write(&p2, create_tiny_png(0, 255, 0)).unwrap();
        std::fs::write(&p3, b"fake raw").unwrap();

        let mut cat = CatalogController::new(DisplayColorSpace::Srgb, None);
        cat.open_file(&p1, false);
        assert!(!cat.is_directory_scanned());
        assert_eq!(cat.len(), 1);

        // Wait for the single image decode to complete.
        let deadline = Instant::now() + Duration::from_secs(3);
        while cat.active_image().is_none() && Instant::now() < deadline {
            cat.poll_results();
            thread::sleep(Duration::from_millis(5));
        }
        assert!(cat.active_image().is_some());
        assert!(
            !cat.is_directory_scanned(),
            "single image decode must not scan directory"
        );

        // Navigating triggers the on-demand directory scan (skipping RAW).
        assert!(cat.next_image());
        assert!(cat.is_directory_scanned());
        assert_eq!(cat.len(), 2);
        assert_eq!(cat.current_index(), Some(1));
    }

    #[test]
    fn selecting_filmstrip_items_after_thumbnails_idle_never_drops_wakeup() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = Vec::new();
        for i in 0..6u8 {
            let p = dir.path().join(format!("{i:02}.bmp"));
            std::fs::write(&p, create_tiny_png(i.saturating_mul(40), 100, 200)).unwrap();
            paths.push(p);
        }

        let mut cat = CatalogController::new(DisplayColorSpace::DisplayP3, None);
        assert_eq!(cat.open_directory(dir.path()).unwrap(), 6);
        cat.request_visible_thumbnails(0, 5);

        // Wait until all 6 thumbnails finish and all workers are parked idle on condvar.
        let deadline = Instant::now() + Duration::from_secs(5);
        while (0..6).any(|i| cat.get_thumbnail(i).is_none()) && Instant::now() < deadline {
            cat.poll_results();
            thread::sleep(Duration::from_millis(5));
        }
        assert!((0..6).all(|i| cat.get_thumbnail(i).is_some()));

        // Rapid non-adjacent selections must never lose a condvar wakeup.
        for idx in [0usize, 4, 1, 5, 2, 3, 0, 5, 2] {
            assert!(cat.select_index(idx, true));
            let expected_name = format!("{idx:02}.bmp");
            let step_deadline = Instant::now() + Duration::from_secs(3);
            while cat
                .active_image()
                .is_none_or(|a| a.file_name != expected_name)
                && Instant::now() < step_deadline
            {
                cat.poll_results();
                thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(
                cat.active_image().map(|a| a.file_name.as_str()),
                Some(expected_name.as_str()),
                "selection for index {idx} dropped wakeup or failed to complete"
            );
        }
    }

    fn create_tiny_png(r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut out = Vec::new();
        // 2x2 24-bit BMP (54-byte header + 16 bytes pixel rows padded to 4 bytes).
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&70u32.to_le_bytes()); // file size
        out.extend_from_slice(&0u32.to_le_bytes()); // reserved
        out.extend_from_slice(&54u32.to_le_bytes()); // data offset
        out.extend_from_slice(&40u32.to_le_bytes()); // DIB size
        out.extend_from_slice(&2i32.to_le_bytes()); // width
        out.extend_from_slice(&2i32.to_le_bytes()); // height
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&24u16.to_le_bytes()); // bpp
        out.extend_from_slice(&0u32.to_le_bytes()); // compression
        out.extend_from_slice(&16u32.to_le_bytes()); // image size
        out.extend_from_slice(&[0u8; 16]);
        // Two rows of 2 BGR pixels + 2 bytes padding.
        out.extend_from_slice(&[b, g, r, b, g, r, 0, 0]);
        out.extend_from_slice(&[b, g, r, b, g, r, 0, 0]);
        out
    }
}
