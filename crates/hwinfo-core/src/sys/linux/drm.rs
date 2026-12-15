//! The current mode of a display, from the kernel's DRM mode-setting API.
//!
//! sysfs lists every mode a connector supports, but not the one in use. That
//! lives on the CRTC driving the connector, which only the mode ioctls expose:
//! connector → encoder → CRTC → mode. All three are read-only getters that
//! need neither DRM master nor `CAP_SYS_ADMIN`, and the whole walk costs about
//! 0.1 ms.
//!
//! Two things keep it cheap and side-effect free:
//!
//! - Only connectors sysfs already reports as connected *and* enabled are
//!   queried, so the device is being scanned out and is awake. Opening the DRM
//!   node of a runtime-suspended adapter would wake it.
//! - `GETCONNECTOR` is asked for one mode slot instead of zero. Zero is how a
//!   DRM master requests a forced re-probe of the sink, which means DDC reads
//!   that take tens of milliseconds. With a slot offered the kernel only
//!   reports what it already knows.

// Off the generic-`_IOC` architectures only the tests use the mode decoding.
#![cfg_attr(
    not(any(
        target_arch = "x86",
        target_arch = "x86_64",
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv64",
        target_arch = "loongarch64",
        target_arch = "s390x"
    )),
    allow(dead_code)
)]

use std::path::Path;

/// The mode a CRTC is currently scanning out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurrentMode {
    pub width: u32,
    pub height: u32,
    /// Exact rate from the pixel clock and timings, to two decimals
    /// (59.94, not the 60 the mode's rounded `vrefresh` field claims).
    pub refresh_rate_hz: Option<f64>,
}

/// `struct drm_mode_modeinfo` from `include/uapi/drm/drm_mode.h`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync_start: u16,
    hsync_end: u16,
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync_start: u16,
    vsync_end: u16,
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
    kind: u32,
    name: [u8; 32],
}

/// `struct drm_mode_get_connector`.
#[repr(C)]
#[derive(Default)]
struct GetConnector {
    encoders_ptr: u64,
    modes_ptr: u64,
    props_ptr: u64,
    prop_values_ptr: u64,
    count_modes: u32,
    count_props: u32,
    count_encoders: u32,
    encoder_id: u32,
    connector_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: u32,
    mm_width: u32,
    mm_height: u32,
    subpixel: u32,
    pad: u32,
}

/// `struct drm_mode_get_encoder`.
#[repr(C)]
#[derive(Default)]
struct GetEncoder {
    encoder_id: u32,
    encoder_type: u32,
    crtc_id: u32,
    possible_crtcs: u32,
    possible_clones: u32,
}

/// `struct drm_mode_crtc`.
#[repr(C)]
#[derive(Default)]
struct GetCrtc {
    set_connectors_ptr: u64,
    count_connectors: u32,
    crtc_id: u32,
    fb_id: u32,
    x: u32,
    y: u32,
    gamma_size: u32,
    mode_valid: u32,
    mode: ModeInfo,
}

const _: () = {
    assert!(std::mem::size_of::<ModeInfo>() == 68);
    assert!(std::mem::size_of::<GetConnector>() == 80);
    assert!(std::mem::size_of::<GetEncoder>() == 20);
    assert!(std::mem::size_of::<GetCrtc>() == 104);
};

const DRM_MODE_FLAG_INTERLACE: u32 = 1 << 4;
const DRM_MODE_FLAG_DBLSCAN: u32 = 1 << 5;

/// The architectures whose `_IOC` layout is the generic one. PowerPC, MIPS,
/// SPARC and Alpha lay it out differently and are left out rather than
/// guessed at; their displays keep a `null` current mode.
#[cfg(any(
    target_arch = "x86",
    target_arch = "x86_64",
    target_arch = "arm",
    target_arch = "aarch64",
    target_arch = "riscv64",
    target_arch = "loongarch64",
    target_arch = "s390x"
))]
mod ioctl {
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    use super::{from_mode, CurrentMode, GetConnector, GetCrtc, GetEncoder, ModeInfo};

    /// `DRM_IOWR(nr, T)`.
    const fn drm_iowr<T>(nr: u64) -> u64 {
        const IOC_READ_WRITE: u64 = 3;
        const DRM_IOCTL_BASE: u64 = b'd' as u64;
        (IOC_READ_WRITE << 30)
            | ((std::mem::size_of::<T>() as u64) << 16)
            | (DRM_IOCTL_BASE << 8)
            | nr
    }

    pub fn current_mode(card: &Path, connector_id: u32) -> Option<CurrentMode> {
        // Read-only is enough for the getters, and never makes this process
        // DRM master on a seat that has no compositor holding it.
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(card)
            .ok()?;

        let mut slot = ModeInfo::default();
        let mut connector = GetConnector {
            connector_id,
            count_modes: 1,
            modes_ptr: &mut slot as *mut ModeInfo as u64,
            ..Default::default()
        };
        call(&file, drm_iowr::<GetConnector>(0xA7), &mut connector)?;
        if connector.encoder_id == 0 {
            return None;
        }

        let mut encoder = GetEncoder {
            encoder_id: connector.encoder_id,
            ..Default::default()
        };
        call(&file, drm_iowr::<GetEncoder>(0xA6), &mut encoder)?;
        if encoder.crtc_id == 0 {
            return None;
        }

        let mut crtc = GetCrtc {
            crtc_id: encoder.crtc_id,
            ..Default::default()
        };
        call(&file, drm_iowr::<GetCrtc>(0xA1), &mut crtc)?;
        if crtc.mode_valid == 0 {
            return None;
        }

        from_mode(&crtc.mode)
    }

    fn call<T>(file: &File, request: u64, arg: &mut T) -> Option<()> {
        // SAFETY: `arg` is a live, exclusively borrowed `#[repr(C)]` struct
        // whose size is encoded in `request`, so the kernel reads and writes
        // exactly that struct. The only pointer field ever set (`modes_ptr`)
        // points at a `ModeInfo` that outlives the call and has room for the
        // one mode `count_modes` offers.
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), request as _, arg as *mut T) };
        (rc == 0).then_some(())
    }
}

/// Look up the mode connector `connector_id` on `card` (a `/dev/dri/cardN`
/// path) is currently showing. `None` when the device cannot be opened by
/// this user or the connector has no active CRTC (a display switched off in
/// the compositor).
pub fn current_mode(card: &Path, connector_id: u32) -> Option<CurrentMode> {
    #[cfg(any(
        target_arch = "x86",
        target_arch = "x86_64",
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv64",
        target_arch = "loongarch64",
        target_arch = "s390x"
    ))]
    return ioctl::current_mode(card, connector_id);

    #[cfg(not(any(
        target_arch = "x86",
        target_arch = "x86_64",
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv64",
        target_arch = "loongarch64",
        target_arch = "s390x"
    )))]
    {
        let _ = (card, connector_id);
        None
    }
}

fn from_mode(mode: &ModeInfo) -> Option<CurrentMode> {
    if mode.hdisplay == 0 || mode.vdisplay == 0 {
        return None;
    }
    Some(CurrentMode {
        width: u32::from(mode.hdisplay),
        height: u32::from(mode.vdisplay),
        refresh_rate_hz: exact_refresh(mode),
    })
}

/// The kernel's `drm_mode_vrefresh()`, without its rounding to whole hertz.
fn exact_refresh(mode: &ModeInfo) -> Option<f64> {
    if mode.clock == 0 || mode.htotal == 0 || mode.vtotal == 0 {
        return None;
    }
    let mut hz = f64::from(mode.clock) * 1000.0 / (f64::from(mode.htotal) * f64::from(mode.vtotal));
    if mode.flags & DRM_MODE_FLAG_INTERLACE != 0 {
        hz *= 2.0;
    }
    if mode.flags & DRM_MODE_FLAG_DBLSCAN != 0 {
        hz /= 2.0;
    }
    if mode.vscan > 1 {
        hz /= f64::from(mode.vscan);
    }
    Some((hz * 100.0).round() / 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(clock: u32, h: (u16, u16), v: (u16, u16)) -> ModeInfo {
        ModeInfo {
            clock,
            hdisplay: h.0,
            htotal: h.1,
            vdisplay: v.0,
            vtotal: v.1,
            ..Default::default()
        }
    }

    #[test]
    fn refresh_comes_from_timings_not_the_rounded_field() {
        // CEA-861 1080p at 59.94 Hz: 148.35 MHz over 2200 × 1125.
        let m = mode(148_352, (1920, 2200), (1080, 1125));
        assert_eq!(exact_refresh(&m), Some(59.94));

        // A Gigabyte M34WQ at 3440×1440 @ 144 Hz (amdgpu): 144.001 Hz exactly.
        let m = mode(772_420, (3440, 3600), (1440, 1490));
        let current = from_mode(&m).expect("a valid mode");
        assert_eq!((current.width, current.height), (3440, 1440));
        assert_eq!(current.refresh_rate_hz, Some(144.0));
    }

    #[test]
    fn interlaced_and_doublescan_modes_scale_the_rate() {
        let mut m = mode(74_250, (1920, 2200), (1080, 1125));
        m.flags = DRM_MODE_FLAG_INTERLACE;
        assert_eq!(exact_refresh(&m), Some(60.0));

        let mut m = mode(25_175, (640, 800), (480, 525));
        m.flags = DRM_MODE_FLAG_DBLSCAN;
        assert_eq!(exact_refresh(&m), Some(29.97));
    }

    #[test]
    fn empty_timings_are_not_a_mode() {
        assert_eq!(exact_refresh(&ModeInfo::default()), None);
        assert_eq!(from_mode(&ModeInfo::default()), None);
    }
}
