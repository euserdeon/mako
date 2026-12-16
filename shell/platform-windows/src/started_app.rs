//! Which program a target of the launcher or Spotlight starts (`shell_core::StartedApp`): a shortcut
//! is asked where it leads, as it says itself, and nothing is looked for.

use shell_core::StartedApp;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface, PCWSTR};

use crate::tracker::to_wide_null;

/// The app that opening `target` starts, if it starts just one. Called on a thread with COM.
pub fn started_app(target: &str) -> Option<StartedApp> {
    if let Some(app) = StartedApp::of_package(target) {
        return Some(app);
    }
    let is_link = target.len() > 4 && target.is_char_boundary(target.len() - 4)
        && target[target.len() - 4..].eq_ignore_ascii_case(".lnk");
    if !is_link {
        return StartedApp::of(target, "");
    }
    let wide = to_wide_null(target);
    let (mut path, mut args) = ([0u16; 1024], [0u16; 2048]);
    // SAFETY: Every buffer outlives its call.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
        link.GetPath(&mut path, std::ptr::null_mut(), 0).ok()?;
        link.GetArguments(&mut args).ok()?;
    }
    let text = |units: &[u16]| {
        let len = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..len])
    };
    StartedApp::of(&text(&path), &text(&args))
}
