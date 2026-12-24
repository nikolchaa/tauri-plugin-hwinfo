# Changelog

All notable changes to this project are documented here.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [1.2.1]

Virtual machines' GPUs are recognised on Windows and macOS.

### Fixed

- `gpu[].kind` is `virtual` for a virtual machine's adapter on Windows and
  macOS too, as it already was on Linux. Both went by its memory, which made
  Hyper-V's `integrated` and Apple's `discrete`. Parallels' and Amazon EC2's
  are known on every platform now.

## [1.2.0]

No more WMI or `system_profiler` below full detail: Windows and macOS scans in
milliseconds, and every field a platform can answer now filled, OpenGL
included.

### Added

- `gpu[].api.openglVersion`, until now always `null`, at the `capabilities`
  tier: per GPU through EGL on Linux, per renderer through CGL on macOS, and
  through WGL on Windows, where only the adapter running the desktop can be
  asked. A new `opengl` feature, on by default.
- Windows: the HIP runtime's own `hipVersion` and each adapter's
  `gfxArchitecture`, `gpu[].pciBus`, `display[].isInternal` from the output
  technology of the display path, and `storage.disks[].partitionTable`.
- Linux: `cpu.baseFrequency` from ACPI CPPC where `intel_pstate` is not in
  use, `gpu[].currentResolution`, the kernel release as `driverVersion` for
  in-kernel GPU drivers below `capabilities`, `display[].bitsPerPixel`,
  `storage.disks[].partitionTable`, and `os.build` from os-release.
- macOS: `cpu.maxFrequency` and `virtualization` on Apple silicon, the GPU
  kext's version as `driverVersion`, `currentResolution` on single-GPU Macs,
  each display's name, manufacture year and colour depth,
  `board.bios.releaseDate` and `smbiosVersion` on Intel Macs, `os.codename`,
  and the hypervisor a virtual Mac runs on.

### Changed

- Windows scans below `full` no longer touch WMI. Board, BIOS, chassis, CPU
  and memory come from the SMBIOS table, the registry and the processor
  topology; GPUs from the kernel graphics interface; drivers from the
  configuration manager; monitors from the EDID copy Windows keeps. Opening a
  WMI connection cost more than all of these together: a default scan on a
  GitHub Windows runner went from about 47 ms to about 8 ms. Each replaced
  query has a test that runs it against WMI and compares every field.
- macOS GPUs come from the I/O Registry instead of `system_profiler`, which
  took 230 to 330 ms to start; `system_profiler` still fills any gaps at
  `full`. Volumes come from the mount table instead of asking for each one's
  purgeable space: 18 to 66 ms down to about 6.
- `storage.volumes[].availableMb` on macOS is the space free now, as `df`
  reports it, no longer counting purgeable data the way Finder does.
- `cpu[].cores` is empty below `full` on Windows and macOS too, as the
  contract says; skipping that pass saves a power query per core.
- Volumes no longer ask `sysinfo` for each disk's media kind and I/O
  counters, which nothing used.
- Apple silicon's GPU manufacturer is `"Apple Inc."`, like everything else
  Apple, and macOS `gpu[].pciBus` is a PCI address or `null` instead of a
  `system_profiler` label.

### Fixed

- `board.system.uuid`, `board.system.serial` and `os.machineId` on macOS were
  always `null`, even in unsafe mode: the `system_profiler` report they came
  from leaves out personal information. They now come from the I/O Registry.
- Windows memory slots are summed across all memory arrays instead of taking
  the largest one, which undercounted two-socket boards.

## [1.1.1]

Faster GPU names on Intel, NVIDIA and virtual machines, and the rated boost
clock on AMD laptops and desktops in power-saving mode.

### Changed

- Linux GPU names that come from `pci.ids` are found by bisecting the file
  instead of reading all 1.5 MB of it. Intel and most virtual adapters sit
  near its end, so the lookup took 2 to 3 ms on those machines; it now takes
  0.04 to 0.4 ms, and AMD and NVIDIA lookups about 0.1 ms.

### Fixed

- `cpu.maxFrequency` on Linux with amd-pstate is the rated boost clock again
  when a power-saving profile has switched boost off. `cpuinfo_max_freq`
  drops to the base clock then (3.70 GHz instead of 4.95 GHz on a Ryzen 9
  5900X), so `amd_pstate_max_freq` is read instead where it exists.

## [1.1.0]

The detection engine as a crate of its own, a way to group mounts that share
one filesystem, faster Linux scans, AMD's own GPU names, and Android fixes
found by running 1.0.0 on an emulator.

### Added

- `storage.volumes[].filesystemId`, equal for every mount of the same
  filesystem. A btrfs system lists each mounted subvolume (`/`, `/home`, and
  on openSUSE about ten more) as its own volume with the same totals, since
  they share one pool of space; adding those up counted the disk once per
  subvolume. Group by `filesystemId` to count it once. Linux and Android read
  the superblock device from `/proc/self/mountinfo`, because btrfs gives each
  subvolume its own `st_dev`; macOS and iOS use the device ID, Windows the
  volume serial number.
- `hwinfo-core`, the detection engine as a crate of its own, for programs
  with no Tauri in them. It has none of Tauri's dependency tree (27 crates
  against the plugin's 243 on Linux), so it builds in seconds and needs no
  GTK or WebKit headers. `scan_blocking` and every model type now live
  there, and the plugin re-exports them unchanged: existing imports keep
  working. Window systems other than Tauri's can pass their monitors in
  through `scan_with_monitors` and `MonitorHint`. The two crates are released
  in lockstep, each plugin release pinned to the engine release it was
  tested with.

### Changed

- `os.version` on Linux is `VERSION_ID` from `/etc/os-release` as written
  (`"45"`, `"24.04"`), where `os_info` used to rewrite it as semver
  (`"45.0.0"`, `"24.4.0"`). macOS reads it from `kern.osproductversion`.
- Faster summary scans on Linux. The CPU section reads `/proc/cpuinfo` once
  instead of three times (2.2 → 1.0 ms on a 24-thread Ryzen), and the OS
  section no longer starts `lsb_release` and `getconf` (0.9 → 0.2 ms). AMD
  GPUs, named from `amdgpu.ids`, skip the 1.5 MB `pci.ids` parse.
- AMD GPUs on Linux are named the way AMD sells them: `"AMD Radeon RX 6950
  XT"` rather than `pci.ids`' silicon name, `"Navi 21 [Radeon RX 6950 XT]"`.
  The name comes from the `amdgpu.ids` table libdrm installs, and only on an
  exact device and revision match, since one device ID often covers several
  cards (`0x73BF` is the RX 6900 XT, 6800 XT or 6800 depending on revision).
  Anything else keeps the `pci.ids` name.

### Fixed

- Android, found by running the 1.0.0 backend on an emulator:
  - `scaleFactor` read `1.0`, which is what Tauri's monitor list reports
    there. It now comes from the display density (2.625 on a 420 dpi phone).
  - `storage.volumes` listed about a hundred mounts, most of them read-only
    system-module images under `/apex` or pseudo-filesystems with no size.
    Those are left out.
  - `network` came back empty without a warning. Android denies apps the
    interface list, and the warning now says so.

## [1.0.0]

The first stable release, and the one `cargo add tauri-plugin-hwinfo` and
`npm install tauri-plugin-hwinfo` now resolve to. Coming from 0.2.x, the
contract was rewritten in
[1.0.0-alpha.1](https://github.com/nikolchaa/tauri-plugin-hwinfo/blob/main/CHANGELOG.md#100-alpha1):
every section has a new shape, and the
[README](https://github.com/nikolchaa/tauri-plugin-hwinfo#readme)'s
*Migrating from 0.x* section maps the old calls to the new ones.

Since the alphas: native Android and iOS backends, Linux scans that no longer
stall on firmware, each Linux display's real current mode, and a contract that
1.x releases can extend without breaking callers.

### Added

- Native Android and iOS backends. Until now both fell back to the portable
  collectors, so a phone reported no battery, no board or device identity,
  and on iOS no GPU at all. See the Mobile
  section of [`docs/CONTRACT.md`](docs/CONTRACT.md) for every field.
  - Android reads device identity from system properties through the NDK's
    C API: the SoC, `Build.MODEL` / `MANUFACTURER` / `DEVICE` / `BOARD`, the
    bootloader and build ID, and the emulator. The battery (charge, state,
    technology, voltage, temperature, cycle count, time to full) and the
    panel's refresh rate come from `BatteryManager` and `DisplayManager` over
    JNI, with the context the Tauri runtime registers. There is no Kotlin layer
    to build. The GPU is named through Vulkan at every detail level, since a
    phone has no other source an app may read.
  - iOS reads the model identifier, board name and build through `sysctl`,
    the GPU through Metal, and the battery and the screen's top refresh rate
    through UIKit. UIKit is called on the main thread with a 500 ms timeout,
    so a host blocking its main thread gets a warning rather than a deadlock.
    The previous IOKit battery path, which is not public API on iOS and always
    came back empty, is gone, along with `starship-battery` on iOS.

### Changed

- Every public model, enum and `Error` is now `#[non_exhaustive]`, so 1.x
  releases can add fields, sections and variants (a new `GpuKind`, say)
  without breaking callers. Rust code outside the crate can no longer build
  these types with a struct literal or `match` them without a wildcard arm.
  `ScanOptions` gains a builder for that reason:
  `ScanOptions::new().detail(DetailLevel::Full).sections([Section::Cpu])`.
  The JSON contract and the TypeScript API are unchanged.

### Fixed

- A Linux scan could stall for up to a second at any detail level. The board
  section read the `SecureBoot` EFI variable, and efivarfs answers every read
  with a UEFI runtime-services call; on an AMI desktop board one read in about
  sixty took a full second. On x86 the state now comes from the record the
  kernel's EFI stub kept at boot (`/sys/kernel/boot_params`), which costs
  nothing. The EFI variable is read only at `full`, and only where no boot
  record exists.
- Display `resolution` was `0×0` from `scan_blocking` on Linux, and the
  refresh rate was `null` on Linux even inside a Tauri app. sysfs lists the
  modes a connector supports, not the one in use. The current mode and its
  exact refresh rate (`59.94`, not `60`) now come from the kernel's read-only
  DRM mode ioctls. Only lit outputs are asked, so a runtime-suspended GPU is
  never woken. A warning says when `/dev/dri` is not accessible, as over SSH
  without the `video` group.
- `gpu.kind` was `unknown` for every Linux adapter below `capabilities`. It is
  now set from what sysfs publishes: Intel's reserved `0000:00:02.0` address,
  `amdgpu`'s `board_info` (discrete only) and `in1_input` (APUs only), the
  proprietary NVIDIA driver, and hypervisor vendor IDs. Where none of these
  settles it, the answer stays `unknown` rather than a guess.
- iOS builds failed inside `sysinfo`. `libc` 0.2.190 removed iOS constants
  `sysinfo` 0.39 imported
  ([rust-lang/libc#5650](https://github.com/rust-lang/libc/issues/5650)), and
  pinning `libc` to 0.2.189 stopped working once `socket2` 0.6.7, which Tauri
  pulls in, began requiring 0.2.190. `sysinfo` is now 0.40, which builds
  against current `libc`, so iOS apps need no pin.
- `rust-version` claimed 1.82, but `sysinfo` 0.39 requires Rust 1.95, so older
  toolchains failed inside the dependency instead of with a clear MSRV error.
  The declared minimum is now 1.95.
- The npm package accepted any `@tauri-apps/api` from `2.0.0-beta.6` upwards,
  including a future 3.x it was never built against. It now requires `^2.0.0`.
- Safe mode could leak the username through `scan.warnings`. On a Mac without
  Vulkan, the loader warning quoted every path dyld searched, including ones
  under `/Users/<name>/`. The Vulkan loader warning is now a fixed message,
  and in safe mode every warning has the home directory shortened to `~`.

### CI

- The TypeScript types in `guest-js/index.ts` are now checked against the serde
  output of `src/models.rs` instead of being trusted to stay in sync by hand.
  Fully populated fixtures in `tests/contract/` must round-trip through the
  Rust types and type-check against the TypeScript ones, along with a real
  `unsafe` / `full` scan from the Linux runner. A missing, extra or misspelt
  field, a wrong type, or a union member one side lacks fails the `CI` workflow.
- Linux package installs go through `.github/scripts/apt-install.sh`, which
  bounds every attempt with a timeout, retries up to three times, and reports
  apt's last output as an annotation when an attempt fails. Retries bypass the
  Azure Ubuntu mirror, which has served packages at ~40 KB/s, and downloaded
  packages are cached between runs so most runs fetch none. It skips
  recommended packages and the man-db reindex, both dead weight for a build.
  The MSRV job installs nothing at all: `cargo check`
  never links, so a stub `pkg-config` stands in for GTK and WebKit. `actions/checkout`
  and `actions/setup-node` move to v7, off the deprecated Node 20 runtime.
- GPU API detection is now proven on every runner instead of only checked for
  shape, which passed on machines with no adapters at all. Linux runners get
  real Vulkan and OpenCL devices (lavapipe, PoCL) and must report both;
  Windows must report a Direct3D feature level and the Intel macOS runner must
  report Metal. The Apple-silicon runner is a VM without GPU passthrough, where
  `system_profiler` lists no graphics processor, so nothing is expected there.
  The `Tests` workflow also uploads each runner's `safe` / `full` scan.

## [1.0.0-alpha.2]

Mobile reporting, CI that checks every platform the plugin targets, and
token-free publishing.

### Fixed

- `display` was always empty on Android and iOS: monitor enumeration was
  restricted to desktop builds, though the Tauri runtime answers it on mobile
  too. The device screen is now reported with its resolution and scale factor.
- `os.name` reported the handset model on Android (`"Pixel 9 Pro"`) and the
  kernel type on iOS (`"Darwin"`). It is now `"Android"` / `"iOS"`.
- CPU load on Android read as 0% on every core at `full`: apps cannot read
  `/proc/stat` since Android 8, and the failure was swallowed. Load is now
  `null` there with a warning, and the sampling delay is skipped.
- Mobile builds produced two compiler warnings (an unused field and an
  undocumented error variant).

### Documentation

- The mobile notes in the README and [`docs/CONTRACT.md`](docs/CONTRACT.md)
  now describe what Android and iOS actually return, including Vulkan GPU
  enumeration on Android. The `apple-app-store` note is corrected: `sysinfo`
  already avoids sandbox-restricted APIs on iOS, and the feature only matters
  for Mac App Store builds.

### CI

- New `CI` workflow on every push and pull request (Linux runners only):
  `rustfmt`, `clippy -D warnings`, tests, a `cargo publish` dry run, an Android
  type-check, and a build of the TypeScript bindings.
- The manual `Tests` workflow also type-checks Android and iOS.
- Publishing is split into independent crates.io and npm workflows, so one
  registry failing no longer blocks the other. Both still fire on a `v*.*.*`
  tag and can be re-run by hand for a stated version.
- Both registries are published through trusted publishing (OIDC): no
  long-lived registry tokens are stored in the repository, and npm releases
  carry provenance linking each version to the workflow run that built it.
- A `GitHub Release` workflow creates the GitHub Release page for a tag from its
  CHANGELOG section, marked as a pre-release for `-` versions.

### Known limitations

- The Linux and macOS backends have now passed the `Tests` workflow on real
  runners (Ubuntu, Apple silicon and Intel macOS). Android and iOS are
  type-checked in CI but have not been run on a device.

## [1.0.0-alpha.1]

A complete rewrite. The data contract is different in every section; see
[Migrating](#migrating-from-0x) below and the full
[contract reference](docs/CONTRACT.md).

### Added

**Whole-system scans and section selection**

- `getSystemInfo()` returns every section in one call, with `scan` metadata:
  mode, detail level, duration, timestamp, and warnings.
- `sections` restricts a scan to the subsystems you need. Unrequested sections
  are never collected, not merely filtered out of the response.
- `scan.warnings` explains every `null`: which probe failed, and why —
  privileges, a missing tool, an absent device.

**Detail levels** — `detail: "summary" | "capabilities" | "full"`

- `summary` (default) reads only what is essentially free: CPUID, registry and
  `/sys`, firmware tables, totals. No helper processes, no device probes, no
  sampling delay.
- `capabilities` adds device probes — Vulkan, CUDA, HIP, OpenCL — answering
  "what can this machine run".
- `full` adds itemised inventory and live state: per-core breakdowns, memory
  modules, physical disks, adapter models, CPU load, Direct3D feature levels.
- `scan.detail` is echoed back, so a `null` from _"you didn't ask"_ is always
  distinguishable from a `null` from _"it failed"_.

**Safe and unsafe scan modes** — `mode: "safe" | "unsafe"`

- Safe (default) returns hardware capabilities only. Serial numbers, MAC
  addresses, IP addresses, SMBIOS UUID, machine ID, hostname and username are
  all `null`.
- Unsafe returns them, and requires the host application to opt in with
  `Builder::new().allow_unsafe_scan(true)`. A frontend cannot enable it alone,
  and a request without the opt-in fails rather than silently downgrading.

**New sections** — `storage`, `network`, `display`, `battery`, `board`

- Physical drives and mounted volumes, network interfaces with traffic
  counters, monitors with EDID identity and physical dimensions, battery health
  against design capacity, and motherboard/BIOS/chassis/system identity.

**Compute runtime detection**

- HIP/ROCm: `hip`, `rocmVersion`, `gfxArchitecture`. On Linux this reads the
  `amdkfd` kernel topology — no `rocminfo` or `rocm-smi` process, and no
  dependency on ROCm's userspace being on `PATH`.
- Vulkan enumeration through the loader, contributing driver versions, device
  classes and true heap sizes on all platforms.
- CUDA version and compute capability.
- Direct3D feature levels on Windows.

**Other**

- `scan_blocking()` runs a scan without a Tauri application, for CLI tools and
  tests.
- `cargo run --example dump` prints a full scan as JSON.
- A runnable demo app under `examples/demo`.
- Cargo features `vulkan`, `battery` and `opencl`, all default-on and all
  loaded at runtime — nothing links against Vulkan or OpenCL at build time.

### Changed

- **Breaking:** `getCpuInfo()` returns `Cpu[]`, one entry per physical package,
  instead of a single object.
- **Breaking:** `getGpuInfo()` returns `Gpu[]` — every adapter, not just the
  first one enumerated.
- **Breaking:** `getRamInfo()` is now `getMemoryInfo()` and returns totals, swap,
  slot counts and a DIMM inventory instead of `{ sizeMb }`.
- **Breaking:** `gpu.supportsCuda` / `supportsVulkan` are now `gpu.api.cuda` /
  `gpu.api.vulkan`, with versions alongside.
- **Breaking:** permission identifiers are now `hwinfo:allow-get-*-info`, or
  `hwinfo:default` for all of them.
- **Breaking:** unknown values are `null` rather than `0` or `"Unknown"`.
  Check for `null` where you previously checked for a zero value.
- `maxFrequency` now reports the highest clock either advertised _or observed_.
  No OS reliably publishes a turbo ceiling — Windows and CPUID both hand back
  the base clock — and `baseFrequency` carries the nominal value separately.

### Performance

- Windows reaches WMI through COM directly instead of spawning PowerShell:
  roughly two orders of magnitude faster, and no console window flashes in a
  packaged app.
- Linux uses no helper binaries at all. SMBIOS is parsed from
  `/sys/firmware/dmi/entries` instead of shelling to `dmidecode`, device names
  come from the `pci.ids` database `lspci` itself reads, and virtualisation and
  container detection run off `/proc` and `/sys` instead of
  `systemd-detect-virt`.
- macOS uses `sysctlbyname` instead of spawning `sysctl` and `sw_vers`, Core
  Graphics for displays, and `hw.model` for machine identity. A safe summary
  scan spawns no processes at all, where it previously spawned four.
- WMI connections are reused per namespace for the life of the thread rather
  than reopened per query.
- `Win32_NetworkAdapter`, the slowest class the Windows backend touches, moved
  to the `full` tier and gained a provider-side filter.

On a Core i7-13620H laptop with hybrid Intel/NVIDIA graphics, `capabilities`
costs roughly 1.5× a `summary` scan and `full` roughly 4×. Version 0.2.3 had no
equivalent to `summary` — it always did the equivalent of `full`.

Absolute times are not worth quoting: they swing several-fold with whether the
platform's data providers are already warm. A `summary` scan on the same
machine ranged from ~250 ms to ~2 s across runs, purely from WMI cold-start.
On a laptop with switchable graphics, `full` is additionally dominated by
waking the discrete GPU to read its Direct3D feature level.

### Fixed

- `mobile.rs` did not compile: it assigned `"Unavailable".into()` to a `u32`
  and constructed `GpuInfo` without all its fields. Mobile now runs the
  portable collectors and reports what is missing, instead of returning
  placeholder values.
- The `windows` crate was an unconditional dependency, pulling Windows bindings
  into Linux and macOS builds. It is now target-gated.
- GPU VRAM above 4 GiB was wrong on Windows: `Win32_VideoController::AdapterRAM`
  is a `uint32` and wraps. VRAM now comes from DXGI.
- Only the first GPU was ever enumerated. All adapters are now returned.
- `supportsCuda` was inferred from the model name containing `"RTX"` or
  `"GTX"`, and `supportsVulkan` from a DLL existing on disk. Both are now real
  probes.
- `opencl` was hardcoded — `true` on macOS, `false` everywhere else. It now
  loads the ICD loader and calls `clGetPlatformIDs`.
- Memory form factors were decoded on Windows with the SMBIOS table rather than
  the CIM one WMI actually uses, labelling every laptop's SODIMMs as `RIMM`.
- Firmware placeholder strings (`"To Be Filled By O.E.M."`, `"Default string"`,
  `"No Asset Tag"`, `"Tag 12345"`, runs of zeroes) are now normalised to `null`
  instead of surfacing as data.
- `starship-battery` was excluded from iOS, which its Darwin backend supports.
  It is now enabled there; only Android, which has no backend, is excluded.

### Documentation

- Every public item is documented, enforced by `#![warn(missing_docs)]`.
- [`docs/CONTRACT.md`](docs/CONTRACT.md) is a complete field reference: type,
  required detail level and scan mode, and per-platform availability.
- The README covers detail levels, scan modes, platform behaviour and
  migration.

### Known limitations

- Only Windows has been executed against real hardware. The Linux and macOS
  backends type-check and their pure parsing is unit-tested, but they have not
  been run.
- `gpu.api.hipVersion` and `openglVersion` are reserved and always `null`.
- `gfxArchitecture` is Linux-only; Windows has no unprivileged equivalent of
  the `amdkfd` topology.
- CPU temperature needs elevation on Windows and is frequently unavailable
  regardless, because it reports an ACPI thermal zone rather than the die.
- Shipping to the iOS App Store needs `sysinfo`'s `apple-app-store` feature,
  which is not yet exposed here.

### Migrating from 0.x

| Before                                | Now                                              |
| ------------------------------------- | ------------------------------------------------ |
| `getCpuInfo() → CpuInfo`              | `getCpuInfo() → Cpu[]`                           |
| `getGpuInfo() → GpuInfo`              | `getGpuInfo() → Gpu[]`                           |
| `getRamInfo() → { sizeMb }`           | `getMemoryInfo() → Memory`                       |
| `getOsInfo() → { name, version }`     | `getOsInfo() → Os`                               |
| `gpu.supportsCuda` / `supportsVulkan` | `gpu.api.cuda` / `gpu.api.vulkan`                |
| `hwinfo:allow-cpu-info`               | `hwinfo:allow-get-cpu-info`, or `hwinfo:default` |
| —                                     | `getSystemInfo()` for everything at once         |

The default `detail: "summary"` deliberately omits per-core, per-DIMM and
per-disk detail along with the GPU API probes. Pass `{ detail: "full" }` for
everything the plugin can find.

## [0.2.3]

Fixes for GPU detail output on Linux.

## [0.2.2]

Updated the CPU info retrieval method for Windows.
