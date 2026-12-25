//! The disks of this computer: what each one is, its name, taking it out and erasing it, and the
//! disks that are inside files.

use std::path::{Path, PathBuf};
use std::time::Duration;

use shell_core::i18n::{desktop_strings, fill, finder_strings};
use shell_ports::{DiskKind, DiskState, DriveVolume};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_SHARING_VIOLATION, ERROR_SUCCESS, ERROR_UNRECOGNIZED_VOLUME,
    FVE_E_LOCKED_VOLUME, HANDLE,
};
use windows::Win32::NetworkManagement::WNet::{
    NET_CONNECT_FLAGS, WNetCancelConnection2W, WNetGetConnectionW,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, OPEN_EXISTING,
    QueryDosDeviceW, SetVolumeLabelW,
};
use windows::Win32::Storage::Vhd::{
    ATTACH_VIRTUAL_DISK_FLAG, ATTACH_VIRTUAL_DISK_FLAG_PERMANENT_LIFETIME,
    ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY, AttachVirtualDisk, GetVirtualDiskPhysicalPath,
    OPEN_VIRTUAL_DISK_FLAG_NONE, OpenVirtualDisk, VIRTUAL_DISK_ACCESS_READ, VIRTUAL_STORAGE_TYPE,
    VIRTUAL_STORAGE_TYPE_DEVICE_ISO, VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
};
use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx};
use windows::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SetThreadErrorMode, THREAD_ERROR_MODE,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
    STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
};
use windows::Win32::UI::Shell::{
    ASSOCF_NONE, ASSOCSTR_PROGID, AssocQueryStringW, IShellFolder, SHBindToParent, SHFMT_ID_DEFAULT,
    SHFMT_OPT_NONE, SHFormatDrive, SHGDN_NORMAL, SHParseDisplayName,
};
use windows::core::{Error, HSTRING, PCWSTR, PWSTR, Result as WinResult, w};

use crate::app_window::AppWakeHandle;
use crate::desktop::shell_open;
use crate::tracker::ComStaGuard;

/// `winbase.h`: what `GetDriveTypeW` answers.
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_CDROM: u32 = 5;
const DRIVE_RAMDISK: u32 = 6;
/// `winnt.h`: a volume nothing is written on.
const FILE_READ_ONLY_VOLUME: u32 = 0x0008_0000;

fn text(units: &[u16]) -> String {
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn wide(path: &Path) -> HSTRING {
    HSTRING::from(path.as_os_str())
}

/// `C:` of `C:\`.
fn letter_of(root: &Path) -> String {
    root.to_string_lossy().trim_end_matches('\\').to_string()
}

pub(crate) fn drive_type(root: &Path) -> u32 {
    // SAFETY: Plain query; the string outlives it.
    unsafe { GetDriveTypeW(&wide(root)) }
}

/// While it lives, a drive with nothing in it is an error for this thread, not a box of Windows'
/// that asks the user for a disk.
struct Quiet(THREAD_ERROR_MODE);

impl Quiet {
    fn new() -> Self {
        let mut before = THREAD_ERROR_MODE(0);
        // SAFETY: Of the calling thread only.
        let _ = unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, Some(&raw mut before)) };
        Self(before)
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        // SAFETY: Puts back what this thread had.
        let _ = unsafe { SetThreadErrorMode(self.0, None) };
    }
}

/// The disks that are in, by letter. A drive with no disc or card in it is not one. It may wait
/// for a disc to turn, but never for a server: those are told only by name.
pub(crate) fn volumes() -> Vec<DriveVolume> {
    let _quiet = Quiet::new();
    // SAFETY: Plain query: a bit for each letter.
    let letters = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|at| letters & (1 << at) != 0)
        .filter_map(|at| volume(PathBuf::from(format!("{}:\\", char::from(b'A' + at)))))
        .collect()
}

fn volume(root: PathBuf) -> Option<DriveVolume> {
    let t = finder_strings();
    let letter = letter_of(&root);
    let mut disk = DriveVolume::default();
    let unnamed = match drive_type(&root) {
        DRIVE_REMOTE => {
            disk.kind = DiskKind::Server;
            disk.label = share_of(&letter).unwrap_or_default();
            t.network_drive
        }
        kind @ (DRIVE_REMOVABLE | DRIVE_FIXED | DRIVE_CDROM | DRIVE_RAMDISK) => {
            read(&root, kind, &mut disk)?;
            // Windows calls an external disk "fixed" as well: its cable tells them apart.
            let (is, unnamed) = match kind {
                DRIVE_CDROM => (DiskKind::Optical, t.optical_drive),
                DRIVE_REMOVABLE => (DiskKind::External, t.removable_disk),
                DRIVE_FIXED if is_plugged_in(&letter) => (DiskKind::External, t.local_disk),
                _ => (DiskKind::Hard, t.local_disk),
            };
            disk.kind = is;
            unnamed
        }
        _ => return None,
    };
    disk.display_name = if disk.label.is_empty() {
        fill(unnamed, &[&letter])
    } else {
        format!("{} ({letter})", disk.label)
    };
    disk.root_path = root;
    Some(disk)
}

/// What Windows has of the disk at `root`. `None` when the drive is empty.
fn read(root: &Path, kind: u32, disk: &mut DriveVolume) -> Option<()> {
    let (mut label, mut format, mut flags) = ([0u16; 261], [0u16; 261], 0);
    // SAFETY: Fills locals, whose lengths go along.
    let read = unsafe {
        GetVolumeInformationW(
            &wide(root),
            Some(&mut label),
            None,
            None,
            Some(&raw mut flags),
            Some(&mut format),
        )
    };
    disk.state = match read {
        Ok(()) => DiskState::Ready,
        Err(why) if why.code() == FVE_E_LOCKED_VOLUME => DiskState::Locked,
        Err(why) if why.code() == ERROR_UNRECOGNIZED_VOLUME.to_hresult() => DiskState::Unreadable,
        Err(_) if kind == DRIVE_FIXED => DiskState::Unreadable,
        Err(_) => return None,
    };
    if disk.state == DiskState::Ready {
        disk.label = text(&label);
        disk.format = text(&format);
        disk.read_only = flags & FILE_READ_ONLY_VOLUME != 0;
        (disk.total_bytes, disk.free_bytes) = space(root).unwrap_or_default();
    }
    Some(())
}

/// How many bytes a disk has, and how many of them are free. A server may take long to answer.
pub fn space(root: &Path) -> Option<(u64, u64)> {
    let (mut free, mut total) = (0, 0);
    // SAFETY: Fills two locals.
    unsafe {
        GetDiskFreeSpaceExW(&wide(root), Some(&raw mut free), Some(&raw mut total), None)
    }
    .ok()?;
    Some((total, free))
}

/// The folder of a server that a letter stands for, by its name. Windows keeps it: the server is
/// not asked.
fn share_of(letter: &str) -> Option<String> {
    let mut remote = [0u16; 1024];
    let mut length = remote.len() as u32;
    // SAFETY: `remote` holds `length` units.
    let found = unsafe {
        WNetGetConnectionW(
            &HSTRING::from(letter),
            Some(PWSTR(remote.as_mut_ptr())),
            &raw mut length,
        )
    };
    let remote = text(&remote);
    let name = remote.trim_end_matches('\\').rsplit('\\').next()?;
    (found == ERROR_SUCCESS && !name.is_empty()).then(|| name.to_string())
}

/// Whether the disk is one that comes and goes: on USB or another cable that is pulled out, or
/// inside a file.
fn is_plugged_in(letter: &str) -> bool {
    /// `STORAGE_BUS_TYPE` from `winioctl.h`.
    const BUS_1394: i32 = 4;
    const BUS_USB: i32 = 7;
    const BUS_SD: i32 = 12;
    const BUS_MMC: i32 = 13;
    const BUS_FILE: i32 = 15;
    let device = HSTRING::from(format!(r"\\.\{letter}"));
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
        matches!(about.BusType.0, BUS_1394 | BUS_USB | BUS_SD | BUS_MMC | BUS_FILE)
    }
}

/// Has Windows let go of the disk at `root`, and waits until it did.
pub fn eject(root: &Path, name: &str) -> Result<(), String> {
    let _com = ComStaGuard::init();
    let _quiet = Quiet::new();
    let gone = if drive_type(root) == DRIVE_REMOTE {
        // For this session: a server that Windows is to connect to again is back in the next.
        let letter = HSTRING::from(letter_of(root));
        // SAFETY: Plain call; the string outlives it.
        unsafe { WNetCancelConnection2W(&letter, NET_CONNECT_FLAGS(0), false) == ERROR_SUCCESS }
    } else {
        shell_open::run_verb(root, w!("eject"));
        // Windows takes a moment, and says nothing when a program holds the disk.
        (0..24).any(|_| {
            std::thread::sleep(Duration::from_millis(250));
            !root.exists()
        })
    };
    gone.then_some(()).ok_or_else(|| fill(desktop_strings().could_not_eject, &[&name]))
}

/// Gives the disk at `root` another name. For one that only an administrator may name, Windows
/// asks over the window `owner`, as in Explorer.
pub fn rename(root: &Path, name: &str, owner: AppWakeHandle) -> Result<(), String> {
    let _com = ComStaGuard::init();
    let name = HSTRING::from(name);
    // SAFETY: Plain call; the strings outlive it.
    unsafe { SetVolumeLabelW(&wide(root), &name) }
        .or_else(|_| rename_as_explorer(root, &name, owner))
        // The user said no to Windows: there is nothing to tell them.
        .or_else(|why| (why.code() == ERROR_CANCELLED.to_hresult()).then_some(()).ok_or(why))
        .map_err(|why| fill(finder_strings().rename_failed, &[&why.message()]))
}

fn rename_as_explorer(root: &Path, name: &HSTRING, owner: AppWakeHandle) -> WinResult<()> {
    let mut whole = std::ptr::null_mut();
    // SAFETY: The shell's own objects, on this COM thread. `child` is a part of `whole`, which is
    // given back once both are done with.
    unsafe {
        SHParseDisplayName(&wide(root), None::<&IBindCtx>, &raw mut whole, 0, None)?;
        let mut child = std::ptr::null_mut();
        let named = SHBindToParent::<IShellFolder>(whole, Some(&raw mut child))
            .and_then(|folder| folder.SetNameOf(Some(owner.hwnd()), child, name, SHGDN_NORMAL, None));
        CoTaskMemFree(Some(whole.cast()));
        named
    }
}

/// Windows' own window to erase a disk, over the window `owner`: it asks, and says how it went.
pub fn erase(root: &Path, owner: AppWakeHandle) {
    let _com = ComStaGuard::init();
    let Some(letter @ b'A'..=b'Z') = letter_of(root).bytes().next() else {
        return;
    };
    // SAFETY: Shows the shell's window and returns once it is closed.
    unsafe {
        SHFormatDrive(owner.hwnd(), u32::from(letter - b'A'), SHFMT_ID_DEFAULT, SHFMT_OPT_NONE);
    }
}

/// Has Windows ask for the password of a locked disk. Returns whether it is open.
pub fn unlock(root: &Path) -> bool {
    let _com = ComStaGuard::init();
    let _quiet = Quiet::new();
    // Windows does not say when its window is done with.
    shell_open::run_verb(root, w!("unlock-bde"))
        && (0..480).any(|_| {
            std::thread::sleep(Duration::from_millis(250));
            volume(root.to_path_buf()).is_none_or(|disk| disk.state != DiskState::Locked)
        })
        && root.exists()
}

/// Whether `file` is a disk image that Windows itself opens: the user may have another program
/// for those.
pub fn is_image(file: &Path) -> bool {
    let Some(extension) = file.extension() else {
        return false;
    };
    let extension = HSTRING::from(format!(".{}", extension.to_string_lossy()));
    let mut kind = [0u16; 128];
    let mut length = kind.len() as u32;
    // SAFETY: `kind` holds `length` units, and the other string outlives the call.
    let found = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_PROGID,
            &extension,
            PCWSTR::null(),
            Some(PWSTR(kind.as_mut_ptr())),
            &raw mut length,
        )
    };
    found.is_ok() && text(&kind).eq_ignore_ascii_case("Windows.IsoFile")
}

/// Puts the disk that is inside `file` among the others. Returns where it is.
pub fn open_image(file: &Path) -> Result<PathBuf, String> {
    let could_not = |why: Error| fill(desktop_strings().could_not, &[&why.message()]);
    let device = attach(file, ATTACH_VIRTUAL_DISK_FLAG_PERMANENT_LIFETIME).map_err(could_not)?;
    // The letter comes a moment later.
    (0..40)
        .find_map(|_| {
            root_of(&device).or_else(|| {
                std::thread::sleep(Duration::from_millis(125));
                None
            })
        })
        .ok_or_else(|| could_not(Error::from(ERROR_UNRECOGNIZED_VOLUME)))
}

/// Opens the image `file` as a drive. Returns the drive's name in Windows.
fn attach(file: &Path, how: ATTACH_VIRTUAL_DISK_FLAG) -> WinResult<String> {
    let kind = VIRTUAL_STORAGE_TYPE {
        DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_ISO,
        VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
    };
    let mut image = HANDLE::default();
    let mut path = [0u16; 260];
    let mut bytes = size_of_val(&path) as u32;
    // SAFETY: `image` is open between the first call and `CloseHandle`; `path` is as large as said.
    unsafe {
        OpenVirtualDisk(
            &raw const kind,
            &wide(file),
            VIRTUAL_DISK_ACCESS_READ,
            OPEN_VIRTUAL_DISK_FLAG_NONE,
            None,
            &raw mut image,
        )
        .ok()?;
        let how = ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY | how;
        let attached = match AttachVirtualDisk(image, None, how, 0, None, None) {
            // It is among the disks already.
            ERROR_SHARING_VIOLATION => Ok(()),
            other => other.ok(),
        };
        let found = attached.and_then(|()| {
            GetVirtualDiskPhysicalPath(image, &raw mut bytes, PWSTR(path.as_mut_ptr())).ok()
        });
        let _ = CloseHandle(image);
        found?;
    }
    Ok(text(&path))
}

/// Where the drive `device` (`\\.\CDROM1`) is among the letters.
fn root_of(device: &str) -> Option<PathBuf> {
    let drive = device.rsplit('\\').next()?;
    // SAFETY: Plain query: a bit for each letter.
    let letters = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|at| letters & (1 << at) != 0).find_map(|at| {
        let letter = format!("{}:", char::from(b'A' + at));
        let mut target = [0u16; 260];
        // SAFETY: Fills a local.
        unsafe { QueryDosDeviceW(&HSTRING::from(&letter), Some(&mut target)) };
        let target = text(&target);
        let is = target.rsplit('\\').next().is_some_and(|name| name.eq_ignore_ascii_case(drive));
        is.then(|| PathBuf::from(format!("{letter}\\")))
    })
}

#[cfg(test)]
mod tests {
    use windows::Win32::Storage::Vhd::ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER;

    use super::*;

    #[test]
    fn the_disk_windows_is_on_is_read_and_stays_in() {
        let Some(letter) = std::env::var_os("SystemDrive") else {
            return;
        };
        let root = PathBuf::from(format!("{}\\", letter.to_string_lossy()));
        let disk = volumes().into_iter().find(|disk| disk.root_path == root).unwrap();
        assert_eq!((disk.kind, disk.state), (DiskKind::Hard, DiskState::Ready));
        assert!(!disk.kind.ejects() && !disk.read_only);
        assert!(disk.total_bytes > disk.free_bytes && disk.free_bytes > 0);
        assert!(!disk.format.is_empty());
        assert!(disk.display_name.contains(&*letter.to_string_lossy()));
        assert_eq!(root_of("CDROM99"), None);
    }

    /// The smallest image Windows takes: an ISO 9660 volume with nothing in it.
    fn empty_image() -> Vec<u8> {
        const SECTOR: usize = 2048;
        let mut image = vec![0u8; SECTOR * 200];
        let both = |value: u32| [value.to_le_bytes(), value.to_be_bytes()].concat();
        let both16 = |value: u16| [value.to_le_bytes(), value.to_be_bytes()].concat();
        let folder = |name: u8| {
            let mut entry = vec![34, 0];
            entry.extend(both(20));
            entry.extend(both(SECTOR as u32));
            entry.extend([126, 1, 1, 0, 0, 0, 0, 2, 0, 0]);
            entry.extend(both16(1));
            entry.extend([1, name]);
            entry
        };
        let mut put = |at: usize, bytes: &[u8]| image[at..at + bytes.len()].copy_from_slice(bytes);
        let main = SECTOR * 16;
        put(main, b"\x01CD001\x01");
        put(main + 8, &[b' '; 32]);
        put(main + 40, b"MAKO                            ");
        put(main + 80, &both(200));
        put(main + 120, &both16(1));
        put(main + 124, &both16(1));
        put(main + 128, &both16(SECTOR as u16));
        put(main + 132, &both(10));
        put(main + 140, &18u32.to_le_bytes());
        put(main + 148, &19u32.to_be_bytes());
        put(main + 156, &folder(0));
        put(main + 190, &[b' '; 623]);
        put(main + 813, &[b'0'; 68]);
        put(main + 881, &[1]);
        put(SECTOR * 17, b"\xFFCD001\x01");
        put(SECTOR * 18, &[1, 0, 20, 0, 0, 0, 1, 0, 0, 0]);
        put(SECTOR * 19, &[1, 0, 0, 0, 0, 20, 0, 1, 0, 0]);
        put(SECTOR * 20, &[folder(0), folder(1)].concat());
        image
    }

    /// Without a letter and only while its handle is open, so that nothing of it is seen.
    #[test]
    #[ignore = "adds a drive to the computer for a moment"]
    fn the_disk_inside_a_file_is_opened_and_what_is_none_is_refused() {
        let folder = std::env::temp_dir().join(format!("mako-disk-image-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (image, text) = (folder.join("a.iso"), folder.join("b.iso"));
        std::fs::write(&image, empty_image()).unwrap();
        std::fs::write(&text, "not a disk").unwrap();
        let device = attach(&image, ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER);
        let refused = attach(&text, ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER);
        std::fs::remove_dir_all(&folder).unwrap();
        let device = device.unwrap();
        assert!(device.to_ascii_uppercase().starts_with(r"\\.\CDROM"), "{device}");
        assert!(refused.is_err());
    }
}
