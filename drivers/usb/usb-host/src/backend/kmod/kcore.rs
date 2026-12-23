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
        kmod::hub::{Hub, HubDevice, HubId, HubInfo, HubOp, PortChangeInfo, PortEvent},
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
    quarantined: Vec<RemovedDevice>,
    next_hub_id: usize,
    next_device_id: usize,
}

#[derive(Clone, Copy)]
struct TopologyDevice {
    device_id: usize,
    child_hub: Option<HubId>,
}

enum RemovedDevice {
    Hub(Box<dyn HubOp>),
    Device(Box<dyn DeviceOp>),
}

impl RemovedDevice {
    async fn disconnect(&mut self) -> Result<(), USBError> {
        match self {
            Self::Hub(hub) => hub.disconnect().await,
            Self::Device(device) => device.disconnect().await,
        }
    }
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
            quarantined: Vec::new(),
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

    async fn probe_hubs(
        &mut self,
        changes: &mut ProbeChangesOp,
        on_disconnect: &mut DisconnectHandler<'_>,
    ) -> Result<bool, USBError> {
        let mut pending = Vec::new();
        let mut removed_devices = Vec::new();
        let mut first_error = None;
        let first_removal = changes.disconnected.len();
        let hub_ids = self.hubs.keys().copied().collect::<Vec<_>>();

        for id in hub_ids {
            // Removing a parent port also removes all its downstream hubs.
            if !self.hubs.contains_key(&id) {
                continue;
            }
            let events = match self.hub_changed_ports(id).await {
                Ok(events) => events,
                Err(err) => {
                    warn!("USB port scan failed on {id:?}: {err:?}");
                    first_error.get_or_insert(err);
                    continue;
                }
            };
            for event in events {
                match event {
                    PortEvent::Connected(info) => pending.push((id, info)),
                    PortEvent::Disconnected { port_id } => {
                        self.detach_port(id, port_id, changes, &mut removed_devices);
                    }
                }
            }
        }

        if changes.disconnected.len() > first_removal {
            on_disconnect(&changes.disconnected[first_removal..]);
        }

        for mut device in removed_devices {
            if let Err(err) = device.disconnect().await {
                warn!("USB backend cleanup failed after logical disconnect: {err:?}");
                // Hardware may still own resources, or may have already freed its slot.
                self.quarantined.push(device);
                first_error.get_or_insert(err);
            }
        }

        let mut added_hub = false;
        for (id, info) in pending {
            let port = info.port_id;
            match self.connect_port(id, info).await {
                Ok((device, is_hub)) => {
                    changes.connected.push(device);
                    added_hub |= is_hub;
                }
                Err(err) => {
                    warn!("USB enumeration failed on {id:?} port {port}: {err:?}");
                    first_error.get_or_insert(err);
                }
            }
        }
        // ProbeChangesOp cannot carry an error together with already committed
        // changes. Never discard a removal that the next scan cannot reproduce.
        if changes.connected.is_empty()
            && changes.disconnected.is_empty()
            && let Some(err) = first_error
        {
            return Err(err);
        }
        Ok(added_hub)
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
            hub.info = hub.backend.init(hub.info.clone()).await?;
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

    fn detach_port(
        &mut self,
        parent_hub: HubId,
        port_id: u8,
        changes: &mut ProbeChangesOp,
        removed_devices: &mut Vec<RemovedDevice>,
    ) {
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

        for device in devices.into_iter().rev() {
            if let Some(hub_id) = device.child_hub {
                if let Some(hub) = self.hubs.remove(&hub_id) {
                    removed_devices.push(RemovedDevice::Hub(hub.backend));
                }
            } else if let Some(unopened) = self.inited_devices.remove(&device.device_id) {
                removed_devices.push(RemovedDevice::Device(unopened));
            }

            // A device removed before publication needs no disconnect notification.
            let before = changes.connected.len();
            changes.connected.retain(|pending| match pending {
                ProbedDeviceInfoOp::Device(info) | ProbedDeviceInfoOp::Hub(info) => {
                    info.id() != device.device_id
                }
            });
            if changes.connected.len() == before {
                changes.disconnected.push(device.device_id);
            }
        }
    }

    async fn hub_changed_ports(&mut self, hub_id: HubId) -> Result<Vec<PortEvent>, USBError> {
        let hub = self.hubs.get_mut(&hub_id).ok_or(USBError::NotFound)?;
        hub.backend.changed_ports().await
    }

    async fn probe_devices(
        &mut self,
        on_disconnect: &mut DisconnectHandler<'_>,
    ) -> Result<ProbeChangesOp, USBError> {
        let mut result = ProbeChangesOp {
            connected: Vec::new(),
            disconnected: Vec::new(),
        };

        while self.probe_hubs(&mut result, on_disconnect).await? {
            // Newly discovered hubs need their first scan.
        }
        Ok(result)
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

    struct TestCore {
        calls: Arc<Mutex<Vec<&'static str>>>,
        fail_root_hub: bool,
        addressed_device: Option<Box<dyn DeviceOp>>,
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
                events: Vec::new(),
            })
        }

        fn new_addressed_device<'a>(
            &'a mut self,
            _addr: DeviceAddressInfo,
        ) -> BoxFuture<'a, Result<Box<dyn DeviceOp>, USBError>> {
            self.calls.lock().unwrap().push("enumerate");
            async { self.addressed_device.take().ok_or(USBError::NotSupported) }.boxed()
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
        events: Vec<PortEvent>,
    }

    struct FailingScanHub;

    impl HubOp for FailingScanHub {
        fn init(&mut self, info: HubInfo) -> BoxFuture<'_, Result<HubInfo, USBError>> {
            async { Ok(info) }.boxed()
        }

        fn changed_ports(&mut self) -> BoxFuture<'_, Result<Vec<PortEvent>, USBError>> {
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

        fn changed_ports<'a>(&'a mut self) -> BoxFuture<'a, Result<Vec<PortEvent>, USBError>> {
            async { Ok(core::mem::take(&mut self.events)) }.boxed()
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
    fn enumeration_failure_preserves_other_ports_disconnects() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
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
            events: vec![connect],
        });
        assert!(matches!(
            block_on_ready(core.device_list()),
            Err(USBError::NotSupported)
        ));
    }

    #[test]
    fn core_arms_irq_before_root_hub_commands() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
            addressed_device: None,
        });

        block_on_ready(core.init()).unwrap();

        assert_eq!(
            *calls.lock().unwrap(),
            vec!["prepare", "enable", "root-hub-init"]
        );
    }

    #[test]
    fn root_hub_failure_masks_controller_once() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: true,
            addressed_device: None,
        });

        assert!(block_on_ready(core.init()).is_err());

        assert_eq!(
            *calls.lock().unwrap(),
            vec!["prepare", "enable", "root-hub-init", "disable"]
        );
    }

    #[test]
    fn review_second_pass_discards_pending_device() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
            addressed_device: None,
        });
        core.pending_root_hub = Some(Box::new(TestRootHub {
            calls: calls.clone(),
            fail_init: false,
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
        let mut changes = ProbeChangesOp {
            connected: vec![pending],
            disconnected: Vec::new(),
        };
        block_on_ready(core.probe_hubs(&mut changes, &mut |_| {})).unwrap();
        assert!(!core.topology.contains_key(&(root, 2)));
        assert!(
            changes.connected.is_empty(),
            "device 42 still scheduled for publication after removal"
        );
        assert!(changes.disconnected.is_empty());
    }

    #[test]
    fn removal_cancels_pending_subtree_and_preserves_published_and_replacement_ids() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let replacement = crate::device::tests::TestDevice::new(None);
        let descriptor = replacement.descriptor().clone();
        let mut core = Core::new(TestCore {
            calls: calls.clone(),
            fail_root_hub: false,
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
            events: vec![connect, PortEvent::Disconnected { port_id: 2 }],
        }));
        block_on_ready(core.init()).unwrap();
        let root = core.root_hub.unwrap();
        let child = core.allocate_hub_id();
        let hub = Hub::new(
            Box::new(TestRootHub {
                calls,
                fail_init: false,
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
        let mut changes = ProbeChangesOp {
            connected: vec![
                ProbedDeviceInfoOp::Hub(Box::new(DeviceInfo::new(40, descriptor.clone(), &[]))),
                ProbedDeviceInfoOp::Device(Box::new(DeviceInfo::new(41, descriptor, &[]))),
            ],
            disconnected: Vec::new(),
        };
        let mut notifications = Vec::new();
        let mut disconnect = |ids: &[usize]| notifications.extend_from_slice(ids);
        block_on_ready(core.probe_hubs(&mut changes, &mut disconnect)).unwrap();
        block_on_ready(core.probe_hubs(&mut changes, &mut disconnect)).unwrap();
        assert_eq!(notifications, [42]);
        assert_eq!(changes.disconnected, [42]);
        assert!(!core.hubs.contains_key(&child));
        assert!(!core.topology.keys().any(|(owner, _)| *owner == child));
        assert_eq!(core.topology.get(&(root, 2)).unwrap().device_id, 43);
        assert!(matches!(
            changes.connected.as_slice(),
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
        });
        core.pending_root_hub = Some(Box::new(TestRootHub {
            calls,
            fail_init: false,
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
        });
        core.pending_root_hub = Some(Box::new(TestRootHub {
            calls,
            fail_init: false,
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
}
