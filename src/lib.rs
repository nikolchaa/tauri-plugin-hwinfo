//! Deep hardware and system inspection for Tauri applications.
//!
//! ```ignore
//! tauri::Builder::default()
//!     .plugin(tauri_plugin_hwinfo::init())
//!     .run(tauri::generate_context!())
//!     .expect("error while running tauri application");
//! ```
//!
//! Scans default to [`ScanMode::Safe`], which reports hardware capabilities but
//! no per-unit identifiers. To allow [`ScanMode::Unsafe`] - serial numbers, MAC
//! addresses, UUIDs, hostname - the host application has to opt in:
//!
//! ```ignore
//! tauri::Builder::default()
//!     .plugin(tauri_plugin_hwinfo::Builder::new().allow_unsafe_scan(true).build())
//!     .run(tauri::generate_context!())
//!     .expect("error while running tauri application");
//! ```

// This crate's public types *are* its contract, so an undocumented public item
// is a documentation bug rather than a style nit.
#![warn(missing_docs)]

use tauri::{
    plugin::{Builder as PluginBuilder, TauriPlugin},
    AppHandle, Manager, Runtime,
};

mod commands;
mod error;

pub use error::{Error, Result};
/// The data contract and the detection engine. Everything detection-related
/// lives in [`hwinfo_core`]; this crate adds the Tauri commands, permissions
/// and the window system's monitor list on top.
pub use hwinfo_core::*;

/// Configures the plugin before it is registered.
#[derive(Debug, Clone, Default)]
pub struct Builder {
    allow_unsafe_scan: bool,
}

impl Builder {
    /// A builder with safe-mode-only defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Permit [`ScanMode::Unsafe`] scans.
    ///
    /// Off by default. While off, any request for unsafe mode fails with
    /// [`Error::UnsafeScanDisabled`] rather than silently downgrading, so a
    /// frontend cannot quietly harvest device identifiers.
    pub fn allow_unsafe_scan(mut self, allow: bool) -> Self {
        self.allow_unsafe_scan = allow;
        self
    }

    /// Produce the plugin for [`tauri::Builder::plugin`].
    pub fn build<R: Runtime>(self) -> TauriPlugin<R> {
        PluginBuilder::new("hwinfo")
            .invoke_handler(tauri::generate_handler![
                commands::get_system_info,
                commands::get_cpu_info,
                commands::get_gpu_info,
                commands::get_memory_info,
                commands::get_storage_info,
                commands::get_network_info,
                commands::get_display_info,
                commands::get_battery_info,
                commands::get_board_info,
                commands::get_os_info,
            ])
            .setup(move |app, _api| {
                app.manage(Hwinfo {
                    app: app.clone(),
                    allow_unsafe_scan: self.allow_unsafe_scan,
                });
                Ok(())
            })
            .build()
    }
}

/// Initialise the plugin with default settings - safe mode only.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new().build()
}

/// Run a scan without a Tauri application: [`hwinfo_core::scan_blocking`].
///
/// Useful for build scripts and tests inside a Tauri project. A program with
/// no Tauri in it should depend on [`hwinfo_core`] directly and skip the
/// Tauri dependency tree.
///
/// Every section is what the plugin returns, except that `display` comes from
/// the platform backend alone: with no window system connection `scaleFactor`
/// reads `1.0`, and on Linux `positionX` / `positionY` read `0` and
/// `isPrimary` reads `false`.
///
/// The [`Builder::allow_unsafe_scan`] gate does not apply here - it exists to
/// stop a *frontend* from requesting identifiers, and Rust callers are already
/// on the trusted side of that boundary.
pub fn scan_blocking(options: ScanOptions) -> SystemInfo {
    hwinfo_core::scan_blocking(options)
}

/// Access to the hwinfo APIs from Rust.
pub struct Hwinfo<R: Runtime> {
    app: AppHandle<R>,
    allow_unsafe_scan: bool,
}

/// Extension trait giving [`tauri::App`], [`tauri::AppHandle`] and
/// [`tauri::Window`] access to the hwinfo APIs.
pub trait HwinfoExt<R: Runtime> {
    /// The managed [`Hwinfo`] instance for this application.
    fn hwinfo(&self) -> &Hwinfo<R>;
}

impl<R: Runtime, T: Manager<R>> HwinfoExt<R> for T {
    fn hwinfo(&self) -> &Hwinfo<R> {
        self.state::<Hwinfo<R>>().inner()
    }
}

impl<R: Runtime> Hwinfo<R> {
    /// Scan the sections named in `options`, or all of them when none are
    /// named.
    pub async fn scan(&self, options: ScanOptions) -> Result<SystemInfo> {
        if options.mode.is_unsafe() && !self.allow_unsafe_scan {
            return Err(Error::UnsafeScanDisabled);
        }

        let wants_display = options
            .sections
            .as_ref()
            .is_none_or(|s| s.is_empty() || s.contains(&Section::Display));

        // Probing hardware means blocking syscalls, COM round-trips and reads
        // from `/sys`; none of that belongs on an async worker.
        let monitors = if wants_display {
            self.monitors()
        } else {
            Vec::new()
        };

        tauri::async_runtime::spawn_blocking(move || {
            hwinfo_core::scan_with_monitors(options, monitors)
        })
        .await
        .map_err(|e| Error::ScanFailed(e.to_string()))
    }

    /// Ask the runtime for the monitor list, which only it can answer.
    ///
    /// Not desktop-only: on Android and iOS the runtime reports the device
    /// screen, and it is the only source of display data there.
    fn monitors(&self) -> Vec<MonitorHint> {
        let primary = self.app.primary_monitor().ok().flatten();
        self.app
            .available_monitors()
            .unwrap_or_default()
            .into_iter()
            .map(|m| {
                let is_primary = primary
                    .as_ref()
                    .is_some_and(|p| p.name() == m.name() && p.position() == m.position());
                let mut hint = MonitorHint::new(m.size().width, m.size().height);
                hint.name = m.name().cloned();
                hint.position_x = m.position().x;
                hint.position_y = m.position().y;
                hint.scale_factor = m.scale_factor();
                hint.is_primary = is_primary;
                hint
            })
            .collect()
    }
}
