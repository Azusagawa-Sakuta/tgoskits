//! RK3576 H.264 power-up workaround. Some starts corrupt row 4 of each
//! eight-row group. The dedicated 32x32 job primes the decoder before use.
//!
//! Fixed hardware payloads from Rockchip's mpp_hack_rk3576.c (MIT option).
//! Copyright (c) 2024 Rockchip Electronics Co., Ltd. See NOTICE-RK3576.
//! Use direct submission, with private page-aligned scratch slots in our
//! coherent allocation. No linked command list or external IRQ is needed.

use super::{AREA, Decoder, Error, ROW};

const SCRATCH: usize = ROW as usize + 10 * 65536;
const STREAM: usize = SCRATCH;
const PARAMS: usize = SCRATCH + 0x1000;
const REFS: usize = SCRATCH + 0x2000;
const STREAM_ROW: usize = SCRATCH + 0x3000;
const INTRA_ROW: usize = SCRATCH + 0x4000;
const YUV: usize = SCRATCH + 0x5000;
const MOTION: usize = SCRATCH + 0x6000;
const _: () = assert!(MOTION + 4096 <= AREA);

const SLICE: [u8; 32] = [
    0, 0, 1, 0x65, 0x88, 0x82, 0x0b, 1, 0x2f, 8, 0xc5, 0, 1, 0x51, 0x78, 0xe0, 0, 0x24, 0xf7, 0x1c,
    0, 4, 0xcc, 0xeb, 0x89, 0xd7, 0x80, 0, 0, 0, 0, 0,
];
const GLOBALS: [u8; 28] = [
    0x40, 0x26, 0, 0x10, 4, 8, 0, 8, 0x80, 1, 0, 0, 0, 0x40, 1, 0xd8, 7, 0x7c, 0x7a, 0, 0, 0, 0, 4,
    0, 0, 0, 0,
];

impl Decoder {
    pub(super) fn prime(&mut self, clock: impl FnMut() -> u64) -> Result<(), Error> {
        // Called once, before the zeroed DMA workspace has been given to the device.
        let area = self.area.as_mut().ok_or(Error::Quarantined)?;
        area.write_with_cpu(PARAMS + GLOBALS.len(), |buf| {
            buf[STREAM..STREAM + SLICE.len()].copy_from_slice(&SLICE);
            buf[PARAMS..].copy_from_slice(&GLOBALS);
        });
        let regs = &mut self.regs;
        regs.clear();
        // These control words and the padded parameter length are specific
        // to the RK3576 priming job, not derived from a user bitstream.
        for (index, word) in [
            (8, 1),
            (13, 0xffff),
            (16, 0x101),
            (20, u32::MAX),
            (21, 0x3ff3_ffff),
            (64, 0x7654_3210),
            (66, SLICE.len() as u32),
            (67, 0xa8),
            (68, 2),
            (69, 2),
            (70, 64),
            (141, 192),
            (149, 512),
        ] {
            regs.reg(index, word);
        }
        for (index, offset) in [
            (128, STREAM),
            (129, REFS),
            (131, PARAMS),
            (140, STREAM_ROW),
            (148, INTRA_ROW),
            (168, YUV),
            (216, MOTION),
        ] {
            regs.reg(index, self.bus + offset as u32);
        }
        regs.write(0x54, 0x7ffff);
        regs.write(0x58, 0);
        self.submit(clock)?;
        // A ready bit alone does not establish that the core wrote a picture.
        // This checks the priming job only. Real frames need independent hashes.
        let area = self.area.as_ref().ok_or(Error::Quarantined)?;
        if !area.as_slice_cpu()[YUV..YUV + 32 * 32]
            .iter()
            .all(|&y| y == 0x51)
        {
            return Err(Error::WarmupOutput);
        }
        Ok(())
    }
}
