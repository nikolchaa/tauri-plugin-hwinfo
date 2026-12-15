//! Android backend.
//!
//! Device identity comes from system properties, the same values
//! `android.os.Build` reads, through the NDK's C API. Battery and display
//! state only exist behind framework services, which are reached over JNI with
//! the context the Tauri runtime registers. Everything an app sandbox hides
//! (physical drives, link speeds, serial numbers) stays `null` with a warning.

use std::collections::HashMap;

use super::util::{read_trimmed, read_u64};
use super::{CpuNative, DisplayNative, MemoryNative, NetNative, OsNative};
use crate::models::*;
use crate::scan::Ctx;

mod java;
mod props;

pub fn cpu(_ctx: &mut Ctx) -> Vec<CpuNative> {
    // `ro.soc.*` exists from Android 12 (`Build.SOC_MANUFACTURER` /
    // `Build.SOC_MODEL`). Older kernels named the SoC on the `Hardware` line
    // of `/proc/cpuinfo` instead; newer ones dropped that line.
    let (manufacturer, model) = match (
        props::get("ro.soc.manufacturer"),
        props::get("ro.soc.model"),
    ) {
        (manufacturer, Some(model)) => (manufacturer, Some(model)),
        (manufacturer, None) => (manufacturer, cpuinfo_hardware()),
    };

    vec![CpuNative {
        manufacturer,
        model,
        max_frequency: max_cpufreq_mhz(),
        ..Default::default()
    }]
}

fn cpuinfo_hardware() -> Option<String> {
    let cpuinfo = read_trimmed("/proc/cpuinfo")?;
    cpuinfo.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "Hardware")
            .then(|| crate::scan::clean(value))
            .flatten()
    })
}

/// The fastest cluster's ceiling. Phones mix core types, and every core
/// publishes its own `cpuinfo_max_freq` (in kHz).
fn max_cpufreq_mhz() -> Option<u32> {
    let entries = std::fs::read_dir("/sys/devices/system/cpu").ok()?;
    entries
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.strip_prefix("cpu")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .filter_map(|e| read_u64(e.path().join("cpufreq/cpuinfo_max_freq")))
        .max()
        .and_then(|khz| u32::try_from(khz / 1000).ok())
}

pub fn gpus(_ctx: &mut Ctx) -> Vec<Gpu> {
    // Phone GPUs are not PCI devices and apps cannot see their kernel nodes.
    // Vulkan, which the scan probes at every detail level on Android, is the
    // source; with the `vulkan` feature off the section is empty and says so.
    Vec::new()
}

pub fn memory(_ctx: &mut Ctx) -> MemoryNative {
    // Phone memory is soldered LPDDR with no slots or module inventory, so an
    // empty module list is the true answer rather than a failed probe.
    MemoryNative::default()
}

pub fn disks(ctx: &mut Ctx) -> Vec<Disk> {
    ctx.warn("disks: physical drives are not visible to Android apps");
    Vec::new()
}

pub fn network(ctx: &mut Ctx) -> HashMap<String, NetNative> {
    ctx.warn("network: adapter descriptions and link speeds are not visible to Android apps");
    HashMap::new()
}

pub fn displays(ctx: &mut Ctx) -> Vec<DisplayNative> {
    match java::display() {
        Ok(display) => display.into_iter().collect(),
        Err(e) => {
            ctx.warn(format!("display: refresh rate unavailable: {e}"));
            Vec::new()
        }
    }
}

#[cfg(feature = "battery")]
pub fn batteries(ctx: &mut Ctx) -> Vec<Battery> {
    match java::battery(props::sdk_int()) {
        Ok(batteries) => batteries,
        Err(e) => {
            ctx.warn(format!("battery: {e}"));
            Vec::new()
        }
    }
}

pub fn board(_ctx: &mut Ctx) -> Board {
    let manufacturer = props::get("ro.product.manufacturer");

    // `ro.build.characteristics` declares a tablet; phones carry no such tag.
    let characteristics = props::get("ro.build.characteristics").unwrap_or_default();
    let chassis_kind = characteristics
        .split(',')
        .any(|c| c.trim() == "tablet")
        .then(|| "Tablet".to_string());

    Board {
        // A phone has no logic-board identity separate from the device; the
        // board name is the OEM's codename for it (`Build.BOARD`).
        manufacturer: manufacturer.clone(),
        product: props::get("ro.product.board"),
        version: None,
        // `Build.getSerial()` needs READ_PRIVILEGED_PHONE_STATE.
        serial: None,
        asset_tag: None,
        bios: Bios {
            vendor: None,
            // `Build.BOOTLOADER`.
            version: props::get("ro.bootloader"),
            release_date: None,
            mode: None,
            secure_boot_enabled: None,
            smbios_version: None,
        },
        chassis: Chassis {
            manufacturer: manufacturer.clone(),
            kind: chassis_kind,
            version: None,
            serial: None,
        },
        system: SystemIdentity {
            manufacturer,
            // `Build.MODEL`, e.g. "Pixel 9 Pro" or "SM-S928B".
            product: props::get("ro.product.model"),
            version: None,
            // `Build.DEVICE`, the codename, e.g. "caiman".
            family: props::get("ro.product.device"),
            sku: None,
            uuid: None,
            serial: None,
        },
    }
}

pub fn os(_ctx: &mut Ctx) -> OsNative {
    // The emulator announces itself through `ro.boot.qemu` (or the older
    // `ro.kernel.qemu`).
    let emulated = ["ro.boot.qemu", "ro.kernel.qemu"]
        .iter()
        .any(|p| props::get(p).as_deref() == Some("1"));

    OsNative {
        // `Build.ID`, e.g. "AP4A.250105.002".
        build: props::get("ro.build.id"),
        edition: None,
        // Release builds say "REL"; previews carry their codename.
        codename: props::get("ro.build.version.codename").filter(|c| c != "REL"),
        virtualization: emulated.then(|| "qemu".to_string()),
        machine_id: None,
        user: None,
    }
}

pub fn hip(_ctx: &mut Ctx) -> crate::scan::compute::Hip {
    crate::scan::compute::Hip::default()
}
