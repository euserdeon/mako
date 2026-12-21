//! Background workers for Launch Library 2 full-feed pagination, disk caching,
//! and asynchronous mission/rocket image downloading + WIC decoding.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use shell_core::IconBitmap;
use space_core::{
    CACHE_FILE, Launch, SpaceCache, load_cache, merge_launches, parse_ll2_page, save_cache,
};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad, WICRect,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::core::{Interface, PCWSTR};

use crate::settings::default_dock_config_path;
use crate::settings_window::SettingsWakeHandle;
use crate::tracker::to_wide_null;

use super::http::http_get;
use super::map::TileKey;

/// Launch Library 2 v2.3.0 upcoming launches endpoint (`mode=detailed`, max 100 per page).
const LL2_UPCOMING_URL: &str =
    "https://ll.thespacedevs.com/2.3.0/launches/upcoming/?mode=detailed&limit=100";

/// Minimum interval between automatic Launch Library 2 syncs: 1.6 hours (96 minutes),
/// persisted across restarts via `space_cache.json`'s `fetched_at_unix_ms` so the
/// free-tier 15 req/hour rate limit is never exceeded.
pub(super) const SYNC_INTERVAL_MS: i64 = 96 * 60 * 1_000;
/// Safety cap on paginated LL2 pages (10 pages = up to 1,000 launches).
const MAX_PAGES: usize = 10;

pub(super) enum WorkerCommand {
    /// Retry initial sync only if the local cache is still empty (e.g. opened offline).
    RetryIfEmpty,
    /// Wake the sleeping timer thread so it exits cleanly on shutdown.
    Stop,
}

pub(super) struct PhotoRequest {
    pub key: String,
    pub url: String,
    pub width: u32,
    pub height: u32,
}

const TILE_WORKERS: usize = 6;
const MAX_PENDING_TILES: usize = 28;

/// Shared LIFO queue for map tiles: newest visible tiles always fetch first across 6 parallel threads,
/// while stale off-screen tiles are dropped immediately.
struct TileQueue {
    state: Mutex<VecDeque<TileKey>>,
    cv: Condvar,
}

impl TileQueue {
    fn new() -> Self {
        Self {
            state: Mutex::new(VecDeque::new()),
            cv: Condvar::new(),
        }
    }

    fn push_front(&self, tile: TileKey) {
        if let Ok(mut q) = self.state.lock() {
            q.push_front(tile);
            while q.len() > MAX_PENDING_TILES {
                q.pop_back();
            }
            self.cv.notify_one();
        }
    }

    fn clear(&self) {
        if let Ok(mut q) = self.state.lock() {
            q.clear();
        }
    }

    fn pop(&self, stop: &AtomicBool) -> Option<TileKey> {
        let mut q = self.state.lock().ok()?;
        loop {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(tile) = q.pop_front() {
                return Some(tile);
            }
            q = self.cv.wait(q).ok()?;
        }
    }

    fn wake_all(&self) {
        self.cv.notify_all();
    }
}

pub(super) enum WorkerEvent {
    CacheLoaded {
        launches: Vec<Launch>,
        total_count: usize,
        fetched_at_unix_ms: i64,
    },
    SyncStarted,
    PageLoaded {
        launches: Vec<Launch>,
        total_count: usize,
        fetched_at_unix_ms: i64,
        done: bool,
    },
    RateLimited,
    SyncFailed,
    ImageReady {
        key: String,
        bitmap: IconBitmap,
    },
    TileReady {
        tile: TileKey,
        bitmap: IconBitmap,
    },
}

pub(super) struct SpaceWorker {
    cmd_tx: Sender<WorkerCommand>,
    img_tx: Sender<PhotoRequest>,
    tile_queue: Arc<TileQueue>,
    pub events: Receiver<WorkerEvent>,
    stop: Arc<AtomicBool>,
    api_thread: Option<JoinHandle<()>>,
    img_thread: Option<JoinHandle<()>>,
    tile_threads: Vec<JoinHandle<()>>,
    requested_images: HashSet<String>,
    requested_tiles: HashSet<TileKey>,
}

pub(super) fn default_cache_path() -> PathBuf {
    default_dock_config_path().with_file_name(CACHE_FILE)
}

pub(super) fn default_images_dir() -> PathBuf {
    default_dock_config_path().with_file_name("space_images")
}

pub(super) fn unix_ms_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl SpaceWorker {
    pub(super) fn spawn(wake: SettingsWakeHandle) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
        let (img_tx, img_rx) = mpsc::channel::<PhotoRequest>();
        let (ev_tx, ev_rx) = mpsc::channel::<WorkerEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let tile_queue = Arc::new(TileQueue::new());

        let api_tx = ev_tx.clone();
        let api_wake = wake;
        let api_stop = Arc::clone(&stop);
        let api_thread = thread::Builder::new()
            .name("mako-space-api".into())
            .spawn(move || run_api_worker(cmd_rx, api_tx, api_wake, api_stop))
            .ok();

        let photo_tx = ev_tx.clone();
        let img_stop = Arc::clone(&stop);
        let img_thread = thread::Builder::new()
            .name("mako-space-photos".into())
            .spawn(move || run_photo_worker(img_rx, photo_tx, wake, img_stop))
            .ok();

        let mut tile_threads = Vec::with_capacity(TILE_WORKERS);
        for i in 0..TILE_WORKERS {
            let tq = Arc::clone(&tile_queue);
            let ttx = ev_tx.clone();
            let tstop = Arc::clone(&stop);
            if let Ok(h) = thread::Builder::new()
                .name(format!("mako-space-tile-{i}"))
                .spawn(move || run_tile_worker(tq, ttx, wake, tstop))
            {
                tile_threads.push(h);
            }
        }

        Self {
            cmd_tx,
            img_tx,
            tile_queue,
            events: ev_rx,
            stop,
            api_thread,
            img_thread,
            tile_threads,
            requested_images: HashSet::new(),
            requested_tiles: HashSet::new(),
        }
    }

    pub(super) fn request_retry_if_empty(&self) {
        let _ = self.cmd_tx.send(WorkerCommand::RetryIfEmpty);
    }

    /// Queues an asynchronous image decode if `key` has not been requested yet.
    pub(super) fn request_image(&mut self, key: String, url: &str, width: u32, height: u32) {
        if url.is_empty() || width == 0 || height == 0 {
            return;
        }
        if !self.requested_images.insert(key.clone()) {
            return;
        }
        let _ = self.img_tx.send(PhotoRequest {
            key,
            url: url.to_string(),
            width,
            height,
        });
    }

    /// Prioritizes the exact set of currently visible map tiles across the 6-thread LIFO pool.
    pub(super) fn request_visible_tiles(&mut self, tiles: &[TileKey]) {
        // Push in reverse so the first tiles in `tiles` sit at the very front of the LIFO stack.
        for &tile in tiles.iter().rev() {
            if self.requested_tiles.insert(tile) {
                self.tile_queue.push_front(tile);
            }
        }
    }

    /// Drops stale pending tile requests (e.g. when switching map style or launch) and allows
    /// evicted tiles to be requested again cleanly.
    pub(super) fn clear_pending_tiles(&mut self, keep_in_memory: &HashSet<TileKey>) {
        self.tile_queue.clear();
        self.requested_tiles.retain(|k| keep_in_memory.contains(k));
    }
}

impl Drop for SpaceWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.cmd_tx.send(WorkerCommand::Stop);
        self.tile_queue.wake_all();
        if let Some(h) = self.api_thread.take() {
            let _ = h;
        }
        if let Some(h) = self.img_thread.take() {
            let _ = h;
        }
        self.tile_threads.clear();
    }
}

fn run_api_worker(
    rx: Receiver<WorkerCommand>,
    tx: Sender<WorkerEvent>,
    wake: SettingsWakeHandle,
    stop: Arc<AtomicBool>,
) {
    let cache_path = default_cache_path();
    let mut last_fetched_ms: i64 = 0;
    let mut has_data = false;

    if let Some(cache) = load_cache(&cache_path)
        && !cache.launches.is_empty()
    {
        last_fetched_ms = cache.fetched_at_unix_ms;
        has_data = true;
        let _ = tx.send(WorkerEvent::CacheLoaded {
            launches: cache.launches,
            total_count: cache.total_count,
            fetched_at_unix_ms: cache.fetched_at_unix_ms,
        });
        wake.wake();
    }

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }

        let now = unix_ms_now();
        let elapsed = now.saturating_sub(last_fetched_ms);
        let needs_sync = !has_data || last_fetched_ms <= 0 || elapsed >= SYNC_INTERVAL_MS;

        if !needs_sync {
            let remaining_ms = (SYNC_INTERVAL_MS - elapsed).max(1_000) as u64;
            match rx.recv_timeout(std::time::Duration::from_millis(remaining_ms)) {
                Ok(WorkerCommand::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(WorkerCommand::RetryIfEmpty) => {
                    if has_data {
                        continue;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if stop.load(Ordering::Relaxed) {
                break;
            }
        }

        let _ = tx.send(WorkerEvent::SyncStarted);
        wake.wake();

        let mut next_url = Some(LL2_UPCOMING_URL.to_string());
        let mut accumulated: Vec<Launch> = Vec::new();
        let mut total_count: usize = 0;
        let mut pages_fetched = 0usize;
        let mut hit_rate_limit = false;
        let mut any_success = false;

        while let Some(url) = next_url.take() {
            if stop.load(Ordering::Relaxed) || pages_fetched >= MAX_PAGES {
                break;
            }
            match http_get(&url) {
                Ok(resp) if resp.status == 200 => {
                    let text = String::from_utf8_lossy(&resp.body);
                    match parse_ll2_page(&text) {
                        Ok(page) => {
                            any_success = true;
                            pages_fetched += 1;
                            if page.count > 0 {
                                total_count = page.count;
                            }
                            accumulated = merge_launches(&accumulated, page.launches);
                            next_url = page.next;
                            let done = next_url.is_none() || pages_fetched >= MAX_PAGES;
                            let ts = unix_ms_now();
                            let _ = tx.send(WorkerEvent::PageLoaded {
                                launches: accumulated.clone(),
                                total_count: total_count.max(accumulated.len()),
                                fetched_at_unix_ms: ts,
                                done,
                            });
                            wake.wake();
                        }
                        Err(_) => break,
                    }
                }
                Ok(resp) if resp.status == 429 => {
                    hit_rate_limit = true;
                    break;
                }
                _ => break,
            }
        }

        if any_success && !accumulated.is_empty() {
            let ts = unix_ms_now();
            last_fetched_ms = ts;
            has_data = true;
            let cache = SpaceCache {
                version: SpaceCache::CURRENT_VERSION,
                fetched_at_unix_ms: ts,
                total_count: total_count.max(accumulated.len()),
                launches: accumulated,
            };
            let _ = save_cache(&cache_path, &cache);
            if hit_rate_limit {
                let _ = tx.send(WorkerEvent::RateLimited);
                wake.wake();
            }
        } else if hit_rate_limit {
            // Back off for a full sync interval so we never hammer a rate-limited endpoint.
            last_fetched_ms = unix_ms_now();
            let _ = tx.send(WorkerEvent::RateLimited);
            wake.wake();
        } else {
            let _ = tx.send(WorkerEvent::SyncFailed);
            wake.wake();
            // If offline with no cache, wait until user clicks Retry or 5 min elapse.
            let wait = if has_data {
                last_fetched_ms = unix_ms_now();
                std::time::Duration::from_millis(SYNC_INTERVAL_MS as u64)
            } else {
                std::time::Duration::from_secs(300)
            };
            match rx.recv_timeout(wait) {
                Ok(WorkerCommand::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(WorkerCommand::RetryIfEmpty) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

fn run_photo_worker(
    rx: Receiver<PhotoRequest>,
    tx: Sender<WorkerEvent>,
    wake: SettingsWakeHandle,
    stop: Arc<AtomicBool>,
) {
    let dir = default_images_dir();
    let _ = fs::create_dir_all(&dir);

    while let Ok(req) = rx.recv() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let file_path = dir.join(format!("{:016x}.img", fnv1a_64(req.url.as_bytes())));
        if !file_path.is_file() {
            match http_get(&req.url) {
                Ok(resp) if resp.status == 200 && !resp.body.is_empty() => {
                    let tmp = file_path.with_extension(format!("tmp.{}", std::process::id()));
                    if fs::write(&tmp, &resp.body).is_ok() {
                        let _ = fs::rename(&tmp, &file_path);
                    }
                }
                _ => continue,
            }
        }
        if let Some(bitmap) = decode_cover_bitmap(&file_path, req.width, req.height) {
            let _ = tx.send(WorkerEvent::ImageReady {
                key: req.key,
                bitmap,
            });
            wake.wake();
        }
    }
}

fn run_tile_worker(
    queue: Arc<TileQueue>,
    tx: Sender<WorkerEvent>,
    wake: SettingsWakeHandle,
    stop: Arc<AtomicBool>,
) {
    let dir = default_images_dir();
    let _ = fs::create_dir_all(&dir);
    let tid = thread::current().id();

    while let Some(tile) = queue.pop(&stop) {
        let file_path = dir.join(format!(
            "tile_{}_{}_{}_{}.img",
            tile.layer.cache_tag(),
            tile.z,
            tile.x,
            tile.y
        ));
        if !file_path.is_file() {
            let url = tile.layer.tile_url(tile.z, tile.x, tile.y);
            match http_get(&url) {
                Ok(resp) if resp.status == 200 && !resp.body.is_empty() => {
                    let tmp = dir.join(format!(
                        "tile_{}_{}_{}_{}_{:?}.tmp",
                        tile.layer.cache_tag(),
                        tile.z,
                        tile.x,
                        tile.y,
                        tid
                    ));
                    if fs::write(&tmp, &resp.body).is_ok() && fs::rename(&tmp, &file_path).is_err()
                    {
                        let _ = fs::remove_file(&tmp);
                    }
                }
                _ => continue,
            }
        }
        let px = tile.layer.decode_px();
        if let Some(bitmap) = decode_cover_bitmap(&file_path, px, px) {
            let _ = tx.send(WorkerEvent::TileReady { tile, bitmap });
            wake.wake();
        }
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Decodes an image file via WIC with center-crop aspect-fill into `32bppPBGRA`.
fn decode_cover_bitmap(path: &Path, target_w: u32, target_h: u32) -> Option<IconBitmap> {
    if target_w == 0 || target_h == 0 {
        return None;
    }
    // SAFETY: Standard STA COM initialization balanced by RAII drop guard.
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let should_uninit = hr.is_ok();
    struct UninitGuard(bool);
    impl Drop for UninitGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Balances successful `CoInitializeEx`.
                unsafe { CoUninitialize() };
            }
        }
    }
    let _guard = UninitGuard(should_uninit);

    let wide = to_wide_null(&path.to_string_lossy());
    // SAFETY: Standard read-only WIC decode -> aspect-fill clip -> Fant scale -> 32bppPBGRA copy.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut src_w, mut src_h) = (0u32, 0u32);
        frame.GetSize(&mut src_w, &mut src_h).ok()?;
        if src_w == 0 || src_h == 0 {
            return None;
        }

        let target_aspect = target_w as f64 / target_h as f64;
        let src_aspect = src_w as f64 / src_h as f64;
        let (clip_x, clip_y, clip_w, clip_h) = if src_aspect > target_aspect {
            let cw = ((src_h as f64 * target_aspect).round() as u32).clamp(1, src_w);
            (((src_w - cw) / 2) as i32, 0i32, cw as i32, src_h as i32)
        } else {
            let ch = ((src_w as f64 / target_aspect).round() as u32).clamp(1, src_h);
            // Bias vertical crop slightly upward (35% from top) so rocket nosecones stay framed.
            (0i32, (((src_h - ch) as f64 * 0.35).round() as i32), src_w as i32, ch as i32)
        };

        let clipper = factory.CreateBitmapClipper().ok()?;
        let frame_src: IWICBitmapSource = frame.cast().ok()?;
        clipper
            .Initialize(
                &frame_src,
                &WICRect {
                    X: clip_x,
                    Y: clip_y,
                    Width: clip_w,
                    Height: clip_h,
                },
            )
            .ok()?;

        let scaler = factory.CreateBitmapScaler().ok()?;
        let clip_src: IWICBitmapSource = clipper.cast().ok()?;
        scaler
            .Initialize(
                &clip_src,
                target_w,
                target_h,
                WICBitmapInterpolationModeFant,
            )
            .ok()?;

        let converter = factory.CreateFormatConverter().ok()?;
        let scaled_src: IWICBitmapSource = scaler.cast().ok()?;
        converter
            .Initialize(
                &scaled_src,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let stride = target_w * 4;
        let mut pixels = vec![0u8; (stride * target_h) as usize];
        converter.CopyPixels(std::ptr::null(), stride, &mut pixels).ok()?;

        let bgra_premul: Vec<u32> = pixels
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        Some(IconBitmap {
            width: target_w,
            height: target_h,
            bgra_premul,
        })
    }
}
