//! Windows' own dialog to open or save, read and answered from outside as a person would: what it asks
//! for is in its fields, and the answer is typed into one of them.

use std::ffi::c_void;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use finder_core::{PickerFilter, PickerMode, PickerRequest};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationSelectionPattern, TreeScope_Descendants,
    UIA_ClassNamePropertyId, UIA_SelectionPatternId,
};
use windows::Win32::UI::Controls::{EM_REPLACESEL, EM_SETLIMITTEXT, EM_SETSEL};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, CB_GETCOUNT, CB_GETCURSEL, CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_SETCURSEL, CBN_SELCHANGE,
    CBN_SELENDOK, EnumChildWindows, GetDlgCtrlID, GetParent, IDCANCEL, IDOK, IsWindow,
    IsWindowVisible, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COMMAND, WM_GETTEXT,
    WM_GETTEXTLENGTH,
};
use windows::core::{BOOL, BSTR};

use super::places;
use crate::window_query::class_name;

/// The field of the name, by what is asked for. Windows has had these since the dialogs of Vista.
const FOLDER_FIELD: i32 = 1152;
const OPEN_FIELD: i32 = 1148;
const SAVE_FIELD: i32 = 1001;
/// The kinds of file, in a dialog to open.
const OPEN_KINDS: i32 = 1136;
/// What the breadcrumbs of the folder are in.
const ADDRESS: &str = "Breadcrumb Parent";
/// The most that an app is waited for to take in one message.
const ANSWERS_WITHIN: Duration = Duration::from_secs(1);
/// The dialog looks at the folder again when the kind of file changes, and until it is done it puts
/// back the name it had.
const KIND_SETTLES: Duration = Duration::from_millis(200);

/// One control of the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Part {
    pub hwnd: isize,
    pub class: String,
    pub parent: isize,
    pub parent_class: String,
    pub id: i32,
}

/// The field where the name goes, and what the dialog asks for.
pub(super) fn field_of(parts: &[Part]) -> Option<(PickerMode, isize)> {
    parts.iter().filter(|part| part.class == "Edit").find_map(|part| {
        let mode = match (part.id, part.parent_class.as_str()) {
            (FOLDER_FIELD, _) => PickerMode::PickFolder,
            (OPEN_FIELD, "ComboBox") => PickerMode::OpenFile,
            (SAVE_FIELD, "ComboBox") => PickerMode::SaveFile,
            _ => return None,
        };
        Some((mode, part.hwnd))
    })
}

/// The lists that may be the one of the kinds of file. A dialog to save gives it no number of its
/// own, and an app may put other lists there.
pub(super) fn lists_of(parts: &[Part], mode: PickerMode, field: isize) -> Vec<&Part> {
    let names = parts.iter().find(|part| part.hwnd == field).map(|part| part.parent);
    let kinds = |part: &&Part| match mode {
        PickerMode::PickFolder => false,
        PickerMode::OpenFile => part.id == OPEN_KINDS,
        PickerMode::SaveFile => part.parent_class == "FloatNotifySink" && Some(part.hwnd) != names,
    };
    parts.iter().filter(|part| part.class == "ComboBox").filter(kinds).collect()
}

/// `Images (*.png;*.jpg)` as a filter. Windows itself adds what is in the brackets, unless the user
/// has it hide the extensions: then nothing says which files they are, and every one shows.
pub(super) fn filter_of(shown: &str) -> PickerFilter {
    let shown = shown.trim();
    let inside = shown.strip_suffix(')').and_then(|rest| rest.rsplit_once('('));
    match inside {
        Some((label, spec)) if spec.contains('*') => PickerFilter::new(label.trim(), spec.trim()),
        _ => PickerFilter::new(shown, "*"),
    }
}

/// What is typed for `paths`: one as it is, several each in quotes.
pub(super) fn typed(paths: &[PathBuf]) -> String {
    match paths {
        [one] => one.to_string_lossy().into_owned(),
        many => {
            let quoted: Vec<_> = many.iter().map(|path| format!("\"{}\"", path.display())).collect();
            quoted.join(" ")
        }
    }
}

struct Kinds {
    list: HWND,
    chosen: usize,
}

/// A dialog that was understood: every field needed to answer it is there.
pub(super) struct Dialog {
    window: HWND,
    field: HWND,
    kinds: Option<Kinds>,
    pub asks: PickerRequest,
}

impl Dialog {
    /// `None` for a dialog that is not one to open or save, or that is not all there yet.
    pub fn read(window: HWND) -> Option<Self> {
        let parts = parts_of(window);
        let (mode, field) = field_of(&parts)?;
        let field = HWND(field as *mut c_void);
        let (kinds, filters) = lists_of(&parts, mode, field.0 as isize)
            .into_iter()
            .find_map(|list| kinds_in(HWND(list.hwnd as *mut c_void)))
            .map_or((None, Vec::new()), |(kinds, filters)| (Some(kinds), filters));
        let title = text_of(window).filter(|title| !title.trim().is_empty());
        let address = parts.iter().find(|part| part.parent_class == ADDRESS);
        let folder = address.and_then(|part| text_of(HWND(part.hwnd as *mut c_void)));
        let asks = PickerRequest {
            mode,
            title,
            active_filter: kinds.as_ref().map_or(0, |kinds| kinds.chosen),
            filters,
            default_name: (mode == PickerMode::SaveFile).then(|| text_of(field)).flatten(),
            initial_dir: folder.as_deref().and_then(places::folder_of),
            multiple: mode == PickerMode::OpenFile && takes_several(window),
            ..Default::default()
        };
        Some(Self { window, field, kinds, asks })
    }

    /// Answers with `paths`, of the kind at `filter`. `false` when the dialog did not take them.
    pub fn answer(&self, paths: &[PathBuf], filter: usize) -> bool {
        if let Some(kinds) = self.kinds.as_ref().filter(|kinds| kinds.chosen != filter) {
            choose(kinds.list, filter);
            std::thread::sleep(KIND_SETTLES);
        }
        let answer = typed(paths);
        // It takes 259 letters from who types, which three files with long paths go over.
        send(self.field, EM_SETLIMITTEXT, 0, 0);
        // Put in the place of what is there, as typing does: after the kind changed, the dialog goes
        // by the name it had for as long as nobody typed.
        send(self.field, EM_SETSEL, 0, -1);
        send_text(self.field, EM_REPLACESEL, &answer);
        if text_of(self.field).as_deref() != Some(answer.as_str()) {
            return false;
        }
        self.press(IDOK.0)
    }

    pub fn cancel(&self) -> bool {
        self.press(IDCANCEL.0)
    }

    fn press(&self, button: i32) -> bool {
        let of_folder = self.asks.mode == PickerMode::PickFolder && button == IDOK.0;
        let target = of_folder.then(|| {
            // One to choose a folder only goes into the folder when it is told so any other way.
            parts_of(self.window).into_iter().find(|part| part.class == "Button" && part.id == button)
        });
        // SAFETY: Messages posted to another program's windows, with no pointer in them.
        unsafe {
            match target.flatten() {
                Some(part) => PostMessageW(
                    Some(HWND(part.hwnd as *mut c_void)),
                    BM_CLICK,
                    WPARAM(0),
                    LPARAM(0),
                ),
                None => PostMessageW(
                    Some(self.window),
                    WM_COMMAND,
                    WPARAM(button as usize),
                    LPARAM(0),
                ),
            }
        }
        .is_ok()
    }

    /// Whether it is gone before `within`; `meanwhile` is called until then.
    pub fn goes(&self, within: Duration, mut meanwhile: impl FnMut()) -> bool {
        let deadline = Instant::now() + within;
        // SAFETY: Read-only state queries; a stale HWND is neither.
        while unsafe { IsWindow(Some(self.window)).as_bool() && IsWindowVisible(self.window).as_bool() } {
            if Instant::now() >= deadline {
                return false;
            }
            meanwhile();
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }
}

fn parts_of(window: HWND) -> Vec<Part> {
    unsafe extern "system" fn each(hwnd: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector of `parts_of`, which outlives the call; reads of a window.
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let parent = GetParent(hwnd).unwrap_or_default();
                (*(list.0 as *mut Vec<Part>)).push(Part {
                    hwnd: hwnd.0 as isize,
                    class: class_name(hwnd),
                    parent: parent.0 as isize,
                    parent_class: class_name(parent),
                    id: GetDlgCtrlID(hwnd),
                });
            }
        }
        true.into()
    }
    let mut parts = Vec::new();
    // SAFETY: The vector outlives the enumeration, which ends with the call.
    let _ = unsafe { EnumChildWindows(Some(window), Some(each), LPARAM(&raw mut parts as isize)) };
    parts
}

/// What `list` has, when it is the one of the kinds of file: only its rows say `*.something`.
fn kinds_in(list: HWND) -> Option<(Kinds, Vec<PickerFilter>)> {
    let count = send(list, CB_GETCOUNT, 0, 0).filter(|count| (1..=512).contains(count))?;
    let rows: Vec<String> = (0..count).map(|row| row_of(list, row)).collect::<Option<_>>()?;
    if !rows.iter().any(|row| row.contains("*.")) {
        return None;
    }
    let chosen = send(list, CB_GETCURSEL, 0, 0).map_or(0, |row| row as usize);
    let filters = rows.iter().map(|row| filter_of(row)).collect();
    Some((Kinds { list, chosen }, filters))
}

fn row_of(list: HWND, row: isize) -> Option<String> {
    let length = send(list, CB_GETLBTEXTLEN, row as usize, 0).filter(|length| *length >= 0)?;
    let mut text = vec![0u16; length as usize + 1];
    send(list, CB_GETLBTEXT, row as usize, text.as_mut_ptr() as isize)?;
    Some(until_nul(&text))
}

/// Chooses a row as a click does: the list only shows it, and it is its parent that is told.
fn choose(list: HWND, row: usize) {
    send(list, CB_SETCURSEL, row, 0);
    // SAFETY: Plain queries of a window.
    let (parent, id) = unsafe { (GetParent(list).unwrap_or_default(), GetDlgCtrlID(list)) };
    for said in [CBN_SELENDOK, CBN_SELCHANGE] {
        send(parent, WM_COMMAND, (said as usize) << 16 | (id as usize & 0xFFFF), list.0 as isize);
    }
}

/// Whether more than one file may be chosen: only the list of files knows.
fn takes_several(window: HWND) -> bool {
    let ask = || -> windows::core::Result<bool> {
        // SAFETY: COM is initialized on this thread, and every pointer outlives its call.
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let class = VARIANT::from(BSTR::from("UIItemsView"));
            let files = uia.CreatePropertyCondition(UIA_ClassNamePropertyId, &class)?;
            let list = uia.ElementFromHandle(window)?.FindFirst(TreeScope_Descendants, &files)?;
            let choice: IUIAutomationSelectionPattern =
                list.GetCurrentPatternAs(UIA_SelectionPatternId)?;
            Ok(choice.CurrentCanSelectMultiple()?.as_bool())
        }
    };
    ask().unwrap_or(false)
}

fn text_of(window: HWND) -> Option<String> {
    let length = send(window, WM_GETTEXTLENGTH, 0, 0)?.clamp(0, 32_767) as usize;
    let mut text = vec![0u16; length + 1];
    send(window, WM_GETTEXT, text.len(), text.as_mut_ptr() as isize)?;
    Some(until_nul(&text))
}

fn send_text(window: HWND, message: u32, text: &str) {
    let text = crate::tracker::to_wide_null(text);
    send(window, message, 1, text.as_ptr() as isize);
}

fn until_nul(text: &[u16]) -> String {
    let end = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// Sends one of the messages that Windows carries to another program, text and all. `None` when the
/// program does not answer.
fn send(window: HWND, message: u32, wparam: usize, lparam: isize) -> Option<isize> {
    let mut result = 0usize;
    // SAFETY: What `lparam` points at, if anything, outlives the call, which waits for the answer or
    // gives up on a program that hangs.
    let answered = unsafe {
        SendMessageTimeoutW(
            window,
            message,
            WPARAM(wparam),
            LPARAM(lparam),
            SMTO_ABORTIFHUNG,
            ANSWERS_WITHIN.as_millis() as u32,
            Some(&raw mut result),
        )
    };
    (answered.0 != 0).then_some(result as isize)
}
