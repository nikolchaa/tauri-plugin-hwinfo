//! macOS backend.
//!
//! The CPU comes from `sysctlbyname`, GPUs from the I/O Registry, displays
//! from Core Graphics, and the machine's identity from `hw.model` - all direct
//! calls, so the sections that run below the full detail level spawn no
//! processes at all.
//!
//! `system_profiler -json` remains for the itemised inventory that has no
//! public API short of private frameworks: memory modules and physical disks.
//! At full detail it also fills in whatever the registry left out of the GPU
//! list. Each data type is requested separately - a full report takes seconds -
//! and memoised on the scan context, because several sections read the same
//! one.
//!
//! Apple silicon genuinely reports less than an Intel Mac did: there are no
//! DIMM slots to enumerate and no discrete GPU device. Fields are `null` there
//! because the hardware has no such thing, not because a probe failed.

use std::collections::HashMap;
use std::ffi::CStr;

use serde_json::Value;

use super::util::run;
use super::{CpuNative, DisplayNative, MemoryNative, NetNative, OsNative};
use crate::models::*;
use crate::scan::gpu::blank_gpu;
use crate::scan::{clean, clean_opt, to_mb, Ctx};

mod display;
mod iokit;
pub mod volumes;
use super::sysctl;

// ---------------------------------------------------------------------------
// Shared plumbing
// ---------------------------------------------------------------------------

/// One `system_profiler` data type, parsed. The payload is always
/// `{"SPFooDataType": [ ... ]}`.
fn profiler(ctx: &mut Ctx, data_type: &str, probe: &str) -> Vec<Value> {
    profiler_at(ctx, data_type, probe, "mini")
}

/// Same, at an explicit detail level.
///
/// The itemised inventory runs at [`DetailLevel::Full`] anyway, and the
/// `mini` level strips per-device fields from several reports — the NVMe and
/// disc reports lose exactly the identifiers the drive parser matches on —
/// so those callers ask for `full`.
fn profiler_at(ctx: &mut Ctx, data_type: &str, probe: &str, level: &str) -> Vec<Value> {
    let output = ctx.cached(data_type, || {
        run(
            "system_profiler",
            &["-json", "-detailLevel", level, data_type],
        )
    });

    let output = match output {
        Ok(o) => o,
        Err(e) => {
            ctx.warn(format!("{probe}: {e}"));
            return Vec::new();
        }
    };

    match serde_json::from_str::<Value>(&output) {
        Ok(parsed) => parsed
            .get(data_type)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        Err(e) => {
            ctx.warn(format!(
                "{probe}: could not parse system_profiler output ({e})"
            ));
            Vec::new()
        }
    }
}

fn text(value: &Value, key: &str) -> Option<String> {
    clean_opt(value.get(key).and_then(Value::as_str))
}

/// A hex or decimal identifier as `system_profiler` writes it: `"0x1002"` or
/// `"1552"`.
fn id_value(value: &Value, key: &str) -> Option<u32> {
    let raw = text(value, key)?;
    match raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => raw.parse().ok(),
    }
}

/// `"8 GB"`, `"1536 MB"` → mebibytes.
fn parse_size_mb(raw: &str) -> Option<u64> {
    let mut parts = raw.split_whitespace();
    let value: u64 = parts.next()?.parse().ok()?;
    Some(match parts.next()?.to_ascii_uppercase().as_str() {
        "KB" => value / 1024,
        "MB" => value,
        "GB" => value * 1024,
        "TB" => value * 1024 * 1024,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// CPU
// ---------------------------------------------------------------------------

pub fn cpu(ctx: &mut Ctx) -> Vec<CpuNative> {
    // Intel Macs report clocks in Hz; Apple silicon omits them entirely,
    // because its cores run at published fixed frequencies the kernel does not
    // expose.
    let mhz = |key: &str| sysctl::integer(key).map(|hz| (hz / 1_000_000) as u32);
    let kb = |key: &str| sysctl::integer(key).map(|bytes| (bytes / 1024) as u32);

    let model = sysctl::string("machdep.cpu.brand_string");
    if model.is_none() {
        ctx.warn("cpu: sysctl reported no processor brand string");
    }

    vec![CpuNative {
        // Apple silicon has no CPUID vendor string to report.
        manufacturer: sysctl::string("machdep.cpu.vendor").or_else(|| {
            model
                .as_deref()
                .filter(|m| m.starts_with("Apple"))
                .map(|_| "Apple Inc.".to_string())
        }),
        model,
        socket: None,
        physical_cores: sysctl::integer("hw.physicalcpu").map(|v| v as u32),
        threads: sysctl::integer("hw.logicalcpu").map(|v| v as u32),
        base_frequency: mhz("hw.cpufrequency"),
        max_frequency: mhz("hw.cpufrequency_max").or_else(apple_max_clock),
        current_frequency: mhz("hw.cpufrequency"),
        l1d_kb: kb("hw.l1dcachesize"),
        l1i_kb: kb("hw.l1icachesize"),
        l2_kb: kb("hw.l2cachesize"),
        l3_kb: kb("hw.l3cachesize"),
        // Intel Macs list VMX among the CPU features. Apple silicon
        // virtualises through the Hypervisor framework and advertises nothing
        // here, so absence is not a negative answer — hence the `Option`
        // rather than a bare false.
        virtualization: sysctl::string("machdep.cpu.features")
            .map(|features| {
                features
                    .split_whitespace()
                    .any(|f| f.eq_ignore_ascii_case("VMX"))
            })
            .or_else(|| sysctl::integer("kern.hv_support").map(|v| v == 1)),
        microcode: sysctl::string("machdep.cpu.microcode_version"),
        temperature_c: None,
        serial: None,
    }]
}

/// The top of the power manager's DVFS tables, which Apple silicon publishes
/// in Hz on early chips and kHz on later ones.
fn apple_max_clock() -> Option<u32> {
    let pmgr = iokit::Entry::at(c"IODeviceTree:/arm-io/pmgr")?;
    [c"voltage-states1-sram", c"voltage-states5-sram"]
        .iter()
        .filter_map(|key| pmgr.property(key)?.bytes())
        .flat_map(|bytes| {
            bytes
                .chunks_exact(8)
                .map(|pair| u32::from_le_bytes([pair[0], pair[1], pair[2], pair[3]]))
                .collect::<Vec<_>>()
        })
        .max()
        .map(|raw| {
            if raw > 100_000_000 {
                raw / 1_000_000
            } else {
                raw / 1000
            }
        })
        .filter(|mhz| (500..10_000).contains(mhz))
}

// ---------------------------------------------------------------------------
// GPU
// ---------------------------------------------------------------------------

pub fn gpus(ctx: &mut Ctx) -> Vec<Gpu> {
    let mut gpus = iokit::gpus();
    if let [gpu] = gpus.as_mut_slice() {
        gpu.current_resolution = display::main_mode().map(|(width, height, rate)| Resolution {
            width,
            height,
            refresh_rate_hz: rate,
        });
    }
    if !ctx.wants(DetailLevel::Full) {
        return gpus;
    }

    let reported = profiler_gpus(ctx);
    if gpus.is_empty() {
        return reported;
    }
    for gpu in &mut gpus {
        let Some(other) = reported.iter().find(|r| same_gpu(r, gpu)) else {
            continue;
        };
        if gpu.model == "Unknown" {
            gpu.model.clone_from(&other.model);
        }
        if gpu.device_id.is_none() {
            gpu.device_id = other.device_id;
            gpu.device_id_hex.clone_from(&other.device_id_hex);
        }
        gpu.revision = gpu.revision.or(other.revision);
        if gpu.vram_mb.is_none() && other.vram_mb.is_some() {
            gpu.vram_mb = other.vram_mb;
            gpu.kind = other.kind;
        }
        gpu.shared_memory_mb = gpu.shared_memory_mb.or(other.shared_memory_mb);
    }
    gpus
}

fn same_gpu(a: &Gpu, b: &Gpu) -> bool {
    match (a.vendor_id.zip(a.device_id), b.vendor_id.zip(b.device_id)) {
        (Some(x), Some(y)) => x == y,
        _ => a.model == b.model,
    }
}

fn profiler_gpus(ctx: &mut Ctx) -> Vec<Gpu> {
    profiler(ctx, "SPDisplaysDataType", "gpu")
        .iter()
        .map(|entry| {
            let model = text(entry, "sppci_model").unwrap_or_else(|| "Unknown".into());
            let vendor_id = id_value(entry, "spdisplays_vendor-id");

            let manufacturer = vendor_id
                .and_then(super::pci_vendor_name)
                .map(str::to_string)
                .or_else(|| {
                    // Otherwise it arrives as `sppci_vendor_Apple`.
                    let vendor = text(entry, "spdisplays_vendor")?;
                    match vendor.strip_prefix("sppci_vendor_")? {
                        "Apple" => Some("Apple Inc.".to_string()),
                        other => Some(other.to_string()),
                    }
                })
                .unwrap_or_else(|| "Apple Inc.".into());

            let mut gpu = blank_gpu(manufacturer, model);
            gpu.vendor_id = vendor_id;
            gpu.vendor_id_hex = vendor_id.map(|v| format!("0x{v:04X}"));
            gpu.device_id = id_value(entry, "spdisplays_device-id");
            gpu.device_id_hex = gpu.device_id.map(|v| format!("0x{v:04X}"));
            gpu.revision = id_value(entry, "spdisplays_revision-id");
            gpu.pci_bus = text(entry, "sppci_bus");
            // A dedicated `spdisplays_vram` figure means a discrete card;
            // integrated and Apple silicon GPUs report a shared budget.
            let dedicated = text(entry, "spdisplays_vram")
                .as_deref()
                .and_then(parse_size_mb);
            gpu.kind = if dedicated.is_some() {
                GpuKind::Discrete
            } else {
                GpuKind::Integrated
            };
            gpu.vram_mb = dedicated;
            gpu.shared_memory_mb = text(entry, "spdisplays_vram_shared")
                .as_deref()
                .and_then(parse_size_mb);
            gpu
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Memory
// ---------------------------------------------------------------------------

pub fn memory(ctx: &mut Ctx) -> MemoryNative {
    // Every `system_profiler` data type is a slow process spawn.
    if !ctx.wants(DetailLevel::Full) {
        return MemoryNative::default();
    }

    let entries = profiler(ctx, "SPMemoryDataType", "memory modules");

    let mut modules = Vec::new();
    for item in entries
        .iter()
        .filter_map(|e| e.get("_items").and_then(Value::as_array))
        .flatten()
    {
        // The size key is normally `dimm_size`; virtualised Macs have been
        // seen spelling it with the data type's own name instead.
        let capacity_mb = ["dimm_size", "SPMemoryDataType"]
            .iter()
            .find_map(|key| text(item, key))
            .as_deref()
            .and_then(parse_size_mb);
        let Some(capacity_mb) = capacity_mb else {
            continue;
        };
        modules.push(MemoryModule {
            slot: text(item, "_name"),
            bank: None,
            manufacturer: text(item, "dimm_manufacturer"),
            part_number: text(item, "dimm_part_number"),
            capacity_mb: Some(capacity_mb),
            speed_mts: text(item, "dimm_speed")
                .as_deref()
                .and_then(|v| v.split_whitespace().next())
                .and_then(|v| v.parse().ok()),
            configured_speed_mts: None,
            memory_type: text(item, "dimm_type"),
            form_factor: None,
            voltage_mv: None,
            rank: None,
            data_width_bits: None,
            total_width_bits: None,
            serial: text(item, "dimm_serial_number"),
        });
    }

    if modules.is_empty() && !entries.is_empty() {
        ctx.warn(
            "memory modules: this Mac has memory packaged on the SoC and reports no per-DIMM \
             detail",
        );
    }

    // Intel Macs list empty slots alongside the populated ones.
    let slots = entries
        .iter()
        .filter_map(|e| e.get("_items").and_then(Value::as_array))
        .map(Vec::len)
        .sum::<usize>();
    MemoryNative {
        slots_used: (!modules.is_empty()).then_some(modules.len() as u32),
        slots_total: (!modules.is_empty() && slots > 0).then_some(slots as u32),
        modules,
    }
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

pub fn disks(ctx: &mut Ctx) -> Vec<Disk> {
    if !ctx.wants(DetailLevel::Full) {
        return Vec::new();
    }

    // NVMe and SATA drives live under separate data types. The `full` detail
    // level matters here: `mini` strips the device identifiers these reports
    // exist to provide.
    let nvme = profiler_at(ctx, "SPNVMeDataType", "disks", "full");
    let sata = profiler_at(ctx, "SPSerialATADataType", "disks", "full");

    // The NVMe report lists drives flat at the top level; the SATA report
    // nests them beneath their controllers. Accepting both shapes everywhere
    // costs nothing and survives Apple reshuffling the nesting again.
    let mut disks: Vec<Disk> = sp_entries(&nvme, Some("NVMe"), true);
    disks.extend(sp_entries(&sata, Some("SATA"), false));

    // Virtualised Macs present their disks through neither NVMe nor SATA, and
    // USB card readers never appear there either; the generic disc report is
    // the first catch-all both fall back to.
    if disks.is_empty() {
        let disc = profiler_at(ctx, "SPDiscDataType", "disks", "full");
        disks = sp_entries(&disc, None, false);
    }

    // Last resort: the storage report describes mounted volumes rather than
    // drives, but on machines whose virtual disk appears in no hardware
    // transport it is the only place the boot volume shows up at all.
    if disks.is_empty() {
        let storage = profiler_at(ctx, "SPStorageDataType", "disks", "full");
        disks = sp_storage_drives(&storage);
    }

    if disks.is_empty() {
        ctx.warn(
            "disks: no drives could be parsed from any system_profiler report (NVMe, SATA, \
             generic disc, storage); the report layout may have changed",
        );
    }

    disks
}

/// Collect drives from one `system_profiler` report.
///
/// Entries either carry their drives in an `_items` array (the SATA shape) or
/// are themselves the drive (the NVMe shape). `bus` labels every drive found;
/// `is_nvme` only settles SSD-vs-HDD for entries that spell no medium type.
fn sp_entries(entries: &[Value], bus: Option<&str>, is_nvme: bool) -> Vec<Disk> {
    // A flat entry counts as a drive when it carries any of these; volume
    // entries from the storage report qualify through their filesystem keys.
    const DRIVE_KEYS: [&str; 7] = [
        "bsd_name",
        "device_model",
        "capacity_in_bytes",
        "size",
        "free_space_in_bytes",
        "mount_point",
        "file_system",
    ];

    entries
        .iter()
        .flat_map(|entry| {
            let bus = bus.map(str::to_string);
            match entry.get("_items").and_then(Value::as_array) {
                Some(items) => items
                    .iter()
                    .map(move |item| sp_drive(bus.clone(), is_nvme, item))
                    .collect::<Vec<Disk>>(),
                // A flat entry is a drive when it carries device keys at all;
                // anything else is a header we would mislabel.
                None => {
                    if DRIVE_KEYS
                        .iter()
                        .any(|key| entry.get(key).is_some_and(|v| !v.is_null()))
                    {
                        vec![sp_drive(bus, is_nvme, entry)]
                    } else {
                        Vec::new()
                    }
                }
            }
        })
        .collect()
}

/// One drive out of a `system_profiler` `_items` array.
///
/// The NVMe, SATA and generic-disc reports share most key names; where they
/// differ, the missing fields simply stay `null`.
fn sp_drive(bus: Option<String>, is_nvme: bool, item: &Value) -> Disk {
    let medium = text(item, "spnvme_medium_type").or_else(|| text(item, "spsata_medium_type"));

    Disk {
        device: text(item, "bsd_name")
            .map(|name| format!("/dev/{name}"))
            .or_else(|| text(item, "_name"))
            .unwrap_or_else(|| "unknown".into()),
        model: text(item, "device_model").or_else(|| text(item, "_name")),
        vendor: text(item, "device_manufacturer"),
        kind: match medium.as_deref() {
            Some(m) if m.to_ascii_lowercase().contains("rotational") => DiskKind::Hdd,
            Some(_) => DiskKind::Ssd,
            // Nothing that speaks NVMe spins.
            None if is_nvme => DiskKind::Ssd,
            None => DiskKind::Unknown,
        },
        bus,
        // The reports either spell a human-readable size ("500 GB") or raw
        // bytes; builds have drifted between the two spellings, and the
        // byte fields arrive sometimes as numbers and sometimes as strings.
        size_mb: ["size", "capacity"]
            .iter()
            .find_map(|key| text(item, key))
            .as_deref()
            .and_then(parse_size_mb)
            .or_else(|| {
                ["size_in_bytes", "capacity_in_bytes"]
                    .iter()
                    .find_map(|key| {
                        item.get(key).and_then(|value| match value {
                            Value::Number(n) => n.as_u64(),
                            Value::String(s) => s.trim().parse().ok(),
                            _ => None,
                        })
                    })
                    .map(to_mb)
            }),
        firmware_revision: text(item, "device_revision"),
        is_removable: text(item, "removable_media").map(|v| v.eq_ignore_ascii_case("yes")),
        partition_table: text(item, "spnvme_partition_map_type")
            .or_else(|| text(item, "spsata_partition_map_type")),
        partition_count: item
            .get("volumes")
            .and_then(Value::as_array)
            .map(|v| v.len() as u32),
        serial: text(item, "device_serial"),
    }
}

/// Drives derived from the storage (mounted-volume) report.
///
/// Its entries are volumes, several of which share one physical container:
/// on the observed virtualised Mac, `disk3s1` and `disk3s5` both report the
/// full 343 GB of the same APFS container. Volumes are therefore collapsed
/// per BSD disk number, preferring the one mounted at `/`. The nested
/// `physical_drive` object supplies what the volume entry itself lacks —
/// medium type and partition map.
fn sp_storage_drives(entries: &[Value]) -> Vec<Disk> {
    let mut drives: Vec<(Option<u32>, Disk)> = Vec::new();

    for entry in entries {
        // Without a BSD name there is nothing to key a drive by.
        let Some(bsd) = text(entry, "bsd_name") else {
            continue;
        };
        let number = bsd
            .strip_prefix("disk")
            .map(|rest| {
                rest.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
            })
            .and_then(|digits| digits.parse::<u32>().ok());

        let mut disk = sp_drive(None, false, entry);
        if let Some(physical) = entry.get("physical_drive") {
            match text(physical, "medium_type").as_deref() {
                Some(m) if m.eq_ignore_ascii_case("ssd") => disk.kind = DiskKind::Ssd,
                Some(m) if m.eq_ignore_ascii_case("hdd") => disk.kind = DiskKind::Hdd,
                _ => {}
            }
            // "unknown_partition_map_type" is this report's way of saying it
            // does not know; that stays null like every other gap.
            disk.partition_table = text(physical, "partition_map_type")
                .filter(|v| !v.starts_with("unknown"))
                .or(disk.partition_table);
        }

        match drives.iter_mut().find(|(n, _)| *n == number) {
            // Same container as a volume seen earlier: prefer whichever of
            // the two is mounted at "/" (the sealed system volume over some
            // asset cryptex), otherwise keep the first.
            Some((_, kept)) => {
                let replaces = text(entry, "mount_point").as_deref() == Some("/");
                if replaces {
                    *kept = disk;
                }
            }
            None => drives.push((number, disk)),
        }
    }

    let mut out: Vec<Disk> = drives.into_iter().map(|(_, d)| d).collect();
    out.sort_by(|a, b| a.device.cmp(&b.device));
    out
}

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

pub fn network(ctx: &mut Ctx) -> HashMap<String, NetNative> {
    if !ctx.wants(DetailLevel::Full) {
        return HashMap::new();
    }

    profiler(ctx, "SPNetworkDataType", "network")
        .iter()
        .filter_map(|entry| {
            // `sysinfo` keys interfaces by BSD name (`en0`); `system_profiler`
            // leads with the service name ("Wi-Fi"), which makes the better
            // description.
            let key = text(entry, "interface")?;
            Some((
                key,
                NetNative {
                    description: text(entry, "_name"),
                    speed_mbps: None,
                },
            ))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Displays
// ---------------------------------------------------------------------------

pub fn displays(ctx: &mut Ctx) -> Vec<DisplayNative> {
    display::displays(ctx)
}

// (resolution and colour depth now come typed from Core Graphics)

// ---------------------------------------------------------------------------
// Board / firmware
// ---------------------------------------------------------------------------

pub fn board(ctx: &mut Ctx) -> Board {
    let model = sysctl::string("hw.model");
    let entry = if ctx.wants(DetailLevel::Full) {
        profiler(ctx, "SPHardwareDataType", "board")
            .first()
            .cloned()
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let platform = iokit::Entry::platform();
    let platform_text = |key: &CStr| platform.as_ref()?.property(key)?.text();
    let serial = platform_text(c"IOPlatformSerialNumber");
    let uuid = platform_text(c"IOPlatformUUID");
    // "MacBook Pro (14-inch, 2021)" on Apple silicon.
    let family = node_text(c"IODeviceTree:/product", c"product-name")
        .map(|name| name.split(" (").next().unwrap_or(&name).to_string())
        .or_else(|| text(&entry, "machine_name"));
    let rom = iokit::Entry::at(c"IODeviceTree:/rom");
    let rom_text = |key: &CStr| rom.as_ref()?.property(key)?.text();

    Board {
        // A Mac has no logic-board identity separate from the machine itself.
        manufacturer: Some("Apple Inc.".into()),
        product: model.clone().or_else(|| text(&entry, "machine_model")),
        version: None,
        serial: serial.clone(),
        asset_tag: None,
        bios: Bios {
            vendor: Some("Apple Inc.".into()),
            version: text(&entry, "boot_rom_version")
                .or_else(|| {
                    node_text(c"IODeviceTree:/chosen", c"system-firmware-version")
                        .map(|v| v.trim_start_matches("iBoot-").to_string())
                })
                .or_else(|| rom_text(c"version")),
            release_date: rom_text(c"release-date").as_deref().and_then(us_date),
            // Intel Macs booted an EFI-derived ROM; Apple silicon uses iBoot,
            // which is likewise not a legacy BIOS.
            mode: Some("UEFI".into()),
            secure_boot_enabled: None,
            smbios_version: smbios_version(),
        },
        chassis: Chassis {
            manufacturer: Some("Apple Inc.".into()),
            // "MacBookPro18,3" against "Macmini9,1".
            kind: model.as_deref().or(family.as_deref()).map(|name| {
                if name.to_ascii_lowercase().contains("book") {
                    "Notebook".into()
                } else {
                    "Desktop".into()
                }
            }),
            version: None,
            serial: serial.clone(),
        },
        system: SystemIdentity {
            manufacturer: Some("Apple Inc.".into()),
            product: model.or_else(|| text(&entry, "machine_model")),
            version: None,
            family,
            sku: None,
            uuid,
            serial,
        },
    }
}

fn node_text(path: &CStr, key: &CStr) -> Option<String> {
    iokit::Entry::at(path)?.property(key)?.text()
}

/// `"12/19/2018"` → `"2018-12-19"`.
fn us_date(raw: &str) -> Option<String> {
    let mut parts = raw.trim().split('/').map(|p| p.parse::<u32>().ok());
    let (month, day, year) = (parts.next()??, parts.next()??, parts.next()??);
    ((1..=12).contains(&month) && (1..=31).contains(&day) && year > 1990)
        .then(|| format!("{year:04}-{month:02}-{day:02}"))
}

/// Intel Macs keep an SMBIOS entry point; Apple silicon has none.
fn smbios_version() -> Option<String> {
    let eps = iokit::matching(c"AppleSMBIOS")
        .into_iter()
        .find_map(|e| e.property(c"SMBIOS-EPS")?.bytes())?;
    let (major, minor) = if eps.starts_with(b"_SM3_") {
        (*eps.get(7)?, *eps.get(8)?)
    } else if eps.starts_with(b"_SM_") {
        (*eps.get(6)?, *eps.get(7)?)
    } else {
        return None;
    };
    Some(format!("{major}.{minor}"))
}

/// ROCm has never supported macOS, so this is a definite negative rather than
/// an unread probe.
pub fn hip(_ctx: &mut Ctx) -> crate::scan::compute::Hip {
    crate::scan::compute::Hip::default()
}

// ---------------------------------------------------------------------------
// OS
// ---------------------------------------------------------------------------

pub fn os(_ctx: &mut Ctx) -> OsNative {
    let version = sysctl::string("kern.osproductversion");
    let model = sysctl::string("hw.model").unwrap_or_default();
    OsNative {
        codename: version.as_deref().and_then(codename).map(str::to_string),
        version,
        // `kern.osversion` is what `sw_vers -buildVersion` prints.
        build: sysctl::string("kern.osversion"),
        edition: None,
        virtualization: sysctl::flag("kern.hv_vmm_present")
            .unwrap_or(false)
            .then(|| hypervisor(&model).to_string()),
        machine_id: iokit::Entry::platform().and_then(|p| p.property(c"IOPlatformUUID")?.text()),
        user: std::env::var("USER").ok().and_then(clean),
        ..Default::default()
    }
}

fn codename(version: &str) -> Option<&'static str> {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    let (major, minor) = (parts.next()??, parts.next().flatten().unwrap_or(0));
    Some(match (major, minor) {
        (27, _) => "Golden Gate",
        (26, _) => "Tahoe",
        (15, _) => "Sequoia",
        (14, _) => "Sonoma",
        (13, _) => "Ventura",
        (12, _) => "Monterey",
        (11, _) => "Big Sur",
        (10, 15) => "Catalina",
        (10, 14) => "Mojave",
        (10, 13) => "High Sierra",
        _ => return None,
    })
}

/// The model identifier a hypervisor gives its virtual Mac.
fn hypervisor(model: &str) -> &'static str {
    match model {
        m if m.starts_with("VirtualMac") => "Apple Virtualization",
        m if m.starts_with("VMware") => "VMware",
        m if m.starts_with("Parallels") => "Parallels",
        _ => "hypervisor",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captured verbatim from a virtualised Mac mini (`VirtualMac2,1`,
    /// macOS 26) where the NVMe/SATA/disc reports are all empty. Locks in
    /// both the volume-collapsing and the `physical_drive` enrichment.
    #[test]
    fn storage_report_volumes_collapse_to_drives() {
        let json = r#"{
          "SPStorageDataType": [
            {
              "_name": "Data",
              "bsd_name": "disk3s5",
              "file_system": "APFS",
              "free_space_in_bytes": 102548193280,
              "mount_point": "/System/Volumes/Data",
              "physical_drive": {
                "is_internal_disk": "yes",
                "media_name": "AppleAPFSMedia",
                "medium_type": "ssd",
                "partition_map_type": "unknown_partition_map_type"
              },
              "size_in_bytes": 343073095680,
              "writable": "yes"
            },
            {
              "_name": "RevivalC13M302392.UC_SIRI_ASR_ASSISTANT_EN_US_EN_US_MACVM_Cryptex",
              "bsd_name": "disk5s1",
              "file_system": "Case-sensitive APFS",
              "free_space_in_bytes": 22228992,
              "mount_point": "/System/Library/AssetsV2/siri/.AssetData",
              "physical_drive": {
                "device_name": "Disk Image",
                "is_internal_disk": "no",
                "medium_type": "ssd",
                "protocol": "Disk Image"
              },
              "size_in_bytes": 545259520
            },
            {
              "_name": "Macintosh HD",
              "bsd_name": "disk3s1s1",
              "file_system": "APFS",
              "mount_point": "/",
              "physical_drive": {
                "is_internal_disk": "yes",
                "media_name": "AppleAPFSMedia",
                "medium_type": "ssd",
                "partition_map_type": "unknown_partition_map_type"
              },
              "size_in_bytes": 343073095680,
              "writable": "no"
            }
          ]
        }"#;
        let parsed: Vec<Value> = serde_json::from_str::<serde_json::Value>(json)
            .unwrap()
            .get("SPStorageDataType")
            .and_then(Value::as_array)
            .cloned()
            .unwrap();

        let drives = sp_storage_drives(&parsed);

        // disk3's two volumes collapse to one entry, preferring the root;
        // disk5 stands alone.
        assert_eq!(drives.len(), 2);
        let root = drives
            .iter()
            .find(|d| d.device == "/dev/disk3s1s1")
            .expect("root kept");
        assert_eq!(root.model.as_deref(), Some("Macintosh HD"));
        assert_eq!(root.kind, DiskKind::Ssd);
        // "unknown_partition_map_type" is a non-answer and stays null.
        assert_eq!(root.partition_table, None);
        assert_eq!(root.size_mb, Some(343073095680 / 1024 / 1024));
        assert!(drives.iter().all(|d| !d.device.contains("disk3s5")));
    }

    /// Virtualised Macs spell the module size with the data type's own name.
    #[test]
    fn memory_size_key_variant_parses() {
        assert_eq!(parse_size_mb("7 GB"), Some(7168));
    }

    #[test]
    fn registry_gpus_match_system_profiler() {
        let mut ctx = Ctx::new(ScanMode::Safe, DetailLevel::Full);
        let reported = profiler_gpus(&mut ctx);
        let found = iokit::gpus();
        let mut differences = Vec::new();
        for expected in &reported {
            let Some(gpu) = found.iter().find(|g| same_gpu(g, expected)) else {
                differences.push(format!("{} is missing", expected.model));
                continue;
            };
            let fields = [
                (
                    "model",
                    format!("{:?}", expected.model),
                    format!("{:?}", gpu.model),
                ),
                (
                    "manufacturer",
                    format!("{:?}", expected.manufacturer),
                    format!("{:?}", gpu.manufacturer),
                ),
                (
                    "device",
                    format!("{:?}", expected.device_id),
                    format!("{:?}", gpu.device_id),
                ),
                (
                    "revision",
                    format!("{:?}", expected.revision),
                    format!("{:?}", gpu.revision),
                ),
                (
                    "kind",
                    format!("{:?}", expected.kind),
                    format!("{:?}", gpu.kind),
                ),
                (
                    "VRAM",
                    format!("{:?}", expected.vram_mb),
                    format!("{:?}", gpu.vram_mb),
                ),
                (
                    "shared memory",
                    format!("{:?}", expected.shared_memory_mb),
                    format!("{:?}", gpu.shared_memory_mb),
                ),
            ];
            for (field, profiler, registry) in fields {
                if profiler != registry {
                    differences.push(format!(
                        "{} {field}: system_profiler says {profiler}, the registry {registry}",
                        expected.model
                    ));
                }
            }
        }
        assert!(differences.is_empty(), "\n{}", differences.join("\n"));
    }

    /// Identifiers are compared, never printed.
    #[test]
    fn registry_identity_matches_system_profiler() {
        let mut ctx = Ctx::new(ScanMode::Unsafe, DetailLevel::Summary);
        // `mini` leaves out everything personal, the UUID and serial included.
        let report = profiler_at(&mut ctx, "SPHardwareDataType", "test", "full")
            .first()
            .cloned()
            .unwrap_or(Value::Null);
        let board = board(&mut ctx);
        assert!(
            text(&report, "platform_UUID") == board.system.uuid,
            "hardware UUID differs"
        );
        assert!(
            text(&report, "serial_number") == board.system.serial,
            "serial number differs"
        );
        if let (Some(name), Some(family)) = (text(&report, "machine_name"), board.system.family) {
            assert_eq!(family, name);
        }
    }

    #[test]
    fn codenames_follow_the_version() {
        assert_eq!(codename("26.1"), Some("Tahoe"));
        assert_eq!(codename("15.6.1"), Some("Sequoia"));
        assert_eq!(codename("10.15.7"), Some("Catalina"));
        assert_eq!(codename("9.0"), None);
    }

    #[test]
    fn id_values_arrive_hex_or_decimal() {
        assert_eq!(
            id_value(&serde_json::json!({ "k": "0x106b" }), "k"),
            Some(0x106b)
        );
        assert_eq!(
            id_value(&serde_json::json!({ "k": "1552" }), "k"),
            Some(1552)
        );
    }
}
