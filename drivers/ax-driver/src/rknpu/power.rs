//! Two operating points qualified for the ROCK 4D NPU. All cores share a rail.

use alloc::sync::{Arc, Weak};

use ax_sync::RawSpinLock;

use super::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Point {
    pub hz: u32,
    pub uv: u32,
}

pub(super) const IDLE: Point = Point {
    hz: 700_000_000,
    uv: 775_000,
};
pub(super) const ACTIVE: Point = Point {
    hz: 800_000_000,
    uv: 800_000,
};

impl Point {
    pub fn for_rate(hz: u32) -> Result<Self, Error> {
        [IDLE, ACTIVE]
            .into_iter()
            .find(|opp| opp.hz == hz)
            .ok_or(Error::InvalidData)
    }
}

pub(super) trait Hardware {
    fn read(&mut self) -> Result<Point, Error>;
    fn set_voltage(&mut self, uv: u32) -> Result<(), Error>;
    fn set_rate(&mut self, hz: u32) -> Result<(), Error>;
}

fn verify(hw: &mut impl Hardware, expected: Point) -> Result<(), Error> {
    let actual = hw.read()?;
    log::info!("rknpu opp readback hz={} uv={}", actual.hz, actual.uv);
    if actual == expected {
        Ok(())
    } else {
        Err(Error::InvalidData)
    }
}

/// Never advance past an unconfirmed write. Both intermediate states
/// keep the slower clock on the higher voltage.
pub(super) fn transition(hw: &mut impl Hardware, hz: u32) -> Result<Point, Error> {
    let target = Point::for_rate(hz)?;
    let current = hw.read()?;
    let safe = Point {
        hz: IDLE.hz,
        uv: ACTIVE.uv,
    };
    // A failed second write may have left the verified intermediate point.
    // A fresh read is mandatory before resuming either direction.
    if current == target {
        return Ok(target);
    }
    if current != safe {
        if current != Point::for_rate(current.hz)? {
            return Err(Error::InvalidData);
        }
        if target == ACTIVE {
            hw.set_voltage(target.uv)?;
        } else {
            hw.set_rate(target.hz)?;
        }
        verify(hw, safe)?;
    }
    if target == ACTIVE {
        hw.set_rate(target.hz)?;
    } else {
        hw.set_voltage(target.uv)?;
    }
    verify(hw, target)?;
    Ok(target)
}

const WINDOW_NS: u64 = 100_000_000;

#[derive(Default)]
struct Activity {
    running: u32,
    last_ns: u64,
    busy_ns: [u64; 2],
    suspended: bool,
    quarantined: bool,
}

impl Activity {
    // All timestamps are read under the short meter lock. Charge precisely the
    // part of an in-flight job that falls before this event or sample boundary.
    fn advance(&mut self, now: u64) {
        let elapsed = now.saturating_sub(self.last_ns);
        self.last_ns = now;
        for (index, busy) in self.busy_ns.iter_mut().enumerate() {
            if self.running & (1 << index) != 0 {
                *busy = busy.saturating_add(elapsed);
            }
        }
    }
}

/// Shared only for accounting, never held across a submission or a rail access.
pub(super) struct Meter {
    activity: RawSpinLock<Activity>,
    clock: fn() -> u64,
}

pub(super) struct Execution {
    meter: Arc<Meter>,
    mask: u32,
}

impl Drop for Execution {
    fn drop(&mut self) {
        let mut activity = self.meter.activity.lock();
        activity.advance((self.meter.clock)());
        activity.running &= !self.mask;
    }
}

impl Meter {
    pub(super) fn begin(self: &Arc<Self>, mask: u32) -> Result<Execution, Error> {
        let mut activity = self.activity.lock();
        if activity.quarantined {
            return Err(Error::Quarantined);
        }
        if activity.suspended {
            return Err(Error::InvalidData);
        }
        if mask == 0 || mask & !3 != 0 || mask & activity.running != 0 {
            return Err(Error::InvalidData);
        }
        activity.advance((self.clock)());
        activity.running |= mask;
        Ok(Execution {
            meter: Arc::clone(self),
            mask,
        })
    }

    pub(super) fn quarantine(&self) {
        self.activity.lock().quarantined = true;
    }
}

/// A single worker owns this token. Dropping the task, including a cancelled
/// entry or an early return, expires the controller's weak registration.
pub struct GovernorWorker(Arc<()>);

pub(super) struct Governor<H> {
    hw: H,
    pub(super) meter: Arc<Meter>,
    worker: Weak<()>,
    point: Point,
    previous_ns: u64,
    quiet: u8,
}

impl<H: Hardware> Governor<H> {
    pub(super) fn new(hw: H, clock: fn() -> u64) -> Self {
        Self {
            hw,
            meter: Arc::new(Meter {
                activity: RawSpinLock::new(Activity::default()),
                clock,
            }),
            worker: Weak::new(),
            point: ACTIVE,
            previous_ns: 0,
            quiet: 0,
        }
    }

    pub(super) fn read(&mut self) -> Result<Point, Error> {
        self.hw.read()
    }

    fn switch(&mut self, target: Point) -> Result<(), Error> {
        if self.meter.activity.lock().quarantined {
            self.worker = Weak::new();
            return Err(Error::Quarantined);
        }
        match transition(&mut self.hw, target.hz) {
            Ok(point) => {
                self.point = point;
                self.meter.activity.lock().suspended = false;
                Ok(())
            }
            Err(error) => {
                // Leave the last confirmed safe ordering intact. Do not issue
                // another write blindly or admit work until a validated request.
                self.meter.activity.lock().suspended = true;
                self.worker = Weak::new();
                Err(error)
            }
        }
    }

    pub(super) fn request(
        &mut self,
        hz: u32,
        spawn: impl FnOnce(GovernorWorker) -> Result<(), Error>,
    ) -> Result<u32, Error> {
        let target = Point::for_rate(hz)?;
        if self.meter.activity.lock().quarantined {
            return Err(Error::Quarantined);
        }
        // The controller is exclusively borrowed until commit. A new task
        // cannot sample an incomplete policy. Allocation/publication failure
        // precedes the first hardware write and cannot change the old window.
        if self.worker.strong_count() == 0 {
            let token = Arc::new(());
            let registration = Arc::downgrade(&token);
            spawn(GovernorWorker(token))?;
            if registration.strong_count() == 0 {
                return Err(Error::NotFound);
            }
            self.worker = registration;
        }
        self.switch(target)?;
        let mut activity = self.meter.activity.lock();
        self.previous_ns = (self.meter.clock)();
        activity.advance(self.previous_ns);
        activity.busy_ns = [0; 2];
        self.quiet = 0;
        Ok(hz)
    }

    pub(super) fn poll(&mut self, worker: &GovernorWorker) -> Result<(), Error> {
        if !self.worker.ptr_eq(&Arc::downgrade(&worker.0)) {
            return Err(Error::NotFound);
        }
        let (now, elapsed, busy) = {
            let mut activity = self.meter.activity.lock();
            if activity.quarantined {
                self.worker = Weak::new();
                return Err(Error::Quarantined);
            }
            let now = (self.meter.clock)();
            let elapsed = now.saturating_sub(self.previous_ns);
            if elapsed < WINDOW_NS {
                return Ok(());
            }
            self.previous_ns = now;
            activity.advance(now);
            (now, elapsed, core::mem::take(&mut activity.busy_ns))
        };

        // Both engines share one supply. A single busy engine is sufficient
        // to raise the common clock. Never double count overlapping work.
        let peak = busy[0].max(busy[1]);
        let target = if peak == 0 {
            self.quiet = self.quiet.saturating_add(1);
            (self.quiet >= 3).then_some(IDLE)
        } else {
            self.quiet = 0;
            (peak.saturating_mul(10) >= elapsed).then_some(ACTIVE)
        };
        if let Some(point) = target
            && point != self.point
        {
            log::info!(
                "rknpu load t_ns={now} core_busy_ns={busy:?} window_ns={elapsed} target_hz={}",
                point.hz
            );
            self.switch(point)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;

    struct Sequence {
        at: Point,
        writes: Vec<Point>,
        stale: bool,
    }

    impl Hardware for Sequence {
        fn read(&mut self) -> Result<Point, Error> {
            Ok(self.at)
        }

        fn set_voltage(&mut self, uv: u32) -> Result<(), Error> {
            let next = Point { uv, ..self.at };
            self.writes.push(next);
            if !self.stale {
                self.at = next;
            }
            Ok(())
        }

        fn set_rate(&mut self, hz: u32) -> Result<(), Error> {
            let next = Point { hz, ..self.at };
            self.writes.push(next);
            if !self.stale {
                self.at = next;
            }
            Ok(())
        }
    }

    #[test]
    fn both_directions_require_confirmed_headroom_before_the_second_write() {
        let mid = Point {
            hz: IDLE.hz,
            uv: ACTIVE.uv,
        };
        for (from, to) in [(IDLE, ACTIVE), (ACTIVE, IDLE)] {
            let mut seq = Sequence {
                at: from,
                writes: Vec::new(),
                stale: false,
            };
            assert_eq!(transition(&mut seq, 750_000_000), Err(Error::InvalidData));
            assert!(seq.writes.is_empty());
            assert_eq!(transition(&mut seq, to.hz), Ok(to));
            assert_eq!(seq.writes, [mid, to]);
            seq.stale = true;
            seq.writes.clear();
            assert_eq!(transition(&mut seq, from.hz), Err(Error::InvalidData));
            assert_eq!(seq.writes, [mid]);
            seq.at = mid;
            seq.stale = false;
            seq.writes.clear();
            assert_eq!(transition(&mut seq, from.hz), Ok(from));
            assert_eq!(seq.writes, [from]);
        }
    }

    extern crate std;

    std::thread_local! {
        static NOW: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
    }

    fn clock() -> u64 {
        NOW.get()
    }

    fn governor() -> Governor<Sequence> {
        NOW.set(0);
        Governor::new(
            Sequence {
                at: ACTIVE,
                writes: Vec::new(),
                stale: false,
            },
            clock,
        )
    }

    fn start(control: &mut Governor<Sequence>, point: Point) -> GovernorWorker {
        let mut handle = None;
        assert_eq!(
            control.request(point.hz, |worker| {
                handle = Some(worker);
                Ok(())
            }),
            Ok(point.hz)
        );
        handle.expect("a stopped worker must restart")
    }

    #[test]
    fn overlapping_load_is_charged_per_core_across_sample_boundaries() {
        let mut control = governor();
        let worker = start(&mut control, IDLE);
        let first = control.meter.begin(1).unwrap();
        let second = control.meter.begin(2).unwrap();
        NOW.set(6 * WINDOW_NS / 100);
        drop((first, second));
        NOW.set(WINDOW_NS);
        control.poll(&worker).unwrap();
        // Two overlapping 6% loads do not reach the 10% per-core threshold.
        assert_eq!(control.read(), Ok(IDLE));

        let running = control.meter.begin(2).unwrap();
        for window in 2..=7 {
            NOW.set(window * WINDOW_NS);
            control.poll(&worker).unwrap();
            assert_eq!(control.read(), Ok(ACTIVE));
            assert_eq!(control.previous_ns, clock());
        }
        drop(running);
        for window in 8..=9 {
            NOW.set(window * WINDOW_NS);
            control.poll(&worker).unwrap();
            assert_eq!(control.read(), Ok(ACTIVE));
        }
        let running = control.meter.begin(1).unwrap();
        NOW.set(10 * WINDOW_NS);
        drop(running);
        for window in 10..=13 {
            NOW.set(window * WINDOW_NS);
            control.poll(&worker).unwrap();
            assert_eq!(control.read(), Ok(if window == 13 { IDLE } else { ACTIVE }));
        }
    }

    #[test]
    fn failed_publication_preserves_the_previous_opp_and_policy() {
        let mut control = governor();
        let worker = start(&mut control, ACTIVE);
        NOW.set(WINDOW_NS);
        control.poll(&worker).unwrap();
        drop(worker);
        NOW.set(2 * WINDOW_NS);
        assert_eq!(
            control.request(IDLE.hz, |_| Err(Error::NoMemory)),
            Err(Error::NoMemory)
        );
        assert_eq!(control.request(IDLE.hz, |_| Ok(())), Err(Error::NotFound));
        assert!(control.hw.writes.is_empty());
        assert_eq!(control.read(), Ok(ACTIVE));
        assert_eq!(control.previous_ns, WINDOW_NS);
        assert_eq!(control.quiet, 1);
        let _restarted = start(&mut control, IDLE);
        assert_eq!(control.read(), Ok(IDLE));
    }

    #[test]
    fn poll_fault_retires_the_worker_and_requires_a_verified_restart() {
        let mut control = governor();
        let old = start(&mut control, IDLE);
        assert_eq!(
            control.request(IDLE.hz, |_| panic!("duplicate worker")),
            Ok(IDLE.hz)
        );
        let running = control.meter.begin(1).unwrap();
        control.hw.stale = true;
        NOW.set(WINDOW_NS);
        assert_eq!(control.poll(&old), Err(Error::InvalidData));
        drop(running);
        assert!(matches!(control.meter.begin(1), Err(Error::InvalidData)));

        control.hw.stale = false;
        let worker = start(&mut control, ACTIVE);
        assert_eq!(control.poll(&old), Err(Error::NotFound));
        drop(old);
        control.poll(&worker).unwrap();
        drop(control.meter.begin(3).unwrap());
        control.meter.quarantine();
        assert_eq!(control.poll(&worker), Err(Error::Quarantined));
        assert_eq!(
            control.request(IDLE.hz, |_| panic!("terminal device")),
            Err(Error::Quarantined)
        );
    }
}
