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
//! Nothing fails outright: a source that can't be read leaves its fields `None`
//! and says why in [`ScanMeta::warnings`]. [`ScanMode::Safe`] (the default) leaves
//! out per-unit identifiers, and [`DetailLevel::Summary`] does only cheap reads.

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
/// Blocks until done. Without a window system, displays report a `scaleFactor`
/// of `1.0`; integrations that have one use [`scan_with_monitors`].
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
