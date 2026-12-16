//! GPUs from the I/O Registry, which `system_profiler` reads too, from a
//! process that takes a quarter of a second to start.

use std::ffi::{c_char, c_void, CStr};

use crate::models::*;
use crate::scan::clean;
use crate::scan::gpu::blank_gpu;
use crate::sys::pci_vendor_name;

pub type CFTypeRef = *const c_void;
type IoObject = u32;

const UTF8: u32 = 0x0800_0100;
const SINT64: isize = 4;
const RECURSIVELY: u32 = 1;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    /// Consumes one reference to `matching`.
    fn IOServiceGetMatchingServices(port: u32, matching: *mut c_void, iter: *mut IoObject) -> i32;
    fn IOIteratorNext(iter: IoObject) -> IoObject;
    fn IORegistryEntryFromPath(port: u32, path: *const c_char) -> IoObject;
    fn KextManagerCopyLoadedKextInfo(identifiers: CFTypeRef, keys: CFTypeRef) -> CFTypeRef;
    fn IOObjectRelease(object: IoObject) -> i32;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: CFTypeRef,
        allocator: CFTypeRef,
        options: u32,
    ) -> CFTypeRef;
    fn IORegistryEntrySearchCFProperty(
        entry: IoObject,
        plane: *const c_char,
        key: CFTypeRef,
        allocator: CFTypeRef,
        options: u32,
    ) -> CFTypeRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(alloc: CFTypeRef, text: *const c_char, encoding: u32)
        -> CFTypeRef;
    fn CFRelease(object: CFTypeRef);
    fn CFRetain(object: CFTypeRef) -> CFTypeRef;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFDictionaryGetValue(dictionary: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFArrayCreate(
        alloc: CFTypeRef,
        values: *const CFTypeRef,
        count: isize,
        callbacks: *const c_void,
    ) -> CFTypeRef;
    static kCFTypeArrayCallBacks: [usize; 6];
    fn CFGetTypeID(object: CFTypeRef) -> usize;
    fn CFDataGetTypeID() -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFDataGetLength(data: CFTypeRef) -> isize;
    fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
    fn CFStringGetCString(text: CFTypeRef, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFNumberGetValue(number: CFTypeRef, kind: isize, value: *mut c_void) -> u8;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: CFTypeRef) -> u8;
}

pub struct Cf(CFTypeRef);

impl Cf {
    fn new(object: CFTypeRef) -> Option<Self> {
        (!object.is_null()).then(|| Self(object))
    }

    fn key(name: &CStr) -> Option<Self> {
        Self::new(unsafe { CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), UTF8) })
    }

    pub fn get(&self, name: &CStr) -> Option<Cf> {
        self.value(&Self::key(name)?)
    }

    fn value(&self, key: &Cf) -> Option<Cf> {
        self.lookup(key.0)
    }

    pub fn lookup(&self, key: CFTypeRef) -> Option<Cf> {
        unsafe {
            if CFGetTypeID(self.0) != CFDictionaryGetTypeID() {
                return None;
            }
            let value = CFDictionaryGetValue(self.0, key);
            (!value.is_null()).then(|| Cf(CFRetain(value)))
        }
    }

    pub fn flag(&self) -> Option<bool> {
        unsafe {
            (CFGetTypeID(self.0) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(self.0) != 0)
        }
    }

    pub fn as_ptr(&self) -> CFTypeRef {
        self.0
    }

    /// Takes ownership of a reference the caller was given.
    pub fn owned(object: CFTypeRef) -> Option<Self> {
        Self::new(object)
    }

    fn array(items: &[&Cf]) -> Option<Cf> {
        let raw: Vec<CFTypeRef> = items.iter().map(|c| c.0).collect();
        Self::array_of(&raw)
    }

    pub fn array_of(raw: &[CFTypeRef]) -> Option<Cf> {
        Self::new(unsafe {
            CFArrayCreate(
                std::ptr::null(),
                raw.as_ptr(),
                raw.len() as isize,
                (&raw const kCFTypeArrayCallBacks).cast(),
            )
        })
    }

    pub fn bytes(&self) -> Option<Vec<u8>> {
        unsafe {
            if CFGetTypeID(self.0) != CFDataGetTypeID() {
                return None;
            }
            let len = usize::try_from(CFDataGetLength(self.0)).ok()?;
            let ptr = CFDataGetBytePtr(self.0);
            (!ptr.is_null()).then(|| std::slice::from_raw_parts(ptr, len).to_vec())
        }
    }

    /// A CFString, or the NUL-terminated text Apple's drivers store as data.
    pub fn text(&self) -> Option<String> {
        if unsafe { CFGetTypeID(self.0) } == unsafe { CFStringGetTypeID() } {
            let mut buffer = [0 as c_char; 256];
            let ok = unsafe {
                CFStringGetCString(self.0, buffer.as_mut_ptr(), buffer.len() as isize, UTF8)
            };
            if ok == 0 {
                return None;
            }
            let text = unsafe { CStr::from_ptr(buffer.as_ptr()) };
            return clean(text.to_string_lossy());
        }
        let bytes = self.bytes()?;
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        clean(String::from_utf8_lossy(&bytes[..end]))
    }

    pub fn number(&self) -> Option<u64> {
        if unsafe { CFGetTypeID(self.0) } == unsafe { CFNumberGetTypeID() } {
            let mut value = 0i64;
            let ok = unsafe { CFNumberGetValue(self.0, SINT64, (&raw mut value).cast()) };
            return (ok != 0).then(|| u64::try_from(value).ok()).flatten();
        }
        let bytes = self.bytes()?;
        let mut value = [0u8; 8];
        let len = bytes.len().min(8);
        value[..len].copy_from_slice(&bytes[..len]);
        Some(u64::from_le_bytes(value))
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

pub struct Entry(IoObject);

impl Entry {
    /// `IODeviceTree:/chosen` and the like.
    pub fn at(path: &CStr) -> Option<Self> {
        let entry = unsafe { IORegistryEntryFromPath(0, path.as_ptr()) };
        (entry != 0).then_some(Self(entry))
    }

    pub fn platform() -> Option<Self> {
        matching(c"IOPlatformExpertDevice").into_iter().next()
    }

    pub fn property(&self, name: &CStr) -> Option<Cf> {
        let key = Cf::key(name)?;
        Cf::new(unsafe { IORegistryEntryCreateCFProperty(self.0, key.0, std::ptr::null(), 0) })
    }

    pub fn search(&self, name: &CStr) -> Option<Cf> {
        let key = Cf::key(name)?;
        Cf::new(unsafe {
            IORegistryEntrySearchCFProperty(
                self.0,
                c"IOService".as_ptr(),
                key.0,
                std::ptr::null(),
                RECURSIVELY,
            )
        })
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        unsafe { IOObjectRelease(self.0) };
    }
}

pub fn matching(class: &CStr) -> Vec<Entry> {
    let dictionary = unsafe { IOServiceMatching(class.as_ptr()) };
    if dictionary.is_null() {
        return Vec::new();
    }
    let mut iter: IoObject = 0;
    if unsafe { IOServiceGetMatchingServices(0, dictionary, &mut iter) } != 0 {
        return Vec::new();
    }
    let iter = Entry(iter);
    std::iter::from_fn(|| {
        let next = unsafe { IOIteratorNext(iter.0) };
        (next != 0).then_some(Entry(next))
    })
    .collect()
}

/// `CFBundleVersion` of a loaded kext.
fn kext_version(bundle: &str) -> Option<String> {
    let id = Cf::key(&std::ffi::CString::new(bundle).ok()?)?;
    let key = Cf::key(c"CFBundleVersion")?;
    let ids = Cf::array(&[&id])?;
    let keys = Cf::array(&[&key])?;
    let info = Cf::new(unsafe { KextManagerCopyLoadedKextInfo(ids.0, keys.0) })?;
    info.value(&id)?.value(&key)?.text()
}

fn driver_version(entry: &Entry) -> Option<String> {
    kext_version(&entry.search(c"CFBundleIdentifier")?.text()?)
}

pub fn gpus() -> Vec<Gpu> {
    let pci: Vec<Gpu> = matching(c"IOPCIDevice")
        .iter()
        .filter(|entry| {
            // PCI base class 0x03 is a display controller.
            entry
                .property(c"class-code")
                .and_then(|c| c.number())
                .is_some_and(|code| code >> 16 == 0x03)
        })
        .map(pci_gpu)
        .collect();
    if !pci.is_empty() {
        return pci;
    }

    let mut gpus: Vec<Gpu> = Vec::new();
    for entry in matching(c"IOAccelerator") {
        let Some(model) = entry.property(c"model").and_then(|m| m.text()) else {
            continue;
        };
        if gpus.iter().any(|g| g.model == model) {
            continue;
        }
        let mut gpu = blank_gpu("Apple Inc.".into(), model);
        gpu.kind = GpuKind::Integrated;
        gpu.driver_version = driver_version(&entry);
        gpus.push(gpu);
    }
    gpus
}

fn pci_gpu(entry: &Entry) -> Gpu {
    let id = |name: &CStr| {
        entry
            .property(name)
            .and_then(|v| v.number())
            .map(|v| v as u32 & 0xFFFF)
    };
    let vendor_id = id(c"vendor-id");
    let model = entry
        .property(c"model")
        .or_else(|| entry.search(c"model"))
        .and_then(|m| m.text())
        .unwrap_or_else(|| "Unknown".into());
    let manufacturer = vendor_id
        .and_then(pci_vendor_name)
        .map(str::to_string)
        .unwrap_or_else(|| "Unknown".into());

    let mut gpu = blank_gpu(manufacturer, model);
    gpu.vendor_id = vendor_id;
    gpu.vendor_id_hex = vendor_id.map(|v| format!("0x{v:04X}"));
    gpu.device_id = id(c"device-id");
    gpu.device_id_hex = gpu.device_id.map(|v| format!("0x{v:04X}"));
    gpu.revision = id(c"revision-id");
    gpu.driver_version = driver_version(entry);
    gpu.pci_bus = entry
        .property(c"pcidebug")
        .and_then(|v| v.text())
        .and_then(|raw| pci_address(&raw));

    // Intel's figure is borrowed system memory; any other is a discrete card's.
    let memory = entry
        .search(c"VRAM,totalMB")
        .and_then(|v| v.number())
        .or_else(|| {
            [c"VRAM,totalsize", c"IOFBMemorySize"]
                .into_iter()
                .find_map(|name| entry.search(name).and_then(|v| v.number()))
                .map(|bytes| bytes / 1024 / 1024)
        })
        .filter(|&mb| mb > 0);
    match (vendor_id, memory) {
        (Some(0x8086), shared) => {
            gpu.kind = GpuKind::Integrated;
            gpu.shared_memory_mb = shared;
        }
        (_, Some(dedicated)) => {
            gpu.kind = GpuKind::Discrete;
            gpu.vram_mb = Some(dedicated);
        }
        (_, None) => gpu.kind = GpuKind::Integrated,
    }
    gpu
}

fn pci_address(raw: &str) -> Option<String> {
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && c != ':')
        .unwrap_or(raw.len());
    let head = &raw[..end];
    let mut parts = head.split(':').map(|p| p.parse::<u32>().ok());
    let (bus, device, function) = (parts.next()??, parts.next()??, parts.next()??);
    Some(format!("0000:{bus:02x}:{device:02x}.{function:x}"))
}

#[cfg(test)]
mod tests {
    use super::pci_address;

    #[test]
    fn pci_addresses_match_the_linux_form() {
        assert_eq!(pci_address("1:0:0").as_deref(), Some("0000:01:00.0"));
        assert_eq!(pci_address("3:0:0(4:4)").as_deref(), Some("0000:03:00.0"));
        assert_eq!(pci_address("garbage"), None);
        assert_eq!(pci_address("0:2:0 (0:0)").as_deref(), Some("0000:00:02.0"));
    }
}
