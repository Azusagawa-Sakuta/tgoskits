//! `/dev/mpp_service` — Rockchip MPP-compatible device node supporting
//! RK3588 hardware JPEG decode (`VPU_CLIENT_JPEG_DEC`, feature `jpeg`) and
//! RK3576 hardware video decode (`VPU_CLIENT_RKVDEC`, feature `vdpu383`).
//!
//! Unmodified `librockchip_mpp` consumers (`mpi_dec_test -t 7`, `ffmpeg rkmpp`,
//! `gstreamer`) probe `PROBE_HW_SUPPORT` + `INIT_CLIENT_TYPE` + `QUERY_HW_ID`,
//! submit `SET_REG_WRITE` / `SET_REG_READ` / `SET_REG_ADDR_OFFSET`, and block
//! in `POLL_HW_FINISH` until hardware completion.

#[cfg(feature = "vdpu383")]
use alloc::collections::VecDeque;
use alloc::{sync::Arc, vec::Vec};
use core::{any::Any, ffi::c_int, mem::size_of};
#[cfg(feature = "vdpu383")]
use core::{
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    time::Duration,
};

#[cfg(feature = "jpeg")]
use ax_driver::jpeg;
#[cfg(feature = "vdpu383")]
use ax_driver::vdpu383;
#[cfg(feature = "vdpu383")]
use ax_std::os::arceos::task::{
    self as scheduler,
    sync::{
        WaitQueue,
        irq::{IrqRegisterResult, IrqWaitCell, IrqWaitRegistration},
    },
};
use axfs_ng_vfs::{DeviceId, VfsError, VfsResult};

#[cfg(feature = "jpeg")]
use crate::file::dmabuf::resolve_contiguous_dmabuf;
#[cfg(feature = "vdpu383")]
use crate::{
    file::{
        FileLike,
        dmabuf::{DmaBufFile, VdpuFrame},
        get_file_like,
    },
    pseudofs::dev::{IrqRegistration, request_shared_disabled},
};
use crate::{
    mm::{UserConstPtr, UserPtr},
    pseudofs::DeviceOps,
    sync::Mutex,
};

/// Char-device id for `/dev/mpp_service` (opened by path; id is informational).
pub const MPP_SERVICE_DEVICE_ID: DeviceId = DeviceId::new(0xF1, 0x10);

#[cfg(feature = "jpeg")]
const JPEG_TIMEOUT_NS: u64 = 100_000_000;
#[cfg(feature = "vdpu383")]
const VDPU383_TIMEOUT_MS: u64 = 200;
#[cfg(feature = "vdpu383")]
const MAX_PENDING_VDPU383_TASKS: usize = 32;

#[cfg(feature = "vdpu383")]
static VDPU383_HW_LOCK: Mutex<()> = Mutex::new(());
#[cfg(feature = "vdpu383")]
static VDPU383_IRQ_NOTIFY: IrqWaitCell = IrqWaitCell::new();
#[cfg(feature = "vdpu383")]
static VDPU383_IRQ_DONE: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "vdpu383")]
static VDPU383_IRQ_STATUS: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "vdpu383")]
static VDPU383_LOGGED_FIRST: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "vdpu383")]
static VDPU383_TASKS_SUBMITTED: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "vdpu383")]
static VDPU383_TASKS_COMPLETED: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "vdpu383")]
static VDPU383_IRQ_COUNT: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "vdpu383")]
static VDPU383_HW_ERRORS: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "vdpu383")]
static VDPU383_TIMEOUTS: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "vdpu383")]
static VDPU383_FAULTED: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "vdpu383")]
static VDPU383_RETAINED_DMA: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "vdpu383")]
struct Vdpu383Counters {
    submitted: &'static AtomicU64,
    completed: &'static AtomicU64,
    hw_errors: &'static AtomicU64,
    timeouts: &'static AtomicU64,
    faulted: &'static AtomicBool,
    retained_dma: &'static AtomicU64,
}

#[cfg(feature = "vdpu383")]
const GLOBAL_VDPU383_COUNTERS: Vdpu383Counters = Vdpu383Counters {
    submitted: &VDPU383_TASKS_SUBMITTED,
    completed: &VDPU383_TASKS_COMPLETED,
    hw_errors: &VDPU383_HW_ERRORS,
    timeouts: &VDPU383_TIMEOUTS,
    faulted: &VDPU383_FAULTED,
    retained_dma: &VDPU383_RETAINED_DMA,
};

/// Cumulative VDPU383 hardware task and IRQ counters exported via `/proc/vdpu383`.
#[cfg(feature = "vdpu383")]
#[derive(Debug, Clone, Copy, Default)]
pub struct Vdpu383Stats {
    /// Hardware decode tasks submitted to VDPU383.
    pub submitted: u64,
    /// Tasks whose post-decode register readback finished.
    pub completed: u64,
    /// Hardware completion interrupts acknowledged by the VDPU383 ISR.
    pub irq_handled: u64,
    /// Tasks that completed with hardware error status bits set.
    pub hw_errors: u64,
    /// Tasks that timed out waiting for completion.
    pub timeouts: u64,
    /// Whether the device/runtime latched an unrecovered fault state.
    pub faulted: bool,
    /// Number of DMA buffer handles pinned after unrecovered reset failures.
    pub retained_dma: u64,
}

/// Snapshot cumulative VDPU383 decode and interrupt counters.
#[cfg(feature = "vdpu383")]
pub fn vdpu383_stats() -> Vdpu383Stats {
    Vdpu383Stats {
        submitted: VDPU383_TASKS_SUBMITTED.load(Ordering::Relaxed),
        completed: VDPU383_TASKS_COMPLETED.load(Ordering::Relaxed),
        irq_handled: VDPU383_IRQ_COUNT.load(Ordering::Relaxed),
        hw_errors: VDPU383_HW_ERRORS.load(Ordering::Relaxed),
        timeouts: VDPU383_TIMEOUTS.load(Ordering::Relaxed),
        faulted: VDPU383_FAULTED.load(Ordering::Acquire),
        retained_dma: VDPU383_RETAINED_DMA.load(Ordering::Relaxed),
    }
}

mod abi {
    pub const MPP_IOC_CFG_V1: u32 = 0x4004_7601;

    #[cfg(feature = "vdpu383")]
    pub const VPU_CLIENT_RKVDEC: u32 = 9;
    #[cfg(feature = "jpeg")]
    pub const VPU_CLIENT_JPEG_DEC: u32 = 13;

    #[cfg(feature = "vdpu383")]
    pub const HW_SUPPORT_RKVDEC: u32 = 1 << VPU_CLIENT_RKVDEC;
    #[cfg(feature = "jpeg")]
    pub const HW_SUPPORT_JPEG_DEC: u32 = 1 << VPU_CLIENT_JPEG_DEC;

    pub const MAX_MSG_NUM: usize = 32;
    pub const MAX_REG_OFFSETS: usize = 32;

    pub mod flags {
        pub const MULTI_MSG: u32 = 0x0000_0001;
        pub const LAST_MSG: u32 = 0x0000_0002;
    }

    pub mod cmd {
        pub const PROBE_HW_SUPPORT: u32 = 0x000;
        pub const QUERY_HW_ID: u32 = 0x001;
        pub const QUERY_CMD_SUPPORT: u32 = 0x002;
        pub const INIT_CLIENT_TYPE: u32 = 0x100;
        pub const SET_REG_WRITE: u32 = 0x200;
        pub const SET_REG_READ: u32 = 0x201;
        pub const SET_REG_ADDR_OFFSET: u32 = 0x202;
        pub const POLL_HW_FINISH: u32 = 0x300;
        pub const POLL_HW_IRQ: u32 = 0x301;
        pub const RESET_SESSION: u32 = 0x400;
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct MppRequest {
        pub cmd: u32,
        pub flag: u32,
        pub size: u32,
        pub offset: u32,
        pub data_ptr: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct RegOffset {
        pub index: u32,
        pub offset: u32,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClientKind {
    #[cfg(feature = "jpeg")]
    Jpeg,
    #[cfg(feature = "vdpu383")]
    Vdpu383,
}

#[cfg(feature = "jpeg")]
struct JpegTaskState {
    session: jpeg::mpp::MppSession,
    read_dst: usize,
}

#[cfg(feature = "vdpu383")]
struct QueuedVdpu383Task<D> {
    task: vdpu383::mpp::Vdpu383Task,
    imported: Vec<D>,
}

#[cfg(feature = "vdpu383")]
struct Vdpu383State<D> {
    session: vdpu383::mpp::Vdpu383Session,
    queue: VecDeque<QueuedVdpu383Task<D>>,
    faulted: bool,
    // Keep DMA backing references alive if reset/recovery failed so hardware
    // that could still be active never writes into reclaimed pages.
    retained_dma: Vec<D>,
}

#[cfg(feature = "vdpu383")]
impl<D> Vdpu383State<D> {
    fn new() -> Self {
        Self {
            session: vdpu383::mpp::Vdpu383Session::new(),
            queue: VecDeque::new(),
            faulted: false,
            retained_dma: Vec::new(),
        }
    }

    fn is_faulted(&self) -> bool {
        self.faulted
    }

    fn ensure_operational(&mut self, hw_faulted: bool) -> VfsResult<()> {
        if self.is_faulted() || hw_faulted {
            self.faulted = true;
            return Err(VfsError::Io);
        }
        Ok(())
    }

    fn init_client(&mut self, hw_faulted: bool) -> VfsResult<()> {
        // Drop any unstarted staged work left by a previous session before
        // binding a new client; never clear faulted state or retained DMA.
        self.reset_session();
        self.ensure_operational(hw_faulted)?;
        self.session
            .init_client_type(abi::VPU_CLIENT_RKVDEC)
            .map_err(|_| VfsError::InvalidInput)
    }

    fn reset_session(&mut self) {
        self.session.reset();
        self.queue.clear();
    }

    fn abort_on_hw_fault(&mut self, in_flight_dma: Vec<D>, counters: &Vdpu383Counters) {
        self.faulted = true;
        self.retained_dma.extend(in_flight_dma);
        self.reset_session();
        counters.faulted.store(true, Ordering::Release);
        counters
            .retained_dma
            .store(self.retained_dma.len() as u64, Ordering::Relaxed);
    }

    fn finalize_staged<F>(&mut self, hw_faulted: bool, mut resolve_fd: F) -> VfsResult<()>
    where
        F: FnMut(u32) -> Option<(vdpu383::ResolvedDmaBuf, D)>,
    {
        self.ensure_operational(hw_faulted)?;
        if !self.session.has_writes() {
            return Ok(());
        }
        if self.queue.len() >= MAX_PENDING_VDPU383_TASKS {
            warn!("mpp_service: VDPU383 pending task queue full");
            return Err(VfsError::ResourceBusy);
        }
        let mut task = self.session.take_task().map_err(|err| {
            warn!("mpp_service: VDPU383 take_task failed: {err}");
            VfsError::InvalidInput
        })?;
        let mut imported = Vec::with_capacity(vdpu383::mpp::MAX_IMPORTED_FDS);
        if let Err(err) = task.resolve_addresses(|fd| {
            let (resolved, handle) = resolve_fd(fd)?;
            imported.push(handle);
            Some(resolved)
        }) {
            warn!("mpp_service: VDPU383 resolve_addresses failed: {err}");
            return Err(VfsError::InvalidInput);
        }
        self.queue.push_back(QueuedVdpu383Task { task, imported });
        Ok(())
    }

    fn pop_for_poll<F>(
        &mut self,
        hw_faulted: bool,
        resolve_fd: F,
    ) -> VfsResult<QueuedVdpu383Task<D>>
    where
        F: FnMut(u32) -> Option<(vdpu383::ResolvedDmaBuf, D)>,
    {
        self.finalize_staged(hw_faulted, resolve_fd)?;
        self.queue.pop_front().ok_or_else(|| {
            warn!("mpp_service: VDPU383 poll requested with no queued task");
            VfsError::InvalidInput
        })
    }
}

struct TaskState {
    active_client: Option<ClientKind>,
    #[cfg(feature = "jpeg")]
    jpeg: JpegTaskState,
    #[cfg(feature = "vdpu383")]
    vdpu383: Vdpu383State<Arc<dyn FileLike>>,
}

impl TaskState {
    fn new() -> Self {
        Self {
            active_client: None,
            #[cfg(feature = "jpeg")]
            jpeg: JpegTaskState {
                session: jpeg::mpp::MppSession::new(),
                read_dst: 0,
            },
            #[cfg(feature = "vdpu383")]
            vdpu383: Vdpu383State::new(),
        }
    }

    #[cfg(feature = "vdpu383")]
    fn finalize_staged_vdpu383(&mut self) -> VfsResult<()> {
        self.vdpu383
            .finalize_staged(is_vdpu383_faulted(), resolve_vdpu_buffer)
    }

    #[cfg(feature = "vdpu383")]
    fn pop_vdpu383_for_poll(&mut self) -> VfsResult<QueuedVdpu383Task<Arc<dyn FileLike>>> {
        self.vdpu383
            .pop_for_poll(is_vdpu383_faulted(), resolve_vdpu_buffer)
    }

    fn reset_active_session(&mut self) {
        #[cfg(feature = "jpeg")]
        {
            self.jpeg.session.reset();
            self.jpeg.read_dst = 0;
        }
        #[cfg(feature = "vdpu383")]
        self.vdpu383.reset_session();
        self.active_client = None;
    }

    fn clear_staged_vdpu383(&mut self) {
        #[cfg(feature = "vdpu383")]
        self.vdpu383.session.clear_task();
    }
}

/// The `/dev/mpp_service` character device.
pub struct MppService {
    state: Mutex<TaskState>,
    #[cfg(feature = "vdpu383")]
    vdpu383_irq: Option<IrqRegistration>,
}

impl MppService {
    /// Create `/dev/mpp_service` and bind any probed hardware IRQs.
    pub fn new() -> Self {
        Self {
            state: Mutex::new(TaskState::new()),
            #[cfg(feature = "vdpu383")]
            vdpu383_irq: register_vdpu383_irq(),
        }
    }
}

impl Default for MppService {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "vdpu383")]
fn register_vdpu383_irq() -> Option<IrqRegistration> {
    let binding = vdpu383::binding_irq()?;
    let irq = match ax_runtime::irq::resolve_binding_irq(binding) {
        Ok(irq) => irq,
        Err(err) => {
            warn!("mpp_service: failed to resolve VDPU383 IRQ: {err:?}");
            return None;
        }
    };
    let registration = match request_shared_disabled(irq, vdpu383_irq_handler) {
        Ok(reg) => reg,
        Err(err) => {
            warn!("mpp_service: failed to request VDPU383 IRQ {irq:?}: {err:?}");
            return None;
        }
    };
    if let Err(err) = registration.enable() {
        warn!("mpp_service: failed to enable VDPU383 IRQ {irq:?}: {err:?}");
        return None;
    }
    info!("mpp_service: VDPU383 IRQ {irq:?} enabled");
    Some(registration)
}

#[cfg(feature = "vdpu383")]
fn vdpu383_irq_handler(_ctx: ax_runtime::hal::irq::IrqContext) -> ax_runtime::hal::irq::IrqReturn {
    let Some(status) = vdpu383::ack_irq_from_isr() else {
        return ax_runtime::hal::irq::IrqReturn::Unhandled;
    };
    VDPU383_IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
    VDPU383_IRQ_STATUS.store(status, Ordering::Relaxed);
    VDPU383_IRQ_DONE.store(true, Ordering::Release);
    let _ = VDPU383_IRQ_NOTIFY.notify();
    ax_runtime::hal::irq::IrqReturn::Wake
}

impl DeviceOps for MppService {
    fn read_at(&self, _buf: &mut [u8], _offset: u64) -> VfsResult<usize> {
        Ok(0)
    }

    fn write_at(&self, buf: &[u8], _offset: u64) -> VfsResult<usize> {
        Ok(buf.len())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn close(&self, _exclusive: bool) {
        let mut state = self.state.lock();
        if state.active_client.is_some() {
            state.reset_active_session();
        }
    }

    fn ioctl(&self, current: &crate::task::UserTaskRef, cmd: u32, arg: usize) -> VfsResult<usize> {
        if cmd != abi::MPP_IOC_CFG_V1 {
            return Err(VfsError::NotATty);
        }
        if arg == 0 {
            return Err(VfsError::InvalidInput);
        }

        let has_vdpu383_irq = {
            #[cfg(feature = "vdpu383")]
            {
                self.vdpu383_irq.is_some()
            }
            #[cfg(not(feature = "vdpu383"))]
            {
                false
            }
        };

        let mut state = self.state.lock();
        for i in 0..abi::MAX_MSG_NUM {
            let req = read_request(current, arg + i * size_of::<abi::MppRequest>())
                .inspect_err(|_| state.clear_staged_vdpu383())?;

            let is_last =
                req.flag & abi::flags::LAST_MSG != 0 || req.flag & abi::flags::MULTI_MSG == 0;

            #[cfg(feature = "vdpu383")]
            if matches!(
                req.cmd,
                abi::cmd::POLL_HW_FINISH | abi::cmd::POLL_HW_IRQ
            ) && state.active_client == Some(ClientKind::Vdpu383)
            {
                let queued = state
                    .pop_vdpu383_for_poll()
                    .inspect_err(|_| state.clear_staged_vdpu383())?;
                // Drop session state lock before waiting on hardware so parser threads
                // (`cmd_send`) can stage subsequent fast-mode tasks without stalling.
                drop(state);
                run_vdpu383_task(&self.state, current, queued, has_vdpu383_irq)?;
                if is_last {
                    return Ok(0);
                }
                state = self.state.lock();
                continue;
            }

            handle_request(current, &mut state, &req)
                .inspect_err(|_| state.clear_staged_vdpu383())?;
            if is_last {
                break;
            }
        }

        #[cfg(feature = "vdpu383")]
        if state.active_client == Some(ClientKind::Vdpu383) {
            state
                .finalize_staged_vdpu383()
                .inspect_err(|_| state.clear_staged_vdpu383())?;
        }
        let _ = has_vdpu383_irq;
        Ok(0)
    }
}

fn read_request(current: &crate::task::UserTaskRef, uaddr: usize) -> VfsResult<abi::MppRequest> {
    // SAFETY: `abi::MppRequest` is `repr(C)` of integer fields with no padding.
    unsafe { UserConstPtr::<abi::MppRequest>::from(uaddr).read_abi(current) }
        .map_err(|_| VfsError::InvalidData)
}

fn write_u32_to_user(
    current: &crate::task::UserTaskRef,
    uaddr: usize,
    value: u32,
) -> VfsResult<()> {
    UserPtr::<u32>::from(uaddr)
        .write(current, value)
        .map_err(|_| VfsError::InvalidData)
}

#[cfg(feature = "vdpu383")]
fn is_vdpu383_faulted() -> bool {
    vdpu383::is_faulted() || VDPU383_FAULTED.load(Ordering::Acquire)
}

fn probe_hw_support() -> u32 {
    let mut mask = 0u32;
    #[cfg(feature = "jpeg")]
    if jpeg::is_available() {
        mask |= abi::HW_SUPPORT_JPEG_DEC;
    }
    #[cfg(feature = "vdpu383")]
    if vdpu383::is_available() && !is_vdpu383_faulted() {
        mask |= abi::HW_SUPPORT_RKVDEC;
    }
    mask
}

fn query_hw_id(state: &TaskState) -> u32 {
    match state.active_client {
        #[cfg(feature = "jpeg")]
        Some(ClientKind::Jpeg) => jpeg::read_id().unwrap_or(0),
        #[cfg(feature = "vdpu383")]
        Some(ClientKind::Vdpu383) => vdpu383::read_id().unwrap_or(0),
        None => {
            #[cfg(feature = "vdpu383")]
            if vdpu383::is_available() {
                return vdpu383::read_id().unwrap_or(0);
            }
            #[cfg(feature = "jpeg")]
            if jpeg::is_available() {
                return jpeg::read_id().unwrap_or(0);
            }
            0
        }
    }
}

fn handle_request(
    current: &crate::task::UserTaskRef,
    state: &mut TaskState,
    req: &abi::MppRequest,
) -> VfsResult<()> {
    let data = req.data_ptr as usize;
    match req.cmd {
        abi::cmd::PROBE_HW_SUPPORT => {
            write_u32_to_user(current, data, probe_hw_support())?;
        }
        abi::cmd::QUERY_HW_ID => {
            write_u32_to_user(current, data, query_hw_id(state))?;
        }
        abi::cmd::QUERY_CMD_SUPPORT => {
            write_u32_to_user(current, data, 0)?;
        }
        abi::cmd::INIT_CLIENT_TYPE => {
            let client = UserConstPtr::<u32>::from(data)
                .read(current)
                .map_err(|_| VfsError::InvalidData)?;
            match client {
                #[cfg(feature = "jpeg")]
                abi::VPU_CLIENT_JPEG_DEC if jpeg::is_available() => {
                    state
                        .jpeg
                        .session
                        .init_client_type(client)
                        .map_err(|_| VfsError::InvalidInput)?;
                    state.jpeg.read_dst = 0;
                    state.active_client = Some(ClientKind::Jpeg);
                }
                #[cfg(feature = "vdpu383")]
                abi::VPU_CLIENT_RKVDEC if vdpu383::is_available() => {
                    state.vdpu383.init_client(is_vdpu383_faulted())?;
                    state.active_client = Some(ClientKind::Vdpu383);
                }
                _ => return Err(VfsError::InvalidInput),
            }
        }
        abi::cmd::SET_REG_WRITE => {
            match state.active_client {
                #[cfg(feature = "jpeg")]
                Some(ClientKind::Jpeg) => {
                    let n = (req.size as usize / 4).min(jpeg::registers::REG_COUNT);
                    let words = UserConstPtr::<u32>::from(data)
                        .read_slice(current, n)
                        .map_err(|_| VfsError::InvalidData)?;
                    state.jpeg.session.set_reg_write(&words);
                }
                #[cfg(feature = "vdpu383")]
                Some(ClientKind::Vdpu383) => {
                    state.vdpu383.ensure_operational(is_vdpu383_faulted())?;
                    let n = (req.size as usize / 4).min(vdpu383::registers::REG_COUNT);
                    let words = UserConstPtr::<u32>::from(data)
                        .read_slice(current, n)
                        .map_err(|_| VfsError::InvalidData)?;
                    state
                        .vdpu383
                        .session
                        .set_reg_write(req.offset, &words)
                        .map_err(|_| VfsError::InvalidInput)?;
                    state.vdpu383.session.note_request_flags(req.flag);
                }
                None => return Err(VfsError::InvalidInput),
            }
        }
        abi::cmd::SET_REG_READ => {
            match state.active_client {
                #[cfg(feature = "jpeg")]
                Some(ClientKind::Jpeg) => {
                    state.jpeg.read_dst = data;
                    state.jpeg.session.set_reg_read(req.offset, req.size);
                }
                #[cfg(feature = "vdpu383")]
                Some(ClientKind::Vdpu383) => {
                    state.vdpu383.ensure_operational(is_vdpu383_faulted())?;
                    state
                        .vdpu383
                        .session
                        .set_reg_read(req.offset, req.size, data)
                        .map_err(|_| VfsError::InvalidInput)?;
                }
                None => return Err(VfsError::InvalidInput),
            }
        }
        abi::cmd::SET_REG_ADDR_OFFSET => {
            let elem = size_of::<abi::RegOffset>();
            let cnt = (req.size as usize / elem).min(abi::MAX_REG_OFFSETS);
            // SAFETY: `abi::RegOffset` is `repr(C)` of two `u32` fields with no padding.
            let elems =
                unsafe { UserConstPtr::<abi::RegOffset>::from(data).read_abi_slice(current, cnt) }
                    .map_err(|_| VfsError::InvalidData)?;
            match state.active_client {
                #[cfg(feature = "jpeg")]
                Some(ClientKind::Jpeg) => {
                    let mapped: Vec<_> = elems
                        .into_iter()
                        .map(|e| jpeg::mpp::RegOffset {
                            index: e.index,
                            offset: e.offset,
                        })
                        .collect();
                    state
                        .jpeg
                        .session
                        .add_reg_offsets(&mapped)
                        .map_err(|_| VfsError::InvalidInput)?;
                }
                #[cfg(feature = "vdpu383")]
                Some(ClientKind::Vdpu383) => {
                    state.vdpu383.ensure_operational(is_vdpu383_faulted())?;
                    let mapped: Vec<_> = elems
                        .into_iter()
                        .map(|e| vdpu383::mpp::RegOffset {
                            index: e.index,
                            offset: e.offset,
                        })
                        .collect();
                    state
                        .vdpu383
                        .session
                        .add_reg_offsets(&mapped)
                        .map_err(|_| VfsError::InvalidInput)?;
                }
                None => return Err(VfsError::InvalidInput),
            }
        }
        abi::cmd::POLL_HW_FINISH | abi::cmd::POLL_HW_IRQ => match state.active_client {
            #[cfg(feature = "jpeg")]
            Some(ClientKind::Jpeg) => run_jpeg_decode(current, &mut state.jpeg)?,
            #[cfg(feature = "vdpu383")]
            Some(ClientKind::Vdpu383) => return Err(VfsError::InvalidInput),
            None => return Err(VfsError::InvalidInput),
        },
        abi::cmd::RESET_SESSION => {
            state.reset_active_session();
        }
        _ => {}
    }
    Ok(())
}

#[cfg(feature = "jpeg")]
fn run_jpeg_decode(current: &crate::task::UserTaskRef, state: &mut JpegTaskState) -> VfsResult<()> {
    let mut imported = Vec::with_capacity(jpeg::registers::ADDR_REG_INDICES.len());
    state
        .session
        .resolve_addresses(|fd| {
            let (address, size) = resolve_dmabuf_entry(fd, &mut imported)?;
            Some(jpeg::ResolvedDmaBuf { address, size })
        })
        .map_err(|_| VfsError::InvalidInput)?;

    let mut readback = [0u32; jpeg::registers::REG_COUNT];
    jpeg::run_raw(state.session.regs(), &mut readback, JPEG_TIMEOUT_NS).map_err(|e| match e {
        jpeg::Error::Timeout => VfsError::TimedOut,
        _ => VfsError::InvalidData,
    })?;

    let (first, count) = state.session.read_window();
    if state.read_dst != 0 && count > 0 && first < jpeg::registers::REG_COUNT {
        let count = count.min(jpeg::registers::REG_COUNT - first);
        UserPtr::<u32>::from(state.read_dst)
            .write_slice(current, &readback[first..first + count])
            .map_err(|_| VfsError::InvalidData)?;
    }

    state.session.clear_task();
    state.read_dst = 0;
    Ok(())
}

#[cfg(feature = "vdpu383")]
enum Vdpu383WaitOutcome {
    Completed(u32),
    TimedOut,
}

#[cfg(feature = "vdpu383")]
trait Vdpu383HwOps {
    fn is_faulted(&self) -> bool;
    fn start_and_wait(
        &mut self,
        regs: &[u32; vdpu383::registers::REG_COUNT],
        write_ranges: &[vdpu383::WriteRange],
    ) -> VfsResult<Vdpu383WaitOutcome>;
    fn finish_task(
        &mut self,
        strm_addr: u32,
        irq_status: u32,
        read_windows: &[vdpu383::ReadWindow],
        readback: &mut [u32; vdpu383::registers::REG_COUNT],
    ) -> Result<(), vdpu383::Error>;
    fn recover_after_timeout(&mut self) -> Result<(), vdpu383::Error>;
}

#[cfg(feature = "vdpu383")]
struct AxVdpu383Hw {
    has_irq: bool,
}

#[cfg(feature = "vdpu383")]
impl Vdpu383HwOps for AxVdpu383Hw {
    fn is_faulted(&self) -> bool {
        vdpu383::is_faulted()
    }

    fn start_and_wait(
        &mut self,
        regs: &[u32; vdpu383::registers::REG_COUNT],
        write_ranges: &[vdpu383::WriteRange],
    ) -> VfsResult<Vdpu383WaitOutcome> {
        execute_vdpu383_task(regs, write_ranges, self.has_irq)
    }

    fn finish_task(
        &mut self,
        strm_addr: u32,
        irq_status: u32,
        read_windows: &[vdpu383::ReadWindow],
        readback: &mut [u32; vdpu383::registers::REG_COUNT],
    ) -> Result<(), vdpu383::Error> {
        vdpu383::finish_task(strm_addr, irq_status, read_windows, readback)
    }

    fn recover_after_timeout(&mut self) -> Result<(), vdpu383::Error> {
        vdpu383::recover_after_timeout()
    }
}

#[cfg(feature = "vdpu383")]
enum DispatchOutcome<D> {
    Completed { irq_status: u32 },
    RecoveredTimeout,
    Faulted { in_flight_dma: Vec<D> },
    StartErr(VfsError),
}

#[cfg(feature = "vdpu383")]
fn execute_vdpu383_dispatch<D, H>(
    hw: &mut H,
    counters: &Vdpu383Counters,
    queued: QueuedVdpu383Task<D>,
    readback: &mut [u32; vdpu383::registers::REG_COUNT],
) -> (vdpu383::mpp::Vdpu383Task, DispatchOutcome<D>)
where
    H: Vdpu383HwOps,
{
    let QueuedVdpu383Task { task, imported } = queued;

    if hw.is_faulted() || counters.faulted.load(Ordering::Acquire) {
        return (
            task,
            DispatchOutcome::Faulted {
                in_flight_dma: Vec::new(),
            },
        );
    }

    counters.submitted.fetch_add(1, Ordering::Relaxed);
    let outcome = match hw.start_and_wait(task.regs(), task.write_ranges()) {
        Ok(outcome) => outcome,
        Err(err) => {
            if err == VfsError::Io {
                counters.faulted.store(true, Ordering::Release);
            }
            return (task, DispatchOutcome::StartErr(err));
        }
    };

    match outcome {
        Vdpu383WaitOutcome::TimedOut => {
            counters.timeouts.fetch_add(1, Ordering::Relaxed);
            match hw.recover_after_timeout() {
                Ok(()) => (task, DispatchOutcome::RecoveredTimeout),
                Err(err) => {
                    // Publish the fault while `VDPU383_HW_LOCK` is still held so any
                    // already-dequeued peer observes it before acquiring `state_lock`.
                    counters.faulted.store(true, Ordering::Release);
                    warn!("mpp_service: VDPU383 recover_after_timeout failed: {err:?}");
                    (
                        task,
                        DispatchOutcome::Faulted {
                            in_flight_dma: imported,
                        },
                    )
                }
            }
        }
        Vdpu383WaitOutcome::Completed(irq_status) => {
            if irq_status & vdpu383::registers::status::ERR_MASK != 0 {
                counters.hw_errors.fetch_add(1, Ordering::Relaxed);
            }
            let strm_addr = task.regs()[vdpu383::registers::REG_RLC_BASE];
            match hw.finish_task(strm_addr, irq_status, task.read_windows(), readback) {
                Ok(()) => {
                    counters.completed.fetch_add(1, Ordering::Relaxed);
                    (task, DispatchOutcome::Completed { irq_status })
                }
                Err(err) => {
                    counters.faulted.store(true, Ordering::Release);
                    warn!("mpp_service: VDPU383 finish_task recovery failed: {err:?}");
                    (
                        task,
                        DispatchOutcome::Faulted {
                            in_flight_dma: imported,
                        },
                    )
                }
            }
        }
    }
}

#[cfg(feature = "vdpu383")]
fn run_vdpu383_task(
    state_lock: &Mutex<TaskState>,
    current: &crate::task::UserTaskRef,
    queued: QueuedVdpu383Task<Arc<dyn FileLike>>,
    has_irq: bool,
) -> VfsResult<()> {
    let log_first = !VDPU383_LOGGED_FIRST.swap(true, Ordering::Relaxed);
    if log_first {
        info!(
            "mpp_service: VDPU383 first task start write_ranges={} read_windows={} has_irq={has_irq}",
            queued.task.write_ranges().len(),
            queued.task.read_windows().len(),
        );
    }

    let mut hw = AxVdpu383Hw { has_irq };
    let mut readback = [0u32; vdpu383::registers::REG_COUNT];
    let (task, outcome) = {
        let _hw_guard = VDPU383_HW_LOCK.lock();
        execute_vdpu383_dispatch(&mut hw, &GLOBAL_VDPU383_COUNTERS, queued, &mut readback)
    };
    let irq_status = match outcome {
        DispatchOutcome::Completed { irq_status } => irq_status,
        DispatchOutcome::RecoveredTimeout => return Err(VfsError::TimedOut),
        DispatchOutcome::Faulted { in_flight_dma } => {
            // Retain in-flight DMA references and halt future VDPU383 tasks after
            // releasing `VDPU383_HW_LOCK` so lock ordering stays acyclic.
            let mut state = state_lock.lock();
            state
                .vdpu383
                .abort_on_hw_fault(in_flight_dma, &GLOBAL_VDPU383_COUNTERS);
            return Err(VfsError::Io);
        }
        DispatchOutcome::StartErr(err) => return Err(err),
    };

    if log_first || (irq_status & vdpu383::registers::status::ERR_MASK != 0) {
        info!(
            "mpp_service: VDPU383 task done irq_status={irq_status:#x} dec_len={}",
            readback[vdpu383::registers::REG_RLC_BASE]
        );
    }

    for window in task.read_windows() {
        if window.user_dst == 0 || window.word_count == 0 {
            continue;
        }
        let end = window
            .first_word
            .saturating_add(window.word_count)
            .min(vdpu383::registers::REG_COUNT);
        if window.first_word < end {
            UserPtr::<u32>::from(window.user_dst)
                .write_slice(current, &readback[window.first_word..end])
                .map_err(|err| {
                    warn!("mpp_service: VDPU383 readback copy failed: {err:?}");
                    VfsError::InvalidData
                })?;
        }
    }
    Ok(())
}

#[cfg(feature = "vdpu383")]
fn map_start_err(err: vdpu383::Error) -> VfsError {
    match err {
        vdpu383::Error::Busy => VfsError::ResourceBusy,
        vdpu383::Error::NotFound => VfsError::NoSuchDevice,
        vdpu383::Error::Faulted | vdpu383::Error::ResetFailed => VfsError::Io,
        vdpu383::Error::Decode => VfsError::InvalidData,
    }
}

#[cfg(feature = "vdpu383")]
fn execute_vdpu383_task(
    regs: &[u32; vdpu383::registers::REG_COUNT],
    write_ranges: &[vdpu383::WriteRange],
    has_irq: bool,
) -> VfsResult<Vdpu383WaitOutcome> {
    let timeout = Duration::from_millis(VDPU383_TIMEOUT_MS);
    if has_irq {
        let thread = scheduler::thread::current::current_thread_handle()
            .map_err(|_| VfsError::InvalidData)?;
        let registration = IrqWaitRegistration::new(thread.wake_handle());
        VDPU383_IRQ_DONE.store(false, Ordering::Release);
        // Drain any stale pending notification left by a prior timeout before arming HW.
        let token = match VDPU383_IRQ_NOTIFY.register(&registration) {
            IrqRegisterResult::ConsumedPending => match VDPU383_IRQ_NOTIFY.register(&registration) {
                IrqRegisterResult::Registered(t)
                | IrqRegisterResult::NotificationInFlight(t) => t,
                IrqRegisterResult::ConsumedPending | IrqRegisterResult::Occupied => {
                    return Err(VfsError::ResourceBusy);
                }
            },
            IrqRegisterResult::Registered(t) | IrqRegisterResult::NotificationInFlight(t) => t,
            IrqRegisterResult::Occupied => return Err(VfsError::ResourceBusy),
        };

        if let Err(err) = vdpu383::start_task(regs, write_ranges) {
            let _ = scheduler::sync::irq::quiesce_irq_wait(token);
            return Err(map_start_err(err));
        }

        let park = WaitQueue::new();
        let _timed_out = park.wait_timeout_until(timeout, || {
            !token.is_attached() || VDPU383_IRQ_DONE.load(Ordering::Acquire)
        });
        let _ = scheduler::sync::irq::quiesce_irq_wait(token);

        if VDPU383_IRQ_DONE.load(Ordering::Acquire) {
            return Ok(Vdpu383WaitOutcome::Completed(
                VDPU383_IRQ_STATUS.load(Ordering::Relaxed),
            ));
        }
        if let Some(status) = vdpu383::ack_irq_from_isr() {
            return Ok(Vdpu383WaitOutcome::Completed(status));
        }
    } else {
        vdpu383::start_task(regs, write_ranges).map_err(map_start_err)?;
        let deadline = axklib::time::monotonic_nanos().saturating_add(timeout.as_nanos() as u64);
        while axklib::time::monotonic_nanos() < deadline {
            if let Some(status) = vdpu383::ack_irq_from_isr() {
                return Ok(Vdpu383WaitOutcome::Completed(status));
            }
            core::hint::spin_loop();
        }
    }

    Ok(Vdpu383WaitOutcome::TimedOut)
}

/// Validate and retain the very same file, even if another thread closes or
/// reuses the descriptor between submission and completion.
#[cfg(feature = "vdpu383")]
fn resolve_vdpu_buffer(fd: u32) -> Option<(vdpu383::ResolvedDmaBuf, Arc<dyn FileLike>)> {
    let file = get_file_like(c_int::try_from(fd).ok()?).ok()?;
    let (base, size) = if let Some(frame) = file.downcast_ref::<VdpuFrame>() {
        let range = frame.phys_range();
        (range.start.as_usize(), range.size())
    } else {
        let buf = file.downcast_ref::<DmaBufFile>()?;
        (buf.phys_base(), buf.size())
    };
    let address = u32::try_from(base).ok()?;
    Some((vdpu383::ResolvedDmaBuf { address, size }, file))
}

#[cfg(feature = "jpeg")]
fn resolve_dmabuf_entry(
    fd: u32,
    imported: &mut Vec<Arc<crate::file::dmabuf::DmaBufFile>>,
) -> Option<(u32, usize)> {
    let Some(buf) = resolve_contiguous_dmabuf(fd as c_int) else {
        warn!("mpp_service: register fd {fd} is not a resolvable dma-buf");
        return None;
    };
    let phys = buf.phys_base();
    match u32::try_from(phys) {
        Ok(address) => {
            let size = buf.size();
            imported.push(buf);
            Some((address, size))
        }
        Err(_) => {
            warn!("mpp_service: dma-buf fd {fd} phys {phys:#x} exceeds 32-bit VPU range");
            None
        }
    }
}

#[cfg(all(feature = "vdpu383", test, not(axtest)))]
mod tests {
    use core::sync::atomic::AtomicUsize;

    use alloc::boxed::Box;
    use ax_driver::vdpu383::registers::{REG_FMT, REG_RLC_BASE, REG_STATUS, RkvdecFormat};

    use super::*;

    struct DmaTracker(Arc<AtomicUsize>);

    impl Drop for DmaTracker {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    struct LocalCounters {
        submitted: AtomicU64,
        completed: AtomicU64,
        hw_errors: AtomicU64,
        timeouts: AtomicU64,
        faulted: AtomicBool,
        retained_dma: AtomicU64,
    }

    impl LocalCounters {
        fn new() -> Self {
            Self {
                submitted: AtomicU64::new(0),
                completed: AtomicU64::new(0),
                hw_errors: AtomicU64::new(0),
                timeouts: AtomicU64::new(0),
                faulted: AtomicBool::new(false),
                retained_dma: AtomicU64::new(0),
            }
        }

        fn view(&'static self) -> Vdpu383Counters {
            Vdpu383Counters {
                submitted: &self.submitted,
                completed: &self.completed,
                hw_errors: &self.hw_errors,
                timeouts: &self.timeouts,
                faulted: &self.faulted,
                retained_dma: &self.retained_dma,
            }
        }
    }

    struct FakeVdpuHw {
        wait_outcomes: VecDeque<VfsResult<Vdpu383WaitOutcome>>,
        recover_outcomes: VecDeque<Result<(), vdpu383::Error>>,
        finish_outcomes: VecDeque<Result<(), vdpu383::Error>>,
        faulted: bool,
        starts: usize,
    }

    impl FakeVdpuHw {
        fn new() -> Self {
            Self {
                wait_outcomes: VecDeque::new(),
                recover_outcomes: VecDeque::new(),
                finish_outcomes: VecDeque::new(),
                faulted: false,
                starts: 0,
            }
        }
    }

    impl Vdpu383HwOps for FakeVdpuHw {
        fn is_faulted(&self) -> bool {
            self.faulted
        }

        fn start_and_wait(
            &mut self,
            _regs: &[u32; vdpu383::registers::REG_COUNT],
            _write_ranges: &[vdpu383::WriteRange],
        ) -> VfsResult<Vdpu383WaitOutcome> {
            self.starts += 1;
            self.wait_outcomes
                .pop_front()
                .unwrap_or(Ok(Vdpu383WaitOutcome::Completed(
                    vdpu383::registers::status::FRAME_RDY,
                )))
        }

        fn finish_task(
            &mut self,
            _strm_addr: u32,
            irq_status: u32,
            _read_windows: &[vdpu383::ReadWindow],
            readback: &mut [u32; vdpu383::registers::REG_COUNT],
        ) -> Result<(), vdpu383::Error> {
            readback[REG_STATUS] = irq_status;
            let res = self.finish_outcomes.pop_front().unwrap_or(Ok(()));
            if matches!(res, Err(err) if err != vdpu383::Error::Busy) {
                self.faulted = true;
            }
            res
        }

        fn recover_after_timeout(&mut self) -> Result<(), vdpu383::Error> {
            let res = self.recover_outcomes.pop_front().unwrap_or(Ok(()));
            if matches!(res, Err(err) if err != vdpu383::Error::Busy) {
                self.faulted = true;
            }
            res
        }
    }

    fn stage_h264_task(state: &mut Vdpu383State<DmaTracker>, fd: u32, hw_faulted: bool) {
        let mut regs = [0u32; vdpu383::registers::REG_COUNT];
        regs[REG_FMT] = RkvdecFormat::H264 as u32;
        regs[REG_RLC_BASE] = fd;
        state.ensure_operational(hw_faulted).unwrap();
        state.session.set_reg_write(0, &regs[..16]).unwrap();
        state
            .session
            .set_reg_write((REG_RLC_BASE * 4) as u32, &[fd])
            .unwrap();
        state
            .session
            .set_reg_read((REG_STATUS * 4) as u32, 4, 0)
            .unwrap();
    }

    #[test]
    fn timeout_recovery_releases_dma_and_allows_subsequent_decode() {
        let counters: &'static LocalCounters = Box::leak(Box::new(LocalCounters::new()));
        let counter_view = counters.view();
        let mut hw = FakeVdpuHw::new();
        hw.wait_outcomes.push_back(Ok(Vdpu383WaitOutcome::TimedOut));
        hw.recover_outcomes.push_back(Ok(()));
        hw.wait_outcomes.push_back(Ok(Vdpu383WaitOutcome::Completed(
            vdpu383::registers::status::FRAME_RDY,
        )));
        hw.finish_outcomes.push_back(Ok(()));

        let mut state = Vdpu383State::new();
        state.init_client(hw.is_faulted()).unwrap();

        let drop1 = Arc::new(AtomicUsize::new(0));
        let drop2 = Arc::new(AtomicUsize::new(0));
        stage_h264_task(&mut state, 10, hw.is_faulted());
        let queued1 = state
            .pop_for_poll(hw.is_faulted(), |_| {
                Some((
                    vdpu383::ResolvedDmaBuf {
                        address: 0x1000_0000,
                        size: 4096,
                    },
                    DmaTracker(drop1.clone()),
                ))
            })
            .unwrap();

        let mut readback = [0u32; vdpu383::registers::REG_COUNT];
        let (_, outcome1) =
            execute_vdpu383_dispatch(&mut hw, &counter_view, queued1, &mut readback);
        assert!(matches!(outcome1, DispatchOutcome::RecoveredTimeout));
        assert_eq!(drop1.load(Ordering::Relaxed), 1);
        assert!(!state.is_faulted());
        assert_eq!(counters.timeouts.load(Ordering::Relaxed), 1);

        // Next decode succeeds on the recovered device.
        stage_h264_task(&mut state, 11, hw.is_faulted());
        let queued2 = state
            .pop_for_poll(hw.is_faulted(), |_| {
                Some((
                    vdpu383::ResolvedDmaBuf {
                        address: 0x2000_0000,
                        size: 4096,
                    },
                    DmaTracker(drop2.clone()),
                ))
            })
            .unwrap();

        let (_, outcome2) =
            execute_vdpu383_dispatch(&mut hw, &counter_view, queued2, &mut readback);
        match outcome2 {
            DispatchOutcome::Completed { irq_status } => {
                assert_eq!(irq_status, vdpu383::registers::status::FRAME_RDY);
                assert_eq!(readback[REG_STATUS], vdpu383::registers::status::FRAME_RDY);
            }
            _ => panic!("expected successful decode after timeout recovery"),
        }
        assert_eq!(drop2.load(Ordering::Relaxed), 1);
        assert_eq!(counters.completed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn timeout_recovery_failure_faults_retains_dma_and_blocks_next_tasks() {
        let counters: &'static LocalCounters = Box::leak(Box::new(LocalCounters::new()));
        let counter_view = counters.view();
        let mut hw = FakeVdpuHw::new();
        hw.wait_outcomes.push_back(Ok(Vdpu383WaitOutcome::TimedOut));
        hw.recover_outcomes
            .push_back(Err(vdpu383::Error::ResetFailed));

        let mut state = Vdpu383State::new();
        state.init_client(hw.is_faulted()).unwrap();

        let drop_inflight = Arc::new(AtomicUsize::new(0));
        let drop_pending = Arc::new(AtomicUsize::new(0));

        // Queue in-flight task #1 followed by fast-mode task #2 (not started yet).
        stage_h264_task(&mut state, 20, hw.is_faulted());
        state
            .finalize_staged(hw.is_faulted(), |_| {
                Some((
                    vdpu383::ResolvedDmaBuf {
                        address: 0x1000_0000,
                        size: 4096,
                    },
                    DmaTracker(drop_inflight.clone()),
                ))
            })
            .unwrap();
        stage_h264_task(&mut state, 21, hw.is_faulted());
        state
            .finalize_staged(hw.is_faulted(), |_| {
                Some((
                    vdpu383::ResolvedDmaBuf {
                        address: 0x2000_0000,
                        size: 4096,
                    },
                    DmaTracker(drop_pending.clone()),
                ))
            })
            .unwrap();

        let queued1 = state
            .pop_for_poll(hw.is_faulted(), |_| unreachable!())
            .unwrap();
        let mut readback = [0u32; vdpu383::registers::REG_COUNT];
        let (_, outcome) =
            execute_vdpu383_dispatch(&mut hw, &counter_view, queued1, &mut readback);
        match outcome {
            DispatchOutcome::Faulted { in_flight_dma } => {
                state.abort_on_hw_fault(in_flight_dma, &counter_view);
            }
            _ => panic!("expected fault outcome when timeout recovery fails"),
        }

        assert!(state.is_faulted());
        assert!(counters.faulted.load(Ordering::Acquire));
        assert_eq!(counters.retained_dma.load(Ordering::Relaxed), 1);
        // Potentially active in-flight DMA stays pinned; unstarted pending DMA is freed.
        assert_eq!(drop_inflight.load(Ordering::Relaxed), 0);
        assert_eq!(drop_pending.load(Ordering::Relaxed), 1);

        // Session teardown or new session creation must keep the fault and DMA retention.
        state.reset_session();
        assert_eq!(state.init_client(hw.is_faulted()), Err(VfsError::Io));
        assert_eq!(state.ensure_operational(hw.is_faulted()), Err(VfsError::Io));
        assert_eq!(drop_inflight.load(Ordering::Relaxed), 0);
        assert_eq!(hw.starts, 1);
    }

    #[test]
    fn finish_task_reset_failure_faults_retains_dma_and_halts_dispatch() {
        let counters: &'static LocalCounters = Box::leak(Box::new(LocalCounters::new()));
        let counter_view = counters.view();
        let mut hw = FakeVdpuHw::new();
        hw.wait_outcomes.push_back(Ok(Vdpu383WaitOutcome::Completed(
            vdpu383::registers::status::BUS_ERROR,
        )));
        hw.finish_outcomes
            .push_back(Err(vdpu383::Error::ResetFailed));

        let mut state = Vdpu383State::new();
        state.init_client(hw.is_faulted()).unwrap();

        let drop_inflight = Arc::new(AtomicUsize::new(0));
        let drop_pending = Arc::new(AtomicUsize::new(0));

        stage_h264_task(&mut state, 30, hw.is_faulted());
        state
            .finalize_staged(hw.is_faulted(), |_| {
                Some((
                    vdpu383::ResolvedDmaBuf {
                        address: 0x3000_0000,
                        size: 4096,
                    },
                    DmaTracker(drop_inflight.clone()),
                ))
            })
            .unwrap();
        stage_h264_task(&mut state, 31, hw.is_faulted());
        state
            .finalize_staged(hw.is_faulted(), |_| {
                Some((
                    vdpu383::ResolvedDmaBuf {
                        address: 0x4000_0000,
                        size: 4096,
                    },
                    DmaTracker(drop_pending.clone()),
                ))
            })
            .unwrap();

        let queued1 = state
            .pop_for_poll(hw.is_faulted(), |_| unreachable!())
            .unwrap();
        let mut readback = [0u32; vdpu383::registers::REG_COUNT];
        let (_, outcome) =
            execute_vdpu383_dispatch(&mut hw, &counter_view, queued1, &mut readback);
        match outcome {
            DispatchOutcome::Faulted { in_flight_dma } => {
                state.abort_on_hw_fault(in_flight_dma, &counter_view);
            }
            _ => panic!("expected fault outcome when post-error reset fails"),
        }

        assert_eq!(counters.hw_errors.load(Ordering::Relaxed), 1);
        assert_eq!(counters.completed.load(Ordering::Relaxed), 0);
        assert!(state.is_faulted());
        assert_eq!(drop_inflight.load(Ordering::Relaxed), 0);
        assert_eq!(drop_pending.load(Ordering::Relaxed), 1);
        assert_eq!(
            state
                .pop_for_poll(hw.is_faulted(), |_| None)
                .map(|_| ()),
            Err(VfsError::Io)
        );
        assert_eq!(hw.starts, 1);
    }

    #[test]
    fn repeated_session_create_and_destroy_cycles_decode_without_leaks() {
        let counters: &'static LocalCounters = Box::leak(Box::new(LocalCounters::new()));
        let counter_view = counters.view();
        let mut hw = FakeVdpuHw::new();
        let mut state = Vdpu383State::new();
        let total_drops = Arc::new(AtomicUsize::new(0));
        let mut created_dma = 0usize;

        for round in 0..6u32 {
            state.init_client(hw.is_faulted()).unwrap();

            // Two pipelined frames decoded to completion in each session.
            for frame in 0..2u32 {
                stage_h264_task(&mut state, 40 + round * 4 + frame, hw.is_faulted());
                state
                    .finalize_staged(hw.is_faulted(), |_| {
                        created_dma += 1;
                        Some((
                            vdpu383::ResolvedDmaBuf {
                                address: 0x5000_0000 + ((round * 4 + frame) * 4096),
                                size: 4096,
                            },
                            DmaTracker(total_drops.clone()),
                        ))
                    })
                    .unwrap();
            }

            for _ in 0..2 {
                let queued = state
                    .pop_for_poll(hw.is_faulted(), |_| None)
                    .unwrap();
                let mut readback = [0u32; vdpu383::registers::REG_COUNT];
                let (_, outcome) =
                    execute_vdpu383_dispatch(&mut hw, &counter_view, queued, &mut readback);
                assert!(matches!(outcome, DispatchOutcome::Completed { .. }));
            }

            // Stage an extra unpolled frame on odd sessions before session destruction
            // to ensure teardown clears residual staged/queued state.
            if round % 2 == 1 {
                stage_h264_task(&mut state, 100 + round, hw.is_faulted());
                state
                    .finalize_staged(hw.is_faulted(), |_| {
                        created_dma += 1;
                        Some((
                            vdpu383::ResolvedDmaBuf {
                                address: 0x6000_0000 + (round * 4096),
                                size: 4096,
                            },
                            DmaTracker(total_drops.clone()),
                        ))
                    })
                    .unwrap();
            }

            state.reset_session();
            assert!(!state.is_faulted());
            assert_eq!(total_drops.load(Ordering::Relaxed), created_dma);
        }

        assert_eq!(counters.completed.load(Ordering::Relaxed), 12);
        assert_eq!(created_dma, 15);
    }

    struct WarmupMmio {
        regs: [u32; vdpu383::registers::REG_COUNT],
        link: [u32; 0x100 / 4],
        warmup_irq: u32,
        warmup_status: u32,
        warmup_started: bool,
    }

    impl WarmupMmio {
        fn new(warmup_irq: u32, warmup_status: u32) -> Self {
            Self {
                regs: [0; vdpu383::registers::REG_COUNT],
                link: [0; 0x100 / 4],
                warmup_irq,
                warmup_status,
                warmup_started: false,
            }
        }
    }

    impl vdpu383::VdpuMmio for WarmupMmio {
        fn read_reg(&self, byte_offset: usize) -> u32 {
            self.regs[byte_offset / 4]
        }

        fn write_reg(&mut self, byte_offset: usize, value: u32) {
            self.regs[byte_offset / 4] = value;
        }

        fn read_link(&self, byte_offset: usize) -> u32 {
            use vdpu383::registers::link::{IRQ, STATUS};
            if self.warmup_started {
                if byte_offset == IRQ {
                    return self.warmup_irq;
                }
                if byte_offset == STATUS {
                    return self.warmup_status;
                }
            }
            self.link[byte_offset / 4]
        }

        fn write_link(&mut self, byte_offset: usize, value: u32) {
            if byte_offset == vdpu383::registers::link::CFG && value == 1 {
                self.warmup_started = true;
            }
            self.link[byte_offset / 4] = value;
        }

        fn write_barrier(&self) {}
    }

    struct CoreWarmupHw {
        core: vdpu383::Vdpu383Core<WarmupMmio>,
        starts: usize,
        now_ns: u64,
    }

    impl CoreWarmupHw {
        fn new(warmup_irq: u32, warmup_status: u32) -> Self {
            Self {
                core: vdpu383::Vdpu383Core::new(WarmupMmio::new(warmup_irq, warmup_status)),
                starts: 0,
                now_ns: 0,
            }
        }
    }

    impl Vdpu383HwOps for CoreWarmupHw {
        fn is_faulted(&self) -> bool {
            self.core.is_faulted()
        }

        fn start_and_wait(
            &mut self,
            regs: &[u32; vdpu383::registers::REG_COUNT],
            write_ranges: &[vdpu383::WriteRange],
        ) -> VfsResult<Vdpu383WaitOutcome> {
            self.core
                .start_task(regs, write_ranges)
                .map_err(|err| match err {
                    vdpu383::VdpuError::DeviceFaulted => VfsError::Io,
                    _ => VfsError::InvalidData,
                })?;
            self.starts += 1;
            Ok(Vdpu383WaitOutcome::TimedOut)
        }

        fn finish_task(
            &mut self,
            _strm_addr: u32,
            _irq_status: u32,
            _read_windows: &[vdpu383::ReadWindow],
            _readback: &mut [u32; vdpu383::registers::REG_COUNT],
        ) -> Result<(), vdpu383::Error> {
            Ok(())
        }

        fn recover_after_timeout(&mut self) -> Result<(), vdpu383::Error> {
            let now_ns = &mut self.now_ns;
            let mut clock = || {
                *now_ns += 50_000;
                *now_ns
            };
            self.core
                .recover_after_timeout(&mut clock, |mmio, clk| {
                    vdpu383::warmup::run_link_warmup(mmio, 0x2000_1000, clk)
                })
                .map_err(|_| vdpu383::Error::ResetFailed)
        }
    }

    fn enqueue_tracked_task(
        state: &mut Vdpu383State<DmaTracker>,
        fd: u32,
        phys: u32,
        drops: &Arc<AtomicUsize>,
        hw_faulted: bool,
    ) -> QueuedVdpu383Task<DmaTracker> {
        stage_h264_task(state, fd, hw_faulted);
        state
            .pop_for_poll(hw_faulted, |_| {
                Some((
                    vdpu383::ResolvedDmaBuf {
                        address: phys,
                        size: 4096,
                    },
                    DmaTracker(drops.clone()),
                ))
            })
            .unwrap()
    }

    fn assert_warmup_error_faults_retains_dma_and_blocks_next(status: u32) {
        let counters: &'static LocalCounters = Box::leak(Box::new(LocalCounters::new()));
        let counter_view = counters.view();
        let mut hw = CoreWarmupHw::new(1, status);
        let mut state = Vdpu383State::new();
        state.init_client(hw.is_faulted()).unwrap();

        let drop_a = Arc::new(AtomicUsize::new(0));
        let drop_b = Arc::new(AtomicUsize::new(0));
        let queued_a = enqueue_tracked_task(&mut state, 70, 0x7000_0000, &drop_a, hw.is_faulted());
        let queued_b = enqueue_tracked_task(&mut state, 71, 0x7100_0000, &drop_b, hw.is_faulted());

        let mut readback = [0u32; vdpu383::registers::REG_COUNT];
        let (_, outcome_a) =
            execute_vdpu383_dispatch(&mut hw, &counter_view, queued_a, &mut readback);
        match outcome_a {
            DispatchOutcome::Faulted { in_flight_dma } => {
                state.abort_on_hw_fault(in_flight_dma, &counter_view);
            }
            _ => panic!("expected fault outcome when warmup reported error status {status:#x}"),
        }

        assert!(hw.is_faulted());
        assert!(state.is_faulted());
        assert!(counters.faulted.load(Ordering::Acquire));
        assert_eq!(drop_a.load(Ordering::Relaxed), 0);
        assert_eq!(counters.retained_dma.load(Ordering::Relaxed), 1);

        let (_, outcome_b) =
            execute_vdpu383_dispatch(&mut hw, &counter_view, queued_b, &mut readback);
        assert!(matches!(
            outcome_b,
            DispatchOutcome::Faulted { ref in_flight_dma } if in_flight_dma.is_empty()
        ));
        assert_eq!(hw.starts, 1);
        assert_eq!(drop_a.load(Ordering::Relaxed), 0);
        assert_eq!(drop_b.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn timeout_warmup_bus_error_faults_retains_dma_and_blocks_next_frame() {
        assert_warmup_error_faults_retains_dma_and_blocks_next(
            vdpu383::registers::status::BUS_ERROR | vdpu383::registers::status::FRAME_RDY,
        );
    }

    #[test]
    fn timeout_warmup_ip_timeout_faults_retains_dma_and_blocks_next_frame() {
        assert_warmup_error_faults_retains_dma_and_blocks_next(
            vdpu383::registers::status::IP_TIMEOUT,
        );
    }

    fn assert_busy_fault_visible_before_session_lock(recover_busy: bool) {
        let counters: &'static LocalCounters = Box::leak(Box::new(LocalCounters::new()));
        let counter_view = counters.view();
        let mut hw = FakeVdpuHw::new();
        if recover_busy {
            hw.wait_outcomes.push_back(Ok(Vdpu383WaitOutcome::TimedOut));
            hw.recover_outcomes.push_back(Err(vdpu383::Error::Busy));
        } else {
            hw.wait_outcomes.push_back(Ok(Vdpu383WaitOutcome::Completed(
                vdpu383::registers::status::BUS_ERROR,
            )));
            hw.finish_outcomes.push_back(Err(vdpu383::Error::Busy));
        }

        let mut state = Vdpu383State::new();
        state.init_client(hw.is_faulted()).unwrap();

        let drop_a = Arc::new(AtomicUsize::new(0));
        let drop_b = Arc::new(AtomicUsize::new(0));
        let queued_a = enqueue_tracked_task(&mut state, 80, 0x8000_0000, &drop_a, hw.is_faulted());
        let queued_b = enqueue_tracked_task(&mut state, 81, 0x8100_0000, &drop_b, hw.is_faulted());

        let mut readback = [0u32; vdpu383::registers::REG_COUNT];
        let (_, outcome_a) =
            execute_vdpu383_dispatch(&mut hw, &counter_view, queued_a, &mut readback);
        let in_flight_a = match outcome_a {
            DispatchOutcome::Faulted { in_flight_dma } => in_flight_dma,
            _ => panic!("expected fault outcome on Busy return"),
        };

        // Simulates the window after A releases `VDPU383_HW_LOCK` and before A acquires `state_lock`:
        // driver-level `hw.is_faulted()` is still false on `Error::Busy`, yet `counters.faulted`
        // must already be set so already-dequeued task B does not start.
        assert!(!hw.is_faulted());
        assert!(counters.faulted.load(Ordering::Acquire));

        let (_, outcome_b) =
            execute_vdpu383_dispatch(&mut hw, &counter_view, queued_b, &mut readback);
        let in_flight_b = match outcome_b {
            DispatchOutcome::Faulted { in_flight_dma } => in_flight_dma,
            _ => panic!("expected queued task B to be rejected by published fault flag"),
        };
        assert!(in_flight_b.is_empty());
        assert_eq!(hw.starts, 1);
        assert_eq!(drop_b.load(Ordering::Relaxed), 1);

        // Even if B reaches `abort_on_hw_fault` first, A still pins its active DMA reference.
        state.abort_on_hw_fault(in_flight_b, &counter_view);
        state.abort_on_hw_fault(in_flight_a, &counter_view);
        assert!(state.is_faulted());
        assert!(counters.faulted.load(Ordering::Acquire));
        assert_eq!(drop_a.load(Ordering::Relaxed), 0);
        assert_eq!(counters.retained_dma.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn finish_task_busy_blocks_queued_task_before_session_lock_and_retains_dma() {
        assert_busy_fault_visible_before_session_lock(false);
    }

    #[test]
    fn recover_after_timeout_busy_blocks_queued_task_before_session_lock_and_retains_dma() {
        assert_busy_fault_visible_before_session_lock(true);
    }
}
