//! Fast, cross-platform hardware and system inspection.
//!
//! The detection engine behind
//! [`tauri-plugin-hwinfo`](https://crates.io/crates/tauri-plugin-hwinfo),
//! usable from any Rust program: CLI tools, services, build scripts.
//!
//! ```no_run
//! use hwinfo_core::{DetailLevel, ScanOptions, Section};
//!
//! let info = hwinfo_core::scan_blocking(
//!     ScanOptions::new()
//!         .detail(DetailLevel::Summary)
//!         .sections([Section::Cpu, Section::Gpu, Section::Memory]),
//! );
//! for cpu in info.cpu.unwrap_or_default() {
//!     println!("{} ({} threads)", cpu.model, cpu.threads);
//! }
//! ```
//!
//! Every probe is infallible from the caller's side: a source that cannot be
//! read leaves its fields `None` and says why in [`ScanMeta::warnings`], so a
//! partial answer always beats none.
//!
//! Scans default to [`ScanMode::Safe`], which reports hardware capabilities
//! but no per-unit identifiers (serial numbers, MAC addresses, UUIDs,
//! hostname). [`ScanMode::Unsafe`] includes them.
//!
//! [`DetailLevel`] sets how much effort a scan may spend. `Summary` reads only
//! what is cheap: no process spawns, no firmware calls, nothing that wakes a
//! sleeping GPU.

// This crate's public types *are* its contract, so an undocumented public item
// is a documentation bug rather than a style nit.
#![warn(missing_docs)]

mod models;
mod scan;
mod sys;

pub use models::*;
pub use scan::MonitorHint;

use scan::Ctx;

/// Scan the sections named in `options`, or all of them when none are named.
///
/// Blocks the calling thread for the duration of the scan, which at
/// [`DetailLevel::Full`] includes a CPU load sampling interval.
///
/// With no window system connection, the display section comes from the
/// platform alone: `scaleFactor` reads `1.0`, and on Linux `positionX` /
/// `positionY` read `0` and `isPrimary` reads `false`. Integrations that have
/// a window system pass its monitors to [`scan_with_monitors`] instead.
pub fn scan_blocking(options: ScanOptions) -> SystemInfo {
    scan_with_monitors(options, Vec::new())
}

/// [`scan_blocking`], with the host window system's monitor list merged into
/// the display section.
pub fn scan_with_monitors(options: ScanOptions, monitors: Vec<MonitorHint>) -> SystemInfo {
    let sections = options
        .sections
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| Section::ALL.to_vec());
    scan::run(
        Ctx::new(options.mode, options.detail).with_monitors(monitors),
        &sections,
    )
}
