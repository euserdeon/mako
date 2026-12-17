//! The pointer while a menu of an app's bar is open.
//!
//! Such a menu goes by where the pointer really is, and the bar is shown a little to the right of
//! where the app has it. So over the bar the pointer is put where the app has what it is on, and
//! its arrow is drawn as far to the right: on the screen nothing moves. Off the bar, as over the
//! menu itself, it is an ordinary pointer again.
//!
//! The arrow is the one of the whole system. It is put back as this ends, and by
//! `shell-recovery.exe` should Mako be gone before that.

use std::cell::RefCell;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use shell_core::ScreenRect;
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, DIB_RGB_COLORS, DeleteObject,
    GetDC, GetDIBits, GetObjectW, HBITMAP, ReleaseDC,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CopyIcon, CreateIconIndirect, DestroyIcon, DispatchMessageW, GetCursorPos, GetIconInfo,
    GetMessageW, HC_ACTION, HCURSOR, HICON, ICONINFO, IDC_ARROW, LoadCursorW, MSG, MSLLHOOKSTRUCT,
    OCR_NORMAL, PostThreadMessageW, SPI_SETCURSORS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetCursorPos, SetSystemCursor, SetWindowsHookExW, SystemParametersInfoW, UnhookWindowsHookEx,
    WH_MOUSE_LL, WM_MOUSEMOVE, WM_QUIT,
};

/// Where the pointer goes with this one at `at`, and whether its arrow is drawn aside from then
/// on. `None` where nothing changes. `bar` is what moved, where the app has it.
fn step(aside: bool, at: POINT, bar: ScreenRect, shift: i32) -> Option<(i32, bool)> {
    if aside {
        (!bar.contains(at.x, at.y)).then_some((at.x + shift, false))
    } else {
        bar.contains(at.x - shift, at.y).then_some((at.x - shift, true))
    }
}

/// An arrow of our own, which goes with it.
struct OwnArrow(HICON);

impl Drop for OwnArrow {
    fn drop(&mut self) {
        // SAFETY: Ours: Windows only ever gets copies of it.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

struct Pointer {
    bar: ScreenRect,
    shift: i32,
    aside: bool,
    plain: OwnArrow,
    drawn_aside: OwnArrow,
}

impl Pointer {
    /// Both at once, so the arrow stays where it is on the screen.
    fn go(&mut self, x: i32, y: i32, aside: bool) {
        self.aside = aside;
        let arrow = if aside { self.drawn_aside.0 } else { self.plain.0 };
        // SAFETY: Windows takes the copy for its own.
        unsafe {
            if let Ok(copy) = CopyIcon(arrow) {
                let _ = SetSystemCursor(HCURSOR(copy.0), OCR_NORMAL);
            }
            let _ = SetCursorPos(x, y);
        }
    }
}

thread_local! {
    static POINTER: RefCell<Option<Pointer>> = const { RefCell::new(None) };
}

unsafe extern "system" fn moved(code: i32, what: WPARAM, about: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && what.0 as u32 == WM_MOUSEMOVE {
        // SAFETY: Windows passes this structure with this hook.
        let at = unsafe { (*(about.0 as *const MSLLHOOKSTRUCT)).pt };
        let went = POINTER.with(|pointer| {
            let mut pointer = pointer.try_borrow_mut().ok()?;
            let pointer = pointer.as_mut()?;
            let (x, aside) = step(pointer.aside, at, pointer.bar, pointer.shift)?;
            pointer.go(x, at.y, aside);
            Some(())
        });
        if went.is_some() {
            // It is there already.
            return LRESULT(1);
        }
    }
    // SAFETY: The next in line gets what this one got.
    unsafe { CallNextHookEx(None, code, what, about) }
}

/// The arrow of the pointer drawn `by` to the right of where it points. `None` for one that Windows
/// draws by inverting what is under it.
fn arrow_aside(arrow: HICON, by: i32) -> Option<HICON> {
    /// Both bitmaps `GetIconInfo` makes, gone with it.
    struct Made(ICONINFO);
    impl Drop for Made {
        fn drop(&mut self) {
            // SAFETY: Ours to delete.
            unsafe {
                let _ = DeleteObject(self.0.hbmMask.into());
                let _ = DeleteObject(self.0.hbmColor.into());
            }
        }
    }
    let mut made = Made(ICONINFO::default());
    // SAFETY: Fills the structure; the bitmaps in it are deleted by `Made`.
    unsafe { GetIconInfo(arrow, &raw mut made.0) }.ok()?;
    if made.0.hbmColor.is_invalid() {
        return None;
    }
    let mut about = BITMAP::default();
    // SAFETY: `about` is of the size given.
    let read = unsafe {
        GetObjectW(made.0.hbmColor.into(), size_of::<BITMAP>() as i32, Some((&raw mut about).cast()))
    };
    let (width, height) = (about.bmWidth, about.bmHeight);
    if read == 0 || !(1..=256).contains(&width) || !(1..=256).contains(&height) {
        return None;
    }
    let mut pixels = pixels_of(made.0.hbmColor, width, height)?;
    if pixels.iter().all(|pixel| pixel >> 24 == 0) {
        // An old one, without alpha: the mask says where it is seen through.
        let mask = pixels_of(made.0.hbmMask, width, height)?;
        for (pixel, mask) in pixels.iter_mut().zip(mask) {
            *pixel = if mask & 0xFF_FFFF == 0 { *pixel | 0xFF00_0000 } else { 0 };
        }
    }
    let wide = put_aside(&pixels, width as usize, by as usize);
    let full = width + by;
    // SAFETY: The buffers hold as many pixels as said, with rows of the mask on whole words.
    unsafe {
        let nothing = vec![0u8; ((full + 15) / 16 * 2 * height) as usize];
        let color = CreateBitmap(full, height, 1, 32, Some(wide.as_ptr().cast()));
        let mask = CreateBitmap(full, height, 1, 1, Some(nothing.as_ptr().cast()));
        let both = Made(ICONINFO {
            fIcon: false.into(),
            xHotspot: made.0.xHotspot,
            yHotspot: made.0.yHotspot,
            hbmMask: mask,
            hbmColor: color,
        });
        CreateIconIndirect(&raw const both.0).ok()
    }
}

/// The system's arrow as it is, and drawn aside.
fn arrows(shift: i32) -> Option<(OwnArrow, OwnArrow)> {
    // SAFETY: The system's arrow, only read, and a copy of it for us.
    let plain = unsafe { CopyIcon(LoadCursorW(None, IDC_ARROW).ok()?.into()) }.ok().map(OwnArrow)?;
    let aside = arrow_aside(plain.0, shift).map(OwnArrow)?;
    Some((plain, aside))
}

/// The same picture with `by` clear columns before it.
fn put_aside(pixels: &[u32], width: usize, by: usize) -> Vec<u32> {
    pixels
        .chunks_exact(width)
        .flat_map(|row| std::iter::repeat_n(0, by).chain(row.iter().copied()))
        .collect()
}

fn pixels_of(bitmap: HBITMAP, width: i32, height: i32) -> Option<Vec<u32>> {
    let mut pixels = vec![0u32; (width * height) as usize];
    let mut about = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: The buffer holds every row asked for.
    let rows = unsafe {
        let screen = GetDC(None);
        let into = Some(pixels.as_mut_ptr().cast());
        let rows =
            GetDIBits(screen, bitmap, 0, height as u32, into, &raw mut about, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        rows
    };
    (rows == height).then_some(pixels)
}

/// Puts every pointer of the system back as the user has it.
fn put_back() {
    // SAFETY: Reads them again from the user's settings.
    let _ = unsafe {
        SystemParametersInfoW(SPI_SETCURSORS, 0, None, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
    };
}

/// For as long as it lives, the pointer is where the app has what it is on in its bar.
pub(super) struct Along {
    thread: u32,
    running: Option<JoinHandle<()>>,
}

impl Along {
    /// `bar` is what moved, where the app has it, and `shift` how far to the right it is shown.
    pub fn start(bar: ScreenRect, shift: i32) -> Option<Self> {
        // The pointer of whoever runs the tests is theirs.
        if cfg!(test) {
            println!("would take the pointer along by {shift}");
            return Some(Self { thread: 0, running: None });
        }
        let (tx, rx) = channel();
        let running = std::thread::Builder::new()
            .name("mako-menu-pointer".into())
            .spawn(move || follow(bar, shift, &tx))
            .ok()?;
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Some(thread)) => Some(Self {
                thread,
                running: Some(running),
            }),
            _ => None,
        }
    }
}

impl Drop for Along {
    fn drop(&mut self) {
        let Some(running) = self.running.take() else {
            return;
        };
        // SAFETY: That thread has had its message queue since `start`.
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
        let _ = running.join();
    }
}

/// Runs on a thread of its own, which Windows asks about every move of the mouse.
fn follow(bar: ScreenRect, shift: i32, ready: &Sender<Option<u32>>) {
    let started = arrows(shift).and_then(|arrows| {
        // SAFETY: A hook that is taken off below.
        let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(moved), None, 0) }.ok()?;
        Some((arrows, hook))
    });
    let Some(((plain, drawn_aside), hook)) = started else {
        let _ = ready.send(None);
        return;
    };
    let mut pointer = Pointer {
        bar,
        shift,
        aside: false,
        plain,
        drawn_aside,
    };
    let mut at = POINT::default();
    // SAFETY: Plain read.
    if unsafe { GetCursorPos(&raw mut at) }.is_ok()
        && let Some((x, aside)) = step(false, at, bar, shift)
    {
        pointer.go(x, at.y, aside);
    }
    POINTER.with(|own| *own.borrow_mut() = Some(pointer));
    // SAFETY: Plain read; the queue of this thread is there since the hook was set.
    let told = ready.send(Some(unsafe { GetCurrentThreadId() }));
    let mut msg = MSG::default();
    // SAFETY: The usual pump; `WM_QUIT` ends it.
    while told.is_ok() && unsafe { GetMessageW(&raw mut msg, None, 0, 0) }.0 > 0 {
        // SAFETY: As above.
        unsafe { DispatchMessageW(&raw const msg) };
    }
    // SAFETY: Set above.
    let _ = unsafe { UnhookWindowsHookEx(hook) };
    if let Some(mut pointer) = POINTER.with(|own| own.borrow_mut().take())
        && pointer.aside
        // SAFETY: Plain read.
        && unsafe { GetCursorPos(&raw mut at) }.is_ok()
    {
        pointer.go(at.x + shift, at.y, false);
    }
    put_back();
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: ScreenRect = ScreenRect { x: 0, y: 28, width: 1030, height: 26 };

    fn at(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    /// Where the arrow is seen, whatever the pointer does.
    fn seen((x, aside): (i32, bool)) -> i32 {
        if aside { x + 70 } else { x }
    }

    #[test]
    fn the_arrow_stays_where_it_is_as_the_pointer_comes_and_goes() {
        // Onto the bar, where a name is shown at 118.
        assert_eq!(step(false, at(118, 40), BAR, 70), Some((48, true)));
        assert_eq!(seen((48, true)), 118);
        // Along the bar nothing has to be done.
        assert_eq!(step(true, at(83, 40), BAR, 70), None);
        // Down into the menu, and off the top.
        assert_eq!(step(true, at(83, 54), BAR, 70), Some((153, false)));
        assert_eq!(step(true, at(83, 27), BAR, 70), Some((153, false)));
        assert_eq!(step(false, at(153, 200), BAR, 70), None);
        // Back up again.
        assert_eq!(step(false, at(153, 53), BAR, 70), Some((83, true)));
    }

    #[test]
    fn over_the_marbles_the_pointer_is_where_it_is_seen() {
        assert_eq!(step(false, at(40, 40), BAR, 70), None);
        // From the first name to the left.
        assert_eq!(step(true, at(-1, 40), BAR, 70), Some((69, false)));
    }

    #[test]
    fn the_arrow_is_put_after_as_many_clear_columns() {
        assert_eq!(put_aside(&[1, 2, 3, 4], 2, 3), [0, 0, 0, 1, 2, 0, 0, 0, 3, 4]);
    }

    #[test]
    fn the_arrows_go_with_the_menu_they_were_made_for() {
        use windows::Win32::System::Threading::{GR_USEROBJECTS, GetCurrentProcess, GetGuiResources};
        // SAFETY: Counts what this process has.
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS) };
        let before = count();
        for _ in 0..300 {
            assert!(arrows(70).is_some());
        }
        // Other tests have windows of their own meanwhile.
        assert!(count() < before + 200, "{before}, then {}", count());
    }

    #[test]
    fn the_systems_own_arrow_can_be_drawn_aside() {
        // SAFETY: A shared arrow, only read; what is made of it is nobody's pointer.
        let arrow = unsafe { LoadCursorW(None, IDC_ARROW) }.expect("an arrow");
        let mut about = ICONINFO::default();
        let made = arrow_aside(arrow.into(), 70).expect("drawn aside");
        // SAFETY: Fills the structure.
        unsafe { GetIconInfo(made, &raw mut about) }.expect("read");
        assert!(!about.fIcon.as_bool());
        let pixels = |by: i32, width: i32, height: i32| {
            let all = pixels_of(about.hbmColor, width, height).expect("pixels");
            all.chunks_exact(width as usize).filter(|row| row[..by as usize].iter().any(|p| p >> 24 != 0)).count()
        };
        let mut size = BITMAP::default();
        // SAFETY: `size` is of the size given.
        unsafe { GetObjectW(about.hbmColor.into(), size_of::<BITMAP>() as i32, Some((&raw mut size).cast())) };
        assert_eq!(pixels(70, size.bmWidth, size.bmHeight), 0, "clear before it");
        assert!(pixels(size.bmWidth, size.bmWidth, size.bmHeight) > 5, "and the arrow after");
    }
}
