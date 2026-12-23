//! OS-independent Rockchip MPP (`/dev/mpp_service`) wire protocol and
//! task-assembly state machine for VDPU383 (`VPU_CLIENT_RKVDEC`).

use crate::registers::{self, REG_COUNT, REG_FMT, RkvdecFormat};

/// `MPP_IOC_CFG_V1 = _IOW('v', 1, unsigned int)`.
pub const MPP_IOC_CFG_V1: u32 = 0x4004_7601;

/// Client/device type for `rkvdec` (`VPU_CLIENT_RKVDEC`).
pub const MPP_DEVICE_RKVDEC: u32 = 9;
/// `PROBE_HW_SUPPORT` capability bit for `rkvdec` (`HAVE_RKVDEC`).
pub const HW_SUPPORT_RKVDEC: u32 = 1 << MPP_DEVICE_RKVDEC;

/// Maximum request records processed in a single ioctl batch.
pub const MAX_MSG_NUM: usize = 32;
/// Maximum address-offset fixups recorded per task.
pub const MAX_REG_OFFSETS: usize = 32;
/// Maximum `SET_REG_WRITE` slices recorded per task.
pub const MAX_WRITE_RANGES: usize = 16;
/// Maximum `SET_REG_READ` windows recorded per task.
pub const MAX_READ_WINDOWS: usize = 16;
/// Maximum distinct imported dma-buf fds cached per task.
pub const MAX_IMPORTED_FDS: usize = 32;

/// `MppReqV1` request flags.
pub mod flags {
    /// More request records follow in this ioctl batch.
    pub const MULTI_MSG: u32 = 0x0000_0001;
    /// Final request record in this ioctl batch.
    pub const LAST_MSG: u32 = 0x0000_0002;
    /// Register address slots already hold device addresses rather than fds.
    pub const REG_FD_NO_TRANS: u32 = 0x0000_0004;
    /// Address offsets are passed via `SET_REG_ADDR_OFFSET`.
    pub const REG_OFFSET_ALONE: u32 = 0x0000_0010;
}

/// `MppServiceCmdType` command identifiers.
pub mod cmd {
    /// Query hardware capability bitmap supported by `/dev/mpp_service`.
    pub const PROBE_HW_SUPPORT: u32 = 0x000;
    /// Query hardware version/product id for the active client type.
    pub const QUERY_HW_ID: u32 = 0x001;
    /// Query optional kernel command bitmap.
    pub const QUERY_CMD_SUPPORT: u32 = 0x002;
    /// Query kernel runtime capabilities.
    pub const QUERY_CAP_SUPPORT: u32 = 0x003;
    /// Bind the session to a specific client type.
    pub const INIT_CLIENT_TYPE: u32 = 0x100;
    /// Supply a contiguous register slice to write to the hardware block.
    pub const SET_REG_WRITE: u32 = 0x200;
    /// Request a register slice to read back after hardware completion.
    pub const SET_REG_READ: u32 = 0x201;
    /// Supply `{index, offset}` fixups added to translated dma-buf addresses.
    pub const SET_REG_ADDR_OFFSET: u32 = 0x202;
    /// Supply SRAM RCB sizing hints (`MPP_CMD_SET_RCB_INFO`).
    pub const SET_RCB_INFO: u32 = 0x204;
    /// Block until the current task finishes and copy readback registers back.
    pub const POLL_HW_FINISH: u32 = 0x300;
    /// IRQ-driven completion variant of `POLL_HW_FINISH`.
    pub const POLL_HW_IRQ: u32 = 0x301;
    /// Reset session state.
    pub const RESET_SESSION: u32 = 0x400;
    /// Translate dma-buf fd to IOVA (`MPP_CMD_TRANS_FD_TO_IOVA`).
    pub const TRANS_FD_TO_IOVA: u32 = 0x401;
    /// Release translated dma-buf (`MPP_CMD_RELEASE_FD`).
    pub const RELEASE_FD: u32 = 0x402;
    /// Submit task batches for asynchronous execution (`MPP_CMD_SEND_CODEC_INFO`).
    pub const SEND_CODEC_INFO: u32 = 0x203;
}

/// Wire layout of `struct mpp_request` (`MppReqV1`), 24 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MppRequest {
    /// Command id (`cmd::*`).
    pub cmd: u32,
    /// Batch/control flags (`flags::*`).
    pub flag: u32,
    /// Payload size in bytes.
    pub size: u32,
    /// Register byte offset for read/write commands.
    pub offset: u32,
    /// Userspace pointer to payload bytes.
    pub data_ptr: u64,
}

/// Wire layout of `struct reg_offset_elem` (`RegOffsetInfo`), 8 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RegOffset {
    /// Target register word index.
    pub index: u32,
    /// Byte offset added to the resolved dma-buf address.
    pub offset: u32,
}

/// A word-aligned register slice queued by `SET_REG_WRITE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WriteRange {
    /// Starting 32-bit register index.
    pub start_word: usize,
    /// Number of 32-bit words in this slice.
    pub word_count: usize,
}

/// A register readback window queued by `SET_REG_READ`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReadWindow {
    /// Starting 32-bit register index.
    pub first_word: usize,
    /// Number of 32-bit words to copy back.
    pub word_count: usize,
    /// Userspace buffer pointer receiving the copied words.
    pub user_dst: usize,
}

/// Resolved base address and allocation size of a contiguous dma-buf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedDmaBuf {
    /// 32-bit device-visible physical/bus address.
    pub address: u32,
    /// Complete dma-buf backing allocation length in bytes.
    pub size: usize,
}

/// Errors returned while validating or resolving an MPP task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MppError {
    /// Session received a client type other than `VPU_CLIENT_RKVDEC`.
    #[error("MPP client type {0} is not VPU_CLIENT_RKVDEC")]
    BadClientType(u32),
    /// Task execution was requested before any registers were programmed.
    #[error("MPP poll requested before registers were configured")]
    NoRegisters,
    /// Unaligned or out-of-range register offset/size passed in ioctl.
    #[error("MPP register slice offset/size is invalid or unaligned")]
    InvalidRegRange,
    /// Codec format in `regs[REG_FMT]` is not supported by VDPU383.
    #[error("VDPU383 codec format {0} is unsupported")]
    UnsupportedFormat(u32),
    /// Too many `SET_REG_WRITE` ranges in one task.
    #[error("MPP write range table is full")]
    TooManyWriteRanges,
    /// Too many `SET_REG_READ` windows in one task.
    #[error("MPP read window table is full")]
    TooManyReadWindows,
    /// Too many `SET_REG_ADDR_OFFSET` elements in one task.
    #[error("MPP register offset table is full")]
    TooManyOffsets,
    /// Address slot dma-buf fd could not be resolved.
    #[error("MPP dma-buf file descriptor {0} could not be resolved")]
    UnresolvedFd(u32),
    /// Resolved dma-buf address addition wrapped 32 bits.
    #[error("MPP dma-buf address calculation overflowed")]
    AddressOverflow,
    /// Recorded byte offset exceeds the imported dma-buf allocation.
    #[error("MPP register offset {offset} exceeds dma-buf size {size}")]
    OffsetOutOfBounds {
        /// Byte offset supplied by `SET_REG_ADDR_OFFSET`.
        offset: u32,
        /// Imported dma-buf allocation size in bytes.
        size: usize,
    },
    /// Task references more distinct fds than the inline resolution cache holds.
    #[error("MPP task exceeds maximum distinct imported dma-buf count")]
    TooManyImportedFds,
}

/// Accumulated register/fixup payload for a single VDPU383 `/dev/mpp_service` task.
#[derive(Debug, Clone)]
pub struct Vdpu383Task {
    regs: [u32; REG_COUNT],
    write_ranges: [WriteRange; MAX_WRITE_RANGES],
    write_range_count: usize,
    read_windows: [ReadWindow; MAX_READ_WINDOWS],
    read_window_count: usize,
    offsets: [RegOffset; MAX_REG_OFFSETS],
    offset_count: usize,
    no_trans_fds: bool,
}

impl Default for Vdpu383Task {
    fn default() -> Self {
        Self::new()
    }
}

impl Vdpu383Task {
    /// Create an empty task.
    pub const fn new() -> Self {
        Self {
            regs: [0; REG_COUNT],
            write_ranges: [WriteRange {
                start_word: 0,
                word_count: 0,
            }; MAX_WRITE_RANGES],
            write_range_count: 0,
            read_windows: [ReadWindow {
                first_word: 0,
                word_count: 0,
                user_dst: 0,
            }; MAX_READ_WINDOWS],
            read_window_count: 0,
            offsets: [RegOffset {
                index: 0,
                offset: 0,
            }; MAX_REG_OFFSETS],
            offset_count: 0,
            no_trans_fds: false,
        }
    }

    /// Return whether at least one `SET_REG_WRITE` slice has been recorded.
    pub fn has_writes(&self) -> bool {
        self.write_range_count > 0
    }

    /// Record whether userspace passed `REG_FD_NO_TRANS`.
    pub fn note_request_flags(&mut self, flag: u32) {
        if flag & flags::REG_FD_NO_TRANS != 0 {
            self.no_trans_fds = true;
        }
    }

    /// Stage one `SET_REG_WRITE` slice into the task shadow register file.
    pub fn set_reg_write(&mut self, offset_bytes: u32, words: &[u32]) -> Result<(), MppError> {
        if !offset_bytes.is_multiple_of(4) {
            return Err(MppError::InvalidRegRange);
        }
        let start = (offset_bytes / 4) as usize;
        if start >= REG_COUNT || words.len() > REG_COUNT - start {
            return Err(MppError::InvalidRegRange);
        }
        if words.is_empty() {
            return Ok(());
        }
        if self.write_range_count >= MAX_WRITE_RANGES {
            return Err(MppError::TooManyWriteRanges);
        }
        self.regs[start..start + words.len()].copy_from_slice(words);
        self.write_ranges[self.write_range_count] = WriteRange {
            start_word: start,
            word_count: words.len(),
        };
        self.write_range_count += 1;
        Ok(())
    }

    /// Record a `SET_REG_READ` window for post-decode copyback.
    pub fn set_reg_read(
        &mut self,
        offset_bytes: u32,
        size_bytes: u32,
        user_dst: usize,
    ) -> Result<(), MppError> {
        if !offset_bytes.is_multiple_of(4) || !size_bytes.is_multiple_of(4) {
            return Err(MppError::InvalidRegRange);
        }
        let first_word = (offset_bytes / 4) as usize;
        let word_count = (size_bytes / 4) as usize;
        if first_word >= REG_COUNT || word_count > REG_COUNT - first_word {
            return Err(MppError::InvalidRegRange);
        }
        if word_count == 0 {
            return Ok(());
        }
        if self.read_window_count >= MAX_READ_WINDOWS {
            return Err(MppError::TooManyReadWindows);
        }
        self.read_windows[self.read_window_count] = ReadWindow {
            first_word,
            word_count,
            user_dst,
        };
        self.read_window_count += 1;
        Ok(())
    }

    /// Record `{index, offset}` address fixups (`SET_REG_ADDR_OFFSET`).
    pub fn add_reg_offsets(&mut self, elems: &[RegOffset]) -> Result<(), MppError> {
        for &elem in elems {
            if self.offset_count >= MAX_REG_OFFSETS {
                return Err(MppError::TooManyOffsets);
            }
            self.offsets[self.offset_count] = elem;
            self.offset_count += 1;
        }
        Ok(())
    }

    /// Translate fd-bearing address slots to physical/device addresses plus
    /// their configured offsets, caching repeated fds within the task.
    pub fn resolve_addresses<F>(&mut self, mut resolve_fd: F) -> Result<(), MppError>
    where
        F: FnMut(u32) -> Option<ResolvedDmaBuf>,
    {
        if self.write_range_count == 0 {
            return Err(MppError::NoRegisters);
        }
        if self.no_trans_fds {
            return Ok(());
        }

        let reg8 = self.regs[REG_FMT];
        let fmt = RkvdecFormat::from_reg(reg8)
            .ok_or(MppError::UnsupportedFormat(reg8 & registers::FORMAT_MASK))?;

        let mut cache: [Option<(u32, ResolvedDmaBuf)>; MAX_IMPORTED_FDS] = [None; MAX_IMPORTED_FDS];
        let mut cache_len = 0usize;
        let mut resolved = self.regs;

        for &idx_u16 in registers::addr_reg_indices(fmt) {
            let idx = idx_u16 as usize;
            let raw_fd = self.regs[idx];
            // Unpopulated slots hold either 0 or negative sentinels (e.g. -1).
            if raw_fd == 0 || (raw_fd as i32) < 0 {
                continue;
            }
            let buf = if let Some((_, cached)) = cache[..cache_len]
                .iter()
                .flatten()
                .find(|(k, _)| *k == raw_fd)
            {
                *cached
            } else {
                if cache_len >= MAX_IMPORTED_FDS {
                    return Err(MppError::TooManyImportedFds);
                }
                let imported = resolve_fd(raw_fd).ok_or(MppError::UnresolvedFd(raw_fd))?;
                cache[cache_len] = Some((raw_fd, imported));
                cache_len += 1;
                imported
            };

            let offset = self.offset_for(idx as u32);
            if (offset as usize) >= buf.size {
                return Err(MppError::OffsetOutOfBounds {
                    offset,
                    size: buf.size,
                });
            }
            resolved[idx] = buf
                .address
                .checked_add(offset)
                .ok_or(MppError::AddressOverflow)?;
        }

        self.regs = resolved;
        Ok(())
    }

    fn offset_for(&self, index: u32) -> u32 {
        self.offsets[..self.offset_count]
            .iter()
            .find(|e| e.index == index)
            .map_or(0, |e| e.offset)
    }

    /// Return the resolved register array to program into the hardware block.
    pub fn regs(&self) -> &[u32; REG_COUNT] {
        &self.regs
    }

    /// Return the staged register slices queued via `SET_REG_WRITE`.
    pub fn write_ranges(&self) -> &[WriteRange] {
        &self.write_ranges[..self.write_range_count]
    }

    /// Return the readback windows queued via `SET_REG_READ`.
    pub fn read_windows(&self) -> &[ReadWindow] {
        &self.read_windows[..self.read_window_count]
    }
}

/// Session state for staging VDPU383 `/dev/mpp_service` tasks.
#[derive(Debug, Clone)]
pub struct Vdpu383Session {
    client_type: Option<u32>,
    current: Vdpu383Task,
}

impl Default for Vdpu383Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Vdpu383Session {
    /// Create an empty session.
    pub const fn new() -> Self {
        Self {
            client_type: None,
            current: Vdpu383Task::new(),
        }
    }

    /// Bind this session to `VPU_CLIENT_RKVDEC` (`9`).
    pub fn init_client_type(&mut self, client: u32) -> Result<(), MppError> {
        if client != MPP_DEVICE_RKVDEC {
            return Err(MppError::BadClientType(client));
        }
        self.client_type = Some(client);
        Ok(())
    }

    /// Return whether the staging task has recorded any register writes.
    pub fn has_writes(&self) -> bool {
        self.current.has_writes()
    }

    /// Record whether userspace passed `REG_FD_NO_TRANS`.
    pub fn note_request_flags(&mut self, flag: u32) {
        self.current.note_request_flags(flag);
    }

    /// Stage one `SET_REG_WRITE` slice into the shadow register file.
    pub fn set_reg_write(&mut self, offset_bytes: u32, words: &[u32]) -> Result<(), MppError> {
        self.current.set_reg_write(offset_bytes, words)
    }

    /// Record a `SET_REG_READ` window for post-decode copyback.
    pub fn set_reg_read(
        &mut self,
        offset_bytes: u32,
        size_bytes: u32,
        user_dst: usize,
    ) -> Result<(), MppError> {
        self.current
            .set_reg_read(offset_bytes, size_bytes, user_dst)
    }

    /// Record `{index, offset}` address fixups (`SET_REG_ADDR_OFFSET`).
    pub fn add_reg_offsets(&mut self, elems: &[RegOffset]) -> Result<(), MppError> {
        self.current.add_reg_offsets(elems)
    }

    /// Translate fd-bearing address slots in the staging task.
    pub fn resolve_addresses<F>(&mut self, resolve_fd: F) -> Result<(), MppError>
    where
        F: FnMut(u32) -> Option<ResolvedDmaBuf>,
    {
        self.current.resolve_addresses(resolve_fd)
    }

    /// Take the staged task and reset the staging slot while retaining `client_type`.
    pub fn take_task(&mut self) -> Result<Vdpu383Task, MppError> {
        if !self.current.has_writes() {
            return Err(MppError::NoRegisters);
        }
        Ok(core::mem::take(&mut self.current))
    }

    /// Return the resolved register array of the staging task.
    pub fn regs(&self) -> &[u32; REG_COUNT] {
        self.current.regs()
    }

    /// Return the staged register slices queued via `SET_REG_WRITE`.
    pub fn write_ranges(&self) -> &[WriteRange] {
        self.current.write_ranges()
    }

    /// Return the readback windows queued via `SET_REG_READ`.
    pub fn read_windows(&self) -> &[ReadWindow] {
        self.current.read_windows()
    }

    /// Return the bound client type, if `INIT_CLIENT_TYPE` has been called.
    pub fn client_type(&self) -> Option<u32> {
        self.client_type
    }

    /// Clear per-frame task state while retaining `client_type`.
    pub fn clear_task(&mut self) {
        self.current = Vdpu383Task::new();
    }

    /// Reset the entire session back to its initial state.
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_sparse_h264_write_slices_and_dedups_repeated_fds() {
        let mut session = Vdpu383Session::new();
        session.init_client_type(MPP_DEVICE_RKVDEC).unwrap();

        let ctrl = [1u32; 24]; // regs 8..32 (reg8 = 1 -> H.264)
        session.set_reg_write(0x20, &ctrl).unwrap();

        let mut addrs = [0u32; 108]; // regs 128..236
        addrs[0] = 10; // reg128 strm_base
        addrs[1] = 11; // reg129 rps_base
        addrs[2] = 11; // reg130 cabactbl_base (shared buffer)
        addrs[3] = 11; // reg131 global_base (shared buffer)
        addrs[40] = 12; // reg168 decout_base
        addrs[41] = u32::MAX; // reg169 (-1) ignored sentinel
        session.set_reg_write(0x200, &addrs).unwrap();

        session
            .add_reg_offsets(&[
                RegOffset {
                    index: 129,
                    offset: 1024,
                },
                RegOffset {
                    index: 130,
                    offset: 4096,
                },
            ])
            .unwrap();
        session.set_reg_read(0x3c, 4, 0xdead_beef).unwrap();

        let mut resolved_calls = 0usize;
        session
            .resolve_addresses(|fd| {
                resolved_calls += 1;
                match fd {
                    10 => Some(ResolvedDmaBuf {
                        address: 0x5000_0000,
                        size: 0x10_0000,
                    }),
                    11 => Some(ResolvedDmaBuf {
                        address: 0x6000_0000,
                        size: 0x10_0000,
                    }),
                    12 => Some(ResolvedDmaBuf {
                        address: 0x7000_0000,
                        size: 0x20_0000,
                    }),
                    _ => None,
                }
            })
            .unwrap();

        assert_eq!(resolved_calls, 3);
        assert_eq!(session.regs()[128], 0x5000_0000);
        assert_eq!(session.regs()[129], 0x6000_0400);
        assert_eq!(session.regs()[130], 0x6000_1000);
        assert_eq!(session.regs()[131], 0x6000_0000);
        assert_eq!(session.regs()[168], 0x7000_0000);
        assert_eq!(session.regs()[169], u32::MAX);
        assert_eq!(session.write_ranges().len(), 2);
        assert_eq!(session.read_windows().len(), 1);
    }

    #[test]
    fn rejects_out_of_bounds_offset() {
        let mut session = Vdpu383Session::new();
        session.set_reg_write(0x20, &[1]).unwrap();
        session.set_reg_write(0x200, &[7]).unwrap();
        session
            .add_reg_offsets(&[RegOffset {
                index: 128,
                offset: 4096,
            }])
            .unwrap();
        let err = session
            .resolve_addresses(|_| {
                Some(ResolvedDmaBuf {
                    address: 0x4000_0000,
                    size: 4096,
                })
            })
            .unwrap_err();
        assert_eq!(
            err,
            MppError::OffsetOutOfBounds {
                offset: 4096,
                size: 4096
            }
        );
    }

    #[test]
    fn pipelined_take_task_isolates_overlapping_frames() {
        let mut session = Vdpu383Session::new();
        session.init_client_type(MPP_DEVICE_RKVDEC).unwrap();

        // Frame 1 submitted (`cmd_send`).
        session.set_reg_write(0x20, &[1]).unwrap();
        session.set_reg_write(0x200, &[10]).unwrap();
        session.set_reg_read(0x3c, 4, 0x1000).unwrap();
        let mut task1 = session.take_task().unwrap();

        // Frame 2 submitted (`cmd_send`) before Frame 1 polls.
        session.set_reg_write(0x20, &[1]).unwrap();
        session.set_reg_write(0x200, &[20]).unwrap();
        session.set_reg_read(0x3c, 4, 0x2000).unwrap();
        let mut task2 = session.take_task().unwrap();

        task1
            .resolve_addresses(|fd| {
                assert_eq!(fd, 10);
                Some(ResolvedDmaBuf {
                    address: 0x4100_0000,
                    size: 4096,
                })
            })
            .unwrap();
        task2
            .resolve_addresses(|fd| {
                assert_eq!(fd, 20);
                Some(ResolvedDmaBuf {
                    address: 0x4200_0000,
                    size: 4096,
                })
            })
            .unwrap();

        assert_eq!(task1.regs()[128], 0x4100_0000);
        assert_eq!(task1.read_windows()[0].user_dst, 0x1000);
        assert_eq!(task2.regs()[128], 0x4200_0000);
        assert_eq!(task2.read_windows()[0].user_dst, 0x2000);
        assert_eq!(session.take_task().unwrap_err(), MppError::NoRegisters);
    }
}
