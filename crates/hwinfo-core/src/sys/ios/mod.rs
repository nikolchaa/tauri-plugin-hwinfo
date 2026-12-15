//! iOS backend.
//!
//! Identity and processor facts come from `sysctl`, the GPU from Metal, and
//! the battery and screen from UIKit. Everything the app sandbox hides
//! (drives, link speeds, serial numbers) stays `null` with a warning.

use std::collections::HashMap;

use objc2::runtime::NSObjectProtocol;
use objc2::sel;
use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice};

use super::sysctl;
use super::{CpuNative, DisplayNative, MemoryNative, NetNative, OsNative};
use crate::models::*;
use crate::scan::gpu::blank_gpu;
use crate::scan::{to_mb, Ctx};

mod uikit;

/// The device's model identifier, e.g. `"iPhone16,1"`.
///
/// In the simulator `hw.machine` names the host Mac's architecture, and the
/// simulated device is in the environment instead.
fn model_identifier() -> Option<String> {
    std::env::var("SIMULATOR_MODEL_IDENTIFIER")
        .ok()
        .and_then(crate::scan::clean)
        .or_else(|| sysctl::string("hw.machine"))
}

fn in_simulator() -> bool {
    std::env::var_os("SIMULATOR_MODEL_IDENTIFIER").is_some()
}

pub fn cpu(_ctx: &mut Ctx) -> Vec<CpuNative> {
    let kb = |key: &str| sysctl::integer(key).map(|bytes| (bytes / 1024) as u32);

    vec![CpuNative {
        manufacturer: Some("Apple Inc.".into()),
        model: sysctl::string("machdep.cpu.brand_string"),
        physical_cores: sysctl::integer("hw.physicalcpu").map(|v| v as u32),
        threads: sysctl::integer("hw.logicalcpu").map(|v| v as u32),
        l1d_kb: kb("hw.l1dcachesize"),
        l1i_kb: kb("hw.l1icachesize"),
        l2_kb: kb("hw.l2cachesize"),
        ..Default::default()
    }]
}

pub fn gpus(ctx: &mut Ctx) -> Vec<Gpu> {
    let Some(device) = MTLCreateSystemDefaultDevice() else {
        ctx.warn("gpu: Metal reports no device");
        return Vec::new();
    };

    let mut gpu = blank_gpu("Apple Inc.".into(), device.name().to_string());
    // Every iOS GPU is part of the SoC and shares its memory.
    gpu.kind = GpuKind::Integrated;
    gpu.api.metal = true;
    // The memory Metal advises one app to keep resident: the useful share of
    // unified memory. The selector arrived in iOS 16, so ask first rather
    // than throw on older systems.
    if device.respondsToSelector(sel!(recommendedMaxWorkingSetSize)) {
        gpu.shared_memory_mb =
            Some(to_mb(device.recommendedMaxWorkingSetSize())).filter(|&mb| mb > 0);
    }
    vec![gpu]
}

pub fn memory(_ctx: &mut Ctx) -> MemoryNative {
    // Unified memory in the SoC package: no slots and no modules to list.
    MemoryNative::default()
}

pub fn disks(ctx: &mut Ctx) -> Vec<Disk> {
    ctx.warn("disks: physical drives are not visible to iOS apps");
    Vec::new()
}

pub fn network(ctx: &mut Ctx) -> HashMap<String, NetNative> {
    ctx.warn("network: adapter descriptions and link speeds are not visible to iOS apps");
    HashMap::new()
}

pub fn displays(ctx: &mut Ctx) -> Vec<DisplayNative> {
    match uikit::display() {
        Ok(display) => vec![display],
        Err(e) => {
            ctx.warn(format!("display: refresh rate unavailable: {e}"));
            Vec::new()
        }
    }
}

#[cfg(feature = "battery")]
pub fn batteries(ctx: &mut Ctx) -> Vec<Battery> {
    match uikit::battery() {
        Ok(batteries) => batteries,
        Err(e) => {
            ctx.warn(format!("battery: {e}"));
            Vec::new()
        }
    }
}

pub fn board(_ctx: &mut Ctx) -> Board {
    let identifier = model_identifier();
    // The identifier names the form factor: "iPhone16,1", "iPad14,5".
    let kind = identifier.as_deref().and_then(|id| {
        if id.starts_with("iPad") {
            Some("Tablet".to_string())
        } else if id.starts_with("iPhone") || id.starts_with("iPod") {
            Some("Hand Held".to_string())
        } else {
            None
        }
    });

    Board {
        manufacturer: Some("Apple Inc.".into()),
        // The internal board name, e.g. "D83AP". Meaningless in the simulator,
        // where it describes the host Mac.
        product: (!in_simulator())
            .then(|| sysctl::string("hw.model"))
            .flatten(),
        version: None,
        serial: None,
        asset_tag: None,
        bios: Bios {
            vendor: Some("Apple Inc.".into()),
            version: None,
            release_date: None,
            mode: None,
            secure_boot_enabled: None,
            smbios_version: None,
        },
        chassis: Chassis {
            manufacturer: Some("Apple Inc.".into()),
            kind,
            version: None,
            serial: None,
        },
        system: SystemIdentity {
            manufacturer: Some("Apple Inc.".into()),
            product: identifier,
            version: None,
            family: None,
            sku: None,
            uuid: None,
            serial: None,
        },
    }
}

pub fn os(_ctx: &mut Ctx) -> OsNative {
    OsNative {
        // e.g. "22B83".
        build: sysctl::string("kern.osversion"),
        edition: None,
        codename: None,
        virtualization: in_simulator().then(|| "simulator".to_string()),
        machine_id: None,
        user: None,
    }
}

pub fn hip(_ctx: &mut Ctx) -> crate::scan::compute::Hip {
    crate::scan::compute::Hip::default()
}
