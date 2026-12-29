//! OS glue for the Rockchip RK3576 hardware video decoder (`rkvdec@27b00000`, VDPU383).
//!
//! Probes the device-tree node, brings up clocks, power domain, and resets,
//! disables paging in the companion per-block IOMMU banks (`0x27b00800` /
//! `0x27b00900`), executes the RK3576 power-on warmup sequence, and exposes
//! asynchronous start / ISR acknowledgment / completion helpers to `/dev/mpp_service`.

use alloc::{format, vec::Vec};
use core::{
    ptr::NonNull,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use log::{info, warn};
use rdrive::{
    DriverGeneric,
    probe::{
        OnProbeError,
        fdt::{FdtInfo, Phandle, ResetLine, ResourcePrepareConfig},
    },
    register::ProbeFdt,
};
use rockchip_pm::{PowerDomain, RockchipPM};
use rockchip_vdpu383::{RawMmio, registers::REG_COUNT, warmup::WarmupProgram};
pub use rockchip_vdpu383::{
    Vdpu383Core, VdpuError, VdpuMmio,
    mpp::{self, ReadWindow, ResolvedDmaBuf, WriteRange},
    registers, warmup,
};

use crate::{BindingIrq, binding_irq_from_named_fdt_interrupt, mmio::iomap};

const RK3576_PD_VDEC: PowerDomain = PowerDomain(14);
const RK_MMU_DTE_ADDR: usize = 0x00;
const RK_MMU_STATUS: usize = 0x04;
const RK_MMU_COMMAND: usize = 0x08;
const RK_MMU_INT_MASK: usize = 0x1c;
const RK_MMU_CMD_DISABLE_PAGING: u32 = 1;
const RK_MMU_CMD_FORCE_RESET: u32 = 6;

/// Lock-free `link` MMIO virtual base published once at probe for hard-IRQ ACK.
static ACK_LINK_VADDR: AtomicUsize = AtomicUsize::new(0);
/// Lock-free `regs` MMIO virtual base published alongside `ACK_LINK_VADDR`.
static ACK_REGS_VADDR: AtomicUsize = AtomicUsize::new(0);
/// Sticky fault flag latched when post-error reset or timeout recovery fails.
static VDPU383_FAULTED: AtomicBool = AtomicBool::new(false);

crate::model_register!(
    name: "Rockchip VDPU383 Video Decoder",
    level: ProbeLevel::PostKernel,
    priority: ProbePriority::DEFAULT,
    probe_kinds: &[
        ProbeKind::Fdt {
            compatibles: &["rockchip,rkv-decoder-rk3576", "rockchip,rkv-decoder-v383"],
            on_probe: probe
        }
    ],
);

struct Vdpu383Device {
    core: Vdpu383Core<RawMmio>,
    warmup: WarmupProgram,
    resets: Vec<ResetLine>,
    irq: Option<BindingIrq>,
}

impl DriverGeneric for Vdpu383Device {
    fn name(&self) -> &str {
        "rockchip-vdpu383"
    }
}

/// Errors surfaced by `ax_driver::vdpu383` to `/dev/mpp_service`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// No VDPU383 device is registered.
    NotFound,
    /// Another task currently owns the decoder device.
    Busy,
    /// Hardware decode returned an error status.
    Decode,
    /// Hardware recovery/reset failed.
    ResetFailed,
    /// Device is faulted after an unrecovered reset or timeout failure.
    Faulted,
}

fn probe(probe: ProbeFdt<'_>) -> Result<(), OnProbeError> {
    let (info, plat_dev) = probe.into_parts();

    // Bring up clocks -> power domain -> resets before any MMIO access.
    info.prepare_resources(
        ResourcePrepareConfig::default()
            .with_assigned_clocks()
            .without_clock_enable()
            .without_reset_deassert(),
    )?;
    for clock in &info.clock_lines()? {
        clock.enable()?;
    }
    let pd_lines = info.power_domain_lines()?;
    if pd_lines.is_empty() {
        if let Some(pm) = rdrive::get_one::<RockchipPM>()
            && let Ok(mut pm) = pm.lock()
            && let Err(err) = pm.power_domain_on(RK3576_PD_VDEC)
        {
            warn!("VDPU383: power_domain_on({RK3576_PD_VDEC:?}) failed: {err:?}");
        }
    } else {
        for pd in &pd_lines {
            pd.power_on()?;
        }
    }
    let resets = info.reset_lines()?;
    for reset in &resets {
        reset.deassert()?;
    }

    let (regs_base, regs_phys) = map_reg_by_name_or_index(&info, "regs", 0)?;
    let (link_base, link_phys) = map_reg_by_name_or_index(&info, "link", 1)?;

    bypass_companion_iommu(&info);

    let irq = match binding_irq_from_named_fdt_interrupt(&info.node, "irq_rkvdec")? {
        Some(irq) => Some(irq),
        None => crate::binding_info_from_fdt(&info)?.irq_cloned(),
    };

    let dma = axklib::dma::device(dma_api::DmaDeviceInfo::new(
        dma_api::DmaDomainId::Direct,
        crate::binding_resolver::dma_coherency_from_fdt(&info),
        dma_api::DmaConstraints::new(u32::MAX as u64),
    ));
    let warmup = WarmupProgram::allocate(&dma)
        .map_err(|err| OnProbeError::other(format!("VDPU383 warmup alloc failed: {err}")))?;

    let mut mmio = RawMmio::new(regs_base, link_base);
    let mut clock = axklib::time::monotonic_nanos;
    warmup
        .run(&mut mmio, &mut clock)
        .map_err(|err| OnProbeError::other(format!("VDPU383 warmup run failed: {err}")))?;

    let core = Vdpu383Core::new(mmio);
    let hw_id = core.read_id();
    if hw_id == 0 || hw_id == u32::MAX {
        return Err(OnProbeError::other(format!(
            "VDPU383 unexpected hardware id {hw_id:#010x}"
        )));
    }

    ACK_REGS_VADDR.store(regs_base.as_ptr() as usize, Ordering::Release);
    ACK_LINK_VADDR.store(link_base.as_ptr() as usize, Ordering::Release);
    VDPU383_FAULTED.store(false, Ordering::Release);

    info!("VDPU383 probed: regs={regs_phys:#x} link={link_phys:#x} id={hw_id:#010x} irq={irq:?}");

    plat_dev.register(Vdpu383Device {
        core,
        warmup,
        resets,
        irq,
    });
    Ok(())
}

fn map_reg_by_name_or_index(
    info: &FdtInfo<'_>,
    name: &str,
    fallback_idx: usize,
) -> Result<(NonNull<u8>, usize), OnProbeError> {
    let idx = info
        .node
        .as_node()
        .get_property("reg-names")
        .and_then(|prop| prop.as_str_iter().position(|n| n == name))
        .unwrap_or(fallback_idx);
    let reg =
        info.node.regs().into_iter().nth(idx).ok_or_else(|| {
            OnProbeError::other(format!("rkvdec node missing reg {name} (#{idx})"))
        })?;
    let start_raw = reg.address as usize;
    let size_raw = reg.size.unwrap_or(0x100) as usize;
    let (start, size, offset) = page_aligned_region(start_raw, size_raw);
    // SAFETY: `(start, size)` is page-aligned around the DT `reg` aperture and `offset < size`.
    let base = unsafe { iomap(start, size)?.add(offset) };
    Ok((base, start_raw))
}

fn bypass_companion_iommu(info: &FdtInfo<'_>) {
    let Some(iommus_prop) = info.node.as_node().get_property("iommus") else {
        return;
    };
    let Some(phandle) = iommus_prop.get_u32_iter().next() else {
        return;
    };
    let Some(mmu_node) = info.get_by_phandle(Phandle::from(phandle)) else {
        warn!("VDPU383: iommus phandle {phandle:#x} missing from FDT");
        return;
    };
    for reg in mmu_node.regs() {
        let start_raw = reg.address as usize;
        let size_raw = reg.size.unwrap_or(0x40) as usize;
        let (start, size, offset) = page_aligned_region(start_raw, size_raw);
        match iomap(start, size) {
            Ok(page) => {
                // SAFETY: `offset + 0x1c < 0x40` lies within the mapped IOMMU bank.
                unsafe { bypass_iommu_bank(page.add(offset)) };
            }
            Err(err) => warn!("VDPU383: map IOMMU bank {start_raw:#x} failed: {err:?}"),
        }
    }
}

/// Put one Rockchip IOMMU v2 bank into pass-through: force reset, clear DTE,
/// disable paging, and mask IOMMU interrupts.
unsafe fn bypass_iommu_bank(mmu: NonNull<u8>) {
    unsafe {
        let base = mmu.as_ptr();
        base.add(RK_MMU_COMMAND)
            .cast::<u32>()
            .write_volatile(RK_MMU_CMD_FORCE_RESET);
        for _ in 0..1000 {
            if base.add(RK_MMU_STATUS).cast::<u32>().read_volatile() == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        base.add(RK_MMU_DTE_ADDR).cast::<u32>().write_volatile(0);
        base.add(RK_MMU_COMMAND)
            .cast::<u32>()
            .write_volatile(RK_MMU_CMD_DISABLE_PAGING);
        base.add(RK_MMU_INT_MASK).cast::<u32>().write_volatile(0);
    }
}

fn page_aligned_region(start_raw: usize, size_raw: usize) -> (usize, usize, usize) {
    let page_size = 0x1000;
    let start = start_raw & !(page_size - 1);
    let offset = start_raw - start;
    let end = (start_raw + size_raw + page_size - 1) & !(page_size - 1);
    (start, end - start, offset)
}

/// Whether a VDPU383 hardware decoder has been probed and registered.
pub fn is_available() -> bool {
    rdrive::get_one::<Vdpu383Device>().is_some()
}

/// Whether the VDPU383 device has been faulted by an unrecovered reset failure.
pub fn is_faulted() -> bool {
    VDPU383_FAULTED.load(Ordering::Acquire)
}

/// Return the FDT interrupt specifier for VDPU383 completion, if present.
pub fn binding_irq() -> Option<BindingIrq> {
    let dev = rdrive::get_one::<Vdpu383Device>()?;
    let guard = dev.try_lock().ok()?;
    guard.irq.clone()
}

/// Read the VDPU383 hardware id register (`regs[0]`).
pub fn read_id() -> Result<u32, Error> {
    let dev = rdrive::get_one::<Vdpu383Device>()
        .ok_or(Error::NotFound)?
        .try_lock()
        .map_err(|_| Error::Busy)?;
    Ok(dev.core.read_id())
}

/// Program registers and asynchronously start one VDPU383 frame decode.
pub fn start_task(regs: &[u32; REG_COUNT], write_ranges: &[WriteRange]) -> Result<u32, Error> {
    if VDPU383_FAULTED.load(Ordering::Acquire) {
        return Err(Error::Faulted);
    }
    let mut dev = rdrive::get_one::<Vdpu383Device>()
        .ok_or(Error::NotFound)?
        .try_lock()
        .map_err(|_| Error::Busy)?;
    dev.core.start_task(regs, write_ranges).map_err(|err| {
        if err == VdpuError::DeviceFaulted {
            VDPU383_FAULTED.store(true, Ordering::Release);
            Error::Faulted
        } else {
            Error::ResetFailed
        }
    })
}

/// Acknowledge and clear pending VDPU383 IRQ status in hard-IRQ context.
///
/// Must not take any sleeping mutex; uses the lock-free MMIO bases published
/// once at probe before registration. Returns `Some(irq_status)` when our
/// hardware fired.
pub fn ack_irq_from_isr() -> Option<u32> {
    let regs_ptr = NonNull::new(ACK_REGS_VADDR.load(Ordering::Acquire) as *mut u8)?;
    let link_ptr = NonNull::new(ACK_LINK_VADDR.load(Ordering::Acquire) as *mut u8)?;
    let mut mmio = RawMmio::new(regs_ptr, link_ptr);
    Vdpu383Core::ack_irq_from_isr(&mut mmio)
}

/// Read back requested registers after completion, resetting IP state if
/// hardware reported an error status bit.
///
/// If post-error `reset_ip()` fails, marks the device faulted and returns
/// [`Error::ResetFailed`] so callers halt further task dispatch and preserve
/// any DMA buffers the hung core might still reference.
pub fn finish_task(
    strm_addr: u32,
    irq_status: u32,
    read_windows: &[ReadWindow],
    readback: &mut [u32; REG_COUNT],
) -> Result<(), Error> {
    let mut dev = rdrive::get_one::<Vdpu383Device>()
        .ok_or(Error::NotFound)?
        .try_lock()
        .map_err(|_| Error::Busy)?;
    let mut clock = axklib::time::monotonic_nanos;
    if let Err(err) =
        dev.core
            .finish_task_and_recover(strm_addr, irq_status, read_windows, readback, &mut clock)
    {
        warn!("VDPU383: post-error IP reset failed; marking device faulted: {err}");
        VDPU383_FAULTED.store(true, Ordering::Release);
        return Err(Error::ResetFailed);
    }
    Ok(())
}

/// Recover a timed-out VDPU383 core: try IP soft-reset first, falling back to
/// pulsing the CRU resets and re-running power-on warmup if needed.
///
/// Marks the device faulted when neither reset path succeeds.
pub fn recover_after_timeout() -> Result<(), Error> {
    if VDPU383_FAULTED.load(Ordering::Acquire) {
        return Err(Error::Faulted);
    }
    let mut dev = rdrive::get_one::<Vdpu383Device>()
        .ok_or(Error::NotFound)?
        .try_lock()
        .map_err(|_| Error::Busy)?;
    let Vdpu383Device {
        core,
        warmup,
        resets,
        ..
    } = &mut *dev;
    let mut clock = axklib::time::monotonic_nanos;
    if let Err(err) = core.recover_after_timeout(&mut clock, |mmio, clk| {
        for reset in resets.iter() {
            if let Err(reset_err) = reset.reset() {
                warn!("VDPU383: CRU reset failed during timeout recovery: {reset_err:?}");
                return Err(VdpuError::ResetTimeout);
            }
        }
        warmup.run(mmio, clk)
    }) {
        warn!("VDPU383: timeout recovery failed; marking device faulted: {err}");
        VDPU383_FAULTED.store(true, Ordering::Release);
        return Err(Error::ResetFailed);
    }
    Ok(())
}
