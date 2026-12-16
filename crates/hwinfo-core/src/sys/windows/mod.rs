//! Windows backend.
//!
//! Everything below the full detail level comes from direct reads: the SMBIOS
//! table, the registry, DXGI, GDI and the configuration manager. WMI serves
//! the same data from the same sources, but opening a connection costs more
//! than all of those reads together, so it is kept for the physical disk and
//! network adapter inventory, which has no cheaper public source.
//!
//! WMI is reached through COM directly rather than by shelling out to
//! PowerShell: it is roughly two orders of magnitude faster and never flashes a
//! console window in a packaged app.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::System::Threading::{IsProcessorFeaturePresent, PF_VIRT_FIRMWARE_ENABLED};
use wmi::{Variant, WMIConnection};

use super::smbios::{self, Structure};
use super::{edid, CpuNative, DisplayNative, MemoryNative, NetNative, OsNative};
use crate::models::*;
use crate::scan::{clean, to_mb, Ctx};

mod devices;
mod dxgi;
mod gdi;
mod hip;
mod kmt;
mod outputs;
mod registry;
mod topology;

type Row = HashMap<String, Variant>;

// ---------------------------------------------------------------------------
// WMI plumbing
// ---------------------------------------------------------------------------

thread_local! {
    /// One WMI connection per namespace, reused for the life of the thread.
    ///
    /// Opening a connection means `CoCreateInstance` + `ConnectServer` +
    /// `CoSetProxyBlanket` - tens of milliseconds each, and a full scan issues
    /// a dozen queries across two namespaces. `WMIConnection` is `!Send`
    /// precisely because it must stay on the thread that created it, which is
    /// what a thread-local guarantees.
    static CONNECTIONS: RefCell<HashMap<String, WMIConnection>> = RefCell::new(HashMap::new());
}

/// Run `f` with a connection to `namespace`, opening one if this thread has
/// none yet.
fn with_connection<T>(
    namespace: &str,
    f: impl FnOnce(&WMIConnection) -> T,
) -> Result<T, wmi::WMIError> {
    CONNECTIONS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if !cache.contains_key(namespace) {
            cache.insert(
                namespace.to_string(),
                WMIConnection::with_namespace_path(namespace)?,
            );
        }
        Ok(f(&cache[namespace]))
    })
}

/// Run a query, warning once per failed probe.
///
/// `columns` is empty for `SELECT *`. Name them explicitly for any class that
/// carries an embedded object - `SELECT *` on those fails to deserialise
/// wholesale, taking the useful scalar columns down with it.
fn query(ctx: &mut Ctx, namespace: &str, class: &str, columns: &[&str], probe: &str) -> Vec<Row> {
    query_where(ctx, namespace, class, columns, None, probe)
}

/// `query`, with a provider-side `WHERE` clause. Filtering in WMI rather than
/// in Rust matters for classes whose provider does real work per row.
fn query_where(
    ctx: &mut Ctx,
    namespace: &str,
    class: &str,
    columns: &[&str],
    filter: Option<&str>,
    probe: &str,
) -> Vec<Row> {
    let projection = if columns.is_empty() {
        "*".to_string()
    } else {
        columns.join(", ")
    };

    let query = match filter {
        Some(clause) => format!("SELECT {projection} FROM {class} WHERE {clause}"),
        None => format!("SELECT {projection} FROM {class}"),
    };
    let result = with_connection(namespace, |connection| connection.raw_query(query));

    match result {
        Ok(Ok(rows)) => rows,
        Ok(Err(e)) => {
            ctx.warn(format!("{probe}: WMI query for `{class}` failed ({e})"));
            Vec::new()
        }
        Err(e) => {
            ctx.warn(format!(
                "{probe}: could not connect to WMI `{namespace}` ({e})"
            ));
            Vec::new()
        }
    }
}

trait RowExt {
    fn text(&self, key: &str) -> Option<String>;
    fn number(&self, key: &str) -> Option<u64>;
}

impl RowExt for Row {
    fn text(&self, key: &str) -> Option<String> {
        match self.get(key)? {
            Variant::String(s) => clean(s),
            other => clean(scalar_to_string(other)?),
        }
    }

    fn number(&self, key: &str) -> Option<u64> {
        match self.get(key)? {
            Variant::UI1(v) => Some(*v as u64),
            Variant::UI2(v) => Some(*v as u64),
            Variant::UI4(v) => Some(*v as u64),
            Variant::UI8(v) => Some(*v),
            Variant::I1(v) => u64::try_from(*v).ok(),
            Variant::I2(v) => u64::try_from(*v).ok(),
            Variant::I4(v) => u64::try_from(*v).ok(),
            Variant::I8(v) => u64::try_from(*v).ok(),
            // CIM_UINT64 frequently arrives as a decimal string.
            Variant::String(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
}

fn scalar_to_string(v: &Variant) -> Option<String> {
    Some(match v {
        Variant::String(s) => s.clone(),
        Variant::UI1(n) => n.to_string(),
        Variant::UI2(n) => n.to_string(),
        Variant::UI4(n) => n.to_string(),
        Variant::UI8(n) => n.to_string(),
        Variant::I1(n) => n.to_string(),
        Variant::I2(n) => n.to_string(),
        Variant::I4(n) => n.to_string(),
        Variant::I8(n) => n.to_string(),
        Variant::R4(n) => n.to_string(),
        Variant::R8(n) => n.to_string(),
        Variant::Bool(b) => b.to_string(),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// CPU
// ---------------------------------------------------------------------------

pub fn cpu(_ctx: &mut Ctx) -> Vec<CpuNative> {
    let packages = topology::packages();
    // Status bit 6 says whether the socket holds a processor at all.
    let sockets: Vec<Structure> = smbios::structures(4)
        .into_iter()
        .filter(|s| s.byte(0x18).is_none_or(|status| status & 0x40 != 0))
        .collect();
    // `Win32_Processor` calls the rated clock `MaxClockSpeed`, but it is the
    // base clock on both Intel and AMD. `build` raises `max_frequency` past it
    // when a core is observed boosting.
    let clocks = topology::clocks();
    let model = registry::processor("ProcessorNameString");
    let manufacturer = registry::processor("VendorIdentifier");
    let microcode = registry::microcode_revision();
    // Reads false on a host running Hyper-V or VBS, where the root partition
    // holds the extensions; `build` also asks CPUID.
    let virtualization = unsafe { IsProcessorFeaturePresent(PF_VIRT_FIRMWARE_ENABLED) }.as_bool();
    let cpuid_serial = processor_id();

    (0..packages.len().max(1))
        .map(|i| {
            let package = packages.get(i);
            let socket = sockets.get(i);
            CpuNative {
                manufacturer: manufacturer.clone(),
                model: model.clone(),
                socket: socket.and_then(|s| s.string(0x04)),
                physical_cores: package.map(|p| p.cores).filter(|&n| n > 0),
                threads: package.map(|p| p.threads).filter(|&n| n > 0),
                base_frequency: clocks.map(|(max, _)| max),
                max_frequency: clocks.map(|(max, _)| max),
                current_frequency: clocks.map(|(_, current)| current).filter(|&n| n > 0),
                l1d_kb: None,
                l1i_kb: None,
                l2_kb: package.map(|p| p.l2_kb).filter(|&n| n > 0),
                l3_kb: package.map(|p| p.l3_kb).filter(|&n| n > 0),
                virtualization: Some(virtualization),
                microcode: microcode.clone(),
                temperature_c: None,
                serial: socket
                    .and_then(firmware_processor_id)
                    .or_else(|| cpuid_serial.clone()),
            }
        })
        .collect()
}

/// What `Win32_Processor` calls `ProcessorId`: the CPUID signature and feature
/// flags the firmware recorded at 0x08, printed EDX first.
fn firmware_processor_id(socket: &Structure) -> Option<String> {
    let eax = socket.dword(0x08)?;
    let edx = socket.dword(0x0C)?;
    (eax != 0 || edx != 0).then(|| format!("{edx:08X}{eax:08X}"))
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn processor_id() -> Option<String> {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::__cpuid;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::__cpuid;

    let leaf = __cpuid(1);
    Some(format!("{:08X}{:08X}", leaf.edx, leaf.eax))
}

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
fn processor_id() -> Option<String> {
    None
}

// ---------------------------------------------------------------------------
// GPU
// ---------------------------------------------------------------------------

pub fn gpus(ctx: &mut Ctx) -> Vec<Gpu> {
    // DXGI is needed for the feature level, probed at full detail only.
    let mut gpus = if ctx.wants(DetailLevel::Full) {
        dxgi::adapters(ctx)
    } else {
        kmt::adapters(ctx).unwrap_or_else(|| dxgi::adapters(ctx))
    };
    if gpus.is_empty() {
        return gpus;
    }
    let drivers = devices::display_adapters();
    let outputs = gdi::attached();

    // Two identical cards match the same IDs; each takes the next device.
    let mut taken = vec![false; drivers.len()];
    for gpu in &mut gpus {
        let Some((vendor, device)) = gpu.vendor_id.zip(gpu.device_id) else {
            continue;
        };
        // Hardware IDs look like `PCI\VEN_1002&DEV_73A5&SUBSYS_...`, the only
        // reliable way to tie a device or an output back to a DXGI adapter.
        let ven = format!("VEN_{vendor:04X}");
        let dev = format!("DEV_{device:04X}");
        let matches = |id: &str| {
            let id = id.to_ascii_uppercase();
            id.contains(&ven) && id.contains(&dev)
        };

        let found = (0..drivers.len()).find(|&i| !taken[i] && matches(&drivers[i].instance));
        if let Some(driver) = found.map(|i| {
            taken[i] = true;
            &drivers[i]
        }) {
            gpu.pci_bus.clone_from(&driver.pci_bus);
            gpu.driver_version = driver.version.clone();
            gpu.driver_date = driver.date.clone();
            if gpu.manufacturer == "Unknown" {
                if let Some(provider) = &driver.provider {
                    gpu.manufacturer = provider.clone();
                }
            }
        }

        let mine: Vec<_> = outputs.iter().filter(|o| matches(&o.adapter_id)).collect();
        let output = mine
            .iter()
            .find(|o| o.display.is_primary == Some(true))
            .or(mine.first());
        if let Some(display) = output.map(|o| &o.display) {
            if let (Some(width), Some(height)) = (display.width, display.height) {
                gpu.current_resolution = Some(Resolution {
                    width,
                    height,
                    refresh_rate_hz: display.refresh_rate_hz,
                });
            }
        }
    }

    gpus
}

// ---------------------------------------------------------------------------
// HIP / ROCm
// ---------------------------------------------------------------------------

/// Detect the HIP SDK from its install layout.
///
/// Windows has no `amdkfd`, so the kernel topology trick used on Linux is not
/// available and there is no unprivileged source for the `gfx` architecture.
/// What can be established without loading the runtime is whether HIP is
/// installed and which version.
pub fn hip(_ctx: &mut Ctx) -> crate::scan::compute::Hip {
    use std::path::{Path, PathBuf};

    use crate::scan::compute::Hip;

    // The installer sets HIP_PATH to the versioned root, e.g.
    // `C:\Program Files\AMD\ROCm\6.2\`.
    let root: Option<PathBuf> = std::env::var_os("HIP_PATH")
        .map(PathBuf::from)
        .filter(|p| p.exists());

    let runtime_present = root
        .as_ref()
        .map(|r| r.join("bin").join("amdhip64.dll").exists())
        .unwrap_or(false)
        // The runtime is also dropped into the system directory by the driver.
        || Path::new(r"C:\Windows\System32\amdhip64.dll").exists()
        || Path::new(r"C:\Windows\System32\amdhip64_6.dll").exists();

    // The version lives in the install path rather than any queryable field.
    let rocm_version = root.as_ref().and_then(|r| {
        let name = r.file_name().or_else(|| r.parent()?.file_name())?;
        clean(name.to_string_lossy()).filter(|v| v.starts_with(|c: char| c.is_ascii_digit()))
    });

    let runtime = runtime_present
        .then(|| hip::runtime(root.as_deref()))
        .flatten();
    let hip_version = runtime.and_then(|r| r.version.clone());
    let rocm_version = rocm_version.or_else(|| {
        let mut parts = hip_version.as_deref()?.split('.');
        Some(format!("{}.{}", parts.next()?, parts.next()?))
    });

    Hip {
        runtime_present,
        hip_version,
        rocm_version,
        devices: runtime.map(|r| r.devices.clone()).unwrap_or_default(),
    }
}

// ---------------------------------------------------------------------------
// Memory
// ---------------------------------------------------------------------------

pub fn memory(ctx: &mut Ctx) -> MemoryNative {
    let slots_total = smbios::memory_slots();
    if !ctx.wants(DetailLevel::Full) {
        return MemoryNative {
            modules: Vec::new(),
            slots_total,
            slots_used: None,
        };
    }

    let modules: Vec<MemoryModule> = smbios::memory_devices()
        .into_iter()
        .map(smbios::MemoryDevice::into_module)
        .collect();
    MemoryNative {
        slots_used: Some(modules.len() as u32),
        modules,
        slots_total,
    }
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

pub fn disks(ctx: &mut Ctx) -> Vec<Disk> {
    // MSFT_PhysicalDisk knows SSD vs HDD and the real bus type; Win32_DiskDrive
    // only offers "Fixed hard disk media" for everything. Missing on Windows
    // editions without the Storage provider, hence the merge rather than a
    // dependency.
    if !ctx.wants(DetailLevel::Full) {
        return Vec::new();
    }

    let physical = query(
        ctx,
        "ROOT\\Microsoft\\Windows\\Storage",
        "MSFT_PhysicalDisk",
        &["DeviceId", "MediaType", "BusType", "Manufacturer"],
        "disk media type",
    );

    let styles = query(
        ctx,
        "ROOT\\Microsoft\\Windows\\Storage",
        "MSFT_Disk",
        &["Number", "PartitionStyle"],
        "partition tables",
    );

    query(
        ctx,
        "ROOT\\CIMV2",
        "Win32_DiskDrive",
        &[
            "Index",
            "DeviceID",
            "Model",
            "Manufacturer",
            "InterfaceType",
            "Size",
            "FirmwareRevision",
            "MediaType",
            "Partitions",
            "SerialNumber",
        ],
        "disks",
    )
    .iter()
    .map(|row| {
        let index = row.number("Index");
        let extra = physical.iter().find(|p| {
            p.text("DeviceId")
                .and_then(|d| d.parse::<u64>().ok())
                .is_some_and(|d| Some(d) == index)
        });

        let kind = extra
            .and_then(|p| p.number("MediaType"))
            .map(|m| match m {
                3 => DiskKind::Hdd,
                4 => DiskKind::Ssd,
                _ => DiskKind::Unknown,
            })
            .unwrap_or(DiskKind::Unknown);

        Disk {
            device: row
                .text("DeviceID")
                .unwrap_or_else(|| "\\\\.\\PHYSICALDRIVE?".into()),
            model: row.text("Model"),
            vendor: extra
                .and_then(|p| p.text("Manufacturer"))
                .or_else(|| row.text("Manufacturer")),
            kind,
            bus: extra
                .and_then(|p| p.number("BusType"))
                .and_then(bus_type)
                .map(str::to_string)
                .or_else(|| row.text("InterfaceType")),
            size_mb: row.number("Size").map(to_mb),
            firmware_revision: row.text("FirmwareRevision"),
            is_removable: row
                .text("MediaType")
                .map(|m| m.to_ascii_lowercase().contains("removable")),
            partition_table: styles
                .iter()
                .find(|p| p.number("Number").is_some_and(|n| Some(n) == index))
                .and_then(|p| p.number("PartitionStyle"))
                .and_then(|style| match style {
                    1 => Some("MBR".to_string()),
                    2 => Some("GPT".to_string()),
                    _ => None,
                }),
            partition_count: row.number("Partitions").map(|v| v as u32),
            serial: row.text("SerialNumber"),
        }
    })
    .collect()
}

/// `MSFT_PhysicalDisk::BusType` values.
fn bus_type(code: u64) -> Option<&'static str> {
    Some(match code {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        4 => "IEEE 1394",
        5 => "SSA",
        6 => "Fibre Channel",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        15 => "File-backed virtual",
        16 => "Storage spaces",
        17 => "NVMe",
        18 => "SCM",
        19 => "UFS",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

pub fn network(ctx: &mut Ctx) -> HashMap<String, NetNative> {
    // `Win32_NetworkAdapter` is the slowest class this backend touches - its
    // provider walks the whole network stack, and even filtered it costs
    // several hundred milliseconds. The adapter model string and link speed it
    // adds are inventory detail, so they wait for the full tier; the interface
    // list itself comes from `sysinfo` at every level.
    if !ctx.wants(DetailLevel::Full) {
        return HashMap::new();
    }

    query_where(
        ctx,
        "ROOT\\CIMV2",
        "Win32_NetworkAdapter",
        &[
            "NetConnectionID",
            "Name",
            "Description",
            "ProductName",
            "Speed",
        ],
        // Adapters with no connection name are hidden or virtual, and never
        // match a key `sysinfo` reports.
        Some("NetConnectionID IS NOT NULL"),
        "network",
    )
    .iter()
    .filter_map(|row| {
        // `sysinfo` keys interfaces by the connection name Windows shows in
        // Network Connections, which is NetConnectionID.
        let name = row.text("NetConnectionID").or_else(|| row.text("Name"))?;
        Some((
            name,
            NetNative {
                description: row.text("Description").or_else(|| row.text("ProductName")),
                speed_mbps: row
                    .number("Speed")
                    .filter(|&s| s > 0)
                    .map(|bits_per_sec| bits_per_sec / 1_000_000),
            },
        ))
    })
    .collect()
}

// ---------------------------------------------------------------------------
// Displays
// ---------------------------------------------------------------------------

pub fn displays(ctx: &mut Ctx) -> Vec<DisplayNative> {
    let outputs = outputs::outputs();
    gdi::displays(ctx)
        .into_iter()
        .map(|entry| {
            let mut display = entry.display;
            if let Some((_, internal)) = outputs
                .iter()
                .find(|(name, _)| display.name.as_deref() == Some(name.as_str()))
            {
                display.is_internal = Some(*internal);
            }
            let Some(bytes) = entry
                .monitor_key
                .as_deref()
                .and_then(registry::monitor_edid)
            else {
                return display;
            };
            edid::apply(&bytes, &mut display);
            // Byte 20, bit 7: digital input. Only legacy VGA panels clear it,
            // and those are never built in.
            if bytes.get(20).is_some_and(|b| b & 0x80 == 0) {
                display.is_internal = Some(false);
            }
            display
        })
        .collect()
}

/// Reduce a GDI device interface path (`\\?\DISPLAY#DEL41A8#5&1a2b&UID4353#{guid}`)
/// or a WMI `InstanceName` (`DISPLAY\DEL41A8\5&1a2b&UID4353_0`) to the device
/// instance both name.
fn normalise_instance(raw: &str) -> String {
    let upper = raw.to_ascii_uppercase().replace('#', "\\");
    let without_prefix = upper.trim_start_matches("\\\\?\\");
    let core = without_prefix
        .split_once("\\{")
        .map(|(head, _)| head)
        .unwrap_or(without_prefix);
    core.trim_end_matches("_0")
        .trim_end_matches('\\')
        .to_string()
}

// ---------------------------------------------------------------------------
// Board / firmware
// ---------------------------------------------------------------------------

pub fn board(_ctx: &mut Ctx) -> Board {
    let first = |kind: u8| smbios::structures(kind).into_iter().next();
    let firmware = first(0);
    let system = first(1);
    let base = first(2);
    let enclosure = first(3);
    let text = |s: &Option<Structure>, offset: usize| s.as_ref().and_then(|s| s.string(offset));

    let version = smbios::version();
    let bios = Bios {
        vendor: text(&firmware, 0x04),
        version: text(&firmware, 0x05),
        release_date: text(&firmware, 0x08).as_deref().and_then(bios_date),
        mode: registry::firmware_type(),
        secure_boot_enabled: registry::secure_boot_enabled(),
        smbios_version: version.map(|(major, minor)| format!("{major}.{minor}")),
    };

    let chassis = Chassis {
        manufacturer: text(&enclosure, 0x04),
        kind: enclosure
            .as_ref()
            .and_then(|s| s.byte(0x05))
            .and_then(|kind| chassis_type(u64::from(kind & 0x7F)))
            .map(str::to_string),
        version: text(&enclosure, 0x06),
        serial: text(&enclosure, 0x07),
    };

    let identity = SystemIdentity {
        manufacturer: text(&system, 0x04),
        product: text(&system, 0x05),
        version: text(&system, 0x06),
        family: text(&system, 0x1A),
        sku: text(&system, 0x19),
        uuid: system
            .as_ref()
            .and_then(|s| system_uuid(s, version.unwrap_or((0, 0)))),
        serial: text(&system, 0x07),
    };

    Board {
        manufacturer: text(&base, 0x04),
        product: text(&base, 0x05),
        version: text(&base, 0x06),
        serial: text(&base, 0x07),
        asset_tag: text(&enclosure, 0x08).or_else(|| text(&base, 0x08)),
        bios,
        chassis,
        system: identity,
    }
}

/// SMBIOS dates are `MM/DD/YYYY`, or `MM/DD/YY` on firmware older than 2.3.
fn bios_date(raw: &str) -> Option<String> {
    let mut parts = raw.trim().split('/');
    let (month, day, year) = (parts.next()?, parts.next()?, parts.next()?);
    let number = |p: &str| {
        p.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| p.parse::<u32>().ok())
            .flatten()
    };
    let (month, day) = (number(month)?, number(day)?);
    let year = match year.len() {
        4 => number(year)?,
        2 => 1900 + number(year)?,
        _ => return None,
    };
    ((1..=12).contains(&month) && (1..=31).contains(&day))
        .then(|| format!("{year:04}-{month:02}-{day:02}"))
}

/// The system UUID at 0x08. From SMBIOS 2.6 the first three fields are stored
/// little-endian; all zeroes means unset and all ones means absent.
fn system_uuid(system: &Structure, version: (u8, u8)) -> Option<String> {
    let raw = system.bytes(0x08, 16)?;
    if raw.iter().all(|&x| x == 0) || raw.iter().all(|&x| x == 0xFF) {
        return None;
    }
    let mut b: [u8; 16] = raw.try_into().ok()?;
    if version >= (2, 6) {
        b[0..4].reverse();
        b[4..6].reverse();
        b[6..8].reverse();
    }
    let hex = |range: std::ops::Range<usize>| -> String {
        b[range].iter().map(|x| format!("{x:02X}")).collect()
    };
    Some(format!(
        "{}-{}-{}-{}-{}",
        hex(0..4),
        hex(4..6),
        hex(6..8),
        hex(8..10),
        hex(10..16)
    ))
}

/// SMBIOS 7.4.1 chassis type codes.
fn chassis_type(code: u64) -> Option<&'static str> {
    Some(match code {
        1 => "Other",
        3 => "Desktop",
        4 => "Low Profile Desktop",
        5 => "Pizza Box",
        6 => "Mini Tower",
        7 => "Tower",
        8 => "Portable",
        9 => "Laptop",
        10 => "Notebook",
        11 => "Hand Held",
        12 => "Docking Station",
        13 => "All in One",
        14 => "Sub Notebook",
        15 => "Space-saving",
        16 => "Lunch Box",
        17 => "Main System Chassis",
        18 => "Expansion Chassis",
        21 => "Peripheral Chassis",
        22 => "Storage Chassis",
        23 => "Rack Mount Chassis",
        24 => "Sealed-case PC",
        28 => "Blade",
        30 => "Tablet",
        31 => "Convertible",
        32 => "Detachable",
        35 => "Mini PC",
        36 => "Stick PC",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// OS
// ---------------------------------------------------------------------------

pub fn os(_ctx: &mut Ctx) -> OsNative {
    let system = smbios::structures(1).into_iter().next();

    // The registry carries the update-build revision and the marketing release
    // label ("24H2"), neither of which WMI exposes.
    let build = match (
        registry::current_version("CurrentBuild"),
        registry::current_version_u32("UBR"),
    ) {
        (Some(build), Some(ubr)) => Some(format!("{build}.{ubr}")),
        (Some(build), None) => Some(build),
        _ => None,
    };

    // `sysinfo` would read the same values through advapi32, a chain of five
    // DLLs this process otherwise never loads.
    let kernel_version = registry::current_version("CurrentBuildNumber");
    let long_version = registry::current_version("ProductName").map(|name| {
        let eleven = kernel_version
            .as_deref()
            .and_then(|b| b.parse::<u32>().ok())
            .is_some_and(|b| b >= 22000);
        if eleven {
            name.replace("Windows 10 ", "Windows 11 ")
        } else {
            name
        }
    });

    OsNative {
        version: os_version(),
        long_version,
        kernel_version,
        build,
        edition: registry::current_version("EditionID"),
        codename: registry::current_version("DisplayVersion"),
        virtualization: system.as_ref().and_then(|s| {
            let model = s.string(0x05)?;
            let manufacturer = s.string(0x04).unwrap_or_default();
            detect_hypervisor(&manufacturer, &model).map(str::to_string)
        }),
        machine_id: registry::machine_guid(),
        user: user_name(),
    }
}

/// `10.0.26100`, as `os_info` would put it, without loading it.
fn os_version() -> Option<String> {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    unsafe { RtlGetVersion(&mut info) }.ok().ok()?;
    Some(format!(
        "{}.{}.{}",
        info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
    ))
}

/// `DOMAIN\user`, the form `Win32_ComputerSystem` reports.
fn user_name() -> Option<String> {
    let user = std::env::var("USERNAME").ok().and_then(clean)?;
    Some(match std::env::var("USERDOMAIN").ok().and_then(clean) {
        Some(domain) => format!("{domain}\\{user}"),
        None => user,
    })
}

/// Recognise the machine as virtual from the identity the hypervisor stamps
/// into SMBIOS.
fn detect_hypervisor(manufacturer: &str, model: &str) -> Option<&'static str> {
    let haystack = format!("{manufacturer} {model}").to_ascii_lowercase();
    Some(match () {
        _ if haystack.contains("vmware") => "VMware",
        _ if haystack.contains("virtualbox") => "VirtualBox",
        _ if haystack.contains("kvm") => "KVM",
        _ if haystack.contains("qemu") => "QEMU",
        _ if haystack.contains("xen") => "Xen",
        _ if haystack.contains("parallels") => "Parallels",
        _ if haystack.contains("virtual machine") || haystack.contains("hyper-v") => {
            "Microsoft Hyper-V"
        }
        _ => return None,
    })
}

/// Each direct read against the WMI query it replaced. Identifiers are
/// compared but never printed.
#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Differences(Vec<String>);

    impl Differences {
        fn check<T: PartialEq + std::fmt::Debug>(&mut self, what: &str, wmi: T, native: T) {
            if wmi != native {
                self.0.push(format!(
                    "{what}: WMI says {wmi:?}, the native read {native:?}"
                ));
            }
        }

        fn check_private<T: PartialEq>(&mut self, what: &str, wmi: T, native: T) {
            if wmi != native {
                self.0.push(format!("{what} differs"));
            }
        }

        fn finish(self) {
            assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
        }
    }

    fn wmi(namespace: &str, class: &str, columns: &[&str]) -> Vec<Row> {
        let mut ctx = Ctx::new(ScanMode::Unsafe, DetailLevel::Full);
        let rows = query(&mut ctx, namespace, class, columns, "test");
        assert!(
            ctx.into_warnings().is_empty(),
            "WMI query for {class} failed"
        );
        rows
    }

    fn first(class: &str, columns: &[&str]) -> Row {
        wmi("ROOT\\CIMV2", class, columns)
            .into_iter()
            .next()
            .unwrap_or_default()
    }

    fn numbers(row: &Row, key: &str) -> Vec<u64> {
        match row.get(key) {
            Some(Variant::Array(items)) => items
                .iter()
                .filter_map(|v| match v {
                    Variant::UI1(n) => Some(u64::from(*n)),
                    Variant::UI2(n) => Some(u64::from(*n)),
                    Variant::UI4(n) => Some(u64::from(*n)),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn wide_string(row: &Row, key: &str) -> Option<String> {
        let chars: Vec<u16> = numbers(row, key)
            .into_iter()
            .map(|n| n as u16)
            .take_while(|&c| c != 0)
            .collect();
        clean(String::from_utf16_lossy(&chars))
    }

    fn wmi_date(raw: Option<String>) -> Option<String> {
        let raw = raw?;
        let digits = raw.get(..8)?;
        digits
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| format!("{}-{}-{}", &raw[0..4], &raw[4..6], &raw[6..8]))
    }

    #[test]
    fn board_matches_wmi() {
        let native = board(&mut Ctx::new(ScanMode::Unsafe, DetailLevel::Summary));
        let mut diff = Differences::default();

        let base = first(
            "Win32_BaseBoard",
            &["Manufacturer", "Product", "Version", "SerialNumber"],
        );
        diff.check(
            "board manufacturer",
            base.text("Manufacturer"),
            native.manufacturer,
        );
        diff.check("board product", base.text("Product"), native.product);
        diff.check("board version", base.text("Version"), native.version);
        diff.check_private("board serial", base.text("SerialNumber"), native.serial);

        let bios = first(
            "Win32_BIOS",
            &[
                "Manufacturer",
                "SMBIOSBIOSVersion",
                "ReleaseDate",
                "SMBIOSMajorVersion",
                "SMBIOSMinorVersion",
            ],
        );
        diff.check("BIOS vendor", bios.text("Manufacturer"), native.bios.vendor);
        diff.check(
            "BIOS version",
            bios.text("SMBIOSBIOSVersion"),
            native.bios.version,
        );
        diff.check(
            "BIOS date",
            wmi_date(bios.text("ReleaseDate")),
            native.bios.release_date,
        );
        diff.check(
            "SMBIOS version",
            bios.number("SMBIOSMajorVersion")
                .zip(bios.number("SMBIOSMinorVersion"))
                .map(|(major, minor)| format!("{major}.{minor}")),
            native.bios.smbios_version,
        );

        let enclosure = first(
            "Win32_SystemEnclosure",
            &[
                "Manufacturer",
                "ChassisTypes",
                "Version",
                "SerialNumber",
                "SMBIOSAssetTag",
            ],
        );
        diff.check(
            "chassis manufacturer",
            enclosure.text("Manufacturer"),
            native.chassis.manufacturer,
        );
        diff.check(
            "chassis type",
            numbers(&enclosure, "ChassisTypes")
                .first()
                .copied()
                .and_then(chassis_type)
                .map(str::to_string),
            native.chassis.kind,
        );
        diff.check(
            "chassis version",
            enclosure.text("Version"),
            native.chassis.version,
        );
        diff.check_private(
            "chassis serial",
            enclosure.text("SerialNumber"),
            native.chassis.serial,
        );

        let computer = first(
            "Win32_ComputerSystem",
            &["Manufacturer", "Model", "SystemFamily", "SystemSKUNumber"],
        );
        let product = first(
            "Win32_ComputerSystemProduct",
            &["Version", "UUID", "IdentifyingNumber"],
        );
        diff.check(
            "system manufacturer",
            computer.text("Manufacturer"),
            native.system.manufacturer,
        );
        diff.check(
            "system product",
            computer.text("Model"),
            native.system.product,
        );
        diff.check(
            "system family",
            computer.text("SystemFamily"),
            native.system.family,
        );
        diff.check(
            "system SKU",
            computer.text("SystemSKUNumber"),
            native.system.sku,
        );
        diff.check(
            "system version",
            product.text("Version"),
            native.system.version,
        );
        diff.check_private(
            "system UUID",
            product
                .text("UUID")
                .filter(|u| u.chars().any(|c| c != 'F' && c != '-')),
            native.system.uuid,
        );
        diff.check_private(
            "system serial",
            product.text("IdentifyingNumber"),
            native.system.serial,
        );

        diff.finish();
    }

    #[test]
    fn os_matches_wmi() {
        let native = os(&mut Ctx::new(ScanMode::Unsafe, DetailLevel::Summary));
        let computer = first("Win32_ComputerSystem", &["Manufacturer", "Model"]);
        let mut diff = Differences::default();
        diff.check(
            "hypervisor",
            computer.text("Model").and_then(|model| {
                let manufacturer = computer.text("Manufacturer").unwrap_or_default();
                detect_hypervisor(&manufacturer, &model).map(str::to_string)
            }),
            native.virtualization,
        );
        diff.finish();
    }

    #[test]
    fn cpu_matches_wmi() {
        let native = cpu(&mut Ctx::new(ScanMode::Unsafe, DetailLevel::Summary));
        let rows = wmi(
            "ROOT\\CIMV2",
            "Win32_Processor",
            &[
                "Manufacturer",
                "Name",
                "SocketDesignation",
                "NumberOfCores",
                "NumberOfLogicalProcessors",
                "MaxClockSpeed",
                "L2CacheSize",
                "L3CacheSize",
                "VirtualizationFirmwareEnabled",
                "ProcessorId",
            ],
        );
        let mut diff = Differences::default();
        diff.check("package count", rows.len(), native.len());

        let number = |row: &Row, key: &str| row.number(key).map(|v| v as u32);
        for (i, (row, cpu)) in rows.iter().zip(&native).enumerate() {
            let what = |field: &str| format!("package {i} {field}");
            diff.check(
                &what("manufacturer"),
                row.text("Manufacturer"),
                cpu.manufacturer.clone(),
            );
            diff.check(&what("model"), row.text("Name"), cpu.model.clone());
            diff.check(
                &what("socket"),
                row.text("SocketDesignation"),
                cpu.socket.clone(),
            );
            diff.check(
                &what("cores"),
                number(row, "NumberOfCores"),
                cpu.physical_cores,
            );
            diff.check(
                &what("threads"),
                number(row, "NumberOfLogicalProcessors"),
                cpu.threads,
            );
            diff.check(
                &what("clock"),
                number(row, "MaxClockSpeed"),
                cpu.max_frequency,
            );
            diff.check(&what("L2"), number(row, "L2CacheSize"), cpu.l2_kb);
            diff.check(&what("L3"), number(row, "L3CacheSize"), cpu.l3_kb);
            let firmware = match row.get("VirtualizationFirmwareEnabled") {
                Some(Variant::Bool(v)) => Some(*v),
                _ => None,
            };
            diff.check(&what("virtualization"), firmware, cpu.virtualization);
            // Hyper-V guests leave both the firmware record and WMI empty;
            // only a value WMI does report has to be matched.
            let wmi_id = row.text("ProcessorId");
            if wmi_id.is_some() && wmi_id != cpu.serial {
                // Only the differing bits reach the log.
                let bits = |id: &Option<String>| {
                    id.as_deref().and_then(|v| u64::from_str_radix(v, 16).ok())
                };
                let firmware = smbios::structures(4)
                    .first()
                    .and_then(firmware_processor_id);
                let xor = |other: &Option<String>| {
                    bits(&wmi_id)
                        .zip(bits(other))
                        .map(|(a, b)| format!("{:016X}", a ^ b))
                };
                diff.0.push(format!(
                    "{}: differs from CPUID in {:?}, from the firmware record in {:?}",
                    what("ID"),
                    xor(&processor_id()),
                    xor(&firmware)
                ));
            }
        }
        diff.finish();
    }

    #[test]
    fn memory_matches_wmi() {
        let native = memory(&mut Ctx::new(ScanMode::Unsafe, DetailLevel::Full));
        let mut diff = Differences::default();

        let slots: u64 = wmi(
            "ROOT\\CIMV2",
            "Win32_PhysicalMemoryArray",
            &["MemoryDevices"],
        )
        .iter()
        .filter_map(|row| row.number("MemoryDevices"))
        .sum();
        diff.check(
            "slots",
            (slots > 0).then_some(slots as u32),
            native.slots_total,
        );

        let rows = wmi(
            "ROOT\\CIMV2",
            "Win32_PhysicalMemory",
            &[
                "DeviceLocator",
                "BankLabel",
                "Manufacturer",
                "PartNumber",
                "Capacity",
                "Speed",
                "ConfiguredClockSpeed",
                "SMBIOSMemoryType",
                "ConfiguredVoltage",
                "SerialNumber",
            ],
        );
        diff.check("module count", rows.len(), native.modules.len());
        let number = |row: &Row, key: &str| row.number(key).filter(|&v| v > 0).map(|v| v as u32);
        for (row, module) in rows.iter().zip(&native.modules) {
            let slot = row.text("DeviceLocator").unwrap_or_default();
            let what = |field: &str| format!("{slot} {field}");
            diff.check(
                &what("slot"),
                row.text("DeviceLocator"),
                module.slot.clone(),
            );
            diff.check(&what("bank"), row.text("BankLabel"), module.bank.clone());
            diff.check(
                &what("manufacturer"),
                row.text("Manufacturer"),
                module.manufacturer.clone(),
            );
            diff.check(
                &what("part"),
                row.text("PartNumber"),
                module.part_number.clone(),
            );
            diff.check(
                &what("capacity"),
                row.number("Capacity").map(to_mb),
                module.capacity_mb,
            );
            diff.check(&what("speed"), number(row, "Speed"), module.speed_mts);
            diff.check(
                &what("configured speed"),
                number(row, "ConfiguredClockSpeed"),
                module.configured_speed_mts,
            );
            diff.check(
                &what("voltage"),
                number(row, "ConfiguredVoltage"),
                module.voltage_mv,
            );
            diff.check(
                &what("type"),
                row.number("SMBIOSMemoryType")
                    .and_then(|code| smbios::memory_type(code as u8)),
                module.memory_type.as_deref(),
            );
            diff.check_private(
                &what("serial"),
                row.text("SerialNumber"),
                module.serial.clone(),
            );
        }
        diff.finish();
    }

    #[test]
    fn gpu_drivers_match_wmi() {
        let native = gpus(&mut Ctx::new(ScanMode::Unsafe, DetailLevel::Summary));
        let rows = wmi(
            "ROOT\\CIMV2",
            "Win32_VideoController",
            &[
                "PNPDeviceID",
                "DriverVersion",
                "DriverDate",
                "CurrentHorizontalResolution",
                "CurrentVerticalResolution",
                "CurrentRefreshRate",
            ],
        );
        let mut diff = Differences::default();
        for gpu in &native {
            let Some((vendor, device)) = gpu.vendor_id.zip(gpu.device_id) else {
                continue;
            };
            let Some(row) = rows.iter().find(|row| {
                row.text("PNPDeviceID").is_some_and(|id| {
                    let id = id.to_ascii_uppercase();
                    id.contains(&format!("VEN_{vendor:04X}"))
                        && id.contains(&format!("DEV_{device:04X}"))
                })
            }) else {
                continue;
            };
            let what = |field: &str| format!("{} {field}", gpu.model);
            let location = wmi(
                "ROOT\\CIMV2",
                "Win32_PnPSignedDriver",
                &["DeviceID", "Location"],
            )
            .into_iter()
            .find(|r| r.text("DeviceID") == row.text("PNPDeviceID"))
            .and_then(|r| r.text("Location"))
            .and_then(|l| {
                // "PCI bus 10, device 0, function 0"
                let numbers: Vec<u32> = l
                    .split(|c: char| !c.is_ascii_digit())
                    .filter_map(|n| n.parse().ok())
                    .collect();
                match numbers[..] {
                    [bus, device, function] => {
                        Some(format!("0000:{bus:02x}:{device:02x}.{function:x}"))
                    }
                    _ => None,
                }
            });
            if location.is_some() {
                diff.check(&what("PCI address"), location, gpu.pci_bus.clone());
            }
            diff.check(
                &what("driver version"),
                row.text("DriverVersion"),
                gpu.driver_version.clone(),
            );
            diff.check(
                &what("driver date"),
                wmi_date(row.text("DriverDate")),
                gpu.driver_date.clone(),
            );
            let wmi_mode = row
                .number("CurrentHorizontalResolution")
                .zip(row.number("CurrentVerticalResolution"))
                .filter(|&(w, h)| w > 0 && h > 0)
                .map(|(w, h)| (w as u32, h as u32));
            diff.check(
                &what("resolution"),
                wmi_mode,
                gpu.current_resolution.as_ref().map(|r| (r.width, r.height)),
            );
        }
        diff.finish();
    }

    #[test]
    fn kernel_adapters_match_dxgi() {
        let mut ctx = Ctx::new(ScanMode::Unsafe, DetailLevel::Summary);
        let kernel = kmt::adapters(&mut ctx).expect("D3DKMT");
        let dxgi = dxgi::adapters(&mut ctx);
        let mut diff = Differences::default();
        diff.check("adapter count", dxgi.len(), kernel.len());
        for expected in &dxgi {
            let Some(gpu) = kernel.iter().find(|g| {
                g.vendor_id == expected.vendor_id
                    && g.device_id == expected.device_id
                    && g.model == expected.model
            }) else {
                diff.0.push(format!("{} is missing", expected.model));
                continue;
            };
            let what = |field: &str| format!("{} {field}", expected.model);
            diff.check(
                &what("subsystem"),
                &expected.subsystem_id,
                &gpu.subsystem_id,
            );
            diff.check(&what("revision"), expected.revision, gpu.revision);
            diff.check(&what("VRAM"), expected.vram_mb, gpu.vram_mb);
            diff.check(
                &what("shared"),
                expected.shared_memory_mb,
                gpu.shared_memory_mb,
            );
            diff.check(&what("kind"), expected.kind, gpu.kind);
        }
        diff.finish();
    }

    #[test]
    fn monitors_match_wmi() {
        let ids = wmi(
            "ROOT\\WMI",
            "WmiMonitorID",
            &[
                "InstanceName",
                "ManufacturerName",
                "UserFriendlyName",
                "YearOfManufacture",
            ],
        );
        let sizes = wmi(
            "ROOT\\WMI",
            "WmiMonitorBasicDisplayParams",
            &[
                "InstanceName",
                "MaxHorizontalImageSize",
                "MaxVerticalImageSize",
            ],
        );
        let mut diff = Differences::default();
        for found in gdi::attached() {
            let Some(key) = found.monitor_key else {
                continue;
            };
            let mut display = DisplayNative::default();
            if let Some(bytes) = registry::monitor_edid(&key) {
                edid::apply(&bytes, &mut display);
            }
            let row_for = |rows: &[Row]| {
                rows.iter()
                    .find(|r| {
                        r.text("InstanceName")
                            .is_some_and(|i| normalise_instance(&i) == key)
                    })
                    .cloned()
            };
            if let Some(row) = row_for(&ids) {
                diff.check(
                    &format!("{key} manufacturer"),
                    wide_string(&row, "ManufacturerName").map(|code| {
                        super::super::util::pnp_vendor(&code)
                            .map(str::to_string)
                            .unwrap_or(code)
                    }),
                    display.manufacturer.clone(),
                );
                diff.check(
                    &format!("{key} model"),
                    wide_string(&row, "UserFriendlyName"),
                    display.model.clone(),
                );
                diff.check(
                    &format!("{key} year"),
                    row.number("YearOfManufacture").map(|v| v as u32),
                    display.manufacture_year,
                );
            }
            if let Some(row) = row_for(&sizes) {
                let cm = |key: &str| row.number(key).filter(|&v| v > 0).map(|v| (v * 10) as u32);
                diff.check(
                    &format!("{key} size"),
                    cm("MaxHorizontalImageSize").zip(cm("MaxVerticalImageSize")),
                    display.physical_width_mm.zip(display.physical_height_mm),
                );
            }
        }
        diff.finish();
    }
}
