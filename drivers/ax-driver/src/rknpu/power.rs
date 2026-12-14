//! Two operating points qualified for the ROCK 4D NPU. All cores share a rail.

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
    if current != Point::for_rate(current.hz)? {
        return Err(Error::InvalidData);
    }
    if current == target {
        return Ok(target);
    }
    let safe = Point {
        hz: IDLE.hz,
        uv: ACTIVE.uv,
    };
    if target == ACTIVE {
        hw.set_voltage(target.uv)?;
        verify(hw, safe)?;
        hw.set_rate(target.hz)?;
    } else {
        hw.set_rate(target.hz)?;
        verify(hw, safe)?;
        hw.set_voltage(target.uv)?;
    }
    verify(hw, target)?;
    Ok(target)
}

#[derive(Default)]
pub(super) struct Load {
    pub busy_ns: u64,
    quiet: u8,
}

impl Load {
    pub fn account(&mut self, duration_ns: u64) {
        self.busy_ns = self.busy_ns.saturating_add(duration_ns);
    }

    /// One active window at >= 10%, or three consecutive idle windows.
    pub fn sample(&mut self, elapsed_ns: u64) -> Option<Point> {
        let busy = core::mem::take(&mut self.busy_ns);
        if busy == 0 {
            self.quiet = self.quiet.saturating_add(1);
            (self.quiet >= 3).then_some(IDLE)
        } else {
            self.quiet = 0;
            (busy.saturating_mul(10) >= elapsed_ns).then_some(ACTIVE)
        }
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
        }
    }

    #[test]
    fn active_work_interrupts_the_idle_holdoff() {
        let mut load = Load::default();
        for _ in 0..2 {
            assert_eq!(load.sample(100), None);
        }
        load.account(4);
        load.account(6);
        assert_eq!(load.sample(100), Some(ACTIVE));
        assert_eq!(load.sample(100), None);
        assert_eq!(load.sample(100), None);
        assert_eq!(load.sample(100), Some(IDLE));
    }
}
