# hwinfo-core

Fast, cross-platform hardware and system inspection for Rust: CPU, GPU, memory,
storage, network, displays, batteries, motherboard and OS, on Windows, Linux,
macOS, Android and iOS.

It is the detection engine behind
[`tauri-plugin-hwinfo`](https://crates.io/crates/tauri-plugin-hwinfo), without
Tauri: a small dependency tree for CLI tools, services and anything else that
needs to know what it is running on.

```toml
[dependencies]
hwinfo-core = "1"
```

```rust
use hwinfo_core::{DetailLevel, ScanOptions, Section};

let info = hwinfo_core::scan_blocking(
    ScanOptions::new()
        .detail(DetailLevel::Summary)
        .sections([Section::Cpu, Section::Gpu, Section::Memory]),
);

for gpu in info.gpu.unwrap_or_default() {
    println!("{} ({:?})", gpu.model, gpu.kind);
}
for warning in &info.scan.warnings {
    eprintln!("note: {warning}");
}
```

Try it against your own machine:

```bash
cargo run --example dump -- full unsafe
```

## How it behaves

- **Nothing fails outright.** A source that cannot be read leaves its fields
  `None` and says why in `scan.warnings`. `None` never means zero.
- **Safe by default.** `ScanMode::Safe` reports capabilities but no per-unit
  identifiers (serial numbers, MAC addresses, UUIDs, hostname).
  `ScanMode::Unsafe` includes them.
- **Effort is opt-in.** `DetailLevel::Summary` reads only what is cheap: no
  process spawns, no firmware calls, nothing that wakes a sleeping GPU.
  `Capabilities` adds GPU API probes (Vulkan, CUDA, HIP, OpenCL, Direct3D,
  Metal); `Full` adds per-core load, DIMM and physical-disk inventory.
- **No helper binaries on Linux.** Everything comes from `/proc`, `/sys` and
  the kernel's own interfaces.

## Features

| Feature   | Default | What it adds |
| --------- | ------- | ------------ |
| `vulkan`  | on      | GPU enumeration through the Vulkan loader, loaded at runtime: driver versions, device classes, heap sizes. |
| `battery` | on      | Battery and power-supply reporting. |
| `opencl`  | on      | Whether an OpenCL platform is registered, via the ICD loader at runtime. |
| `opengl`  | on      | The OpenGL version each adapter offers, via EGL, CGL or WGL at runtime. |

Every field, what populates it on each platform, and when it is `null` is in
the [contract reference](https://github.com/nikolchaa/tauri-plugin-hwinfo/blob/main/docs/CONTRACT.md).

## License

MIT
