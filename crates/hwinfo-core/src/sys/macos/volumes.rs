//! Mounted volumes from `getfsstat`, with Core Foundation asked only for what
//! the mount table lacks. `sysinfo` also asks for the "important usage"
//! capacity, which computes purgeable space and takes tens of milliseconds per
//! volume, hidden ones included.

use std::ffi::{c_void, CStr};
use std::os::unix::fs::MetadataExt;

use super::iokit::{CFTypeRef, Cf};

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(
        alloc: CFTypeRef,
        path: *const u8,
        len: isize,
        is_directory: u8,
    ) -> CFTypeRef;
    fn CFURLCopyResourcePropertiesForKeys(
        url: CFTypeRef,
        keys: CFTypeRef,
        error: *mut *const c_void,
    ) -> CFTypeRef;
    static kCFURLVolumeNameKey: CFTypeRef;
    static kCFURLVolumeIsBrowsableKey: CFTypeRef;
    static kCFURLVolumeIsLocalKey: CFTypeRef;
    static kCFURLVolumeIsEjectableKey: CFTypeRef;
    static kCFURLVolumeIsRemovableKey: CFTypeRef;
    static kCFURLVolumeIsInternalKey: CFTypeRef;
}

pub struct Mounted {
    pub mount_point: String,
    pub name: Option<String>,
    pub file_system: String,
    pub total: u64,
    pub available: u64,
    pub is_removable: bool,
    pub is_read_only: bool,
    pub device: Option<u64>,
}

pub fn list() -> Option<Vec<Mounted>> {
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count < 1 {
        return None;
    }
    let mut table: Vec<libc::statfs> = Vec::with_capacity(count as usize);
    let size = count * std::mem::size_of::<libc::statfs>() as i32;
    let count = unsafe { libc::getfsstat(table.as_mut_ptr(), size, libc::MNT_NOWAIT) };
    if count < 1 {
        return None;
    }
    unsafe { table.set_len(count as usize) };

    let keys = unsafe {
        [
            kCFURLVolumeNameKey,
            kCFURLVolumeIsBrowsableKey,
            kCFURLVolumeIsLocalKey,
            kCFURLVolumeIsEjectableKey,
            kCFURLVolumeIsRemovableKey,
            kCFURLVolumeIsInternalKey,
        ]
    };
    let requested = Cf::array_of(&keys)?;

    Some(
        table
            .iter()
            .filter(|fs| fs.f_flags & libc::MNT_LOCAL as u32 != 0)
            .filter_map(|fs| {
                let path = unsafe { CStr::from_ptr(fs.f_mntonname.as_ptr()) };
                let url = Cf::owned(unsafe {
                    CFURLCreateFromFileSystemRepresentation(
                        std::ptr::null(),
                        path.as_ptr().cast(),
                        path.to_bytes().len() as isize,
                        1,
                    )
                })?;
                let properties = Cf::owned(unsafe {
                    CFURLCopyResourcePropertiesForKeys(
                        url.as_ptr(),
                        requested.as_ptr(),
                        std::ptr::null_mut(),
                    )
                })?;
                let flag = |key: CFTypeRef| properties.lookup(key).and_then(|v| v.flag());
                // Snapshots and hidden system volumes are not shown in Finder.
                if flag(keys[1]) != Some(true) || flag(keys[2]) == Some(false) {
                    return None;
                }

                let block = u64::from(fs.f_bsize);
                let mount_point = path.to_string_lossy().into_owned();
                Some(Mounted {
                    name: Some(properties.lookup(keys[0])?.text()?),
                    file_system: unsafe { CStr::from_ptr(fs.f_fstypename.as_ptr()) }
                        .to_string_lossy()
                        .into_owned(),
                    total: fs.f_blocks * block,
                    available: fs.f_bavail * block,
                    is_removable: flag(keys[3]) == Some(true)
                        || flag(keys[4]) == Some(true)
                        || flag(keys[5]) != Some(true),
                    is_read_only: fs.f_flags & libc::MNT_RDONLY as u32 != 0,
                    device: std::fs::metadata(&mount_point).ok().map(|m| m.dev()),
                    mount_point,
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use sysinfo::{DiskRefreshKind, Disks};

    /// The same volumes as `sysinfo`, but free space without purgeable data.
    #[test]
    fn volumes_match_sysinfo() {
        let ours = super::list().expect("getfsstat");
        let theirs =
            Disks::new_with_refreshed_list_specifics(DiskRefreshKind::nothing().with_storage())
                .unwrap();
        let mut differences = Vec::new();
        for disk in theirs.iter() {
            let mount = disk.mount_point().to_string_lossy();
            let Some(v) = ours.iter().find(|v| v.mount_point == mount) else {
                differences.push(format!("{mount} is missing"));
                continue;
            };
            let name = disk.name().to_string_lossy();
            if v.name.as_deref() != Some(&*name) {
                differences.push(format!("{mount} name: {name:?} against {:?}", v.name));
            }
            if v.file_system != disk.file_system().to_string_lossy() {
                differences.push(format!("{mount} file system"));
            }
            if v.total != disk.total_space() {
                differences.push(format!(
                    "{mount} total: {} against {}",
                    disk.total_space(),
                    v.total
                ));
            }
            if v.is_removable != disk.is_removable() || v.is_read_only != disk.is_read_only() {
                differences.push(format!("{mount} flags"));
            }
            if v.device != disk.id() {
                differences.push(format!("{mount} device"));
            }
            if v.available > disk.available_space() {
                differences.push(format!("{mount} reports more free space than sysinfo"));
            }
        }
        if ours.len() != theirs.len() {
            differences.push(format!("{} volumes against {}", ours.len(), theirs.len()));
        }
        assert!(differences.is_empty(), "\n{}", differences.join("\n"));
    }
}
