//! RK3576 VDPU383 power-on 32x32 warmup workaround (`mpp_hack_rk3576.c`).
//!
//! On RK3576 silicon, the first VDPU383 frame decode after power-on or CRU
//! reset must initialize internal hardware state via a dummy link-mode 32x32
//! I-frame decode with IRQ suppressed before normal direct-mode tasks execute.

use dma_api::{CoherentArray, DeviceDma, DmaError};

use crate::{
    VdpuError, VdpuMmio,
    registers::{
        link::{
            ADDR, CCU_MODE, CFG, CLEAR_ALL, EN, IP_EN, IP_IRQ_MASK_BIT, IRQ, MODE, STATUS, TIMEOUT,
        },
        status::{ERR_MASK, FRAME_RDY, LINK_DONE},
    },
};

const HACK_BUF_BYTES: usize = 8192;

const DATA_RLC_OFFSET: usize = 0;
const DATA_PPS_OFFSET: usize = DATA_RLC_OFFSET + 64;
const DATA_RPS_OFFSET: usize = DATA_PPS_OFFSET + 256;
const DATA_RCB_STRMD_OFFSET: usize = DATA_RPS_OFFSET + 256;
const DATA_RCB_INTRA_OFFSET: usize = DATA_RCB_STRMD_OFFSET + 256;
const DATA_OUT_OFFSET: usize = DATA_RCB_INTRA_OFFSET + 512;
const DATA_COLMV_OFFSET: usize = DATA_OUT_OFFSET + 1536;

const REGS_OFFSET: usize = 4096;
const REG_NODE_OFFSET: usize = REGS_OFFSET;
const REG_SEG0_OFFSET: usize = REGS_OFFSET + 32;
const REG_SEG1_OFFSET: usize = REGS_OFFSET + 256;
const REG_SEG2_OFFSET: usize = REGS_OFFSET + 512;
const REG_DEBUG_OFFSET: usize = REGS_OFFSET + 1024;

const RK3576_HACK_MAGIC: u32 = 0x7654_3210;
const WARMUP_TIMEOUT_NS: u64 = 5_000_000;

static HACK_H264_RLC_DATA: [u8; 32] = [
    0x00, 0x00, 0x01, 0x65, 0x88, 0x82, 0x0b, 0x01, 0x2f, 0x08, 0xc5, 0x00, 0x01, 0x51, 0x78, 0xe0,
    0x00, 0x24, 0xf7, 0x1c, 0x00, 0x04, 0xcc, 0xeb, 0x89, 0xd7, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
];

static HACK_H264_PPS_DATA: [u8; 28] = [
    0x40, 0x26, 0x00, 0x10, 0x04, 0x08, 0x00, 0x08, 0x80, 0x01, 0x00, 0x00, 0x00, 0x40, 0x01, 0xd8,
    0x07, 0x7c, 0x7a, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00,
];

/// Coherent 8 KiB DMA buffer containing the dummy link descriptor and bitstream
/// required by the RK3576 power-on warmup sequence.
pub struct WarmupProgram {
    dma: CoherentArray<u8>,
    dma_base: u32,
}

impl WarmupProgram {
    /// Allocate and populate the RK3576 warmup buffer below 4 GiB.
    pub fn allocate(dma_dev: &DeviceDma) -> Result<Self, VdpuError> {
        let mut dma = dma_dev
            .coherent_array_zero_with_align::<u8>(HACK_BUF_BYTES, 4096)
            .map_err(|err| match err {
                DmaError::LayoutError(_) => VdpuError::InvalidConfig,
                _ => VdpuError::DmaAlloc,
            })?;
        let phys = dma.dma_addr().as_u64();
        let dma_base = u32::try_from(phys).map_err(|_| VdpuError::AddressAbove32Bit)?;
        dma.write_with_cpu(HACK_BUF_BYTES, |buf| {
            populate_warmup_buffer(buf, dma_base);
        });
        Ok(Self { dma, dma_base })
    }

    /// Physical/DMA address of the link node header at offset `REG_NODE_OFFSET`.
    pub fn link_node_addr(&self) -> u32 {
        // Keep `dma` alive as long as hardware might read it.
        let _ = &self.dma;
        self.dma_base + REG_NODE_OFFSET as u32
    }

    /// Execute the link-mode 32x32 warmup on `mmio` with IP IRQ disabled.
    pub fn run<M: VdpuMmio>(
        &self,
        mmio: &mut M,
        clock_ns: &mut dyn FnMut() -> u64,
    ) -> Result<(), VdpuError> {
        run_link_warmup(mmio, self.link_node_addr(), clock_ns)
    }
}

/// Execute the RK3576 link-mode 32x32 warmup against `link_node_addr` on `mmio`.
///
/// Checks both completion (`FRAME_RDY`) and hardware error status bits before
/// clearing link registers so failed recovery propagates cleanly.
pub fn run_link_warmup<M: VdpuMmio>(
    mmio: &mut M,
    link_node_addr: u32,
    clock_ns: &mut dyn FnMut() -> u64,
) -> Result<(), VdpuError> {
    mmio.write_link(IP_EN, IP_IRQ_MASK_BIT);
    mmio.write_link(TIMEOUT, 0x0007_ffff);
    mmio.write_link(CCU_MODE, 0x0001_0001);
    mmio.write_link(ADDR, link_node_addr);
    mmio.write_link(MODE, 1);
    mmio.write_link(EN, 1);
    mmio.write_barrier();
    mmio.write_link(CFG, 1);

    let deadline = clock_ns().saturating_add(WARMUP_TIMEOUT_NS);
    loop {
        if mmio.read_link(IRQ) != 0 {
            break;
        }
        if clock_ns() >= deadline {
            teardown_warmup_links(mmio);
            return Err(VdpuError::WarmupTimeout);
        }
        core::hint::spin_loop();
    }

    let status = mmio.read_link(STATUS);
    teardown_warmup_links(mmio);
    if status & ERR_MASK != 0 || status & (FRAME_RDY | LINK_DONE) == 0 {
        return Err(VdpuError::WarmupFailed(status));
    }
    Ok(())
}

fn teardown_warmup_links<M: VdpuMmio>(mmio: &mut M) {
    mmio.write_link(IRQ, CLEAR_ALL);
    mmio.write_link(STATUS, CLEAR_ALL);
    mmio.write_link(CCU_MODE, 0);
    mmio.write_link(MODE, 0);
    mmio.write_link(EN, 0);
    mmio.write_link(IP_EN, 0);
    mmio.write_barrier();
}

fn write_le_word(buf: &mut [u8], byte_offset: usize, val: u32) {
    buf[byte_offset..byte_offset + 4].copy_from_slice(&val.to_le_bytes());
}

fn populate_warmup_buffer(buf: &mut [u8], iova: u32) {
    buf[DATA_RLC_OFFSET..DATA_RLC_OFFSET + HACK_H264_RLC_DATA.len()]
        .copy_from_slice(&HACK_H264_RLC_DATA);
    buf[DATA_PPS_OFFSET..DATA_PPS_OFFSET + HACK_H264_PPS_DATA.len()]
        .copy_from_slice(&HACK_H264_PPS_DATA);

    // Core registers laid out at REGS_OFFSET (+4096).
    let reg = &mut buf[REGS_OFFSET..];
    write_le_word(reg, 8 * 4, 0x0000_0001); // dec_mode
    write_le_word(reg, 13 * 4, 0x0000_ffff); // core timeout
    write_le_word(reg, 16 * 4, 0x0000_0101); // disable error proc
    write_le_word(reg, 20 * 4, 0xffff_ffff); // cabac err low
    write_le_word(reg, 21 * 4, 0x3ff3_ffff); // cabac err high

    write_le_word(reg, 64 * 4, RK3576_HACK_MAGIC);
    write_le_word(reg, 65 * 4, 0);
    write_le_word(reg, 66 * 4, 0x20);
    write_le_word(reg, 67 * 4, 0xa8);
    write_le_word(reg, 68 * 4, 0x2);
    write_le_word(reg, 69 * 4, 0x2);
    write_le_word(reg, 70 * 4, 0x40);

    write_le_word(reg, 128 * 4, iova + DATA_RLC_OFFSET as u32);
    write_le_word(reg, 129 * 4, iova + DATA_RPS_OFFSET as u32);
    write_le_word(reg, 131 * 4, iova + DATA_PPS_OFFSET as u32);
    write_le_word(reg, 140 * 4, iova + DATA_RCB_STRMD_OFFSET as u32);
    write_le_word(reg, 141 * 4, 0x0000_00c0);
    write_le_word(reg, 148 * 4, iova + DATA_RCB_INTRA_OFFSET as u32);
    write_le_word(reg, 149 * 4, 0x0000_0200);
    write_le_word(reg, 168 * 4, iova + DATA_OUT_OFFSET as u32);
    write_le_word(reg, 216 * 4, iova + DATA_COLMV_OFFSET as u32);

    // Link node header overlaid at start of REGS_OFFSET (word 0..5).
    write_le_word(reg, 0, iova + DATA_OUT_OFFSET as u32);
    write_le_word(reg, 4, 0x7654_3212);
    write_le_word(reg, 8, iova + REG_DEBUG_OFFSET as u32);
    write_le_word(reg, 12, iova + REG_SEG0_OFFSET as u32);
    write_le_word(reg, 16, iova + REG_SEG1_OFFSET as u32);
    write_le_word(reg, 20, iova + REG_SEG2_OFFSET as u32);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warmup_buffer_encodes_expected_link_node_and_addresses() {
        let mut buf = [0u8; HACK_BUF_BYTES];
        let base = 0x2000_0000u32;
        populate_warmup_buffer(&mut buf, base);

        let word =
            |off: usize| -> u32 { u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()) };
        assert_eq!(word(REGS_OFFSET), base + DATA_OUT_OFFSET as u32);
        assert_eq!(word(REGS_OFFSET + 4), 0x7654_3212);
        assert_eq!(word(REGS_OFFSET + 64 * 4), RK3576_HACK_MAGIC);
        assert_eq!(word(REGS_OFFSET + 128 * 4), base + DATA_RLC_OFFSET as u32);
        assert_eq!(word(REGS_OFFSET + 168 * 4), base + DATA_OUT_OFFSET as u32);
    }
}
