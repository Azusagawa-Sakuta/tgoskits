//! Cacheable, page-exclusive VDPU output. Keep this type separate from
//! DmaBufFile so coherent-only PRIME, RGA and JPEG imports cannot accept it.

use alloc::{borrow::Cow, sync::Arc};

use ax_memory_addr::{PAGE_SIZE_4K, PhysAddr, PhysAddrRange};
use axpoll::{IoEvents, Pollable, SharedRegistrationSink};
use dma_api::{ContiguousArray, DmaDirection};
use linux_raw_sys::general::O_RDWR;

use super::{DMA_BUF_MASK, FileLike, Kstat, dma_buf_seek, dma32_device};
use crate::{StarryError, StarryResult, mm::UserConstPtr, pseudofs::DeviceMmap, task::UserTaskRef};

const DMA_BUF_IOCTL_SYNC: u32 = 0x4008_6200;
const READ: u64 = 1;
const WRITE: u64 = 2;
const END: u64 = 4;

/// Contiguous DMA32 pages with normal cacheable kernel and userspace mappings.
/// Each mmap pins the allocation independently of the fd and queued VDPU jobs.
pub(crate) struct VdpuFrame {
    pages: Arc<ContiguousArray<u8>>,
}

impl VdpuFrame {
    pub(crate) fn alloc(len: usize) -> StarryResult<Self> {
        Self::alloc_with_device(len, &dma32_device())
    }

    pub(super) fn alloc_with_device(len: usize, device: &dma_api::DeviceDma) -> StarryResult<Self> {
        let size = len
            .checked_next_multiple_of(PAGE_SIZE_4K)
            .filter(|&size| size != 0 && size as u64 <= DMA_BUF_MASK)
            .ok_or(StarryError::InvalidInput)?;
        let pages = device
            .contiguous_array_zero_with_align::<u8>(size, PAGE_SIZE_4K, DmaDirection::Bidirectional)
            .map_err(|_| StarryError::NoMemory)?;
        // Clean even the initial zero fill. A later dirty eviction must never
        // overwrite pixels produced by the first DMA on a recycled page.
        pages.prepare_for_device(0..size);
        Ok(Self {
            pages: Arc::new(pages),
        })
    }

    pub(crate) fn phys_range(&self) -> PhysAddrRange {
        PhysAddrRange::from_start_size(
            PhysAddr::from(self.pages.dma_addr().as_u64() as usize),
            self.pages.len(),
        )
    }

    // SYNC transfers cache ownership only. As with Linux dma-buf, userspace
    // waits for decode completion and keeps the frame until END. No cache
    // lines are shared with other allocations, including the padded tail.
    pub(super) fn sync(&self, flags: u64) -> StarryResult<()> {
        if flags & !(READ | WRITE | END) != 0 || flags & (READ | WRITE) == 0 {
            return Err(StarryError::InvalidInput);
        }
        if flags & END == 0 {
            self.pages.complete_for_cpu(0..self.pages.len());
        } else if flags & WRITE != 0 {
            self.pages.prepare_for_device(0..self.pages.len());
        }
        // A read-only consumer cannot dirty lines. Invalidate on the next
        // START after the device writes again, avoiding a second full walk.
        Ok(())
    }
}

impl Pollable for VdpuFrame {
    fn poll(&self) -> IoEvents {
        IoEvents::IN | IoEvents::OUT
    }

    /// # Safety
    /// Call in task context. Readiness never changes and no sink is retained.
    unsafe fn register_shared(&self, _sink: &mut dyn SharedRegistrationSink, _events: IoEvents) {}
}

impl FileLike for VdpuFrame {
    fn seek(&self, pos: ax_io::SeekFrom) -> StarryResult<u64> {
        dma_buf_seek(self.pages.len() as u64, pos)
    }

    fn validate_write_access(&self) -> StarryResult {
        Err(StarryError::InvalidInput)
    }

    fn stat(&self) -> StarryResult<Kstat> {
        Ok(Kstat {
            size: self.pages.len() as u64,
            ..Default::default()
        })
    }

    fn path(&self) -> Cow<'_, str> {
        Cow::Borrowed("/dev/dma_heap/vdpu383-frame")
    }

    fn open_flags(&self) -> u32 {
        O_RDWR
    }

    fn device_mmap(&self, _offset: u64, _length: u64) -> StarryResult<DeviceMmap> {
        Ok(DeviceMmap::PhysicalCached(
            self.phys_range(),
            Some(self.pages.clone()),
        ))
    }

    fn ioctl(&self, current: &UserTaskRef, cmd: u32, arg: usize) -> StarryResult<usize> {
        if cmd != DMA_BUF_IOCTL_SYNC {
            return Err(StarryError::NotATty);
        }
        self.sync(UserConstPtr::<u64>::from(arg).read(current)?)?;
        Ok(0)
    }
}
