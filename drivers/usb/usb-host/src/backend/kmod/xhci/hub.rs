//! xHCI root hub (xHCI specification, section 4.19).

use alloc::{vec, vec::Vec};

use futures::{FutureExt, future::BoxFuture};
use usb_if::{err::USBError, host::hub::Speed};

use super::reg::{MemMapper, PortStatusRegisters, XhciRegisters};
use crate::backend::kmod::hub::{HubInfo, HubOp, PortChangeInfo, PortEvent};

#[derive(Clone, Copy, PartialEq, Eq)]
enum PortPhase {
    Empty,
    Resetting,
    Reported,
}

/// The IRQ endpoint reports port events. Only the deferred hub scan owns
/// the per-port state and acknowledges the matching PORTSC snapshot.
pub struct XhciRootHub {
    portsc: PortStatusRegisters<MemMapper>,
    ports: Vec<PortPhase>,
}

impl HubOp for XhciRootHub {
    fn changed_ports(&mut self) -> BoxFuture<'_, Result<Vec<PortEvent>, USBError>> {
        async { Ok(self.scan_ports()) }.boxed()
    }

    fn init(&mut self, mut info: HubInfo) -> BoxFuture<'_, Result<HubInfo, USBError>> {
        async move {
            info.speed = Speed::SuperSpeedPlus;
            for index in 0..self.portsc.len() {
                let mut port = self.portsc.read_volatile_at(index);
                if !port.port_power() && !port.port_reset() && !port.warm_port_reset() {
                    port.set_0_port_enabled_disabled()
                        .clear_port_link_state_write_strobe()
                        .set_port_power();
                    self.portsc.write_volatile_at(index, port);
                }
            }
            for (index, phase) in self.ports.iter_mut().enumerate() {
                let mut port = self.portsc.read_volatile_at(index);
                if port.current_connect_status() && !port.port_reset() && !port.warm_port_reset() {
                    port.set_0_port_enabled_disabled()
                        .clear_port_link_state_write_strobe()
                        .set_port_reset();
                    self.portsc.write_volatile_at(index, port);
                    *phase = PortPhase::Resetting;
                }
            }
            Ok(info)
        }
        .boxed()
    }

    fn slot_id(&self) -> u8 {
        0
    }
}

impl XhciRootHub {
    pub fn new(reg: XhciRegisters) -> Result<Self, USBError> {
        let portsc = reg.port_status_registers();
        let ports = vec![PortPhase::Empty; portsc.len()];
        Ok(Self { portsc, ports })
    }

    fn scan_ports(&mut self) -> Vec<PortEvent> {
        let mut events = Vec::new();
        for (index, phase) in self.ports.iter_mut().enumerate() {
            let port_id = (index + 1) as u8;
            let mut port = self.portsc.read_volatile_at(index);
            // PR/WPR are write-one-to-start. Wait for reset completion before
            // writing the snapshot back, even if another port triggered us.
            if port.port_reset() || port.warm_port_reset() {
                continue;
            }
            let attached = port.current_connect_status();
            let enabled = port.port_enabled_disabled();
            let changed = port.connect_status_change();
            // A disconnect and reconnect can coalesce into one event with
            // CCS already high. Retire the old slot before reporting its replacement.
            if *phase == PortPhase::Reported && (!attached || changed || !enabled) {
                events.push(PortEvent::Disconnected { port_id });
                *phase = PortPhase::Empty;
            }
            let needs_reset = attached && !enabled && (*phase == PortPhase::Empty || changed);
            if !attached {
                *phase = PortPhase::Empty;
            } else if needs_reset {
                // USB 2 ports start disabled on attachment. PRC will trigger
                // another scan once the speed and enable bits are valid.
                port.set_port_reset();
                *phase = PortPhase::Resetting;
            } else if enabled && *phase != PortPhase::Reported {
                events.push(PortEvent::Connected(PortChangeInfo {
                    root_port_id: port_id,
                    port_id,
                    port_speed: Speed::from_xhci_portsc(port.port_speed()),
                }));
                *phase = PortPhase::Reported;
            }

            if needs_reset
                || changed
                || port.port_enabled_disabled_change()
                || port.warm_port_reset_change()
                || port.over_current_change()
                || port.port_reset_change()
                || port.port_link_state_change()
                || port.port_config_error_change()
            {
                // Acknowledge only the observed RW1C change bits [23:17].
                // PED is also RW1C (writing one disables the port). Never
                // strobe the link state or re-read and consume a later event.
                port.set_0_port_enabled_disabled()
                    .clear_port_link_state_write_strobe();
                self.portsc.write_volatile_at(index, port);
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_requires_reset_and_clears_changes_without_disabling_the_port() {
        const POWER: u32 = 1 << 9;
        const CONNECT: u32 = 1;
        const ENABLE: u32 = 1 << 1;
        const RESET: u32 = 1 << 4;
        const CSC: u32 = 1 << 17;
        const PRC: u32 = 1 << 21;
        const HIGH_SPEED: u32 = 3 << 10;
        let port = core::cell::Cell::new(POWER);
        // SAFETY: One aligned dword lives until the hub is dropped. The model
        // updates it only between complete synchronous hub scans.
        let portsc = unsafe { PortStatusRegisters::new(port.as_ptr() as usize, 1, MemMapper) };
        let mut hub = XhciRootHub {
            portsc,
            ports: alloc::vec![PortPhase::Empty],
        };
        let mut scan = || hub.changed_ports().now_or_never().unwrap().unwrap();
        assert!(scan().is_empty());
        for _ in 0..2 {
            port.set(POWER | CONNECT | CSC);
            assert!(scan().is_empty());
            assert_eq!(port.get() & (RESET | CSC | ENABLE), RESET | CSC);
            port.set(POWER | CONNECT | ENABLE | HIGH_SPEED | PRC);
            assert!(
                matches!(scan().as_slice(), [PortEvent::Connected(info)] if info.port_id == 1 && info.port_speed == Speed::High)
            );
            assert_eq!(port.get() & (ENABLE | RESET | PRC), PRC);
            port.set(POWER | CONNECT | ENABLE | HIGH_SPEED);
            assert!(scan().is_empty());
            port.set(POWER | CSC);
            assert!(matches!(
                scan().as_slice(),
                [PortEvent::Disconnected { port_id: 1 }]
            ));
            port.set(POWER);
            assert!(scan().is_empty());
        }
    }
}
