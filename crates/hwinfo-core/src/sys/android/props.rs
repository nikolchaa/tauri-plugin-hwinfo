//! System properties, the values `android.os.Build` reads, via the NDK C API.

use std::ffi::{c_char, CStr, CString};

use crate::scan::clean;

pub fn get(name: &str) -> Option<String> {
    let key = CString::new(name).ok()?;
    let mut value = [0 as c_char; libc::PROP_VALUE_MAX as usize];
    // SAFETY: `value` has room for the PROP_VALUE_MAX bytes the API writes.
    let len = unsafe { libc::__system_property_get(key.as_ptr(), value.as_mut_ptr()) };
    if len <= 0 {
        return None;
    }
    // SAFETY: on success the API wrote a NUL-terminated string into `value`.
    let text = unsafe { CStr::from_ptr(value.as_ptr()) };
    clean(text.to_string_lossy())
}

#[cfg(feature = "battery")]
pub fn sdk_int() -> Option<u32> {
    get("ro.build.version.sdk")?.parse().ok()
}
