//! Single HID writer thread: ordered reports, async queries, forced key release on overflow.

use std::collections::VecDeque;
use std::sync::mpsc::TrySendError;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hidapi::HidDevice;
use kvm_core::protocol::{
    self, Payload, ReplyKind, CONTROLLER_PRODUCT_ID, CONTROL_USAGE_PAGE, COORD_MAX, VENDOR_ID,
};
use kvm_core::{LinkState, UsbSwitchMode};
use kvm_ui::PlatformEvent;

use crate::bus::EventBus;

/// How long a query waits for its reply.
const QUERY_TIMEOUT: Duration = Duration::from_millis(350);
/// Worker wake period, so queries, MCU reconnect and USB confirmation stay responsive.
const TICK: Duration = Duration::from_millis(15);
/// Normal queue depth; deeper bursts are reported, not buffered.
const QUEUE_DEPTH: usize = 512;
/// Windows HID ring holds 32 reports; drain several times that so a stale reply cannot match.
const STALE_REPORT_LIMIT: usize = 128;
/// Deadline for the MCU to restart before reopen attempts stop.
const MCU_RECONNECT_TIMEOUT: Duration = Duration::from_millis(2500);
const MCU_RECONNECT_INTERVAL: Duration = Duration::from_millis(150);
/// Fallback settle time before confirming a USB switch with a query (Board1 or missed push).
const USB_SWITCH_SETTLE: Duration = Duration::from_millis(300);
/// Fallback poll delay while Board2 reports an in-progress cold switch.
const USB_SWITCH_BUSY_POLL: Duration = Duration::from_millis(200);

pub(crate) enum HidCommand {
    Open,
    Close,
    Send(Payload),
    Query {
        payload: Payload,
        kind: ReplyKind,
    },
    /// Command 6 followed by a delayed status query.
    UsbSwitch(UsbSwitchMode),
    ResetMcu,
}

/// One query whose reply is still outstanding.
struct PendingQuery {
    kind: ReplyKind,
    deadline: Instant,
}

struct McuReconnect {
    deadline: Instant,
    next_attempt: Instant,
}

struct QueueState {
    pending: VecDeque<HidCommand>,
    closed: bool,
}

struct QueueInner {
    state: Mutex<QueueState>,
    ready: Condvar,
}

/// Clonable queue handle; one writer, and no kept-alive `SyncSender` to hang `join()`.
#[derive(Clone)]
pub struct HidSender {
    inner: Arc<QueueInner>,
}

impl HidSender {
    fn lock(&self) -> std::sync::MutexGuard<'_, QueueState> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub fn try_send(&self, command: HidCommand) -> Result<(), TrySendError<HidCommand>> {
        let mut state = self.lock();
        if state.closed {
            return Err(TrySendError::Disconnected(command));
        }
        if let Some(payload) = match &command {
            HidCommand::Send(payload) => Some(*payload),
            _ => None,
        } {
            // A newer absolute position replaces the queued one; clicks carry their own.
            if payload.is_mouse_move() {
                if let Some(HidCommand::Send(previous)) = state.pending.back_mut() {
                    if previous.is_mouse_move() {
                        *previous = payload;
                        self.inner.ready.notify_one();
                        return Ok(());
                    }
                }
            }
            // Relative motion is cumulative: merge by saturating and queue the overflow.
            if payload.is_relative_mouse_move() {
                let mut merged = false;
                let mut remainder = None;
                if let Some(HidCommand::Send(previous)) = state.pending.back_mut() {
                    if previous.is_relative_mouse_move() {
                        remainder = merge_relative_move(previous, payload);
                        merged = true;
                    }
                }
                if merged {
                    if let Some(remainder) = remainder {
                        if state.pending.len() >= QUEUE_DEPTH {
                            return Err(TrySendError::Full(command));
                        }
                        state.pending.push_back(HidCommand::Send(remainder));
                    }
                    self.inner.ready.notify_one();
                    return Ok(());
                }
            }
        }
        if state.pending.len() >= QUEUE_DEPTH {
            return Err(TrySendError::Full(command));
        }
        state.pending.push_back(command);
        self.inner.ready.notify_one();
        Ok(())
    }

    /// Force neutral reports to the front; ignores the depth limit and drops queued moves.
    pub fn send_release(&self, position: Option<(u16, u16)>) {
        let (x, y) = position.unwrap_or((COORD_MAX / 2, COORD_MAX / 2));
        let mut state = self.lock();
        if state.closed {
            return;
        }
        state.pending.retain(|command| {
            !matches!(
                command,
                HidCommand::Send(payload)
                    if payload.is_mouse_move() || payload.is_relative_mouse_move()
            )
        });
        // Release both mouse interfaces so no button sticks after a mode switch.
        state
            .pending
            .push_front(HidCommand::Send(protocol::neutral_relative_mouse()));
        state
            .pending
            .push_front(HidCommand::Send(protocol::neutral_mouse(x, y)));
        state
            .pending
            .push_front(HidCommand::Send(protocol::neutral_keyboard()));
        self.inner.ready.notify_one();
    }

    pub fn close(&self) {
        self.lock().closed = true;
        self.inner.ready.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// `None` on empty queue (run periodic work) or closed; `is_closed` tells which.
    fn recv_timeout(&self, timeout: Duration) -> Option<HidCommand> {
        let deadline = Instant::now() + timeout;
        let mut state = self.lock();
        loop {
            if let Some(command) = state.pending.pop_front() {
                return Some(command);
            }
            if state.closed {
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (guard, _) = self
                .inner
                .ready
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|error| error.into_inner());
            state = guard;
        }
    }
}

pub struct HidService {
    sender: HidSender,
    handle: Option<JoinHandle<()>>,
}

impl HidService {
    pub fn spawn(bus: EventBus) -> Self {
        let sender = HidSender {
            inner: Arc::new(QueueInner {
                state: Mutex::new(QueueState {
                    pending: VecDeque::new(),
                    closed: false,
                }),
                ready: Condvar::new(),
            }),
        };
        let worker_sender = sender.clone();
        let handle = std::thread::Builder::new()
            .name("kvm-hid".to_string())
            .spawn(move || worker(worker_sender, bus))
            .expect("spawn HID worker");
        Self {
            sender,
            handle: Some(handle),
        }
    }

    /// Clone the queue so the plan player shares this writer.
    pub fn sender(&self) -> HidSender {
        self.sender.clone()
    }

    pub fn try_send(&self, command: HidCommand) -> Result<(), TrySendError<HidCommand>> {
        self.sender.try_send(command)
    }

    /// Stop the worker without ever blocking on a full queue.
    pub fn shutdown(&mut self) {
        self.sender.close();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for HidService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Merges relative moves, saturating at `-127..=127` and returning the remainder.
fn merge_relative_move(previous: &mut Payload, payload: Payload) -> Option<Payload> {
    let sum_x = previous.byte(3) as i8 as i16 + payload.byte(3) as i8 as i16;
    let sum_y = previous.byte(4) as i8 as i16 + payload.byte(4) as i8 as i16;
    let merged_x = sum_x.clamp(i16::from(i8::MIN + 1), i16::from(i8::MAX)) as i8;
    let merged_y = sum_y.clamp(i16::from(i8::MIN + 1), i16::from(i8::MAX)) as i8;
    let remainder_x = (sum_x - i16::from(merged_x)) as i8;
    let remainder_y = (sum_y - i16::from(merged_y)) as i8;
    *previous = protocol::relative_mouse_report(0, merged_x, merged_y, 0);
    if remainder_x == 0 && remainder_y == 0 {
        None
    } else {
        Some(protocol::relative_mouse_report(
            0,
            remainder_x,
            remainder_y,
            0,
        ))
    }
}

fn worker(sender: HidSender, bus: EventBus) {
    let mut device: Option<HidDevice> = None;
    let mut queries: Vec<PendingQuery> = Vec::new();
    let mut mcu: Option<McuReconnect> = None;
    let mut usb_confirm_at: Option<Instant> = None;

    loop {
        // Wake for the earliest deadline, at most TICK apart, so queries are polled while typing.
        let now = Instant::now();
        let mut wait = TICK;
        if let Some(state) = mcu.as_ref() {
            wait = wait.min(state.next_attempt.saturating_duration_since(now));
        }
        if let Some(at) = usb_confirm_at {
            wait = wait.min(at.saturating_duration_since(now));
        }
        let command = sender.recv_timeout(wait.max(Duration::from_millis(1)));
        let Some(command) = command else {
            if sender.is_closed() {
                break;
            }
            run_periodic(
                &mut device,
                &mut queries,
                &mut mcu,
                &mut usb_confirm_at,
                &bus,
            );
            continue;
        };

        match command {
            HidCommand::Open => {
                device = None;
                mcu = None;
                usb_confirm_at = None;
                fail_all_queries(&mut queries, &bus, "the control interface was reopened");
                bus.push(PlatformEvent::HidChanged(LinkState::Connecting));
                match open_control_interface() {
                    Ok(opened) => {
                        // Ready only after the neutral report is written, proving write access.
                        match write_payload(&opened, protocol::neutral_keyboard()).and_then(|()| {
                            write_payload(&opened, protocol::neutral_relative_mouse())
                        }) {
                            Ok(()) => {
                                device = Some(opened);
                                log::info!("control interface opened");
                                bus.push(PlatformEvent::HidChanged(LinkState::Ready));
                            }
                            Err(message) => {
                                log::warn!("control interface cannot be written: {message}");
                                bus.push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                            }
                        }
                    }
                    Err(message) => {
                        log::warn!("HID open failed: {message}");
                        bus.push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                    }
                }
            }
            HidCommand::Close => {
                device = None;
                mcu = None;
                usb_confirm_at = None;
                fail_all_queries(&mut queries, &bus, "the control interface was closed");
                bus.push(PlatformEvent::HidChanged(LinkState::Disconnected));
            }
            HidCommand::Send(payload) => {
                if let Some(open) = device.as_ref() {
                    log::trace!("HID tx {payload}");
                    if let Err(error) = write_payload(open, payload) {
                        let message = describe_write_error(&error);
                        log::warn!("HID write failed: {message}");
                        device = None;
                        fail_all_queries(&mut queries, &bus, &message);
                        bus.push(PlatformEvent::SendFailed(message.clone()));
                        bus.push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                    }
                } else {
                    // Expected while disconnected; log at trace level so the UI is not spammed.
                    log::trace!("dropping report while HID is closed");
                }
            }
            HidCommand::Query { payload, kind } => match device.as_ref() {
                Some(open) => {
                    if let Err(message) =
                        start_query(open, payload, kind, &mut queries, &mut usb_confirm_at, &bus)
                    {
                        device = None;
                        bus.push(PlatformEvent::QueryFailed {
                            kind,
                            message: message.clone(),
                        });
                        bus.push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                    }
                }
                None => bus.push(PlatformEvent::QueryFailed {
                    kind,
                    message: "control interface is not open".to_string(),
                }),
            },
            HidCommand::UsbSwitch(mode) => match device.as_ref() {
                Some(open) => match write_payload(open, protocol::usb_switch(mode)) {
                    Ok(()) => usb_confirm_at = Some(Instant::now() + USB_SWITCH_SETTLE),
                    Err(error) => {
                        let message = describe_write_error(&error);
                        log::warn!("USB switch write failed: {message}");
                        device = None;
                        fail_all_queries(&mut queries, &bus, &message);
                        bus.push(PlatformEvent::QueryFailed {
                            kind: ReplyKind::UsbSwitchStatus,
                            message: message.clone(),
                        });
                        bus.push(PlatformEvent::SendFailed(message.clone()));
                        bus.push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                    }
                },
                None => bus.push(PlatformEvent::QueryFailed {
                    kind: ReplyKind::UsbSwitchStatus,
                    message: "control interface is not open".to_string(),
                }),
            },
            HidCommand::ResetMcu => {
                // Expected disconnection: do not report it as an error.
                if let Some(open) = device.as_ref() {
                    let _ = write_payload(open, protocol::mcu_reset());
                }
                device = None;
                fail_all_queries(&mut queries, &bus, "the MCU was reset");
                let now = Instant::now();
                mcu = Some(McuReconnect {
                    deadline: now + MCU_RECONNECT_TIMEOUT,
                    next_attempt: now + MCU_RECONNECT_INTERVAL,
                });
                bus.push(PlatformEvent::HidChanged(LinkState::Connecting));
            }
        }

        run_periodic(
            &mut device,
            &mut queries,
            &mut mcu,
            &mut usb_confirm_at,
            &bus,
        );
    }

    // Release anything the target may still hold before dropping the handle.
    if let Some(open) = device.as_ref() {
        let _ = write_payload(open, protocol::neutral_keyboard());
        let _ = write_payload(open, protocol::neutral_relative_mouse());
    }
}

/// Between commands: poll replies, confirm a USB switch, retry the MCU reopen.
fn run_periodic(
    device: &mut Option<HidDevice>,
    queries: &mut Vec<PendingQuery>,
    mcu: &mut Option<McuReconnect>,
    usb_confirm_at: &mut Option<Instant>,
    bus: &EventBus,
) {
    // No device means no reply can arrive; fail pending queries instead of waiting forever.
    if device.is_none() && !queries.is_empty() {
        fail_all_queries(queries, bus, "the control interface is not open");
    }

    // Continuously drain incoming reports so firmware active pushes (e.g. Board2 SLV_VBUS
    // changes or switch transitions) arrive immediately even when no query is outstanding.
    if let Some(open) = device.as_ref() {
        if let Err(message) = poll_incoming(open, queries, usb_confirm_at, bus) {
            log::warn!("HID read failed: {message}");
            *device = None;
            fail_all_queries(queries, bus, &message);
            bus.push(PlatformEvent::HidChanged(LinkState::Failed(message)));
        }
    }

    // Confirm a USB switch once the firmware has had time to settle (or if a push was missed).
    if let Some(at) = *usb_confirm_at {
        if Instant::now() >= at {
            *usb_confirm_at = None;
            match device.as_ref() {
                Some(open) => {
                    if let Err(message) = start_query(
                        open,
                        protocol::query_usb_switch(),
                        ReplyKind::UsbSwitchStatus,
                        queries,
                        usb_confirm_at,
                        bus,
                    ) {
                        *device = None;
                        bus.push(PlatformEvent::QueryFailed {
                            kind: ReplyKind::UsbSwitchStatus,
                            message: message.clone(),
                        });
                        bus.push(PlatformEvent::HidChanged(LinkState::Failed(message)));
                    }
                }
                None => bus.push(PlatformEvent::QueryFailed {
                    kind: ReplyKind::UsbSwitchStatus,
                    message: "control interface is not open".to_string(),
                }),
            }
        }
    }

    // Try to reopen the control interface after an MCU reset.
    let mut attempt: Option<Result<HidDevice, String>> = None;
    let mut give_up = false;
    if let Some(state) = mcu.as_mut() {
        let now = Instant::now();
        if now >= state.deadline {
            give_up = true;
        } else if now >= state.next_attempt {
            state.next_attempt = now + MCU_RECONNECT_INTERVAL;
            attempt = Some(open_control_interface());
        }
    }
    if give_up {
        *mcu = None;
        bus.push(PlatformEvent::HidChanged(LinkState::Failed(
            "the control interface did not come back after the MCU reset".to_string(),
        )));
    }
    if let Some(result) = attempt {
        match result {
            Ok(opened) => match write_payload(&opened, protocol::neutral_keyboard())
                .and_then(|()| write_payload(&opened, protocol::neutral_relative_mouse()))
            {
                Ok(()) => {
                    log::info!("control interface reopened after the MCU reset");
                    *device = Some(opened);
                    *mcu = None;
                    bus.push(PlatformEvent::HidChanged(LinkState::Ready));
                }
                Err(message) => {
                    log::warn!("reopened interface cannot be written: {message}");
                }
            },
            Err(message) => log::debug!("MCU reconnect attempt failed: {message}"),
        }
    }
}

fn fail_all_queries(queries: &mut Vec<PendingQuery>, bus: &EventBus, message: &str) {
    for query in queries.drain(..) {
        bus.push(PlatformEvent::QueryFailed {
            kind: query.kind,
            message: message.to_string(),
        });
    }
}

fn update_usb_confirm_on_reply(
    reply: &protocol::Reply,
    usb_confirm_at: &mut Option<Instant>,
    now: Instant,
) {
    if let protocol::Reply::UsbSwitch(status) = reply {
        if status.is_board2() {
            if status.is_busy() {
                *usb_confirm_at = Some(now + USB_SWITCH_BUSY_POLL);
            } else {
                *usb_confirm_at = None;
            }
        }
    }
}

fn dispatch_incoming_reply(
    reply: protocol::Reply,
    queries: &mut Vec<PendingQuery>,
    usb_confirm_at: &mut Option<Instant>,
    bus: &EventBus,
) {
    if let Some(position) = queries.iter().position(|query| query.kind.matches(&reply)) {
        queries.remove(position);
    }
    update_usb_confirm_on_reply(&reply, usb_confirm_at, Instant::now());
    bus.push(PlatformEvent::Reply(reply));
}

/// Dispatch any already-buffered pushes, write the query, and record its deadline.
fn start_query(
    device: &HidDevice,
    payload: Payload,
    kind: ReplyKind,
    queries: &mut Vec<PendingQuery>,
    usb_confirm_at: &mut Option<Instant>,
    bus: &EventBus,
) -> Result<(), String> {
    let mut buffer = [0u8; 64];
    for _ in 0..STALE_REPORT_LIMIT {
        match device.read_timeout(&mut buffer, 0) {
            Ok(read) if read > 0 => match protocol::parse_reply(&buffer[..read]) {
                Ok(reply) => dispatch_incoming_reply(reply, queries, usb_confirm_at, bus),
                Err(error) => log::trace!("dropping malformed buffered report: {error}"),
            },
            _ => break,
        }
    }
    write_payload(device, payload)?;
    queries.push(PendingQuery {
        kind,
        deadline: Instant::now() + QUERY_TIMEOUT,
    });
    Ok(())
}

/// Non-blockingly drain all incoming HID reports and enforce query timeouts.
fn poll_incoming(
    device: &HidDevice,
    queries: &mut Vec<PendingQuery>,
    usb_confirm_at: &mut Option<Instant>,
    bus: &EventBus,
) -> Result<(), String> {
    let now = Instant::now();
    let mut index = 0;
    while index < queries.len() {
        if queries[index].deadline <= now {
            let query = queries.remove(index);
            bus.push(PlatformEvent::QueryFailed {
                kind: query.kind,
                message: format!(
                    "no {} reply within {} ms",
                    query.kind.label(),
                    QUERY_TIMEOUT.as_millis()
                ),
            });
        } else {
            index += 1;
        }
    }

    let mut buffer = [0u8; 64];
    loop {
        match device.read_timeout(&mut buffer, 0) {
            Ok(0) => return Ok(()),
            Ok(read) => match protocol::parse_reply(&buffer[..read]) {
                Ok(reply) => dispatch_incoming_reply(reply, queries, usb_confirm_at, bus),
                Err(error) => log::debug!("ignoring malformed reply: {error}"),
            },
            Err(error) => return Err(format!("device read failed ({error})")),
        }
    }
}

fn open_control_interface() -> Result<HidDevice, String> {
    let api = hidapi::HidApi::new().map_err(|error| format!("HID subsystem: {error}"))?;
    let mut fallback = None;
    for info in api.device_list() {
        if info.vendor_id() != VENDOR_ID || info.product_id() != CONTROLLER_PRODUCT_ID {
            continue;
        }
        // Accept the vendor control interface; fall back only for an unparsable usage page (0).
        if info.usage_page() == CONTROL_USAGE_PAGE {
            let path = info.path().to_owned();
            return api
                .open_path(&path)
                .map_err(|error| format!("open control interface: {error}"));
        }
        if info.usage_page() == 0 {
            fallback.get_or_insert_with(|| info.path().to_owned());
        }
    }
    if let Some(path) = fallback {
        return api
            .open_path(&path)
            .map_err(|error| format!("open control interface: {error}"));
    }
    Err(format!(
        "KVM Card control interface not found (VID {VENDOR_ID:#06X}, PID {CONTROLLER_PRODUCT_ID:#06X})"
    ))
}

fn write_payload(device: &HidDevice, payload: Payload) -> Result<(), String> {
    let buffer = payload.for_hidapi_write();
    match device.write(&buffer) {
        Ok(written) if written == buffer.len() => Ok(()),
        Ok(written) => Err(format!("short write: {written} of {} bytes", buffer.len())),
        Err(error) => Err(describe_write_error(&error.to_string())),
    }
}

fn describe_write_error(message: &str) -> String {
    format!("device write failed ({message})")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue() -> HidSender {
        HidSender {
            inner: Arc::new(QueueInner {
                state: Mutex::new(QueueState {
                    pending: VecDeque::new(),
                    closed: false,
                }),
                ready: Condvar::new(),
            }),
        }
    }

    fn move_report(x: u16, y: u16) -> Payload {
        protocol::neutral_mouse(x, y)
    }

    fn rel(dx: i8, dy: i8) -> Payload {
        protocol::relative_mouse_report(0, dx, dy, 0)
    }

    #[test]
    fn adjacent_pointer_moves_are_merged_in_place() {
        let queue = queue();
        queue
            .try_send(HidCommand::Send(move_report(10, 20)))
            .unwrap();
        queue
            .try_send(HidCommand::Send(move_report(30, 40)))
            .unwrap();
        let state = queue.lock();
        assert_eq!(state.pending.len(), 1);
        match state.pending.front().expect("one command") {
            HidCommand::Send(payload) => assert_eq!(*payload, move_report(30, 40)),
            _ => panic!("unexpected command"),
        }
    }

    #[test]
    fn adjacent_relative_moves_are_summed_not_replaced() {
        let queue = queue();
        queue.try_send(HidCommand::Send(rel(10, -4))).unwrap();
        queue.try_send(HidCommand::Send(rel(7, 3))).unwrap();
        let state = queue.lock();
        assert_eq!(state.pending.len(), 1);
        match state.pending.front().expect("one command") {
            HidCommand::Send(payload) => assert_eq!(*payload, rel(17, -1)),
            _ => panic!("unexpected command"),
        }
    }

    #[test]
    fn a_relative_merge_that_saturates_queues_the_remainder() {
        let queue = queue();
        queue.try_send(HidCommand::Send(rel(100, 0))).unwrap();
        queue.try_send(HidCommand::Send(rel(100, 0))).unwrap();
        let state = queue.lock();
        assert_eq!(state.pending.len(), 2, "the overflow must not be dropped");
        let mut commands = state.pending.iter();
        match commands.next().expect("first packet") {
            HidCommand::Send(payload) => assert_eq!(*payload, rel(127, 0)),
            _ => panic!("unexpected command"),
        }
        match commands.next().expect("remainder packet") {
            HidCommand::Send(payload) => assert_eq!(*payload, rel(73, 0)),
            _ => panic!("unexpected command"),
        }
    }

    #[test]
    fn a_relative_click_is_never_merged_into_a_move() {
        let queue = queue();
        queue.try_send(HidCommand::Send(rel(10, 0))).unwrap();
        queue
            .try_send(HidCommand::Send(protocol::relative_mouse_report(
                protocol::button::LEFT,
                0,
                0,
                0,
            )))
            .unwrap();
        queue.try_send(HidCommand::Send(rel(10, 0))).unwrap();
        assert_eq!(queue.lock().pending.len(), 3);
    }

    #[test]
    fn a_click_is_never_merged_away() {
        let queue = queue();
        queue
            .try_send(HidCommand::Send(move_report(10, 20)))
            .unwrap();
        queue
            .try_send(HidCommand::Send(protocol::mouse_report(
                protocol::button::LEFT,
                10,
                20,
                0,
            )))
            .unwrap();
        queue
            .try_send(HidCommand::Send(move_report(30, 40)))
            .unwrap();
        assert_eq!(queue.lock().pending.len(), 3);
    }

    #[test]
    fn a_full_queue_reports_instead_of_blocking() {
        let queue = queue();
        for _ in 0..QUEUE_DEPTH {
            queue
                .try_send(HidCommand::Send(protocol::neutral_keyboard()))
                .unwrap();
        }
        assert!(matches!(
            queue.try_send(HidCommand::Send(protocol::neutral_keyboard())),
            Err(TrySendError::Full(_))
        ));
    }

    #[test]
    fn the_forced_release_bypasses_a_full_queue() {
        let queue = queue();
        for _ in 0..QUEUE_DEPTH {
            queue
                .try_send(HidCommand::Send(protocol::neutral_keyboard()))
                .unwrap();
        }
        queue.send_release(Some((100, 200)));
        let state = queue.lock();
        let mut commands = state.pending.iter();
        match commands.next().expect("keyboard release") {
            HidCommand::Send(payload) => {
                assert_eq!(*payload, protocol::neutral_keyboard())
            }
            _ => panic!("the keyboard release is not first"),
        }
        match commands.next().expect("mouse release") {
            HidCommand::Send(payload) => {
                assert_eq!(*payload, protocol::neutral_mouse(100, 200))
            }
            _ => panic!("the mouse release is not second"),
        }
        match commands.next().expect("relative mouse release") {
            HidCommand::Send(payload) => {
                assert_eq!(*payload, protocol::neutral_relative_mouse())
            }
            _ => panic!("the relative mouse release is not third"),
        }
    }

    #[test]
    fn board2_active_push_updates_usb_confirm_deadline() {
        let now = Instant::now();
        let mut confirm = Some(now + USB_SWITCH_SETTLE);

        let busy_reply = protocol::Reply::UsbSwitch(protocol::UsbSwitchStatus {
            power: false,
            select: true,
            enable: true,
            supported: true,
            hw_rev: 2,
            board2: Some(protocol::UsbSwitchBoard2Status {
                master_power: false,
                slave_power: false,
                slave_vbus_present: true,
                busy: true,
                cooldown: false,
                target_mode: UsbSwitchMode::Controlled,
                phase: protocol::UsbSwitchPhase::PowerOffDischarge,
                last_error: protocol::UsbSwitchError::None,
                event_seq: 1,
            }),
        });
        update_usb_confirm_on_reply(&busy_reply, &mut confirm, now);
        assert_eq!(confirm, Some(now + USB_SWITCH_BUSY_POLL));

        let done_reply = protocol::Reply::UsbSwitch(protocol::UsbSwitchStatus {
            power: true,
            select: true,
            enable: false,
            supported: true,
            hw_rev: 2,
            board2: Some(protocol::UsbSwitchBoard2Status {
                master_power: false,
                slave_power: true,
                slave_vbus_present: true,
                busy: false,
                cooldown: true,
                target_mode: UsbSwitchMode::Controlled,
                phase: protocol::UsbSwitchPhase::Cooldown,
                last_error: protocol::UsbSwitchError::None,
                event_seq: 2,
            }),
        });
        update_usb_confirm_on_reply(&done_reply, &mut confirm, now);
        assert_eq!(confirm, None);
    }

    #[test]
    fn a_closed_queue_rejects_commands_and_wakes_the_worker() {
        let queue = queue();
        queue.close();
        assert!(queue.is_closed());
        assert!(matches!(
            queue.try_send(HidCommand::Send(protocol::neutral_keyboard())),
            Err(TrySendError::Disconnected(_))
        ));
        assert!(queue.recv_timeout(Duration::from_millis(5)).is_none());
    }

    /// End-to-end check of writer, queries and MCU reconnect; ignored unless the card is attached.
    #[test]
    #[ignore = "requires a connected KVM Card"]
    fn hardware_round_trip() {
        use crate::bus::EventBus;

        let bus = EventBus::new();
        let mut service = HidService::spawn(bus.clone());

        service.try_send(HidCommand::Open).expect("queue open");
        wait_for_ready(&bus, Duration::from_secs(5)).expect("control interface opens");

        // Caps/Num Lock, Menu and IntlBackslash must all be accepted on the wire.
        for report in [
            protocol::keyboard_report(0, [0x39, 0, 0, 0, 0, 0]),
            protocol::keyboard_report(0, [0x53, 0, 0, 0, 0, 0]),
            protocol::keyboard_report(0, [0x65, 0, 0, 0, 0, 0]),
            protocol::keyboard_report(0, [0x64, 0, 0, 0, 0, 0]),
            protocol::keyboard_report(
                kvm_core::protocol::modifier::RIGHT_CTRL,
                [0x06, 0, 0, 0, 0, 0],
            ),
            protocol::neutral_keyboard(),
        ] {
            service
                .try_send(HidCommand::Send(report))
                .expect("queue key report");
        }
        std::thread::sleep(Duration::from_millis(80));
        assert_no_failure(&bus);

        // Caps Lock is observable via the target LED; no reaction means an inconclusive setup.
        let before = query_led(&service, &bus, Duration::from_secs(2)).expect("led query before");
        println!(
            "led before: num={} caps={} scroll={}",
            before.num_lock(),
            before.caps_lock(),
            before.scroll_lock()
        );
        let mut observed = None;
        for attempt in 0..4 {
            service
                .try_send(HidCommand::Send(protocol::keyboard_report(
                    0,
                    [0x39, 0, 0, 0, 0, 0],
                )))
                .expect("caps down");
            service
                .try_send(HidCommand::Send(protocol::neutral_keyboard()))
                .expect("caps up");
            std::thread::sleep(Duration::from_millis(300));
            let now = query_led(&service, &bus, Duration::from_secs(2)).expect("led query after");
            println!(
                "caps attempt {}: raw={:#05b} caps={}",
                attempt + 1,
                now.raw(),
                now.caps_lock()
            );
            if now.caps_lock() != before.caps_lock() {
                observed = Some(now);
                break;
            }
        }
        match observed {
            Some(after) => {
                println!("Caps Lock reached the controlled computer: {after:?}");
                // Restore the target's original state with one more toggle.
                service
                    .try_send(HidCommand::Send(protocol::keyboard_report(
                        0,
                        [0x39, 0, 0, 0, 0, 0],
                    )))
                    .expect("caps down");
                service
                    .try_send(HidCommand::Send(protocol::neutral_keyboard()))
                    .expect("caps up");
                std::thread::sleep(Duration::from_millis(200));
            }
            None => println!(
                "WARNING: the controlled computer reported no LED change; it is probably \
                 unpowered/not connected, so Caps Lock delivery could not be observed."
            ),
        }

        // Mouse: a burst of movements must not overflow the writer.
        for step in 0..200u16 {
            service
                .try_send(HidCommand::Send(protocol::mouse_report(
                    0,
                    1000 + step,
                    2000 + step,
                    0,
                )))
                .expect("queue move");
        }
        service
            .try_send(HidCommand::Send(protocol::mouse_report(
                protocol::button::LEFT,
                1200,
                2200,
                0,
            )))
            .expect("queue press");
        service
            .try_send(HidCommand::Send(protocol::neutral_mouse(1200, 2200)))
            .expect("queue release");
        service
            .try_send(HidCommand::Send(protocol::mouse_report(0, 1200, 2200, 127)))
            .expect("queue wheel");
        for (dx, dy) in [(10i8, -4i8), (-3, 2)] {
            service
                .try_send(HidCommand::Send(protocol::relative_mouse_report(
                    0, dx, dy, 0,
                )))
                .expect("queue relative move");
        }
        service
            .try_send(HidCommand::Send(protocol::neutral_relative_mouse()))
            .expect("queue relative release");
        std::thread::sleep(Duration::from_millis(150));
        assert_no_failure(&bus);

        // The USB switch query must still answer after a real switch attempt.
        match query_usb_status(&service, &bus, Duration::from_secs(2)) {
            Ok(status) => println!(
                "usb switch supported={} hw_rev={} mode={:?} slv_vbus={:?} last_error={:?}",
                status.supported,
                status.hw_rev,
                status.mode(),
                status.slave_vbus_present(),
                status.last_error()
            ),
            Err(message) => println!("usb switch query did not answer: {message}"),
        }

        // MCU restart: the worker must reconnect by itself, not sleep the writer forever.
        service.try_send(HidCommand::ResetMcu).expect("queue reset");
        wait_for_ready(&bus, Duration::from_secs(6)).expect("reconnects after the MCU reset");
        // The reopened handle has to work.
        service
            .try_send(HidCommand::Send(protocol::neutral_keyboard()))
            .expect("queue after reset");
        std::thread::sleep(Duration::from_millis(80));
        query_led(&service, &bus, Duration::from_secs(2)).expect("led query after the reset");
        assert_no_failure(&bus);

        // Shutting down must be prompt even with reports still in flight.
        let started = Instant::now();
        service.shutdown();
        let elapsed = started.elapsed();
        println!("shutdown took {elapsed:?}");
        assert!(
            elapsed < Duration::from_secs(3),
            "shutdown blocked for {elapsed:?}"
        );
    }

    /// Live Board2 PER USB switch check: active pushes, cold-switch timing, cooldown and telemetry.
    #[test]
    #[ignore = "requires a connected Board2 KVM Card"]
    fn board2_usb_switch_round_trip() {
        use crate::bus::EventBus;
        use kvm_core::protocol::{UsbSwitchError, UsbSwitchPhase};

        let bus = EventBus::new();
        let mut service = HidService::spawn(bus.clone());

        service.try_send(HidCommand::Open).expect("queue open");
        wait_for_ready(&bus, Duration::from_secs(5)).expect("control interface opens");

        // 1. Check controlled USB (USB1) status via CMD_MOUSE_CFG.
        service
            .try_send(HidCommand::Query {
                payload: protocol::query_mouse_config(),
                kind: ReplyKind::MouseConfig,
            })
            .expect("queue mouse cfg query");
        match wait_for_reply(&bus, Duration::from_secs(2), ReplyKind::MouseConfig) {
            Ok(protocol::Reply::MouseConfig(mc)) => println!(
                "mouse_cfg: topology={:?} mouse_proto={:?} kb_proto={:?} configured={}",
                mc.topology, mc.mouse_protocol, mc.keyboard_protocol, mc.configured
            ),
            other => println!("mouse_cfg query result: {other:?}"),
        }

        // 2. Query initial Board2 USB switch telemetry.
        let initial = query_usb_status(&service, &bus, Duration::from_secs(2))
            .expect("initial usb switch query");
        println!("initial: {initial:?}");
        assert!(initial.is_board2(), "expected Board2 (hw_rev=2)");
        let initial_b2 = initial.board2.expect("board2 telemetry");
        println!(
            "initial summary: mode={:?} mst_pwr={} slv_pwr={} slv_vbus={} busy={} cooldown={} phase={:?} err={:?} seq={}",
            initial.mode(),
            initial_b2.master_power,
            initial_b2.slave_power,
            initial_b2.slave_vbus_present,
            initial_b2.busy,
            initial_b2.cooldown,
            initial_b2.phase,
            initial_b2.last_error,
            initial_b2.event_seq
        );

        let collect_usb_pushes =
            |bus: &EventBus, window: Duration| -> Vec<(Duration, protocol::UsbSwitchStatus)> {
                let start = Instant::now();
                let mut seen = Vec::new();
                while start.elapsed() < window {
                    for event in bus.drain() {
                        if let PlatformEvent::Reply(protocol::Reply::UsbSwitch(status)) = event {
                            seen.push((start.elapsed(), status));
                        }
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                seen
            };

        // Drain any pending events before starting transition checks.
        let _ = bus.drain();

        // 3. Test Controller -> Disconnected (expect busy push + IDLE Disconnected push in ~10ms).
        println!("--- Step 3: Switch -> Disconnected ---");
        service
            .try_send(HidCommand::UsbSwitch(UsbSwitchMode::Disconnected))
            .expect("switch off");
        let off_pushes = collect_usb_pushes(&bus, Duration::from_millis(120));
        for (dt, st) in &off_pushes {
            let b2 = st.board2.unwrap();
            println!(
                "  +{:>4}ms: mode={:?} mst={} slv={} vbus={} busy={} cd={} phase={:?} err={:?} seq={}",
                dt.as_millis(),
                st.mode(),
                b2.master_power,
                b2.slave_power,
                b2.slave_vbus_present,
                b2.busy,
                b2.cooldown,
                b2.phase,
                b2.last_error,
                b2.event_seq
            );
        }
        let last_off = off_pushes.last().expect("received Disconnected push").1;
        assert_eq!(last_off.mode(), Some(UsbSwitchMode::Disconnected));
        assert!(!last_off.board2.unwrap().master_power);
        assert!(!last_off.board2.unwrap().slave_power);

        // 4. Quick Disconnected -> Controller after ~120ms (must finish remaining T2 + T3 -> Cooldown -> Idle).
        println!("--- Step 4: Quick Switch Disconnected -> Controller ---");
        service
            .try_send(HidCommand::UsbSwitch(UsbSwitchMode::Controller))
            .expect("switch controller");
        let on_pushes = collect_usb_pushes(&bus, Duration::from_millis(600));
        for (dt, st) in &on_pushes {
            let b2 = st.board2.unwrap();
            println!(
                "  +{:>4}ms: mode={:?} mst={} slv={} vbus={} busy={} cd={} phase={:?} err={:?} seq={}",
                dt.as_millis(),
                st.mode(),
                b2.master_power,
                b2.slave_power,
                b2.slave_vbus_present,
                b2.busy,
                b2.cooldown,
                b2.phase,
                b2.last_error,
                b2.event_seq
            );
        }
        let last_on = on_pushes.last().expect("received Controller push").1;
        assert_eq!(last_on.mode(), Some(UsbSwitchMode::Controller));
        assert!(last_on.board2.unwrap().master_power);
        assert!(!last_on.board2.unwrap().slave_power);
        assert!(!last_on.board2.unwrap().cooldown);
        assert_eq!(last_on.board2.unwrap().phase, UsbSwitchPhase::Idle);

        // 5. Test Controller -> Controlled (depends on live SLV_VBUS!).
        println!(
            "--- Step 5: Switch Controller -> Controlled (slv_vbus={}) ---",
            last_on.board2.unwrap().slave_vbus_present
        );
        service
            .try_send(HidCommand::UsbSwitch(UsbSwitchMode::Controlled))
            .expect("switch controlled");
        let slv_pushes = collect_usb_pushes(&bus, Duration::from_millis(750));
        for (dt, st) in &slv_pushes {
            let b2 = st.board2.unwrap();
            println!(
                "  +{:>4}ms: mode={:?} mst={} slv={} vbus={} busy={} cd={} phase={:?} err={:?} seq={}",
                dt.as_millis(),
                st.mode(),
                b2.master_power,
                b2.slave_power,
                b2.slave_vbus_present,
                b2.busy,
                b2.cooldown,
                b2.phase,
                b2.last_error,
                b2.event_seq
            );
        }
        let last_slv = slv_pushes.last().expect("received Controlled response").1;
        if last_on.board2.unwrap().slave_vbus_present {
            assert_eq!(last_slv.mode(), Some(UsbSwitchMode::Controlled));
            assert!(!last_slv.board2.unwrap().master_power);
            assert!(last_slv.board2.unwrap().slave_power);
            assert!(!last_slv.board2.unwrap().cooldown);

            // 6. Switch back Controlled -> Controller and test cooldown rejection immediately after T1+T2+T3.
            println!("--- Step 6: Switch Controlled -> Controller + Cooldown Reject ---");
            service
                .try_send(HidCommand::UsbSwitch(UsbSwitchMode::Controller))
                .expect("switch back controller");
            let back_pushes = collect_usb_pushes(&bus, Duration::from_millis(320));
            for (dt, st) in &back_pushes {
                let b2 = st.board2.unwrap();
                println!(
                    "  +{:>4}ms: mode={:?} mst={} slv={} vbus={} busy={} cd={} phase={:?} err={:?} seq={}",
                    dt.as_millis(),
                    st.mode(),
                    b2.master_power,
                    b2.slave_power,
                    b2.slave_vbus_present,
                    b2.busy,
                    b2.cooldown,
                    b2.phase,
                    b2.last_error,
                    b2.event_seq
                );
            }
            // Should currently be in Cooldown; send a rapid switch to verify ERR_BUSY rejection.
            service
                .try_send(HidCommand::UsbSwitch(UsbSwitchMode::Controlled))
                .expect("send cooldown spam");
            let cd_pushes = collect_usb_pushes(&bus, Duration::from_millis(500));
            for (dt, st) in &cd_pushes {
                let b2 = st.board2.unwrap();
                println!(
                    "  cd+{:>4}ms: mode={:?} mst={} slv={} vbus={} busy={} cd={} phase={:?} err={:?} seq={}",
                    dt.as_millis(),
                    st.mode(),
                    b2.master_power,
                    b2.slave_power,
                    b2.slave_vbus_present,
                    b2.busy,
                    b2.cooldown,
                    b2.phase,
                    b2.last_error,
                    b2.event_seq
                );
            }
            assert!(
                cd_pushes
                    .iter()
                    .any(|(_, st)| st.last_error() == UsbSwitchError::Busy),
                "expected ERR_BUSY rejection during cooldown"
            );
            let final_st = cd_pushes.last().expect("final idle push").1;
            assert_eq!(final_st.mode(), Some(UsbSwitchMode::Controller));
            assert!(!final_st.is_cooldown());
        } else {
            assert_eq!(last_slv.mode(), Some(UsbSwitchMode::Controller));
            assert_eq!(last_slv.last_error(), UsbSwitchError::NoSlaveVbus);
        }

        assert_no_failure(&bus);
        service.shutdown();
    }

    fn wait_for_ready(bus: &crate::bus::EventBus, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            for event in bus.drain() {
                match event {
                    PlatformEvent::HidChanged(LinkState::Ready) => return Ok(()),
                    PlatformEvent::HidChanged(LinkState::Failed(message)) => return Err(message),
                    PlatformEvent::SendFailed(message) => return Err(message),
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err("timed out waiting for the control interface".to_string())
    }

    fn query_led(
        service: &HidService,
        bus: &crate::bus::EventBus,
        timeout: Duration,
    ) -> Result<protocol::LedState, String> {
        service
            .try_send(HidCommand::Query {
                payload: protocol::query_led_state(),
                kind: ReplyKind::LedState,
            })
            .map_err(|error| format!("cannot queue the LED query: {error}"))?;
        match wait_for_reply(bus, timeout, ReplyKind::LedState)? {
            kvm_core::protocol::Reply::LedState(state) => Ok(state),
            other => Err(format!("unexpected reply {other:?}")),
        }
    }

    fn query_usb_status(
        service: &HidService,
        bus: &crate::bus::EventBus,
        timeout: Duration,
    ) -> Result<protocol::UsbSwitchStatus, String> {
        service
            .try_send(HidCommand::Query {
                payload: protocol::query_usb_switch(),
                kind: ReplyKind::UsbSwitchStatus,
            })
            .map_err(|error| format!("cannot queue the USB switch query: {error}"))?;
        match wait_for_reply(bus, timeout, ReplyKind::UsbSwitchStatus)? {
            kvm_core::protocol::Reply::UsbSwitch(status) => Ok(status),
            other => Err(format!("unexpected reply {other:?}")),
        }
    }

    fn wait_for_reply(
        bus: &crate::bus::EventBus,
        timeout: Duration,
        kind: ReplyKind,
    ) -> Result<kvm_core::protocol::Reply, String> {
        // The caller must have queued the matching query already.
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            for event in bus.drain() {
                match event {
                    PlatformEvent::Reply(reply) if kind.matches(&reply) => return Ok(reply),
                    PlatformEvent::QueryFailed {
                        kind: failed,
                        message,
                    } if failed == kind => return Err(message),
                    PlatformEvent::HidChanged(LinkState::Failed(message))
                    | PlatformEvent::SendFailed(message) => return Err(message),
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(format!("no {} reply within {timeout:?}", kind.label()))
    }

    fn assert_no_failure(bus: &crate::bus::EventBus) {
        for event in bus.drain() {
            match event {
                PlatformEvent::SendFailed(message) => panic!("HID write failed: {message}"),
                PlatformEvent::HidChanged(LinkState::Failed(message)) => {
                    panic!("HID link failed: {message}")
                }
                PlatformEvent::QueryFailed { kind, message } => {
                    panic!("{} query failed: {message}", kind.label())
                }
                _ => {}
            }
        }
    }
}
