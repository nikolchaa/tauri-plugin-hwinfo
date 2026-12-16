use sysinfo::System;

use super::{clean, clean_opt, Ctx};
use crate::models::*;
use crate::sys;

pub fn collect(ctx: &mut Ctx) -> Os {
    let native = sys::os(ctx);
    let mobile = cfg!(any(target_os = "android", target_os = "ios"));
    // `os_info` spawns helper processes on Linux and macOS, so it is only
    // asked when the backend has no version, or on mobile for the OS name.
    let info = (mobile || native.version.is_none()).then(os_info::get);

    let family = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        std::env::consts::OS
    };

    let version = native
        .version
        .clone()
        .or_else(|| info.as_ref().and_then(|i| clean(i.version().to_string())))
        .or_else(|| clean_opt(System::os_version().ok()))
        .unwrap_or_else(|| "Unknown".into());
    let os_type = || info.as_ref().and_then(|i| clean(i.os_type().to_string()));

    // On mobile `sysinfo` answers with the wrong thing entirely: the handset
    // model (`ro.product.model`) on Android and the kernel type ("Darwin") on
    // iOS. `os_info` names the OS itself there.
    let name = if mobile {
        os_type()
    } else {
        clean_opt(System::name().ok()).or_else(os_type)
    };

    Os {
        name: name.unwrap_or_else(|| family.to_string()),
        family: family.to_string(),
        version,
        long_version: native
            .long_version
            .or_else(|| clean_opt(System::long_os_version().ok())),
        kernel_version: native
            .kernel_version
            .or_else(|| clean_opt(System::kernel_version().ok())),
        build: native.build,
        edition: native
            .edition
            .or_else(|| info.as_ref().and_then(|i| clean_opt(i.edition()))),
        codename: native
            .codename
            .or_else(|| info.as_ref().and_then(|i| clean_opt(i.codename()))),
        distribution_id: clean(System::distribution_id()),
        architecture: System::cpu_arch(),
        uptime_secs: System::uptime().unwrap_or(0),
        boot_time_secs: System::boot_time().unwrap_or(0),
        virtualization: native.virtualization,
        hostname: ctx.redact(clean_opt(System::host_name().ok())),
        machine_id: ctx.redact(native.machine_id),
        user: ctx.redact(native.user),
    }
}
