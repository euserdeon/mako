//! Compiles the glass shaders with the crate. `D3DCompile` takes many seconds for the largest, and
//! with that left to each start of Mako the first menu, launcher or switcher stood still for it.

use std::path::{Path, PathBuf};
use std::{env, fs};

/// A program of a source: where it starts, and the profile it is compiled for.
type Entry = (&'static str, &'static str);

/// Each source: the name it is compiled under at run time, its file, and its programs.
const SHADERS: &[(&str, &str, &[Entry])] = &[
    ("menu_glass.hlsl", "src/menu_glass.hlsl", &[("menu_pixel", "ps_4_0")]),
    (
        "dock_glass.hlsl",
        "src/dock_glass.hlsl",
        &[
            ("dock_vertex", "vs_4_0"),
            ("dock_pixel", "ps_4_0"),
            ("dock_luminance", "ps_4_0"),
            ("dock_quad_vertex", "vs_4_0"),
            ("dock_quad_pixel", "ps_4_0"),
            ("capture_changed", "ps_4_0"),
        ],
    ),
    (
        "menu_bar_glass.hlsl",
        "src/menu_bar_glass.hlsl",
        &[
            ("menubar_vertex", "vs_4_0"),
            ("menubar_pixel", "ps_4_0"),
            ("menubar_luma_sample", "ps_4_0"),
        ],
    ),
    (
        "win_anim.hlsl",
        "src/win_anim/shader.hlsl",
        &[
            ("backdrop_vs", "vs_4_0"),
            ("backdrop_ps", "ps_4_0"),
            ("mesh_vs", "vs_4_0"),
            ("mesh_ps", "ps_4_0"),
        ],
    ),
    ("glass_blur.hlsl", "src/glass_blur.hlsl", &[("blur", "ps_4_0")]),
    ("glass_ink.hlsl", "src/glass_ink.hlsl", &[("behind", "ps_4_0")]),
    (
        "wallpaper_composite.hlsl",
        "src/wallpaper_composite.hlsl",
        &[("composite_vs", "vs_4_0"), ("composite_ps", "ps_4_0")],
    ),
    (
        "video_present.hlsl",
        "src/media/video_present.hlsl",
        &[("video_vs", "vs_4_0"), ("video_ps", "ps_4_0")],
    ),
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for (_, file, _) in SHADERS {
        println!("cargo:rerun-if-changed={file}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let table = if env::var_os("CARGO_CFG_WINDOWS").is_some() { compiled(&out) } else { String::new() };
    let table = format!("&[\n{table}]\n");
    fs::write(out.join("shaders.rs"), table).expect("the table of compiled shaders");
}

/// Compiles them all at once and lists them. Where there is no compiler none is, and Mako compiles
/// them as it starts.
#[cfg(windows)]
fn compiled(out: &Path) -> String {
    let programs: Vec<_> = SHADERS
        .iter()
        .flat_map(|&(name, file, entries)| entries.iter().map(move |&(entry, profile)| (name, file, entry, profile)))
        .collect();
    std::thread::scope(|scope| {
        let jobs: Vec<_> = programs
            .iter()
            .map(|&(name, file, entry, profile)| {
                scope.spawn(move || {
                    let source = fs::read(file).unwrap_or_else(|error| panic!("{file}: {error}"));
                    let code = fxc::compile(&source, name, entry, profile)
                        .unwrap_or_else(|error| panic!("{file}, {entry}: {error}"));
                    let path = out.join(format!("{entry}.cso"));
                    fs::write(&path, code).expect("a compiled shader");
                    format!("({name:?}, {entry:?}, {profile:?}, include_bytes!({path:?})),\n")
                })
            })
            .collect();
        jobs.into_iter().map(|job| job.join().expect("a shader that compiles")).collect()
    })
}

#[cfg(not(windows))]
fn compiled(_out: &Path) -> String {
    String::new()
}

/// The compiler that comes with Windows.
#[cfg(windows)]
mod fxc {
    use std::ffi::{CString, c_char, c_void};
    use std::ptr::{null, null_mut};

    #[repr(C)]
    struct Blob {
        methods: *const BlobMethods,
    }

    #[repr(C)]
    struct BlobMethods {
        query_interface: *const c_void,
        add_ref: *const c_void,
        release: unsafe extern "system" fn(*mut Blob) -> u32,
        pointer: unsafe extern "system" fn(*mut Blob) -> *const u8,
        size: unsafe extern "system" fn(*mut Blob) -> usize,
    }

    #[link(name = "d3dcompiler_47", kind = "raw-dylib")]
    unsafe extern "system" {
        fn D3DCompile(
            source: *const c_void,
            size: usize,
            name: *const c_char,
            defines: *const c_void,
            include: *const c_void,
            entry: *const c_char,
            target: *const c_char,
            flags: u32,
            effect_flags: u32,
            code: *mut *mut Blob,
            errors: *mut *mut Blob,
        ) -> i32;
    }

    const OPTIMIZATION_LEVEL3: u32 = 1 << 15;

    fn taken(blob: *mut Blob) -> Vec<u8> {
        if blob.is_null() {
            return Vec::new();
        }
        // SAFETY: A live blob of the compiler's, copied and then let go of, once.
        unsafe {
            let methods = &*(*blob).methods;
            let bytes = std::slice::from_raw_parts((methods.pointer)(blob), (methods.size)(blob)).to_vec();
            (methods.release)(blob);
            bytes
        }
    }

    pub fn compile(source: &[u8], name: &str, entry: &str, profile: &str) -> Result<Vec<u8>, String> {
        let [name, entry, profile] = [name, entry, profile].map(|text| CString::new(text).expect("no zeros"));
        let (mut code, mut errors) = (null_mut(), null_mut());
        // SAFETY: Valid source, C strings and out-pointers for the length of the call.
        let result = unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                name.as_ptr(),
                null(),
                null(),
                entry.as_ptr(),
                profile.as_ptr(),
                OPTIMIZATION_LEVEL3,
                0,
                &mut code,
                &mut errors,
            )
        };
        let (code, errors) = (taken(code), taken(errors));
        if result < 0 { Err(String::from_utf8_lossy(&errors).into_owned()) } else { Ok(code) }
    }
}
