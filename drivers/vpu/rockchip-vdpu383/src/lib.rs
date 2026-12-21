//! Low-level portable (`#![no_std]`) device driver for the Rockchip RK3576
//! VDPU383 hardware video decoder (`rockchip,rkv-decoder-rk3576`).

#![no_std]

#[cfg(test)]
extern crate std;

pub mod mpp;
pub mod registers;
pub mod warmup;

use core::ptr::NonNull;

use mpp::{ReadWindow, WriteRange};
use registers::{
    REG_COUNT, REG_ID, REG_RLC_BASE, REG_STATUS,
    cache::{
        CACHE_CTRL_DEFAULT, CACHE0_SIZE_OFFSET, CLR_CACHE0_OFFSET, MAX_READS_DEFAULT,
        MAX_READS_OFFSET,
    },
    link::{
        CLEAR_ALL, IP_EN, IP_EN_DEFAULT, IP_IRQ_MASK_BIT, IP_RESET, IRQ, RESET_EN, RESET_RDY,
        RESET_RDY_CLEAR, START, START_EN, STATUS, TIMEOUT, TIMEOUT_DEFAULT,
    },
    status::ERR_MASK,
};

/// Errors surfaced by the VDPU383 hardware runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VdpuError {
    /// Failed to allocate coherent DMA memory for the power-on warmup buffer.
    #[error("VDPU383 DMA allocation failed")]
    DmaAlloc,
    /// DMA memory address exceeds the 32-bit device addressing range.
    #[error("VDPU383 DMA address exceeds 32-bit range")]
    AddressAbove32Bit,
    /// Invalid hardware or buffer configuration.
    #[error("VDPU383 configuration is invalid")]
    InvalidConfig,
    /// Power-on 32x32 link warmup did not complete before timeout.
    #[error("VDPU383 warmup sequence timed out")]
    WarmupTimeout,
    /// Power-on 32x32 link warmup reported an incomplete or error status.
    #[error("VDPU383 warmup failed with status {0:#x}")]
    WarmupFailed(u32),
    /// Soft reset did not assert `RESET_RDY` within the timeout.
    #[error("VDPU383 IP reset timed out")]
    ResetTimeout,
    /// Device failed reset/recovery and is faulted until platform re-initialization.
    #[error("VDPU383 device is faulted after failed recovery")]
    DeviceFaulted,
}

/// Abstract MMIO access to VDPU383 `regs` (`+0x100`) and `link` (`+0x000`).
pub trait VdpuMmio {
    /// Read a 32-bit register from `regs`.
    fn read_reg(&self, byte_offset: usize) -> u32;
    /// Write a 32-bit register in `regs`.
    fn write_reg(&mut self, byte_offset: usize, value: u32);
    /// Read a 32-bit register from `link`.
    fn read_link(&self, byte_offset: usize) -> u32;
    /// Write a 32-bit register in `link`.
    fn write_link(&mut self, byte_offset: usize, value: u32);
    /// Issue a device write memory barrier before triggering execution.
    fn write_barrier(&self);
}

/// Volatile MMIO handle over platform-mapped VDPU383 register windows.
#[derive(Clone, Copy)]
pub struct RawMmio {
    regs: NonNull<u8>,
    link: NonNull<u8>,
}

// SAFETY: `RawMmio` wraps static device MMIO virtual mappings owned by the
// platform glue; task-level programming and hard-IRQ acknowledgement touch
// disjoint registers or are serialized by protocol phase.
unsafe impl Send for RawMmio {}
// SAFETY: concurrent hard-IRQ read/clear of `link::IRQ`/`link::STATUS` only runs
// while a frame is in flight and task-context finishes before freeing MMIO.
unsafe impl Sync for RawMmio {}

impl RawMmio {
    /// Wrap platform-mapped `regs` (`0x27b00100`) and `link` (`0x27b00000`) bases.
    pub const fn new(regs: NonNull<u8>, link: NonNull<u8>) -> Self {
        Self { regs, link }
    }
}

impl VdpuMmio for RawMmio {
    fn read_reg(&self, byte_offset: usize) -> u32 {
        // SAFETY: `byte_offset` stays within the 0x600-byte `regs` window and is 4-byte aligned.
        unsafe {
            self.regs
                .as_ptr()
                .add(byte_offset)
                .cast::<u32>()
                .read_volatile()
        }
    }

    fn write_reg(&mut self, byte_offset: usize, value: u32) {
        // SAFETY: `byte_offset` stays within the 0x600-byte `regs` window and is 4-byte aligned.
        unsafe {
            self.regs
                .as_ptr()
                .add(byte_offset)
                .cast::<u32>()
                .write_volatile(value);
        }
    }

    fn read_link(&self, byte_offset: usize) -> u32 {
        // SAFETY: `byte_offset` stays within the 0x100-byte `link` window and is 4-byte aligned.
        unsafe {
            self.link
                .as_ptr()
                .add(byte_offset)
                .cast::<u32>()
                .read_volatile()
        }
    }

    fn write_link(&mut self, byte_offset: usize, value: u32) {
        // SAFETY: `byte_offset` stays within the 0x100-byte `link` window and is 4-byte aligned.
        unsafe {
            self.link
                .as_ptr()
                .add(byte_offset)
                .cast::<u32>()
                .write_volatile(value);
        }
    }

    fn write_barrier(&self) {
        #[cfg(target_arch = "aarch64")]
        // SAFETY: `dsb sy` orders MMIO/DMA writes before starting the decoder.
        unsafe {
            core::arch::asm!("dsb sy", options(nostack, preserves_flags));
        }
        #[cfg(not(target_arch = "aarch64"))]
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    }
}

/// Core hardware controller for VDPU383 direct-mode task execution.
pub struct Vdpu383Core<M: VdpuMmio> {
    mmio: M,
    faulted: bool,
}

impl<M: VdpuMmio> Vdpu383Core<M> {
    /// Wrap a VDPU383 MMIO backend.
    pub const fn new(mmio: M) -> Self {
        Self {
            mmio,
            faulted: false,
        }
    }

    /// Return whether the core has been marked faulted after a failed reset/recovery.
    pub fn is_faulted(&self) -> bool {
        self.faulted
    }

    /// Mark the core faulted so subsequent tasks are rejected.
    pub fn mark_faulted(&mut self) {
        self.faulted = true;
    }

    /// Borrow the underlying MMIO handle (for IRQ acknowledgment).
    pub fn mmio(&self) -> &M {
        &self.mmio
    }

    /// Read `regs[0]`, returning the hardware version / product id word.
    pub fn read_id(&self) -> u32 {
        self.mmio.read_reg(REG_ID * 4)
    }

    /// Program the requested register slices and kick the decoder asynchronously.
    ///
    /// Returns the original `regs[REG_RLC_BASE]` stream address used later by
    /// [`Self::finish_task`] to compute `dec_length`, or [`VdpuError::DeviceFaulted`]
    /// if a prior reset/recovery failure offline-faulted the core.
    pub fn start_task(
        &mut self,
        regs: &[u32; REG_COUNT],
        write_ranges: &[WriteRange],
    ) -> Result<u32, VdpuError> {
        if self.faulted {
            return Err(VdpuError::DeviceFaulted);
        }

        self.mmio.write_reg(CACHE0_SIZE_OFFSET, CACHE_CTRL_DEFAULT);
        self.mmio.write_reg(CLR_CACHE0_OFFSET, 1);
        self.mmio.write_reg(MAX_READS_OFFSET, MAX_READS_DEFAULT);

        for range in write_ranges {
            let start = range.start_word.min(REG_COUNT);
            let end = start.saturating_add(range.word_count).min(REG_COUNT);
            for (idx, &val) in regs[start..end].iter().enumerate() {
                self.mmio.write_reg((start + idx) * 4, val);
            }
        }

        // Program IP timeout and unmask interrupt, then trigger hardware start.
        self.mmio.write_link(TIMEOUT, TIMEOUT_DEFAULT);
        self.mmio.write_link(IP_EN, IP_EN_DEFAULT);
        self.mmio.write_barrier();
        self.mmio.write_link(START, START_EN);

        Ok(regs[REG_RLC_BASE])
    }

    /// Acknowledge and clear a pending VDPU383 hardware interrupt in `link`.
    ///
    /// Safe to execute in hard-IRQ context provided only this routine touches
    /// `link::IRQ` and `link::STATUS` while a frame is active. Clears all
    /// pending bits whenever `link::IRQ != 0` so a level-triggered interrupt
    /// line cannot re-fire unexpectedly.
    pub fn ack_irq_from_isr(mmio: &mut M) -> Option<u32> {
        let irq_val = mmio.read_link(IRQ);
        if irq_val == 0 {
            return None;
        }
        mmio.write_link(IRQ, CLEAR_ALL);

        let status = mmio.read_link(STATUS);
        mmio.write_link(STATUS, CLEAR_ALL);
        Some(status)
    }

    /// Copy back requested read windows, populate synthesized `reg[15]` / `reg[128]`,
    /// and return whether hardware signaled an error (`status & ERR_MASK != 0`).
    pub fn finish_task(
        &self,
        strm_addr: u32,
        irq_status: u32,
        read_windows: &[ReadWindow],
        readback: &mut [u32; REG_COUNT],
    ) -> bool {
        for window in read_windows {
            let start = window.first_word.min(REG_COUNT);
            let end = start.saturating_add(window.word_count).min(REG_COUNT);
            for (idx, slot) in readback[start..end].iter_mut().enumerate() {
                *slot = self.mmio.read_reg((start + idx) * 4);
            }
        }
        readback[REG_STATUS] = irq_status;

        let dec_get = self.mmio.read_reg(REG_RLC_BASE * 4);
        let dec_length = dec_get.wrapping_sub(strm_addr);
        readback[REG_RLC_BASE] = dec_length << 10;

        irq_status & ERR_MASK != 0
    }

    /// Copy back requested read windows and, when hardware signaled an error
    /// status bit, run internal IP reset to confirm the core is back in idle.
    ///
    /// If `reset_ip` fails, marks the core faulted and returns the reset error so
    /// the caller stops scheduling new tasks and preserves active DMA mappings.
    pub fn finish_task_and_recover(
        &mut self,
        strm_addr: u32,
        irq_status: u32,
        read_windows: &[ReadWindow],
        readback: &mut [u32; REG_COUNT],
        clock_ns: &mut dyn FnMut() -> u64,
    ) -> Result<bool, VdpuError> {
        let had_err = self.finish_task(strm_addr, irq_status, read_windows, readback);
        if had_err && let Err(err) = self.reset_ip(clock_ns) {
            self.faulted = true;
            return Err(err);
        }
        Ok(had_err)
    }

    /// Recover the core after a completion timeout: try IP soft-reset first,
    /// then invoke `fallback` (such as platform CRU resets + power-on warmup).
    ///
    /// Marks the core faulted if neither recovery step succeeds.
    pub fn recover_after_timeout<F>(
        &mut self,
        clock_ns: &mut dyn FnMut() -> u64,
        mut fallback: F,
    ) -> Result<(), VdpuError>
    where
        F: FnMut(&mut M, &mut dyn FnMut() -> u64) -> Result<(), VdpuError>,
    {
        if self.faulted {
            return Err(VdpuError::DeviceFaulted);
        }
        if self.reset_ip(clock_ns).is_ok() {
            return Ok(());
        }
        match fallback(&mut self.mmio, clock_ns) {
            Ok(()) => {
                self.faulted = false;
                Ok(())
            }
            Err(err) => {
                self.faulted = true;
                Err(err)
            }
        }
    }

    /// Trigger the VDPU383 internal IP/MMU reset (`rkvdec_vdpu383_reset`).
    pub fn reset_ip(&mut self, clock_ns: &mut dyn FnMut() -> u64) -> Result<(), VdpuError> {
        self.mmio.write_link(IP_EN, IP_EN_DEFAULT | IP_IRQ_MASK_BIT);
        self.mmio.write_link(IP_RESET, RESET_EN);

        let deadline = clock_ns().saturating_add(200_000);
        let mut timed_out = false;
        loop {
            if self.mmio.read_link(STATUS) & RESET_RDY != 0 {
                break;
            }
            if clock_ns() >= deadline {
                timed_out = true;
                break;
            }
            core::hint::spin_loop();
        }

        self.mmio.write_link(STATUS, RESET_RDY_CLEAR);
        self.mmio.write_link(IRQ, CLEAR_ALL);
        self.mmio.write_link(STATUS, CLEAR_ALL);
        self.mmio.write_link(
            IP_EN,
            if timed_out {
                IP_EN_DEFAULT | IP_IRQ_MASK_BIT
            } else {
                IP_EN_DEFAULT
            },
        );

        if timed_out {
            Err(VdpuError::ResetTimeout)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;
    use std::vec::Vec;

    use super::*;

    struct FakeMmio {
        regs: RefCell<[u32; REG_COUNT]>,
        link: RefCell<[u32; 0x100 / 4]>,
        log: RefCell<Vec<(&'static str, usize, u32)>>,
    }

    impl FakeMmio {
        fn new() -> Self {
            Self {
                regs: RefCell::new([0; REG_COUNT]),
                link: RefCell::new([0; 0x100 / 4]),
                log: RefCell::new(Vec::new()),
            }
        }
    }

    impl VdpuMmio for FakeMmio {
        fn read_reg(&self, byte_offset: usize) -> u32 {
            self.regs.borrow()[byte_offset / 4]
        }

        fn write_reg(&mut self, byte_offset: usize, value: u32) {
            self.regs.borrow_mut()[byte_offset / 4] = value;
            self.log.borrow_mut().push(("reg", byte_offset, value));
        }

        fn read_link(&self, byte_offset: usize) -> u32 {
            self.link.borrow()[byte_offset / 4]
        }

        fn write_link(&mut self, byte_offset: usize, value: u32) {
            self.link.borrow_mut()[byte_offset / 4] = value;
            self.log.borrow_mut().push(("link", byte_offset, value));
        }

        fn write_barrier(&self) {
            self.log.borrow_mut().push(("barrier", 0, 0));
        }
    }

    #[test]
    fn start_task_writes_cache_then_slices_then_link_start_last() {
        let mut core = Vdpu383Core::new(FakeMmio::new());
        let mut regs = [0u32; REG_COUNT];
        regs[8] = 1;
        regs[128] = 0x5000_0000;
        let ranges = [
            WriteRange {
                start_word: 8,
                word_count: 1,
            },
            WriteRange {
                start_word: 128,
                word_count: 1,
            },
        ];

        let strm_addr = core.start_task(&regs, &ranges).unwrap();
        assert_eq!(strm_addr, 0x5000_0000);

        let log = core.mmio().log.borrow();
        let last = log.last().copied().unwrap();
        assert_eq!(last, ("link", START, START_EN));
        let barrier_pos = log.iter().position(|e| e.0 == "barrier").unwrap();
        assert_eq!(barrier_pos, log.len() - 2);
        assert!(
            log.iter()
                .any(|e| *e == ("reg", CACHE0_SIZE_OFFSET, CACHE_CTRL_DEFAULT))
        );
        assert!(log.iter().any(|e| *e == ("reg", 8 * 4, 1)));
        assert!(log.iter().any(|e| *e == ("reg", 128 * 4, 0x5000_0000)));
    }

    #[test]
    fn ack_irq_and_finish_task_synthesize_status_and_dec_length() {
        let mut mmio = FakeMmio::new();
        mmio.link.borrow_mut()[IRQ / 4] = 1;
        mmio.link.borrow_mut()[STATUS / 4] = registers::status::FRAME_RDY;
        mmio.regs.borrow_mut()[REG_RLC_BASE] = 0x5000_0100;

        let status = Vdpu383Core::ack_irq_from_isr(&mut mmio).unwrap();
        assert_eq!(status, registers::status::FRAME_RDY);
        assert_eq!(mmio.link.borrow()[IRQ / 4], CLEAR_ALL);
        assert_eq!(mmio.link.borrow()[STATUS / 4], CLEAR_ALL);

        let core = Vdpu383Core::new(mmio);
        let mut readback = [0u32; REG_COUNT];
        let had_error = core.finish_task(
            0x5000_0000,
            status,
            &[ReadWindow {
                first_word: REG_STATUS,
                word_count: 1,
                user_dst: 0,
            }],
            &mut readback,
        );
        assert!(!had_error);
        assert_eq!(readback[REG_STATUS], registers::status::FRAME_RDY);
        assert_eq!(readback[REG_RLC_BASE], 0x100 << 10);
    }

    #[test]
    fn timeout_recovery_succeeds_and_allows_subsequent_decode() {
        let mmio = FakeMmio::new();
        mmio.link.borrow_mut()[STATUS / 4] = RESET_RDY;
        let mut core = Vdpu383Core::new(mmio);

        let mut regs = [0u32; REG_COUNT];
        regs[REG_RLC_BASE] = 0x4000_0000;
        let ranges = [WriteRange {
            start_word: REG_RLC_BASE,
            word_count: 1,
        }];

        // Initial task starts cleanly, then simulates a completion timeout.
        core.start_task(&regs, &ranges).unwrap();
        let mut now_ns = 0u64;
        let mut clock = || {
            now_ns += 1_000;
            now_ns
        };
        core.recover_after_timeout(&mut clock, |_mmio, _clk| {
            panic!("fallback should not run when IP reset reports RESET_RDY");
        })
        .unwrap();
        assert!(!core.is_faulted());

        // Subsequent decode runs normally after recovery.
        core.mmio().log.borrow_mut().clear();
        let strm_addr = core.start_task(&regs, &ranges).unwrap();
        assert_eq!(strm_addr, 0x4000_0000);
        assert!(
            core.mmio()
                .log
                .borrow()
                .iter()
                .any(|e| *e == ("link", START, START_EN))
        );
    }

    #[test]
    fn timeout_recovery_failure_marks_faulted_and_rejects_subsequent_tasks() {
        let mut core = Vdpu383Core::new(FakeMmio::new());
        let mut regs = [0u32; REG_COUNT];
        regs[REG_RLC_BASE] = 0x4000_0000;
        let ranges = [WriteRange {
            start_word: REG_RLC_BASE,
            word_count: 1,
        }];

        core.start_task(&regs, &ranges).unwrap();
        let mut now_ns = 0u64;
        let mut clock = || {
            now_ns += 50_000;
            now_ns
        };
        let err = core
            .recover_after_timeout(&mut clock, |_mmio, _clk| Err(VdpuError::WarmupTimeout))
            .unwrap_err();
        assert_eq!(err, VdpuError::WarmupTimeout);
        assert!(core.is_faulted());

        core.mmio().log.borrow_mut().clear();
        assert_eq!(
            core.start_task(&regs, &ranges),
            Err(VdpuError::DeviceFaulted)
        );
        assert!(core.mmio().log.borrow().is_empty());
    }

    #[test]
    fn finish_task_hw_error_reset_failure_marks_faulted_and_blocks_future_work() {
        let mut core = Vdpu383Core::new(FakeMmio::new());
        let mut regs = [0u32; REG_COUNT];
        regs[REG_RLC_BASE] = 0x5000_0000;
        let ranges = [WriteRange {
            start_word: REG_RLC_BASE,
            word_count: 1,
        }];

        let strm_addr = core.start_task(&regs, &ranges).unwrap();
        let mut readback = [0u32; REG_COUNT];
        let mut now_ns = 0u64;
        let mut clock = || {
            now_ns += 50_000;
            now_ns
        };
        let err = core
            .finish_task_and_recover(
                strm_addr,
                registers::status::BUS_ERROR | registers::status::CORE_TIMEOUT,
                &[],
                &mut readback,
                &mut clock,
            )
            .unwrap_err();
        assert_eq!(err, VdpuError::ResetTimeout);
        assert_eq!(
            readback[REG_STATUS],
            registers::status::BUS_ERROR | registers::status::CORE_TIMEOUT
        );
        assert!(core.is_faulted());

        core.mmio().log.borrow_mut().clear();
        assert_eq!(
            core.start_task(&regs, &ranges),
            Err(VdpuError::DeviceFaulted)
        );
        assert!(core.mmio().log.borrow().is_empty());
    }

    #[test]
    fn finish_task_hw_error_reset_success_allows_subsequent_decode() {
        let mmio = FakeMmio::new();
        mmio.link.borrow_mut()[STATUS / 4] = RESET_RDY;
        let mut core = Vdpu383Core::new(mmio);
        let mut regs = [0u32; REG_COUNT];
        regs[REG_RLC_BASE] = 0x5000_0000;
        let ranges = [WriteRange {
            start_word: REG_RLC_BASE,
            word_count: 1,
        }];

        let strm_addr = core.start_task(&regs, &ranges).unwrap();
        let mut readback = [0u32; REG_COUNT];
        let mut now_ns = 0u64;
        let mut clock = || {
            now_ns += 1_000;
            now_ns
        };
        let had_err = core
            .finish_task_and_recover(
                strm_addr,
                registers::status::STRM_ERROR,
                &[],
                &mut readback,
                &mut clock,
            )
            .unwrap();
        assert!(had_err);
        assert!(!core.is_faulted());
        assert!(core.start_task(&regs, &ranges).is_ok());
    }

    struct WarmupMmio {
        regs: RefCell<[u32; REG_COUNT]>,
        link: RefCell<[u32; 0x100 / 4]>,
        log: RefCell<Vec<(&'static str, usize, u32)>>,
        warmup_irq: u32,
        warmup_status: u32,
        warmup_started: RefCell<bool>,
    }

    impl WarmupMmio {
        fn new(warmup_irq: u32, warmup_status: u32) -> Self {
            Self {
                regs: RefCell::new([0; REG_COUNT]),
                link: RefCell::new([0; 0x100 / 4]),
                log: RefCell::new(Vec::new()),
                warmup_irq,
                warmup_status,
                warmup_started: RefCell::new(false),
            }
        }
    }

    impl VdpuMmio for WarmupMmio {
        fn read_reg(&self, byte_offset: usize) -> u32 {
            self.regs.borrow()[byte_offset / 4]
        }

        fn write_reg(&mut self, byte_offset: usize, value: u32) {
            self.regs.borrow_mut()[byte_offset / 4] = value;
            self.log.borrow_mut().push(("reg", byte_offset, value));
        }

        fn read_link(&self, byte_offset: usize) -> u32 {
            if *self.warmup_started.borrow() {
                if byte_offset == IRQ {
                    return self.warmup_irq;
                }
                if byte_offset == STATUS {
                    return self.warmup_status;
                }
            }
            self.link.borrow()[byte_offset / 4]
        }

        fn write_link(&mut self, byte_offset: usize, value: u32) {
            if byte_offset == registers::link::CFG && value == 1 {
                *self.warmup_started.borrow_mut() = true;
            }
            self.link.borrow_mut()[byte_offset / 4] = value;
            self.log.borrow_mut().push(("link", byte_offset, value));
        }

        fn write_barrier(&self) {
            self.log.borrow_mut().push(("barrier", 0, 0));
        }
    }

    fn run_timeout_warmup_with_status(
        status: u32,
    ) -> (Result<(), VdpuError>, bool, Result<u32, VdpuError>, bool) {
        let mut core = Vdpu383Core::new(WarmupMmio::new(1, status));
        let mut regs = [0u32; REG_COUNT];
        regs[REG_RLC_BASE] = 0x4000_0000;
        let ranges = [WriteRange {
            start_word: REG_RLC_BASE,
            word_count: 1,
        }];

        core.start_task(&regs, &ranges).unwrap();
        let mut now_ns = 0u64;
        let mut clock = || {
            now_ns += 50_000;
            now_ns
        };
        let recover_res = core.recover_after_timeout(&mut clock, |mmio, clk| {
            warmup::run_link_warmup(mmio, 0x2000_1000, clk)
        });
        let faulted = core.is_faulted();
        core.mmio().log.borrow_mut().clear();
        let next_res = core.start_task(&regs, &ranges);
        let next_started = !core.mmio().log.borrow().is_empty();
        (recover_res, faulted, next_res, next_started)
    }

    #[test]
    fn timeout_warmup_bus_error_marks_faulted_and_blocks_next_frame() {
        let status = registers::status::BUS_ERROR | registers::status::FRAME_RDY;
        let (recover_res, faulted, next_res, next_started) = run_timeout_warmup_with_status(status);
        assert_eq!(recover_res, Err(VdpuError::WarmupFailed(status)));
        assert!(faulted);
        assert_eq!(next_res, Err(VdpuError::DeviceFaulted));
        assert!(!next_started);
    }

    #[test]
    fn timeout_warmup_ip_timeout_marks_faulted_and_blocks_next_frame() {
        let status = registers::status::IP_TIMEOUT;
        let (recover_res, faulted, next_res, next_started) = run_timeout_warmup_with_status(status);
        assert_eq!(recover_res, Err(VdpuError::WarmupFailed(status)));
        assert!(faulted);
        assert_eq!(next_res, Err(VdpuError::DeviceFaulted));
        assert!(!next_started);
    }

    #[test]
    fn timeout_warmup_missing_frame_rdy_marks_faulted_and_blocks_next_frame() {
        let (recover_res, faulted, next_res, next_started) = run_timeout_warmup_with_status(0);
        assert_eq!(recover_res, Err(VdpuError::WarmupFailed(0)));
        assert!(faulted);
        assert_eq!(next_res, Err(VdpuError::DeviceFaulted));
        assert!(!next_started);
    }

    #[test]
    fn timeout_warmup_link_done_recovers_and_allows_next_frame() {
        for ok_status in [
            registers::status::FRAME_RDY,
            registers::status::LINK_DONE | RESET_RDY,
        ] {
            let (recover_res, faulted, next_res, next_started) =
                run_timeout_warmup_with_status(ok_status);
            assert_eq!(recover_res, Ok(()));
            assert!(!faulted);
            assert_eq!(next_res, Ok(0x4000_0000));
            assert!(next_started);
        }
    }
}
