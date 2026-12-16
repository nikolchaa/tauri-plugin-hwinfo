//! The OpenGL version each adapter's driver offers.
//!
//! Every library is loaded at run time, so nothing links against OpenGL and a
//! machine without a driver simply answers nothing. Linux asks each GPU
//! separately through EGL's device platform, macOS each renderer through CGL;
//! Windows can only create a context on the adapter the desktop runs on.

use super::Ctx;
use crate::models::*;

/// One context's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Context {
    /// `GL_VERSION` as the driver spells it.
    pub version: String,
    /// `GL_RENDERER`, which names the adapter.
    pub renderer: String,
    /// PCI address of the adapter, where the platform says.
    pub pci_bus: Option<String>,
}

pub fn apply(ctx: &mut Ctx, gpus: &mut [Gpu]) {
    if !ctx.wants(DetailLevel::Capabilities) || gpus.is_empty() {
        return;
    }
    let contexts = probe();
    if contexts.is_empty() {
        ctx.warn("opengl: no driver would create an OpenGL context");
        return;
    }

    for context in &contexts {
        let Some(version) = short_version(&context.version) else {
            continue;
        };
        if let Some(gpu) = owner(gpus, context) {
            gpu.api.opengl_version.get_or_insert(version);
        }
    }

    // One adapter and one hardware answer belong together whatever the names.
    let hardware: Vec<&Context> = contexts.iter().filter(|c| !is_software(c)).collect();
    let mut real = gpus.iter_mut().filter(|g| g.kind != GpuKind::Cpu);
    if let (Some(gpu), None, [context]) = (real.next(), real.next(), hardware.as_slice()) {
        if gpu.api.opengl_version.is_none() {
            gpu.api.opengl_version = short_version(&context.version);
        }
    }
}

fn owner<'a>(gpus: &'a mut [Gpu], context: &Context) -> Option<&'a mut Gpu> {
    if let Some(bus) = &context.pci_bus {
        if let Some(i) = gpus.iter().position(|g| {
            g.pci_bus
                .as_deref()
                .is_some_and(|b| b.eq_ignore_ascii_case(bus))
        }) {
            return gpus.get_mut(i);
        }
    }
    let renderer = normalise(&context.renderer);
    let i = gpus.iter().position(|g| {
        let model = normalise(&g.model);
        !model.is_empty() && (renderer.contains(&model) || model.contains(&renderer))
    })?;
    gpus.get_mut(i)
}

fn is_software(context: &Context) -> bool {
    let renderer = context.renderer.to_ascii_lowercase();
    [
        "llvmpipe",
        "softpipe",
        "software",
        "swiftshader",
        "gdi generic",
    ]
    .iter()
    .any(|name| renderer.contains(name))
}

/// Lowercase, trademarks and parenthesised driver detail dropped:
/// `"AMD Radeon RX 6950 XT (radeonsi, navi21, ...)"` → `"amd radeon rx 6950 xt"`.
fn normalise(name: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for c in name.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let out = out
        .to_ascii_lowercase()
        .replace(['®', '™'], "")
        .replace("opengl engine", "")
        .replace("/pcie/sse2", "");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `"4.6 (Compatibility Profile) Mesa 26.2.8"`, `"4.6.0 Compatibility Profile
/// Context 24.10"` and `"4.1 Metal - 89.3"` all become `"4.6"` or `"4.1"`.
fn short_version(raw: &str) -> Option<String> {
    let token = raw.split_whitespace().next()?;
    let mut parts = token.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    Some(format!("{major}.{minor}"))
}

#[cfg_attr(any(not(feature = "opengl"), target_os = "ios"), allow(dead_code))]
const GL_RENDERER: u32 = 0x1F01;
#[cfg_attr(any(not(feature = "opengl"), target_os = "ios"), allow(dead_code))]
const GL_VERSION: u32 = 0x1F02;

#[cfg_attr(any(not(feature = "opengl"), target_os = "ios"), allow(dead_code))]
type GetString = unsafe extern "system" fn(u32) -> *const std::ffi::c_char;

#[cfg_attr(any(not(feature = "opengl"), target_os = "ios"), allow(dead_code))]
/// Version and renderer of whatever context is current.
///
/// # Safety
/// A context must be current on this thread and `get` must be its
/// `glGetString`.
unsafe fn read_current(get: GetString, pci_bus: Option<String>) -> Option<Context> {
    let text = |name: u32| {
        let ptr = unsafe { get(name) };
        (!ptr.is_null()).then(|| {
            unsafe { std::ffi::CStr::from_ptr(ptr) }
                .to_string_lossy()
                .trim()
                .to_string()
        })
    };
    Some(Context {
        version: text(GL_VERSION)?,
        renderer: text(GL_RENDERER).unwrap_or_default(),
        pci_bus,
    })
}

#[cfg(not(feature = "opengl"))]
fn probe() -> Vec<Context> {
    Vec::new()
}

#[cfg(all(feature = "opengl", any(target_os = "linux", target_os = "android")))]
fn probe() -> Vec<Context> {
    egl::probe()
}

#[cfg(all(feature = "opengl", target_os = "macos"))]
fn probe() -> Vec<Context> {
    cgl::probe()
}

#[cfg(all(feature = "opengl", windows))]
fn probe() -> Vec<Context> {
    wgl::probe().into_iter().collect()
}

#[cfg(all(
    feature = "opengl",
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        windows
    ))
))]
fn probe() -> Vec<Context> {
    Vec::new()
}

#[cfg(all(feature = "opengl", any(target_os = "linux", target_os = "android")))]
mod egl {
    use std::ffi::{c_char, c_void, CStr};
    use std::ptr::null_mut;

    use libloading::Library;

    use super::{read_current, Context, GetString};

    type Display = *mut c_void;
    type GetPlatformDisplay = unsafe extern "C" fn(u32, *mut c_void, *const isize) -> Display;
    type Initialize = unsafe extern "C" fn(Display, *mut i32, *mut i32) -> u32;
    type BindApi = unsafe extern "C" fn(u32) -> u32;
    type CreateContext =
        unsafe extern "C" fn(Display, *mut c_void, *mut c_void, *const i32) -> *mut c_void;
    type DestroyContext = unsafe extern "C" fn(Display, *mut c_void) -> u32;
    type MakeCurrent = unsafe extern "C" fn(Display, *mut c_void, *mut c_void, *mut c_void) -> u32;
    type Terminate = unsafe extern "C" fn(Display) -> u32;
    type GetProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type QueryDevices = unsafe extern "C" fn(i32, *mut *mut c_void, *mut i32) -> u32;
    type QueryDeviceString = unsafe extern "C" fn(*mut c_void, i32) -> *const c_char;

    const PLATFORM_DEVICE: u32 = 0x313F;
    const PLATFORM_SURFACELESS: u32 = 0x31DD;
    const OPENGL_API: u32 = 0x30A2;
    const NONE: i32 = 0x3038;
    const DRM_DEVICE_FILE: i32 = 0x3233;

    struct Egl {
        get_display: GetPlatformDisplay,
        initialize: Initialize,
        bind_api: BindApi,
        create_context: CreateContext,
        destroy_context: DestroyContext,
        make_current: MakeCurrent,
        terminate: Terminate,
        get_string: GetString,
    }

    pub fn probe() -> Vec<Context> {
        let Some(library) = ["libEGL.so.1", "libEGL.so"]
            .iter()
            .find_map(|&name| unsafe { Library::new(name) }.ok())
        else {
            return Vec::new();
        };
        unsafe { with_library(&library) }.unwrap_or_default()
    }

    unsafe fn with_library(library: &Library) -> Option<Vec<Context>> {
        let get_proc = *unsafe { library.get::<GetProcAddress>(b"eglGetProcAddress\0") }.ok()?;
        let proc = |name: &CStr| {
            let ptr = unsafe { get_proc(name.as_ptr()) };
            (!ptr.is_null()).then_some(ptr)
        };
        let symbol = |name: &[u8]| -> Option<*mut c_void> {
            unsafe { library.get::<*mut c_void>(name) }.ok().map(|s| *s)
        };

        let get_string = proc(c"glGetString").or_else(|| {
            ["libOpenGL.so.0", "libGL.so.1"].iter().find_map(|&name| {
                let gl = unsafe { Library::new(name) }.ok()?;
                let ptr = unsafe { gl.get::<*mut c_void>(b"glGetString\0") }
                    .ok()
                    .map(|s| *s);
                // Kept loaded: the pointer must outlive this call.
                std::mem::forget(gl);
                ptr
            })
        })?;

        let egl = unsafe {
            Egl {
                get_display: std::mem::transmute::<*mut c_void, GetPlatformDisplay>(symbol(
                    b"eglGetPlatformDisplay\0",
                )?),
                initialize: std::mem::transmute::<*mut c_void, Initialize>(symbol(
                    b"eglInitialize\0",
                )?),
                bind_api: std::mem::transmute::<*mut c_void, BindApi>(symbol(b"eglBindAPI\0")?),
                create_context: std::mem::transmute::<*mut c_void, CreateContext>(symbol(
                    b"eglCreateContext\0",
                )?),
                destroy_context: std::mem::transmute::<*mut c_void, DestroyContext>(symbol(
                    b"eglDestroyContext\0",
                )?),
                make_current: std::mem::transmute::<*mut c_void, MakeCurrent>(symbol(
                    b"eglMakeCurrent\0",
                )?),
                terminate: std::mem::transmute::<*mut c_void, Terminate>(symbol(
                    b"eglTerminate\0",
                )?),
                get_string: std::mem::transmute::<*mut c_void, GetString>(get_string),
            }
        };

        // One display per GPU where the driver enumerates devices; otherwise
        // the single surfaceless display, which picks the default GPU.
        let mut out = Vec::new();
        let devices = proc(c"eglQueryDevicesEXT")
            .zip(proc(c"eglQueryDeviceStringEXT"))
            .map(|(query, string)| unsafe {
                let query = std::mem::transmute::<*mut c_void, QueryDevices>(query);
                let string = std::mem::transmute::<*mut c_void, QueryDeviceString>(string);
                let mut devices = [null_mut::<c_void>(); 16];
                let mut count = 0;
                if query(devices.len() as i32, devices.as_mut_ptr(), &mut count) == 0 {
                    return Vec::new();
                }
                devices[..count.clamp(0, 16) as usize]
                    .iter()
                    .map(|&device| {
                        let file = string(device, DRM_DEVICE_FILE);
                        let bus = (!file.is_null())
                            .then(|| CStr::from_ptr(file).to_string_lossy().into_owned())
                            .and_then(|path| pci_bus(&path));
                        (device, bus)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        for (device, bus) in &devices {
            let display = unsafe { (egl.get_display)(PLATFORM_DEVICE, *device, std::ptr::null()) };
            if let Some(context) = unsafe { query(&egl, display, bus.clone()) } {
                if !out.iter().any(|c: &Context| c == &context) {
                    out.push(context);
                }
            }
        }
        if out.is_empty() {
            let display =
                unsafe { (egl.get_display)(PLATFORM_SURFACELESS, null_mut(), std::ptr::null()) };
            out.extend(unsafe { query(&egl, display, None) });
        }
        Some(out)
    }

    unsafe fn query(egl: &Egl, display: Display, bus: Option<String>) -> Option<Context> {
        if display.is_null() {
            return None;
        }
        unsafe {
            if (egl.initialize)(display, null_mut(), null_mut()) == 0 {
                return None;
            }
            let mut answer = None;
            if (egl.bind_api)(OPENGL_API) != 0 {
                let attributes = [NONE];
                let context =
                    (egl.create_context)(display, null_mut(), null_mut(), attributes.as_ptr());
                if !context.is_null() {
                    if (egl.make_current)(display, null_mut(), null_mut(), context) != 0 {
                        answer = read_current(egl.get_string, bus);
                        (egl.make_current)(display, null_mut(), null_mut(), null_mut());
                    }
                    (egl.destroy_context)(display, context);
                }
            }
            (egl.terminate)(display);
            answer
        }
    }

    /// `/dev/dri/card1` → the PCI address sysfs links it to.
    fn pci_bus(device_file: &str) -> Option<String> {
        let name = std::path::Path::new(device_file).file_name()?;
        let target = std::fs::canonicalize(
            std::path::Path::new("/sys/class/drm")
                .join(name)
                .join("device"),
        )
        .ok()?;
        let slot = target.file_name()?.to_string_lossy().into_owned();
        slot.contains(':').then_some(slot)
    }
}

#[cfg(all(feature = "opengl", target_os = "macos"))]
mod cgl {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    use libloading::Library;

    use super::{read_current, Context, GetString};

    type QueryRendererInfo = unsafe extern "C" fn(u32, *mut *mut c_void, *mut i32) -> i32;
    type DescribeRenderer = unsafe extern "C" fn(*mut c_void, i32, i32, *mut i32) -> i32;
    type DestroyRendererInfo = unsafe extern "C" fn(*mut c_void) -> i32;
    type ChoosePixelFormat = unsafe extern "C" fn(*const i32, *mut *mut c_void, *mut i32) -> i32;
    type DestroyPixelFormat = unsafe extern "C" fn(*mut c_void) -> i32;
    type CreateContext = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i32;
    type DestroyContext = unsafe extern "C" fn(*mut c_void) -> i32;
    type SetCurrentContext = unsafe extern "C" fn(*mut c_void) -> i32;

    const RENDERER_ID: i32 = 70;
    const ALLOW_OFFLINE_RENDERERS: i32 = 96;
    const OPENGL_PROFILE: i32 = 99;
    const CORE_PROFILE: i32 = 0x3200;
    const ALL_DISPLAYS: u32 = u32::MAX;

    pub fn probe() -> Vec<Context> {
        let Ok(library) =
            (unsafe { Library::new("/System/Library/Frameworks/OpenGL.framework/OpenGL") })
        else {
            return Vec::new();
        };
        unsafe { with_library(&library) }.unwrap_or_default()
    }

    unsafe fn with_library(library: &Library) -> Option<Vec<Context>> {
        unsafe {
            let query = *library
                .get::<QueryRendererInfo>(b"CGLQueryRendererInfo\0")
                .ok()?;
            let describe = *library
                .get::<DescribeRenderer>(b"CGLDescribeRenderer\0")
                .ok()?;
            let destroy_info = *library
                .get::<DestroyRendererInfo>(b"CGLDestroyRendererInfo\0")
                .ok()?;
            let choose = *library
                .get::<ChoosePixelFormat>(b"CGLChoosePixelFormat\0")
                .ok()?;
            let destroy_format = *library
                .get::<DestroyPixelFormat>(b"CGLDestroyPixelFormat\0")
                .ok()?;
            let create = *library.get::<CreateContext>(b"CGLCreateContext\0").ok()?;
            let destroy = *library.get::<DestroyContext>(b"CGLDestroyContext\0").ok()?;
            let set_current = *library
                .get::<SetCurrentContext>(b"CGLSetCurrentContext\0")
                .ok()?;
            let get_string = *library.get::<GetString>(b"glGetString\0").ok()?;

            let mut renderers: Vec<Option<i32>> = Vec::new();
            let mut info = null_mut();
            let mut count = 0;
            if query(ALL_DISPLAYS, &mut info, &mut count) == 0 && !info.is_null() {
                for i in 0..count {
                    let mut id = 0;
                    if describe(info, i, RENDERER_ID, &mut id) == 0
                        && !renderers.contains(&Some(id))
                    {
                        renderers.push(Some(id));
                    }
                }
                destroy_info(info);
            }
            if renderers.is_empty() {
                renderers.push(None);
            }

            let mut out = Vec::new();
            for renderer in renderers {
                let mut attributes = vec![OPENGL_PROFILE, CORE_PROFILE, ALLOW_OFFLINE_RENDERERS];
                if let Some(id) = renderer {
                    attributes.extend([RENDERER_ID, id]);
                }
                attributes.push(0);

                let mut format = null_mut();
                let mut formats = 0;
                if choose(attributes.as_ptr(), &mut format, &mut formats) != 0 || format.is_null() {
                    continue;
                }
                let mut context = null_mut();
                if create(format, null_mut(), &mut context) == 0 && !context.is_null() {
                    if set_current(context) == 0 {
                        if let Some(answer) = read_current(get_string, None) {
                            if !out.contains(&answer) {
                                out.push(answer);
                            }
                        }
                        set_current(null_mut());
                    }
                    destroy(context);
                }
                destroy_format(format);
            }
            Some(out)
        }
    }
}

#[cfg(all(feature = "opengl", windows))]
mod wgl {
    use std::ffi::c_void;

    use libloading::Library;
    use windows::core::w;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
    use windows::Win32::Graphics::OpenGL::{
        ChoosePixelFormat, SetPixelFormat, PFD_DRAW_TO_WINDOW, PFD_MAIN_PLANE, PFD_SUPPORT_OPENGL,
        PFD_TYPE_RGBA, PIXELFORMATDESCRIPTOR,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
    };

    use super::{read_current, Context, GetString};

    type CreateContext = unsafe extern "system" fn(*mut c_void) -> *mut c_void;
    type MakeCurrent = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
    type DeleteContext = unsafe extern "system" fn(*mut c_void) -> i32;

    /// A context on a hidden window: WGL has no other way in.
    pub fn probe() -> Option<Context> {
        let library = unsafe { Library::new("opengl32.dll") }.ok()?;
        unsafe {
            let create = *library.get::<CreateContext>(b"wglCreateContext\0").ok()?;
            let make_current = *library.get::<MakeCurrent>(b"wglMakeCurrent\0").ok()?;
            let delete = *library.get::<DeleteContext>(b"wglDeleteContext\0").ok()?;
            let get_string = *library.get::<GetString>(b"glGetString\0").ok()?;

            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .ok()?;
            let answer = with_window(window, create, make_current, delete, get_string);
            let _ = DestroyWindow(window);
            answer
        }
    }

    unsafe fn with_window(
        window: HWND,
        create: CreateContext,
        make_current: MakeCurrent,
        delete: DeleteContext,
        get_string: GetString,
    ) -> Option<Context> {
        unsafe {
            let dc = GetDC(Some(window));
            if dc.is_invalid() {
                return None;
            }
            let descriptor = PIXELFORMATDESCRIPTOR {
                nSize: std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16,
                nVersion: 1,
                dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL,
                iPixelType: PFD_TYPE_RGBA,
                cColorBits: 32,
                iLayerType: PFD_MAIN_PLANE.0 as u8,
                ..Default::default()
            };
            let mut answer = None;
            let format = ChoosePixelFormat(dc, &descriptor);
            if format != 0 && SetPixelFormat(dc, format, &descriptor).is_ok() {
                let context = create(dc.0);
                if !context.is_null() {
                    if make_current(dc.0, context) != 0 {
                        answer = read_current(get_string, None);
                        make_current(std::ptr::null_mut(), std::ptr::null_mut());
                    }
                    delete(context);
                }
            }
            ReleaseDC(Some(window), dc);
            answer
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_shorten_to_major_and_minor() {
        assert_eq!(
            short_version("4.6 (Compatibility Profile) Mesa 26.2.8").as_deref(),
            Some("4.6")
        );
        assert_eq!(
            short_version("4.6.0 Compatibility Profile Context 24.10.1").as_deref(),
            Some("4.6")
        );
        assert_eq!(short_version("4.1 Metal - 89.3").as_deref(), Some("4.1"));
        assert_eq!(short_version("OpenGL ES 3.2"), None);
    }

    #[test]
    fn renderers_match_models() {
        assert_eq!(
            normalise("AMD Radeon RX 6950 XT (radeonsi, navi21, LLVM 19.1.0, DRM 3.61)"),
            "amd radeon rx 6950 xt"
        );
        assert_eq!(
            normalise("Intel(R) Iris(TM) Plus Graphics OpenGL Engine"),
            "intel iris plus graphics"
        );
        assert_eq!(
            normalise("NVIDIA GeForce RTX 4060/PCIe/SSE2"),
            "nvidia geforce rtx 4060"
        );
    }
}
