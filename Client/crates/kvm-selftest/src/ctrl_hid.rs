//! Synchronous controller HID (`413D:2107`, Usage Page `0xFF00`) wrapper for `kvm-selftest`.
//!
//! Handles command transmission, synchronous query/reply matching, active unsolicited status
//! push listening (LED state changes, USB switch state transitions / VBUS loss), MCU reset
//! reconnection, and raw `CMD_PIXEL (5)` GRB frames for WS2812B single-color verification.

use kvm_core::protocol::{
    command, parse_payload, payload_from_input_report, Payload, Reply, UsbSwitchStatus,
    USB_SWITCH_HW_REV,
};

/// Builds a `CMD_PIXEL (5)` payload in the firmware's native `GRB` byte order:
/// `[5, 0, G, R, B, 0, 0, 0, 0, 0]` (see `Firmware/src/board.c` & `Firmware/src/led_fx.c`).
pub const fn pixel_grb_payload(g: u8, r: u8, b: u8) -> Payload {
    Payload::from_array([command::RGB, 0, g, r, b, 0, 0, 0, 0, 0])
}

/// Decoded USB switch status together with the raw `hw_rev` field (`payload[6]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawUsbSwitchReply {
    pub hw_rev: u8,
    pub status: UsbSwitchStatus,
}

/// Parses an input report while preserving `hw_rev` from byte 6 for `CMD_USB_SWITCH` so unsupported
/// hardware revisions report a clear diagnostic error instead of a generic unexpected-field error.
pub fn parse_controller_report(raw: &[u8]) -> Result<(Reply, Option<u8>), String> {
    let payload = payload_from_input_report(raw)
        .ok_or_else(|| format!("Invalid/short HID reply ({} bytes)", raw.len()))?;
    let hw_rev = if payload[0] == command::USB_SWITCH {
        Some(payload[6])
    } else {
        None
    };
    if payload[0] == command::USB_SWITCH && payload[6] != USB_SWITCH_HW_REV {
        return Err(format!(
            "Unsupported USB switch hw_rev={} (expected HW Rev {USB_SWITCH_HW_REV})",
            payload[6]
        ));
    }
    let reply = parse_payload(&payload).map_err(|err| format!("Malformed HID reply: {err}"))?;
    Ok((reply, hw_rev))
}

#[cfg(windows)]
mod win {
    use std::thread;
    use std::time::{Duration, Instant};

    use hidapi::{HidApi, HidDevice};
    use kvm_core::protocol::{
        self, LedState, MouseConfigFlags, MouseConfigStatus, MouseTopology, Payload, Reply,
        UsbSwitchMode, UsbSwitchPhase, UsbSwitchStatus, CONTROLLER_PRODUCT_ID, CONTROL_USAGE_PAGE,
        COORD_MAX, VENDOR_ID,
    };

    use super::{parse_controller_report, pixel_grb_payload, RawUsbSwitchReply};

    const STALE_DRAIN_LIMIT: usize = 128;

    /// Active handle to the `413D:2107` vendor-defined HID controller interface.
    pub struct CtrlHid {
        device: HidDevice,
        pub product_name: String,
    }

    impl CtrlHid {
        /// Opens the `413D:2107` controller HID interface (`usage_page == 0xFF00`).
        pub fn open() -> Result<Self, String> {
            let api = HidApi::new().map_err(|err| format!("hidapi init failed: {err}"))?;
            let info = api
                .device_list()
                .find(|d| {
                    d.vendor_id() == VENDOR_ID
                        && d.product_id() == CONTROLLER_PRODUCT_ID
                        && d.usage_page() == CONTROL_USAGE_PAGE
                })
                .ok_or_else(|| {
                    "Controller HID 413D:2107 (usage_page 0xFF00) not found — make sure usb-kvm-card.exe / WebHID is closed"
                        .to_string()
                })?;

            let product_name = info.product_string().unwrap_or_default().trim().to_string();
            let device = info.open_device(&api).map_err(|err| {
                format!(
                    "Failed to open controller HID 413D:2107 (may be in use by another app): {err}"
                )
            })?;
            let ctrl = Self {
                device,
                product_name,
            };
            ctrl.drain_stale();
            Ok(ctrl)
        }

        /// Drains any buffered stale input reports so subsequent queries never match old replies.
        pub fn drain_stale(&self) {
            let mut buf = [0u8; 64];
            for _ in 0..STALE_DRAIN_LIMIT {
                match self.device.read_timeout(&mut buf, 0) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        }

        /// Sends a 10-byte KVM protocol command payload.
        pub fn send(&self, payload: Payload) -> Result<(), String> {
            let wire = payload.for_hidapi_write();
            self.device
                .write(&wire)
                .map_err(|err| format!("HID write ({payload}) failed: {err}"))?;
            Ok(())
        }

        /// Sends a raw WS2812B `CMD_PIXEL (5)` frame in firmware `GRB` byte order.
        pub fn send_pixel_grb(&self, g: u8, r: u8, b: u8) -> Result<(), String> {
            self.send(pixel_grb_payload(g, r, b))
        }

        /// Sends neutral keyboard, absolute mouse, and relative mouse release reports.
        pub fn send_neutral_release(&self) {
            let _ = self.send(protocol::neutral_keyboard());
            let _ = self.send(protocol::neutral_mouse(COORD_MAX / 2, COORD_MAX / 2));
            let _ = self.send(protocol::neutral_relative_mouse());
        }

        /// Reads one incoming HID reply within `timeout`, returning `Ok(None)` on timeout.
        pub fn read_reply(&self, timeout: Duration) -> Result<Option<(Reply, Option<u8>)>, String> {
            let mut buf = [0u8; 64];
            let ms = timeout.as_millis().clamp(0, i32::MAX as u128) as i32;
            let len = self
                .device
                .read_timeout(&mut buf, ms)
                .map_err(|err| format!("HID read failed: {err}"))?;
            if len == 0 {
                return Ok(None);
            }
            parse_controller_report(&buf[..len]).map(Some)
        }

        /// Waits until an incoming reply satisfies `predicate`, or fails on timeout.
        pub fn wait_for_reply<T, F>(&self, timeout: Duration, mut matcher: F) -> Result<T, String>
        where
            F: FnMut(Reply, Option<u8>) -> Option<T>,
        {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let slice = remaining.min(Duration::from_millis(50));
                if let Some((reply, hw_rev)) = self.read_reply(slice)? {
                    if let Some(matched) = matcher(reply, hw_rev) {
                        return Ok(matched);
                    }
                }
            }
            Err(format!("Timed out after {timeout:?} waiting for HID reply"))
        }

        /// Queries `CMD_MOUSE_CFG` synchronously.
        pub fn query_mouse_config(&self, timeout: Duration) -> Result<MouseConfigStatus, String> {
            self.drain_stale();
            self.send(protocol::query_mouse_config())?;
            self.wait_for_reply(timeout, |reply, _| match reply {
                Reply::MouseConfig(status) => Some(status),
                _ => None,
            })
        }

        /// Sends `CMD_MOUSE_CFG(SET)` and returns the immediate status reply.
        pub fn set_mouse_config(
            &self,
            topology: MouseTopology,
            flags: MouseConfigFlags,
            timeout: Duration,
        ) -> Result<MouseConfigStatus, String> {
            self.drain_stale();
            self.send(protocol::set_mouse_config(topology, flags))?;
            self.wait_for_reply(timeout, |reply, _| match reply {
                Reply::MouseConfig(status) => Some(status),
                _ => None,
            })
        }

        /// Queries `CMD_KEYBOARD_LEDS` synchronously.
        pub fn query_led_state(&self, timeout: Duration) -> Result<LedState, String> {
            self.drain_stale();
            self.send(protocol::query_led_state())?;
            self.wait_for_reply(timeout, |reply, _| match reply {
                Reply::LedState(leds) => Some(leds),
                _ => None,
            })
        }

        /// Queries `CMD_USB_SWITCH` telemetry including raw `hw_rev`.
        pub fn query_usb_switch(&self, timeout: Duration) -> Result<RawUsbSwitchReply, String> {
            self.drain_stale();
            self.send(protocol::query_usb_switch())?;
            self.wait_for_reply(timeout, |reply, hw_rev| match reply {
                Reply::UsbSwitch(status) => Some(RawUsbSwitchReply {
                    hw_rev: hw_rev.unwrap_or(0),
                    status,
                }),
                _ => None,
            })
        }

        /// Sends `CMD_USB_SWITCH(mode)` and waits for the HW Rev 2 cold-switch state machine to
        /// reach `phase == Idle && !busy && !cooldown` (listening to active pushes + polling).
        pub fn switch_usb_and_wait_idle(
            &self,
            mode: UsbSwitchMode,
            timeout: Duration,
        ) -> Result<UsbSwitchStatus, String> {
            self.drain_stale();
            self.send(protocol::usb_switch(mode))?;
            let deadline = Instant::now() + timeout;
            let mut next_poll = Instant::now() + Duration::from_millis(250);
            let mut last_status: Option<UsbSwitchStatus> = None;

            while Instant::now() < deadline {
                if let Some((Reply::UsbSwitch(status), _)) =
                    self.read_reply(Duration::from_millis(40))?
                {
                    last_status = Some(status);
                    if status.phase == UsbSwitchPhase::Idle && !status.busy && !status.cooldown {
                        return Ok(status);
                    }
                }
                if Instant::now() >= next_poll {
                    let _ = self.send(protocol::query_usb_switch());
                    next_poll = Instant::now() + Duration::from_millis(120);
                }
            }
            Err(format!(
                "USB switch to {:?} did not settle to Idle within {timeout:?} (last={last_status:?})",
                mode
            ))
        }

        /// Sends `CMD_RESET (4)`, drops this handle, and waits for `413D:2107` to re-enumerate.
        pub fn reset_mcu_and_reconnect(self, timeout: Duration) -> Result<Self, String> {
            self.send(protocol::mcu_reset())?;
            drop(self);

            // Give the MCU time to disconnect from USB before attempting to reopen.
            thread::sleep(Duration::from_millis(350));
            let deadline = Instant::now() + timeout;
            let mut last_err = String::from("controller did not re-enumerate");
            while Instant::now() < deadline {
                match Self::open() {
                    Ok(reopened) => return Ok(reopened),
                    Err(err) => {
                        last_err = err;
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            }
            Err(format!(
                "Controller 413D:2107 failed to reconnect after MCU reset within {timeout:?}: {last_err}"
            ))
        }
    }
}

#[cfg(windows)]
pub use win::CtrlHid;

#[cfg(test)]
mod tests {
    use super::*;
    use kvm_core::protocol::{UsbSwitchError, UsbSwitchMode, UsbSwitchPhase};

    #[test]
    fn pixel_payload_uses_firmware_grb_byte_order() {
        // Red: G=0, R=0x28, B=0
        assert_eq!(
            pixel_grb_payload(0x00, 0x28, 0x00).as_bytes(),
            &[5, 0, 0x00, 0x28, 0x00, 0, 0, 0, 0, 0]
        );
        // Green: G=0x28, R=0, B=0
        assert_eq!(
            pixel_grb_payload(0x28, 0x00, 0x00).as_bytes(),
            &[5, 0, 0x28, 0x00, 0x00, 0, 0, 0, 0, 0]
        );
        // Blue: G=0, R=0, B=0x28
        assert_eq!(
            pixel_grb_payload(0x00, 0x00, 0x28).as_bytes(),
            &[5, 0, 0x00, 0x00, 0x28, 0, 0, 0, 0, 0]
        );
        // White: G=0x20, R=0x20, B=0x20
        assert_eq!(
            pixel_grb_payload(0x20, 0x20, 0x20).as_bytes(),
            &[5, 0, 0x20, 0x20, 0x20, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn parse_controller_report_checks_hw_rev() {
        let valid = [6u8, 0, 3, 1, 0, 0, USB_SWITCH_HW_REV, 0x05, 0x01, 0x10];
        let (reply, hw_rev) = parse_controller_report(&valid).expect("valid HW Rev 2 reply");
        assert_eq!(hw_rev, Some(USB_SWITCH_HW_REV));
        match reply {
            Reply::UsbSwitch(status) => {
                assert!(status.power);
                assert!(status.master_power);
                assert!(status.slave_vbus_present);
                assert_eq!(status.target_mode, UsbSwitchMode::Controller);
                assert_eq!(status.phase, UsbSwitchPhase::Idle);
                assert_eq!(status.last_error, UsbSwitchError::None);
            }
            other => panic!("unexpected reply {other:?}"),
        }

        let wrong_rev = [6u8, 0, 3, 1, 0, 0, 1, 0x05, 0x01, 0x10];
        let err = parse_controller_report(&wrong_rev).expect_err("unsupported hw_rev must fail");
        assert!(err.contains("hw_rev=1"));
    }
}
