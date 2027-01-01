//! Structured JSON test report generation and Board2 hardware failure troubleshooting matrix.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Top-level JSON report persisted per tested Board2 PCB.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestReport {
    pub board_id: String,
    pub timestamp: String,
    pub overall_pass: bool,
    pub duration_sec: f64,
    pub environment: ReportEnvironment,
    pub results: Vec<TestResultEntry>,
}

/// Environment snapshot captured alongside test results.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportEnvironment {
    pub os: String,
    pub usb_test_size_mib: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub master_hub: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slave_hub: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uart_port: Option<String>,
}

/// Result record for one test case (`T01`..`T13`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestResultEntry {
    pub id: String,
    pub name: String,
    pub pass: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub skipped: bool,
    pub duration_sec: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub troubleshooting: Vec<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl TestResultEntry {
    pub fn passed(
        id: impl Into<String>,
        name: impl Into<String>,
        duration_sec: f64,
        detail: impl Into<String>,
        metrics: Option<Value>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            pass: true,
            skipped: false,
            duration_sec: round2(duration_sec),
            detail: Some(detail.into()),
            metrics,
            troubleshooting: Vec::new(),
        }
    }

    pub fn failed(
        id: impl Into<String>,
        name: impl Into<String>,
        duration_sec: f64,
        detail: impl Into<String>,
        metrics: Option<Value>,
    ) -> Self {
        let id_str = id.into();
        let detail_str = detail.into();
        let troubleshooting = troubleshoot_hints(&id_str, &detail_str);
        Self {
            id: id_str,
            name: name.into(),
            pass: false,
            skipped: false,
            duration_sec: round2(duration_sec),
            detail: Some(detail_str),
            metrics,
            troubleshooting,
        }
    }

    pub fn skipped(
        id: impl Into<String>,
        name: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            pass: true,
            skipped: true,
            duration_sec: 0.0,
            detail: Some(reason.into()),
            metrics: None,
            troubleshooting: Vec::new(),
        }
    }
}

impl TestReport {
    /// Writes the report JSON to `<report_dir>/<board_id>_<YYYYMMDD-HHMMSS>.json`.
    pub fn save_to_dir(&self, report_dir: &Path, file_stamp: &str) -> Result<PathBuf, String> {
        fs::create_dir_all(report_dir).map_err(|err| {
            format!(
                "Failed to create report directory {}: {err}",
                report_dir.display()
            )
        })?;
        let safe_id = sanitize_board_id(&self.board_id);
        let filename = format!("{safe_id}_{file_stamp}.json");
        let path = report_dir.join(filename);
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| format!("Failed to serialize test report JSON: {err}"))?;
        fs::write(&path, json)
            .map_err(|err| format!("Failed to write test report {}: {err}", path.display()))?;
        Ok(path)
    }
}

/// Maps a failed test ID and symptom message to Board2 PCB hardware troubleshooting suggestions
/// matching Section 6 of the Board2 test specification.
pub fn troubleshoot_hints(test_id: &str, detail: &str) -> Vec<String> {
    let lower = detail.to_ascii_lowercase();
    let mut hints = Vec::new();

    match test_id {
        "T01" => {
            if lower.contains("master hub") || (lower.contains("2107") && lower.contains("ms2109"))
            {
                hints.push(
                    "检查 Master Type-C 焊盘、CC 5.1kΩ 下拉电阻及 Master 侧 CH334F（供电、晶振、复位、上行 D+/D-）"
                        .to_string(),
                );
            }
            if lower.contains("ms2109") && (lower.contains("missing") || lower.contains("未找到"))
            {
                hints.push(
                    "检查 MS2109 3.3V/1.8V 供电、24 MHz 晶振以及 MS2109 至 Master CH334F 差分线"
                        .to_string(),
                );
            }
            if lower.contains("ms2109-pro")
                || lower.contains("eeprom")
                || lower.contains("full-speed")
                || lower.contains("high-speed")
                || lower.contains("speed")
            {
                hints.push(
                    "检查 MS2109 外部 EEPROM 虚焊/未烧录 ms2109-pro.bin/I2C 上拉异常，或高速差分线虚焊"
                        .to_string(),
                );
            }
            if lower.contains("2107") {
                hints.push(
                    "检查 CH582F 供电/32 MHz 晶振/固件是否已烧录，或 USB2 (PB13/PB12) 虚焊"
                        .to_string(),
                );
            }
            if lower.contains("2108") || lower.contains("slave") {
                hints.push(
                    "检查 Slave Type-C 焊盘、Slave 侧 CH334F 或 CH582F USB1 (PB11/PB10) 虚焊"
                        .to_string(),
                );
            }
            if hints.is_empty() {
                hints.push(
                    "检查双 CH334F 供电/晶振、CH582F USB1/USB2 差分线以及 MS2109 EEPROM 配置"
                        .to_string(),
                );
            }
        }
        "T02" => {
            if lower.contains("slave_vbus") || lower.contains("vbus") {
                hints.push(
                    "检查 PB4 的 47k/47k 分压电阻虚焊/错值，或 CH582F PB4 引脚虚焊".to_string(),
                );
            }
            if lower.contains("hw_rev") {
                hints.push("确认烧录的是 Board2 量产固件（hw_rev 必须为 2）".to_string());
            }
            if lower.contains("configured") {
                hints.push(
                    "检查 Slave USB 线连接、Slave CH334F 及 CH582F USB1 枚举状态".to_string(),
                );
            }
            if hints.is_empty() {
                hints.push(
                    "检查 413D:2107 HID 控制通道是否被其他客户端占用，以及固件版本是否为 Board2"
                        .to_string(),
                );
            }
        }
        "T03" | "T04" => {
            if lower.contains("secondary") || lower.contains("monitor") || lower.contains("副屏")
            {
                hints.push("检查 HDMI 座子 HPD、+5V、DDC_SDA / DDC_SCL 虚焊，以及 Windows 显示设置是否为扩展模式".to_string());
            } else {
                hints.push(
                    "检查 HDMI 座子 TMDS D0/D1/D2/CLK 或 ESD 阵列连锡/虚焊（彩条/缺色/花屏/掉帧）"
                        .to_string(),
                );
            }
        }
        "T05" => {
            hints.push(
                "检查 MS2109 音频端点是否正常、Windows HDMI 音频输出是否已启用且未静音、或模拟/电源滤波不良"
                    .to_string(),
            );
        }
        "T06" | "T07" => {
            hints.push(
                "检查 413D:2108 复合设备接口（IF0 键盘 / IF1 相对鼠标 / IF2 绝对鼠标）枚举是否完整，或 EP1/EP2/EP3 是否存在驱动冲突"
                    .to_string(),
            );
        }
        "T08" => {
            hints.push(
                "检查 PA4 -> U6 (LM73100)、PA15 -> U4 (TS3USB221A OE#)、U6 供电电容/ILIM 限流电阻、U4 1D 差分线及 PER USB 座虚焊"
                    .to_string(),
            );
        }
        "T09" => {
            hints.push(
                "检查 U6/U8 (LM73100) 是否击穿/引脚连锡导致关不断，或 PA15 -> U4 OE# 对地短路粘连低电平"
                    .to_string(),
            );
        }
        "T10" => {
            hints.push(
                "检查 PA5 -> U8 (LM73100)、PA14 -> U4 S、U4 2D 差分通路、U8 限流电阻/电容或 Slave CH334F 下行口虚焊"
                    .to_string(),
            );
        }
        "T11" => {
            if lower.contains("倒灌") || lower.contains("reverse") || lower.contains("u8") {
                hints.push(
                    "严重警告：U8 (LM73100) 贴反、引脚桥连或击穿，导致 PER_VBUS 反向倒灌至 SLV_VBUS！切勿继续带负载双机混插！"
                        .to_string(),
                );
            }
            if lower.contains("翻面") || lower.contains("flip") || lower.contains("2108") {
                hints.push(
                    "检查 Slave Type-C 另一面 D+/D- 引脚虚焊，或 CC1/CC2 5.1kΩ 下拉电阻有一颗虚焊"
                        .to_string(),
                );
            }
            if hints.is_empty() {
                hints.push(
                    "检查 PB4 47k/47k 分压检测链路、U8 (LM73100) 反向阻断及 Slave Type-C 正反面引脚"
                        .to_string(),
                );
            }
        }
        "T12" => {
            hints.push(
                "检查 PA13 虚焊、WS2812B 供电/GND 虚焊，或热风枪温度过高损坏灯珠内部单色晶粒"
                    .to_string(),
            );
        }
        "T13" => {
            if lower.contains("uart") || lower.contains("start") || lower.contains("串口") {
                hints.push(
                    "检查 PA9 UART1 TX 焊盘/串口线连接，或 CH582F 外部晶振频偏导致 115200 波特率乱码"
                        .to_string(),
                );
            } else {
                hints.push(
                    "检查 CH582F 内部 DataFlash 擦写、外部晶振频偏以及受控端 USB1 重枚举链路"
                        .to_string(),
                );
            }
        }
        _ => {}
    }

    hints
}

pub fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub fn sanitize_board_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "B2-UNKNOWN".to_string()
    } else {
        cleaned
    }
}

/// Returns `(rfc3339_local, filename_stamp)` formatted as e.g.
/// `("2027-01-01T15:30:00+08:00", "20270101-153000")`.
pub fn local_timestamps() -> (String, String) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};

        const TIME_ZONE_ID_STANDARD: u32 = 1;
        const TIME_ZONE_ID_DAYLIGHT: u32 = 2;

        let mut st = SYSTEMTIME::default();
        // SAFETY: `GetLocalTime` only writes into the caller-provided struct.
        unsafe { GetLocalTime(&mut st) };

        let mut tzi: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `GetTimeZoneInformation` writes into `tzi`.
        let tz_id = unsafe { GetTimeZoneInformation(&mut tzi) };
        let bias_min = match tz_id {
            TIME_ZONE_ID_DAYLIGHT => tzi.Bias + tzi.DaylightBias,
            TIME_ZONE_ID_STANDARD => tzi.Bias + tzi.StandardBias,
            _ => tzi.Bias,
        };
        // Windows `Bias` is UTC - Local (in minutes), so RFC3339 offset is `-bias_min`.
        let offset_min = -bias_min;
        let sign = if offset_min >= 0 { '+' } else { '-' };
        let abs_min = offset_min.abs();
        let oh = abs_min / 60;
        let om = abs_min % 60;

        let rfc3339 = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{}{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, sign, oh, om
        );
        let stamp = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        );
        (rfc3339, stamp)
    }

    #[cfg(not(windows))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let (y, m, d, hh, mm, ss) = unix_secs_to_utc(secs);
        (
            format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z"),
            format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}"),
        )
    }
}

/// Detects the current Windows OS label (`Windows 11` / `Windows 10` / fallback).
pub fn detect_os_label() -> String {
    #[cfg(windows)]
    {
        // Use RtlGetVersion from ntdll.dll so the true build number is returned without manifest shimming.
        #[repr(C)]
        struct Osversioninfoexw {
            dw_os_version_info_size: u32,
            dw_major_version: u32,
            dw_minor_version: u32,
            dw_build_number: u32,
            dw_platform_id: u32,
            sz_csd_version: [u16; 128],
            w_service_pack_major: u16,
            w_service_pack_minor: u16,
            w_suite_mask: u16,
            w_product_type: u8,
            w_reserved: u8,
        }
        #[link(name = "ntdll")]
        extern "system" {
            fn RtlGetVersion(lpVersionInformation: *mut Osversioninfoexw) -> i32;
        }
        let mut info: Osversioninfoexw = unsafe { std::mem::zeroed() };
        info.dw_os_version_info_size = std::mem::size_of::<Osversioninfoexw>() as u32;
        // SAFETY: properly sized struct passed to ntdll!RtlGetVersion.
        if unsafe { RtlGetVersion(&mut info) } == 0 {
            if info.dw_major_version == 10 && info.dw_build_number >= 22000 {
                return format!("Windows 11 (Build {})", info.dw_build_number);
            }
            if info.dw_major_version == 10 {
                return format!("Windows 10 (Build {})", info.dw_build_number);
            }
            return format!(
                "Windows {}.{} (Build {})",
                info.dw_major_version, info.dw_minor_version, info.dw_build_number
            );
        }
        "Windows".to_string()
    }

    #[cfg(not(windows))]
    {
        std::env::consts::OS.to_string()
    }
}

#[cfg(not(windows))]
fn unix_secs_to_utc(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hh = (rem / 3600) as u32;
    let mm = ((rem % 3600) / 60) as u32;
    let ss = (rem % 60) as u32;
    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d, hh, mm, ss)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_board_id_replaces_unsafe_path_chars() {
        assert_eq!(sanitize_board_id("B2-001"), "B2-001");
        assert_eq!(sanitize_board_id("B2/001:test"), "B2_001_test");
        assert_eq!(sanitize_board_id(""), "B2-UNKNOWN");
    }

    #[test]
    fn troubleshoot_matrix_flags_u8_reverse_blocking() {
        let hints = troubleshoot_hints(
            "T11",
            "U8 reverse-current block FAILED: slave_vbus_present became true while Slave unplugged",
        );
        assert!(hints
            .iter()
            .any(|h| h.contains("LM73100") && h.contains("倒灌")));
    }

    #[test]
    fn troubleshoot_matrix_covers_every_stage() {
        for id in [
            "T01", "T02", "T03", "T04", "T05", "T06", "T07", "T08", "T09", "T10", "T11", "T12",
            "T13",
        ] {
            let hints = troubleshoot_hints(id, "generic failure");
            assert!(!hints.is_empty(), "missing troubleshooting hints for {id}");
        }
    }

    #[test]
    fn report_serializes_expected_schema() {
        let report = TestReport {
            board_id: "B2-001".to_string(),
            timestamp: "2027-01-01T15:30:00+08:00".to_string(),
            overall_pass: true,
            duration_sec: 148.6,
            environment: ReportEnvironment {
                os: "Windows 11".to_string(),
                usb_test_size_mib: 1024,
                master_hub: Some("USB\\VID_1A86&PID_8091\\1".to_string()),
                slave_hub: Some("USB\\VID_1A86&PID_8091\\2".to_string()),
                uart_port: None,
            },
            results: vec![TestResultEntry::passed(
                "T01",
                "usb_topology",
                1.234,
                "Master(2107+MS2109-Pro HS) / Slave(2108)",
                None,
            )],
        };
        let value: Value = serde_json::to_value(&report).expect("serialize");
        assert_eq!(value["board_id"], "B2-001");
        assert_eq!(value["overall_pass"], true);
        assert_eq!(value["results"][0]["id"], "T01");
        assert!(value["results"][0].get("skipped").is_none());
        assert!(value["results"][0].get("troubleshooting").is_none());
    }
}
