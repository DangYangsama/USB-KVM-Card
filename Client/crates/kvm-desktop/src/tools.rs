//! Launch local Windows utilities; failures are reported, not swallowed.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use kvm_ui::{PlatformEvent, SystemTool, Tone};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::bus::EventBus;

/// Use ShellExecuteW, not CreateProcessW: osk.exe needs uiAccess via the shell broker.
pub fn launch(tool: SystemTool, bus: &EventBus) {
    let program = match tool {
        SystemTool::OnScreenKeyboard => "osk.exe",
        SystemTool::Calculator => "calc.exe",
        SystemTool::SnippingTool => "SnippingTool.exe",
        SystemTool::Notepad => "notepad.exe",
    };
    match shell_execute(program) {
        Ok(()) => log::info!("started {program}"),
        Err(error) => bus.push(PlatformEvent::Notice {
            tone: Tone::Danger,
            text: format!("Cannot start {}: {error}", tool.label()),
        }),
    }
}

/// Opens a folder in Windows Explorer.
pub fn open_directory(path: &std::path::Path, bus: &EventBus) {
    let target = path.to_string_lossy();
    match shell_execute(&target) {
        Ok(()) => log::info!("opened folder {}", path.display()),
        Err(error) => bus.push(PlatformEvent::Notice {
            tone: Tone::Danger,
            text: format!("Cannot open {}: {error}", path.display()),
        }),
    }
}

fn shell_execute(program: &str) -> Result<(), String> {
    let operation = wide("open");
    let file = wide(program);
    // SAFETY: both strings are NUL-terminated and outlive the call; the rest is null.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // HINSTANCE return is legacy: >32 means success, anything else is an error code.
    let code = result as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!("the shell returned error code {code}"))
    }
}

/// NUL-terminated UTF-16 for Win32 wide-string APIs.
fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_strings_are_nul_terminated() {
        let encoded = wide("osk.exe");
        assert_eq!(encoded.last(), Some(&0));
        assert_eq!(encoded.len(), "osk.exe".chars().count() + 1);
    }
}
