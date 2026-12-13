//! xHCI Root Hub 实现
//!
//! 实现 xHCI 控制器的 Root Hub 功能，遵循 xHCI 规范第 4.19 章。

use alloc::{vec, vec::Vec};
use core::time::Duration;

use ::xhci::registers::operational::PortStatusAndControlRegister;
use futures::{FutureExt, future::BoxFuture};
use usb_if::{err::USBError, host::hub::Speed};

use super::reg::{MemMapper, PortStatusRegisters};
use crate::{
    KernelOp,
    backend::kmod::hub::{HubInfo, HubOp, PortChangeInfo, PortEvent, PortState},
};

/// The IRQ handler reports `Event::PortChange`. Only the hub owns enumeration state.
pub struct XhciRootHub {
    portsc: PortStatusRegisters<MemMapper>,
    runtime: &'static dyn KernelOp,
    ports: Vec<PortState>,
}

impl HubOp for XhciRootHub {
    fn changed_ports(&mut self) -> BoxFuture<'_, Result<Vec<PortEvent>, USBError>> {
        async {
            let mut events = Vec::new();
            for index in 0..self.ports.len() {
                self.handle_port_change(index, &mut events);
            }
            Ok(events)
        }
        .boxed()
    }

    fn init(&mut self, info: HubInfo) -> BoxFuture<'_, Result<HubInfo, USBError>> {
        async {
            let mut info = info;
            info.speed = Speed::SuperSpeedPlus;
            debug!("Resetting all ports of xHCI Root Hub");

            for idx in 0..self.portsc.len() {
                self.portsc.update_volatile_at(idx, |portsc| {
                    if !portsc.port_power() {
                        trace!("Powering on port {}", idx + 1);
                        portsc.set_port_power();
                    }
                });
            }

            for idx in 0..self.portsc.len() {
                self.portsc.update_volatile_at(idx, |portsc| {
                    portsc.set_0_port_enabled_disabled();
                    portsc.set_port_reset();
                });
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
    pub(super) fn new(
        portsc: PortStatusRegisters<MemMapper>,
        runtime: &'static dyn KernelOp,
    ) -> Self {
        Self {
            ports: vec![PortState::Uninit; portsc.len()],
            portsc,
            runtime,
        }
    }

    fn handle_port_change(&mut self, index: usize, events: &mut Vec<PortEvent>) {
        // MaxPorts is an 8-bit field and xHCI numbers root ports from one.
        let port_id = (index + 1) as u8;
        let mut status = self.portsc.read_volatile_at(index);
        // CSC can cover an unplug and a reconnect between two scans.
        if self.ports[index] == PortState::Probed
            && (!status.current_connect_status() || status.connect_status_change())
        {
            self.ports[index] = PortState::Uninit;
            events.push(PortEvent::Disconnected { port_id });
        }
        if status.connect_status_change() && Self::needs_usb2_reset(status) {
            status = self.reset_usb2_port(index);
        }
        if status.port_reset() || status.warm_port_reset() {
            return;
        }
        self.ack_port_changes(index, status);
        if status.current_connect_status()
            && status.port_enabled_disabled()
            && self.ports[index] != PortState::Probed
        {
            self.ports[index] = PortState::Probed;
            events.push(PortEvent::Connected(PortChangeInfo {
                root_port_id: port_id,
                port_id,
                port_speed: Speed::from_xhci_portsc(status.port_speed()),
            }));
        }
    }

    fn ack_port_changes(&mut self, index: usize, mut status: PortStatusAndControlRegister) {
        if status.connect_status_change()
            || status.port_reset_change()
            || status.port_enabled_disabled_change()
            || status.warm_port_reset_change()
            || status.port_link_state_change()
            || status.over_current_change()
            || status.port_config_error_change()
        {
            // Only acknowledge RW1C bits from this snapshot. Writing PED=1 disables the port.
            status.set_0_port_enabled_disabled();
            status.clear_port_link_state_write_strobe();
            self.portsc.write_volatile_at(index, status);
        }
    }

    fn needs_usb2_reset(status: PortStatusAndControlRegister) -> bool {
        status.current_connect_status()
            && !status.port_enabled_disabled()
            && !status.port_reset()
            && !status.warm_port_reset()
            && matches!(status.port_speed(), 1..=3)
    }

    fn reset_usb2_port(&mut self, index: usize) -> PortStatusAndControlRegister {
        // Debounce the connection before issuing USB 2.0 reset. A second port event
        // may be coalesced with the first one, so check completion in this scan.
        self.runtime.delay(Duration::from_millis(100));
        let mut port = self.portsc.read_volatile_at(index);
        if !Self::needs_usb2_reset(port) {
            return port;
        }
        debug!(
            "xHCI port {} USB2 reset, speed={}",
            index + 1,
            port.port_speed()
        );
        port.set_0_port_enabled_disabled();
        port.clear_port_link_state_write_strobe();
        port.set_port_reset();
        self.portsc.write_volatile_at(index, port);
        for _ in 0..40 {
            self.runtime.delay(Duration::from_millis(5));
            port = self.portsc.read_volatile_at(index);
            if !port.current_connect_status() || !port.port_reset() {
                break;
            }
        }
        if port.port_reset() {
            warn!("xHCI port {} reset timed out", index + 1);
        } else if port.port_enabled_disabled() {
            self.runtime.delay(Duration::from_millis(10));
            port = self.portsc.read_volatile_at(index);
        }
        debug!(
            "xHCI port {} after reset: connected={} enabled={} speed={}",
            index + 1,
            port.current_connect_status(),
            port.port_enabled_disabled(),
            port.port_speed()
        );
        port
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CCS: u32 = 1;
    const PED: u32 = 1 << 1;
    const RESET: u32 = 1 << 4;
    const POWER: u32 = 1 << 9;
    const HIGH_SPEED: u32 = 3 << 10;
    const CSC: u32 = 1 << 17;
    const PRC: u32 = 1 << 21;

    struct NoDelay;

    impl KernelOp for NoDelay {
        fn delay(&self, _: Duration) {}
    }

    fn scan(hub: &mut XhciRootHub) -> Vec<PortEvent> {
        hub.changed_ports().now_or_never().unwrap().unwrap()
    }

    #[test]
    fn root_port_replaces_a_device_after_coalesced_changes() {
        let mut register = [0_u32; 4];
        let base = register.as_mut_ptr() as usize;
        // SAFETY: The aligned port block outlives the hub. Only change the
        // simulated hardware state between scans, outside volatile accesses.
        let portsc = unsafe { PortStatusRegisters::new(base, 1, MemMapper) };
        let mut hub = XhciRootHub::new(portsc, &NoDelay);
        let online = POWER | HIGH_SPEED | CCS | PED;
        register[0] = online | PRC;
        assert!(matches!(
            scan(&mut hub).as_slice(),
            [PortEvent::Connected(_)]
        ));
        assert_eq!(register[0], (online & !PED) | PRC);
        // RAM records the write, so supply the post-RW1C state for the next scan.
        register[0] = online;
        assert!(scan(&mut hub).is_empty());
        register[0] = online | CSC;
        assert!(matches!(
            scan(&mut hub).as_slice(),
            [
                PortEvent::Disconnected { port_id: 1 },
                PortEvent::Connected(PortChangeInfo { port_id: 1, .. })
            ]
        ));
        register[0] = POWER | CSC;
        assert!(matches!(
            scan(&mut hub).as_slice(),
            [PortEvent::Disconnected { port_id: 1 }]
        ));
        register[0] = POWER;
        assert!(scan(&mut hub).is_empty());
        assert_eq!(register[0], POWER);
    }

    #[test]
    fn reset_only_disabled_usb2_ports_and_wait_for_enable() {
        let mut register = [0_u32; 4];
        let base = register.as_mut_ptr() as usize;
        // SAFETY: One aligned block stays live and is accessed only between scans.
        let portsc = unsafe { PortStatusRegisters::new(base, 1, MemMapper) };
        let mut hub = XhciRootHub::new(portsc, &NoDelay);
        for speed in [0, 4, 5] {
            register[0] = POWER | CCS | CSC | (speed << 10);
            assert!(scan(&mut hub).is_empty());
            assert_eq!(register[0] & RESET, 0, "unexpected reset at speed {speed}");
        }
        register[0] = POWER | CCS | CSC | (1 << 10);
        // A stuck reset must return without reporting a connected device.
        assert!(scan(&mut hub).is_empty());
        assert_ne!(register[0] & RESET, 0);
        register[0] = POWER | CCS | HIGH_SPEED | PED | PRC;
        assert!(matches!(
            scan(&mut hub).as_slice(),
            [PortEvent::Connected(PortChangeInfo {
                port_id: 1,
                port_speed: Speed::High,
                ..
            })]
        ));
        assert_eq!(register[0], POWER | CCS | HIGH_SPEED | PRC);
    }
}
