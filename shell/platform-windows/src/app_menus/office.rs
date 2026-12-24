//! Office's commands, asked of Office itself: how each is called in its language, whether it is on
//! and whether it can be done now (`CommandBars`, as its own macros do).
//!
//! Every question goes to another program and waits for it. Only call this on a thread that may.

use std::collections::HashMap;
use std::ffi::c_void;

use shell_core::app_menus::label_and_shortcut;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CLSIDFromProgID, CoInitializeEx, CoUninitialize, DISPATCH_FLAGS,
    DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPPARAMS, IDispatch,
};
use windows::Win32::System::Ole::GetActiveObject;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::AccessibleObjectFromWindow;
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetClassNameW, OBJID_NATIVEOM};
use windows::core::{BOOL, BSTR, GUID, HSTRING, IUnknown, Interface, PCWSTR, w};

/// What Office says of a command: its label, whether it is on, whether it can be done.
pub(super) type Said = (String, bool, bool);

/// The language of names of members, which is always the same.
const NAMES: u32 = 0x0409;

/// COM on this thread for as long as it lives.
struct Com;

impl Com {
    fn new() -> Option<Self> {
        // SAFETY: Paired with the `CoUninitialize` of the drop, on the same thread.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok().then_some(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: The counterpart of the call above.
        unsafe { CoUninitialize() };
    }
}

/// What the Office of `window` says of each of `commands`. One it does not have is left out.
pub(super) fn ask(window: HWND, commands: &[&'static str]) -> HashMap<&'static str, Said> {
    let Some(_com) = Com::new() else {
        return HashMap::new();
    };
    let Some(bars) = command_bars(window) else {
        return HashMap::new();
    };
    commands
        .iter()
        .filter_map(|&name| {
            let label = BSTR::try_from(&bars.call("GetLabelMso", name)?).ok()?;
            let label = label_and_shortcut(&String::from_utf16_lossy(&label)).0;
            // Only a button that stays pressed says whether it is on; the others refuse.
            let is = |question| {
                let said = bars.call(question, name)?;
                bool::try_from(&said).ok()
            };
            let can = is("GetEnabledMso").unwrap_or(false);
            (!label.is_empty())
                .then(|| (name, (label, is("GetPressedMso").unwrap_or(false), can)))
        })
        .collect()
}

/// Has the Office of `window` do `command`.
pub(super) fn run(window: HWND, command: &str) {
    if let Some(_com) = Com::new()
        && let Some(bars) = command_bars(window)
    {
        let _ = bars.call("ExecuteMso", command);
    }
}

fn command_bars(window: HWND) -> Option<Member> {
    let application = of_document(window).or_else(|| of_program(window))?;
    application.get("CommandBars")
}

/// The program, by the window of the document open in `window`, which holds its object. It is
/// found whether or not the two run with the same rights.
fn of_document(window: HWND) -> Option<Member> {
    /// Of a document of Word, a workbook of Excel and a presentation of PowerPoint.
    const DOCUMENTS: [&str; 4] = ["_WwG", "EXCEL7", "mdiClass", "paneClassDC"];
    unsafe extern "system" fn each(child: HWND, found: LPARAM) -> BOOL {
        if DOCUMENTS.contains(&class_of(child).as_str()) {
            // SAFETY: The list below, which outlives the enumeration.
            unsafe { &mut *(found.0 as *mut Vec<HWND>) }.push(child);
        }
        true.into()
    }
    let mut documents: Vec<HWND> = Vec::new();
    // SAFETY: The callback only writes to `documents`, alive for the whole call.
    let _ = unsafe { EnumChildWindows(Some(window), Some(each), LPARAM((&raw mut documents) as isize)) };
    // Not each of them answers: the list of slides is a window as the slide is.
    documents.into_iter().find_map(|document| {
        let mut object: *mut c_void = std::ptr::null_mut();
        // SAFETY: Gives an owned `IDispatch`, as asked, or an error.
        let object = unsafe {
            AccessibleObjectFromWindow(document, OBJID_NATIVEOM.0 as u32, &IDispatch::IID, &mut object).ok()?;
            (!object.is_null()).then(|| IDispatch::from_raw(object))?
        };
        Member(object).get("Application")
    })
}

/// The program with no document open: the one that says it is running.
fn of_program(window: HWND) -> Option<Member> {
    let name = match class_of(window).as_str() {
        "OpusApp" => w!("Word.Application"),
        "XLMAIN" => w!("Excel.Application"),
        "PPTFrameClass" => w!("PowerPoint.Application"),
        _ => return None,
    };
    let mut running: Option<IUnknown> = None;
    // SAFETY: A terminated name, and a valid place for the object.
    unsafe {
        let class = CLSIDFromProgID(name).ok()?;
        GetActiveObject(&class, None, &mut running).ok()?;
    }
    running?.cast().ok().map(Member)
}

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 64];
    // SAFETY: Writes at most the buffer's length.
    let long = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..long.max(0) as usize])
}

/// An object of Office, whose members go by name.
struct Member(IDispatch);

impl Member {
    fn get(&self, name: &str) -> Option<Member> {
        let object = self.invoke(name, DISPATCH_PROPERTYGET, &mut [])?;
        IDispatch::try_from(&object).ok().map(Member)
    }

    fn call(&self, name: &str, argument: &str) -> Option<VARIANT> {
        self.invoke(name, DISPATCH_METHOD, &mut [VARIANT::from(argument)])
    }

    fn invoke(&self, name: &str, how: DISPATCH_FLAGS, arguments: &mut [VARIANT]) -> Option<VARIANT> {
        let name = HSTRING::from(name);
        let (mut member, mut answer) = (0, VARIANT::default());
        let given = DISPPARAMS {
            rgvarg: arguments.as_mut_ptr(),
            cArgs: arguments.len() as u32,
            ..Default::default()
        };
        // SAFETY: A terminated name, arguments that outlive the call, and valid places for what
        // comes back.
        unsafe {
            let none = GUID::zeroed();
            self.0.GetIDsOfNames(&none, &PCWSTR(name.as_ptr()), 1, NAMES, &mut member).ok()?;
            self.0.Invoke(member, &none, NAMES, how, &given, Some(&mut answer), None, None).ok()?;
        }
        Some(answer)
    }
}
