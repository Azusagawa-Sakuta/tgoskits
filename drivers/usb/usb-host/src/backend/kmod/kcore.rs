use alloc::{boxed::Box, collections::btree_map::BTreeMap, vec, vec::Vec};

use futures::{
    FutureExt,
    future::{BoxFuture, LocalBoxFuture},
};
use usb_if::{
    descriptor::{ConfigurationDescriptor, DeviceDescriptor},
    err::USBError,
};

use super::osal::Kernel;
use crate::{
    DeviceAddressInfo,
    backend::{
        BackendOp, DisconnectHandler,
        kmod::hub::{Hub, HubDevice, HubId, HubInfo, HubOp, PortChangeInfo, PortEvent, ScanMode},
        ty::{DeviceInfoOp, DeviceOp, EventHandlerOp, ProbeChangesOp, ProbedDeviceInfoOp},
    },
};

pub trait CoreOp: Send + 'static {
    /// Prepares and starts the controller while keeping its IRQ source masked.
    fn prepare_controller<'a>(&'a mut self) -> BoxFuture<'a, Result<(), USBError>>;

    fn root_hub(&mut self) -> Box<dyn HubOp>;

    fn new_addressed_device<'a>(
        &'a mut self,
        addr: DeviceAddressInfo,
    ) -> BoxFuture<'a, Result<Box<dyn DeviceOp>, USBError>>;

    fn create_event_handler(&mut self) -> Box<dyn EventHandlerOp>;

    fn enable_irq(&mut self) -> Result<(), USBError>;

    fn disable_irq(&mut self) -> Result<(), USBError>;

    fn dwc2_transfer_stats(&self) -> Option<crate::Dwc2TransferStats> {
        None
    }

    fn reset_dwc2_transfer_stats(&self) {}

    fn kernel(&self) -> &Kernel;
}

pub struct Core {
    pub(crate) backend: Box<dyn CoreOp>,
    hubs: BTreeMap<HubId, Hub>,
    root_hub: Option<HubId>,
    pending_root_hub: Option<Box<dyn HubOp>>,
    topology: BTreeMap<(HubId, u8), TopologyDevice>,
    inited_devices: BTreeMap<usize, Box<dyn DeviceOp>>,
    // A later port can fail after an earlier event has already changed the
    // topology. Retain both the notification and any unquiesced ownership.
    changes: ProbeChangesOp,
    retiring: Vec<Retiring>,
    quarantined: Option<Retiring>,
    next_hub_id: usize,
    next_device_id: usize,
}

enum Retiring {
    Hub(Box<dyn HubOp>),
    Device(Box<dyn DeviceOp>),
}

#[derive(Clone, Copy)]
struct TopologyDevice {
    device_id: usize,
    child_hub: Option<HubId>,
}

impl Core {
    pub(crate) fn new(backend: impl CoreOp) -> Self {
        Self {
            root_hub: None,
            pending_root_hub: None,
            backend: Box::new(backend),
            hubs: BTreeMap::new(),
            topology: BTreeMap::new(),
            inited_devices: BTreeMap::new(),
            changes: ProbeChangesOp::default(),
            retiring: Vec::new(),
            quarantined: None,
            next_hub_id: 1,
            next_device_id: 1,
        }
    }

    fn hub_infos(&self) -> BTreeMap<HubId, HubInfo> {
        self.hubs
            .iter()
            .map(|(id, hub)| (*id, hub.info.clone()))
            .collect()
    }

    fn allocate_hub_id(&mut self) -> HubId {
        let id = HubId::new(self.next_hub_id);
        self.next_hub_id += 1;
        id
    }

    fn allocate_device_id(&mut self) -> usize {
        let id = self.next_device_id;
        self.next_device_id += 1;
        id
    }

    async fn probe_pass(
        &mut self,
        on_disconnect: &mut DisconnectHandler<'_>,
    ) -> Result<bool, USBError> {
        let mut rescan = false;
        let mut first_error = None;
        let hub_ids = self.hubs.keys().copied().collect::<Vec<_>>();

        for id in hub_ids {
            // A parent disconnect can have removed this entire subtree.
            let Some(hub) = self.hubs.get_mut(&id) else {
                continue;
            };
            let events = match hub.backend.changed_ports(ScanMode::Probe).await {
                Ok(events) => events,
                Err(err) => {
                    warn!("USB port scan failed on {id:?}: {err:?}");
                    first_error.get_or_insert(err);
                    continue;
                }
            };
            let external = self.root_hub != Some(id);
            let mut removed = false;
            let first = self.changes.disconnected.len();
            // Do not lose a sibling's acknowledged event if the first
            // teardown fails. A root hub may also return new connections.
            for event in &events {
                if let PortEvent::Disconnected { port_id } = event {
                    self.detach_port(id, *port_id);
                    removed = true;
                }
            }
            if removed {
                if self.changes.disconnected.len() > first {
                    on_disconnect(&self.changes.disconnected[first..]);
                }
                self.finish_removals().await?;
                if external {
                    return Ok(false);
                }
            }
            for event in events {
                if let PortEvent::Connected(info) = event {
                    let port = info.port_id;
                    let (device, added_hub) = self.connect_port(id, info).await?;
                    self.changes.connected.push(device);
                    self.hubs
                        .get_mut(&id)
                        .ok_or(USBError::NotFound)?
                        .backend
                        .port_addressed(port);
                    // An external hub yields only one new device per pass
                    // to keep default address zero exclusive until now.
                    rescan |= added_hub || external;
                }
            }
        }

        if self.changes.connected.is_empty()
            && self.changes.disconnected.is_empty()
            && let Some(err) = first_error
        {
            return Err(err);
        }
        Ok(rescan)
    }

    async fn connect_port(
        &mut self,
        parent_hub: HubId,
        address: PortChangeInfo,
    ) -> Result<(ProbedDeviceInfoOp, bool), USBError> {
        if self.topology.contains_key(&(parent_hub, address.port_id)) {
            return Err(USBError::InterfaceBroken);
        }
        let parent_slot_id = self
            .hubs
            .get(&parent_hub)
            .ok_or(USBError::NotFound)?
            .backend
            .slot_id();
        let device = self
            .backend
            .new_addressed_device(DeviceAddressInfo {
                root_port_id: address.root_port_id,
                port_speed: address.port_speed,
                parent_hub: Some(parent_hub),
                port_id: address.port_id,
                infos: self.hub_infos(),
            })
            .await?;
        let device_id = self.allocate_device_id();
        let desc = device.descriptor().clone();
        let configs = device.configuration_descriptors().to_vec();

        if let Some(settings) =
            HubDevice::is_hub(device.descriptor(), device.configuration_descriptors())
        {
            let hub_device = HubDevice::new(
                device.into(),
                settings,
                address.root_port_id,
                parent_slot_id,
                self.backend.kernel(),
            )
            .await?;
            let mut hub = Hub::new(
                Box::new(hub_device),
                &self.hub_infos(),
                address.port_id,
                Some(parent_hub),
            );
            hub.info = match hub.backend.init(hub.info.clone()).await {
                Ok(info) => info,
                Err(err) => {
                    self.retiring.push(Retiring::Hub(hub.backend));
                    self.finish_removals().await?;
                    return Err(err);
                }
            };
            let hub_id = self.allocate_hub_id();
            self.hubs.insert(hub_id, hub);
            self.topology.insert(
                (parent_hub, address.port_id),
                TopologyDevice {
                    device_id,
                    child_hub: Some(hub_id),
                },
            );
            info!(
                "Added USB hub {hub_id:?} on {parent_hub:?}:{}",
                address.port_id
            );
            Ok((
                ProbedDeviceInfoOp::Hub(Box::new(DeviceInfo::new(device_id, desc, &configs))),
                true,
            ))
        } else {
            self.inited_devices.insert(device_id, device);
            self.topology.insert(
                (parent_hub, address.port_id),
                TopologyDevice {
                    device_id,
                    child_hub: None,
                },
            );
            Ok((
                ProbedDeviceInfoOp::Device(Box::new(DeviceInfo::new(device_id, desc, &configs))),
                false,
            ))
        }
    }

    fn detach_port(&mut self, parent_hub: HubId, port_id: u8) {
        let Some(root) = self.topology.remove(&(parent_hub, port_id)) else {
            return;
        };
        let mut devices = vec![root];
        let mut hub_queue = root.child_hub.into_iter().collect::<Vec<_>>();
        while let Some(hub_id) = hub_queue.pop() {
            let ports = self
                .topology
                .keys()
                .filter_map(|(owner, port)| (*owner == hub_id).then_some(*port))
                .collect::<Vec<_>>();
            for port in ports {
                if let Some(device) = self.topology.remove(&(hub_id, port)) {
                    hub_queue.extend(device.child_hub);
                    devices.push(device);
                }
            }
        }

        // Parents precede children here. Drain the stack from the leaves.
        for device in devices {
            if let Some(hub_id) = device.child_hub {
                if let Some(hub) = self.hubs.remove(&hub_id) {
                    self.retiring.push(Retiring::Hub(hub.backend));
                }
            } else if let Some(unopened) = self.inited_devices.remove(&device.device_id) {
                self.retiring.push(Retiring::Device(unopened));
            }
            // A device added and removed during one scan was never published.
            let id = device.device_id;
            let before = self.changes.connected.len();
            self.changes.connected.retain(|device| match device {
                ProbedDeviceInfoOp::Device(d) | ProbedDeviceInfoOp::Hub(d) => d.id() != id,
            });
            if self.changes.connected.len() == before {
                self.changes.disconnected.push(id);
            }
        }
    }

    async fn finish_removals(&mut self) -> Result<(), USBError> {
        if self.quarantined.is_some() {
            return Err(USBError::InterfaceBroken);
        }
        while let Some(retiring) = self.retiring.last_mut() {
            let result = match retiring {
                Retiring::Hub(hub) => hub.disconnect().await,
                Retiring::Device(device) => device.disconnect().await,
            };
            if matches!(result, Err(USBError::InterfaceBroken)) {
                // Disable Slot may already have succeeded. Keep the owner alive
                // but never submit another teardown against this slot.
                self.quarantined = self.retiring.pop();
            }
            result?;
            self.retiring.pop();
        }
        Ok(())
    }

    /// Keep address zero idle while a slot is unsafe to reuse. Detach
    /// unrelated devices logically even if another hub stops responding.
    async fn poll_removals(
        &mut self,
        on_disconnect: &mut DisconnectHandler<'_>,
    ) -> Result<(), USBError> {
        let first = self.changes.disconnected.len();
        let mut first_error = None;
        for id in self.hubs.keys().copied().collect::<Vec<_>>() {
            let Some(hub) = self.hubs.get_mut(&id) else {
                continue;
            };
            let events = match hub.backend.changed_ports(ScanMode::RemovalsOnly).await {
                Ok(events) => events,
                Err(err) => {
                    warn!("USB removal scan failed on {id:?}: {err:?}");
                    first_error.get_or_insert(err);
                    continue;
                }
            };
            for event in events {
                if let PortEvent::Disconnected { port_id } = event {
                    self.detach_port(id, port_id);
                }
            }
        }
        if self.changes.disconnected.len() > first {
            on_disconnect(&self.changes.disconnected[first..]);
        }
        first_error.map_or(Ok(()), Err)
    }

    async fn scan_devices(
        &mut self,
        on_disconnect: &mut DisconnectHandler<'_>,
    ) -> Result<(), USBError> {
        if let Err(err) = self.finish_removals().await {
            let scan = self.poll_removals(on_disconnect).await;
            // The quarantine was reported on the first pass. Later polls
            // only report new removals or a fresh scan error.
            return if self.quarantined.is_some() {
                scan
            } else {
                Err(err)
            };
        }
        if !self.changes.disconnected.is_empty() {
            return Ok(());
        }
        let retry = !self.changes.connected.is_empty();
        loop {
            match self.probe_pass(on_disconnect).await {
                Ok(true) => continue,
                Ok(false) => return Ok(()),
                Err(err)
                    if retry
                        && !self.changes.connected.is_empty()
                        && self.retiring.is_empty()
                        && self.quarantined.is_none() =>
                {
                    // Give a transient fault one retry. On another failure, check
                    // every hub for unplugs without resetting another port at
                    // address zero. The failed port remains pending for later.
                    self.poll_removals(on_disconnect).await?;
                    self.finish_removals().await?;
                    if self.changes.connected.is_empty() && self.changes.disconnected.is_empty() {
                        return Err(err);
                    }
                    warn!("USB scan incomplete, publishing pending changes: {err:?}");
                    return Ok(());
                }
                Err(err) => return Err(err),
            }
        }
    }

    async fn probe_devices(
        &mut self,
        on_disconnect: &mut DisconnectHandler<'_>,
    ) -> Result<ProbeChangesOp, USBError> {
        match self.scan_devices(on_disconnect).await {
            Ok(()) if self.quarantined.is_some() => Ok(ProbeChangesOp {
                connected: Vec::new(),
                disconnected: core::mem::take(&mut self.changes.disconnected),
            }),
            Ok(()) => Ok(core::mem::take(&mut self.changes)),
            Err(err) if !self.changes.disconnected.is_empty() => {
                // A failed teardown retains its resources and may permanently
                // block addressing. USBFS must still invalidate the old handles.
                warn!("USB cleanup pending after logical disconnect: {err:?}");
                Ok(ProbeChangesOp {
                    connected: Vec::new(),
                    disconnected: core::mem::take(&mut self.changes.disconnected),
                })
            }
            Err(err) => Err(err),
        }
    }
}

impl BackendOp for Core {
    fn init<'a>(&'a mut self) -> BoxFuture<'a, Result<(), USBError>> {
        async {
            self.backend.prepare_controller().await?;
            if let Err(error) = self.backend.enable_irq() {
                let _rollback_result = self.backend.disable_irq();
                return Err(error);
            }

            let root_hub_backend = self
                .pending_root_hub
                .take()
                .unwrap_or_else(|| self.backend.root_hub());
            let mut root_hub = Hub::new(root_hub_backend, &self.hub_infos(), 0, None);
            let info = match root_hub.backend.init(root_hub.info.clone()).await {
                Ok(info) => info,
                Err(error) => {
                    self.pending_root_hub = Some(root_hub.backend);
                    let _rollback_result = self.backend.disable_irq();
                    return Err(error);
                }
            };
            root_hub.info = info;

            let id = self.allocate_hub_id();
            self.hubs.insert(id, root_hub);
            self.root_hub = Some(id);
            Ok(())
        }
        .boxed()
    }

    fn device_list<'a>(&'a mut self) -> BoxFuture<'a, Result<ProbeChangesOp, USBError>> {
        async { self.probe_devices(&mut |_| {}).await }.boxed()
    }

    fn device_list_with_disconnect<'a>(
        &'a mut self,
        on_disconnect: &'a mut DisconnectHandler<'_>,
    ) -> BoxFuture<'a, Result<ProbeChangesOp, USBError>> {
        self.probe_devices(on_disconnect).boxed()
    }

    fn open_device<'a>(
        &'a mut self,
        dev: &'a dyn crate::backend::ty::DeviceInfoOp,
    ) -> LocalBoxFuture<'a, Result<Box<dyn DeviceOp>, USBError>> {
        async {
            self.inited_devices
                .remove(&dev.id())
                .ok_or(USBError::NotFound)
        }
        .boxed()
    }

    fn create_event_handler(&mut self) -> Box<dyn EventHandlerOp> {
        self.backend.create_event_handler()
    }

    fn enable_irq(&mut self) -> Result<(), USBError> {
        self.backend.enable_irq()
    }

    fn disable_irq(&mut self) -> Result<(), USBError> {
        self.backend.disable_irq()
    }

    fn dwc2_transfer_stats(&self) -> Option<crate::Dwc2TransferStats> {
        self.backend.dwc2_transfer_stats()
    }

    fn reset_dwc2_transfer_stats(&self) {
        self.backend.reset_dwc2_transfer_stats();
    }
}

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    id: usize,
    desc: DeviceDescriptor,
    config_desc: Vec<ConfigurationDescriptor>,
}

impl DeviceInfo {
    pub fn new(id: usize, desc: DeviceDescriptor, config_desc: &[ConfigurationDescriptor]) -> Self {
        Self {
            id,
            desc,
            config_desc: config_desc.to_vec(),
        }
    }
}

impl DeviceInfoOp for DeviceInfo {
    fn id(&self) -> usize {
        self.id
    }

    fn backend_name(&self) -> &str {
        "kernel"
    }

    fn descriptor(&self) -> &DeviceDescriptor {
        &self.desc
    }

    fn configuration_descriptors(&self) -> &[ConfigurationDescriptor] {
        &self.config_desc
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use alloc::{sync::Arc, vec, vec::Vec};
    use core::{
        future::Future,
        pin::Pin,
        ptr,
        task::{Context, Poll, RawWaker, RawWakerVTable, Waker},
    };
    use std::sync::Mutex;

    use futures::FutureExt;

    use super::*;
    use crate::backend::ty::{Event, EventHandlerOp};

    enum AddressTimeout {
        None,
        Once(u8),
        Always(u8),
    }

    struct TestCore {
        calls: Arc<Mutex<Vec<&'static str>>>,
        fail_root_hub: bool,
        timeout: AddressTimeout,
        addressed_device: Option<Box<dyn DeviceOp>>,
        external: bool,
    }

    impl CoreOp for TestCore {
        fn prepare_controller<'a>(&'a mut self) -> BoxFuture<'a, Result<(), USBError>> {
            self.calls.lock().unwrap().push("prepare");
            async { Ok(()) }.boxed()
        }

        fn root_hub(&mut self) -> Box<dyn HubOp> {
            Box::new(TestRootHub {
                calls: self.calls.clone(),
                fail_init: self.fail_root_hub,
                fail_disconnect: false,
                batch: false,
                events: vec![],
            })
        }

        fn new_addressed_device<'a>(
            &'a mut self,
            addr: DeviceAddressInfo,
        ) -> BoxFuture<'a, Result<Box<dyn DeviceOp>, USBError>> {
            if !self.external {
                self.calls.lock().unwrap().push("enumerate");
                return async { self.addressed_device.take().ok_or(USBError::NotSupported) }
                    .boxed();
            }
            self.calls.lock().unwrap().push(match addr.port_id {
                1 => "address-1",
                4 => "address-4",
                _ => panic!("unexpected child port"),
            });
            match self.timeout {
                AddressTimeout::Once(port) if port == addr.port_id => {
                    self.timeout = AddressTimeout::None;
                    return async { Err(USBError::Timeout) }.boxed();
                }
                AddressTimeout::Always(port) if port == addr.port_id => {
                    return async { Err(USBError::Timeout) }.boxed();
                }
                _ => {}
            }
            let device: Box<dyn DeviceOp> = Box::new(crate::device::tests::TestDevice::new(None));
            async { Ok(device) }.boxed()
        }

        fn create_event_handler(&mut self) -> Box<dyn EventHandlerOp> {
            Box::new(TestEventHandler)
        }

        fn enable_irq(&mut self) -> Result<(), USBError> {
            self.calls.lock().unwrap().push("enable");
            Ok(())
        }

        fn disable_irq(&mut self) -> Result<(), USBError> {
            self.calls.lock().unwrap().push("disable");
            Ok(())
        }

        fn kernel(&self) -> &Kernel {
            unreachable!("the lifecycle test does not probe devices")
        }
    }

    struct TestRootHub {
        calls: Arc<Mutex<Vec<&'static str>>>,
        fail_init: bool,
        fail_disconnect: bool,
        batch: bool,
        events: Vec<PortEvent>,
    }

    struct FailingScanHub;

    impl HubOp for FailingScanHub {
        fn init(&mut self, info: HubInfo) -> BoxFuture<'_, Result<HubInfo, USBError>> {
            async { Ok(info) }.boxed()
        }

        fn changed_ports(
            &mut self,
            _mode: ScanMode,
        ) -> BoxFuture<'_, Result<Vec<PortEvent>, USBError>> {
            async { Err(USBError::InterfaceBroken) }.boxed()
        }

        fn slot_id(&self) -> u8 {
            1
        }
    }

    impl HubOp for TestRootHub {
        fn init<'a>(&'a mut self, info: HubInfo) -> BoxFuture<'a, Result<HubInfo, USBError>> {
            self.calls.lock().unwrap().push("root-hub-init");
            async move {
                if self.fail_init {
                    Err(USBError::NotInitialized)
                } else {
                    Ok(info)
                }
            }
            .boxed()
        }

        fn changed_ports(
            &mut self,
            mode: ScanMode,
        ) -> BoxFuture<'_, Result<Vec<PortEvent>, USBError>> {
            if self.batch {
                return async { Ok(core::mem::take(&mut self.events)) }.boxed();
            }
            let mut events = Vec::new();
            if mode == ScanMode::RemovalsOnly {
                self.calls.lock().unwrap().push("removals-only");
                if matches!(self.events.last(), Some(PortEvent::Connected(_))) {
                    return async move { Ok(events) }.boxed();
                }
            }
            if let Some(event) = self.events.pop() {
                if let PortEvent::Connected(port) = &event {
                    self.calls.lock().unwrap().push(match port.port_id {
                        1 => "reset-1",
                        4 => "reset-4",
                        _ => panic!("unexpected reset"),
                    });
                }
                events.push(event);
            }
            async move { Ok(events) }.boxed()
        }

        fn port_addressed(&mut self, _port_id: u8) {
            self.calls.lock().unwrap().push("commit");
        }

        fn disconnect(&mut self) -> BoxFuture<'_, Result<(), USBError>> {
            self.calls.lock().unwrap().push("disconnect");
            let failed = self.fail_disconnect;
            async move {
                if failed {
                    Err(USBError::InterfaceBroken)
                } else {
                    Ok(())
                }
            }
            .boxed()
        }

        fn slot_id(&self) -> u8 {
            0
        }
    }

    struct TestEventHandler;

    impl EventHandlerOp for TestEventHandler {
        fn acknowledge_irq(&self) -> bool {
            false
        }

        fn drain_event(&self) -> Event {
            Event::Nothing
        }

        fn rearm_irq(&self) {}
    }

    fn block_on_ready<F: Future>(mut future: F) -> F::Output {
        let waker = noop_waker();
        let mut context = Context::from_waker(&waker);
        match unsafe { Pin::new_unchecked(&mut future) }.poll(&mut context) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("test future unexpectedly pending"),
        }
    }

    fn noop_waker() -> Waker {
        unsafe fn clone(_: *const ()) -> RawWaker {
            RawWaker::new(ptr::null(), &VTABLE)
        }
        unsafe fn wake(_: *const ()) {}
        unsafe fn wake_by_ref(_: *const ()) {}
        unsafe fn drop(_: *const ()) {}

        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, wake, wake_by_ref, drop);

        unsafe { Waker::from_raw(RawWaker::new(ptr::null(), &VTABLE)) }
    }

    #[test]
    fn core_arms_irq_before_root_hub_commands() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
            timeout: AddressTimeout::None,
            addressed_device: None,
            external: false,
        });

        block_on_ready(core.init()).unwrap();

        assert_eq!(
            *calls.lock().unwrap(),
            vec!["prepare", "enable", "root-hub-init"]
        );
    }

    #[test]
    fn external_hub_addresses_one_child_before_the_next_reset() {
        use usb_if::host::hub::Speed;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
            timeout: AddressTimeout::Once(4),
            addressed_device: None,
            external: true,
        });
        block_on_ready(core.init()).unwrap();
        let port = |port_id, port_speed| {
            PortEvent::Connected(PortChangeInfo {
                root_port_id: 1,
                port_id,
                port_speed,
            })
        };
        let hub = Hub::new(
            Box::new(TestRootHub {
                calls: calls.clone(),
                fail_init: false,
                fail_disconnect: false,
                batch: false,
                events: vec![
                    port(4, Speed::High),
                    port(4, Speed::High),
                    port(1, Speed::Full),
                ],
            }),
            &core.hub_infos(),
            1,
            core.root_hub,
        );
        let id = core.allocate_hub_id();
        core.hubs.insert(id, hub);
        let root = core.root_hub.unwrap();
        let hub_device = core.allocate_device_id();
        core.topology.insert(
            (root, 1),
            TopologyDevice {
                device_id: hub_device,
                child_hub: Some(id),
            },
        );
        calls.lock().unwrap().clear();
        // The second child's failure must not lose the first notification.
        assert!(matches!(
            block_on_ready(core.device_list()),
            Err(USBError::Timeout)
        ));
        let events = block_on_ready(core.device_list()).unwrap();
        assert_eq!(events.connected.len(), 2);
        assert!(events.disconnected.is_empty());
        assert!(
            block_on_ready(core.device_list())
                .unwrap()
                .connected
                .is_empty()
        );
        assert_eq!(
            *calls.lock().unwrap(),
            vec![
                "reset-1",
                "address-1",
                "commit",
                "reset-4",
                "address-4",
                "reset-4",
                "address-4",
                "commit"
            ]
        );

        // The hub ID still appears in this scan's snapshot after root removal.
        let mut expected = vec![hub_device];
        for child in events.connected {
            let ProbedDeviceInfoOp::Device(info) = child else {
                panic!("unexpected hub")
            };
            expected.push(info.id());
        }
        core.hubs.get_mut(&root).unwrap().backend = Box::new(TestRootHub {
            calls,
            fail_init: false,
            fail_disconnect: false,
            batch: false,
            events: vec![PortEvent::Disconnected { port_id: 1 }],
        });
        let removed = block_on_ready(core.device_list()).unwrap();
        assert_eq!(removed.disconnected, expected);
        assert!(core.inited_devices.is_empty() && core.topology.is_empty());
        assert!(
            block_on_ready(core.device_list())
                .unwrap()
                .disconnected
                .is_empty()
        );
    }

    #[test]
    fn failed_removal_keeps_ownership_without_resubmitting_disconnect() {
        let mut core = Core::new(TestCore {
            calls: Arc::default(),
            fail_root_hub: false,
            timeout: AddressTimeout::None,
            addressed_device: None,
            external: false,
        });
        block_on_ready(core.init()).unwrap();
        let root = core.root_hub.unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let retained = Arc::downgrade(&calls);
        let child = core.allocate_hub_id();
        let device_id = core.allocate_device_id();
        let hub = Hub::new(
            Box::new(TestRootHub {
                calls,
                fail_init: false,
                fail_disconnect: true,
                batch: false,
                events: vec![],
            }),
            &core.hub_infos(),
            1,
            Some(root),
        );
        core.hubs.insert(child, hub);
        core.topology.insert(
            (root, 1),
            TopologyDevice {
                device_id,
                child_hub: Some(child),
            },
        );
        core.hubs.get_mut(&root).unwrap().backend = Box::new(TestRootHub {
            calls: Arc::default(),
            fail_init: false,
            fail_disconnect: false,
            batch: false,
            events: vec![PortEvent::Disconnected { port_id: 1 }],
        });

        let other = core.allocate_device_id();
        core.topology.insert(
            (root, 2),
            TopologyDevice {
                device_id: other,
                child_hub: None,
            },
        );
        let mut notices = Vec::new();
        let mut on_remove = |ids: &[usize]| notices.extend_from_slice(ids);
        let removed = block_on_ready(core.device_list_with_disconnect(&mut on_remove)).unwrap();
        assert_eq!(removed.disconnected, [device_id]);
        assert!(removed.connected.is_empty() && core.topology.contains_key(&(root, 2)));
        assert!(core.quarantined.is_some());
        let scans = Arc::new(Mutex::new(Vec::new()));
        core.hubs.get_mut(&root).unwrap().backend = Box::new(TestRootHub {
            calls: scans.clone(),
            fail_init: false,
            fail_disconnect: false,
            batch: false,
            events: vec![
                PortEvent::Connected(PortChangeInfo {
                    root_port_id: 1,
                    port_id: 1,
                    port_speed: usb_if::host::hub::Speed::Full,
                }),
                PortEvent::Disconnected { port_id: 2 },
            ],
        });
        let second = block_on_ready(core.device_list_with_disconnect(&mut on_remove));
        assert!(
            matches!(second, Ok(ref list) if list.disconnected == [other]),
            "unrelated unplug was not reported after quarantine"
        );
        for _ in 0..3 {
            let retry = block_on_ready(core.device_list_with_disconnect(&mut on_remove)).unwrap();
            assert!(retry.connected.is_empty() && retry.disconnected.is_empty());
            assert!(core.quarantined.is_some());
        }
        assert_eq!(notices, [device_id, other]);
        assert_eq!(*scans.lock().unwrap(), ["removals-only"; 4]);
        assert!(core.topology.is_empty());
        assert!(core.changes.disconnected.is_empty());
        assert_eq!(*retained.upgrade().unwrap().lock().unwrap(), ["disconnect"]);
        drop(core);
        assert!(retained.upgrade().is_none());
    }

    #[test]
    fn root_hub_failure_masks_controller_once() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: true,
            timeout: AddressTimeout::None,
            addressed_device: None,
            external: false,
        });

        assert!(block_on_ready(core.init()).is_err());

        assert_eq!(
            *calls.lock().unwrap(),
            vec!["prepare", "enable", "root-hub-init", "disable"]
        );
    }

    #[test]
    fn enumeration_failure_preserves_other_ports_disconnects() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
            external: false,
            timeout: AddressTimeout::None,
            addressed_device: None,
        });
        let connect = PortEvent::Connected(PortChangeInfo {
            port_id: 1,
            root_port_id: 1,
            port_speed: usb_if::host::hub::Speed::High,
        });
        core.pending_root_hub = Some(Box::new(TestRootHub {
            calls: calls.clone(),
            fail_init: false,
            fail_disconnect: false,
            batch: true,
            events: vec![connect.clone(), PortEvent::Disconnected { port_id: 2 }],
        }));
        block_on_ready(core.init()).unwrap();
        let root = core.root_hub.unwrap();
        core.topology.insert(
            (root, 2),
            TopologyDevice {
                device_id: 42,
                child_hub: None,
            },
        );
        // Opening a device transfers its ownership out of Core. Its owner is
        // responsible for releasing the old control endpoint on removal.
        let old_ep0 = Mutex::new(Some(42));
        let mut disconnect = |ids: &[usize]| {
            assert_eq!(ids, [42]);
            assert_eq!(old_ep0.lock().unwrap().take(), Some(42));
            calls.lock().unwrap().push("release-ep0");
        };
        let changes = block_on_ready(core.device_list_with_disconnect(&mut disconnect)).unwrap();
        assert_eq!(changes.disconnected, [42]);
        assert!(changes.connected.is_empty());
        assert!(!core.topology.contains_key(&(root, 2)));
        assert!(
            block_on_ready(core.device_list_with_disconnect(&mut disconnect))
                .unwrap()
                .disconnected
                .is_empty()
        );
        assert_eq!(*old_ep0.lock().unwrap(), None);
        assert!(
            calls
                .lock()
                .unwrap()
                .ends_with(&["release-ep0", "enumerate"])
        );

        core.hubs.get_mut(&root).unwrap().backend = Box::new(TestRootHub {
            calls: Arc::new(Mutex::new(Vec::new())),
            fail_init: false,
            fail_disconnect: false,
            batch: true,
            events: vec![connect],
        });
        assert!(matches!(
            block_on_ready(core.device_list()),
            Err(USBError::NotSupported)
        ));
    }

    #[test]
    fn review_second_pass_discards_pending_device() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
            external: false,
            timeout: AddressTimeout::None,
            addressed_device: None,
        });
        core.pending_root_hub = Some(Box::new(TestRootHub {
            calls: calls.clone(),
            fail_init: false,
            fail_disconnect: false,
            batch: true,
            events: vec![PortEvent::Disconnected { port_id: 2 }],
        }));
        block_on_ready(core.init()).unwrap();
        let root = core.root_hub.unwrap();
        core.topology.insert(
            (root, 2),
            TopologyDevice {
                device_id: 42,
                child_hub: None,
            },
        );
        let desc = DeviceDescriptor {
            usb_version: 0x0200,
            class: 0,
            subclass: 0,
            protocol: 0,
            max_packet_size_0: 64,
            vendor_id: 1,
            product_id: 1,
            device_version: 0x0100,
            manufacturer_string_index: None,
            product_string_index: None,
            serial_number_string_index: None,
            num_configurations: 0,
        };
        let pending = ProbedDeviceInfoOp::Device(Box::new(DeviceInfo::new(42, desc, &[])));
        core.changes = ProbeChangesOp {
            connected: vec![pending],
            disconnected: Vec::new(),
        };
        block_on_ready(core.probe_pass(&mut |_| {})).unwrap();
        assert!(!core.topology.contains_key(&(root, 2)));
        assert!(
            core.changes.connected.is_empty(),
            "device 42 still scheduled for publication after removal"
        );
        assert!(core.changes.disconnected.is_empty());
    }

    #[test]
    fn removal_cancels_pending_subtree_and_preserves_published_and_replacement_ids() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let replacement = crate::device::tests::TestDevice::new(None);
        let descriptor = replacement.descriptor().clone();
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
            external: false,
            timeout: AddressTimeout::None,
            addressed_device: Some(Box::new(replacement)),
        });
        let connect = PortEvent::Connected(PortChangeInfo {
            port_id: 2,
            root_port_id: 2,
            port_speed: usb_if::host::hub::Speed::High,
        });
        core.pending_root_hub = Some(Box::new(TestRootHub {
            calls: calls.clone(),
            fail_init: false,
            fail_disconnect: false,
            batch: true,
            events: vec![connect, PortEvent::Disconnected { port_id: 2 }],
        }));
        block_on_ready(core.init()).unwrap();
        let root = core.root_hub.unwrap();
        let child = core.allocate_hub_id();
        let hub = Hub::new(
            Box::new(TestRootHub {
                calls,
                fail_init: false,
                fail_disconnect: false,
                batch: true,
                events: Vec::new(),
            }),
            &core.hub_infos(),
            2,
            Some(root),
        );
        core.hubs.insert(child, hub);
        core.topology.insert(
            (root, 2),
            TopologyDevice {
                device_id: 40,
                child_hub: Some(child),
            },
        );
        for (port, device_id) in [(1, 41), (2, 42)] {
            core.topology.insert(
                (child, port),
                TopologyDevice {
                    device_id,
                    child_hub: None,
                },
            );
        }
        // 40 and 41 were discovered during this probe; 42 was visible earlier.
        core.next_device_id = 43;
        core.changes = ProbeChangesOp {
            connected: vec![
                ProbedDeviceInfoOp::Hub(Box::new(DeviceInfo::new(40, descriptor.clone(), &[]))),
                ProbedDeviceInfoOp::Device(Box::new(DeviceInfo::new(41, descriptor, &[]))),
            ],
            disconnected: Vec::new(),
        };
        let mut notifications = Vec::new();
        let mut disconnect = |ids: &[usize]| notifications.extend_from_slice(ids);
        block_on_ready(core.probe_pass(&mut disconnect)).unwrap();
        block_on_ready(core.probe_pass(&mut disconnect)).unwrap();
        assert_eq!(notifications, [42]);
        assert_eq!(core.changes.disconnected, [42]);
        assert!(!core.hubs.contains_key(&child));
        assert!(!core.topology.keys().any(|(owner, _)| *owner == child));
        assert_eq!(core.topology.get(&(root, 2)).unwrap().device_id, 43);
        assert!(matches!(
            core.changes.connected.as_slice(),
            [ProbedDeviceInfoOp::Device(info)] if info.id() == 43
        ));
    }

    #[test]
    fn review_disconnect_error_cannot_erase_sibling_unplug() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
            addressed_device: None,
            external: false,
            timeout: AddressTimeout::None,
        });
        core.pending_root_hub = Some(Box::new(TestRootHub {
            calls,
            fail_init: false,
            fail_disconnect: false,
            batch: true,
            events: vec![
                PortEvent::Disconnected { port_id: 1 },
                PortEvent::Disconnected { port_id: 2 },
            ],
        }));
        block_on_ready(core.init()).unwrap();
        let root = core.root_hub.unwrap();
        // Both were published. USBFS has opened 41, while 42 still belongs to Core.
        for (port, device_id) in [(1, 41), (2, 42)] {
            core.topology.insert(
                (root, port),
                TopologyDevice {
                    device_id,
                    child_hub: None,
                },
            );
        }
        let mut unopened = crate::device::tests::TestDevice::new(None);
        unopened.fail_disconnect = true;
        core.inited_devices.insert(42, Box::new(unopened));
        let mut notices = Vec::new();
        let mut on_remove = |ids: &[usize]| notices.extend_from_slice(ids);
        let first = block_on_ready(core.device_list_with_disconnect(&mut on_remove));
        let retry = block_on_ready(core.device_list_with_disconnect(&mut on_remove));
        assert!(!core.topology.contains_key(&(root, 1)));
        assert_eq!(
            notices.iter().filter(|id| **id == 41).count(),
            1,
            "port 1 was removed but its callback was lost across the retry: {notices:?}"
        );
        assert_eq!(notices, [41, 42]);
        assert_eq!(first.unwrap().disconnected, [41, 42]);
        assert!(retry.unwrap().disconnected.is_empty());
    }

    #[test]
    fn scan_error_preserves_committed_disconnect() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
            addressed_device: None,
            external: false,
            timeout: AddressTimeout::None,
        });
        core.pending_root_hub = Some(Box::new(TestRootHub {
            calls,
            fail_init: false,
            fail_disconnect: false,
            batch: true,
            events: vec![PortEvent::Disconnected { port_id: 1 }],
        }));
        block_on_ready(core.init()).unwrap();
        let root = core.root_hub.unwrap();
        core.topology.insert(
            (root, 1),
            TopologyDevice {
                device_id: 41,
                child_hub: None,
            },
        );
        let child = core.allocate_hub_id();
        let hub = Hub::new(Box::new(FailingScanHub), &core.hub_infos(), 2, Some(root));
        core.hubs.insert(child, hub);
        core.topology.insert(
            (root, 2),
            TopologyDevice {
                device_id: 42,
                child_hub: Some(child),
            },
        );
        let mut notices = Vec::new();
        let mut on_remove = |ids: &[usize]| notices.extend_from_slice(ids);
        let first = block_on_ready(core.device_list_with_disconnect(&mut on_remove));
        let retry = block_on_ready(core.device_list_with_disconnect(&mut on_remove));
        assert_eq!(notices, [41]);
        assert_eq!(first.unwrap().disconnected, [41]);
        assert!(matches!(retry, Err(USBError::InterfaceBroken)));
    }

    #[test]
    fn review_publish_addressed_child_despite_persistent_sibling_timeouts() {
        check_sibling_timeouts(false);
    }

    #[test]
    fn unplug_before_timeout_recovery_cancels_unpublished_child() {
        check_sibling_timeouts(true);
    }

    fn check_sibling_timeouts(unplug_before_publish: bool) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
            timeout: AddressTimeout::Always(1),
            addressed_device: None,
            external: true,
        });
        block_on_ready(core.init()).unwrap();
        let port = |port_id| {
            PortEvent::Connected(PortChangeInfo {
                root_port_id: 1,
                port_id,
                port_speed: usb_if::host::hub::Speed::Full,
            })
        };
        // TestRootHub pops the last event. First remove port 4, then try
        // 1 (fails), 4 (succeeds), then only 1 (still fails) on each pass.
        let mut events = vec![port(1); 20];
        if unplug_before_publish {
            // Unplug after the failing rescan and its retry, just before
            // the removals-only check that precedes publication.
            events.extend([PortEvent::Disconnected { port_id: 4 }, port(1), port(1)]);
        }
        events.push(port(4));
        events.push(port(1));
        events.push(PortEvent::Disconnected { port_id: 4 });
        let hub = Hub::new(
            Box::new(TestRootHub {
                calls: calls.clone(),
                fail_init: false,
                fail_disconnect: false,
                batch: false,
                events,
            }),
            &core.hub_infos(),
            1,
            core.root_hub,
        );
        let id = core.allocate_hub_id();
        core.hubs.insert(id, hub);
        let hub_device = core.allocate_device_id();
        core.topology.insert(
            (core.root_hub.unwrap(), 1),
            TopologyDevice {
                device_id: hub_device,
                child_hub: Some(id),
            },
        );
        let old = core.allocate_device_id();
        core.topology.insert(
            (id, 4),
            TopologyDevice {
                device_id: old,
                child_hub: None,
            },
        );
        let mut unplugs = Vec::new();
        let mut seen = Vec::new();
        let mut errors = 0;
        for round in 0..17 {
            let result = block_on_ready(
                core.device_list_with_disconnect(&mut |ids| unplugs.extend_from_slice(ids)),
            );
            match result {
                Ok(list) => {
                    for dev in list.connected {
                        let ProbedDeviceInfoOp::Device(info) = dev else {
                            panic!("unexpected hub")
                        };
                        assert!(round <= 3, "pending connection starved until round {round}");
                        seen.push(info.id());
                    }
                }
                Err(USBError::Timeout) => errors += 1,
                Err(other) => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(unplugs, [old]);
        let calls = calls.lock().unwrap();
        assert_eq!(calls.iter().filter(|&&s| s == "address-4").count(), 1);
        assert!(calls.ends_with(&["reset-1", "address-1"]));
        if unplug_before_publish {
            assert!(seen.is_empty() && !core.topology.contains_key(&(id, 4)));
            assert!(core.changes.connected.is_empty());
            return;
        }
        let new_id = core.topology[&(id, 4)].device_id;
        assert_ne!(new_id, old);
        assert_eq!(
            seen,
            [new_id],
            "timeouts={errors}, queued={}",
            core.changes.connected.len()
        );
        assert!(core.changes.connected.is_empty());
    }
}
