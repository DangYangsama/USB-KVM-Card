//! `kvm-selftest` — Single-PC loopback hardware self-test CLI for USB-KVM-Card (HW Rev 2).
//!
//! Exit codes:
//! - `0`: All executed tests PASSED
//! - `1`: One or more tests FAILED
//! - `2`: Prerequisite environment not ready or invalid CLI arguments

#![cfg_attr(not(windows), allow(dead_code))]

mod audio_loopback;
mod ctrl_hid;
mod hid_loopback;
mod report;
mod serial_probe;
mod usb_switch_stress;
mod usb_tree;
mod video_loopback;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::ExitCode;

/// Exit codes for the HW Rev 2 self-test CLI.
pub const EXIT_PASS: u8 = 0;
pub const EXIT_FAIL: u8 = 1;
pub const EXIT_PREREQ: u8 = 2;

/// Selectable test stages / cases for `--only`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TestCase {
    T01UsbTopology,
    T02FirmwareHandshake,
    T03VideoColor,
    T04VideoLiveFps,
    T05AudioLoopback,
    T06KeyboardLed,
    T07MouseLoopback,
    T08PerMasterStress,
    T09PerDisconnected,
    T10PerSlaveStress,
    T11VbusProtection,
    T12Ws2812Led,
    T13FlashResetUart,
}

impl TestCase {
    pub const ALL: [Self; 13] = [
        Self::T01UsbTopology,
        Self::T02FirmwareHandshake,
        Self::T03VideoColor,
        Self::T04VideoLiveFps,
        Self::T05AudioLoopback,
        Self::T06KeyboardLed,
        Self::T07MouseLoopback,
        Self::T08PerMasterStress,
        Self::T09PerDisconnected,
        Self::T10PerSlaveStress,
        Self::T11VbusProtection,
        Self::T12Ws2812Led,
        Self::T13FlashResetUart,
    ];
}

/// Parsed command-line options.
#[derive(Debug, Clone)]
pub struct CliConfig {
    pub board_id: String,
    pub usb_size_mib: u64,
    pub usb_min_write_mbps: f64,
    pub usb_min_read_mbps: f64,
    pub uart_port: Option<String>,
    pub hdmi_audio_out: Option<String>,
    pub skip_manual: bool,
    pub selected: BTreeSet<TestCase>,
    pub report_dir: PathBuf,
    pub show_help: bool,
}

impl Default for CliConfig {
    fn default() -> Self {
        Self {
            board_id: "REV2-UNKNOWN".to_string(),
            usb_size_mib: 1024,
            usb_min_write_mbps: 15.0,
            usb_min_read_mbps: 25.0,
            uart_port: None,
            hdmi_audio_out: None,
            skip_manual: false,
            selected: TestCase::ALL.into_iter().collect(),
            report_dir: PathBuf::from("test-reports"),
            show_help: false,
        }
    }
}

fn parse_only_filter(spec: &str) -> Result<BTreeSet<TestCase>, String> {
    let mut set = BTreeSet::new();
    for raw in spec.split(',') {
        let token = raw.trim().to_ascii_lowercase();
        if token.is_empty() {
            continue;
        }
        match token.as_str() {
            "all" => set.extend(TestCase::ALL),
            "usb-tree" | "topology" | "stage1" => {
                set.insert(TestCase::T01UsbTopology);
                set.insert(TestCase::T02FirmwareHandshake);
            }
            "video" | "hdmi" => {
                set.insert(TestCase::T03VideoColor);
                set.insert(TestCase::T04VideoLiveFps);
            }
            "audio" | "uac" => {
                set.insert(TestCase::T05AudioLoopback);
            }
            "hid" | "kbd" | "mouse" | "stage3" => {
                set.insert(TestCase::T06KeyboardLed);
                set.insert(TestCase::T07MouseLoopback);
            }
            "usb-switch" | "per-usb" | "usb" | "stage4" => {
                set.insert(TestCase::T08PerMasterStress);
                set.insert(TestCase::T09PerDisconnected);
                set.insert(TestCase::T10PerSlaveStress);
                set.insert(TestCase::T11VbusProtection);
            }
            "led" | "ws2812" | "ws2812b" => {
                set.insert(TestCase::T12Ws2812Led);
            }
            "flash" | "reset" | "uart" | "dataflash" => {
                set.insert(TestCase::T13FlashResetUart);
            }
            "t01" => {
                set.insert(TestCase::T01UsbTopology);
            }
            "t02" => {
                set.insert(TestCase::T02FirmwareHandshake);
            }
            "t03" => {
                set.insert(TestCase::T03VideoColor);
            }
            "t04" => {
                set.insert(TestCase::T04VideoLiveFps);
            }
            "t05" => {
                set.insert(TestCase::T05AudioLoopback);
            }
            "t06" => {
                set.insert(TestCase::T06KeyboardLed);
            }
            "t07" => {
                set.insert(TestCase::T07MouseLoopback);
            }
            "t08" => {
                set.insert(TestCase::T08PerMasterStress);
            }
            "t09" => {
                set.insert(TestCase::T09PerDisconnected);
            }
            "t10" => {
                set.insert(TestCase::T10PerSlaveStress);
            }
            "t11" => {
                set.insert(TestCase::T11VbusProtection);
            }
            "t12" => {
                set.insert(TestCase::T12Ws2812Led);
            }
            "t13" => {
                set.insert(TestCase::T13FlashResetUart);
            }
            other => {
                return Err(format!(
                    "Unknown --only module/test \"{other}\" (valid: topology, video, audio, hid, usb-switch, led, flash, t01..t13)"
                ));
            }
        }
    }
    if set.is_empty() {
        return Err("--only requires at least one module or test ID".to_string());
    }
    Ok(set)
}

/// Parses CLI arguments (excluding argv[0]).
pub fn parse_args<I, S>(args: I) -> Result<CliConfig, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut cfg = CliConfig::default();
    let list: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    let mut i = 0usize;
    while i < list.len() {
        let arg = list[i].as_str();
        let next_val = |idx: &mut usize, flag: &str| -> Result<String, String> {
            *idx += 1;
            list.get(*idx)
                .cloned()
                .ok_or_else(|| format!("Missing value for {flag}"))
        };
        match arg {
            "-h" | "--help" => {
                cfg.show_help = true;
                return Ok(cfg);
            }
            "--board-id" => {
                cfg.board_id = next_val(&mut i, "--board-id")?;
            }
            "--usb-size-mb" => {
                let raw = next_val(&mut i, "--usb-size-mb")?;
                let val: u64 = raw
                    .parse()
                    .map_err(|_| format!("Invalid --usb-size-mb value: {raw}"))?;
                if val == 0 {
                    return Err("--usb-size-mb must be >= 1".to_string());
                }
                cfg.usb_size_mib = val;
            }
            "--usb-min-write-mbps" => {
                let raw = next_val(&mut i, "--usb-min-write-mbps")?;
                let val: f64 = raw
                    .parse()
                    .map_err(|_| format!("Invalid --usb-min-write-mbps value: {raw}"))?;
                if !val.is_finite() || val < 0.0 {
                    return Err("--usb-min-write-mbps must be a non-negative number".to_string());
                }
                cfg.usb_min_write_mbps = val;
            }
            "--usb-min-read-mbps" => {
                let raw = next_val(&mut i, "--usb-min-read-mbps")?;
                let val: f64 = raw
                    .parse()
                    .map_err(|_| format!("Invalid --usb-min-read-mbps value: {raw}"))?;
                if !val.is_finite() || val < 0.0 {
                    return Err("--usb-min-read-mbps must be a non-negative number".to_string());
                }
                cfg.usb_min_read_mbps = val;
            }
            "--uart-port" => {
                cfg.uart_port = Some(next_val(&mut i, "--uart-port")?);
            }
            "--hdmi-audio-out" => {
                cfg.hdmi_audio_out = Some(next_val(&mut i, "--hdmi-audio-out")?);
            }
            "--skip-manual" => {
                cfg.skip_manual = true;
            }
            "--only" => {
                let raw = next_val(&mut i, "--only")?;
                cfg.selected = parse_only_filter(&raw)?;
            }
            "--report-dir" => {
                cfg.report_dir = PathBuf::from(next_val(&mut i, "--report-dir")?);
            }
            unknown => {
                return Err(format!("Unknown argument: {unknown} (run with --help)"));
            }
        }
        i += 1;
    }
    Ok(cfg)
}

fn print_usage() {
    println!(
        r#"USB-KVM-Card (HW Rev 2) Single-PC PCB Hardware Self-Test Tool (v{})

USAGE:
  kvm-selftest.exe [OPTIONS]

OPTIONS:
  --board-id <ID>              Board serial/label for JSON report (default: REV2-UNKNOWN)
  --usb-size-mb <N>            PER USB unbuffered stress size in MiB per side (default: 1024)
  --usb-min-write-mbps <F>     Minimum sustained write speed in MB/s (default: 15.0)
  --usb-min-read-mbps <F>      Minimum sustained read speed in MB/s (default: 25.0)
  --uart-port <COMx>           Optional UART1 (115200) port to verify "start" on MCU reset
  --hdmi-audio-out <SUBSTR>    Override WASAPI HDMI render endpoint name substring
  --skip-manual                Skip interactive tests (T11 Slave unplug/flip, T12 WS2812B Y/N)
  --only <LIST>                Comma-separated modules/IDs to run:
                                 topology, video, audio, hid, usb-switch, led, flash, t01..t13
  --report-dir <DIR>           Directory for JSON reports (default: ./test-reports)
  -h, --help                   Show this help message

EXIT CODES:
  0  All executed tests PASSED
  1  One or more tests FAILED
  2  Prerequisite environment not ready or invalid arguments

EXAMPLES:
  kvm-selftest.exe --board-id REV2-001
  kvm-selftest.exe --board-id REV2-002 --usb-size-mb 1024 --usb-min-write-mbps 20 --usb-min-read-mbps 28
  kvm-selftest.exe --board-id REV2-003 --uart-port COM5 --skip-manual
  kvm-selftest.exe --only usb-switch --usb-size-mb 1024
  kvm-selftest.exe --only video,audio
  kvm-selftest.exe --only hid,led"#,
        env!("CARGO_PKG_VERSION")
    );
}

#[cfg(windows)]
mod runner {
    use std::io::{self, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::thread;
    use std::time::{Duration, Instant};

    use kvm_core::protocol::{
        self, MouseConfigFlags, MouseTopology, UsbSwitchError, UsbSwitchMode,
    };
    use serde_json::json;
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleCtrlHandler, SetConsoleMode,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
    };
    use windows_sys::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };

    use crate::audio_loopback::run_audio_loopback;
    use crate::ctrl_hid::CtrlHid;
    use crate::hid_loopback::run_hid_loopback;
    use crate::report::{
        detect_os_label, local_timestamps, round2, ReportEnvironment, TestReport, TestResultEntry,
    };
    use crate::serial_probe::SerialProbe;
    use crate::usb_switch_stress::{
        find_marked_test_drive, run_t08_master_stress, run_t09_disconnected_isolation,
        run_t10_slave_stress, run_t11_vbus_protection_and_u8_check, UsbStressConfig,
        TEST_DRIVE_MARKER,
    };
    use crate::usb_tree::{
        is_controlled_present, query_controlled_bcd_device, scan_board_topology, BoardTopology,
    };
    use crate::video_loopback::{find_secondary_monitor, run_video_loopback};
    use crate::{CliConfig, TestCase, EXIT_FAIL, EXIT_PASS, EXIT_PREREQ};

    const ANSI_RESET: &str = "\x1b[0m";
    const ANSI_BOLD_CYAN: &str = "\x1b[1;36m";
    const ANSI_GREEN: &str = "\x1b[1;32m";
    const ANSI_RED: &str = "\x1b[1;31m";
    const ANSI_YELLOW: &str = "\x1b[1;33m";

    const HID_USAGE_SCROLL_LOCK: u8 = 0x47;

    struct GlobalCleanup {
        cancel: Arc<AtomicBool>,
        scroll_lock_dirty: Arc<AtomicBool>,
        active_temp_file: Arc<Mutex<Option<String>>>,
    }

    static GLOBAL_CLEANUP: OnceLock<GlobalCleanup> = OnceLock::new();

    unsafe extern "system" fn console_ctrl_handler(_ctrl_type: u32) -> i32 {
        if let Some(ctx) = GLOBAL_CLEANUP.get() {
            ctx.cancel.store(true, Ordering::SeqCst);
            eprintln!("\n[!] Ctrl+C detected — performing emergency safety cleanup...");
            perform_emergency_cleanup(ctx);
        }
        // Return 1 so we perform cleanup gracefully; main loop observes `cancel` and exits.
        1
    }

    fn perform_emergency_cleanup(ctx: &GlobalCleanup) {
        if let Ok(mut guard) = ctx.active_temp_file.lock() {
            if let Some(path) = guard.take() {
                let wide: Vec<u16> = std::ffi::OsStr::new(&path)
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                unsafe {
                    windows_sys::Win32::Storage::FileSystem::DeleteFileW(wide.as_ptr());
                }
            }
        }
        if let Ok(ctrl) = CtrlHid::open() {
            if ctx.scroll_lock_dirty.swap(false, Ordering::SeqCst) {
                let _ = ctrl.send(protocol::keyboard_report(
                    0,
                    [HID_USAGE_SCROLL_LOCK, 0, 0, 0, 0, 0],
                ));
                thread::sleep(Duration::from_millis(30));
            }
            ctrl.send_neutral_release();
        }
    }

    use std::os::windows::ffi::OsStrExt;

    struct SleepInhibitGuard;

    impl SleepInhibitGuard {
        fn activate() -> Self {
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
            }
            Self
        }
    }

    impl Drop for SleepInhibitGuard {
        fn drop(&mut self) {
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
            if let Some(ctx) = GLOBAL_CLEANUP.get() {
                if ctx.scroll_lock_dirty.load(Ordering::SeqCst)
                    || ctx
                        .active_temp_file
                        .lock()
                        .ok()
                        .is_some_and(|g| g.is_some())
                {
                    perform_emergency_cleanup(ctx);
                }
            }
        }
    }

    fn enable_ansi_stdout() {
        unsafe {
            let handle = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut mode = 0u32;
            if GetConsoleMode(handle, &mut mode) != 0 {
                SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
    }

    fn print_banner(cfg: &CliConfig) {
        println!("{ANSI_BOLD_CYAN}================================================================={ANSI_RESET}");
        println!(
            "{ANSI_BOLD_CYAN}  USB-KVM-Card (HW Rev 2) Self-Test Tool  v{}{ANSI_RESET}",
            env!("CARGO_PKG_VERSION")
        );
        println!("{ANSI_BOLD_CYAN}================================================================={ANSI_RESET}");
        println!("  Board ID       : {}", cfg.board_id);
        println!(
            "  USB Stress     : {} MiB/side (min write {:.1} MB/s, min read {:.1} MB/s)",
            cfg.usb_size_mib, cfg.usb_min_write_mbps, cfg.usb_min_read_mbps
        );
        println!(
            "  UART1 Probe    : {}",
            cfg.uart_port.as_deref().unwrap_or("disabled")
        );
        println!(
            "  Manual Steps   : {}",
            if cfg.skip_manual {
                "skipped (--skip-manual)"
            } else {
                "enabled"
            }
        );
        println!();
    }

    fn print_entry(entry: &TestResultEntry) {
        if entry.skipped {
            println!(
                "{ANSI_YELLOW}[SKIP]{ANSI_RESET} {} ({}) — {}",
                entry.id,
                entry.name,
                entry.detail.as_deref().unwrap_or("")
            );
        } else if entry.pass {
            println!(
                "{ANSI_GREEN}[PASS]{ANSI_RESET} {} ({}) [{:.2}s] — {}",
                entry.id,
                entry.name,
                entry.duration_sec,
                entry.detail.as_deref().unwrap_or("")
            );
        } else {
            println!(
                "{ANSI_RED}[FAIL]{ANSI_RESET} {} ({}) [{:.2}s] — {}",
                entry.id,
                entry.name,
                entry.duration_sec,
                entry.detail.as_deref().unwrap_or("")
            );
            for hint in &entry.troubleshooting {
                println!("       {ANSI_YELLOW}-> 排查建议:{ANSI_RESET} {hint}");
            }
        }
    }

    fn run_t12_ws2812(ctrl: &CtrlHid, skip_manual: bool) -> TestResultEntry {
        if skip_manual {
            return TestResultEntry::skipped(
                "T12",
                "ws2812b_rgbw_check",
                "Skipped via --skip-manual",
            );
        }
        let start = Instant::now();
        let sequence: &[(&str, u8, u8, u8)] = &[
            ("红 (Red)", 0x00, 0x28, 0x00),
            ("绿 (Green)", 0x28, 0x00, 0x00),
            ("蓝 (Blue)", 0x00, 0x00, 0x28),
            ("白 (White)", 0x20, 0x20, 0x20),
        ];

        loop {
            println!();
            print!("  [T12] 正在驱动 WS2812B 依次显示: ");
            let _ = io::stdout().flush();
            for &(label, g, r, b) in sequence {
                print!("{label} -> ");
                let _ = io::stdout().flush();
                if let Err(err) = ctrl.send_pixel_grb(g, r, b) {
                    println!();
                    return TestResultEntry::failed(
                        "T12",
                        "ws2812b_rgbw_check",
                        start.elapsed().as_secs_f64(),
                        format!("Failed sending CMD_PIXEL ({label}): {err}"),
                        None,
                    );
                }
                thread::sleep(Duration::from_millis(600));
            }
            println!("完成");
            let replay = loop {
                print!("  WS2812B 是否依次清晰显示 红 -> 绿 -> 蓝 -> 白？[Y/N/R(重播)]: ");
                let _ = io::stdout().flush();

                let mut line = String::new();
                if io::stdin().read_line(&mut line).is_err() {
                    return TestResultEntry::failed(
                        "T12",
                        "ws2812b_rgbw_check",
                        start.elapsed().as_secs_f64(),
                        "Failed reading operator confirmation from stdin",
                        None,
                    );
                }
                match line.trim().to_ascii_lowercase().as_str() {
                    "y" | "yes" => {
                        return TestResultEntry::passed(
                            "T12",
                            "ws2812b_rgbw_check",
                            start.elapsed().as_secs_f64(),
                            "Operator confirmed Red -> Green -> Blue -> White sequence",
                            None,
                        );
                    }
                    "n" | "no" => {
                        return TestResultEntry::failed(
                            "T12",
                            "ws2812b_rgbw_check",
                            start.elapsed().as_secs_f64(),
                            "Operator reported WS2812B color defect / dead channel",
                            None,
                        );
                    }
                    "r" | "replay" => break true,
                    _ => {
                        println!("  请输入 Y (通过), N (失败), 或 R (重播)。");
                    }
                }
            };
            if replay {
                continue;
            }
        }
    }

    fn wait_for_bcd_device(expected: u16, timeout: Duration) -> Option<u16> {
        let deadline = Instant::now() + timeout;
        let mut last = None;
        while Instant::now() < deadline {
            last = query_controlled_bcd_device();
            if last == Some(expected) {
                return last;
            }
            thread::sleep(Duration::from_millis(120));
        }
        last
    }

    /// Stage 5.2–5.4 (`T13`): Topology re-enumeration (controller stays online), DataFlash
    /// persistence across MCU reset, optional UART1 `"start"`, and factory restore to `Dual`.
    fn run_t13_flash_reset_uart(
        ctrl: CtrlHid,
        uart_port: Option<&str>,
    ) -> (Option<CtrlHid>, TestResultEntry) {
        let start = Instant::now();
        let restore_dual = |c: &CtrlHid| {
            let _ = c.set_mouse_config(
                MouseTopology::Dual,
                MouseConfigFlags::for_set(false, true),
                Duration::from_millis(800),
            );
        };

        // 1. Switch controlled topology to BootOnly with persist=true (bcdDevice 0x0201)
        if let Err(err) = ctrl.set_mouse_config(
            MouseTopology::BootOnly,
            MouseConfigFlags::for_set(false, true),
            Duration::from_millis(800),
        ) {
            return (
                Some(ctrl),
                TestResultEntry::failed(
                    "T13",
                    "dataflash_reset_uart",
                    start.elapsed().as_secs_f64(),
                    format!("set_mouse_config(BootOnly, persist=true) failed: {err}"),
                    None,
                ),
            );
        }

        // Wait for controlled side to re-enumerate at 0x0201 while controller stays online.
        thread::sleep(Duration::from_millis(350));
        let boot_bcd = wait_for_bcd_device(0x0201, Duration::from_secs(3));
        let boot_cfg = match ctrl.query_mouse_config(Duration::from_millis(800)) {
            Ok(st) => st,
            Err(err) => {
                restore_dual(&ctrl);
                return (
                    Some(ctrl),
                    TestResultEntry::failed(
                        "T13",
                        "dataflash_reset_uart",
                        start.elapsed().as_secs_f64(),
                        format!(
                            "Controller 413D:2107 dropped or failed query during topology switch: {err}"
                        ),
                        None,
                    ),
                );
            }
        };
        if boot_cfg.topology != MouseTopology::BootOnly || !boot_cfg.configured {
            restore_dual(&ctrl);
            return (
                Some(ctrl),
                TestResultEntry::failed(
                    "T13",
                    "dataflash_reset_uart",
                    start.elapsed().as_secs_f64(),
                    format!(
                        "Expected BootOnly + configured=true before reset, got {:?}",
                        boot_cfg
                    ),
                    None,
                ),
            );
        }
        if boot_bcd != Some(0x0201) {
            restore_dual(&ctrl);
            return (
                Some(ctrl),
                TestResultEntry::failed(
                    "T13",
                    "dataflash_reset_uart",
                    start.elapsed().as_secs_f64(),
                    format!(
                        "Expected controlled bcdDevice=0x0201 for BootOnly, got {:?}",
                        boot_bcd.map(|v| format!("0x{v:04X}"))
                    ),
                    None,
                ),
            );
        }

        // 2. Open and flush optional UART1 serial probe before reset
        let serial = match uart_port {
            Some(port) => match SerialProbe::open(port) {
                Ok(s) => {
                    s.flush();
                    Some(s)
                }
                Err(err) => {
                    restore_dual(&ctrl);
                    return (
                        Some(ctrl),
                        TestResultEntry::failed(
                            "T13",
                            "dataflash_reset_uart",
                            start.elapsed().as_secs_f64(),
                            err,
                            None,
                        ),
                    );
                }
            },
            None => None,
        };

        // 3. MCU Reset (`CMD_RESET = 4`) and wait up to 3.5 s for re-enumeration
        let ctrl = match ctrl.reset_mcu_and_reconnect(Duration::from_millis(3500)) {
            Ok(reopened) => reopened,
            Err(err) => {
                return (
                    None,
                    TestResultEntry::failed(
                        "T13",
                        "dataflash_reset_uart",
                        start.elapsed().as_secs_f64(),
                        err,
                        None,
                    ),
                );
            }
        };

        // Wait for controlled side 413D:2108 to also finish enumerating after reset.
        let post_reset_bcd = wait_for_bcd_device(0x0201, Duration::from_secs(3));
        let controlled_online = is_controlled_present(None);

        let post_cfg = match ctrl.query_mouse_config(Duration::from_millis(800)) {
            Ok(st) => st,
            Err(err) => {
                return (
                    Some(ctrl),
                    TestResultEntry::failed(
                        "T13",
                        "dataflash_reset_uart",
                        start.elapsed().as_secs_f64(),
                        format!("Post-reset query_mouse_config failed: {err}"),
                        None,
                    ),
                );
            }
        };

        let uart_banner = match serial {
            Some(ref probe) => match probe.wait_for_boot_banner(Duration::from_secs(2)) {
                Ok(banner) => Some(Ok(banner)),
                Err(err) => Some(Err(err)),
            },
            None => None,
        };

        // 4. Factory Restore: restore Dual (0x0200, persist=true) & Master PER channel
        let restore_set_res = ctrl.set_mouse_config(
            MouseTopology::Dual,
            MouseConfigFlags::for_set(false, true),
            Duration::from_millis(800),
        );
        thread::sleep(Duration::from_millis(350));
        let restored_bcd = wait_for_bcd_device(0x0200, Duration::from_secs(3));
        let restored_cfg = ctrl.query_mouse_config(Duration::from_millis(800));
        let _ = ctrl.switch_usb_and_wait_idle(UsbSwitchMode::Controller, Duration::from_secs(3));

        let mut errs = Vec::new();
        if !controlled_online {
            errs.push("413D:2108 did not re-enumerate after MCU reset".to_string());
        }
        if post_cfg.topology != MouseTopology::BootOnly {
            errs.push(format!(
                "DataFlash persistence failed: expected BootOnly after reset, got {:?}",
                post_cfg.topology
            ));
        }
        if post_reset_bcd != Some(0x0201) {
            errs.push(format!(
                "Post-reset bcdDevice={:?}, expected 0x0201",
                post_reset_bcd.map(|v| format!("0x{v:04X}"))
            ));
        }
        if let Some(Err(uart_err)) = &uart_banner {
            errs.push(uart_err.clone());
        }
        if let Err(err) = restore_set_res {
            errs.push(format!("Factory restore to Dual failed: {err}"));
        }
        if restored_bcd != Some(0x0200) {
            errs.push(format!(
                "Factory restore bcdDevice={:?}, expected 0x0200",
                restored_bcd.map(|v| format!("0x{v:04X}"))
            ));
        }
        if let Ok(rcfg) = restored_cfg {
            if rcfg.topology != MouseTopology::Dual || !rcfg.configured {
                errs.push(format!("Factory restore verify failed: got {:?}", rcfg));
            }
        }

        let metrics = json!({
            "boot_only_bcd": boot_bcd.map(|v| format!("0x{v:04X}")),
            "post_reset_bcd": post_reset_bcd.map(|v| format!("0x{v:04X}")),
            "restored_dual_bcd": restored_bcd.map(|v| format!("0x{v:04X}")),
            "post_reset_topology": format!("{:?}", post_cfg.topology),
            "uart_checked": uart_port.is_some(),
            "uart_banner_ok": matches!(uart_banner, Some(Ok(_))),
        });

        let entry = if errs.is_empty() {
            let uart_note = if uart_port.is_some() {
                " + UART1 \"start\" OK"
            } else {
                ""
            };
            TestResultEntry::passed(
                "T13",
                "dataflash_reset_uart",
                start.elapsed().as_secs_f64(),
                format!(
                    "BootOnly persisted across MCU reset (0x0201 -> 0x0200 restored){uart_note}"
                ),
                Some(metrics),
            )
        } else {
            TestResultEntry::failed(
                "T13",
                "dataflash_reset_uart",
                start.elapsed().as_secs_f64(),
                errs.join("; "),
                Some(metrics),
            )
        };
        (Some(ctrl), entry)
    }

    pub fn run(cfg: CliConfig) -> u8 {
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        enable_ansi_stdout();
        print_banner(&cfg);

        let cancel = Arc::new(AtomicBool::new(false));
        let scroll_lock_dirty = Arc::new(AtomicBool::new(false));
        let active_temp_file = Arc::new(Mutex::new(None));

        let _ = GLOBAL_CLEANUP.set(GlobalCleanup {
            cancel: Arc::clone(&cancel),
            scroll_lock_dirty: Arc::clone(&scroll_lock_dirty),
            active_temp_file: Arc::clone(&active_temp_file),
        });
        unsafe {
            SetConsoleCtrlHandler(Some(console_ctrl_handler), 1);
        }
        let _sleep_guard = SleepInhibitGuard::activate();

        let suite_start = Instant::now();
        let (timestamp_rfc3339, file_stamp) = local_timestamps();
        let mut results: Vec<TestResultEntry> = Vec::new();

        let need_video = cfg.selected.contains(&TestCase::T03VideoColor)
            || cfg.selected.contains(&TestCase::T04VideoLiveFps);
        let need_audio = cfg.selected.contains(&TestCase::T05AudioLoopback);
        let need_hid = cfg.selected.contains(&TestCase::T06KeyboardLed)
            || cfg.selected.contains(&TestCase::T07MouseLoopback);
        let need_usb_switch = cfg.selected.contains(&TestCase::T08PerMasterStress)
            || cfg.selected.contains(&TestCase::T09PerDisconnected)
            || cfg.selected.contains(&TestCase::T10PerSlaveStress)
            || cfg.selected.contains(&TestCase::T11VbusProtection);
        let need_ctrl = cfg.selected.contains(&TestCase::T02FirmwareHandshake)
            || need_hid
            || need_usb_switch
            || cfg.selected.contains(&TestCase::T12Ws2812Led)
            || cfg.selected.contains(&TestCase::T13FlashResetUart);

        // --- Prerequisite preflight checks (Exit Code 2 if host setup is incomplete) ---
        if need_video {
            if let Err(err) = find_secondary_monitor() {
                eprintln!("{ANSI_RED}[PREREQ]{ANSI_RESET} {err}");
                eprintln!(
                    "  请先在 Windows 显示设置中将 MS2109 副屏设为「扩展这些显示器 (1920x1080 @ 60Hz, 100%)」。"
                );
                return EXIT_PREREQ;
            }
        }

        // --- Stage 1: T01 USB Topology ---
        let mut topology: Option<BoardTopology> = None;
        if cfg.selected.contains(&TestCase::T01UsbTopology) || need_usb_switch {
            let t01_start = Instant::now();
            match scan_board_topology() {
                Ok(topo) => {
                    if cfg.selected.contains(&TestCase::T01UsbTopology) {
                        let bcd_str = topo
                            .controlled_bcd_device
                            .map(|v| format!("0x{v:04X}"))
                            .unwrap_or_else(|| "unknown".to_string());
                        let entry = TestResultEntry::passed(
                            "T01",
                            "usb_topology",
                            t01_start.elapsed().as_secs_f64(),
                            format!(
                                "Master(2107 + {} {}) / Slave(2108 bcdDevice={bcd_str})",
                                topo.ms2109_name,
                                topo.ms2109_speed.label()
                            ),
                            Some(serde_json::to_value(&topo).unwrap_or(json!({}))),
                        );
                        print_entry(&entry);
                        results.push(entry);
                    }
                    topology = Some(topo);
                }
                Err(err) => {
                    if cfg.selected.contains(&TestCase::T01UsbTopology) {
                        let entry = TestResultEntry::failed(
                            "T01",
                            "usb_topology",
                            t01_start.elapsed().as_secs_f64(),
                            err,
                            None,
                        );
                        print_entry(&entry);
                        results.push(entry);
                    } else {
                        eprintln!("{ANSI_RED}[PREREQ]{ANSI_RESET} USB topology scan failed: {err}");
                        return EXIT_PREREQ;
                    }
                }
            }
        }

        // --- Open Controller HID 413D:2107 if needed ---
        let mut ctrl_opt: Option<CtrlHid> = if need_ctrl {
            match CtrlHid::open() {
                Ok(c) => Some(c),
                Err(err) => {
                    if cfg.selected.contains(&TestCase::T02FirmwareHandshake) {
                        let entry =
                            TestResultEntry::failed("T02", "firmware_handshake", 0.0, err, None);
                        print_entry(&entry);
                        results.push(entry);
                        None
                    } else {
                        eprintln!("{ANSI_RED}[PREREQ]{ANSI_RESET} {err}");
                        return EXIT_PREREQ;
                    }
                }
            }
        } else {
            None
        };

        // --- Stage 1.2: T02 Firmware Telemetry Handshake ---
        if cfg.selected.contains(&TestCase::T02FirmwareHandshake) {
            if let Some(ref ctrl) = ctrl_opt {
                let t02_start = Instant::now();
                let mcfg = ctrl.query_mouse_config(Duration::from_millis(800));
                let usbsw = ctrl.query_usb_switch(Duration::from_millis(800));
                let entry = match (mcfg, usbsw) {
                    (Ok(mc), Ok(sw)) => {
                        let mut errs = Vec::new();
                        if !ctrl.product_name.is_empty() && ctrl.product_name != "USB KVM Card" {
                            errs.push(format!(
                                "Unexpected controller product string {:?} (expected \"USB KVM Card\")",
                                ctrl.product_name
                            ));
                        }
                        if !mc.configured {
                            errs.push("controlled side configured == false".to_string());
                        }
                        if sw.hw_rev != protocol::USB_SWITCH_HW_REV {
                            errs.push(format!(
                                "hw_rev == {} (expected HW Rev {})",
                                sw.hw_rev,
                                protocol::USB_SWITCH_HW_REV
                            ));
                        }
                        if !sw.status.slave_vbus_present {
                            errs.push(
                                "slave_vbus_present == false (check PB4 divider / Slave cable)"
                                    .to_string(),
                            );
                        }
                        if sw.status.last_error != UsbSwitchError::None {
                            errs.push(format!(
                                "usb_switch last_error == {:?} (expected None)",
                                sw.status.last_error
                            ));
                        }
                        let metrics = json!({
                            "product": ctrl.product_name,
                            "hw_rev": sw.hw_rev,
                            "configured": mc.configured,
                            "topology": format!("{:?}", mc.topology),
                            "slave_vbus_present": sw.status.slave_vbus_present,
                            "switch_mode": sw.status.mode().label(),
                            "last_error": format!("{:?}", sw.status.last_error),
                        });
                        if errs.is_empty() {
                            TestResultEntry::passed(
                                "T02",
                                "firmware_handshake",
                                t02_start.elapsed().as_secs_f64(),
                                format!(
                                    "hw_rev={}, configured=true, slave_vbus_present=true, topology={:?}",
                                    sw.hw_rev, mc.topology
                                ),
                                Some(metrics),
                            )
                        } else {
                            TestResultEntry::failed(
                                "T02",
                                "firmware_handshake",
                                t02_start.elapsed().as_secs_f64(),
                                errs.join("; "),
                                Some(metrics),
                            )
                        }
                    }
                    (Err(e), _) | (_, Err(e)) => TestResultEntry::failed(
                        "T02",
                        "firmware_handshake",
                        t02_start.elapsed().as_secs_f64(),
                        e,
                        None,
                    ),
                };
                print_entry(&entry);
                results.push(entry);
            }
        }

        // --- Stage 2.1: T03 & T04 HDMI Video Loopback ---
        if need_video && !cancel.load(Ordering::Relaxed) {
            let v_start = Instant::now();
            match run_video_loopback(&cancel) {
                Ok((t03_res, t04_res)) => {
                    let elapsed = v_start.elapsed().as_secs_f64();
                    if cfg.selected.contains(&TestCase::T03VideoColor) {
                        let entry = match t03_res {
                            Ok(m) => TestResultEntry::passed(
                                "T03",
                                "hdmi_edid_and_color",
                                elapsed * 0.4,
                                format!(
                                    "{} ({}x{}) -> {} (1080p30 MJPEG={}, YUYV={})",
                                    m.monitor_name,
                                    m.monitor_width,
                                    m.monitor_height,
                                    m.capture_device,
                                    m.has_1080p30_mjpeg,
                                    m.has_yuyv_mode
                                ),
                                Some(serde_json::to_value(&m).unwrap_or(json!({}))),
                            ),
                            Err((e, m)) => TestResultEntry::failed(
                                "T03",
                                "hdmi_edid_and_color",
                                elapsed * 0.4,
                                e,
                                m.and_then(|v| serde_json::to_value(&v).ok()),
                            ),
                        };
                        print_entry(&entry);
                        results.push(entry);
                    }
                    if cfg.selected.contains(&TestCase::T04VideoLiveFps) {
                        let entry = match t04_res {
                            Ok(m) => TestResultEntry::passed(
                                "T04",
                                "hdmi_video_loopback",
                                elapsed * 0.6,
                                format!(
                                    "tokens={}/{}, avg_latency={}ms, fps={:.2}",
                                    m.tokens_matched, m.tokens_total, m.avg_latency_ms, m.fps
                                ),
                                Some(serde_json::to_value(&m).unwrap_or(json!({}))),
                            ),
                            Err((e, m)) => TestResultEntry::failed(
                                "T04",
                                "hdmi_video_loopback",
                                elapsed * 0.6,
                                e,
                                m.and_then(|v| serde_json::to_value(&v).ok()),
                            ),
                        };
                        print_entry(&entry);
                        results.push(entry);
                    }
                }
                Err(err) => {
                    let elapsed = v_start.elapsed().as_secs_f64();
                    if cfg.selected.contains(&TestCase::T03VideoColor) {
                        let entry = TestResultEntry::failed(
                            "T03",
                            "hdmi_edid_and_color",
                            elapsed,
                            err.clone(),
                            None,
                        );
                        print_entry(&entry);
                        results.push(entry);
                    }
                    if cfg.selected.contains(&TestCase::T04VideoLiveFps) {
                        let entry = TestResultEntry::failed(
                            "T04",
                            "hdmi_video_loopback",
                            elapsed,
                            err,
                            None,
                        );
                        print_entry(&entry);
                        results.push(entry);
                    }
                }
            }
        }

        // --- Stage 2.2: T05 HDMI Audio Loopback ---
        if need_audio && !cancel.load(Ordering::Relaxed) {
            let a_start = Instant::now();
            let entry = match run_audio_loopback(cfg.hdmi_audio_out.as_deref(), &cancel) {
                Ok(m) => TestResultEntry::passed(
                    "T05",
                    "hdmi_audio_loopback",
                    a_start.elapsed().as_secs_f64(),
                    format!(
                        "noise_rms={:.4}, L={:.1}Hz (SNR {:.1}dB){}",
                        m.noise_rms,
                        m.left.peak_hz,
                        m.left.snr_db,
                        m.right
                            .as_ref()
                            .map(|r| format!(", R={:.1}Hz (SNR {:.1}dB)", r.peak_hz, r.snr_db))
                            .unwrap_or_default()
                    ),
                    Some(serde_json::to_value(&m).unwrap_or(json!({}))),
                ),
                Err((err, m)) => TestResultEntry::failed(
                    "T05",
                    "hdmi_audio_loopback",
                    a_start.elapsed().as_secs_f64(),
                    err,
                    m.and_then(|v| serde_json::to_value(&v).ok()),
                ),
            };
            print_entry(&entry);
            results.push(entry);
        }

        // --- Stage 3: T06 & T07 Dual-Port HID Loopback ---
        if need_hid && !cancel.load(Ordering::Relaxed) {
            if let Some(ref ctrl) = ctrl_opt {
                let h_start = Instant::now();
                let (t06_res, t07_res) = run_hid_loopback(ctrl, &scroll_lock_dirty);
                let elapsed = h_start.elapsed().as_secs_f64();

                if cfg.selected.contains(&TestCase::T06KeyboardLed) {
                    let entry = match t06_res {
                        Ok(m) => TestResultEntry::passed(
                            "T06",
                            "hid_keyboard_led_loopback",
                            elapsed * 0.5,
                            "F20/F24 make+break OK; Scroll Lock CMD_KEYBOARD_LEDS flipped & restored",
                            Some(serde_json::to_value(&m).unwrap_or(json!({}))),
                        ),
                        Err((err, m)) => TestResultEntry::failed(
                            "T06",
                            "hid_keyboard_led_loopback",
                            elapsed * 0.5,
                            err,
                            m.and_then(|v| serde_json::to_value(&v).ok()),
                        ),
                    };
                    print_entry(&entry);
                    results.push(entry);
                }

                if cfg.selected.contains(&TestCase::T07MouseLoopback) {
                    let entry = match t07_res {
                        Ok(m) => TestResultEntry::passed(
                            "T07",
                            "hid_mouse_loopback",
                            elapsed * 0.5,
                            format!(
                                "Abs err={:.3}%, Rel=(+20,+10)/(-20,-10), Wheel=±120, LeftClick OK",
                                m.abs_error_pct
                            ),
                            Some(serde_json::to_value(&m).unwrap_or(json!({}))),
                        ),
                        Err((err, m)) => TestResultEntry::failed(
                            "T07",
                            "hid_mouse_loopback",
                            elapsed * 0.5,
                            err,
                            m.and_then(|v| serde_json::to_value(&v).ok()),
                        ),
                    };
                    print_entry(&entry);
                    results.push(entry);
                }
            }
        }

        // --- Stage 4: T08–T11 PER USB Switch & 1 GiB Stress ---
        if need_usb_switch && !cancel.load(Ordering::Relaxed) {
            if let (Some(ref ctrl), Some(ref topo)) = (&ctrl_opt, &topology) {
                let stress_cfg = UsbStressConfig {
                    size_mib: cfg.usb_size_mib,
                    min_write_mbps: cfg.usb_min_write_mbps,
                    min_read_mbps: cfg.usb_min_read_mbps,
                };

                // Quick pre-check: if no marked drive is visible yet and PER is Disconnected,
                // switching in T08 will bring it online; if T08 is skipped (e.g. --only t10),
                // T10 will bring it online on Slave. If --only usb-switch has no drive attached at all,
                // detect cleanly before failing T08 when PER is already connected.
                let mut last_disk_usb_id: Option<String> =
                    find_marked_test_drive(None).map(|(loc, _)| loc.usb_instance_id);

                if cfg.selected.contains(&TestCase::T08PerMasterStress)
                    && !cancel.load(Ordering::Relaxed)
                {
                    let start = Instant::now();
                    let entry = match run_t08_master_stress(
                        ctrl,
                        &topo.master_hub,
                        stress_cfg,
                        &active_temp_file,
                        &cancel,
                    ) {
                        Ok((m, usb_id)) => {
                            last_disk_usb_id = Some(usb_id);
                            TestResultEntry::passed(
                                "T08",
                                "per_usb_master_1g",
                                start.elapsed().as_secs_f64(),
                                format!(
                                    "{} ({}) {} MiB: W={:.2} MB/s, R={:.2} MB/s, 0 bit errors",
                                    m.drive_letter, m.speed, m.size_mib, m.write_mbps, m.read_mbps
                                ),
                                Some(serde_json::to_value(&m).unwrap_or(json!({}))),
                            )
                        }
                        Err((err, m)) => {
                            if err.contains(TEST_DRIVE_MARKER)
                                && !cfg.selected.contains(&TestCase::T01UsbTopology)
                            {
                                eprintln!("{ANSI_RED}[PREREQ]{ANSI_RESET} {err}");
                                return EXIT_PREREQ;
                            }
                            TestResultEntry::failed(
                                "T08",
                                "per_usb_master_1g",
                                start.elapsed().as_secs_f64(),
                                err,
                                m.and_then(|v| serde_json::to_value(&v).ok()),
                            )
                        }
                    };
                    print_entry(&entry);
                    results.push(entry);
                }

                if cfg.selected.contains(&TestCase::T09PerDisconnected)
                    && !cancel.load(Ordering::Relaxed)
                {
                    let start = Instant::now();
                    let entry = match run_t09_disconnected_isolation(
                        ctrl,
                        last_disk_usb_id.as_deref(),
                        &cancel,
                    ) {
                        Ok(detail) => TestResultEntry::passed(
                            "T09",
                            "per_usb_disconnected",
                            start.elapsed().as_secs_f64(),
                            detail,
                            None,
                        ),
                        Err(err) => TestResultEntry::failed(
                            "T09",
                            "per_usb_disconnected",
                            start.elapsed().as_secs_f64(),
                            err,
                            None,
                        ),
                    };
                    print_entry(&entry);
                    results.push(entry);
                }

                if cfg.selected.contains(&TestCase::T10PerSlaveStress)
                    && !cancel.load(Ordering::Relaxed)
                {
                    let start = Instant::now();
                    let entry = match run_t10_slave_stress(
                        ctrl,
                        &topo.slave_hub,
                        stress_cfg,
                        &active_temp_file,
                        &cancel,
                    ) {
                        Ok((m, _usb_id)) => TestResultEntry::passed(
                            "T10",
                            "per_usb_slave_1g",
                            start.elapsed().as_secs_f64(),
                            format!(
                                "{} ({}) {} MiB: W={:.2} MB/s, R={:.2} MB/s, 0 bit errors",
                                m.drive_letter, m.speed, m.size_mib, m.write_mbps, m.read_mbps
                            ),
                            Some(serde_json::to_value(&m).unwrap_or(json!({}))),
                        ),
                        Err((err, m)) => TestResultEntry::failed(
                            "T10",
                            "per_usb_slave_1g",
                            start.elapsed().as_secs_f64(),
                            err,
                            m.and_then(|v| serde_json::to_value(&v).ok()),
                        ),
                    };
                    print_entry(&entry);
                    results.push(entry);
                }

                if cfg.selected.contains(&TestCase::T11VbusProtection)
                    && !cancel.load(Ordering::Relaxed)
                {
                    let entry = if cfg.skip_manual {
                        // Restore Master channel cleanly when skipping manual unplug test.
                        let _ = ctrl.switch_usb_and_wait_idle(
                            UsbSwitchMode::Controller,
                            Duration::from_secs(3),
                        );
                        TestResultEntry::skipped(
                            "T11",
                            "slave_vbus_protection_and_u8_reverse_block",
                            "Skipped via --skip-manual",
                        )
                    } else {
                        let start = Instant::now();
                        match run_t11_vbus_protection_and_u8_check(
                            ctrl,
                            &topo.master_hub,
                            &topo.slave_hub,
                            &cancel,
                        ) {
                            Ok(m) => TestResultEntry::passed(
                                "T11",
                                "slave_vbus_protection_and_u8_reverse_block",
                                start.elapsed().as_secs_f64(),
                                "SLV_VBUS_LOST + NO_SLAVE_VBUS + U8 reverse-block OK + Type-C flip OK",
                                Some(serde_json::to_value(&m).unwrap_or(json!({}))),
                            ),
                            Err((err, m)) => TestResultEntry::failed(
                                "T11",
                                "slave_vbus_protection_and_u8_reverse_block",
                                start.elapsed().as_secs_f64(),
                                err,
                                m.and_then(|v| serde_json::to_value(&v).ok()),
                            ),
                        }
                    };
                    print_entry(&entry);
                    results.push(entry);
                }
            }
        }

        // --- Stage 5.1: T12 WS2812B 4-color check ---
        if cfg.selected.contains(&TestCase::T12Ws2812Led) && !cancel.load(Ordering::Relaxed) {
            if let Some(ref ctrl) = ctrl_opt {
                let entry = run_t12_ws2812(ctrl, cfg.skip_manual);
                print_entry(&entry);
                results.push(entry);
            }
        }

        // --- Stage 5.2–5.4: T13 DataFlash + MCU Reset + Optional UART1 + Factory Restore ---
        if cfg.selected.contains(&TestCase::T13FlashResetUart) && !cancel.load(Ordering::Relaxed) {
            if let Some(ctrl) = ctrl_opt.take() {
                let (reopened, entry) = run_t13_flash_reset_uart(ctrl, cfg.uart_port.as_deref());
                ctrl_opt = reopened;
                print_entry(&entry);
                results.push(entry);
            }
        }

        if let Some(ref ctrl) = ctrl_opt {
            ctrl.send_neutral_release();
        }

        let interrupted = cancel.load(Ordering::Relaxed);
        let overall_pass = !interrupted && !results.is_empty() && results.iter().all(|r| r.pass);
        let duration_sec = round2(suite_start.elapsed().as_secs_f64());

        let report = TestReport {
            board_id: cfg.board_id.clone(),
            timestamp: timestamp_rfc3339,
            overall_pass,
            duration_sec,
            environment: ReportEnvironment {
                os: detect_os_label(),
                usb_test_size_mib: cfg.usb_size_mib,
                master_hub: topology.as_ref().map(|t| t.master_hub.clone()),
                slave_hub: topology.as_ref().map(|t| t.slave_hub.clone()),
                uart_port: cfg.uart_port.clone(),
            },
            results,
        };

        println!();
        println!("{ANSI_BOLD_CYAN}================================================================={ANSI_RESET}");
        if interrupted {
            println!("{ANSI_YELLOW}  RESULT: INTERRUPTED ({duration_sec:.1}s){ANSI_RESET}");
        } else if overall_pass {
            println!(
                "{ANSI_GREEN}  RESULT: ALL PASSED ({duration_sec:.1}s) — Board {} READY{ANSI_RESET}",
                cfg.board_id
            );
        } else {
            let failed_ids: Vec<&str> = report
                .results
                .iter()
                .filter(|r| !r.pass)
                .map(|r| r.id.as_str())
                .collect();
            println!(
                "{ANSI_RED}  RESULT: FAILED ({duration_sec:.1}s) — Failed: {}{ANSI_RESET}",
                failed_ids.join(", ")
            );
        }
        match report.save_to_dir(&cfg.report_dir, &file_stamp) {
            Ok(path) => println!("  Report saved   : {}", path.display()),
            Err(err) => eprintln!("  {ANSI_RED}[WARN]{ANSI_RESET} {err}"),
        }
        println!("{ANSI_BOLD_CYAN}================================================================={ANSI_RESET}");

        if overall_pass {
            EXIT_PASS
        } else {
            EXIT_FAIL
        }
    }
}

fn main() -> ExitCode {
    env_logger::init();
    let cfg = match parse_args(std::env::args().skip(1)) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("Argument error: {err}");
            return ExitCode::from(EXIT_PREREQ);
        }
    };
    if cfg.show_help {
        print_usage();
        return ExitCode::from(EXIT_PASS);
    }

    #[cfg(windows)]
    {
        ExitCode::from(runner::run(cfg))
    }

    #[cfg(not(windows))]
    {
        eprintln!(
            "kvm-selftest is designed for Windows 10/11 (SetupAPI, Raw Input, WASAPI, Media Foundation UVC)."
        );
        eprintln!("Build on Windows with: cargo build --release -p kvm-selftest");
        ExitCode::from(EXIT_PREREQ)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_and_custom_cli_flags() {
        let def = parse_args(std::iter::empty::<&str>()).expect("defaults");
        assert_eq!(def.board_id, "REV2-UNKNOWN");
        assert_eq!(def.usb_size_mib, 1024);
        assert_eq!(def.selected.len(), TestCase::ALL.len());
        assert!(!def.skip_manual);

        let custom = parse_args([
            "--board-id",
            "REV2-002",
            "--usb-size-mb",
            "64",
            "--usb-min-write-mbps",
            "20",
            "--usb-min-read-mbps",
            "28.5",
            "--uart-port",
            "COM5",
            "--hdmi-audio-out",
            "MS2109",
            "--skip-manual",
            "--only",
            "video,audio,t12",
            "--report-dir",
            "out/reports",
        ])
        .expect("custom args");
        assert_eq!(custom.board_id, "REV2-002");
        assert_eq!(custom.usb_size_mib, 64);
        assert!((custom.usb_min_write_mbps - 20.0).abs() < 1e-6);
        assert!((custom.usb_min_read_mbps - 28.5).abs() < 1e-6);
        assert_eq!(custom.uart_port.as_deref(), Some("COM5"));
        assert_eq!(custom.hdmi_audio_out.as_deref(), Some("MS2109"));
        assert!(custom.skip_manual);
        assert_eq!(custom.report_dir, PathBuf::from("out/reports"));
        assert!(custom.selected.contains(&TestCase::T03VideoColor));
        assert!(custom.selected.contains(&TestCase::T04VideoLiveFps));
        assert!(custom.selected.contains(&TestCase::T05AudioLoopback));
        assert!(custom.selected.contains(&TestCase::T12Ws2812Led));
        assert!(!custom.selected.contains(&TestCase::T08PerMasterStress));
    }

    #[test]
    fn rejects_invalid_cli_flags_and_filters() {
        assert!(parse_args(["--usb-size-mb", "0"]).is_err());
        assert!(parse_args(["--only", "nonexistent"]).is_err());
        assert!(parse_args(["--unknown-flag"]).is_err());
    }
}
