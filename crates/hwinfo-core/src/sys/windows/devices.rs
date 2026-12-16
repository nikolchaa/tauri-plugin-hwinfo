//! Display adapter drivers, read from each present device's driver key through
//! the configuration manager. This is where `Win32_VideoController` gets its
//! driver version and date from.

use windows::core::{w, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_Registry_PropertyW, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW,
    CM_Locate_DevNodeW, CM_Open_DevNode_Key, RegDisposition_OpenExisting, CM_DRP_ADDRESS,
    CM_DRP_BUSNUMBER, CM_GETIDLIST_FILTER_CLASS, CM_GETIDLIST_FILTER_PRESENT,
    CM_LOCATE_DEVNODE_NORMAL, CM_REGISTRY_SOFTWARE, CR_SUCCESS,
};
use windows::Win32::System::Registry::{HKEY, KEY_READ};

use super::registry;

pub struct Driver {
    /// Device instance ID, e.g. `PCI\VEN_1002&DEV_73DF&SUBSYS_...\4&...`.
    pub instance: String,
    pub version: Option<String>,
    /// `YYYY-MM-DD`.
    pub date: Option<String>,
    pub provider: Option<String>,
    /// `0000:0a:00.0`, from the bus number and the device/function address.
    pub pci_bus: Option<String>,
}

pub fn display_adapters() -> Vec<Driver> {
    let filter = w!("{4d36e968-e325-11ce-bfc1-08002be10318}");
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;

    let mut len = 0u32;
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut len, filter, flags) } != CR_SUCCESS || len == 0 {
        return Vec::new();
    }
    let mut ids = vec![0u16; len as usize];
    if unsafe { CM_Get_Device_ID_ListW(filter, &mut ids, flags) } != CR_SUCCESS {
        return Vec::new();
    }

    ids.split(|&c| c == 0)
        .filter(|id| !id.is_empty())
        .filter_map(|id| {
            let wide: Vec<u16> = id.iter().copied().chain(std::iter::once(0)).collect();
            let mut node = 0u32;
            let located = unsafe {
                CM_Locate_DevNodeW(&mut node, PCWSTR(wide.as_ptr()), CM_LOCATE_DEVNODE_NORMAL)
            };
            if located != CR_SUCCESS {
                return None;
            }

            let mut key = HKEY::default();
            let opened = unsafe {
                CM_Open_DevNode_Key(
                    node,
                    KEY_READ.0,
                    0,
                    RegDisposition_OpenExisting,
                    &mut key,
                    CM_REGISTRY_SOFTWARE,
                )
            };
            let instance = String::from_utf16_lossy(id);
            let pci_bus = instance
                .starts_with("PCI\\")
                .then(|| {
                    let bus = dword_property(node, CM_DRP_BUSNUMBER)?;
                    let address = dword_property(node, CM_DRP_ADDRESS)?;
                    Some(format!(
                        "0000:{bus:02x}:{:02x}.{:x}",
                        address >> 16,
                        address & 0xFFFF
                    ))
                })
                .flatten();
            if opened != CR_SUCCESS {
                return Some(Driver {
                    instance,
                    version: None,
                    date: None,
                    provider: None,
                    pci_bus,
                });
            }

            let driver = Driver {
                instance,
                version: registry::key_string(key, "DriverVersion"),
                date: registry::key_string(key, "DriverDate")
                    .as_deref()
                    .and_then(driver_date),
                provider: registry::key_string(key, "ProviderName"),
                pci_bus,
            };
            registry::close(key);
            Some(driver)
        })
        .collect()
}

fn dword_property(node: u32, property: u32) -> Option<u32> {
    let mut value = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            node,
            property,
            None,
            Some(std::ptr::from_mut(&mut value).cast()),
            &mut len,
            0,
        )
    };
    (status == CR_SUCCESS).then_some(value)
}

/// Driver keys store the date as `M-D-YYYY`.
fn driver_date(raw: &str) -> Option<String> {
    let mut parts = raw.trim().split('-').map(|p| p.parse::<u32>().ok());
    let (month, day, year) = (parts.next()??, parts.next()??, parts.next()??);
    ((1..=12).contains(&month) && (1..=31).contains(&day) && year >= 1980)
        .then(|| format!("{year:04}-{month:02}-{day:02}"))
}

#[cfg(test)]
mod tests {
    use super::driver_date;

    #[test]
    fn driver_dates_become_iso() {
        assert_eq!(driver_date("5-2-2024").as_deref(), Some("2024-05-02"));
        assert_eq!(driver_date("12-31-2023").as_deref(), Some("2023-12-31"));
        assert_eq!(driver_date("2024-05-02"), None);
        assert_eq!(driver_date(""), None);
    }
}
