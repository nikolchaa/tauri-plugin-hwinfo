//! Processor packages, cores and caches from `GetLogicalProcessorInformationEx`,
//! and clocks from the power manager.

use windows::Wdk::System::SystemServices::NtPowerInformation;
use windows::Win32::System::Power::ProcessorInformation;
use windows::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationAll};
use windows::Win32::System::Threading::GetActiveProcessorCount;

const RELATION_CORE: u32 = 0;
const RELATION_CACHE: u32 = 2;
const RELATION_PACKAGE: u32 = 3;

#[derive(Debug, Default)]
pub struct Package {
    /// `(group, mask)` pairs of the logical processors in this package.
    masks: Vec<(u16, u64)>,
    pub cores: u32,
    pub threads: u32,
    pub l2_kb: u32,
    pub l3_kb: u32,
}

impl Package {
    fn holds(&self, masks: &[(u16, u64)]) -> bool {
        masks
            .iter()
            .any(|&(group, mask)| self.masks.iter().any(|&(g, m)| g == group && m & mask != 0))
    }
}

pub fn packages() -> Vec<Package> {
    let mut len = 0u32;
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationAll, None, &mut len) };
    if len == 0 {
        return Vec::new();
    }
    // u64 storage keeps the records 8-byte aligned, as the API expects.
    let mut buffer = vec![0u64; (len as usize).div_ceil(8)];
    let ok = unsafe {
        GetLogicalProcessorInformationEx(RelationAll, Some(buffer.as_mut_ptr().cast()), &mut len)
    };
    if ok.is_err() {
        return Vec::new();
    }
    let bytes: Vec<u8> = buffer.iter().flat_map(|w| w.to_le_bytes()).collect();
    parse(&bytes[..(len as usize).min(bytes.len())])
}

/// Decode the variable-length records. Each starts with its relationship and
/// its own size; the payload layouts are fixed by the SDK headers.
fn parse(bytes: &[u8]) -> Vec<Package> {
    let records: Vec<(u32, &[u8])> = {
        let mut out = Vec::new();
        let mut rest = bytes;
        while rest.len() >= 8 {
            let kind = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]);
            let size = u32::from_le_bytes([rest[4], rest[5], rest[6], rest[7]]) as usize;
            if size < 8 || size > rest.len() {
                break;
            }
            out.push((kind, &rest[8..size]));
            rest = &rest[size..];
        }
        out
    };

    let mut packages: Vec<Package> = records
        .iter()
        .filter(|(kind, _)| *kind == RELATION_PACKAGE)
        .map(|(_, payload)| Package {
            // PROCESSOR_RELATIONSHIP: GroupCount at 22, masks from 24.
            masks: group_masks(payload, 22, 24),
            ..Default::default()
        })
        .collect();

    for (kind, payload) in &records {
        match *kind {
            RELATION_CORE => {
                let masks = group_masks(payload, 22, 24);
                if let Some(package) = packages.iter_mut().find(|p| p.holds(&masks)) {
                    package.cores += 1;
                    package.threads += masks.iter().map(|(_, m)| m.count_ones()).sum::<u32>();
                }
            }
            RELATION_CACHE => {
                // CACHE_RELATIONSHIP: Level at 0, CacheSize at 4, GroupCount
                // at 30, masks from 32.
                let Some(&level) = payload.first() else {
                    continue;
                };
                let Some(size) = payload.get(4..8) else {
                    continue;
                };
                let size_kb = u32::from_le_bytes([size[0], size[1], size[2], size[3]]) / 1024;
                let masks = group_masks(payload, 30, 32);
                if let Some(package) = packages.iter_mut().find(|p| p.holds(&masks)) {
                    match level {
                        2 => package.l2_kb += size_kb,
                        3 => package.l3_kb += size_kb,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    packages
}

/// `GROUP_AFFINITY` entries: a pointer-sized mask, the group number, then
/// padding. Windows before 11 leaves the count at zero and stores one entry.
fn group_masks(payload: &[u8], count_at: usize, first_at: usize) -> Vec<(u16, u64)> {
    let word = std::mem::size_of::<usize>();
    let stride = word + 8;
    let count = payload
        .get(count_at..count_at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .unwrap_or(0)
        .max(1) as usize;

    (0..count)
        .filter_map(|i| {
            let at = first_at + i * stride;
            let entry = payload.get(at..at + word + 2)?;
            let mut mask = [0u8; 8];
            mask[..word].copy_from_slice(&entry[..word]);
            let group = u16::from_le_bytes([entry[word], entry[word + 1]]);
            Some((group, u64::from_le_bytes(mask)))
        })
        .collect()
}

/// `PROCESSOR_POWER_INFORMATION`, which no SDK header the bindings come from
/// declares.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PowerInformation {
    number: u32,
    max_mhz: u32,
    current_mhz: u32,
    mhz_limit: u32,
    max_idle_state: u32,
    current_idle_state: u32,
}

/// The rated and current clock of the first logical processor, in MHz: the
/// same figures `Win32_Processor` reports as `MaxClockSpeed` and
/// `CurrentClockSpeed`.
pub fn clocks() -> Option<(u32, u32)> {
    const ALL_GROUPS: u16 = 0xFFFF;
    let count = (unsafe { GetActiveProcessorCount(ALL_GROUPS) } as usize).max(1);
    let mut info = vec![PowerInformation::default(); count];
    let status = unsafe {
        NtPowerInformation(
            ProcessorInformation,
            None,
            0,
            Some(info.as_mut_ptr().cast()),
            (count * std::mem::size_of::<PowerInformation>()) as u32,
        )
    };
    let first = info.first().filter(|_| status.is_ok())?;
    (first.max_mhz > 0).then_some((first.max_mhz, first.current_mhz))
}
