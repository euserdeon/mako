//! What Media Foundation is asked through. Its libraries are looked for when a film is first
//! read: some editions of Windows come without them, and Mako has to start there too.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFByteStream, IMFDXGIDeviceManager, IMFMediaType, IMFSourceReader, MF_VERSION, MFSTARTUP_LITE,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, IStream};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{Error, HRESULT, Interface, PCSTR, PCWSTR, Result, s, w};

type Out = *mut *mut c_void;

struct Functions {
    startup: unsafe extern "system" fn(u32, u32) -> HRESULT,
    shutdown: unsafe extern "system" fn() -> HRESULT,
    attributes: unsafe extern "system" fn(Out, u32) -> HRESULT,
    media_type: unsafe extern "system" fn(Out) -> HRESULT,
    bytes_of: unsafe extern "system" fn(*mut c_void, Out) -> HRESULT,
    device_manager: unsafe extern "system" fn(*mut u32, Out) -> HRESULT,
    reader: unsafe extern "system" fn(*mut c_void, *mut c_void, Out) -> HRESULT,
}

fn functions() -> Option<&'static Functions> {
    static FUNCTIONS: OnceLock<Option<Functions>> = OnceLock::new();
    FUNCTIONS.get_or_init(find_functions).as_ref()
}

fn find_functions() -> Option<Functions> {
    // SAFETY: They are Windows' own, from its folder alone, and stay for as long as the program.
    let library = |name: PCWSTR| unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok();
    let (platform, reading) = (library(w!("mfplat.dll"))?, library(w!("mfreadwrite.dll"))?);
    /// # Safety
    /// `F` is the type of the function that `library` has under `name`.
    unsafe fn find<F>(library: HMODULE, name: PCSTR) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<usize>()) };
        // SAFETY: As large as a pointer, and of that type as the caller says.
        unsafe { GetProcAddress(library, name).map(|found| std::mem::transmute_copy(&found)) }
    }
    // SAFETY: The types are those of Windows' headers.
    unsafe {
        Some(Functions {
            startup: find(platform, s!("MFStartup"))?,
            shutdown: find(platform, s!("MFShutdown"))?,
            attributes: find(platform, s!("MFCreateAttributes"))?,
            media_type: find(platform, s!("MFCreateMediaType"))?,
            bytes_of: find(platform, s!("MFCreateMFByteStreamOnStream"))?,
            device_manager: find(platform, s!("MFCreateDXGIDeviceManager"))?,
            reader: find(reading, s!("MFCreateSourceReaderFromByteStream"))?,
        })
    }
}

/// Media Foundation and COM, there for as long as this is, on the thread that made it.
pub(super) struct Media {
    functions: &'static Functions,
    has_com: bool,
    _stays: std::marker::PhantomData<*const ()>,
}

impl Media {
    pub(super) fn start() -> Option<Self> {
        let functions = functions()?;
        // SAFETY: Undone in `Drop`, on the same thread.
        let has_com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        // SAFETY: Counted by Windows, and undone in `Drop`.
        if unsafe { (functions.startup)(MF_VERSION, MFSTARTUP_LITE) }.is_ok() {
            return Some(Self { functions, has_com, _stays: std::marker::PhantomData });
        }
        if has_com {
            // SAFETY: Undoes the call above.
            unsafe { CoUninitialize() };
        }
        None
    }

    pub(super) fn attributes(&self, room: u32) -> Result<IMFAttributes> {
        // SAFETY: It writes the object to where it is told.
        made(|out| unsafe { (self.functions.attributes)(out, room) })
    }

    pub(super) fn media_type(&self) -> Result<IMFMediaType> {
        // SAFETY: As above.
        made(|out| unsafe { (self.functions.media_type)(out) })
    }

    pub(super) fn bytes_of(&self, file: &IStream) -> Result<IMFByteStream> {
        // SAFETY: As above; it keeps a count of its own on `file`.
        made(|out| unsafe { (self.functions.bytes_of)(file.as_raw(), out) })
    }

    pub(super) fn reader(&self, bytes: &IMFByteStream, asked: &IMFAttributes) -> Result<IMFSourceReader> {
        // SAFETY: As above.
        made(|out| unsafe { (self.functions.reader)(bytes.as_raw(), asked.as_raw(), out) })
    }

    /// One with no graphics card yet, and the number that gives it one.
    pub(super) fn device_manager(&self) -> Result<(IMFDXGIDeviceManager, u32)> {
        let mut token = 0u32;
        // SAFETY: As above, and `token` lives through the call.
        let manager = made(|out| unsafe { (self.functions.device_manager)(&raw mut token, out) })?;
        Ok((manager, token))
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: Undo the calls of `start`, on the same thread.
        unsafe {
            let _ = (self.functions.shutdown)();
            if self.has_com {
                CoUninitialize();
            }
        }
    }
}

/// The object that `make` writes, which is owned here.
fn made<T: Interface>(make: impl FnOnce(Out) -> HRESULT) -> Result<T> {
    let mut out = std::ptr::null_mut();
    make(&raw mut out).ok()?;
    if out.is_null() {
        return Err(Error::empty());
    }
    // SAFETY: Made of this type by the call that just went well, with one count for the caller.
    Ok(unsafe { T::from_raw(out) })
}
