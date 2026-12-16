//! Adapters from the kernel graphics interface. DXGI is built on these same
//! calls, but creating a factory costs several milliseconds more.

use std::ffi::c_void;

use windows::Wdk::Graphics::Direct3D::{
    D3DKMTCloseAdapter, D3DKMTEnumAdapters2, D3DKMTQueryAdapterInfo, D3DKMT_ADAPTERINFO,
    D3DKMT_ADAPTERTYPE, D3DKMT_CLOSEADAPTER, D3DKMT_DRIVER_DESCRIPTION, D3DKMT_ENUMADAPTERS2,
    D3DKMT_QUERYADAPTERINFO, D3DKMT_QUERY_DEVICE_IDS, D3DKMT_SEGMENTSIZEINFO,
    KMTQAITYPE_ADAPTERTYPE, KMTQAITYPE_DRIVER_DESCRIPTION, KMTQAITYPE_GETSEGMENTSIZE,
    KMTQAITYPE_PHYSICALADAPTERDEVICEIDS, KMTQUERYADAPTERINFOTYPE,
};

use crate::models::*;
use crate::scan::gpu::blank_gpu;
use crate::scan::{to_mb, Ctx};
use crate::sys::pci_vendor_name;
use crate::sys::util::from_wide;

const SOFTWARE_DEVICE: u32 = 1 << 2;
const HYBRID_DISCRETE: u32 = 1 << 4;
const HYBRID_INTEGRATED: u32 = 1 << 5;

/// `None` when the interface is missing, so the caller can fall back to DXGI.
pub fn adapters(ctx: &mut Ctx) -> Option<Vec<Gpu>> {
    let mut list = D3DKMT_ENUMADAPTERS2::default();
    unsafe { D3DKMTEnumAdapters2(&mut list) }.ok().ok()?;
    let mut infos = vec![D3DKMT_ADAPTERINFO::default(); list.NumAdapters as usize];
    list.pAdapters = infos.as_mut_ptr();
    unsafe { D3DKMTEnumAdapters2(&mut list) }.ok().ok()?;
    infos.truncate(list.NumAdapters as usize);

    let gpus = infos
        .iter()
        .filter_map(|info| {
            let gpu = describe(info.hAdapter);
            let _ = unsafe {
                D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER {
                    hAdapter: info.hAdapter,
                })
            };
            gpu
        })
        .collect::<Vec<_>>();
    if gpus.is_empty() {
        ctx.warn("gpu: the kernel graphics interface listed no adapters");
    }
    Some(gpus)
}

fn query<T>(adapter: u32, kind: KMTQUERYADAPTERINFOTYPE, mut value: T) -> Option<T> {
    query_into(
        adapter,
        kind,
        (&raw mut value).cast(),
        std::mem::size_of::<T>(),
    )
    .then_some(value)
}

fn query_into(adapter: u32, kind: KMTQUERYADAPTERINFOTYPE, data: *mut c_void, size: usize) -> bool {
    let mut request = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: kind,
        pPrivateDriverData: data,
        PrivateDriverDataSize: size as u32,
    };
    unsafe { D3DKMTQueryAdapterInfo(&mut request) }.is_ok()
}

fn describe(adapter: u32) -> Option<Gpu> {
    let ids = query(
        adapter,
        KMTQAITYPE_PHYSICALADAPTERDEVICEIDS,
        D3DKMT_QUERY_DEVICE_IDS::default(),
    )?
    .DeviceIds;
    let mut text = vec![0u16; std::mem::size_of::<D3DKMT_DRIVER_DESCRIPTION>() / 2];
    let named = query_into(
        adapter,
        KMTQAITYPE_DRIVER_DESCRIPTION,
        text.as_mut_ptr().cast(),
        text.len() * 2,
    );
    let description = if named {
        from_wide(&text)
    } else {
        String::new()
    };
    let flags = query(
        adapter,
        KMTQAITYPE_ADAPTERTYPE,
        D3DKMT_ADAPTERTYPE::default(),
    )
    .map(|t| unsafe { t.Anonymous.Value })
    .unwrap_or(0);
    let memory = query(
        adapter,
        KMTQAITYPE_GETSEGMENTSIZE,
        D3DKMT_SEGMENTSIZEINFO::default(),
    );

    let mut gpu = blank_gpu(
        pci_vendor_name(ids.VendorID)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Vendor 0x{:04X}", ids.VendorID)),
        description.clone(),
    );
    gpu.vendor_id = Some(ids.VendorID);
    gpu.vendor_id_hex = Some(format!("0x{:04X}", ids.VendorID));
    gpu.device_id = Some(ids.DeviceID);
    gpu.device_id_hex = Some(format!("0x{:04X}", ids.DeviceID));
    gpu.subsystem_id = Some(format!(
        "0x{:08X}",
        (ids.SubSystemID << 16) | (ids.SubVendorID & 0xFFFF)
    ));
    gpu.revision = Some(ids.RevisionID);

    let dedicated = memory.as_ref().map_or(0, |m| m.DedicatedVideoMemorySize);
    gpu.vram_mb = (dedicated > 0).then(|| to_mb(dedicated));
    gpu.shared_memory_mb = memory
        .map(|m| m.SharedSystemMemorySize)
        .filter(|&s| s > 0)
        .map(to_mb);
    gpu.kind = super::dxgi::guess_kind(
        flags & SOFTWARE_DEVICE != 0 || description.contains("Basic Render"),
        dedicated,
    );
    if flags & HYBRID_DISCRETE != 0 {
        gpu.kind = GpuKind::Discrete;
    } else if flags & HYBRID_INTEGRATED != 0 {
        gpu.kind = GpuKind::Integrated;
    }
    Some(gpu)
}
