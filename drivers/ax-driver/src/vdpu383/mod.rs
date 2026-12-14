//! Opt-in ROCK 4D boot benchmark. No userspace register or DMA interface.
use alloc::{format, vec};
use core::ptr::NonNull;

use log::info;
use rdrive::{probe::OnProbeError, register::ProbeFdt};
use rockchip_vdpu383::{CAPACITY, Decoder};
use sha2::{Digest, Sha256};

use crate::mmio::iomap;

crate::model_register!(
    name: "Rockchip VDPU383 IDR test",
    level: ProbeLevel::PostKernel,
    priority: ProbePriority::DEFAULT,
    probe_kinds: &[
        ProbeKind::Fdt {
            compatibles: &["rockchip,rkv-decoder-rk3576"],
            on_probe: probe
        }
    ],
);

const INPUT: &[u8] = include_bytes!("clip.h264");

fn probe(probe: ProbeFdt<'_>) -> Result<(), OnProbeError> {
    let (node, _device) = probe.into_parts();
    let ranges = node.node.regs();
    let mut ranges = ranges.into_iter();
    let core = ranges
        .next()
        .ok_or_else(|| OnProbeError::other("missing VDPU383 decoder window"))?;
    let link = ranges
        .next()
        .ok_or_else(|| OnProbeError::other("missing VDPU383 link window"))?;
    let base = usize::try_from(link.address).map_err(|_| OnProbeError::other("VDPU383 address"))?;
    if base & 4095 != 0
        || base == 0
        || link.size != Some(0x100)
        || core.size != Some(0x600)
        || core.address != link.address + 0x100
    {
        return Err(OnProbeError::other("unexpected VDPU383 window layout"));
    }
    info!("VDPU383_PROBE link={base:#x}");
    let clocks = node.clock_lines()?;
    let domains = node.power_domain_lines()?;
    let resets = node.reset_lines()?;
    if clocks.len() != 5 || domains.len() != 1 || resets.len() != 4 {
        return Err(OnProbeError::other("incomplete VDPU383 resources"));
    }
    for line in &clocks {
        line.enable()?;
    }
    for domain in &domains {
        domain.power_on()?;
    }
    for reset in &resets {
        reset.deassert()?;
    }
    let mmio = iomap(base, 4096)?;
    check_direct(mmio)?;
    let dma = axklib::dma::device(dma_api::DmaDeviceInfo::new(
        dma_api::DmaDomainId::Direct,
        crate::binding_resolver::dma_coherency_from_fdt(&node),
        dma_api::DmaConstraints::new(u32::MAX as u64),
    ));
    let setup = axklib::time::monotonic_nanos();
    // SAFETY: this opt-in probe is the only driver matching the idle RK3576
    // decoder. Both adjacent windows were checked above, the whole page is
    // mapped, and the clocks/domain remain enabled. No IRQ handler is installed.
    let mut decoder =
        unsafe { Decoder::new(mmio, dma, axklib::time::monotonic_nanos) }.map_err(|e| {
            log::error!("VDPU383_FAIL stage=setup error={e:?}");
            OnProbeError::other(format!("VDPU383 initialization: {e:?}"))
        })?;
    let init_ns = axklib::time::monotonic_nanos().saturating_sub(setup);
    info!("VDPU383_WARMUP luma_ok=1 setup_ns={init_ns}");
    run_clip(&mut decoder)
}

fn check_direct(base: NonNull<u8>) -> Result<(), OnProbeError> {
    // The RK3576 has two iommu-v2 banks in the same page as the decoder. Do
    // not steal an existing translation context or change any of its tables.
    for offset in [0x804, 0x904] {
        // SAFETY: the full 4 KiB device page is mapped and powered by probe.
        // Both status words are aligned, read-only, and inside that page.
        let status = unsafe { base.as_ptr().add(offset).cast::<u32>().read_volatile() };
        info!("VDPU383_MMU offset={offset:#x} state={status:#x}");
        if status & 3 != 0 {
            return Err(OnProbeError::other("VDPU383 needs idle direct DMA"));
        }
    }
    Ok(())
}

fn run_clip(decoder: &mut Decoder) -> Result<(), OnProbeError> {
    let mut output = vec![0; CAPACITY];
    // Keep console backpressure out of the interval between pictures.
    #[cfg(feature = "vdpu383-capture")]
    let mut captured = alloc::vec::Vec::new();
    let mut data = INPUT;
    let mut elapsed = 0u64;
    let mut count = 0usize;
    let now = axklib::time::monotonic_nanos;
    // The post-kernel probe runs on one scheduler thread. Use its own
    // charged time, including the live running interval, across preemption.
    let thread = ax_task::thread::current::current_thread_handle().ok();
    let task_clock = || {
        let sample = thread.as_ref()?.runtime().ok()?;
        sample.is_running().then(|| sample.charged_runtime_ns())
    };
    info!("VDPU383_INPUT sha256={:x}", Sha256::digest(data));
    while !data.is_empty() {
        let start = now();
        let cpu_start = task_clock();
        let (frame, tail) = decoder.decode(data, &mut output, now).map_err(|e| {
            log::error!("VDPU383_FAIL index={count} error={e:?}");
            OnProbeError::other(format!("VDPU383 frame {count}: {e:?}"))
        })?;
        let cpu_end = task_clock();
        let busy = now().saturating_sub(start);
        // A missing sample invalidates the CPU comparison but must not
        // discard useful pixels or masquerade as a zero-cost decode.
        let charged = cpu_start.zip(cpu_end).and_then(|(a, b)| b.checked_sub(a));
        match charged.filter(|&ns| ns > 0 && ns <= busy) {
            Some(ns) => info!("VDPU383_CPU index={count} task_ns={ns}"),
            None => log::warn!("VDPU383_CPU index={count} unavailable"),
        }
        elapsed += busy;
        let hash = Sha256::digest(&output[..frame.len]);
        info!(
            "VDPU383_FRAME index={count} width={} height={} bytes={} irq={:#x} ns={busy} \
             sha256={hash:x}",
            frame.width, frame.height, frame.len, frame.status
        );
        #[cfg(feature = "vdpu383-capture")]
        captured.push(output[..frame.len].to_vec());
        count += 1;
        data = tail;
    }
    #[cfg(feature = "vdpu383-capture")]
    for (index, bytes) in captured.iter().enumerate() {
        emit_pixels(index, bytes);
    }
    info!("VDPU383_DONE frames={count} format=NV12 busy_ns={elapsed}");
    Ok(())
}

/// Export only the decoded portion of this built-in synthetic video. Use
/// indexed chunks so lost or interleaved UART lines are detected on the host.
#[cfg(feature = "vdpu383-capture")]
fn emit_pixels(index: usize, bytes: &[u8]) {
    const CHUNK: usize = 128;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = alloc::string::String::with_capacity(CHUNK * 2);
    for (n, data) in bytes.chunks(CHUNK).enumerate() {
        text.clear();
        for &byte in data {
            text.push(HEX[usize::from(byte >> 4)] as char);
            text.push(HEX[usize::from(byte & 15)] as char);
        }
        let offset = n * CHUNK;
        info!("VDPU383_BYTES index={index} offset={offset} data={text}");
        // Allow a USB-UART bridge to drain between short bursts.
        if n % 4 == 3 {
            axklib::time::busy_wait(core::time::Duration::from_millis(5));
        }
    }
}
