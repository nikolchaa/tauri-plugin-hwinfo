# Contract reference — v1

Every field the plugin can return, what populates it, and when it is `null`.

The canonical definitions live in [`guest-js/index.ts`](../guest-js/index.ts)
and the Rust types in
[`crates/hwinfo-core/src/models.rs`](../crates/hwinfo-core/src/models.rs); both carry the same
documentation inline. This page is the flat, searchable view. CI holds the two
together: the fixtures in [`tests/contract/`](../tests/contract/) must
round-trip through the Rust types unchanged and type-check against the
TypeScript ones.

## Reading the tables

| Column      | Meaning                                                                                                     |
| ----------- | ----------------------------------------------------------------------------------------------------------- |
| **Detail**  | Minimum `detail` level. `—` means available at every level, including `summary`.                              |
| **Mode**    | `unsafe` marks *identifying* fields, `null` unless the scan ran in unsafe mode **and** the app opted in.       |
| **Windows / Linux / macOS** | ✅ populated · ⚠️ conditional (see notes) · ❌ never populated on that platform.                |

Two rules hold everywhere:

1. **`null` never means zero.** A field that could not be read is `null`, and
   the reason is in `scan.warnings`. A field omitted because of the detail level
   is also `null` — `scan.detail` is echoed back so you can tell which.
2. **Sizes are mebibytes** (`*Mb`), **clocks are MHz**, **memory speeds are
   MT/s**, **dates are ISO-8601**.

And one guarantee about shape: **every payload has exactly the same keys on
every platform and every variant of machine.** A probe that found nothing
yields an empty array or a `null` value, never a missing field, so consumers
can write one renderer per section and trust it everywhere.

---

## `scan` — `ScanMeta`

Always present.

| Field        | Type              | Notes                                                        |
| ------------ | ----------------- | ------------------------------------------------------------ |
| `version`    | `number`          | Contract version. `1` for this release.                      |
| `mode`       | `"safe"\|"unsafe"` | Echoed back.                                                 |
| `detail`     | `"summary"\|"capabilities"\|"full"` | Echoed back. Tells you why a field is `null`. |
| `sections`   | `Section[]`       | Sections actually collected.                                 |
| `durationMs` | `number`          | Wall-clock duration.                                         |
| `timestamp`  | `number`          | Unix seconds at completion.                                  |
| `warnings`   | `string[]`        | Probes that failed, needed privileges, or returned nothing.  |

## `cpu[]` — `Cpu`

One entry per physical package.

| Field | Type | Detail | Mode | Win | Linux | macOS | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `manufacturer` | `string` | — | | ✅ | ✅ | ✅ | CPUID vendor, e.g. `"AuthenticAMD"`. Apple silicon reports `"Apple Inc."`. |
| `model` | `string` | — | | ✅ | ✅ | ✅ | Marketing name. |
| `architecture` | `string` | — | | ✅ | ✅ | ✅ | `"x86_64"`, `"aarch64"`. |
| `physicalCores` | `number?` | — | | ✅ | ✅ | ✅ | |
| `threads` | `number` | — | | ✅ | ✅ | ✅ | Logical processors. |
| `baseFrequency` | `number?` | — | | ✅ | ✅ | ⚠️ | Linux: `intel_pstate`, else ACPI CPPC's nominal frequency. Apple silicon publishes no base clock. |
| `maxFrequency` | `number` | — | | ✅ | ✅ | ✅ | **Highest advertised *or observed*.** Apple silicon: the top of the power manager's DVFS table. |
| `currentFrequency` | `number?` | — | | ✅ | ✅ | ⚠️ | |
| `socket` | `string?` | `full` | | ✅ | ⚠️ | ❌ | Linux: SMBIOS, root-only. Macs have no socket. |
| `family` / `modelId` / `stepping` | `number?` | — | | ✅ | ✅ | ✅ | CPUID. x86 only. |
| `microcode` | `string?` | — | | ✅ | ✅ | ⚠️ | Intel Macs only. |
| `cache.l1dKb` / `l1iKb` / `l2Kb` / `l3Kb` | `number?` | — | | ✅ | ✅ | ✅ | KiB. L1/L2 summed per package. |
| `features[]` | `string[]` | — | | ✅ | ✅ | ✅ | Upper-case, sorted. Empty on non-x86. |
| `virtualization` | `boolean?` | — | | ✅ | ✅ | ✅ | Apple silicon: whether Hypervisor.framework is supported. |
| `hypervisor` | `string?` | — | | ✅ | ✅ | ✅ | CPUID vendor when virtualised. |
| `simultaneousMultithreading` | `boolean?` | — | | ✅ | ✅ | ✅ | |
| `usagePercent` | `number?` | `full` | | ✅ | ✅ | ✅ | Costs a sampling interval. |
| `temperatureC` | `number?` | `full` | | ⚠️ | ✅ | ⚠️ | Windows needs elevation and an ACPI zone. |
| `cores[]` | `CpuCore[]` | `full` | | ✅ | ✅ | ✅ | `id`, `usagePercent`, `frequency`. Empty below `full`. |
| `serial` | `string?` | — | `unsafe` | ✅ | ❌ | ❌ | Windows: the CPUID signature `Win32_Processor` calls `ProcessorId`. Processor serial numbers have been disabled in hardware since the Pentium III. |

## `gpu[]` — `Gpu`

One entry per adapter, including integrated and software ones.

| Field | Type | Detail | Mode | Win | Linux | macOS | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `manufacturer` / `model` | `string` | — | | ✅ | ⚠️ | ✅ | Linux names AMD adapters from libdrm's `amdgpu.ids` (`"AMD Radeon RX 6950 XT"`) on an exact device and revision match, others from `pci.ids`; failing both, Vulkan supplies one. |
| `kind` | `GpuKind` | ⚠️ | | ✅ | ✅ | ✅ | `discrete`/`integrated`/`virtual`/`cpu`/`unknown`. Settled at `capabilities`+, where Vulkan asks the driver. Below that, a virtual machine's adapter is known by its maker everywhere; for the rest, Linux answers from sysfs where the kernel says (Intel's `00:02.0`, `amdgpu`'s `board_info` / `in1_input`, the proprietary NVIDIA driver) and `unknown` otherwise; Windows guesses from DXGI's dedicated memory. |
| `vendorId` / `vendorIdHex` | `number?` / `string?` | — | | ✅ | ✅ | ⚠️ | |
| `deviceId` / `deviceIdHex` | `number?` / `string?` | — | | ✅ | ✅ | ⚠️ | |
| `subsystemId` / `revision` | `string?` / `number?` | — | | ✅ | ✅ | ⚠️ | |
| `vramMb` | `number?` | — | | ✅ | ⚠️ | ⚠️ | Windows uses DXGI, not the broken WMI `AdapterRAM`. Linux: amdgpu/i915 only until Vulkan or `nvidia-smi` fills in. |
| `sharedMemoryMb` | `number?` | — | | ✅ | ⚠️ | ⚠️ | Linux: amdgpu's GTT aperture. |
| `driverVersion` | `string?` | — | | ✅ | ✅ | ✅ | Linux: the module's own version, Vulkan's at `capabilities`, else the kernel release for in-tree drivers. macOS: the GPU kext's version. |
| `driverDate` | `string?` | — | | ✅ | ❌ | ❌ | Linux and macOS drivers carry no release date. |
| `pciBus` | `string?` | — | | ✅ | ✅ | ⚠️ | Windows assumes PCI segment 0. Apple silicon GPUs are not PCI devices. |
| `currentResolution` | `Resolution?` | — | | ✅ | ✅ | ⚠️ | Linux: the first lit output; a GPU with none lit is never opened. macOS: single-GPU Macs. |
| `uuid` | `string?` | `capabilities` | `unsafe` | ✅ | ✅ | ⚠️ | From Vulkan. |

Adapters are enumerated from DRM nodes; any display-class PCI device no driver
has bound (vfio-pci passthrough, missing driver) is still listed with
identifiers only, on every distro that mounts sysfs.

### `gpu[].api` — `GpuApiSupport`

**All of these require `detail: "capabilities"`.** Below that the booleans read
`false` meaning *not probed*, not *not supported*.

| Field | Type | Win | Linux | macOS | Notes |
| --- | --- | --- | --- | --- | --- |
| `vulkan` | `boolean` | ✅ | ✅ | ⚠️ | macOS needs MoltenVK installed. |
| `vulkanVersion` | `string?` | ✅ | ✅ | ⚠️ | e.g. `"1.3.280"`. |
| `vulkanDriver` | `string?` | ✅ | ✅ | ⚠️ | e.g. `"AMD proprietary driver (2.0.324)"`. |
| `cuda` | `boolean` | ✅ | ✅ | ❌ | Needs `nvidia-smi`; without it, falls back to detecting `libcuda.so`. WSL2 supported. |
| `cudaVersion` | `string?` | ✅ | ✅ | ❌ | e.g. `"12.4"`. Needs `nvidia-smi`. |
| `computeCapability` | `string?` | ✅ | ✅ | ❌ | e.g. `"8.6"`. Needs `nvidia-smi`. |
| `hip` | `boolean` | ✅ | ✅ | ❌ | ROCm does not target macOS. Linux finds the runtime in `/opt/rocm`, `/usr/lib64` and multiarch dirs. |
| `hipVersion` | `string?` | ✅ | ✅ | ❌ | Linux: the runtime library's soname (`libamdhip64.so.6.2.41134`). Windows: asks the loaded runtime. |
| `rocmVersion` | `string?` | ✅ | ✅ | ❌ | Windows: the `HIP_PATH` install path, else the runtime version. Linux: `/opt/rocm*/.info/version`, else derived from the HIP runtime version. |
| `gfxArchitecture` | `string?` | ✅ | ✅ | ❌ | e.g. `"gfx1100"`. Linux: `amdkfd` topology. Windows: the HIP runtime's device properties. |
| `directxFeatureLevel` | `string?` | ✅ **(`full`)** | ❌ | ❌ | e.g. `"12_1"`. Creates a D3D11 device — wakes a sleeping dGPU. |
| `metal` | `boolean` | ❌ | ❌ | ✅ | Follows from the target, not a probe. |
| `opencl` | `boolean` | ✅ | ✅ | ✅ | Real `clGetPlatformIDs` call. |
| `openclVersion` | `string?` | ✅ | ✅ | ✅ | e.g. `"3.0"`. |
| `openglVersion` | `string?` | ⚠️ | ✅ | ✅ | e.g. `"4.6"`. Linux: EGL, per GPU. macOS: CGL, per renderer. Windows: WGL reaches only the adapter the desktop runs on. |

## `memory` — `Memory`

| Field | Type | Detail | Mode | Win | Linux | macOS | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `totalMb` / `availableMb` / `usedMb` | `number` | — | | ✅ | ✅ | ✅ | |
| `swapTotalMb` / `swapUsedMb` | `number` | — | | ✅ | ✅ | ✅ | Page file on Windows. |
| `slotsTotal` | `number?` | — | | ✅ | ⚠️ | ❌ | Linux: SMBIOS, root-only. Cheaper than `modules`, so offered at every level. |
| `slotsUsed` | `number?` | `full` | | ✅ | ⚠️ | ❌ | |
| `modules[]` | `MemoryModule[]` | `full` | | ✅ | ⚠️ | ⚠️ | Linux: root-only. Apple silicon has no DIMMs. |

### `memory.modules[]` — `MemoryModule`

All require `detail: "full"`.

| Field | Type | Notes |
| --- | --- | --- |
| `slot` / `bank` | `string?` | Device and bank locator. |
| `manufacturer` / `partNumber` | `string?` | |
| `capacityMb` | `number?` | |
| `speedMts` | `number?` | Rated. |
| `configuredSpeedMts` | `number?` | Actual — lower when XMP/EXPO is off. |
| `memoryType` | `string?` | `"DDR5"`, `"LPDDR5"`. |
| `formFactor` | `string?` | `"DIMM"`, `"SODIMM"`. |
| `voltageMv` / `rank` | `number?` | |
| `dataWidthBits` / `totalWidthBits` | `number?` | 64 vs 72 indicates ECC. |
| `serial` | `string?` | *Identifying.* |

## `storage` — `Storage`

| Field | Type | Detail | Notes |
| --- | --- | --- | --- |
| `volumes[]` | `Volume[]` | — | Mounted filesystems. Always available. |
| `disks[]` | `Disk[]` | `full` | Physical drives. Empty below `full`. |

### `storage.volumes[]` — `Volume`

| Field | Type | Notes |
| --- | --- | --- |
| `mountPoint` | `string` | `"C:\\"`, `"/"`. |
| `name` | `string?` | Underlying device. |
| `fileSystem` | `string?` | `"NTFS"`, `"ext4"`, `"apfs"`. |
| `filesystemId` | `string?` | Equal for every mount of the same filesystem, so they can be grouped and their space counted once. Opaque and not stable across reboots. Linux and Android: the superblock device from `/proc/self/mountinfo` (`"0:38"`), which btrfs subvolumes and bind mounts share. macOS and iOS: the device ID; APFS volumes are separate filesystems, so they differ even when they share a container's space. Windows: the volume serial number. |
| `totalMb` / `availableMb` / `usedMb` | `number` | |
| `isRemovable` / `isReadOnly` | `boolean` | |

### `storage.disks[]` — `Disk`

All require `detail: "full"`.

macOS sources drives from `system_profiler`'s NVMe and SATA reports, falling
back to its generic disc report, then its storage (mounted-volume) report on
machines — mostly virtualised — whose disk appears in no hardware transport;
Linux reads `/sys/block`; Windows merges two WMI classes.

| Field | Type | Win | Linux | macOS | Notes |
| --- | --- | --- | --- | --- | --- |
| `device` | `string` | ✅ | ✅ | ✅ | `"\\\\.\\PHYSICALDRIVE0"`, `"/dev/nvme0n1"`; macOS falls back to the drive's `_name` when no BSD name is reported. |
| `model` / `vendor` | `string?` | ✅ | ✅ | ✅ | |
| `kind` | `DiskKind` | ✅ | ✅ | ⚠️ | `hdd`/`ssd`/`unknown`. macOS answers `unknown` when the report spells no medium type (some SATA and all generic-disc entries). |
| `bus` | `string?` | ✅ | ⚠️ | ⚠️ | `"NVMe"`, `"SATA"`, `"USB"`. Linux leaves it null for device-tree paths it does not recognise; macOS null for generic-disc entries. |
| `sizeMb` | `number?` | ✅ | ✅ | ✅ | Raw capacity. |
| `firmwareRevision` | `string?` | ✅ | ✅ | ✅ | |
| `isRemovable` | `boolean?` | ✅ | ✅ | ✅ | |
| `partitionTable` | `string?` | ✅ | ✅ | ⚠️ | `"GPT"`, `"MBR"`. Linux: udev's record. macOS only where the report spells it. |
| `partitionCount` | `number?` | ✅ | ✅ | ⚠️ | macOS only where a volumes list is reported. |
| `serial` | `string?` | ✅ | ⚠️ | ✅ | *Identifying.* Linux needs root for NVMe serials. |

## `network[]` — `NetworkInterface`

| Field | Type | Detail | Mode | Notes |
| --- | --- | --- | --- | --- |
| `name` | `string` | — | | Interface key, e.g. `"eth0"`, `"Wi-Fi"`. |
| `state` | `InterfaceState` | — | | `up`/`down`/`dormant`/`testing`/`lowerLayerDown`/`notPresent`/`unknown`. |
| `mtu` | `number?` | — | | |
| `totalReceived` / `totalTransmitted` | `number` | — | | Bytes since boot. |
| `packetsReceived` / `packetsTransmitted` | `number` | — | | |
| `errorsReceived` / `errorsTransmitted` | `number` | — | | |
| `description` | `string?` | `full` | | Adapter model. Windows' slowest single query. |
| `speedMbps` | `number?` | `full` | | Link speed. |
| `macAddress` | `string?` | — | `unsafe` | |
| `ipNetworks` | `string[]?` | — | `unsafe` | CIDR, e.g. `["192.168.1.42/24"]`. |

## `display[]` — `Display`

| Field | Type | Mode | Win | Linux | macOS | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `name` | `string?` | | ✅ | ✅ | ⚠️ | `"\\\\.\\DISPLAY1"`, `"eDP-1"`, `"LG HDR 4K"`. macOS names a panel only when it describes itself. |
| `manufacturer` / `model` | `string?` | | ✅ | ✅ | ✅ | Decoded from EDID; on Apple silicon from the framebuffer's display attributes. |
| `resolution` | `Resolution` | | ✅ | ✅ | ✅ | Current mode. Linux reads it, and the exact refresh rate, from the DRM mode ioctls on `/dev/dri`, which need a local seat session or the `video` group. |
| `nativeResolution` | `Resolution?` | | ✅ | ✅ | ✅ | Only when it differs. |
| `scaleFactor` | `number` | | ✅ | ✅ | ✅ | From the Tauri runtime. |
| `positionX` / `positionY` | `number` | | ✅ | ✅ | ✅ | |
| `isPrimary` | `boolean` | | ✅ | ✅ | ✅ | |
| `isInternal` | `boolean?` | | ✅ | ✅ | ✅ | Windows: the output technology of the display path. |
| `bitsPerPixel` | `number?` | | ✅ | ✅ | ✅ | Linux: the scanned-out framebuffer's format. |
| `physicalWidthMm` / `physicalHeightMm` | `number?` | | ✅ | ✅ | ✅ | |
| `diagonalInches` | `number?` | | ✅ | ✅ | ✅ | Derived. |
| `manufactureYear` | `number?` | | ✅ | ✅ | ✅ | |
| `serial` | `string?` | `unsafe` | ✅ | ✅ | ✅ | EDID serial. |

> Without a window system, as from
> [`scan_blocking`](../crates/hwinfo-core/src/lib.rs), each display comes from
> the platform alone: `scaleFactor` reads `1.0`, and on Linux `positionX` /
> `positionY` read `0` and `isPrimary` reads `false`.

## `battery[]` — `Battery`

Empty on a desktop. Requires the `battery` cargo feature.

| Field | Type | Mode | Notes |
| --- | --- | --- | --- |
| `vendor` / `model` / `technology` | `string?` | | `"lithium-ion"`. |
| `state` | `BatteryState` | | `charging`/`discharging`/`empty`/`full`/`unknown`. |
| `chargePercent` | `number` | | 0–100. |
| `healthPercent` | `number?` | | Against design capacity. Below ~80 means worn. |
| `energyWh` / `energyFullWh` / `energyFullDesignWh` | `number?` | | |
| `energyRateW` | `number?` | | Positive charging, negative discharging. |
| `voltageV` / `temperatureC` | `number?` | | |
| `cycleCount` | `number?` | | |
| `secondsToFull` / `secondsToEmpty` | `number?` | | |
| `serial` | `string?` | `unsafe` | |

## `board` — `Board`

| Field | Type | Mode | Win | Linux | macOS | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `manufacturer` / `product` / `version` | `string?` | | ✅ | ✅ | ✅ | |
| `serial` / `assetTag` | `string?` | `unsafe` | ✅ | ⚠️ | ⚠️ | Linux: root-only. |
| `bios.vendor` / `.version` | `string?` | | ✅ | ✅ | ✅ | |
| `bios.releaseDate` | `string?` | | ✅ | ✅ | ⚠️ | Intel Macs only; iBoot carries no date. |
| `bios.mode` | `string?` | | ✅ | ✅ | ✅ | `"UEFI"` or `"Legacy"`. |
| `bios.secureBootEnabled` | `boolean?` | | ✅ | ⚠️ | ❌ | Linux x86: the kernel's boot record, at every level. Elsewhere the `SecureBoot` EFI variable, at `full` only: reading it is a firmware call that can stall for a second. |
| `bios.smbiosVersion` | `string?` | | ✅ | ❌ | ⚠️ | Linux keeps the entry point root-only. Intel Macs only. |
| `chassis.manufacturer` / `.kind` / `.version` | `string?` | | ✅ | ✅ | ⚠️ | `"Desktop"`, `"Notebook"`. |
| `chassis.serial` | `string?` | `unsafe` | ✅ | ⚠️ | ✅ | macOS: the machine's serial. |
| `system.manufacturer` / `.product` / `.version` / `.family` | `string?` | | ✅ | ✅ | ✅ | |
| `system.sku` / `.uuid` / `.serial` | `string?` | `unsafe` | ✅ | ⚠️ | ⚠️ | Macs have no SKU. |

## `os` — `Os`

| Field | Type | Mode | Win | Linux | macOS | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `name` / `family` / `version` | `string` | | ✅ | ✅ | ✅ | `family` is `windows`/`linux`/`macos`. |
| `longVersion` | `string?` | | ✅ | ✅ | ✅ | |
| `kernelVersion` | `string?` | | ✅ | ✅ | ✅ | |
| `build` | `string?` | | ✅ | ⚠️ | ✅ | `"26100.1742"`, `"23F79"`. Linux: `BUILD_ID` or `IMAGE_VERSION` from os-release, where the distribution sets one. |
| `edition` | `string?` | | ✅ | ⚠️ | ❌ | Linux: os-release `VARIANT`. macOS has no editions. |
| `codename` | `string?` | | ✅ | ✅ | ✅ | `"24H2"`, `"noble"`, `"Tahoe"`. |
| `distributionId` | `string?` | | ✅ | ✅ | ✅ | |
| `architecture` | `string` | | ✅ | ✅ | ✅ | |
| `uptimeSecs` / `bootTimeSecs` | `number` | | ✅ | ✅ | ✅ | |
| `virtualization` | `string?` | | ✅ | ✅ | ✅ | Linux also detects Docker/Podman/LXC and WSL. |
| `hostname` | `string?` | `unsafe` | ✅ | ✅ | ✅ | |
| `machineId` | `string?` | `unsafe` | ✅ | ✅ | ✅ | `MachineGuid` / `/etc/machine-id` / hardware UUID. |
| `user` | `string?` | `unsafe` | ✅ | ✅ | ✅ | |

---

## Mobile

Android and iOS have native backends. Where an app sandbox hides something
(physical drives, link speeds, serial numbers, DIMM inventory) the field is
`null` or the list empty, and `scan.warnings` says so. Per section:

| Section | Android | iOS |
| --- | --- | --- |
| `cpu` | SoC from `ro.soc.manufacturer` / `ro.soc.model` (Android 12+), else the `Hardware` line of `/proc/cpuinfo`; `maxFrequency` from the fastest cluster's `cpuinfo_max_freq`. | `manufacturer` `"Apple Inc."`, `model` from `machdep.cpu.brand_string` where the kernel publishes it, core counts and L1/L2 sizes from `sysctl`. |
| `gpu` | Vulkan, at **every** detail level: a phone has one always-on GPU and Vulkan is the only way an app can name it. Empty with the `vulkan` feature off. | Metal: the system device, `kind` `integrated`, `api.metal` `true`, `sharedMemoryMb` from `recommendedMaxWorkingSetSize` (iOS 16+). |
| `memory` | Totals. `modules` is empty: soldered LPDDR has no slots. | Totals. `modules` is empty: unified memory. |
| `storage` | `volumes` only, without the system-module images under `/apex` and sizeless pseudo-filesystems. | `volumes` only. |
| `network` | Empty, with a warning: Android denies apps `/sys/class/net` and `/proc/net/dev`. | Empty, with a warning: `sysinfo` 0.40 has no interface backend for iOS. |
| `display` | The Tauri runtime's screen, plus the refresh rate from `DisplayManager` and the scale factor from the display density (Tauri reports `1.0`). | The Tauri runtime's screen, plus the panel's top refresh rate from `UIScreen.maximumFramesPerSecond` (120 on ProMotion). |
| `battery` | `BatteryManager`'s sticky broadcast: charge, state, technology, voltage, temperature, cycle count (Android 14+), time to full while charging. Charge rate is `null`: `CURRENT_NOW` units and sign differ between vendors. Empty on mains-powered devices. | `UIDevice`: charge and state, which is all iOS publishes. Battery monitoring is switched back off afterwards if the app had it off. Empty in the simulator. |
| `board` | `system.manufacturer` / `.product` / `.family` from `Build.MANUFACTURER` / `MODEL` / `DEVICE`; `product` is `Build.BOARD`; `bios.version` is `Build.BOOTLOADER`; `chassis.kind` `"Tablet"` when the build declares one. | `system.product` is the model identifier (`"iPhone16,1"`), `product` the board name (`"D83AP"`), `chassis.kind` `"Hand Held"` or `"Tablet"` from the identifier. |
| `os` | `name` `"Android"`, `build` from `Build.ID`, `codename` on preview builds, `virtualization` `"qemu"` in the emulator. | `name` `"iOS"`, `build` from `kern.osversion`, `virtualization` `"simulator"` in the simulator. |

Battery and display state on Android come from framework services reached
over JNI with the application context the Tauri runtime registers;
`scan_blocking` in a binary that is not a Tauri app has no context, so those
two report a warning instead. UIKit reads on iOS are posted to the main thread
and abandoned with a warning after 500 ms, so a host that blocks its main
thread on a scan does not deadlock.

`sysinfo` already restricts itself to App Store-safe APIs when built for iOS.
Its `apple-app-store` feature only matters for sandboxed Mac App Store builds.
