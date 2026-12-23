//! What the desktop asks of the Windows shell: opening things, the programs that open them,
//! shortcuts, disks, and the menu with what other apps add to it. On a worker's thread with COM,
//! and the parts that load other companies' code into the process that asks (`Show More Options`,
//! properties) in a process of their own.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::Duration;

use desktop_ui::items::DiskKind;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, IWICImagingFactory,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
    GetVolumeInformationW, OPEN_EXISTING,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree, IBindCtx,
    IDataObject,
    IPersistFile,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
    STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
};
use windows::Win32::UI::Shell::{
    ASSOC_FILTER_RECOMMENDED, ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW,
    BHID_SFUIObject, CMF_EXPLORE, FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    CMF_NORMAL, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
    IAssocHandler, IContextMenu, IContextMenu2, IContextMenu3, IShellDispatch4, IShellFolder,
    IShellItem, IShellItemArray, IShellLinkW, OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO,
    SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SEE_MASK_UNICODE, SHAssocEnumHandlers,
    SHCreateItemFromParsingName, SHCreateShellItemArrayFromShellItem, SHELLEXECUTEINFOW,
    SHObjectProperties, SHOP_FILEPATH, SHOpenWithDialog, Shell, ShellExecuteExW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GWLP_USERDATA, GetWindowLongPtrW,
    PostMessageW, RegisterClassW, SW_SHOWNORMAL,
    SetForegroundWindow, SetWindowLongPtrW, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NULL,
    WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{HSTRING, Interface, PCSTR, PCWSTR, PWSTR, Result as WinResult, w};

use super::keep_alive::ShellHold;
use crate::ole_drag::{OleInitGuard, build_shell_data_object};

fn wide(path: &Path) -> HSTRING {
    HSTRING::from(path.as_os_str())
}

fn shell_item(path: &Path) -> WinResult<IShellItem> {
    // SAFETY: Plain shell call; the string outlives it.
    unsafe { SHCreateItemFromParsingName(&wide(path), None::<&IBindCtx>) }
}

/// The Desktop folder that all users share, if there is one.
pub(super) fn shared_desktop() -> Option<PathBuf> {
    // SAFETY: The string is a copy the caller frees.
    unsafe {
        let name = SHGetKnownFolderPath(&FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, None).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0.cast::<c_void>()));
        path.filter(|path| path.is_dir())
    }
}

// Opening.

/// Runs a verb of the shell's on a path. Returns whether the shell took it.
fn run_verb(path: &Path, verb: PCWSTR) -> bool {
    let file = wide(path);
    let folder = path.parent().map(wide).unwrap_or_default();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC,
        lpVerb: verb,
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: PCWSTR(folder.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: Every string outlives the call, which waits until it no longer needs them.
    unsafe { ShellExecuteExW(&raw mut info) }.is_ok()
}

/// Opens a file with the program it is opened with.
pub(super) fn open(path: &Path) {
    run_verb(path, PCWSTR::null());
}

/// Opens a folder in Mako's Finder when `use_finder` is enabled, otherwise directly in Windows
/// File Explorer (and falls back to Explorer if `mako-finder.exe` cannot be launched). It waits for
/// the Finder: not for the thread of a window, unless that window goes with it.
pub(super) fn open_folder(path: &Path, use_finder: bool) {
    if !use_finder {
        crate::default_apps::open_folder_in_explorer(path);
        return;
    }
    let message = shell_ipc::DockMessage::OpenAt {
        path: path.to_path_buf(),
    };
    if shell_ipc::send_dock_message(&shell_ipc::default_pipe_name(), &message).is_ok() {
        return;
    }
    let finder = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("mako-finder.exe"))
        .filter(|exe| exe.is_file());
    let started =
        finder.is_some_and(|finder| std::process::Command::new(finder).arg(path).spawn().is_ok());
    if !started {
        crate::default_apps::open_folder_in_explorer(path);
    }
}

/// The programs that open files like this one, by name, the usual one first.
pub(super) fn programs(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = usual_program(path).into_iter().collect();
    for handler in handlers(path) {
        if let Some(name) = name_of(&handler)
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    names
}

fn dotted_extension(path: &Path) -> Option<HSTRING> {
    let extension = path.extension()?.to_string_lossy();
    Some(HSTRING::from(format!(".{extension}")))
}

fn usual_program(path: &Path) -> Option<String> {
    let extension = dotted_extension(path)?;
    let mut name = [0u16; 260];
    let mut length = name.len() as u32;
    // SAFETY: `name` holds `length` units, and the other string outlives the call.
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_FRIENDLYAPPNAME,
            &extension,
            PCWSTR::null(),
            Some(PWSTR(name.as_mut_ptr())),
            &raw mut length,
        )
    }
    .ok()
    .ok()?;
    let name = String::from_utf16_lossy(&name[..(length as usize).saturating_sub(1)]);
    (!name.is_empty()).then_some(name)
}

fn handlers(path: &Path) -> Vec<IAssocHandler> {
    let Some(extension) = dotted_extension(path) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    // SAFETY: Reads the list of programs the registry has for an extension; none is loaded.
    unsafe {
        let Ok(all) = SHAssocEnumHandlers(&extension, ASSOC_FILTER_RECOMMENDED) else {
            return found;
        };
        while found.len() < 24 {
            let mut one = [None];
            if all.Next(&mut one, None).is_err() {
                break;
            }
            let [Some(handler)] = one else {
                break;
            };
            found.push(handler);
        }
    }
    found
}

fn name_of(handler: &IAssocHandler) -> Option<String> {
    // SAFETY: The string is a copy the caller frees.
    unsafe {
        let name = handler.GetUIName().ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast::<c_void>()));
        text.filter(|text| !text.is_empty())
    }
}

/// Opens `paths` with the program called `name` in [`programs`].
pub(super) fn open_with(paths: &[PathBuf], name: &str) {
    let Some(first) = paths.first() else {
        return;
    };
    if usual_program(first).as_deref() == Some(name) {
        for path in paths {
            open(path);
        }
        return;
    }
    let handler = handlers(first)
        .into_iter()
        .find(|handler| name_of(handler).as_deref() == Some(name));
    if let (Some(handler), Ok(data)) = (handler, build_shell_data_object(paths)) {
        // SAFETY: Starts the program with the files, as Explorer's menu does.
        let _ = unsafe { handler.Invoke(&data) };
    }
}

/// Windows' own list of every program.
pub(super) fn open_with_other(path: &Path) {
    let file = wide(path);
    let info = OPENASINFO {
        pcszFile: PCWSTR(file.as_ptr()),
        pcszClass: PCWSTR::null(),
        oaifInFlags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC,
    };
    // SAFETY: `info` and its string outlive the call.
    let _ = unsafe { SHOpenWithDialog(None, &raw const info) };
}

/// Writes a shortcut to `to` at `link`.
pub(super) fn make_shortcut(to: &Path, link: &Path) -> WinResult<()> {
    // SAFETY: The shell's own object, used on this COM thread; the strings outlive the calls.
    unsafe {
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shortcut.SetPath(&wide(to))?;
        if let Some(folder) = to.parent() {
            shortcut.SetWorkingDirectory(&wide(folder))?;
        }
        let file: IPersistFile = shortcut.cast()?;
        file.Save(&wide(link), true)
    }
}

/// Shows the desktop, or brings the windows back, as Win+D does.
pub(super) fn toggle_desktop() {
    // SAFETY: Asks Explorer, over COM.
    unsafe {
        if let Ok(shell) = CoCreateInstance::<_, IShellDispatch4>(
            &Shell,
            None,
            CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER,
        ) {
            let _ = shell.ToggleDesktop();
        }
    }
}

/// The box Alt+F4 opens on the desktop of Windows.
pub(super) fn ask_to_shut_down() {
    // SAFETY: Asks Explorer, over COM.
    unsafe {
        if let Ok(shell) = CoCreateInstance::<_, IShellDispatch4>(
            &Shell,
            None,
            CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER,
        ) {
            let _ = shell.ShutdownWindows();
        }
    }
}

// Disks.

pub(super) fn eject(root: &Path) {
    run_verb(root, w!("eject"));
}

/// What kind of disk is at `root`. `None` when there is nothing to show: a drive without a disc
/// or a card in it.
pub(super) fn disk_kind(root: &Path, network: bool) -> Option<DiskKind> {
    /// From `winbase.h`.
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_CDROM: u32 = 5;
    if network {
        return Some(DiskKind::Server);
    }
    let name = wide(root);
    // SAFETY: Reads what kind of drive it is, and whether something is in it.
    let (kind, ready) = unsafe {
        (
            GetDriveTypeW(&name),
            GetVolumeInformationW(&name, None, None, None, None, None).is_ok(),
        )
    };
    if !ready {
        return None;
    }
    match kind {
        DRIVE_CDROM => Some(DiskKind::Optical),
        DRIVE_REMOVABLE => Some(DiskKind::External),
        // Windows calls an external disk "fixed" as well: its cable tells them apart.
        DRIVE_FIXED if is_plugged_in(root) => Some(DiskKind::External),
        DRIVE_FIXED => Some(DiskKind::Hard),
        _ => None,
    }
}

/// Whether the disk is on USB or another cable that is pulled out.
fn is_plugged_in(root: &Path) -> bool {
    /// `STORAGE_BUS_TYPE` from `winioctl.h`.
    const BUS_1394: i32 = 4;
    const BUS_USB: i32 = 7;
    const BUS_SD: i32 = 12;
    const BUS_MMC: i32 = 13;
    let letter = root.to_string_lossy();
    let device = HSTRING::from(format!(r"\\.\{}", letter.trim_end_matches('\\')));
    // SAFETY: Opens the volume without any right, which is enough to ask what it is. `answer` is
    // as large as said, and only the fixed part at its start is read.
    unsafe {
        let Ok(volume) = CreateFileW(
            &device,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        ) else {
            return false;
        };
        let question = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceProperty,
            QueryType: PropertyStandardQuery,
            ..Default::default()
        };
        let mut answer = [0u64; 128];
        let mut length = 0;
        let asked = DeviceIoControl(
            volume,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const question).cast()),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(answer.as_mut_ptr().cast()),
            size_of_val(&answer) as u32,
            Some(&raw mut length),
            None,
        );
        let _ = CloseHandle(volume);
        if asked.is_err() || (length as usize) < size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
            return false;
        }
        let about = &*answer.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>();
        matches!(about.BusType.0, BUS_1394 | BUS_USB | BUS_SD | BUS_MMC)
    }
}

/// How large a picture is, from its first bytes alone.
pub(super) fn picture_size(path: &Path) -> Option<(u32, u32)> {
    // SAFETY: The imaging objects are used on this COM thread only.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory
            .CreateDecoderFromFilename(&wide(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&raw mut width, &raw mut height).ok()?;
        Some((width, height))
    }
}

// Windows' own menu and properties, in a process of their own.

/// What the second process is started for.
pub(super) const MENU_ARG: &str = "--shell-menu";
pub(super) const PROPERTIES_ARG: &str = "--shell-properties";

/// Starts this program again to show something that loads what other apps add to the shell:
/// whatever that does, the desktop and the Dock are not in the same process.
fn start_helper(args: &[&std::ffi::OsStr]) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    // SAFETY: Hands on the right to come to the front, which a click on the desktop gave.
    let _ = unsafe {
        windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
            windows::Win32::UI::WindowsAndMessaging::ASFW_ANY,
        )
    };
    let _ = std::process::Command::new(exe).args(args).spawn();
}

/// `Show More Options` for `paths`, or for the background of `folder` when there are none, at a
/// place on the screen.
pub(super) fn show_windows_menu(folder: &Path, paths: &[PathBuf], at: (i32, i32)) {
    let (x, y) = (at.0.to_string(), at.1.to_string());
    let mut args: Vec<&std::ffi::OsStr> = vec![
        MENU_ARG.as_ref(),
        x.as_ref(),
        y.as_ref(),
        folder.as_os_str(),
    ];
    args.extend(paths.iter().map(|path| path.as_os_str()));
    start_helper(&args);
}

pub(super) fn show_properties(path: &Path) {
    start_helper(&[PROPERTIES_ARG.as_ref(), path.as_os_str()]);
}

/// The second process's whole life. Returns whether `args` were for it.
pub(super) fn run_helper(args: &[std::ffi::OsString]) -> bool {
    let Some(what) = args.first().and_then(|arg| arg.to_str()) else {
        return false;
    };
    match what {
        PROPERTIES_ARG => {
            if let Some(path) = args.get(1) {
                let _ole = OleInitGuard::init();
                let hold = ShellHold::new();
                // SAFETY: The string outlives the call, which makes the box on its own thread.
                let _ = unsafe {
                    SHObjectProperties(
                        None,
                        SHOP_FILEPATH,
                        &HSTRING::from(path.as_os_str()),
                        PCWSTR::null(),
                    )
                };
                hold.wait(Duration::from_secs(2));
            }
            true
        }
        MENU_ARG => {
            let number = |at: usize| args.get(at)?.to_str()?.parse::<i32>().ok();
            if let (Some(x), Some(y), Some(folder)) = (number(1), number(2), args.get(3)) {
                let paths: Vec<PathBuf> = args[4..].iter().map(PathBuf::from).collect();
                let _ole = OleInitGuard::init();
                let hold = ShellHold::new();
                let _ = windows_menu(Path::new(folder), &paths, (x, y));
                // What was chosen may still be at work: a copy, a box, a question.
                hold.wait(Duration::from_millis(300));
            }
            true
        }
        _ => false,
    }
}

/// The menu object, for the window procedure: submenus of other apps draw themselves in it.
struct MenuOwner {
    second: Option<IContextMenu2>,
    third: Option<IContextMenu3>,
}

unsafe extern "system" fn menu_owner_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: The pointer is null or the `MenuOwner` that outlives the menu.
    unsafe {
        let owner = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const MenuOwner;
        if let Some(owner) = owner.as_ref()
            && matches!(
                message,
                WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
            )
        {
            if let Some(menu) = &owner.third {
                let mut result = LRESULT(0);
                if menu
                    .HandleMenuMsg2(message, wparam, lparam, Some(&raw mut result))
                    .is_ok()
                {
                    return result;
                }
            } else if let Some(menu) = &owner.second
                && menu.HandleMenuMsg(message, wparam, lparam).is_ok()
            {
                return LRESULT(0);
            }
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

/// The window a menu of Windows' belongs to, gone with it however it ends.
struct MenuWindow(HWND);

impl Drop for MenuWindow {
    fn drop(&mut self) {
        // SAFETY: Made by this thread, which is the one that drops it; nothing is to be told of
        // what its messages went to.
        unsafe {
            SetWindowLongPtrW(self.0, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.0);
        }
    }
}

fn windows_menu(folder: &Path, paths: &[PathBuf], at: (i32, i32)) -> WinResult<()> {
    const FIRST: u32 = 1;
    const LAST: u32 = 0x7FFF;
    let name = w!("MakoDesktopShellMenu");
    // SAFETY: One thread makes the window, the menu and the objects behind it, shows the menu,
    // and lets go of them in the opposite order. `owner` outlives the window that points to it.
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(menu_owner_proc),
            lpszClassName: name,
            ..Default::default()
        };
        RegisterClassW(&raw const class);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            name,
            PCWSTR::null(),
            WS_POPUP,
            at.0,
            at.1,
            1,
            1,
            None,
            None,
            None,
            None,
        )?;
        let window = MenuWindow(hwnd);
        let menu: IContextMenu = if paths.is_empty() {
            let folder: IShellFolder =
                shell_item(folder)?.BindToHandler(None::<&IBindCtx>, &windows::Win32::UI::Shell::BHID_SFObject)?;
            folder.CreateViewObject(hwnd)?
        } else if let [one] = paths {
            let items: IShellItemArray = SHCreateShellItemArrayFromShellItem(&shell_item(one)?)?;
            items.BindToHandler(None::<&IBindCtx>, &BHID_SFUIObject)?
        } else {
            let data: IDataObject = build_shell_data_object(paths)?;
            let items: IShellItemArray =
                windows::Win32::UI::Shell::SHCreateShellItemArrayFromDataObject(&data)?;
            items.BindToHandler(None::<&IBindCtx>, &BHID_SFUIObject)?
        };
        let owner = MenuOwner {
            second: menu.cast().ok(),
            third: menu.cast().ok(),
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &raw const owner as isize);
        let popup = CreatePopupMenu()?;
        let filled = menu.QueryContextMenu(popup, 0, FIRST, LAST, CMF_NORMAL | CMF_EXPLORE);
        if filled.is_ok() {
            let _ = SetForegroundWindow(hwnd);
            let chosen = TrackPopupMenuEx(
                popup,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                at.0,
                at.1,
                hwnd,
                None,
            );
            // Or the menu would not close on a click elsewhere the next time.
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let chosen = chosen.0 as u32;
            if chosen >= FIRST {
                let verb = (chosen - FIRST) as usize;
                let place = POINT { x: at.0, y: at.1 };
                let run = CMINVOKECOMMANDINFOEX {
                    cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    fMask: SEE_MASK_UNICODE | SEE_MASK_NOASYNC,
                    hwnd,
                    lpVerb: PCSTR(verb as *const u8),
                    lpVerbW: PCWSTR(verb as *const u16),
                    nShow: SW_SHOWNORMAL.0,
                    ptInvoke: place,
                    ..Default::default()
                };
                let _ = menu.InvokeCommand((&raw const run).cast::<CMINVOKECOMMANDINFO>());
            }
        }
        let _ = DestroyMenu(popup);
        drop(menu);
        drop(window);
        drop(owner);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracker::ComStaGuard;

    #[test]
    fn other_arguments_start_the_desktop() {
        assert!(!run_helper(&[]));
        assert!(!run_helper(&["--parent".into(), "12".into()]));
    }

    #[test]
    fn a_shortcut_is_written_where_it_was_asked_for() {
        let _com = ComStaGuard::init();
        let folder =
            std::env::temp_dir().join(format!("mako-desktop-test-link-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let to = folder.join("a.txt");
        std::fs::write(&to, "A").unwrap();
        let link = folder.join("atalho de a.lnk");
        make_shortcut(&to, &link).unwrap();
        let bytes = std::fs::read(&link).unwrap();
        assert_eq!(bytes[0], 0x4C, "the header of a shortcut");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_disk_windows_is_on_is_no_external_one() {
        let root = std::env::var_os("SystemDrive")
            .map(|drive| PathBuf::from(format!("{}\\", drive.to_string_lossy())));
        if let Some(root) = root {
            assert_eq!(disk_kind(&root, false), Some(DiskKind::Hard));
        }
        assert_eq!(disk_kind(Path::new(r"\\a\b"), true), Some(DiskKind::Server));
    }
}
