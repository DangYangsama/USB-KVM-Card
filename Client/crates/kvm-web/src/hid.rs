//! WebHID driver and ordered report queue for the CH582F KVM control interface (`413D:2107`).
//!
//! Pure queue/coalescing/timeout logic stays platform-independent so host `cargo test` covers it;
//! browser WebHID calls (`navigator.hid`, `sendReport`, `inputreport`, `onconnect`/`ondisconnect`)
//! are compiled under `#[cfg(target_arch = "wasm32")]`.

use std::collections::VecDeque;
use std::time::Duration;

use kvm_core::protocol::{
    self, Payload, ReplyKind, CONTROLLER_PRODUCT_ID, CONTROL_USAGE_PAGE, COORD_MAX, PAYLOAD_LEN,
    VENDOR_ID,
};
use kvm_core::UsbSwitchMode;

/// How long a firmware query waits for a matching `inputreport`.
pub const QUERY_TIMEOUT: Duration = Duration::from_millis(350);
/// Bounded outgoing queue depth; deeper bursts surface `SendFailed` instead of growing forever.
pub const QUEUE_DEPTH: usize = 512;
/// Deadline for the MCU to re-enumerate after CMD 4 (`McuReset`).
pub const MCU_RECONNECT_TIMEOUT: Duration = Duration::from_millis(2500);
/// Poll cadence while waiting for MCU reset re-enumeration.
pub const MCU_RECONNECT_INTERVAL: Duration = Duration::from_millis(150);
/// Fallback confirm query delay after CMD 6 (`UsbSwitch`) if an active push is missed.
pub const USB_SWITCH_SETTLE: Duration = Duration::from_millis(300);
/// Follow-up confirm poll delay while the firmware reports a cold switch in progress.
pub const USB_SWITCH_BUSY_POLL: Duration = Duration::from_millis(200);

/// WebHID always passes `reportId = 0` separately and sends the bare 10-byte payload.
pub const WEB_HID_REPORT_ID: u8 = 0;

/// Returns the bare 10-byte payload slice expected by `HidDevice.sendReport(0, data)`.
/// Never use `Payload::for_hidapi_write()` on WebHID (that adds an extra leading `0x00`).
pub fn webhid_report_bytes(payload: &Payload) -> &[u8; PAYLOAD_LEN] {
    payload.as_bytes()
}

/// Checks whether a WebHID device descriptor matches the CH582F control interface (`413D:2107`,
/// Usage Page `0xFF00`). Never opens the target-side interface (`413D:2108`).
pub fn is_control_interface(vendor_id: u16, product_id: u16, usage_pages: &[u16]) -> bool {
    if vendor_id != VENDOR_ID || product_id != CONTROLLER_PRODUCT_ID {
        return false;
    }
    if usage_pages.is_empty() {
        return true;
    }
    usage_pages.contains(&CONTROL_USAGE_PAGE)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HidWriteItem {
    Send(Payload),
    Query { payload: Payload, kind: ReplyKind },
    UsbSwitch(UsbSwitchMode),
    ResetMcu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueuePushError {
    Full,
}

/// Ordered, bounded outgoing HID queue with absolute move replacement, relative saturating merge,
/// and priority neutral-release insertion.
#[derive(Debug, Default)]
pub struct HidWriteQueue {
    pending: VecDeque<HidWriteItem>,
}

impl HidWriteQueue {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }

    pub fn pop_front(&mut self) -> Option<HidWriteItem> {
        self.pending.pop_front()
    }

    pub fn push(&mut self, item: HidWriteItem) -> Result<(), QueuePushError> {
        if let HidWriteItem::Send(payload) = item {
            // A newer absolute pointer move supersedes a queued absolute move.
            if payload.is_mouse_move() {
                if let Some(HidWriteItem::Send(previous)) = self.pending.back_mut() {
                    if previous.is_mouse_move() {
                        *previous = payload;
                        return Ok(());
                    }
                }
            }
            // Relative motion is cumulative: saturate into `-127..=127` and enqueue remainder.
            if payload.is_relative_mouse_move() {
                let mut merged = false;
                let mut remainder = None;
                if let Some(HidWriteItem::Send(previous)) = self.pending.back_mut() {
                    if previous.is_relative_mouse_move() {
                        remainder = protocol::merge_relative_move(previous, payload);
                        merged = true;
                    }
                }
                if merged {
                    if let Some(remainder) = remainder {
                        if self.pending.len() >= QUEUE_DEPTH {
                            return Err(QueuePushError::Full);
                        }
                        self.pending.push_back(HidWriteItem::Send(remainder));
                    }
                    return Ok(());
                }
            }
        }
        if self.pending.len() >= QUEUE_DEPTH {
            return Err(QueuePushError::Full);
        }
        self.pending.push_back(item);
        Ok(())
    }

    /// Priority release: drops queued pointer moves and inserts neutral keyboard/absolute/relative
    /// reports at the front, bypassing `QUEUE_DEPTH`.
    pub fn push_release(&mut self, position: Option<(u16, u16)>) {
        let (x, y) = position.unwrap_or((COORD_MAX / 2, COORD_MAX / 2));
        self.pending.retain(|item| {
            !matches!(
                item,
                HidWriteItem::Send(payload)
                    if payload.is_mouse_move() || payload.is_relative_mouse_move()
            )
        });
        self.pending
            .push_front(HidWriteItem::Send(protocol::neutral_relative_mouse()));
        self.pending
            .push_front(HidWriteItem::Send(protocol::neutral_mouse(x, y)));
        self.pending
            .push_front(HidWriteItem::Send(protocol::neutral_keyboard()));
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use js_sys::{Array, DataView, Function, Uint8Array};
    use kvm_core::protocol::{
        self, Payload, Reply, ReplyKind, CONTROLLER_PRODUCT_ID, CONTROL_USAGE_PAGE, VENDOR_ID,
    };
    use kvm_core::{LinkState, UsbSwitchMode};
    use kvm_ui::PlatformEvent;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::{spawn_local, JsFuture};
    use web_sys::{
        Hid, HidCollectionInfo, HidConnectionEvent, HidDevice, HidDeviceFilter,
        HidDeviceRequestOptions, HidInputReportEvent,
    };
    use web_time::Instant;

    use super::{
        is_control_interface, webhid_report_bytes, HidWriteItem, HidWriteQueue,
        MCU_RECONNECT_INTERVAL, MCU_RECONNECT_TIMEOUT, QUERY_TIMEOUT, USB_SWITCH_BUSY_POLL,
        USB_SWITCH_SETTLE, WEB_HID_REPORT_ID,
    };
    use crate::bus::EventBus;

    struct PendingQuery {
        kind: ReplyKind,
        deadline: Instant,
    }

    struct WebHidInner {
        bus: EventBus,
        hid: Option<Hid>,
        device: Option<HidDevice>,
        queue: HidWriteQueue,
        draining: bool,
        queries: Vec<PendingQuery>,
        usb_confirm_at: Option<Instant>,
        mcu_reconnect_deadline: Option<Instant>,
        /// Incremented whenever the active device is closed or replaced so stale timers/loops exit.
        generation: u64,
        on_input_report: Option<Closure<dyn FnMut(HidInputReportEvent)>>,
        on_connect: Option<Closure<dyn FnMut(HidConnectionEvent)>>,
        on_disconnect: Option<Closure<dyn FnMut(HidConnectionEvent)>>,
    }

    #[derive(Clone)]
    pub struct WebHidService {
        inner: Rc<RefCell<WebHidInner>>,
    }

    impl WebHidService {
        pub fn new(bus: EventBus) -> Self {
            let hid = web_sys::window().map(|w| w.navigator().hid());
            // Check whether navigator.hid is actually a valid object (non-Chromium, insecure
            // context, or blocked by a browser extension/policy).
            let hid = hid.filter(|h| !h.is_undefined() && !h.is_null() && h.is_object());

            let service = Self {
                inner: Rc::new(RefCell::new(WebHidInner {
                    bus,
                    hid: hid.clone(),
                    device: None,
                    queue: HidWriteQueue::new(),
                    draining: false,
                    queries: Vec::new(),
                    usb_confirm_at: None,
                    mcu_reconnect_deadline: None,
                    generation: 0,
                    on_input_report: None,
                    on_connect: None,
                    on_disconnect: None,
                })),
            };

            if let Some(hid) = hid {
                service.install_hid_listeners(&hid);
            }
            service
        }

        fn install_hid_listeners(&self, hid: &Hid) {
            let weak_conn = Rc::downgrade(&self.inner);
            let on_connect = Closure::wrap(Box::new(move |event: HidConnectionEvent| {
                let Some(inner_rc) = weak_conn.upgrade() else {
                    return;
                };
                let device = event.device();
                if !device_matches_control(&device) {
                    return;
                }
                let should_auto_open = {
                    let inner = inner_rc.borrow();
                    inner.device.is_none() || inner.mcu_reconnect_deadline.is_some()
                };
                if should_auto_open {
                    let svc = WebHidService { inner: inner_rc };
                    spawn_local(async move {
                        svc.open_device(device).await;
                    });
                }
            }) as Box<dyn FnMut(HidConnectionEvent)>);
            let connect_registered = hid
                .add_event_listener_with_callback(
                    "connect",
                    on_connect.as_ref().unchecked_ref::<Function>(),
                )
                .map_err(|err| {
                    log::warn!(
                        "{}",
                        format_js_error("failed to register WebHID connect listener", &err)
                    );
                })
                .is_ok();

            let weak_disc = Rc::downgrade(&self.inner);
            let on_disconnect = Closure::wrap(Box::new(move |event: HidConnectionEvent| {
                let Some(inner_rc) = weak_disc.upgrade() else {
                    return;
                };
                let disconnected = event.device();
                let mut inner = inner_rc.borrow_mut();
                let is_active = inner.device.as_ref().is_some_and(|open| {
                    open.vendor_id() == disconnected.vendor_id()
                        && open.product_id() == disconnected.product_id()
                });
                if !is_active {
                    return;
                }
                inner.device = None;
                inner.on_input_report = None;
                inner.queue.clear();
                inner.usb_confirm_at = None;
                let bus = inner.bus.clone();
                let resetting = inner.mcu_reconnect_deadline.is_some();
                fail_all_queries(&mut inner.queries, &bus, "the KVM device disconnected");
                if !resetting {
                    bus.push(PlatformEvent::HidChanged(LinkState::Disconnected));
                }
            }) as Box<dyn FnMut(HidConnectionEvent)>);
            let disconnect_registered = hid
                .add_event_listener_with_callback(
                    "disconnect",
                    on_disconnect.as_ref().unchecked_ref::<Function>(),
                )
                .map_err(|err| {
                    log::warn!(
                        "{}",
                        format_js_error("failed to register WebHID disconnect listener", &err)
                    );
                })
                .is_ok();

            let mut inner = self.inner.borrow_mut();
            if connect_registered {
                inner.on_connect = Some(on_connect);
            }
            if disconnect_registered {
                inner.on_disconnect = Some(on_disconnect);
            }
        }

        /// Silent startup connect: only inspects already-authorized devices via `getDevices()`.
        pub fn connect_silent(&self) {
            let Some(hid) = self.inner.borrow().hid.clone() else {
                self.report_unsupported();
                return;
            };
            let this = self.clone();
            spawn_local(async move {
                match find_authorized_device(&hid).await {
                    Ok(Some(device)) => {
                        this.open_device(device).await;
                    }
                    Ok(None) => {
                        // Stay Disconnected cleanly until the user clicks "Select & connect KVM device".
                        this.inner
                            .borrow()
                            .bus
                            .push(PlatformEvent::HidChanged(LinkState::Disconnected));
                    }
                    Err(message) => {
                        this.inner
                            .borrow()
                            .bus
                            .push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                    }
                }
            });
        }

        /// Interactive connect: tries `getDevices()` first, or opens the browser WebHID picker
        /// via `requestDevice()` inside the user gesture.
        pub fn connect_interactive(&self) {
            let Some(hid) = self.inner.borrow().hid.clone() else {
                self.report_unsupported();
                return;
            };

            // Kick off `requestDevice` synchronously on the current call stack if no device is
            // already open/known so transient user activation is guaranteed not to expire.
            let filter = HidDeviceFilter::new();
            filter.set_vendor_id(u32::from(VENDOR_ID));
            filter.set_product_id(CONTROLLER_PRODUCT_ID);
            filter.set_usage_page(CONTROL_USAGE_PAGE);
            let options = HidDeviceRequestOptions::new(&[filter]);

            let request_promise = hid.request_device(&options);
            self.inner
                .borrow()
                .bus
                .push(PlatformEvent::HidChanged(LinkState::Connecting));

            let this = self.clone();
            spawn_local(async move {
                match JsFuture::from(request_promise).await {
                    Ok(value) => {
                        let devices = Array::from(&value);
                        let chosen = devices.iter().find_map(|item| {
                            let dev = item.dyn_into::<HidDevice>().ok()?;
                            device_matches_control(&dev).then_some(dev)
                        });
                        match chosen {
                            Some(device) => this.open_device(device).await,
                            None => {
                                // User dismissed the chooser without selecting a device.
                                let has_open = this.inner.borrow().device.is_some();
                                let state = if has_open {
                                    LinkState::Ready
                                } else {
                                    LinkState::Disconnected
                                };
                                this.inner
                                    .borrow()
                                    .bus
                                    .push(PlatformEvent::HidChanged(state));
                            }
                        }
                    }
                    Err(err) => {
                        let message = format_js_error("WebHID authorization failed", &err);
                        log::warn!("{message}");
                        this.inner
                            .borrow()
                            .bus
                            .push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                    }
                }
            });
        }

        pub fn disconnect(&self) {
            let old_device = {
                let mut inner = self.inner.borrow_mut();
                inner.generation = inner.generation.wrapping_add(1);
                inner.mcu_reconnect_deadline = None;
                inner.usb_confirm_at = None;
                inner.queue.clear();
                let bus = inner.bus.clone();
                fail_all_queries(&mut inner.queries, &bus, "the control interface was closed");
                if let Some(dev) = inner.device.as_ref() {
                    dev.set_oninputreport(None);
                }
                inner.on_input_report = None;
                let dev = inner.device.take();
                bus.push(PlatformEvent::HidChanged(LinkState::Disconnected));
                dev
            };
            if let Some(dev) = old_device {
                spawn_local(async move {
                    if dev.opened() {
                        let _ = JsFuture::from(dev.close()).await;
                    }
                });
            }
        }

        pub fn send_payloads(&self, payloads: Vec<Payload>) {
            for payload in payloads {
                if self.enqueue(HidWriteItem::Send(payload)).is_err() {
                    self.inner.borrow().bus.push(PlatformEvent::SendFailed(
                        "the HID write queue is full".to_string(),
                    ));
                    break;
                }
            }
        }

        pub fn send_payload(&self, payload: Payload) -> Result<(), ()> {
            self.enqueue(HidWriteItem::Send(payload)).map_err(|_| ())
        }

        pub fn send_release(&self, position: Option<(u16, u16)>) {
            {
                let mut inner = self.inner.borrow_mut();
                inner.queue.push_release(position);
            }
            self.ensure_draining();
        }

        pub fn query(&self, kind: ReplyKind) {
            let payload = match kind {
                ReplyKind::LedState => protocol::query_led_state(),
                ReplyKind::UsbSwitchStatus => protocol::query_usb_switch(),
                ReplyKind::MouseConfig => protocol::query_mouse_config(),
            };
            if self.enqueue(HidWriteItem::Query { payload, kind }).is_err() {
                self.inner.borrow().bus.push(PlatformEvent::QueryFailed {
                    kind,
                    message: "the HID write queue is full".to_string(),
                });
            }
        }

        pub fn usb_switch(&self, mode: UsbSwitchMode) {
            if self.enqueue(HidWriteItem::UsbSwitch(mode)).is_err() {
                self.inner.borrow().bus.push(PlatformEvent::QueryFailed {
                    kind: ReplyKind::UsbSwitchStatus,
                    message: "the HID write queue is full; the switch was not sent".to_string(),
                });
            }
        }

        pub fn reset_mcu(&self) {
            let _ = self.enqueue(HidWriteItem::ResetMcu);
        }

        /// Best-effort synchronous release for `pagehide` / `beforeunload` / `shutdown`.
        pub fn shutdown_release(&self) {
            let device = self.inner.borrow().device.clone();
            if let Some(dev) = device {
                if dev.opened() {
                    for payload in [
                        protocol::neutral_keyboard(),
                        protocol::neutral_relative_mouse(),
                    ] {
                        let mut bytes = *webhid_report_bytes(&payload);
                        let _ = dev.send_report_with_u8_slice(WEB_HID_REPORT_ID, &mut bytes);
                    }
                }
            }
        }

        fn enqueue(&self, item: HidWriteItem) -> Result<(), super::QueuePushError> {
            {
                let mut inner = self.inner.borrow_mut();
                inner.queue.push(item)?;
            }
            self.ensure_draining();
            Ok(())
        }

        fn ensure_draining(&self) {
            {
                let mut inner = self.inner.borrow_mut();
                if inner.draining {
                    return;
                }
                inner.draining = true;
            }
            let this = self.clone();
            spawn_local(async move {
                this.drain_loop().await;
            });
        }

        async fn drain_loop(&self) {
            loop {
                let next = {
                    let mut inner = self.inner.borrow_mut();
                    match inner.queue.pop_front() {
                        Some(item) => Some(item),
                        None => {
                            inner.draining = false;
                            None
                        }
                    }
                };
                let Some(item) = next else {
                    break;
                };
                self.execute_write_item(item).await;
            }
        }

        async fn execute_write_item(&self, item: HidWriteItem) {
            match item {
                HidWriteItem::Send(payload) => {
                    let device = self.inner.borrow().device.clone();
                    if let Some(dev) = device {
                        if let Err(message) = send_report_10b(&dev, payload).await {
                            self.handle_write_failure(message, None);
                        }
                    }
                }
                HidWriteItem::Query { payload, kind } => {
                    let device = self.inner.borrow().device.clone();
                    let Some(dev) = device else {
                        self.inner.borrow().bus.push(PlatformEvent::QueryFailed {
                            kind,
                            message: "control interface is not open".to_string(),
                        });
                        return;
                    };
                    if let Err(message) = send_report_10b(&dev, payload).await {
                        self.handle_write_failure(message, Some(kind));
                        return;
                    }
                    let generation = {
                        let mut inner = self.inner.borrow_mut();
                        inner.queries.push(PendingQuery {
                            kind,
                            deadline: Instant::now() + QUERY_TIMEOUT,
                        });
                        inner.generation
                    };
                    self.schedule_query_timeout(generation, QUERY_TIMEOUT);
                }
                HidWriteItem::UsbSwitch(mode) => {
                    let device = self.inner.borrow().device.clone();
                    let Some(dev) = device else {
                        self.inner.borrow().bus.push(PlatformEvent::QueryFailed {
                            kind: ReplyKind::UsbSwitchStatus,
                            message: "control interface is not open".to_string(),
                        });
                        return;
                    };
                    if let Err(message) = send_report_10b(&dev, protocol::usb_switch(mode)).await {
                        self.handle_write_failure(message, Some(ReplyKind::UsbSwitchStatus));
                        return;
                    }
                    let generation = {
                        let mut inner = self.inner.borrow_mut();
                        inner.usb_confirm_at = Some(Instant::now() + USB_SWITCH_SETTLE);
                        inner.generation
                    };
                    self.schedule_usb_confirm(generation, USB_SWITCH_SETTLE);
                }
                HidWriteItem::ResetMcu => {
                    let (old_device, generation) = {
                        let mut inner = self.inner.borrow_mut();
                        let old = inner.device.take();
                        if let Some(dev) = old.as_ref() {
                            dev.set_oninputreport(None);
                        }
                        inner.on_input_report = None;
                        inner.usb_confirm_at = None;
                        let bus = inner.bus.clone();
                        fail_all_queries(&mut inner.queries, &bus, "the MCU was reset");
                        inner.generation = inner.generation.wrapping_add(1);
                        inner.mcu_reconnect_deadline = Some(Instant::now() + MCU_RECONNECT_TIMEOUT);
                        bus.push(PlatformEvent::HidChanged(LinkState::Connecting));
                        (old, inner.generation)
                    };
                    if let Some(dev) = old_device {
                        let _ = send_report_10b(&dev, protocol::mcu_reset()).await;
                        if dev.opened() {
                            let _ = JsFuture::from(dev.close()).await;
                        }
                    }
                    self.start_mcu_reconnect_loop(generation);
                }
            }
        }

        fn handle_write_failure(&self, message: String, query_kind: Option<ReplyKind>) {
            log::warn!("WebHID write failed: {message}");
            let old = {
                let mut inner = self.inner.borrow_mut();
                if let Some(dev) = inner.device.as_ref() {
                    dev.set_oninputreport(None);
                }
                inner.on_input_report = None;
                let old = inner.device.take();
                inner.usb_confirm_at = None;
                let bus = inner.bus.clone();
                fail_all_queries(&mut inner.queries, &bus, &message);
                if let Some(kind) = query_kind {
                    bus.push(PlatformEvent::QueryFailed {
                        kind,
                        message: message.clone(),
                    });
                }
                bus.push(PlatformEvent::SendFailed(message.clone()));
                bus.push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                old
            };
            if let Some(dev) = old {
                spawn_local(async move {
                    if dev.opened() {
                        let _ = JsFuture::from(dev.close()).await;
                    }
                });
            }
        }

        async fn open_device(&self, device: HidDevice) {
            let old = {
                let mut inner = self.inner.borrow_mut();
                inner.generation = inner.generation.wrapping_add(1);
                inner.usb_confirm_at = None;
                let bus = inner.bus.clone();
                fail_all_queries(
                    &mut inner.queries,
                    &bus,
                    "the control interface was reopened",
                );
                if let Some(prev) = inner.device.as_ref() {
                    prev.set_oninputreport(None);
                }
                inner.on_input_report = None;
                bus.push(PlatformEvent::HidChanged(LinkState::Connecting));
                inner.device.take()
            };
            if let Some(prev) = old {
                if prev.opened() {
                    let _ = JsFuture::from(prev.close()).await;
                }
            }

            if !device.opened() {
                if let Err(err) = JsFuture::from(device.open()).await {
                    let message = format_js_error("failed to open KVM HID device", &err);
                    log::warn!("{message}");
                    self.inner
                        .borrow()
                        .bus
                        .push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                    return;
                }
            }

            // Verify write access by sending neutral keyboard + relative mouse reports (10 bytes each).
            if let Err(message) = send_report_10b(&device, protocol::neutral_keyboard()).await {
                let _ = JsFuture::from(device.close()).await;
                self.inner
                    .borrow()
                    .bus
                    .push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                return;
            }
            if let Err(message) = send_report_10b(&device, protocol::neutral_relative_mouse()).await
            {
                let _ = JsFuture::from(device.close()).await;
                self.inner
                    .borrow()
                    .bus
                    .push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                return;
            }

            let weak = Rc::downgrade(&self.inner);
            let on_input = Closure::wrap(Box::new(move |event: HidInputReportEvent| {
                let Some(inner_rc) = weak.upgrade() else {
                    return;
                };
                let bytes = dataview_to_vec(&event.data());
                match protocol::parse_reply(&bytes) {
                    Ok(reply) => {
                        let follow_up = {
                            let mut inner = inner_rc.borrow_mut();
                            if let Some(pos) =
                                inner.queries.iter().position(|q| q.kind.matches(&reply))
                            {
                                inner.queries.remove(pos);
                            }
                            let mut schedule = None;
                            if let Reply::UsbSwitch(status) = reply {
                                if status.busy {
                                    inner.usb_confirm_at =
                                        Some(Instant::now() + USB_SWITCH_BUSY_POLL);
                                    schedule = Some(inner.generation);
                                } else {
                                    inner.usb_confirm_at = None;
                                }
                            }
                            inner.bus.push(PlatformEvent::Reply(reply));
                            schedule
                        };
                        if let Some(generation) = follow_up {
                            let svc = WebHidService { inner: inner_rc };
                            svc.schedule_usb_confirm(generation, USB_SWITCH_BUSY_POLL);
                        }
                    }
                    Err(error) => {
                        log::debug!("ignoring malformed WebHID inputreport: {error}");
                    }
                }
            }) as Box<dyn FnMut(HidInputReportEvent)>);

            device.set_oninputreport(Some(on_input.as_ref().unchecked_ref::<Function>()));

            {
                let mut inner = self.inner.borrow_mut();
                inner.device = Some(device);
                inner.on_input_report = Some(on_input);
                inner.mcu_reconnect_deadline = None;
                inner.bus.push(PlatformEvent::HidChanged(LinkState::Ready));
            }
            log::info!("WebHID control interface opened (413D:2107)");
        }

        fn schedule_query_timeout(&self, generation: u64, delay: Duration) {
            let this = self.clone();
            spawn_local(async move {
                sleep_ms(delay.as_millis() as i32).await;
                let mut inner = this.inner.borrow_mut();
                if inner.generation != generation {
                    return;
                }
                let now = Instant::now();
                let bus = inner.bus.clone();
                let mut idx = 0;
                while idx < inner.queries.len() {
                    if inner.queries[idx].deadline <= now {
                        let q = inner.queries.remove(idx);
                        bus.push(PlatformEvent::QueryFailed {
                            kind: q.kind,
                            message: format!(
                                "no {} reply within {} ms",
                                q.kind.label(),
                                QUERY_TIMEOUT.as_millis()
                            ),
                        });
                    } else {
                        idx += 1;
                    }
                }
            });
        }

        fn schedule_usb_confirm(&self, generation: u64, delay: Duration) {
            let this = self.clone();
            spawn_local(async move {
                sleep_ms(delay.as_millis() as i32).await;
                let should_query = {
                    let mut inner = this.inner.borrow_mut();
                    if inner.generation != generation {
                        return;
                    }
                    let due = inner.usb_confirm_at.is_some_and(|at| Instant::now() >= at);
                    if due {
                        inner.usb_confirm_at = None;
                    }
                    due
                };
                if should_query {
                    this.query(ReplyKind::UsbSwitchStatus);
                }
            });
        }

        fn start_mcu_reconnect_loop(&self, generation: u64) {
            let this = self.clone();
            spawn_local(async move {
                loop {
                    sleep_ms(MCU_RECONNECT_INTERVAL.as_millis() as i32).await;
                    let (hid, deadline) = {
                        let inner = this.inner.borrow();
                        if inner.generation != generation || inner.device.is_some() {
                            return;
                        }
                        let Some(deadline) = inner.mcu_reconnect_deadline else {
                            return;
                        };
                        (inner.hid.clone(), deadline)
                    };
                    if Instant::now() >= deadline {
                        let mut inner = this.inner.borrow_mut();
                        if inner.generation == generation && inner.device.is_none() {
                            inner.mcu_reconnect_deadline = None;
                            inner.bus.push(PlatformEvent::HidChanged(LinkState::Failed(
                                "MCU reset finished; click Select & connect KVM device to reconnect"
                                    .to_string(),
                            )));
                        }
                        return;
                    }
                    if let Some(hid) = hid {
                        if let Ok(Some(device)) = find_authorized_device(&hid).await {
                            let still_waiting = {
                                let inner = this.inner.borrow();
                                inner.generation == generation && inner.device.is_none()
                            };
                            if still_waiting {
                                this.open_device(device).await;
                                return;
                            }
                        }
                    }
                }
            });
        }

        fn report_unsupported(&self) {
            self.inner
                .borrow()
                .bus
                .push(PlatformEvent::HidChanged(LinkState::Failed(
                    "WebHID is unavailable; use Chrome or Edge over HTTPS / localhost".to_string(),
                )));
        }
    }

    async fn find_authorized_device(hid: &Hid) -> Result<Option<HidDevice>, String> {
        let value = JsFuture::from(hid.get_devices())
            .await
            .map_err(|err| format_js_error("navigator.hid.getDevices failed", &err))?;
        let devices = Array::from(&value);
        for item in devices.iter() {
            if let Ok(dev) = item.dyn_into::<HidDevice>() {
                if device_matches_control(&dev) {
                    return Ok(Some(dev));
                }
            }
        }
        Ok(None)
    }

    fn device_matches_control(device: &HidDevice) -> bool {
        let collections = device.collections();
        let mut usage_pages = Vec::new();
        for item in collections.iter() {
            if let Ok(col) = item.dyn_into::<HidCollectionInfo>() {
                if let Some(page) = col.get_usage_page() {
                    usage_pages.push(page);
                }
            }
        }
        is_control_interface(device.vendor_id(), device.product_id(), &usage_pages)
    }

    async fn send_report_10b(device: &HidDevice, payload: Payload) -> Result<(), String> {
        let mut bytes = *webhid_report_bytes(&payload);
        let promise = device
            .send_report_with_u8_slice(WEB_HID_REPORT_ID, &mut bytes)
            .map_err(|err| format_js_error("sendReport failed", &err))?;
        JsFuture::from(promise)
            .await
            .map(|_| ())
            .map_err(|err| format_js_error("sendReport rejected", &err))
    }

    fn dataview_to_vec(view: &DataView) -> Vec<u8> {
        let array = Uint8Array::new_with_byte_offset_and_length(
            &view.buffer(),
            view.byte_offset() as u32,
            view.byte_length() as u32,
        );
        array.to_vec()
    }

    fn fail_all_queries(queries: &mut Vec<PendingQuery>, bus: &EventBus, message: &str) {
        for query in queries.drain(..) {
            bus.push(PlatformEvent::QueryFailed {
                kind: query.kind,
                message: message.to_string(),
            });
        }
    }

    fn format_js_error(prefix: &str, err: &JsValue) -> String {
        if let Some(dom) = err.dyn_ref::<web_sys::DomException>() {
            format!("{prefix}: {} ({})", dom.message(), dom.name())
        } else if let Some(text) = err.as_string() {
            format!("{prefix}: {text}")
        } else {
            format!("{prefix}: {err:?}")
        }
    }

    pub async fn sleep_ms(ms: i32) {
        let ms = ms.max(0);
        let promise = js_sys::Promise::new(&mut |resolve, _reject| {
            if let Some(window) = web_sys::window() {
                let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
            } else {
                let _ = resolve.call0(&JsValue::UNDEFINED);
            }
        });
        let _ = JsFuture::from(promise).await;
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::{sleep_ms, WebHidService};

#[cfg(test)]
mod tests {
    use super::*;
    use kvm_core::protocol::CONTROLLED_PRODUCT_ID;

    fn abs_move(x: u16, y: u16) -> Payload {
        protocol::neutral_mouse(x, y)
    }

    fn rel_move(dx: i8, dy: i8) -> Payload {
        protocol::relative_mouse_report(0, dx, dy, 0)
    }

    #[test]
    fn webhid_reports_are_bare_ten_bytes_without_leading_zero() {
        let payload = protocol::query_led_state();
        let bytes = webhid_report_bytes(&payload);
        assert_eq!(bytes.len(), PAYLOAD_LEN);
        assert_eq!(bytes[0], protocol::command::LED_STATE);
        // Contrast with hidapi's 11-byte format which prepends 0x00.
        assert_eq!(payload.for_hidapi_write().len(), PAYLOAD_LEN + 1);
        assert_eq!(payload.for_hidapi_write()[0], 0x00);
    }

    #[test]
    fn control_interface_filter_rejects_controlled_pid_and_wrong_usage_page() {
        assert!(is_control_interface(
            VENDOR_ID,
            CONTROLLER_PRODUCT_ID,
            &[CONTROL_USAGE_PAGE]
        ));
        assert!(!is_control_interface(
            VENDOR_ID,
            CONTROLLED_PRODUCT_ID,
            &[CONTROL_USAGE_PAGE]
        ));
        assert!(!is_control_interface(
            VENDOR_ID,
            CONTROLLER_PRODUCT_ID,
            &[0x0001]
        ));
        assert!(is_control_interface(VENDOR_ID, CONTROLLER_PRODUCT_ID, &[]));
    }

    #[test]
    fn queue_coalesces_absolute_and_saturates_relative_moves() {
        let mut q = HidWriteQueue::new();
        q.push(HidWriteItem::Send(abs_move(10, 20))).unwrap();
        q.push(HidWriteItem::Send(abs_move(50, 60))).unwrap();
        assert_eq!(q.len(), 1);
        assert_eq!(q.pop_front(), Some(HidWriteItem::Send(abs_move(50, 60))));

        q.push(HidWriteItem::Send(rel_move(100, -10))).unwrap();
        q.push(HidWriteItem::Send(rel_move(50, -5))).unwrap();
        assert_eq!(q.len(), 2);
        assert_eq!(q.pop_front(), Some(HidWriteItem::Send(rel_move(127, -15))));
        assert_eq!(q.pop_front(), Some(HidWriteItem::Send(rel_move(23, 0))));
    }

    #[test]
    fn push_release_bypasses_full_queue_and_drops_pending_moves() {
        let mut q = HidWriteQueue::new();
        for _ in 0..QUEUE_DEPTH {
            q.push(HidWriteItem::Send(protocol::neutral_keyboard()))
                .unwrap();
        }
        assert_eq!(
            q.push(HidWriteItem::Send(protocol::neutral_keyboard())),
            Err(QueuePushError::Full)
        );
        q.push_release(Some((123, 456)));
        assert_eq!(
            q.pop_front(),
            Some(HidWriteItem::Send(protocol::neutral_keyboard()))
        );
        assert_eq!(
            q.pop_front(),
            Some(HidWriteItem::Send(protocol::neutral_mouse(123, 456)))
        );
        assert_eq!(
            q.pop_front(),
            Some(HidWriteItem::Send(protocol::neutral_relative_mouse()))
        );
    }
}
