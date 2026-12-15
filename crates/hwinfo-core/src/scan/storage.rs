use sysinfo::Disks;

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

    let mounted = match Disks::new_with_refreshed_list() {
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

/// Where each mount point's filesystem identity comes from.
enum FilesystemIds {
    /// Linux and Android: the superblock device of each mount, from
    /// `/proc/self/mountinfo`. `sysinfo`'s `Disk::id` is `st_dev` there, which
    /// btrfs makes different for every subvolume of the same filesystem, so it
    /// would split exactly the mounts this field exists to group.
    #[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
    MountInfo(std::collections::HashMap<String, String>),
    /// Elsewhere `Disk::id` is the right key: the device ID of the mounted
    /// filesystem on macOS and iOS, the volume serial number on Windows.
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

/// Mount point → superblock device (`"0:38"`), one entry per mount point.
///
/// Each `/proc/self/mountinfo` line reads `id parent major:minor root
/// mount-point options ...`. Where mounts are stacked on the same point the
/// last line is the visible one, so later lines win.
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

/// Undo the kernel's octal escaping of space, tab, newline and backslash
/// (`\040`, `\011`, `\012`, `\134`) in mount paths.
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

    // Abridged from a Fedora machine: `/` and `/home` are subvolumes of one
    // btrfs filesystem, `/boot` is a separate ext4 partition.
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
        // Not an escape: fewer than three octal digits follow.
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
