//! Non-blocking video and image backdrop loader in 100% safe Rust.
//!
//! - Decodes `.mp4`, `.mkv`, `.webm`, `.mov`, `.avi`, `.gif` via `ffmpeg` (auto-discovered on
//!   `PATH` or next to the executable) in a background reader thread with double-buffering so
//!   the 60 FPS glass render loop never stalls.
//! - Falls back to Windows built-in `System.Drawing` for static images (`.png`, `.jpg`, `.bmp`)
//!   if `ffmpeg` is not installed on the target PC.
//! - Exposes a non-blocking native Windows Open File Dialog (`open_media_file_dialog`).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct SharedFrame {
    pixels: Vec<u32>,
    width: usize,
    height: usize,
    generation: u64,
    error: Option<String>,
}

/// Active background video or image stream feeding `0x00RRGGBB` frames into `TidalGlass`.
pub struct VideoBackdrop {
    path: PathBuf,
    display_name: String,
    width: usize,
    height: usize,
    stop_flag: Arc<AtomicBool>,
    shared: Arc<Mutex<SharedFrame>>,
    child: Arc<Mutex<Option<Child>>>,
    worker: Option<JoinHandle<()>>,
    last_copied_gen: u64,
    has_frame: bool,
}

impl VideoBackdrop {
    /// Starts decoding `path` (video or image) scaled/cropped to `width x height`.
    pub fn open(path: PathBuf, width: usize, height: usize) -> Result<Self, String> {
        if !path.exists() {
            return Err("FILE NOT FOUND".to_string());
        }
        let width = width.max(16);
        let height = height.max(16);
        let display_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("MEDIA")
            .chars()
            .take(22)
            .collect::<String>()
            .to_ascii_uppercase();

        let is_static_img = is_static_image_ext(&path);
        let ffmpeg_bin = find_ffmpeg();

        if ffmpeg_bin.is_none() && !is_static_img {
            return Err("FFMPEG NOT FOUND (INSTALL FFMPEG OR DROP PNG/JPG)".to_string());
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(SharedFrame {
            pixels: vec![0; width * height],
            width,
            height,
            generation: 0,
            error: None,
        }));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let worker_stop = Arc::clone(&stop_flag);
        let worker_shared = Arc::clone(&shared);
        let worker_child = Arc::clone(&child_slot);
        let worker_path = path.clone();

        let worker = thread::spawn(move || {
            if let Some(ffmpeg) = ffmpeg_bin {
                run_ffmpeg_loop(
                    &ffmpeg,
                    &worker_path,
                    width,
                    height,
                    is_static_img,
                    &worker_stop,
                    &worker_shared,
                    &worker_child,
                );
            } else {
                load_image_windows_fallback(&worker_path, width, height, &worker_shared);
            }
        });

        Ok(Self {
            path,
            display_name,
            width,
            height,
            stop_flag,
            shared,
            child: child_slot,
            worker: Some(worker),
            last_copied_gen: 0,
            has_frame: false,
        })
    }

    #[inline]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[inline]
    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    #[inline]
    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    #[inline]
    pub fn has_frame(&self) -> bool {
        self.has_frame
    }

    /// Returns any decoder status error reported by the background thread.
    pub fn error_message(&self) -> Option<String> {
        self.shared.lock().ok().and_then(|g| g.error.clone())
    }

    /// Copies the newest decoded frame into `dst` only if a fresh frame arrived since the last call.
    ///
    /// Returns `true` if `dst` now holds valid video/image pixels (either freshly updated or
    /// retained from the previous tick). Never blocks waiting for decoding.
    pub fn sync_into(&mut self, dst: &mut [u32], width: usize, height: usize) -> bool {
        if width != self.width || height != self.height || dst.len() < width * height {
            return false;
        }
        if let Ok(guard) = self.shared.try_lock()
            && guard.generation > self.last_copied_gen
            && guard.width == width
            && guard.height == height
            && guard.pixels.len() >= width * height
        {
            dst[..width * height].copy_from_slice(&guard.pixels[..width * height]);
            self.last_copied_gen = guard.generation;
            self.has_frame = true;
        }
        self.has_frame
    }
}

impl Drop for VideoBackdrop {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_ffmpeg_loop(
    ffmpeg: &Path,
    path: &Path,
    width: usize,
    height: usize,
    is_static_img: bool,
    stop: &AtomicBool,
    shared: &Mutex<SharedFrame>,
    child_slot: &Mutex<Option<Child>>,
) {
    let filter = format!(
        "scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height}"
    );
    let mut cmd = Command::new(ffmpeg);
    cmd.arg("-nostdin").arg("-loglevel").arg("error");
    if !is_static_img {
        cmd.arg("-re").arg("-stream_loop").arg("-1");
    }
    cmd.arg("-i")
        .arg(path)
        .arg("-an")
        .arg("-sn")
        .arg("-vf")
        .arg(&filter)
        .arg("-pix_fmt")
        .arg("bgr0")
        .arg("-f")
        .arg("rawvideo")
        .arg("pipe:1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            if let Ok(mut g) = shared.lock() {
                g.error = Some("FAILED TO START FFMPEG".to_string());
            }
            return;
        }
    };

    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        return;
    };

    if let Ok(mut slot) = child_slot.lock() {
        *slot = Some(child);
    }

    let pixel_count = width * height;
    let byte_count = pixel_count * 4;
    let mut raw = vec![0u8; byte_count];
    let mut back_pixels = vec![0u32; pixel_count];

    while !stop.load(Ordering::Relaxed) {
        if read_exact_or_stop(&mut stdout, &mut raw, stop).is_err() {
            break;
        }
        // `bgr0` bytes [B, G, R, 0] in little-endian u32 == `0x00RRGGBB` directly.
        for (dst, chunk) in back_pixels.iter_mut().zip(raw.as_chunks::<4>().0) {
            *dst = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], 0]);
        }
        if let Ok(mut g) = shared.lock() {
            std::mem::swap(&mut g.pixels, &mut back_pixels);
            g.generation = g.generation.wrapping_add(1);
            g.error = None;
        }
        if is_static_img {
            break;
        }
    }

    if let Ok(mut slot) = child_slot.lock()
        && let Some(mut c) = slot.take()
    {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn read_exact_or_stop(reader: &mut impl Read, mut buf: &mut [u8], stop: &AtomicBool) -> Result<(), ()> {
    while !buf.is_empty() {
        if stop.load(Ordering::Relaxed) {
            return Err(());
        }
        match reader.read(buf) {
            Ok(0) => return Err(()),
            Ok(n) => buf = &mut buf[n..],
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(()),
        }
    }
    Ok(())
}

/// Zero-install Windows fallback for static images (`.png`, `.jpg`, `.bmp`) when `ffmpeg` is absent.
fn load_image_windows_fallback(
    path: &Path,
    width: usize,
    height: usize,
    shared: &Mutex<SharedFrame>,
) {
    #[cfg(not(windows))]
    {
        let _ = (path, width, height);
        if let Ok(mut g) = shared.lock() {
            g.error = Some("FFMPEG NOT FOUND".to_string());
        }
    }

    #[cfg(windows)]
    {
        let escaped = path.to_string_lossy().replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName System.Drawing; \
             $src=[System.Drawing.Image]::FromFile('{escaped}'); \
             $bmp=New-Object System.Drawing.Bitmap({width},{height},[System.Drawing.Imaging.PixelFormat]::Format32bppRgb); \
             $g=[System.Drawing.Graphics]::FromImage($bmp); \
             $g.InterpolationMode=[System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic; \
             $scale=[Math]::Max({width}/[double]$src.Width,{height}/[double]$src.Height); \
             $dw=[int][Math]::Ceiling($src.Width*$scale); $dh=[int][Math]::Ceiling($src.Height*$scale); \
             $dx=[int](({width}-$dw)/2); $dy=[int](({height}-$dh)/2); \
             $g.DrawImage($src,$dx,$dy,$dw,$dh); $g.Dispose(); $src.Dispose(); \
             $rect=New-Object System.Drawing.Rectangle(0,0,{width},{height}); \
             $data=$bmp.LockBits($rect,[System.Drawing.Imaging.ImageLockMode]::ReadOnly,[System.Drawing.Imaging.PixelFormat]::Format32bppRgb); \
             $bytes=New-Object byte[] ({}); \
             [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0,$bytes,0,$bytes.Length); \
             $bmp.UnlockBits($data); $bmp.Dispose(); \
             [Console]::OpenStandardOutput().Write($bytes,0,$bytes.Length)",
            width * height * 4
        );

        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);

        match cmd.output() {
            Ok(out) if out.status.success() && out.stdout.len() >= width * height * 4 => {
                let mut pixels = vec![0u32; width * height];
                for (dst, chunk) in pixels.iter_mut().zip(out.stdout.as_chunks::<4>().0) {
                    *dst = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], 0]);
                }
                if let Ok(mut g) = shared.lock() {
                    g.pixels = pixels;
                    g.generation = g.generation.wrapping_add(1);
                    g.error = None;
                }
            }
            _ => {
                if let Ok(mut g) = shared.lock() {
                    g.error = Some("IMAGE LOAD FAILED".to_string());
                }
            }
        }
    }
}

/// Locates `ffmpeg.exe` next to the current executable, via direct OS probe,
/// or via `where.exe ffmpeg` (handles long/quoted Windows PATH & WinGet installs).
pub fn find_ffmpeg() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let local = dir.join(bin_name);
        if local.is_file() {
            return Some(local);
        }
    }
    let mut probe = Command::new(bin_name);
    probe
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    probe.creation_flags(CREATE_NO_WINDOW);
    if probe.status().is_ok_and(|s| s.success()) {
        return Some(PathBuf::from(bin_name));
    }

    #[cfg(windows)]
    {
        let mut where_cmd = Command::new("where.exe");
        where_cmd
            .arg("ffmpeg")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        if let Ok(out) = where_cmd.output()
            && out.status.success()
        {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let candidate = PathBuf::from(line.trim());
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let winget_link = PathBuf::from(local_app)
                .join("Microsoft")
                .join("WinGet")
                .join("Links")
                .join("ffmpeg.exe");
            if winget_link.is_file() {
                return Some(winget_link);
            }
        }
    }
    None
}

/// Checks if a file path has a static image extension.
pub fn is_static_image_ext(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "bmp" | "webp")
    )
}

/// Opens a native Windows File Picker asynchronously without freezing the 60 FPS glass window.
pub fn spawn_media_file_picker() -> Arc<Mutex<Option<Option<PathBuf>>>> {
    let result: Arc<Mutex<Option<Option<PathBuf>>>> = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&result);

    thread::spawn(move || {
        let picked = run_native_file_dialog();
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(picked);
        }
    });
    result
}

fn run_native_file_dialog() -> Option<PathBuf> {
    #[cfg(not(windows))]
    {
        None
    }

    #[cfg(windows)]
    {
        let script = "Add-Type -AssemblyName System.Windows.Forms; \
            $dlg = New-Object System.Windows.Forms.OpenFileDialog; \
            $dlg.Title = 'Tidal Glass - Select Video or Image'; \
            $dlg.Filter = 'Video & Image|*.mp4;*.webm;*.mkv;*.mov;*.avi;*.gif;*.png;*.jpg;*.jpeg;*.bmp|All Files|*.*'; \
            if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { [Console]::Out.Write($dlg.FileName) }";

        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-STA", "-Command", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);

        let out = cmd.output().ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(PathBuf::from(s))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_image_extension_detection_works() {
        assert!(is_static_image_ext(Path::new("wall.PNG")));
        assert!(is_static_image_ext(Path::new("photo.jpeg")));
        assert!(!is_static_image_ext(Path::new("clip.mp4")));
        assert!(!is_static_image_ext(Path::new("anim.webm")));
    }

    #[test]
    fn missing_file_returns_clean_error() {
        let res = VideoBackdrop::open(PathBuf::from("nonexistent_12345.mp4"), 320, 180);
        assert!(res.is_err());
    }
}
