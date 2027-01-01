//! Stage 3 (`T06` & `T07`): Dual-port HID keyboard, LED `SET_REPORT`, absolute mouse, and
//! relative mouse loopback verified via Windows Raw Input (`WM_INPUT`) filtered strictly to
//! `VID_413D&PID_2108` over a centered safe target window on the primary monitor.

use serde::Serialize;

/// Metrics for `T06` (keyboard F20/F24 make/break + bidirectional Scroll Lock LED loopback).
#[derive(Debug, Clone, Serialize)]
pub struct KeyboardLoopbackMetrics {
    pub f20_make_break_ok: bool,
    pub f24_make_break_ok: bool,
    pub initial_scroll_lock: bool,
    pub scroll_lock_toggled_ok: bool,
    pub scroll_lock_restored_ok: bool,
}

/// Metrics for `T07` (absolute pointer, relative motion, wheel, and left-click loopback).
#[derive(Debug, Clone, Serialize)]
pub struct MouseLoopbackMetrics {
    pub abs_center_ok: bool,
    pub abs_offset_ok: bool,
    pub abs_error_pct: f64,
    pub rel_pos_delta: (i32, i32),
    pub rel_neg_delta: (i32, i32),
    pub wheel_pos_delta: i32,
    pub wheel_neg_delta: i32,
    pub left_click_down_up_ok: bool,
}

/// Returns true if a Windows Raw Input device name belongs to our controlled HID `413D:2108`.
pub fn is_controlled_hid_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.contains("VID_413D") && upper.contains("PID_2108")
}

/// Converts a firmware absolute coordinate (`0..=32767`) into the expected Windows Raw Input
/// normalized coordinate (`0..=65535`) and returns the percentage error (`0.0..=100.0`).
pub fn absolute_coord_error_pct(fw_coord: u16, win_raw_coord: i32) -> f64 {
    let expected = (f64::from(fw_coord) / 32_767.0) * 65_535.0;
    ((f64::from(win_raw_coord) - expected).abs() / 65_535.0) * 100.0
}

#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStringExt;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use kvm_core::protocol::{self, button, MouseConfigFlags, MouseTopology, Reply};
    use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect, SetBkMode,
        SetTextColor, DT_CENTER, DT_VCENTER, DT_WORDBREAK, PAINTSTRUCT, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, GetRawInputDeviceInfoW, RegisterRawInputDevices, HRAWINPUT, RAWINPUT,
        RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RIDI_DEVICENAME, RID_INPUT,
        RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetMessageW, GetSystemMetrics, GetWindowLongPtrW, PostMessageW, PostQuitMessage,
        RegisterClassW, SetForegroundWindow, SetWindowLongPtrW, TranslateMessage, CREATESTRUCTW,
        CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, RI_KEY_BREAK, RI_MOUSE_LEFT_BUTTON_DOWN,
        RI_MOUSE_LEFT_BUTTON_UP, RI_MOUSE_WHEEL, SM_CXSCREEN, SM_CYSCREEN, WM_APP, WM_DESTROY,
        WM_INPUT, WM_NCCREATE, WM_PAINT, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_EX_TOPMOST,
        WS_VISIBLE,
    };

    use crate::ctrl_hid::CtrlHid;

    use super::{
        absolute_coord_error_pct, is_controlled_hid_device_name, KeyboardLoopbackMetrics,
        MouseLoopbackMetrics,
    };

    const WM_TARGET_CLOSE: u32 = WM_APP + 10;
    const MOUSE_MOVE_ABSOLUTE: u16 = 0x0001;

    // HID Keyboard Usage IDs (USB HID Usage Tables 1.12, Page 0x07)
    const HID_USAGE_SCROLL_LOCK: u8 = 0x47;
    const HID_USAGE_F20: u8 = 0x6F;
    const HID_USAGE_F24: u8 = 0x73;

    // Windows Virtual-Key Codes
    const VK_F20: u16 = 0x83;
    const VK_F24: u16 = 0x87;

    #[derive(Debug, Clone)]
    enum ControlledRawEvent {
        Key {
            vkey: u16,
            is_break: bool,
        },
        MouseAbs {
            x: i32,
            y: i32,
        },
        MouseRel {
            dx: i32,
            dy: i32,
            button_flags: u16,
            wheel_delta: i16,
        },
    }

    struct TargetThreadCtx {
        tx: mpsc::Sender<ControlledRawEvent>,
        device_cache: HashMap<isize, bool>,
    }

    impl TargetThreadCtx {
        fn is_target_device(&mut self, handle: HANDLE) -> bool {
            let key = handle as isize;
            if let Some(&cached) = self.device_cache.get(&key) {
                return cached;
            }
            let mut chars = 0u32;
            unsafe {
                GetRawInputDeviceInfoW(handle, RIDI_DEVICENAME, ptr::null_mut(), &mut chars);
            }
            let matched = if chars > 0 && chars < 4096 {
                let mut buf = vec![0u16; chars as usize];
                let res = unsafe {
                    GetRawInputDeviceInfoW(
                        handle,
                        RIDI_DEVICENAME,
                        buf.as_mut_ptr().cast(),
                        &mut chars,
                    )
                };
                if res != u32::MAX {
                    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    let name = OsString::from_wide(&buf[..len])
                        .to_string_lossy()
                        .into_owned();
                    is_controlled_hid_device_name(&name)
                } else {
                    false
                }
            } else {
                false
            };
            self.device_cache.insert(key, matched);
            matched
        }
    }

    unsafe extern "system" fn target_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCCREATE => {
                let cs = &*(lparam as *const CREATESTRUCTW);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
                1
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_null() {
                    let mut rc = RECT {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    GetClientRect(hwnd, &mut rc);
                    let brush = CreateSolidBrush(0x002B_221C);
                    FillRect(hdc, &rc, brush);
                    DeleteObject(brush.cast());
                    SetBkMode(hdc, TRANSPARENT as i32);
                    SetTextColor(hdc, 0x00F0_F0F0);
                    let mut text: Vec<u16> =
                        "USB-KVM-Card Selftest Safe Target\r\nTesting 413D:2108 Keyboard & Mouse...\r\nPlease do not move mouse or press keys."
                            .encode_utf16()
                            .collect();
                    DrawTextW(
                        hdc,
                        text.as_mut_ptr(),
                        text.len() as i32,
                        &mut rc,
                        DT_CENTER | DT_VCENTER | DT_WORDBREAK,
                    );
                    EndPaint(hwnd, &ps);
                }
                0
            }
            WM_INPUT => {
                let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TargetThreadCtx;
                if !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    let mut size = 0u32;
                    let header_size = size_of::<RAWINPUTHEADER>() as u32;
                    GetRawInputData(
                        lparam as HRAWINPUT,
                        RID_INPUT,
                        ptr::null_mut(),
                        &mut size,
                        header_size,
                    );
                    if size > 0 && size <= 4096 {
                        let mut raw_buf = vec![0u8; size as usize];
                        let copied = GetRawInputData(
                            lparam as HRAWINPUT,
                            RID_INPUT,
                            raw_buf.as_mut_ptr().cast(),
                            &mut size,
                            header_size,
                        );
                        if copied != u32::MAX && (copied as usize) >= size_of::<RAWINPUTHEADER>() {
                            let raw = ptr::read_unaligned(raw_buf.as_ptr().cast::<RAWINPUT>());
                            if ctx.is_target_device(raw.header.hDevice) {
                                if raw.header.dwType == RIM_TYPEKEYBOARD {
                                    let kb = raw.data.keyboard;
                                    let is_break = (kb.Flags & (RI_KEY_BREAK as u16)) != 0;
                                    let _ = ctx.tx.send(ControlledRawEvent::Key {
                                        vkey: kb.VKey,
                                        is_break,
                                    });
                                } else if raw.header.dwType == RIM_TYPEMOUSE {
                                    let m = raw.data.mouse;
                                    let is_abs = (m.usFlags & MOUSE_MOVE_ABSOLUTE) != 0;
                                    let btn_flags = m.Anonymous.Anonymous.usButtonFlags;
                                    let wheel_delta = m.Anonymous.Anonymous.usButtonData as i16;
                                    if is_abs {
                                        let _ = ctx.tx.send(ControlledRawEvent::MouseAbs {
                                            x: m.lLastX,
                                            y: m.lLastY,
                                        });
                                    } else {
                                        let _ = ctx.tx.send(ControlledRawEvent::MouseRel {
                                            dx: m.lLastX,
                                            dy: m.lLastY,
                                            button_flags: btn_flags,
                                            wheel_delta,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                0
            }
            WM_TARGET_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    struct SafeTargetWindow {
        hwnd: isize,
        rx: mpsc::Receiver<ControlledRawEvent>,
        thread: Option<JoinHandle<()>>,
    }

    impl SafeTargetWindow {
        fn spawn() -> Result<Self, String> {
            let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
            let (ev_tx, ev_rx) = mpsc::channel::<ControlledRawEvent>();

            let handle = thread::Builder::new()
                .name("kvm-selftest-rawinput".to_string())
                .spawn(move || {
                    let class_name: Vec<u16> = "KvmSelftestRawTarget\0".encode_utf16().collect();
                    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
                    let wc = WNDCLASSW {
                        style: CS_HREDRAW | CS_VREDRAW,
                        lpfnWndProc: Some(target_wnd_proc),
                        cbClsExtra: 0,
                        cbWndExtra: 0,
                        hInstance: hinstance,
                        hIcon: ptr::null_mut(),
                        hCursor: ptr::null_mut(),
                        hbrBackground: ptr::null_mut(),
                        lpszMenuName: ptr::null(),
                        lpszClassName: class_name.as_ptr(),
                    };
                    unsafe { RegisterClassW(&wc) };

                    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
                    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
                    let win_w = 600;
                    let win_h = 400;
                    let x = (screen_w - win_w) / 2;
                    let y = (screen_h - win_h) / 2;

                    let mut ctx = Box::new(TargetThreadCtx {
                        tx: ev_tx,
                        device_cache: HashMap::new(),
                    });
                    let ctx_raw: *mut TargetThreadCtx = &mut *ctx;

                    let title: Vec<u16> = "KVM Selftest Safe Target\0".encode_utf16().collect();
                    let hwnd = unsafe {
                        CreateWindowExW(
                            WS_EX_TOPMOST,
                            class_name.as_ptr(),
                            title.as_ptr(),
                            WS_CAPTION | WS_BORDER | WS_VISIBLE,
                            x,
                            y,
                            win_w,
                            win_h,
                            ptr::null_mut(),
                            ptr::null_mut(),
                            hinstance,
                            ctx_raw.cast(),
                        )
                    };
                    if hwnd.is_null() {
                        let _ = ready_tx.send(Err(format!(
                            "CreateWindowExW for HID safe target failed: {}",
                            std::io::Error::last_os_error()
                        )));
                        return;
                    }

                    let devices = [
                        RAWINPUTDEVICE {
                            usUsagePage: 0x01,
                            usUsage: 0x06, // Keyboard
                            dwFlags: RIDEV_INPUTSINK,
                            hwndTarget: hwnd,
                        },
                        RAWINPUTDEVICE {
                            usUsagePage: 0x01,
                            usUsage: 0x02, // Mouse
                            dwFlags: RIDEV_INPUTSINK,
                            hwndTarget: hwnd,
                        },
                    ];
                    let reg_ok = unsafe {
                        RegisterRawInputDevices(
                            devices.as_ptr(),
                            devices.len() as u32,
                            size_of::<RAWINPUTDEVICE>() as u32,
                        )
                    };
                    if reg_ok == 0 {
                        unsafe { DestroyWindow(hwnd) };
                        let _ = ready_tx.send(Err(format!(
                            "RegisterRawInputDevices failed: {}",
                            std::io::Error::last_os_error()
                        )));
                        return;
                    }
                    unsafe {
                        SetForegroundWindow(hwnd);
                    }
                    let _ = ready_tx.send(Ok(hwnd as isize));

                    let mut msg = unsafe { zeroed() };
                    while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
                        unsafe {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                    drop(ctx);
                })
                .map_err(|e| format!("Failed to spawn HID raw-input thread: {e}"))?;

            match ready_rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(hwnd)) => Ok(Self {
                    hwnd,
                    rx: ev_rx,
                    thread: Some(handle),
                }),
                Ok(Err(err)) => {
                    let _ = handle.join();
                    Err(err)
                }
                Err(_) => Err("Timed out creating HID safe target window".to_string()),
            }
        }

        fn drain(&self) {
            while self.rx.try_recv().is_ok() {}
        }

        fn collect_until<F>(&self, timeout: Duration, mut done: F) -> bool
        where
            F: FnMut(&ControlledRawEvent) -> bool,
        {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                let rem = deadline.saturating_duration_since(Instant::now());
                match self.rx.recv_timeout(rem.min(Duration::from_millis(30))) {
                    Ok(ev) => {
                        if done(&ev) {
                            return true;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            false
        }
    }

    impl Drop for SafeTargetWindow {
        fn drop(&mut self) {
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_TARGET_CLOSE, 0, 0);
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    fn ensure_dual_topology(ctrl: &CtrlHid) -> Result<(), String> {
        let status = ctrl.query_mouse_config(Duration::from_millis(500))?;
        if status.topology == MouseTopology::Dual && status.configured {
            return Ok(());
        }
        ctrl.set_mouse_config(
            MouseTopology::Dual,
            MouseConfigFlags::for_set(false, false),
            Duration::from_millis(500),
        )?;
        // Wait for controlled side 413D:2108 to re-enumerate in Dual topology.
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            thread::sleep(Duration::from_millis(120));
            if let Ok(st) = ctrl.query_mouse_config(Duration::from_millis(300)) {
                if st.topology == MouseTopology::Dual && st.configured {
                    thread::sleep(Duration::from_millis(250));
                    return Ok(());
                }
            }
        }
        Err("Controlled side 413D:2108 did not settle into Dual topology within 3 s".to_string())
    }

    pub type KeyboardResult =
        Result<KeyboardLoopbackMetrics, (String, Option<KeyboardLoopbackMetrics>)>;
    pub type MouseResult = Result<MouseLoopbackMetrics, (String, Option<MouseLoopbackMetrics>)>;

    /// Runs `T06` (keyboard F20/F24 + Scroll Lock LED) and `T07` (abs/rel mouse + wheel + click).
    ///
    /// `scroll_lock_dirty` is updated atomically while Scroll Lock is toggled so the global Ctrl+C
    /// handler can restore the host Scroll Lock state on interruption.
    pub fn run_hid_loopback(
        ctrl: &CtrlHid,
        scroll_lock_dirty: &Arc<AtomicBool>,
    ) -> (KeyboardResult, MouseResult) {
        if let Err(err) = ensure_dual_topology(ctrl) {
            return (Err((err.clone(), None)), Err((err, None)));
        }

        let target = match SafeTargetWindow::spawn() {
            Ok(win) => win,
            Err(err) => return (Err((err.clone(), None)), Err((err, None))),
        };
        thread::sleep(Duration::from_millis(150));

        // --- T06: Keyboard F20 / F24 + Scroll Lock LED bidirectional loopback ---
        let t06 = run_keyboard_and_led(ctrl, &target, scroll_lock_dirty);

        // --- T07: Absolute mouse + Relative mouse + Wheel + Left Click ---
        let t07 = run_mouse_loopback(ctrl, &target);

        ctrl.send_neutral_release();
        drop(target);
        (t06, t07)
    }

    fn test_single_key(
        ctrl: &CtrlHid,
        target: &SafeTargetWindow,
        hid_usage: u8,
        expected_vk: u16,
    ) -> Result<bool, String> {
        target.drain();
        ctrl.send(protocol::keyboard_report(0, [hid_usage, 0, 0, 0, 0, 0]))?;
        thread::sleep(Duration::from_millis(25));
        ctrl.send(protocol::neutral_keyboard())?;

        let mut got_make = false;
        let mut got_break = false;
        let ok = target.collect_until(Duration::from_millis(300), |ev| {
            if let ControlledRawEvent::Key { vkey, is_break } = *ev {
                if vkey == expected_vk {
                    if is_break {
                        got_break = true;
                    } else {
                        got_make = true;
                    }
                }
            }
            got_make && got_break
        });
        Ok(ok)
    }

    fn wait_scroll_lock_state(
        ctrl: &CtrlHid,
        expected: bool,
        timeout: Duration,
    ) -> Result<bool, String> {
        let deadline = Instant::now() + timeout;
        let mut polled_once = false;
        while Instant::now() < deadline {
            if let Some((Reply::LedState(leds), _)) = ctrl.read_reply(Duration::from_millis(40))? {
                if leds.scroll_lock() == expected {
                    return Ok(true);
                }
            }
            if !polled_once
                && deadline.saturating_duration_since(Instant::now()) < Duration::from_millis(150)
            {
                polled_once = true;
                let _ = ctrl.send(protocol::query_led_state());
            }
        }
        Ok(false)
    }

    fn run_keyboard_and_led(
        ctrl: &CtrlHid,
        target: &SafeTargetWindow,
        scroll_lock_dirty: &Arc<AtomicBool>,
    ) -> Result<KeyboardLoopbackMetrics, (String, Option<KeyboardLoopbackMetrics>)> {
        let f20_ok = test_single_key(ctrl, target, HID_USAGE_F20, VK_F20).map_err(|e| (e, None))?;
        let f24_ok = test_single_key(ctrl, target, HID_USAGE_F24, VK_F24).map_err(|e| (e, None))?;

        let initial_leds = ctrl
            .query_led_state(Duration::from_millis(500))
            .map_err(|e| (format!("Initial LED state query failed: {e}"), None))?;
        let initial_scroll = initial_leds.scroll_lock();

        // Toggle Scroll Lock ON/OFF and wait for active CMD_KEYBOARD_LEDS push.
        ctrl.drain_stale();
        scroll_lock_dirty.store(true, Ordering::SeqCst);
        let send_scroll = || -> Result<(), String> {
            ctrl.send(protocol::keyboard_report(
                0,
                [HID_USAGE_SCROLL_LOCK, 0, 0, 0, 0, 0],
            ))?;
            thread::sleep(Duration::from_millis(35));
            ctrl.send(protocol::neutral_keyboard())
        };

        let toggled_ok = match send_scroll() {
            Ok(()) => wait_scroll_lock_state(ctrl, !initial_scroll, Duration::from_millis(500))
                .unwrap_or(false),
            Err(_) => false,
        };

        // Always restore Scroll Lock back to its initial state.
        let restored_ok = if toggled_ok {
            ctrl.drain_stale();
            match send_scroll() {
                Ok(()) => {
                    let ok =
                        wait_scroll_lock_state(ctrl, initial_scroll, Duration::from_millis(500))
                            .unwrap_or(false);
                    scroll_lock_dirty.store(false, Ordering::SeqCst);
                    ok
                }
                Err(_) => false,
            }
        } else {
            // Check whether host state actually flipped even if push was missed.
            let current = ctrl
                .query_led_state(Duration::from_millis(300))
                .map(|l| l.scroll_lock())
                .unwrap_or(initial_scroll);
            if current != initial_scroll {
                let _ = send_scroll();
            }
            scroll_lock_dirty.store(false, Ordering::SeqCst);
            false
        };

        let metrics = KeyboardLoopbackMetrics {
            f20_make_break_ok: f20_ok,
            f24_make_break_ok: f24_ok,
            initial_scroll_lock: initial_scroll,
            scroll_lock_toggled_ok: toggled_ok,
            scroll_lock_restored_ok: restored_ok,
        };

        let mut errs = Vec::new();
        if !f20_ok {
            errs.push("F20 (0x6F) make/break not received from 413D:2108".to_string());
        }
        if !f24_ok {
            errs.push("F24 (0x73) make/break not received from 413D:2108".to_string());
        }
        if !toggled_ok {
            errs.push(
                "Scroll Lock did not trigger CMD_KEYBOARD_LEDS flip within 500 ms".to_string(),
            );
        }
        if !restored_ok {
            errs.push("Scroll Lock LED did not restore to initial state within 500 ms".to_string());
        }

        if errs.is_empty() {
            Ok(metrics)
        } else {
            Err((errs.join("; "), Some(metrics)))
        }
    }

    fn run_mouse_loopback(
        ctrl: &CtrlHid,
        target: &SafeTargetWindow,
    ) -> Result<MouseLoopbackMetrics, (String, Option<MouseLoopbackMetrics>)> {
        let mut errs = Vec::new();
        let mut max_abs_err = 0.0f64;

        // 1. Absolute mouse to center (16384, 16384)
        target.drain();
        ctrl.send(protocol::mouse_report(0, 16_384, 16_384, 0))
            .map_err(|e| (e, None))?;
        let mut abs_center_ok = false;
        target.collect_until(Duration::from_millis(300), |ev| {
            if let ControlledRawEvent::MouseAbs { x, y } = *ev {
                let ex = absolute_coord_error_pct(16_384, x);
                let ey = absolute_coord_error_pct(16_384, y);
                let err = ex.max(ey);
                max_abs_err = max_abs_err.max(err);
                if err <= 1.0 {
                    abs_center_ok = true;
                    return true;
                }
            }
            false
        });
        if !abs_center_ok {
            errs.push(
                "Absolute mouse center (16384,16384) not received within 1% tolerance".to_string(),
            );
        }

        // 2. Absolute mouse to offset (18000, 17500)
        target.drain();
        ctrl.send(protocol::mouse_report(0, 18_000, 17_500, 0))
            .map_err(|e| (e, None))?;
        let mut abs_offset_ok = false;
        target.collect_until(Duration::from_millis(300), |ev| {
            if let ControlledRawEvent::MouseAbs { x, y } = *ev {
                let ex = absolute_coord_error_pct(18_000, x);
                let ey = absolute_coord_error_pct(17_500, y);
                let err = ex.max(ey);
                max_abs_err = max_abs_err.max(err);
                if err <= 1.0 {
                    abs_offset_ok = true;
                    return true;
                }
            }
            false
        });
        if !abs_offset_ok {
            errs.push(
                "Absolute mouse offset (18000,17500) not received within 1% tolerance".to_string(),
            );
        }

        // Return cursor squarely to the center of the safe target window before relative & click tests.
        let _ = ctrl.send(protocol::mouse_report(0, 16_384, 16_384, 0));
        thread::sleep(Duration::from_millis(30));

        // 3. Relative move (+20, +10)
        target.drain();
        ctrl.send(protocol::relative_mouse_report(0, 20, 10, 0))
            .map_err(|e| (e, None))?;
        let (mut pos_dx, mut pos_dy) = (0i32, 0i32);
        target.collect_until(Duration::from_millis(300), |ev| {
            if let ControlledRawEvent::MouseRel { dx, dy, .. } = *ev {
                pos_dx += dx;
                pos_dy += dy;
                return pos_dx == 20 && pos_dy == 10;
            }
            false
        });
        if (pos_dx, pos_dy) != (20, 10) {
            errs.push(format!(
                "Relative move (+20,+10) mismatch: got ({pos_dx},{pos_dy})"
            ));
        }

        // 4. Relative move (-20, -10)
        target.drain();
        ctrl.send(protocol::relative_mouse_report(0, -20, -10, 0))
            .map_err(|e| (e, None))?;
        let (mut neg_dx, mut neg_dy) = (0i32, 0i32);
        target.collect_until(Duration::from_millis(300), |ev| {
            if let ControlledRawEvent::MouseRel { dx, dy, .. } = *ev {
                neg_dx += dx;
                neg_dy += dy;
                return neg_dx == -20 && neg_dy == -10;
            }
            false
        });
        if (neg_dx, neg_dy) != (-20, -10) {
            errs.push(format!(
                "Relative move (-20,-10) mismatch: got ({neg_dx},{neg_dy})"
            ));
        }

        // 5. Scroll wheel +1 (+120) and -1 (-120)
        target.drain();
        ctrl.send(protocol::relative_mouse_report(0, 0, 0, 1))
            .map_err(|e| (e, None))?;
        let mut wheel_pos = 0i32;
        target.collect_until(Duration::from_millis(300), |ev| {
            if let ControlledRawEvent::MouseRel {
                button_flags,
                wheel_delta,
                ..
            } = *ev
            {
                if (button_flags & (RI_MOUSE_WHEEL as u16)) != 0 {
                    wheel_pos += i32::from(wheel_delta);
                    return wheel_pos == 120;
                }
            }
            false
        });
        if wheel_pos != 120 {
            errs.push(format!("Wheel +1 mismatch: got {wheel_pos}, expected +120"));
        }

        target.drain();
        ctrl.send(protocol::relative_mouse_report(0, 0, 0, -1))
            .map_err(|e| (e, None))?;
        let mut wheel_neg = 0i32;
        target.collect_until(Duration::from_millis(300), |ev| {
            if let ControlledRawEvent::MouseRel {
                button_flags,
                wheel_delta,
                ..
            } = *ev
            {
                if (button_flags & (RI_MOUSE_WHEEL as u16)) != 0 {
                    wheel_neg += i32::from(wheel_delta);
                    return wheel_neg == -120;
                }
            }
            false
        });
        if wheel_neg != -120 {
            errs.push(format!("Wheel -1 mismatch: got {wheel_neg}, expected -120"));
        }

        // 6. Left click inside the centered safe target window
        target.drain();
        ctrl.send(protocol::relative_mouse_report(button::LEFT, 0, 0, 0))
            .map_err(|e| (e, None))?;
        thread::sleep(Duration::from_millis(25));
        ctrl.send(protocol::neutral_relative_mouse())
            .map_err(|e| (e, None))?;

        let mut left_down = false;
        let mut left_up = false;
        target.collect_until(Duration::from_millis(300), |ev| {
            if let ControlledRawEvent::MouseRel { button_flags, .. } = *ev {
                if (button_flags & (RI_MOUSE_LEFT_BUTTON_DOWN as u16)) != 0 {
                    left_down = true;
                }
                if (button_flags & (RI_MOUSE_LEFT_BUTTON_UP as u16)) != 0 {
                    left_up = true;
                }
            }
            left_down && left_up
        });
        let left_click_ok = left_down && left_up;
        if !left_click_ok {
            errs.push(format!(
                "Left click missing transitions (down={left_down}, up={left_up})"
            ));
        }

        let metrics = MouseLoopbackMetrics {
            abs_center_ok,
            abs_offset_ok,
            abs_error_pct: (max_abs_err * 1000.0).round() / 1000.0,
            rel_pos_delta: (pos_dx, pos_dy),
            rel_neg_delta: (neg_dx, neg_dy),
            wheel_pos_delta: wheel_pos,
            wheel_neg_delta: wheel_neg,
            left_click_down_up_ok: left_click_ok,
        };

        if errs.is_empty() {
            Ok(metrics)
        } else {
            Err((errs.join("; "), Some(metrics)))
        }
    }
}

#[cfg(windows)]
pub use win::run_hid_loopback;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_only_controlled_vid_pid_device_names() {
        assert!(is_controlled_hid_device_name(
            r"\\?\HID#VID_413D&PID_2108&MI_00#7&1234&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"
        ));
        assert!(is_controlled_hid_device_name(
            r"\\?\hid#vid_413d&pid_2108&mi_02#test"
        ));
        assert!(!is_controlled_hid_device_name(
            r"\\?\HID#VID_413D&PID_2107#test"
        ));
        assert!(!is_controlled_hid_device_name(
            r"\\?\HID#VID_046D&PID_C52B#logitech"
        ));
    }

    #[test]
    fn absolute_coordinate_error_tolerance_works() {
        assert!(absolute_coord_error_pct(16_384, 32_768) < 0.01);
        assert!(absolute_coord_error_pct(18_000, 36_001) < 0.01);
        assert!(absolute_coord_error_pct(18_000, 40_000) > 5.0);
    }
}
