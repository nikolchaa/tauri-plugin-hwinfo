use sysinfo::{MemoryRefreshKind, RefreshKind, System};

use super::{to_mb, Ctx};
use crate::models::*;
use crate::sys;

pub fn collect(ctx: &mut Ctx) -> Memory {
    let sys_info = match System::new_with_specifics(
        RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
    ) {
        Ok(sys_info) => Some(sys_info),
        Err(e) => {
            ctx.warn(format!("memory: totals unavailable: {e}"));
            None
        }
    };
    let read = |f: fn(&System) -> u64| sys_info.as_ref().map(f).map(to_mb).unwrap_or(0);

    let native = sys::memory(ctx);
    let mut modules = native.modules;
    if !ctx.mode.is_unsafe() {
        for m in &mut modules {
            m.serial = None;
        }
    }

    Memory {
        total_mb: read(System::total_memory),
        available_mb: read(System::available_memory),
        used_mb: read(System::used_memory),
        swap_total_mb: read(System::total_swap),
        swap_used_mb: read(System::used_swap),
        slots_used: native
            .slots_used
            .or_else(|| (!modules.is_empty()).then_some(modules.len() as u32)),
        slots_total: native.slots_total,
        modules,
    }
}
