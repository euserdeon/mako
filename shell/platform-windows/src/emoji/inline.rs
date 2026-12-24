//! Shared, lazy Direct2D/DirectWrite color emoji rasterizer for inline text (`TextEngine`).
//!
//! Reuses [`EmojiPen`] on a single on-demand MTA COM worker thread so:
//! - Direct2D/DirectWrite objects never cross threads (`Send + Sync` callers stay sound);
//! - No thread or DirectWrite font memory is allocated until an emoji is actually rendered;
//! - After [`IDLE_RELEASE`] without requests, all open [`EmojiPen`] instances are dropped and the
//!   worker exits cleanly (0 threads, 0% CPU/GPU, and DirectWrite font buffers returned to Windows).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, PoisonError, mpsc};
use std::time::Duration;

use shell_core::DockConfig;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use super::pack;
use super::pen::{EmojiPen, Face};

/// How long the inline emoji worker keeps DirectWrite pens warm before releasing them and exiting.
const IDLE_RELEASE: Duration = Duration::from_secs(2);
/// Maximum cached `(face, side, ink)` DirectWrite pens held simultaneously on the worker thread.
const MAX_OPEN_PENS: usize = 6;
/// Size used when answering `has` queries before a specific font size is requested.
const PROBE_SIDE: u32 = 24;

/// Rasterized premultiplied BGRA color emoji bitmap and baseline-relative metrics.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InlineEmojiBitmap {
    pub left: i32,
    pub bottom: i32,
    pub width: usize,
    pub height: usize,
    pub advance: f32,
    pub bgra_premul: Vec<u32>,
}

/// Computes `(square_side, emoji_diameter, bottom_offset, advance)` for inline text at `px`.
pub(crate) fn inline_metrics(px: f32) -> (u32, f32, i32, f32) {
    let clamped = px.clamp(8.0, 240.0);
    let side = (clamped * 1.14).round().clamp(10.0, 256.0) as u32;
    let emoji_size = (clamped * 1.02).min(side as f32 - 1.0).max(8.0);
    // Align the emoji's visual center to `baseline_y - 0.34 * px`, matching `TextEngine`'s
    // single-line vertical centering (`baseline_y = rect.center_y() + size_px * 0.34`).
    let bottom = (0.34 * clamped - (side as f32) * 0.5).round() as i32;
    let advance = side as f32 + (clamped * 0.06).max(1.0).round();
    (side, emoji_size, bottom, advance)
}

/// Returns whether a cluster is a regional-indicator country flag (which Windows' `Segoe UI Emoji`
/// draws as monochrome letters tinted with `ink`).
#[inline]
pub(crate) fn is_country_flag_cluster(cluster: &str) -> bool {
    let mut chars = cluster.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (
            Some('\u{1F1E6}'..='\u{1F1FF}'),
            Some('\u{1F1E6}'..='\u{1F1FF}'),
            None
        )
    )
}

/// Resolves the user's preferred color emoji face: Google Noto 3D when downloaded and enabled in
/// `dock.json`, otherwise Windows' `Segoe UI Emoji`.
pub(crate) fn preferred_inline_face() -> Face {
    if wants_noto_pack()
        && let Some(font_path) = pack::font()
    {
        return Face::File(font_path);
    }
    Face::Windows
}

fn wants_noto_pack() -> bool {
    let path = crate::chosen_dock_config().unwrap_or_else(|| {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("MakoShell")
            .join("dock.json")
    });
    let Ok(raw) = std::fs::read_to_string(path) else {
        return true;
    };
    DockConfig::from_json_str(&raw).map_or(true, |cfg| cfg.appearance().defaults.emoji_noto)
}

enum WorkerRequest {
    Has {
        face: Face,
        cluster: String,
        reply: mpsc::SyncSender<bool>,
    },
    Draw {
        face: Face,
        cluster: String,
        px: f32,
        ink: (u8, u8, u8),
        reply: mpsc::SyncSender<Option<InlineEmojiBitmap>>,
    },
}

struct WorkerSlot {
    queue: Vec<WorkerRequest>,
    running: bool,
}

struct WorkerState {
    slot: Mutex<WorkerSlot>,
    wake: Condvar,
}

static WORKER: WorkerState = WorkerState {
    slot: Mutex::new(WorkerSlot {
        queue: Vec::new(),
        running: false,
    }),
    wake: Condvar::new(),
};

fn dispatch(req: WorkerRequest) {
    let mut slot = WORKER.slot.lock().unwrap_or_else(PoisonError::into_inner);
    slot.queue.push(req);
    if !slot.running {
        slot.running = true;
        let spawned = std::thread::Builder::new()
            .name("mako-inline-emoji".into())
            .spawn(worker_main);
        if spawned.is_err() {
            slot.running = false;
            slot.queue.clear();
        }
    }
    WORKER.wake.notify_one();
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct PenKey {
    face: Face,
    side: u32,
    ink: (u8, u8, u8),
}

struct PenPool {
    pens: HashMap<PenKey, Option<EmojiPen>>,
    order: Vec<PenKey>,
}

impl PenPool {
    fn new() -> Self {
        Self {
            pens: HashMap::with_capacity(MAX_OPEN_PENS),
            order: Vec::with_capacity(MAX_OPEN_PENS),
        }
    }

    fn get(&mut self, face: &Face, side: u32, size: f32, ink: (u8, u8, u8)) -> Option<&EmojiPen> {
        let key = PenKey {
            face: face.clone(),
            side,
            ink,
        };
        if !self.pens.contains_key(&key) {
            if self.pens.len() >= MAX_OPEN_PENS
                && let Some(oldest) = self.order.first().cloned()
            {
                self.order.remove(0);
                self.pens.remove(&oldest);
            }
            let pen = EmojiPen::new(face, side, size, ink).ok();
            self.order.push(key.clone());
            self.pens.insert(key.clone(), pen);
        }
        self.pens.get(&key).and_then(Option::as_ref)
    }

    fn has_with_fallback(&mut self, preferred: &Face, cluster: &str) -> bool {
        if let Some(pen) = self.get(preferred, PROBE_SIDE, PROBE_SIDE as f32, (30, 30, 30))
            && pen.has(cluster)
        {
            return true;
        }
        if *preferred != Face::Windows
            && let Some(pen) = self.get(&Face::Windows, PROBE_SIDE, PROBE_SIDE as f32, (30, 30, 30))
        {
            return pen.has(cluster);
        }
        false
    }

    fn draw_with_fallback(
        &mut self,
        preferred: &Face,
        cluster: &str,
        px: f32,
        ink: (u8, u8, u8),
    ) -> Option<InlineEmojiBitmap> {
        let (side, emoji_size, bottom, advance) = inline_metrics(px);
        let pen_ink = if is_country_flag_cluster(cluster) {
            ink
        } else {
            (30, 30, 30)
        };

        let try_face = |pool: &mut Self, face: &Face| -> Option<Vec<u32>> {
            let pen = pool.get(face, side, emoji_size, pen_ink)?;
            if !is_country_flag_cluster(cluster) && !pen.has(cluster) {
                return None;
            }
            let pixels = pen.draw(cluster).ok()?;
            pixels.iter().any(|&p| (p >> 24) > 0).then_some(pixels)
        };

        let pixels = try_face(self, preferred).or_else(|| {
            (*preferred != Face::Windows)
                .then(|| try_face(self, &Face::Windows))
                .flatten()
        })?;

        Some(InlineEmojiBitmap {
            left: 0,
            bottom,
            width: side as usize,
            height: side as usize,
            advance,
            bgra_premul: pixels,
        })
    }
}

fn worker_main() {
    // SAFETY: Balanced with `CoUninitialize` below after all COM objects (`PenPool`) are dropped.
    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    {
        let mut pool = PenPool::new();
        loop {
            let req = {
                let mut slot = WORKER.slot.lock().unwrap_or_else(PoisonError::into_inner);
                if slot.queue.is_empty() {
                    let (guard, timeout) = WORKER
                        .wake
                        .wait_timeout(slot, IDLE_RELEASE)
                        .unwrap_or_else(PoisonError::into_inner);
                    slot = guard;
                    if slot.queue.is_empty() && timeout.timed_out() {
                        slot.running = false;
                        break;
                    }
                }
                if slot.queue.is_empty() {
                    continue;
                }
                slot.queue.remove(0)
            };

            match req {
                WorkerRequest::Has {
                    face,
                    cluster,
                    reply,
                } => {
                    let ok = pool.has_with_fallback(&face, &cluster);
                    let _ = reply.send(ok);
                }
                WorkerRequest::Draw {
                    face,
                    cluster,
                    px,
                    ink,
                    reply,
                } => {
                    let bmp = pool.draw_with_fallback(&face, &cluster, px, ink);
                    let _ = reply.send(bmp);
                }
            }
        }
        drop(pool);
    }
    if com_ok {
        // SAFETY: Pairs with `CoInitializeEx` on this worker thread after `PenPool` dropped.
        unsafe { CoUninitialize() };
    }
}

/// Returns whether the inline color emoji rasterizer can draw `cluster`.
pub(crate) fn can_render_inline(cluster: &str) -> bool {
    can_render_with_face(&preferred_inline_face(), cluster)
}

/// Rasterizes `cluster` into a premultiplied BGRA bitmap sized for inline text at `px`.
pub(crate) fn rasterize_inline(
    cluster: &str,
    px: f32,
    ink: (u8, u8, u8),
) -> Option<InlineEmojiBitmap> {
    rasterize_with_face(&preferred_inline_face(), cluster, px, ink)
}

pub(crate) fn can_render_with_face(face: &Face, cluster: &str) -> bool {
    let (tx, rx) = mpsc::sync_channel(1);
    dispatch(WorkerRequest::Has {
        face: face.clone(),
        cluster: cluster.to_string(),
        reply: tx,
    });
    rx.recv().unwrap_or(false)
}

pub(crate) fn rasterize_with_face(
    face: &Face,
    cluster: &str,
    px: f32,
    ink: (u8, u8, u8),
) -> Option<InlineEmojiBitmap> {
    let (tx, rx) = mpsc::sync_channel(1);
    dispatch(WorkerRequest::Draw {
        face: face.clone(),
        cluster: cluster.to_string(),
        px,
        ink,
        reply: tx,
    });
    rx.recv().ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_metrics_scale_cleanly_at_1x_and_2x() {
        let (side_1x, size_1x, bottom_1x, adv_1x) = inline_metrics(14.0);
        let (side_2x, size_2x, bottom_2x, adv_2x) = inline_metrics(28.0);
        assert_eq!(side_1x, 16);
        assert_eq!(side_2x, 32);
        assert!(size_1x < side_1x as f32 && size_2x < side_2x as f32);
        assert!(bottom_1x < 0 && bottom_2x < bottom_1x);
        assert!(adv_1x >= side_1x as f32 && adv_2x >= side_2x as f32);
    }

    #[test]
    fn windows_face_rasterizes_simple_zwj_toned_and_flag_emojis_in_color() {
        for cluster in ["😀", "👍🏿", "❤️", "🧑‍💻", "1️⃣"] {
            assert!(
                can_render_with_face(&Face::Windows, cluster),
                "expected Windows emoji font to support {cluster:?}"
            );
            let bmp = rasterize_with_face(&Face::Windows, cluster, 20.0, (20, 20, 20))
                .unwrap_or_else(|| panic!("expected bitmap for {cluster:?}"));
            assert_eq!(bmp.bgra_premul.len(), bmp.width * bmp.height);
            // Verify color pixels (not all grayscale).
            let has_color = bmp.bgra_premul.iter().any(|&px| {
                let [b, g, r, a] = px.to_le_bytes();
                a > 40 && (r != g || g != b)
            });
            assert!(has_color, "expected color BGRA pixels for {cluster:?}");
        }

        // Country flag draws legibly in light ink on dark surfaces too.
        let dark_flag = rasterize_with_face(&Face::Windows, "🇧🇷", 20.0, (240, 240, 244))
            .expect("flag should render");
        assert!(dark_flag.bgra_premul.iter().any(|&px| (px >> 24) > 40));

        // Unassigned codepoint returns None (no blank box).
        assert!(!can_render_with_face(&Face::Windows, "\u{1FBFF}"));
        assert!(rasterize_with_face(&Face::Windows, "\u{1FBFF}", 20.0, (20, 20, 20)).is_none());
    }
}
