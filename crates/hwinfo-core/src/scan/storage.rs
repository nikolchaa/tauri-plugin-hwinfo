use sysinfo::{DiskRefreshKind, Disks};

use super::{clean, to_mb, Ctx};
use crate::models::*;
use crate::sys;

pub fn collect(ctx: &mut Ctx) -> Storage {
    // Mounted volumes come free from `sysinfo` and answer the common question
    // - how much space is left. Enumerating the physical drives behind them
    // costs WMI queries or a helper process, so it waits for the full tier.
    let mut disks = sys::disks(ctx);
    if !ctx.mode.is_unsafe() {
        for d in &mut disks {
            d.serial = None;
        }
    }

    #[cfg(target_os = "macos")]
    if let Some(mounted) = sys::volumes::list() {
        let volumes = mounted
            .into_iter()
            .map(|v| Volume {
                filesystem_id: v.device.map(|id| format!("{id:x}")),
                name: v.name.and_then(clean),
                file_system: clean(&v.file_system),
                total_mb: to_mb(v.total),
                available_mb: to_mb(v.available),
                used_mb: to_mb(v.total.saturating_sub(v.available)),
                is_removable: v.is_removable,
                is_read_only: v.is_read_only,
                mount_point: v.mount_point,
            })
            .collect();
        return Storage { disks, volumes };
    }

    // Media kind and I/O counters cost a device query per volume and go unused.
    let mounted =
        match Disks::new_with_refreshed_list_specifics(DiskRefreshKind::nothing().with_storage()) {
            Ok(mounted) => mounted,
            Err(e) => {
                ctx.warn(format!("storage: mounted volumes unavailable: {e}"));
                return Storage {
                    disks,
                    volumes: Vec::new(),
                };
            }
        };
    let filesystems = FilesystemIds::read(ctx);
    let volumes = mounted
        .iter()
        .filter(|d| listed(&d.mount_point().to_string_lossy(), d.total_space()))
        .map(|d| {
            let total = d.total_space();
            let available = d.available_space();
            let mount_point = d.mount_point().to_string_lossy().into_owned();
            Volume {
                filesystem_id: filesystems.of(&mount_point, d.id()),
                mount_point,
                name: clean(d.name().to_string_lossy()),
                file_system: clean(d.file_system().to_string_lossy()),
                total_mb: to_mb(total),
                available_mb: to_mb(available),
                used_mb: to_mb(total.saturating_sub(available)),
                is_removable: d.is_removable(),
                is_read_only: d.is_read_only(),
            }
        })
        .collect();

    Storage { disks, volumes }
}

/// Android mounts every system module under `/apex` and many sizeless pseudo-filesystems.
fn listed(mount_point: &str, total: u64) -> bool {
    if cfg!(target_os = "android") {
        total > 0
            && !mount_point.starts_with("/apex/")
            && !mount_point.starts_with("/bootstrap-apex/")
    } else {
        true
    }
}

enum FilesystemIds {
    // Not `Disk::id` on Linux: that's `st_dev`, which btrfs makes different
    // for every subvolume of the same filesystem.
    #[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
    MountInfo(std::collections::HashMap<String, String>),
    #[cfg_attr(any(target_os = "linux", target_os = "android"), allow(dead_code))]
    DiskId,
}

impl FilesystemIds {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn read(ctx: &mut Ctx) -> Self {
        match std::fs::read_to_string("/proc/self/mountinfo") {
            Ok(text) => Self::MountInfo(mountinfo_devices(&text)),
            Err(e) => {
                ctx.warn(format!(
                    "storage: /proc/self/mountinfo is unreadable ({e}); volumes carry no filesystemId"
                ));
                Self::MountInfo(std::collections::HashMap::new())
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    fn read(_ctx: &mut Ctx) -> Self {
        Self::DiskId
    }

    fn of(&self, mount_point: &str, disk_id: Option<u64>) -> Option<String> {
        match self {
            Self::MountInfo(devices) => devices.get(mount_point).cloned(),
            Self::DiskId => disk_id.map(|id| format!("{id:x}")),
        }
    }
}

/// Mount point → superblock device. Stacked mounts: the last line is the visible one.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "android", test)),
    allow(dead_code)
)]
fn mountinfo_devices(text: &str) -> std::collections::HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let device = fields.nth(2)?;
            let mount_point = fields.nth(1)?;
            device
                .contains(':')
                .then(|| (unescape_mount_path(mount_point), device.to_string()))
        })
        .collect()
}

/// Undo the kernel's octal escapes (`\040` for a space) in mount paths.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "android", test)),
    allow(dead_code)
)]
fn unescape_mount_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = bytes
            .get(i + 1..i + 4)
            .filter(|d| bytes[i] == b'\\' && d.iter().all(|b| (b'0'..=b'7').contains(b)));
        match octal {
            Some(digits) => {
                let value = digits
                    .iter()
                    .fold(0u32, |acc, b| acc * 8 + u32::from(b - b'0'));
                out.push(value as u8);
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEDORA: &str = "\
65 1 0:38 /root / rw,relatime shared:1 - btrfs /dev/nvme1n1p3 rw,subvol=/root
93 65 0:38 /home /home rw,relatime shared:47 - btrfs /dev/nvme1n1p3 rw,subvol=/home
96 65 259:6 / /boot rw,relatime shared:49 - ext4 /dev/nvme1n1p2 rw
";

    #[test]
    fn btrfs_subvolumes_share_one_filesystem_id() {
        let devices = mountinfo_devices(FEDORA);
        assert_eq!(devices.get("/").map(String::as_str), Some("0:38"));
        assert_eq!(devices.get("/home"), devices.get("/"));
        assert_eq!(devices.get("/boot").map(String::as_str), Some("259:6"));
    }

    #[test]
    fn stacked_mounts_keep_the_visible_one() {
        let text = "\
40 1 8:1 / /mnt rw - ext4 /dev/sda1 rw
41 40 0:50 / /mnt rw - tmpfs tmpfs rw
";
        assert_eq!(
            mountinfo_devices(text).get("/mnt").map(String::as_str),
            Some("0:50")
        );
    }

    #[test]
    fn escaped_mount_paths_are_decoded() {
        assert_eq!(unescape_mount_path("/media/My\\040Disk"), "/media/My Disk");
        assert_eq!(unescape_mount_path("/a\\011b\\134c"), "/a\tb\\c");
        assert_eq!(unescape_mount_path("/odd\\04"), "/odd\\04");
    }

    #[test]
    fn disk_ids_are_used_where_mountinfo_is_not() {
        assert_eq!(
            FilesystemIds::DiskId.of("/", Some(0x1000004)),
            Some("1000004".into())
        );
        assert_eq!(FilesystemIds::DiskId.of("/", None), None);
    }
}
