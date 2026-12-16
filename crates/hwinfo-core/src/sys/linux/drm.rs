//! The current mode of each display, via the read-only DRM mode ioctls
//! (connector → encoder → CRTC); sysfs only lists the modes a connector supports.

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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurrentMode {
    pub width: u32,
    pub height: u32,
    /// From the pixel clock, so 59.94 rather than the rounded 60.
    pub refresh_rate_hz: Option<f64>,
    /// Of the framebuffer being scanned out.
    pub bits_per_pixel: Option<u32>,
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

/// `struct drm_mode_fb_cmd`. Without master or `CAP_SYS_ADMIN` the kernel
/// zeroes only the handle; the format fields still come back.
#[repr(C)]
#[derive(Default)]
struct GetFb {
    fb_id: u32,
    width: u32,
    height: u32,
    pitch: u32,
    bpp: u32,
    depth: u32,
    handle: u32,
}

/// `struct drm_mode_fb_cmd2`, which also covers framebuffers with modifiers
/// that the older call refuses.
#[repr(C)]
#[derive(Default)]
struct GetFb2 {
    fb_id: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    modifier: [u64; 4],
}

/// Bits per pixel of the common scanout formats, by fourcc.
fn format_bits(fourcc: u32) -> Option<u32> {
    Some(match &fourcc.to_le_bytes() {
        b"XR24" | b"AR24" | b"XB24" | b"AB24" | b"RX24" | b"BX24" | b"RA24" | b"BA24" | b"XR30"
        | b"AR30" | b"XB30" | b"AB30" | b"RX30" | b"BX30" | b"RA30" | b"BA30" => 32,
        b"RG24" | b"BG24" => 24,
        b"RG16" | b"BG16" | b"XR15" | b"AR15" => 16,
        b"XR48" | b"XB48" | b"AR48" | b"AB48" | b"XR4H" | b"AR4H" | b"XB4H" | b"AB4H" => 64,
        b"C8  " => 8,
        _ => return None,
    })
}

const _: () = {
    assert!(std::mem::size_of::<GetFb>() == 28);
    assert!(std::mem::size_of::<GetFb2>() == 104);
    assert!(std::mem::size_of::<ModeInfo>() == 68);
    assert!(std::mem::size_of::<GetConnector>() == 80);
    assert!(std::mem::size_of::<GetEncoder>() == 20);
    assert!(std::mem::size_of::<GetCrtc>() == 104);
};

const DRM_MODE_FLAG_INTERLACE: u32 = 1 << 4;
const DRM_MODE_FLAG_DBLSCAN: u32 = 1 << 5;

/// Architectures with the generic `_IOC` layout; others get no current mode.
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

    use super::{
        format_bits, from_mode, CurrentMode, GetConnector, GetCrtc, GetEncoder, GetFb, GetFb2,
        ModeInfo,
    };

    const fn drm_iowr<T>(nr: u64) -> u64 {
        const IOC_READ_WRITE: u64 = 3;
        const DRM_IOCTL_BASE: u64 = b'd' as u64;
        (IOC_READ_WRITE << 30)
            | ((std::mem::size_of::<T>() as u64) << 16)
            | (DRM_IOCTL_BASE << 8)
            | nr
    }

    pub fn current_mode(card: &Path, connector_id: u32) -> Option<CurrentMode> {
        // Read-only, so this never becomes DRM master on a seat with no compositor.
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(card)
            .ok()?;

        let mut slot = ModeInfo::default();
        let mut connector = GetConnector {
            connector_id,
            // Zero would make a DRM master force a slow re-probe of the sink.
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

        let mut mode = from_mode(&crtc.mode)?;
        if crtc.fb_id != 0 {
            mode.bits_per_pixel = framebuffer_bits(&file, crtc.fb_id);
        }
        Some(mode)
    }

    fn framebuffer_bits(file: &File, fb_id: u32) -> Option<u32> {
        let mut fb2 = GetFb2 {
            fb_id,
            ..Default::default()
        };
        if call(file, drm_iowr::<GetFb2>(0xCE), &mut fb2).is_some() {
            if let Some(bits) = format_bits(fb2.pixel_format) {
                return Some(bits);
            }
        }
        let mut fb = GetFb {
            fb_id,
            ..Default::default()
        };
        call(file, drm_iowr::<GetFb>(0xAD), &mut fb)?;
        (fb.bpp > 0).then_some(fb.bpp)
    }

    fn call<T>(file: &File, request: u64, arg: &mut T) -> Option<()> {
        // SAFETY: `arg` is a live `#[repr(C)]` struct of the size encoded in
        // `request`; `modes_ptr`, when set, points at a `ModeInfo` that outlives the call.
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), request as _, arg as *mut T) };
        (rc == 0).then_some(())
    }
}

/// The mode `connector_id` on `card` is showing, if it has an active CRTC.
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
        bits_per_pixel: None,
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
        let m = mode(148_352, (1920, 2200), (1080, 1125));
        assert_eq!(exact_refresh(&m), Some(59.94));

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
    fn scanout_formats_have_their_depth() {
        assert_eq!(format_bits(u32::from_le_bytes(*b"XR30")), Some(32));
        assert_eq!(format_bits(u32::from_le_bytes(*b"RG16")), Some(16));
        assert_eq!(format_bits(u32::from_le_bytes(*b"NV12")), None);
    }

    #[test]
    fn empty_timings_are_not_a_mode() {
        assert_eq!(exact_refresh(&ModeInfo::default()), None);
        assert_eq!(from_mode(&ModeInfo::default()), None);
    }
}
