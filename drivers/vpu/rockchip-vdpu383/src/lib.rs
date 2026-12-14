//! Synchronous VDPU383 decoding of self-contained H.264 baseline pictures.
//!
//! The decoder owns a single coherent work area. No caller supplies bus addresses.
//! A failed or timed-out submission permanently quarantines that area.
#![no_std]

use core::{
    mem::ManuallyDrop,
    ptr::NonNull,
    sync::atomic::{Ordering, fence},
};

use dma_api::{CoherentArray, DeviceDma};
mod avc;
mod warmup;

const MAX_STREAM: usize = 64 * 1024 - 128;
const AREA: usize = 1024 * 1024;
const RPS: u32 = 0x10000;
const CABAC: u32 = 0x11000;
const GLOBAL: u32 = 0x12000;
const SCAN: u32 = 0x13000;
const OUTPUT: u32 = 0x14000;
const MV: u32 = 0x30000;
const ROW: u32 = 0x40000;
const STATUS: usize = 0x4c;
const FLAGS: u32 = 0x83ff;
const TIMEOUT_NS: u64 = 100_000_000;
const CORE_CYCLES: u32 = 0x00ff_ffff;

/// Maximum decoded picture length in packed NV12.
pub const CAPACITY: usize = 320 * 192 * 3 / 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unsupported,
    Allocation,
    Address,
    Quarantined,
    Hardware(u32),
    Timeout(u32),
    WarmupOutput,
}

/// Output dimensions and the latched link status for one completed frame.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub len: usize,
    pub status: u32,
}

/// Read-only software view of one decoder's private register window.
struct Registers(NonNull<u8>);

impl Registers {
    fn at(&self, byte: usize) -> *mut u32 {
        assert!(byte < 0x700 && byte.is_multiple_of(4));
        self.0.as_ptr().wrapping_add(byte).cast()
    }
    fn read(&self, byte: usize) -> u32 {
        // SAFETY: the constructor requires live, aligned device memory for the
        // entire window. Only status and identification registers are read.
        unsafe { self.at(byte).read_volatile() }
    }
    fn write(&mut self, byte: usize, v: u32) {
        // SAFETY: at() bounds the word inside the exclusive live MMIO window.
        unsafe { self.at(byte).write_volatile(v) }
    }
    fn reg(&mut self, index: usize, v: u32) {
        self.write(0x100 + 4 * index, v);
    }

    fn clear(&mut self) {
        // Mask external IRQ lines and clear stale low status bits (upper write mask).
        self.write(0x48, 3 << 16);
        self.write(STATUS, 0x03ff << 16);
        for i in (8..=30).chain(64..=106).chain(128..=161).chain(168..=232) {
            if i != 15 {
                self.reg(i, 0);
            }
        }
    }

    fn setup(&mut self, p: &avc::Picture<'_>, base: u32) {
        self.clear();
        self.reg(8, 1);
        self.reg(10, 0x3ff);
        self.reg(13, CORE_CYCLES);
        self.reg(16, 1);
        self.reg(66, p.stream.len() as u32);
        self.reg(67, (p.params.len() / 16) as u32);
        self.reg(68, (p.width / 16) as u32);
        self.reg(69, (p.width / 16) as u32);
        self.reg(70, (p.width * p.height / 16) as u32);
        for (i, offset) in [0, RPS, CABAC, GLOBAL, SCAN].into_iter().enumerate() {
            self.reg(128 + i, base + offset);
        }
        // Ten independent row/tile buffers. At the supported dimensions the
        // largest requirement is 38,400 bytes. Allocate 64 KiB per row.
        for i in 0..10 {
            self.reg(140 + 2 * i, base + ROW + (i as u32) * 65536);
            self.reg(141 + 2 * i, 65536);
        }
        for i in (168..=185).chain([192, 194]).chain(195..=210) {
            self.reg(i, base + OUTPUT);
        }
        for i in 216..=232 {
            self.reg(i, base + MV);
        }
        self.write(0x54, CORE_CYCLES);
        self.write(0x58, 0);
    }
}

/// A single-owner, polling-only engine with no IRQ handler or background worker.
pub struct Decoder {
    regs: Registers,
    area: Option<CoherentArray<u8>>,
    bus: u32,
}

impl Decoder {
    /// Attach to a powered RK3576 VDPU383 and prime it before the first frame.
    /// The monotonic nanosecond clock bounds the priming job. Reattach after
    /// each power cycle. Failure to produce the expected probe luma is fatal.
    ///
    /// # Safety
    /// The caller must own the aligned, mapped 0x700-byte link and register
    /// window and keep it powered and exclusive for the whole lifetime. Both
    /// IOMMUs must be in bypass. No IRQ consumer may race the polling path.
    /// After a failed submission do not reattach without a full hardware reset.
    pub unsafe fn new(
        link: NonNull<u8>,
        dma: DeviceDma,
        clock: impl FnMut() -> u64,
    ) -> Result<Self, Error> {
        let area = dma
            .coherent_array_zero_with_align::<u8>(AREA, 4096)
            .map_err(|_| Error::Allocation)?;
        let bus = u32::try_from(area.dma_addr().as_u64()).map_err(|_| Error::Address)?;
        if bus.checked_add(AREA as u32 - 1).is_none() || bus & 4095 != 0 {
            return Err(Error::Address);
        }
        let mut decoder = Self {
            area: Some(area),
            bus,
            regs: Registers(link),
        };
        decoder.prime(clock)?;
        Ok(decoder)
    }

    /// Decode one SPS/PPS/IDR group with four-byte start codes, returning
    /// packed NV12 in the prefix of out and the remaining Annex B data.
    /// The clock must be monotonic in nanoseconds.
    pub fn decode<'a>(
        &mut self,
        data: &'a [u8],
        out: &mut [u8],
        clock: impl FnMut() -> u64,
    ) -> Result<(Frame, &'a [u8]), Error> {
        let (pic, tail) = avc::Picture::parse(data)?;
        let len = pic.width * pic.height * 3 / 2;
        if out.len() < len {
            return Err(Error::Invalid);
        }
        let area = self.area.as_mut().ok_or(Error::Quarantined)?;
        area.write_with_cpu(OUTPUT as usize, |buf| {
            buf[..pic.stream.len()].copy_from_slice(pic.stream);
            buf[pic.stream.len()..pic.stream.len() + 128].fill(0);
            buf[GLOBAL as usize..][..pic.params.len()].copy_from_slice(&pic.params);
        });
        self.regs.setup(&pic, self.bus);
        let status = self.submit(clock)?;
        let area = self.area.as_ref().ok_or(Error::Quarantined)?;
        out[..len].copy_from_slice(&area.as_slice_cpu()[OUTPUT as usize..][..len]);
        Ok((
            Frame {
                width: pic.width,
                height: pic.height,
                len,
                status,
            },
            tail,
        ))
    }

    fn submit(&mut self, mut clock: impl FnMut() -> u64) -> Result<u32, Error> {
        let pending = self.regs.read(STATUS);
        if pending & FLAGS != 0 {
            return Err(Error::Hardware(pending));
        }
        let begin = clock();
        // Nothing can release DMA memory until the device acknowledges a full
        // frame. This includes early returns and a panic in the clock callback.
        let active = ManuallyDrop::new(self.area.take().ok_or(Error::Quarantined)?);
        fence(Ordering::SeqCst);
        self.regs.write(0x40, 1);
        let status = loop {
            let s = self.regs.read(STATUS);
            if s & FLAGS == 1 {
                break s;
            }
            if s & FLAGS != 0 {
                return Err(Error::Hardware(s));
            }
            if clock().saturating_sub(begin) >= TIMEOUT_NS {
                return Err(Error::Timeout(s));
            }
            core::hint::spin_loop();
        };
        fence(Ordering::SeqCst);
        self.regs.write(STATUS, 0x03ff << 16);
        self.area = Some(ManuallyDrop::into_inner(active));
        Ok(status)
    }
}
