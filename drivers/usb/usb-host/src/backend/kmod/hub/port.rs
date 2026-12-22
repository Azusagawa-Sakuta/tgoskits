use alloc::vec::Vec;

use usb_if::err::USBError;

use super::PortEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PortState {
    #[default]
    Uninit,
    Reseted,
    Probed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortAction {
    None,
    Disconnect,
    Enumerate,
}

impl PortState {
    /// A latched change can span both edges of a quick replug. Publish the
    /// removal before resetting a replacement, even when CCS is already set.
    pub fn observe(&mut self, connected: bool, changed: bool) -> PortAction {
        if *self == Self::Probed && (!connected || changed) {
            *self = Self::Uninit;
            return PortAction::Disconnect;
        }
        if *self == Self::Uninit && connected {
            return PortAction::Enumerate;
        }
        PortAction::None
    }

    /// Only Core knows when the new topology entry was actually installed.
    pub fn addressed(&mut self) {
        *self = Self::Probed;
    }
}

/// A scan yields all removals or one candidate for default address zero.
#[derive(Default)]
pub(super) struct PortScan {
    removals: Vec<PortEvent>,
    // Keep the cursor across scans, including a failed reset or address.
    cursor: u8,
    next: Option<u8>,
    error: Option<USBError>,
}

impl PortScan {
    pub(super) fn begin(&mut self) {
        self.next = None;
        self.error = None;
    }

    pub(super) fn record(&mut self, port_id: u8, action: Result<PortAction, USBError>) {
        match action {
            Ok(PortAction::Disconnect) => self.removals.push(PortEvent::Disconnected { port_id }),
            Ok(PortAction::Enumerate) => {
                // Pick the nearest candidate in circular port order.
                let distance = |id: u8| id.wrapping_sub(self.cursor);
                if self.next.is_none_or(|id| distance(port_id) < distance(id)) {
                    self.next = Some(port_id);
                }
            }
            Ok(PortAction::None) => {}
            Err(err) => {
                self.error.get_or_insert(err);
            }
        }
    }

    pub(super) fn candidate(&mut self) -> Result<Option<u8>, USBError> {
        if !self.removals.is_empty() {
            return Ok(None);
        }
        if let Some(err) = self.error.take() {
            return Err(err);
        }
        if let Some(port_id) = self.next {
            // Move before any await. A failed attempt never calls addressed().
            self.cursor = port_id.wrapping_add(1);
        }
        Ok(self.next)
    }

    pub(super) fn take_removals(&mut self) -> Vec<PortEvent> {
        core::mem::take(&mut self.removals)
    }
}

#[cfg(test)]
mod tests {
    use super::{PortAction::*, PortEvent, PortScan, PortState, USBError};

    #[test]
    fn stalled_first_port_cannot_hide_later_disconnects() {
        let mut scan = PortScan::default();
        let mut first = PortState::default();
        let mut last = PortState::Probed;
        for round in 0..4 {
            scan.begin();
            scan.record(1, Ok(first.observe(true, round == 0)));
            scan.record(4, Ok(last.observe(round == 0, round == 1)));
            if round == 1 {
                assert!(scan.candidate().unwrap().is_none());
                assert!(matches!(
                    scan.take_removals().as_slice(),
                    [PortEvent::Disconnected { port_id: 4 }]
                ));
            } else {
                // Reset or address timed out, so Core never calls addressed().
                assert_eq!(scan.candidate().unwrap(), Some(1));
                assert!(scan.take_removals().is_empty());
            }
        }
        scan.begin();
        scan.record(1, Err(USBError::Timeout));
        scan.record(2, Ok(Disconnect));
        scan.record(4, Ok(Disconnect));
        assert!(scan.candidate().unwrap().is_none());
        assert_eq!(scan.take_removals().len(), 2);
        scan.begin();
        scan.record(1, Err(USBError::Timeout));
        assert!(matches!(scan.candidate(), Err(USBError::Timeout)));
    }

    #[test]
    fn replace_coalesced_device_before_addressing_again() {
        let mut port = PortState::default();
        assert_eq!(port.observe(true, true), Enumerate);
        port.addressed();
        assert_eq!(port.observe(true, false), None);
        assert_eq!(port.observe(true, true), Disconnect);
        assert_eq!(port.observe(true, false), Enumerate);
        port.addressed();
        assert_eq!(port.observe(false, true), Disconnect);
        assert_eq!(port.observe(false, false), None);
    }

    #[test]
    fn failed_address_is_retried_without_another_change() {
        let mut port = PortState::default();
        assert_eq!(port.observe(true, true), Enumerate);
        // No commit: address assignment failed after C_CONNECTION was cleared.
        assert_eq!(port.observe(true, false), Enumerate);
        port.addressed();
        assert_eq!(port.observe(true, false), None);
    }

    #[test]
    fn review_bad_port_cannot_starve_reconnected_child() {
        let mut scan = PortScan::default();
        let mut first = PortState::default();
        let mut last = PortState::Probed;
        scan.begin();
        scan.record(4, Ok(last.observe(false, true)));
        assert_eq!(scan.take_removals().len(), 1);
        for i in 0..16 {
            scan.begin();
            scan.record(1, Ok(first.observe(true, i == 0)));
            scan.record(4, Ok(last.observe(true, i == 0)));
            assert_eq!(
                scan.candidate().unwrap(),
                Some(if i % 2 == 0 { 1 } else { 4 })
            );
        }
        last.addressed();
        scan.begin();
        scan.record(1, Ok(first.observe(true, false)));
        scan.record(4, Ok(last.observe(true, false)));
        assert_eq!(scan.candidate().unwrap(), Some(1));
    }
}
