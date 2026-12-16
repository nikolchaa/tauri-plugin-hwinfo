//! `hipDeviceProp_t` has changed layout between releases, so it is never read
//! at fixed offsets: the call writes into a buffer far larger than any version
//! of the struct, and the target is found as the one `gfx…` string in it.

use std::ffi::c_void;
use std::path::Path;
use std::sync::OnceLock;

use windows::core::{s, PCWSTR};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::scan::compute::HipDevice;

pub struct Runtime {
    pub version: Option<String>,
    pub devices: Vec<HipDevice>,
}

type GetVersion = unsafe extern "C" fn(*mut i32) -> i32;
type GetCount = unsafe extern "C" fn(*mut i32) -> i32;
type GetPciBusId = unsafe extern "C" fn(*mut u8, i32, i32) -> i32;
type GetProperties = unsafe extern "C" fn(*mut c_void, i32) -> i32;

const PROPERTIES_BUFFER: usize = 64 * 1024;

/// Asked once per process: initialising the runtime is not cheap, and the
/// library stays loaded because HIP does not survive being unloaded.
pub fn runtime(root: Option<&Path>) -> Option<&'static Runtime> {
    static RUNTIME: OnceLock<Option<Runtime>> = OnceLock::new();
    RUNTIME.get_or_init(|| load(root)).as_ref()
}

fn load(root: Option<&Path>) -> Option<Runtime> {
    let system = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32"));
    let mut candidates: Vec<(u32, std::path::PathBuf)> = root
        .map(|r| r.join("bin"))
        .into_iter()
        .chain(system)
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let major = major_of(&name)?;
            Some((major, entry.path()))
        })
        .collect();
    // Newest runtime first; the SDK's copy before the driver's.
    candidates.sort_by_key(|c| std::cmp::Reverse(c.0));

    let module = candidates.into_iter().find_map(|(_, path)| {
        let wide: Vec<u16> = path
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.ok()
    })?;

    unsafe {
        let symbol = |name| GetProcAddress(module, name);
        let get_version: GetVersion = std::mem::transmute(symbol(s!("hipRuntimeGetVersion"))?);
        let get_count: GetCount = std::mem::transmute(symbol(s!("hipGetDeviceCount"))?);
        let get_bus: Option<GetPciBusId> =
            symbol(s!("hipDeviceGetPCIBusId")).map(|f| std::mem::transmute(f));
        let get_properties: Option<GetProperties> = symbol(s!("hipGetDevicePropertiesR0600"))
            .or_else(|| symbol(s!("hipGetDeviceProperties")))
            .map(|f| std::mem::transmute(f));

        let mut raw = 0;
        let version = (get_version(&mut raw) == 0 && raw > 0).then(|| version_string(raw));

        let mut count = 0;
        if get_count(&mut count) != 0 {
            count = 0;
        }
        let devices = (0..count.clamp(0, 64))
            .map(|index| {
                let pci_bus = get_bus.and_then(|f| {
                    let mut text = [0u8; 64];
                    (f(text.as_mut_ptr(), text.len() as i32, index) == 0)
                        .then(|| c_text(&text))
                        .flatten()
                        .map(|bus| bus.to_ascii_lowercase())
                });
                let mut properties = vec![0u8; PROPERTIES_BUFFER];
                let filled =
                    get_properties.is_some_and(|f| f(properties.as_mut_ptr().cast(), index) == 0);
                HipDevice {
                    pci_bus,
                    gfx_architecture: filled.then(|| gfx_target(&properties)).flatten(),
                    // The marketing name leads the struct in every version.
                    name: filled.then(|| c_text(&properties[..256])).flatten(),
                }
            })
            .collect();

        Some(Runtime { version, devices })
    }
}

/// `amdhip64_10.dll` → 10; the unsuffixed `amdhip64.dll` sorts last.
fn major_of(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("amdhip64")?.strip_suffix(".dll")?;
    match rest.strip_prefix('_') {
        Some(major) => major.parse().ok(),
        None => rest.is_empty().then_some(0),
    }
}

/// `HIP_VERSION` packs `major * 10_000_000 + minor * 100_000 + patch`.
fn version_string(raw: i32) -> String {
    let major = raw / 10_000_000;
    let minor = (raw / 100_000) % 100;
    let patch = raw % 100_000;
    format!("{major}.{minor}.{patch}")
}

fn c_text(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|&b| b == 0)?;
    crate::scan::clean(String::from_utf8_lossy(&bytes[..end]))
}

fn gfx_target(properties: &[u8]) -> Option<String> {
    properties.windows(3).enumerate().find_map(|(at, window)| {
        if window != b"gfx" || (at > 0 && properties[at - 1] != 0) {
            return None;
        }
        let name: String = properties[at..]
            .iter()
            .take_while(|&&b| b.is_ascii_alphanumeric())
            .map(|&b| b as char)
            .collect();
        (name.len() > 3 && name[3..].bytes().all(|b| b.is_ascii_hexdigit())).then_some(name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_names_give_their_major() {
        assert_eq!(major_of("amdhip64_10.dll"), Some(10));
        assert_eq!(major_of("amdhip64_6.dll"), Some(6));
        assert_eq!(major_of("amdhip64.dll"), Some(0));
        assert_eq!(major_of("amdhip64_6.pdb"), None);
    }

    #[test]
    fn hip_versions_unpack() {
        assert_eq!(version_string(60_241_134), "6.2.41134");
        assert_eq!(version_string(70_253_211), "7.2.53211");
    }

    #[test]
    fn gfx_target_is_found_anywhere_in_the_struct() {
        let mut buffer = vec![0u8; 2048];
        buffer[..22].copy_from_slice(b"AMD Radeon RX 6950 XT\0");
        buffer[1100..1122].copy_from_slice(b"gfx90a:sramecc+:xnack-");
        assert_eq!(gfx_target(&buffer).as_deref(), Some("gfx90a"));
        buffer[1100..1122].fill(0);
        buffer[1300..1307].copy_from_slice(b"gfx1030");
        assert_eq!(gfx_target(&buffer).as_deref(), Some("gfx1030"));
        assert_eq!(gfx_target(&[0u8; 64]), None);
    }
}
