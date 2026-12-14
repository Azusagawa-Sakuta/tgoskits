//! Register definitions for the Rockchip RK3576 VDPU383 (`rkvdec`) block.
//!
//! Hardware window breakdown (`rkvdec@27b00000` in RK3576 DT):
//! - `regs` (`+0x100`, length `0x600`): core decoder register file (`0..360`).
//! - `link` (`+0x000`, length `0x100`): CCU/link control and direct-mode IRQ/start.

/// Total number of 32-bit registers exposed by the VDPU383 register file.
pub const REG_COUNT: usize = 360;

/// Register word index containing the hardware version / product id.
pub const REG_ID: usize = 0;
/// Register word index selecting the active video coding format.
pub const REG_FMT: usize = 8;
/// Register word index carrying completion / error status flags.
pub const REG_STATUS: usize = 15;
/// Register word index carrying decoder enable / error concealment control.
pub const REG_EN: usize = 16;
/// Register word index holding the stream base address (and post-run readback cursor).
pub const REG_RLC_BASE: usize = 128;

/// Bit mask extracting the codec format field from `regs[REG_FMT]`.
pub const FORMAT_MASK: u32 = 0x3ff;

/// VDPU383 cache control registers in the `regs` MMIO window.
pub mod cache {
    /// Cache0 control register byte offset (`RKVDEC_REG_CACHE0_SIZE_BASE`).
    pub const CACHE0_SIZE_OFFSET: usize = 0x51c;
    /// Cache0 invalidation register byte offset (`RKVDEC_REG_CLR_CACHE0_BASE`).
    pub const CLR_CACHE0_OFFSET: usize = 0x510;
    /// Maximum outstanding AXI read limit register byte offset (`RKVDEC_REG_MAX_READS`).
    pub const MAX_READS_OFFSET: usize = 0x518;

    /// Permit cacheable AXI reads.
    pub const PERMIT_CACHEABLE: u32 = 1 << 0;
    /// Permit read allocation in the decoder L1 cache.
    pub const PERMIT_READ_ALLOCATE: u32 = 1 << 1;
    /// Select 64-byte cache line size.
    pub const LINE_SIZE_64_BYTES: u32 = 1 << 4;
    /// Default cache configuration programmed before each frame.
    pub const CACHE_CTRL_DEFAULT: u32 =
        PERMIT_CACHEABLE | PERMIT_READ_ALLOCATE | LINE_SIZE_64_BYTES;
    /// Default outstanding read limit programmed before each frame.
    pub const MAX_READS_DEFAULT: u32 = 0x1c;
}

/// Control registers in the `link` MMIO window (`0x27b0_0000`, length `0x100`).
pub mod link {
    /// CCU mode register offset.
    pub const CCU_MODE: usize = 0x00;
    /// Link table physical/IOVA address offset (used by link-mode warmup).
    pub const ADDR: usize = 0x04;
    /// Link mode select register offset.
    pub const MODE: usize = 0x08;
    /// Link configuration kick register offset.
    pub const CFG: usize = 0x0c;
    /// Link enable register offset.
    pub const EN: usize = 0x18;
    /// Direct-mode frame start register offset.
    pub const START: usize = 0x40;
    /// Soft reset trigger register offset (`RKVDEC_START` / IP reset).
    pub const IP_RESET: usize = 0x44;
    /// Interrupt pending / write-1-to-clear register offset (`irq_base`).
    pub const IRQ: usize = 0x48;
    /// Hardware status register offset (`status_base`).
    pub const STATUS: usize = 0x4c;
    /// IP watchdog timeout threshold register offset.
    pub const TIMEOUT: usize = 0x54;
    /// IP function / IRQ enable control register offset (`ip_en_base`).
    pub const IP_EN: usize = 0x58;

    /// Bit set in `START` to launch a direct-mode decode task.
    pub const START_EN: u32 = 1 << 0;
    /// Active low bits in `IRQ` indicating an interrupt event.
    pub const IRQ_BITS: u32 = 0x3;
    /// Hi16 write-enable/clear value for active `IRQ` bits.
    pub const IRQ_CLEAR: u32 = 0x0003_0000;
    /// Active low bits in `STATUS` reporting frame finish / error reasons.
    pub const STATUS_BITS: u32 = 0x3ff;
    /// Hi16 write-enable/clear value for `STATUS` bits.
    pub const STATUS_CLEAR: u32 = 0x03ff_0000;
    /// Hi16 clear-all value used during reset and errata warmup teardown.
    pub const CLEAR_ALL: u32 = 0xffff_0000;

    /// Default IP timeout threshold written before launching a task.
    pub const TIMEOUT_DEFAULT: u32 = 0x007f_ffff;
    /// Default IP enable value for direct mode (`ip_en_val`).
    pub const IP_EN_DEFAULT: u32 = 0x0100_0000;
    /// Bit masking/disabling the IP interrupt in `IP_EN`.
    pub const IP_IRQ_MASK_BIT: u32 = 1 << 15;

    /// Trigger bit written to `IP_RESET`.
    pub const RESET_EN: u32 = 1 << 0;
    /// Bit polled in `STATUS` to observe IP soft-reset completion.
    pub const RESET_RDY: u32 = 1 << 11;
    /// Hi16 clear value for the `RESET_RDY` bit in `STATUS`.
    pub const RESET_RDY_CLEAR: u32 = 0x0800_0000;
}

/// Status bit definitions returned in `link::STATUS` and copied into `regs[15]`.
pub mod status {
    /// Frame completed without fatal hardware errors.
    pub const FRAME_RDY: u32 = 1 << 0;
    /// Bitstream syntax/CABAC decode error reported by hardware.
    pub const STRM_ERROR: u32 = 1 << 1;
    /// Core watchdog timeout bit.
    pub const CORE_TIMEOUT: u32 = 1 << 2;
    /// Link/IP watchdog timeout bit.
    pub const IP_TIMEOUT: u32 = 1 << 3;
    /// AXI bus error bit.
    pub const BUS_ERROR: u32 = 1 << 4;
    /// Bitstream buffer empty bit.
    pub const BUFFER_EMPTY: u32 = 1 << 5;
    /// Colocated MV reference error bit.
    pub const COLMV_REF_ERROR: u32 = 1 << 6;
    /// Combined mask of hardware error/timeout status bits (`err_mask`).
    pub const ERR_MASK: u32 = 0x3fe;
    /// Link-mode completion bit observed in `link::STATUS` (`0x4800` with `RESET_RDY`) after RK3576 warmup.
    pub const LINK_DONE: u32 = 1 << 14;
}

/// Codec format identifiers encoded in `regs[REG_FMT] & FORMAT_MASK`.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RkvdecFormat {
    /// HEVC / H.265 decode.
    H265 = 0,
    /// AVC / H.264 decode.
    H264 = 1,
    /// VP9 decode.
    Vp9  = 2,
    /// AVS2 decode.
    Avs2 = 3,
    /// AV1 decode.
    Av1  = 4,
}

impl RkvdecFormat {
    /// Decode format value from `regs[REG_FMT]`.
    pub const fn from_reg(reg8: u32) -> Option<Self> {
        match reg8 & FORMAT_MASK {
            0 => Some(Self::H265),
            1 => Some(Self::H264),
            2 => Some(Self::Vp9),
            3 => Some(Self::Avs2),
            4 => Some(Self::Av1),
            _ => None,
        }
    }
}

/// Address registers populated with dma-buf file descriptors for H.264 decode.
pub const ADDR_REGS_H264: &[u16] = &[
    128, 129, 130, 131, 132, 133, 134, 140, 142, 144, 146, 148, 150, 152, 154, 156, 158, 168, 169,
    170, 171, 172, 173, 174, 175, 176, 177, 178, 179, 180, 181, 182, 183, 184, 185, 192, 194, 195,
    196, 197, 198, 199, 200, 201, 202, 203, 204, 205, 206, 207, 208, 209, 210, 216, 217, 218, 219,
    220, 221, 222, 223, 224, 225, 226, 227, 228, 229, 230, 231, 232,
];

/// Address registers populated with dma-buf file descriptors for H.265/VP9/AVS2 decode.
pub const ADDR_REGS_H265_VP9_AVS2: &[u16] = &[
    128, 129, 130, 131, 132, 133, 134, 140, 142, 144, 146, 148, 150, 152, 154, 156, 158, 160, 168,
    169, 170, 171, 172, 173, 174, 175, 176, 177, 178, 179, 180, 181, 182, 183, 184, 185, 192, 194,
    195, 196, 197, 198, 199, 200, 201, 202, 203, 204, 205, 206, 207, 208, 209, 210, 216, 217, 218,
    219, 220, 221, 222, 223, 224, 225, 226, 227, 228, 229, 230, 231, 232,
];

/// Address registers populated with dma-buf file descriptors for AV1 decode.
pub const ADDR_REGS_AV1: &[u16] = &[
    128, 131, 133, 134, 140, 142, 144, 146, 148, 150, 152, 154, 156, 158, 160, 168, 169, 170, 171,
    172, 173, 174, 175, 176, 177, 178, 179, 180, 181, 182, 183, 184, 185, 192, 194, 195, 196, 197,
    198, 199, 200, 201, 202, 203, 204, 205, 206, 207, 208, 209, 210, 216, 217, 218, 219, 220, 221,
    222, 223, 224, 225, 226, 227, 228, 229, 230, 231, 232,
];

/// Return the dma-buf FD translation table for the given VDPU383 codec format.
pub const fn addr_reg_indices(format: RkvdecFormat) -> &'static [u16] {
    match format {
        RkvdecFormat::H264 => ADDR_REGS_H264,
        RkvdecFormat::H265 | RkvdecFormat::Vp9 | RkvdecFormat::Avs2 => ADDR_REGS_H265_VP9_AVS2,
        RkvdecFormat::Av1 => ADDR_REGS_AV1,
    }
}
