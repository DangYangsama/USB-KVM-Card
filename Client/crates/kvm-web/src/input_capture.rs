//! Browser keyboard capture (`KeyboardEvent.code`), Fullscreen + Keyboard Lock, and
//! Pointer Lock (`unadjustedMovement`) for relative mouse mode.
//!
//! The `code_to_egui_key` physical key table is cross-platform and unit-tested on host;
//! DOM listeners and APIs are compiled under `#[cfg(target_arch = "wasm32")]`.

use egui::Key;

/// Maps W3C `KeyboardEvent.code` (physical key position, independent of IME / Caps Lock / Shift)
/// to the `egui::Key` consumed by `kvm-ui::input::physical_key`.
pub fn code_to_egui_key(code: &str) -> Option<Key> {
    Some(match code {
        "KeyA" => Key::A,
        "KeyB" => Key::B,
        "KeyC" => Key::C,
        "KeyD" => Key::D,
        "KeyE" => Key::E,
        "KeyF" => Key::F,
        "KeyG" => Key::G,
        "KeyH" => Key::H,
        "KeyI" => Key::I,
        "KeyJ" => Key::J,
        "KeyK" => Key::K,
        "KeyL" => Key::L,
        "KeyM" => Key::M,
        "KeyN" => Key::N,
        "KeyO" => Key::O,
        "KeyP" => Key::P,
        "KeyQ" => Key::Q,
        "KeyR" => Key::R,
        "KeyS" => Key::S,
        "KeyT" => Key::T,
        "KeyU" => Key::U,
        "KeyV" => Key::V,
        "KeyW" => Key::W,
        "KeyX" => Key::X,
        "KeyY" => Key::Y,
        "KeyZ" => Key::Z,
        "Digit0" => Key::Num0,
        "Digit1" => Key::Num1,
        "Digit2" => Key::Num2,
        "Digit3" => Key::Num3,
        "Digit4" => Key::Num4,
        "Digit5" => Key::Num5,
        "Digit6" => Key::Num6,
        "Digit7" => Key::Num7,
        "Digit8" => Key::Num8,
        "Digit9" => Key::Num9,
        "Escape" => Key::Escape,
        "Tab" => Key::Tab,
        "Backspace" => Key::Backspace,
        "Enter" => Key::Enter,
        "Space" => Key::Space,
        "Insert" => Key::Insert,
        "Delete" => Key::Delete,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "ArrowLeft" => Key::ArrowLeft,
        "ArrowRight" => Key::ArrowRight,
        "ArrowUp" => Key::ArrowUp,
        "ArrowDown" => Key::ArrowDown,
        "Minus" => Key::Minus,
        "Equal" => Key::Equals,
        "BracketLeft" => Key::OpenBracket,
        "BracketRight" => Key::CloseBracket,
        "Backslash" => Key::Backslash,
        "IntlBackslash" => Key::IntlBackslash,
        "Semicolon" => Key::Semicolon,
        "Quote" => Key::Quote,
        "Backquote" => Key::Backtick,
        "Comma" => Key::Comma,
        "Period" => Key::Period,
        "Slash" => Key::Slash,
        "PrintScreen" => Key::PrintScreen,
        "ScrollLock" => Key::ScrollLock,
        "Pause" => Key::Pause,
        "CapsLock" => Key::CapsLock,
        "NumLock" => Key::NumLock,
        "ContextMenu" => Key::Menu,
        "ShiftLeft" => Key::ShiftLeft,
        "ShiftRight" => Key::ShiftRight,
        "ControlLeft" => Key::ControlLeft,
        "ControlRight" => Key::ControlRight,
        "AltLeft" => Key::AltLeft,
        "AltRight" => Key::AltRight,
        "MetaLeft" | "OSLeft" => Key::SuperLeft,
        "MetaRight" | "OSRight" => Key::SuperRight,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        "F13" => Key::F13,
        "F14" => Key::F14,
        "F15" => Key::F15,
        "F16" => Key::F16,
        "F17" => Key::F17,
        "F18" => Key::F18,
        "F19" => Key::F19,
        "F20" => Key::F20,
        "F21" => Key::F21,
        "F22" => Key::F22,
        "F23" => Key::F23,
        "F24" => Key::F24,
        // Numpad keys mirror `kvm-desktop/src/keyhook.rs` so they map identically into `kvm-ui`.
        "Numpad0" => Key::Num0,
        "Numpad1" => Key::Num1,
        "Numpad2" => Key::Num2,
        "Numpad3" => Key::Num3,
        "Numpad4" => Key::Num4,
        "Numpad5" => Key::Num5,
        "Numpad6" => Key::Num6,
        "Numpad7" => Key::Num7,
        "Numpad8" => Key::Num8,
        "Numpad9" => Key::Num9,
        "NumpadAdd" => Key::Plus,
        "NumpadSubtract" => Key::Minus,
        "NumpadDivide" => Key::Slash,
        "NumpadDecimal" => Key::Period,
        "NumpadEnter" => Key::Enter,
        "NumpadEqual" => Key::Equals,
        _ => return None,
    })
}

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::rc::Rc;

    use js_sys::{Function, Object, Promise, Reflect};
    use kvm_ui::{CapturedKey, PlatformEvent};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::{spawn_local, JsFuture};
    use web_sys::{Event, HtmlCanvasElement, KeyboardEvent, MouseEvent, PageTransitionEvent};

    use super::code_to_egui_key;
    use crate::bus::EventBus;

    struct InputCaptureInner {
        bus: EventBus,
        canvas: HtmlCanvasElement,
        keyboard_capture: bool,
        fullscreen: bool,
        keyboard_locked: bool,
        pointer_locked: bool,
        /// Physical key codes currently held while captured, so their `keyup` always delivers.
        down_codes: HashSet<String>,
        captured_keys: Vec<CapturedKey>,
        /// Single-source relative pointer deltas accumulated during Pointer Lock.
        relative_deltas: Vec<egui::Vec2>,
        /// Latest local host Num/Caps/Scroll Lock state observed from DOM input events.
        host_lock_state: Option<kvm_core::LedState>,
        on_shutdown_cb: Option<Box<dyn Fn()>>,
        // Retained DOM closures so they are cleanly removed on shutdown/drop.
        on_keydown: Option<Closure<dyn FnMut(KeyboardEvent)>>,
        on_keyup: Option<Closure<dyn FnMut(KeyboardEvent)>>,
        on_mousedown: Option<Closure<dyn FnMut(MouseEvent)>>,
        on_mousemove: Option<Closure<dyn FnMut(MouseEvent)>>,
        on_pointerlockchange: Option<Closure<dyn FnMut(Event)>>,
        on_pointerlockerror: Option<Closure<dyn FnMut(Event)>>,
        on_fullscreenchange: Option<Closure<dyn FnMut(Event)>>,
        on_pagehide: Option<Closure<dyn FnMut(PageTransitionEvent)>>,
        on_beforeunload: Option<Closure<dyn FnMut(Event)>>,
    }

    #[derive(Clone)]
    pub struct WebInputCapture {
        inner: Rc<RefCell<InputCaptureInner>>,
    }

    impl WebInputCapture {
        pub fn install(bus: EventBus, canvas: HtmlCanvasElement) -> Self {
            let service = Self {
                inner: Rc::new(RefCell::new(InputCaptureInner {
                    bus,
                    canvas,
                    keyboard_capture: false,
                    fullscreen: false,
                    keyboard_locked: false,
                    pointer_locked: false,
                    down_codes: HashSet::new(),
                    captured_keys: Vec::new(),
                    relative_deltas: Vec::new(),
                    host_lock_state: None,
                    on_shutdown_cb: None,
                    on_keydown: None,
                    on_keyup: None,
                    on_mousedown: None,
                    on_mousemove: None,
                    on_pointerlockchange: None,
                    on_pointerlockerror: None,
                    on_fullscreenchange: None,
                    on_pagehide: None,
                    on_beforeunload: None,
                })),
            };
            service.attach_listeners();
            service
        }

        /// Registers a callback invoked on `pagehide` / `beforeunload` to send neutral HID reports
        /// and flush state before the browser unloads the tab.
        pub fn set_unload_hook(&self, hook: impl Fn() + 'static) {
            self.inner.borrow_mut().on_shutdown_cb = Some(Box::new(hook));
        }

        pub fn set_keyboard_capture(&self, enable: bool) {
            let sync_lock = {
                let mut inner = self.inner.borrow_mut();
                if inner.keyboard_capture == enable {
                    return;
                }
                inner.keyboard_capture = enable;
                if !enable {
                    inner.down_codes.clear();
                    inner.captured_keys.clear();
                }
                (enable, inner.fullscreen)
            };
            self.sync_keyboard_lock(sync_lock.0 && sync_lock.1);
        }

        pub fn set_fullscreen(&self, enable: bool) {
            let Some(document) = web_sys::window().and_then(|w| w.document()) else {
                return;
            };
            if enable {
                if document.fullscreen_element().is_some() {
                    self.inner.borrow_mut().fullscreen = true;
                    return;
                }
                if let Some(root) = document.document_element() {
                    let _ = root.request_fullscreen();
                }
            } else if document.fullscreen_element().is_some() {
                document.exit_fullscreen();
            }
        }

        pub fn set_cursor_lock(&self, enable: bool) {
            let Some(document) = web_sys::window().and_then(|w| w.document()) else {
                return;
            };
            if enable {
                let canvas = self.inner.borrow().canvas.clone();
                if document.pointer_lock_element().is_some() {
                    self.inner.borrow_mut().pointer_locked = true;
                    self.inner
                        .borrow()
                        .bus
                        .push(PlatformEvent::CursorLockChanged(true));
                    return;
                }
                request_pointer_lock_unadjusted(&canvas, self.inner.borrow().bus.clone());
            } else if document.pointer_lock_element().is_some() {
                document.exit_pointer_lock();
            }
        }

        pub fn take_captured_keys(&self) -> Vec<CapturedKey> {
            std::mem::take(&mut self.inner.borrow_mut().captured_keys)
        }

        /// Drains relative pointer deltas collected during Pointer Lock for single-source injection
        /// as `egui::Event::MouseMoved`.
        pub fn take_relative_deltas(&self) -> Vec<egui::Vec2> {
            std::mem::take(&mut self.inner.borrow_mut().relative_deltas)
        }

        pub fn host_lock_state(&self) -> Option<kvm_core::LedState> {
            self.inner.borrow().host_lock_state
        }

        pub fn shutdown(&self) {
            self.sync_keyboard_lock(false);
            self.set_cursor_lock(false);
            self.detach_listeners();
        }

        fn sync_keyboard_lock(&self, want_lock: bool) {
            let mut inner = self.inner.borrow_mut();
            if inner.keyboard_locked == want_lock {
                return;
            }
            inner.keyboard_locked = want_lock;
            drop(inner);

            let Some(window) = web_sys::window() else {
                return;
            };
            let nav = window.navigator();
            let Ok(keyboard) = Reflect::get(&nav, &JsValue::from_str("keyboard")) else {
                return;
            };
            if keyboard.is_undefined() || keyboard.is_null() {
                return;
            }
            if want_lock {
                if let Ok(lock_fn) = Reflect::get(&keyboard, &JsValue::from_str("lock")) {
                    if let Ok(func) = lock_fn.dyn_into::<Function>() {
                        if let Ok(val) = func.call0(&keyboard) {
                            if let Ok(promise) = val.dyn_into::<Promise>() {
                                spawn_local(async move {
                                    let _ = JsFuture::from(promise).await;
                                });
                            }
                        }
                    }
                }
            } else if let Ok(unlock_fn) = Reflect::get(&keyboard, &JsValue::from_str("unlock")) {
                if let Ok(func) = unlock_fn.dyn_into::<Function>() {
                    let _ = func.call0(&keyboard);
                }
            }
        }

        fn attach_listeners(&self) {
            let Some(window) = web_sys::window() else {
                return;
            };
            let Some(document) = window.document() else {
                return;
            };

            // 1. Capture-phase keydown on window: intercepts browser shortcuts (Tab, F1..F12,
            // Ctrl+S/P/F/R/A/C/V/X, Space, etc.) before eframe or browser chrome handles them.
            let weak_kd = Rc::downgrade(&self.inner);
            let on_keydown = Closure::wrap(Box::new(move |event: KeyboardEvent| {
                let Some(rc) = weak_kd.upgrade() else {
                    return;
                };
                let mut inner = rc.borrow_mut();
                inner.host_lock_state = Some(led_state_from_modifiers(
                    event.get_modifier_state("NumLock"),
                    event.get_modifier_state("CapsLock"),
                    event.get_modifier_state("ScrollLock"),
                ));
                if !inner.keyboard_capture {
                    return;
                }
                let code = event.code();
                let Some(key) = code_to_egui_key(&code) else {
                    return;
                };
                event.prevent_default();
                event.stop_propagation();
                let repeat = event.repeat() || !inner.down_codes.insert(code);
                inner.captured_keys.push(CapturedKey {
                    key,
                    pressed: true,
                    repeat,
                });
                inner.bus.wake();
            }) as Box<dyn FnMut(KeyboardEvent)>);
            let _ = window.add_event_listener_with_callback_and_bool(
                "keydown",
                on_keydown.as_ref().unchecked_ref(),
                true,
            );

            // 2. Capture-phase keyup on window: guarantees keyup reaches target for every key
            // whose press was captured, preventing stuck keys.
            let weak_ku = Rc::downgrade(&self.inner);
            let on_keyup = Closure::wrap(Box::new(move |event: KeyboardEvent| {
                let Some(rc) = weak_ku.upgrade() else {
                    return;
                };
                let mut inner = rc.borrow_mut();
                inner.host_lock_state = Some(led_state_from_modifiers(
                    event.get_modifier_state("NumLock"),
                    event.get_modifier_state("CapsLock"),
                    event.get_modifier_state("ScrollLock"),
                ));
                let code = event.code();
                let was_down = inner.down_codes.remove(&code);
                if !inner.keyboard_capture && !was_down {
                    return;
                }
                let Some(key) = code_to_egui_key(&code) else {
                    return;
                };
                event.prevent_default();
                event.stop_propagation();
                inner.captured_keys.push(CapturedKey {
                    key,
                    pressed: false,
                    repeat: false,
                });
                inner.bus.wake();
            }) as Box<dyn FnMut(KeyboardEvent)>);
            let _ = window.add_event_listener_with_callback_and_bool(
                "keyup",
                on_keyup.as_ref().unchecked_ref(),
                true,
            );

            // 2b. Capture host lock LEDs on mouse clicks (e.g. clicking video or "Start control").
            let weak_md = Rc::downgrade(&self.inner);
            let on_mousedown = Closure::wrap(Box::new(move |event: MouseEvent| {
                if let Some(rc) = weak_md.upgrade() {
                    rc.borrow_mut().host_lock_state = Some(led_state_from_modifiers(
                        event.get_modifier_state("NumLock"),
                        event.get_modifier_state("CapsLock"),
                        event.get_modifier_state("ScrollLock"),
                    ));
                }
            }) as Box<dyn FnMut(MouseEvent)>);
            let _ = window.add_event_listener_with_callback_and_bool(
                "mousedown",
                on_mousedown.as_ref().unchecked_ref(),
                true,
            );

            // 3. Relative mouse movement during Pointer Lock (single source of Event::MouseMoved).
            let weak_mm = Rc::downgrade(&self.inner);
            let on_mousemove = Closure::wrap(Box::new(move |event: MouseEvent| {
                let Some(rc) = weak_mm.upgrade() else {
                    return;
                };
                let mut inner = rc.borrow_mut();
                if !inner.pointer_locked {
                    return;
                }
                let dx = event.movement_x() as f32;
                let dy = event.movement_y() as f32;
                if dx != 0.0 || dy != 0.0 {
                    inner.relative_deltas.push(egui::vec2(dx, dy));
                    inner.bus.wake();
                }
            }) as Box<dyn FnMut(MouseEvent)>);
            let _ = document.add_event_listener_with_callback_and_bool(
                "mousemove",
                on_mousemove.as_ref().unchecked_ref(),
                true,
            );

            // 4. Pointer lock state change sync (e.g. Esc unlock or successful lock).
            let weak_plc = Rc::downgrade(&self.inner);
            let on_pointerlockchange = Closure::wrap(Box::new(move |_event: Event| {
                let Some(rc) = weak_plc.upgrade() else {
                    return;
                };
                let locked = web_sys::window()
                    .and_then(|w| w.document())
                    .is_some_and(|d| d.pointer_lock_element().is_some());
                let mut inner = rc.borrow_mut();
                inner.pointer_locked = locked;
                if !locked {
                    inner.relative_deltas.clear();
                }
                inner.bus.push(PlatformEvent::CursorLockChanged(locked));
            }) as Box<dyn FnMut(Event)>);
            let _ = document.add_event_listener_with_callback(
                "pointerlockchange",
                on_pointerlockchange.as_ref().unchecked_ref(),
            );

            // 5. Pointer lock error (e.g. automatic BIOS switch without click gesture).
            let weak_ple = Rc::downgrade(&self.inner);
            let on_pointerlockerror = Closure::wrap(Box::new(move |_event: Event| {
                let Some(rc) = weak_ple.upgrade() else {
                    return;
                };
                let mut inner = rc.borrow_mut();
                inner.pointer_locked = false;
                inner.bus.push(PlatformEvent::CursorLockChanged(false));
            }) as Box<dyn FnMut(Event)>);
            let _ = document.add_event_listener_with_callback(
                "pointerlockerror",
                on_pointerlockerror.as_ref().unchecked_ref(),
            );

            // 6. Fullscreen state change sync + automatic Keyboard Lock toggle.
            let weak_fsc = Rc::downgrade(&self.inner);
            let on_fullscreenchange = Closure::wrap(Box::new(move |_event: Event| {
                let Some(rc) = weak_fsc.upgrade() else {
                    return;
                };
                let is_fs = web_sys::window()
                    .and_then(|w| w.document())
                    .is_some_and(|d| d.fullscreen_element().is_some());
                let want_kb_lock = {
                    let mut inner = rc.borrow_mut();
                    inner.fullscreen = is_fs;
                    inner.bus.push(PlatformEvent::FullscreenChanged(is_fs));
                    is_fs && inner.keyboard_capture
                };
                let svc = WebInputCapture { inner: rc };
                svc.sync_keyboard_lock(want_kb_lock);
            }) as Box<dyn FnMut(Event)>);
            let _ = document.add_event_listener_with_callback(
                "fullscreenchange",
                on_fullscreenchange.as_ref().unchecked_ref(),
            );

            // 7. Page unload safety hooks: release held keys before closing/reloading the tab.
            let weak_ph = Rc::downgrade(&self.inner);
            let on_pagehide = Closure::wrap(Box::new(move |_event: PageTransitionEvent| {
                if let Some(rc) = weak_ph.upgrade() {
                    if let Some(cb) = rc.borrow().on_shutdown_cb.as_ref() {
                        cb();
                    }
                }
            }) as Box<dyn FnMut(PageTransitionEvent)>);
            let _ = window
                .add_event_listener_with_callback("pagehide", on_pagehide.as_ref().unchecked_ref());

            let weak_bu = Rc::downgrade(&self.inner);
            let on_beforeunload = Closure::wrap(Box::new(move |_event: Event| {
                if let Some(rc) = weak_bu.upgrade() {
                    if let Some(cb) = rc.borrow().on_shutdown_cb.as_ref() {
                        cb();
                    }
                }
            }) as Box<dyn FnMut(Event)>);
            let _ = window.add_event_listener_with_callback(
                "beforeunload",
                on_beforeunload.as_ref().unchecked_ref(),
            );

            let mut inner = self.inner.borrow_mut();
            inner.on_keydown = Some(on_keydown);
            inner.on_keyup = Some(on_keyup);
            inner.on_mousedown = Some(on_mousedown);
            inner.on_mousemove = Some(on_mousemove);
            inner.on_pointerlockchange = Some(on_pointerlockchange);
            inner.on_pointerlockerror = Some(on_pointerlockerror);
            inner.on_fullscreenchange = Some(on_fullscreenchange);
            inner.on_pagehide = Some(on_pagehide);
            inner.on_beforeunload = Some(on_beforeunload);
        }

        fn detach_listeners(&self) {
            let mut inner = self.inner.borrow_mut();
            if let Some(window) = web_sys::window() {
                if let Some(cb) = inner.on_keydown.take() {
                    let _ = window.remove_event_listener_with_callback_and_bool(
                        "keydown",
                        cb.as_ref().unchecked_ref(),
                        true,
                    );
                }
                if let Some(cb) = inner.on_keyup.take() {
                    let _ = window.remove_event_listener_with_callback_and_bool(
                        "keyup",
                        cb.as_ref().unchecked_ref(),
                        true,
                    );
                }
                if let Some(cb) = inner.on_mousedown.take() {
                    let _ = window.remove_event_listener_with_callback_and_bool(
                        "mousedown",
                        cb.as_ref().unchecked_ref(),
                        true,
                    );
                }
                if let Some(cb) = inner.on_pagehide.take() {
                    let _ = window.remove_event_listener_with_callback(
                        "pagehide",
                        cb.as_ref().unchecked_ref(),
                    );
                }
                if let Some(cb) = inner.on_beforeunload.take() {
                    let _ = window.remove_event_listener_with_callback(
                        "beforeunload",
                        cb.as_ref().unchecked_ref(),
                    );
                }
                if let Some(document) = window.document() {
                    if let Some(cb) = inner.on_mousemove.take() {
                        let _ = document.remove_event_listener_with_callback_and_bool(
                            "mousemove",
                            cb.as_ref().unchecked_ref(),
                            true,
                        );
                    }
                    if let Some(cb) = inner.on_pointerlockchange.take() {
                        let _ = document.remove_event_listener_with_callback(
                            "pointerlockchange",
                            cb.as_ref().unchecked_ref(),
                        );
                    }
                    if let Some(cb) = inner.on_pointerlockerror.take() {
                        let _ = document.remove_event_listener_with_callback(
                            "pointerlockerror",
                            cb.as_ref().unchecked_ref(),
                        );
                    }
                    if let Some(cb) = inner.on_fullscreenchange.take() {
                        let _ = document.remove_event_listener_with_callback(
                            "fullscreenchange",
                            cb.as_ref().unchecked_ref(),
                        );
                    }
                }
            }
        }
    }

    fn led_state_from_modifiers(num: bool, caps: bool, scroll: bool) -> kvm_core::LedState {
        let mut raw = 0u8;
        if num {
            raw |= 0b001;
        }
        if caps {
            raw |= 0b010;
        }
        if scroll {
            raw |= 0b100;
        }
        kvm_core::LedState::from_raw(raw)
    }

    /// Calls `canvas.requestPointerLock({ unadjustedMovement: true })` (disabling OS mouse
    /// acceleration), falling back to plain `canvas.requestPointerLock()` if unsupported.
    fn request_pointer_lock_unadjusted(canvas: &HtmlCanvasElement, bus: EventBus) {
        let Ok(func_val) = Reflect::get(canvas, &JsValue::from_str("requestPointerLock")) else {
            bus.push(PlatformEvent::CursorLockChanged(false));
            return;
        };
        let Ok(func) = func_val.dyn_into::<Function>() else {
            bus.push(PlatformEvent::CursorLockChanged(false));
            return;
        };
        let opts = Object::new();
        let _ = Reflect::set(
            &opts,
            &JsValue::from_str("unadjustedMovement"),
            &JsValue::TRUE,
        );
        match func.call1(canvas, &opts) {
            Ok(val) => {
                if let Ok(promise) = val.dyn_into::<Promise>() {
                    let canvas_fallback = canvas.clone();
                    spawn_local(async move {
                        if let Err(err) = JsFuture::from(promise).await {
                            // If unadjustedMovement is unsupported (NotSupportedError), retry plain.
                            let is_not_supported = err
                                .dyn_ref::<web_sys::DomException>()
                                .is_some_and(|d| d.name() == "NotSupportedError");
                            if is_not_supported {
                                canvas_fallback.request_pointer_lock();
                            } else {
                                bus.push(PlatformEvent::CursorLockChanged(false));
                            }
                        }
                    });
                }
            }
            Err(_) => {
                // Older browser rejected the options argument synchronously: fall back to 0-arg call.
                canvas.request_pointer_lock();
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::WebInputCapture;

#[cfg(test)]
mod tests {
    use super::*;
    use kvm_core::PhysicalKey;

    #[test]
    fn physical_codes_preserve_left_right_modifiers_and_special_keys() {
        assert_eq!(code_to_egui_key("ControlLeft"), Some(Key::ControlLeft));
        assert_eq!(code_to_egui_key("ControlRight"), Some(Key::ControlRight));
        assert_eq!(code_to_egui_key("ShiftLeft"), Some(Key::ShiftLeft));
        assert_eq!(code_to_egui_key("ShiftRight"), Some(Key::ShiftRight));
        assert_eq!(code_to_egui_key("AltLeft"), Some(Key::AltLeft));
        assert_eq!(code_to_egui_key("AltRight"), Some(Key::AltRight));
        assert_eq!(code_to_egui_key("MetaLeft"), Some(Key::SuperLeft));
        assert_eq!(code_to_egui_key("MetaRight"), Some(Key::SuperRight));
        assert_eq!(code_to_egui_key("IntlBackslash"), Some(Key::IntlBackslash));
        assert_eq!(code_to_egui_key("ContextMenu"), Some(Key::Menu));
        assert_eq!(code_to_egui_key("PrintScreen"), Some(Key::PrintScreen));
        assert_eq!(code_to_egui_key("ScrollLock"), Some(Key::ScrollLock));
        assert_eq!(code_to_egui_key("Pause"), Some(Key::Pause));
    }

    #[test]
    fn all_mapped_codes_resolve_through_kvm_ui_physical_key() {
        let samples = [
            ("KeyA", PhysicalKey::A),
            ("Digit0", PhysicalKey::Digit0),
            ("Equal", PhysicalKey::Equal),
            ("NumpadAdd", PhysicalKey::NumpadAdd),
            ("F12", PhysicalKey::F12),
            ("F24", PhysicalKey::F24),
            ("ControlRight", PhysicalKey::ControlRight),
            ("MetaLeft", PhysicalKey::MetaLeft),
            ("IntlBackslash", PhysicalKey::IntlBackslash),
        ];
        for (code, expected) in samples {
            let egui_key = code_to_egui_key(code).expect(code);
            let physical = kvm_ui::input::physical_key(egui_key).expect(code);
            assert_eq!(physical, expected, "code={code}");
        }
    }

    #[test]
    fn unknown_codes_are_ignored() {
        assert_eq!(code_to_egui_key("Unidentified"), None);
        assert_eq!(code_to_egui_key("MediaPlayPause"), None);
    }
}
