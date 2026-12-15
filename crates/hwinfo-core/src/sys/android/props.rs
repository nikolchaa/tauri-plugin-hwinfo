//! Android system properties: the values `android.os.Build` is made of.
//!
//! `__system_property_get` is a stable NDK C API, so these are read without
//! a JVM or an application context, and work from `scan_blocking` too.

use std::ffi::{c_char, CStr, CString};

use crate::scan::clean;

/// The property `name`, or `None` when it is unset or empty.
pub fn get(name: &str) -> Option<String> {
    let key = CString::new(name).ok()?;
    let mut value = [0 as c_char; libc::PROP_VALUE_MAX as usize];
    // SAFETY: `key` is NUL-terminated and `value` has the PROP_VALUE_MAX bytes
    // the API writes at most, terminator included.
    let len = unsafe { libc::__system_property_get(key.as_ptr(), value.as_mut_ptr()) };
    if len <= 0 {
        return None;
    }
    // SAFETY: on success the API wrote a NUL-terminated string into `value`.
    let text = unsafe { CStr::from_ptr(value.as_ptr()) };
    clean(text.to_string_lossy())
}

/// The API level the device runs, e.g. `35` for Android 15.
#[cfg(feature = "battery")]
pub fn sdk_int() -> Option<u32> {
    get("ro.build.version.sdk")?.parse().ok()
}
