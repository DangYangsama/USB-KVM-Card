//! Stage 2.1 (`T03` & `T04`): Secondary-display HDMI pattern rendering + UVC (`nokhwa`) capture
//! verification (4-quadrant RGB channel check, 3× dynamic 4×4 live-frame token decoding, and
//! 2.0 s sustained 1080p MJPEG FPS stability check).

use serde::Serialize;

/// Mean RGB tuple (`0.0..=255.0`).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct MeanRgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

/// Analyzed RGB averages for the 4 quadrants (center 20% of each quadrant).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct QuadrantColors {
    pub red: MeanRgb,
    pub green: MeanRgb,
    pub blue: MeanRgb,
    pub white: MeanRgb,
}

/// Summary metrics for `T03` (HDMI EDID & 4-color block check).
#[derive(Debug, Clone, Serialize)]
pub struct ColorCheckMetrics {
    pub monitor_name: String,
    pub monitor_width: u32,
    pub monitor_height: u32,
    pub capture_device: String,
    pub has_1080p30_mjpeg: bool,
    pub has_yuyv_mode: bool,
    pub quadrants: QuadrantColors,
}

/// Summary metrics for `T04` (live 4×4 token decoding & sustained FPS).
#[derive(Debug, Clone, Serialize)]
pub struct LiveVideoMetrics {
    pub tokens_matched: usize,
    pub tokens_total: usize,
    pub avg_latency_ms: u64,
    pub max_latency_ms: u64,
    pub fps: f64,
    pub frames_captured: u64,
    pub decode_errors: u64,
}

/// Geometry of the centered 4×4 token box in normalized screen coordinates.
///
/// The pattern draws:
/// - Pure white background over the full secondary monitor
/// - A centered square black localization border spanning `TOKEN_OUTER_FRAC` of `min(w, h)`
/// - Inside the border (1 cell border thickness on each side, i.e. 6×6 total grid cells), a
///   4×4 interior grid of pure black (`0`) / pure white (`1`) cells.
pub const TOKEN_OUTER_FRAC: f64 = 0.60;

/// Computes the exact pixel rectangle `(x0, y0, size)` of the outer black border for a given
/// display or frame size.
pub fn token_outer_rect(width: u32, height: u32) -> (u32, u32, u32) {
    let min_dim = width.min(height) as f64;
    // Round to a multiple of 6 so every cell (4 interior + 2 border) has identical integer size.
    let cell = ((min_dim * TOKEN_OUTER_FRAC) / 6.0).floor().max(6.0) as u32;
    let size = cell * 6;
    let x0 = (width.saturating_sub(size)) / 2;
    let y0 = (height.saturating_sub(size)) / 2;
    (x0, y0, size)
}

/// Samples the center 20% box of a rectangular region `[rx0..rx1, ry0..ry1]` in an RGB8 buffer.
pub fn sample_region_center_20pct(
    width: u32,
    height: u32,
    rgb: &[u8],
    rx0: u32,
    ry0: u32,
    rx1: u32,
    ry1: u32,
) -> MeanRgb {
    let rw = rx1.saturating_sub(rx0);
    let rh = ry1.saturating_sub(ry0);
    let sx0 = (rx0 + (rw * 40) / 100).min(width.saturating_sub(1));
    let sx1 = (rx0 + (rw * 60) / 100).max(sx0 + 1).min(width);
    let sy0 = (ry0 + (rh * 40) / 100).min(height.saturating_sub(1));
    let sy1 = (ry0 + (rh * 60) / 100).max(sy0 + 1).min(height);

    let mut sum_r = 0u64;
    let mut sum_g = 0u64;
    let mut sum_b = 0u64;
    let mut count = 0u64;

    for y in sy0..sy1 {
        let row_base = (y as usize) * (width as usize) * 3;
        for x in sx0..sx1 {
            let idx = row_base + (x as usize) * 3;
            if idx + 2 < rgb.len() {
                sum_r += u64::from(rgb[idx]);
                sum_g += u64::from(rgb[idx + 1]);
                sum_b += u64::from(rgb[idx + 2]);
                count += 1;
            }
        }
    }

    if count == 0 {
        return MeanRgb {
            r: 0.0,
            g: 0.0,
            b: 0.0,
        };
    }
    let denom = count as f64;
    MeanRgb {
        r: sum_r as f64 / denom,
        g: sum_g as f64 / denom,
        b: sum_b as f64 / denom,
    }
}

/// Computes the 4-quadrant center-20% RGB averages from a single RGB8 frame.
pub fn analyze_quadrants(width: u32, height: u32, rgb: &[u8]) -> QuadrantColors {
    let half_w = width / 2;
    let half_h = height / 2;
    QuadrantColors {
        red: sample_region_center_20pct(width, height, rgb, 0, 0, half_w, half_h),
        green: sample_region_center_20pct(width, height, rgb, half_w, 0, width, half_h),
        blue: sample_region_center_20pct(width, height, rgb, 0, half_h, half_w, height),
        white: sample_region_center_20pct(width, height, rgb, half_w, half_h, width, height),
    }
}

/// Averages multiple `QuadrantColors` samples (e.g. 5 captured frames).
pub fn average_quadrants(samples: &[QuadrantColors]) -> QuadrantColors {
    if samples.is_empty() {
        let z = MeanRgb {
            r: 0.0,
            g: 0.0,
            b: 0.0,
        };
        return QuadrantColors {
            red: z,
            green: z,
            blue: z,
            white: z,
        };
    }
    let n = samples.len() as f64;
    let avg = |f: fn(&QuadrantColors) -> MeanRgb| MeanRgb {
        r: samples.iter().map(|s| f(s).r).sum::<f64>() / n,
        g: samples.iter().map(|s| f(s).g).sum::<f64>() / n,
        b: samples.iter().map(|s| f(s).b).sum::<f64>() / n,
    };
    QuadrantColors {
        red: avg(|s| s.red),
        green: avg(|s| s.green),
        blue: avg(|s| s.blue),
        white: avg(|s| s.white),
    }
}

/// Validates 4-quadrant RGB averages against the HW Rev 2 self-test specification:
/// - Red: `R >= 200, G <= 50, B <= 50`
/// - Green: `G >= 200, R <= 50, B <= 50`
/// - Blue: `B >= 200, R <= 50, G <= 50`
/// - White: `R >= 200, G >= 200, B >= 200`
pub fn validate_quadrants(q: &QuadrantColors) -> Result<(), String> {
    let mut errors = Vec::new();
    if !(q.red.r >= 200.0 && q.red.g <= 50.0 && q.red.b <= 50.0) {
        errors.push(format!(
            "Red quadrant RGB=({:.1},{:.1},{:.1}) expected R>=200,G<=50,B<=50",
            q.red.r, q.red.g, q.red.b
        ));
    }
    if !(q.green.g >= 200.0 && q.green.r <= 50.0 && q.green.b <= 50.0) {
        errors.push(format!(
            "Green quadrant RGB=({:.1},{:.1},{:.1}) expected G>=200,R<=50,B<=50",
            q.green.r, q.green.g, q.green.b
        ));
    }
    if !(q.blue.b >= 200.0 && q.blue.r <= 50.0 && q.blue.g <= 50.0) {
        errors.push(format!(
            "Blue quadrant RGB=({:.1},{:.1},{:.1}) expected B>=200,R<=50,G<=50",
            q.blue.r, q.blue.g, q.blue.b
        ));
    }
    if !(q.white.r >= 200.0 && q.white.g >= 200.0 && q.white.b >= 200.0) {
        errors.push(format!(
            "White quadrant RGB=({:.1},{:.1},{:.1}) expected R,G,B>=200",
            q.white.r, q.white.g, q.white.b
        ));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// Decodes the 16-bit 4×4 black/white token from a captured RGB8 frame.
///
/// Automatically locates the black localization border bounding box so minor scaling or overscan
/// does not disturb sampling, falling back to the exact centered geometry if needed.
pub fn decode_token_4x4(width: u32, height: u32, rgb: &[u8]) -> Result<u16, String> {
    if width < 24 || height < 24 || rgb.len() < (width as usize) * (height as usize) * 3 {
        return Err("Frame dimensions too small for 4x4 token decoding".to_string());
    }

    let luma = |x: u32, y: u32| -> f64 {
        let idx = ((y as usize) * (width as usize) + (x as usize)) * 3;
        0.299 * f64::from(rgb[idx])
            + 0.587 * f64::from(rgb[idx + 1])
            + 0.114 * f64::from(rgb[idx + 2])
    };

    // Locate the dark outer border using horizontal & vertical center crosshairs.
    let mid_x = width / 2;
    let mid_y = height / 2;
    let dark_threshold = 90.0;

    let mut left_x = None;
    for x in 0..width {
        if luma(x, mid_y) < dark_threshold {
            left_x = Some(x);
            break;
        }
    }
    let mut right_x = None;
    for x in (0..width).rev() {
        if luma(x, mid_y) < dark_threshold {
            right_x = Some(x);
            break;
        }
    }
    let mut top_y = None;
    for y in 0..height {
        if luma(mid_x, y) < dark_threshold {
            top_y = Some(y);
            break;
        }
    }
    let mut bottom_y = None;
    for y in (0..height).rev() {
        if luma(mid_x, y) < dark_threshold {
            bottom_y = Some(y);
            break;
        }
    }

    let (x0, y0, box_w, box_h) = match (left_x, right_x, top_y, bottom_y) {
        (Some(lx), Some(rx), Some(ty), Some(by)) if rx > lx + 24 && by > ty + 24 => {
            let bw = rx - lx + 1;
            let bh = by - ty + 1;
            let ratio = bw as f64 / bh as f64;
            if (0.75..=1.35).contains(&ratio) {
                (lx, ty, bw, bh)
            } else {
                let (dx, dy, ds) = token_outer_rect(width, height);
                (dx, dy, ds, ds)
            }
        }
        _ => {
            let (dx, dy, ds) = token_outer_rect(width, height);
            (dx, dy, ds, ds)
        }
    };

    // Verify the outer border itself is dark (guards against decoding a random bright image).
    let top_border_y = y0 + (box_h / 12).max(1);
    let border_luma = luma(x0 + box_w / 2, top_border_y.min(height - 1));
    if border_luma > 120.0 {
        return Err(format!(
            "Token localization border not dark enough (luma={border_luma:.1})"
        ));
    }

    // Interior 4x4 grid occupies cells [1..5, 1..5] inside the 6x6 outer box.
    let cell_w = box_w as f64 / 6.0;
    let cell_h = box_h as f64 / 6.0;
    let mut cell_lumas = [0.0f64; 16];
    let mut min_luma = f64::INFINITY;
    let mut max_luma = f64::NEG_INFINITY;

    for row in 0..4usize {
        for col in 0..4usize {
            let cx0 = (x0 as f64 + (col as f64 + 1.30) * cell_w).round() as u32;
            let cx1 = (x0 as f64 + (col as f64 + 1.70) * cell_w).round() as u32;
            let cy0 = (y0 as f64 + (row as f64 + 1.30) * cell_h).round() as u32;
            let cy1 = (y0 as f64 + (row as f64 + 1.70) * cell_h).round() as u32;

            let sx0 = cx0.min(width - 1);
            let sx1 = cx1.max(sx0 + 1).min(width);
            let sy0 = cy0.min(height - 1);
            let sy1 = cy1.max(sy0 + 1).min(height);

            let mut sum = 0.0f64;
            let mut cnt = 0u64;
            for y in sy0..sy1 {
                for x in sx0..sx1 {
                    sum += luma(x, y);
                    cnt += 1;
                }
            }
            let mean = if cnt > 0 { sum / cnt as f64 } else { 0.0 };
            let bit_idx = row * 4 + col;
            cell_lumas[bit_idx] = mean;
            min_luma = min_luma.min(mean);
            max_luma = max_luma.max(mean);
        }
    }

    if max_luma - min_luma < 80.0 {
        return Err(format!(
            "Insufficient 4x4 token contrast (min={min_luma:.1}, max={max_luma:.1})"
        ));
    }

    let threshold = (min_luma + max_luma) * 0.5;
    let mut token = 0u16;
    for (bit_idx, &val) in cell_lumas.iter().enumerate() {
        if val >= threshold {
            token |= 1u16 << bit_idx;
        }
    }
    Ok(token)
}

/// Generates 3 distinct, balanced (6..=10 set bits) pseudo-random 16-bit tokens from `seed`.
pub fn generate_test_tokens(mut seed: u64) -> [u16; 3] {
    let mut next_u64 = || {
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };

    let mut tokens = [0u16; 3];
    for i in 0..3 {
        loop {
            let candidate = (next_u64() & 0xFFFF) as u16;
            let ones = candidate.count_ones();
            let distinct = tokens[..i].iter().all(|&prev| prev != candidate);
            if (6..=10).contains(&ones) && distinct {
                tokens[i] = candidate;
                break;
            }
        }
    }
    tokens
}

#[cfg(windows)]
mod win {
    use std::ffi::OsString;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStringExt;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use nokhwa::pixel_format::RgbFormat;
    use nokhwa::utils::{
        ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
    };
    use nokhwa::Camera;
    use windows_sys::Win32::Devices::Display::{
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
        DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_TARGET_DEVICE_NAME,
        QDC_ONLY_ACTIVE_PATHS,
    };
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, EnumDisplayMonitors, FillRect,
        GetMonitorInfoW, InvalidateRect, UpdateWindow, HDC, HMONITOR, MONITORINFOEXW, PAINTSTRUCT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetWindowLongPtrW, PostMessageW, PostQuitMessage, RegisterClassW, SetWindowLongPtrW,
        TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, WM_APP, WM_DESTROY,
        WM_NCCREATE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_POPUP, WS_VISIBLE,
    };

    use super::{
        analyze_quadrants, average_quadrants, decode_token_4x4, generate_test_tokens,
        token_outer_rect, validate_quadrants, ColorCheckMetrics, LiveVideoMetrics,
    };

    const MONITORINFOF_PRIMARY: u32 = 1;
    const WM_PATTERN_UPDATE: u32 = WM_APP + 1;
    const WM_PATTERN_CLOSE: u32 = WM_APP + 2;

    /// Extended secondary monitor geometry & EDID friendly name.
    #[derive(Debug, Clone)]
    pub struct SecondaryMonitor {
        pub left: i32,
        pub top: i32,
        pub width: u32,
        pub height: u32,
        pub friendly_name: String,
    }

    fn from_wide_nul(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        OsString::from_wide(&buf[..len])
            .to_string_lossy()
            .into_owned()
    }

    fn query_active_display_target_names() -> Vec<String> {
        let mut num_paths = 0u32;
        let mut num_modes = 0u32;
        let status = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut num_paths, &mut num_modes)
        };
        if status != 0 || num_paths == 0 {
            return Vec::new();
        }
        let mut paths = vec![unsafe { zeroed::<DISPLAYCONFIG_PATH_INFO>() }; num_paths as usize];
        let mut modes = vec![unsafe { zeroed::<DISPLAYCONFIG_MODE_INFO>() }; num_modes as usize];
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut num_paths,
                paths.as_mut_ptr(),
                &mut num_modes,
                modes.as_mut_ptr(),
                ptr::null_mut(),
            )
        };
        if status != 0 {
            return Vec::new();
        }

        let mut names = Vec::new();
        for path in paths.iter().take(num_paths as usize) {
            let mut target_name: DISPLAYCONFIG_TARGET_DEVICE_NAME = unsafe { zeroed() };
            target_name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            };
            if unsafe { DisplayConfigGetDeviceInfo(&mut target_name.header) } == 0 {
                let name = from_wide_nul(&target_name.monitorFriendlyDeviceName);
                if !name.trim().is_empty() {
                    names.push(name);
                }
            }
        }
        names
    }

    /// Finds an active extended non-primary monitor (verifying HDMI HPD + DDC EDID).
    pub fn find_secondary_monitor() -> Result<SecondaryMonitor, String> {
        struct EnumState {
            monitors: Vec<SecondaryMonitor>,
        }
        unsafe extern "system" fn enum_proc(
            hmon: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> i32 {
            let state = &mut *(lparam as *mut EnumState);
            let mut info: MONITORINFOEXW = zeroed();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(hmon, &mut info.monitorInfo) != 0
                && (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) == 0
            {
                let r = info.monitorInfo.rcMonitor;
                let width = (r.right - r.left).max(0) as u32;
                let height = (r.bottom - r.top).max(0) as u32;
                let dev_name = from_wide_nul(&info.szDevice);
                state.monitors.push(SecondaryMonitor {
                    left: r.left,
                    top: r.top,
                    width,
                    height,
                    friendly_name: dev_name,
                });
            }
            1
        }

        let mut state = EnumState {
            monitors: Vec::new(),
        };
        unsafe {
            EnumDisplayMonitors(
                ptr::null_mut(),
                ptr::null(),
                Some(enum_proc),
                (&mut state as *mut EnumState) as LPARAM,
            );
        }

        if state.monitors.is_empty() {
            return Err(
                "No extended secondary monitor detected — verify HDMI cable & Windows Display \"Extend these displays\" (1920x1080 @ 60Hz)"
                    .to_string(),
            );
        }

        let edid_names = query_active_display_target_names();
        // Prefer any 1920x1080 secondary monitor; attach EDID friendly name if present.
        let mut chosen = state
            .monitors
            .iter()
            .find(|m| m.width == 1920 && m.height == 1080)
            .cloned()
            .unwrap_or_else(|| state.monitors[0].clone());

        if let Some(ms_edid) = edid_names.iter().find(|n| {
            let l = n.to_ascii_lowercase();
            l.contains("ms2109") || l.contains("macro") || l.contains("hdmi")
        }) {
            chosen.friendly_name = ms_edid.clone();
        } else if let Some(last_edid) = edid_names.last() {
            chosen.friendly_name = format!("{} ({})", chosen.friendly_name, last_edid);
        }

        Ok(chosen)
    }

    #[derive(Clone, Copy)]
    enum PatternMode {
        FourQuadrants,
        Token4x4(u16),
    }

    struct PatternState {
        /// Encoded mode: `0xFFFF_FFFF` = FourQuadrants, else `token as u32`.
        encoded: AtomicU32,
    }

    impl PatternState {
        fn mode(&self) -> PatternMode {
            let raw = self.encoded.load(Ordering::SeqCst);
            if raw == u32::MAX {
                PatternMode::FourQuadrants
            } else {
                PatternMode::Token4x4((raw & 0xFFFF) as u16)
            }
        }
    }

    fn rgb_colorref(r: u8, g: u8, b: u8) -> u32 {
        u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
    }

    unsafe fn paint_pattern(hwnd: HWND, mode: PatternMode) {
        let mut ps: PAINTSTRUCT = zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rect);
        let w = (rect.right - rect.left).max(1);
        let h = (rect.bottom - rect.top).max(1);

        let fill = |x0: i32, y0: i32, x1: i32, y1: i32, r: u8, g: u8, b: u8| {
            let brush = CreateSolidBrush(rgb_colorref(r, g, b));
            let rc = RECT {
                left: x0,
                top: y0,
                right: x1,
                bottom: y1,
            };
            FillRect(hdc, &rc, brush);
            DeleteObject(brush.cast());
        };

        match mode {
            PatternMode::FourQuadrants => {
                let hw = w / 2;
                let hh = h / 2;
                fill(0, 0, hw, hh, 255, 0, 0);
                fill(hw, 0, w, hh, 0, 255, 0);
                fill(0, hh, hw, h, 0, 0, 255);
                fill(hw, hh, w, h, 255, 255, 255);
            }
            PatternMode::Token4x4(token) => {
                // Full white quiet zone
                fill(0, 0, w, h, 255, 255, 255);
                let (x0, y0, size) = token_outer_rect(w as u32, h as u32);
                let x0 = x0 as i32;
                let y0 = y0 as i32;
                let size = size as i32;
                let cell = size / 6;
                // Solid black localization border
                fill(x0, y0, x0 + size, y0 + size, 0, 0, 0);
                // 4x4 interior cells
                for row in 0..4i32 {
                    for col in 0..4i32 {
                        let bit_idx = (row * 4 + col) as u32;
                        let is_white = (token & (1u16 << bit_idx)) != 0;
                        let cx0 = x0 + (col + 1) * cell;
                        let cy0 = y0 + (row + 1) * cell;
                        let c = if is_white { 255 } else { 0 };
                        fill(cx0, cy0, cx0 + cell, cy0 + cell, c, c, c);
                    }
                }
            }
        }
        EndPaint(hwnd, &ps);
    }

    unsafe extern "system" fn pattern_wnd_proc(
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
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const PatternState;
                if !ptr.is_null() {
                    paint_pattern(hwnd, (*ptr).mode());
                }
                0
            }
            WM_PATTERN_UPDATE => {
                InvalidateRect(hwnd, ptr::null(), 0);
                UpdateWindow(hwnd);
                0
            }
            WM_PATTERN_CLOSE => {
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

    /// RAII fullscreen borderless pattern window hosted on a dedicated Win32 message thread.
    struct PatternWindow {
        hwnd: isize,
        state: Arc<PatternState>,
        thread: Option<JoinHandle<()>>,
    }

    impl PatternWindow {
        fn spawn(mon: &SecondaryMonitor) -> Result<Self, String> {
            let state = Arc::new(PatternState {
                encoded: AtomicU32::new(u32::MAX),
            });
            let thread_state = Arc::clone(&state);
            let mon_copy = mon.clone();
            let (tx, rx) = mpsc::channel::<Result<isize, String>>();

            let handle = thread::Builder::new()
                .name("kvm-selftest-pattern".to_string())
                .spawn(move || {
                    let class_name: Vec<u16> = "KvmSelftestPatternWnd\0".encode_utf16().collect();
                    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
                    let wc = WNDCLASSW {
                        style: CS_HREDRAW | CS_VREDRAW,
                        lpfnWndProc: Some(pattern_wnd_proc),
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

                    let title: Vec<u16> = "KVM Selftest Pattern\0".encode_utf16().collect();
                    let state_ptr = Arc::as_ptr(&thread_state).cast_mut().cast();
                    let hwnd = unsafe {
                        CreateWindowExW(
                            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                            class_name.as_ptr(),
                            title.as_ptr(),
                            WS_POPUP | WS_VISIBLE,
                            mon_copy.left,
                            mon_copy.top,
                            mon_copy.width as i32,
                            mon_copy.height as i32,
                            ptr::null_mut(),
                            ptr::null_mut(),
                            hinstance,
                            state_ptr,
                        )
                    };
                    if hwnd.is_null() {
                        let _ = tx.send(Err(format!(
                            "CreateWindowExW for HDMI pattern window failed: {}",
                            std::io::Error::last_os_error()
                        )));
                        return;
                    }
                    unsafe {
                        InvalidateRect(hwnd, ptr::null(), 0);
                        UpdateWindow(hwnd);
                    }
                    let _ = tx.send(Ok(hwnd as isize));

                    let mut msg = unsafe { zeroed() };
                    while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
                        unsafe {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                })
                .map_err(|err| format!("Failed to spawn pattern window thread: {err}"))?;

            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(hwnd)) => Ok(Self {
                    hwnd,
                    state,
                    thread: Some(handle),
                }),
                Ok(Err(err)) => {
                    let _ = handle.join();
                    Err(err)
                }
                Err(_) => Err("Timed out creating HDMI pattern window".to_string()),
            }
        }

        fn set_pattern(&self, mode: PatternMode) {
            let val = match mode {
                PatternMode::FourQuadrants => u32::MAX,
                PatternMode::Token4x4(tok) => u32::from(tok),
            };
            self.state.encoded.store(val, Ordering::SeqCst);
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_PATTERN_UPDATE, 0, 0);
            }
        }
    }

    impl Drop for PatternWindow {
        fn drop(&mut self) {
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_PATTERN_CLOSE, 0, 0);
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    fn open_ms2109_camera() -> Result<(Camera, String, bool, bool), String> {
        let devices = nokhwa::query(ApiBackend::Auto)
            .map_err(|err| format!("Failed to query UVC capture devices: {err}"))?;
        let (index, info) = devices
            .iter()
            .enumerate()
            .find(|(_, d)| d.human_name().to_ascii_lowercase().contains("ms2109-pro"))
            .or_else(|| {
                devices.iter().enumerate().find(|(_, d)| {
                    let l = d.human_name().to_ascii_lowercase();
                    l.contains("ms2109") || l.contains("usb video")
                })
            })
            .ok_or_else(|| {
                "No MS2109-Pro UVC capture device found via Media Foundation".to_string()
            })?;

        let name = info.human_name();
        let mut camera = Camera::new(
            CameraIndex::Index(index as u32),
            RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestResolution),
        )
        .or_else(|_| {
            Camera::new(
                CameraIndex::Index(index as u32),
                RequestedFormat::new::<RgbFormat>(RequestedFormatType::None),
            )
        })
        .map_err(|err| format!("Failed to open UVC capture device {name}: {err}"))?;

        let formats = camera.compatible_camera_formats().unwrap_or_default();
        let mjpeg_1080p30 = formats.iter().copied().find(|f| {
            f.width() == 1920
                && f.height() == 1080
                && f.frame_rate() == 30
                && f.format() == FrameFormat::MJPEG
        });
        let has_yuyv_mode = formats.iter().any(|f| f.format() == FrameFormat::YUYV);

        let chosen: Option<CameraFormat> = mjpeg_1080p30.or_else(|| {
            formats.iter().copied().find(|f| {
                f.width() == 1920 && f.height() == 1080 && f.format() == FrameFormat::MJPEG
            })
        });
        if let Some(fmt) = chosen {
            let exact = RequestedFormat::new::<RgbFormat>(RequestedFormatType::Exact(fmt));
            let _ = camera.set_camera_requset(exact);
        }

        camera
            .open_stream()
            .map_err(|err| format!("Failed to start UVC stream on {name}: {err}"))?;

        // Discard first 10 frames so capture pipeline / auto-exposure settles.
        for _ in 0..10 {
            let _ = camera.frame();
        }

        Ok((camera, name, mjpeg_1080p30.is_some(), has_yuyv_mode))
    }

    pub type ColorCheckResult = Result<ColorCheckMetrics, (String, Option<ColorCheckMetrics>)>;
    pub type LiveVideoResult = Result<LiveVideoMetrics, (String, Option<LiveVideoMetrics>)>;

    /// Runs `T03` (EDID + 4-quadrant color channels) and `T04` (3× dynamic 4×4 tokens + 2.0 s FPS).
    pub fn run_video_loopback(
        cancel: &Arc<AtomicBool>,
    ) -> Result<(ColorCheckResult, LiveVideoResult), String> {
        let monitor = find_secondary_monitor()?;
        let window = PatternWindow::spawn(&monitor)?;
        // Wait for DWM to present the initial 4-quadrant test pattern.
        thread::sleep(Duration::from_millis(250));

        let (mut camera, capture_device, has_1080p30_mjpeg, has_yuyv_mode) = open_ms2109_camera()?;

        // --- T03: Four-quadrant RGB test (5-frame average) ---
        window.set_pattern(PatternMode::FourQuadrants);
        thread::sleep(Duration::from_millis(200));

        let mut quad_samples = Vec::with_capacity(5);
        for _ in 0..5 {
            if cancel.load(Ordering::Relaxed) {
                let _ = camera.stop_stream();
                return Err("Interrupted by user".to_string());
            }
            let buf = camera
                .frame()
                .map_err(|err| format!("UVC frame capture failed during T03: {err}"))?;
            let decoded = buf
                .decode_image::<RgbFormat>()
                .map_err(|err| format!("MJPEG decode failed during T03: {err}"))?;
            quad_samples.push(analyze_quadrants(
                decoded.width(),
                decoded.height(),
                decoded.as_raw(),
            ));
        }

        let avg_q = average_quadrants(&quad_samples);
        let t03_metrics = ColorCheckMetrics {
            monitor_name: monitor.friendly_name.clone(),
            monitor_width: monitor.width,
            monitor_height: monitor.height,
            capture_device: capture_device.clone(),
            has_1080p30_mjpeg,
            has_yuyv_mode,
            quadrants: avg_q,
        };
        let t03_result = match validate_quadrants(&avg_q) {
            Ok(()) if has_1080p30_mjpeg => Ok(t03_metrics),
            Ok(()) => Err((
                "1920x1080 @ 30fps MJPEG mode not advertised by capture device".to_string(),
                Some(t03_metrics),
            )),
            Err(err) => Err((err, Some(t03_metrics))),
        };

        // --- T04: 3× dynamic 4×4 live-frame token decoding ---
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x55AA_1234_5678_9ABC);
        let tokens = generate_test_tokens(seed);
        let mut matched = 0usize;
        let mut latencies_ms = Vec::with_capacity(3);
        let mut token_err: Option<String> = None;

        for (idx, &expected) in tokens.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                let _ = camera.stop_stream();
                return Err("Interrupted by user".to_string());
            }
            window.set_pattern(PatternMode::Token4x4(expected));
            let sent_at = Instant::now();
            let deadline = sent_at + Duration::from_millis(400);
            let mut found = false;
            let mut last_decode = String::from("no frame decoded");

            while Instant::now() < deadline {
                match camera.frame() {
                    Ok(buf) => match buf.decode_image::<RgbFormat>() {
                        Ok(img) => {
                            match decode_token_4x4(img.width(), img.height(), img.as_raw()) {
                                Ok(got) if got == expected => {
                                    matched += 1;
                                    latencies_ms.push(sent_at.elapsed().as_millis() as u64);
                                    found = true;
                                    break;
                                }
                                Ok(got) => {
                                    last_decode =
                                        format!("got 0x{got:04X}, expected 0x{expected:04X}");
                                }
                                Err(e) => {
                                    last_decode = e;
                                }
                            }
                        }
                        Err(e) => last_decode = format!("decode error: {e}"),
                    },
                    Err(e) => last_decode = format!("capture error: {e}"),
                }
            }
            if !found && token_err.is_none() {
                token_err = Some(format!(
                    "Token #{} (0x{expected:04X}) not matched within 400 ms ({last_decode})",
                    idx + 1
                ));
            }
        }

        // --- T04 part 2: 2.0 s continuous capture FPS check (>= 25 fps, 0 decode errors) ---
        let fps_start = Instant::now();
        let fps_end = fps_start + Duration::from_secs(2);
        let mut frames_captured = 0u64;
        let mut decode_errors = 0u64;

        while Instant::now() < fps_end {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            match camera.frame() {
                Ok(buf) => match buf.decode_image::<RgbFormat>() {
                    Ok(_) => frames_captured += 1,
                    Err(_) => decode_errors += 1,
                },
                Err(_) => decode_errors += 1,
            }
        }
        let elapsed = fps_start.elapsed().as_secs_f64().max(0.001);
        let fps = frames_captured as f64 / elapsed;
        let _ = camera.stop_stream();
        drop(window);

        let avg_latency_ms = if latencies_ms.is_empty() {
            0
        } else {
            latencies_ms.iter().sum::<u64>() / latencies_ms.len() as u64
        };
        let max_latency_ms = latencies_ms.iter().copied().max().unwrap_or(0);

        let t04_metrics = LiveVideoMetrics {
            tokens_matched: matched,
            tokens_total: tokens.len(),
            avg_latency_ms,
            max_latency_ms,
            fps: (fps * 100.0).round() / 100.0,
            frames_captured,
            decode_errors,
        };

        let mut t04_errors = Vec::new();
        if let Some(err) = token_err {
            t04_errors.push(err);
        }
        if fps < 25.0 {
            t04_errors.push(format!("Sustained capture FPS {fps:.2} < 25.0 fps"));
        }
        if decode_errors > 0 {
            t04_errors.push(format!(
                "{decode_errors} frame/decode errors during 2.0 s run"
            ));
        }

        let t04_result = if t04_errors.is_empty() {
            Ok(t04_metrics)
        } else {
            Err((t04_errors.join("; "), Some(t04_metrics)))
        };

        Ok((t03_result, t04_result))
    }
}

#[cfg(windows)]
pub use win::{find_secondary_monitor, run_video_loopback};

#[cfg(test)]
mod tests {
    use super::*;

    fn make_quadrant_frame(w: u32, h: u32) -> Vec<u8> {
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let color = match (x < w / 2, y < h / 2) {
                    (true, true) => [255, 0, 0],
                    (false, true) => [0, 255, 0],
                    (true, false) => [0, 0, 255],
                    (false, false) => [255, 255, 255],
                };
                let idx = ((y * w + x) * 3) as usize;
                rgb[idx..idx + 3].copy_from_slice(&color);
            }
        }
        rgb
    }

    fn make_token_frame(w: u32, h: u32, token: u16) -> Vec<u8> {
        let mut rgb = vec![255u8; (w * h * 3) as usize];
        let (x0, y0, size) = token_outer_rect(w, h);
        let cell = size / 6;
        // Black border + outer square
        for y in y0..(y0 + size) {
            for x in x0..(x0 + size) {
                let idx = ((y * w + x) * 3) as usize;
                rgb[idx..idx + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        // Interior 4x4 cells
        for row in 0..4u32 {
            for col in 0..4u32 {
                let bit = (token & (1u16 << (row * 4 + col))) != 0;
                let c = if bit { 255 } else { 0 };
                let cx0 = x0 + (col + 1) * cell;
                let cy0 = y0 + (row + 1) * cell;
                for y in cy0..(cy0 + cell) {
                    for x in cx0..(cx0 + cell) {
                        let idx = ((y * w + x) * 3) as usize;
                        rgb[idx..idx + 3].copy_from_slice(&[c, c, c]);
                    }
                }
            }
        }
        rgb
    }

    #[test]
    fn analyzes_and_validates_perfect_four_quadrant_pattern() {
        let rgb = make_quadrant_frame(320, 180);
        let q = analyze_quadrants(320, 180, &rgb);
        validate_quadrants(&q).expect("ideal 4-quadrant frame should pass");
    }

    #[test]
    fn rejects_missing_blue_channel_quadrant_frame() {
        let mut rgb = make_quadrant_frame(320, 180);
        // Simulate dead TMDS blue channel
        for px in rgb.as_chunks_mut::<3>().0 {
            px[2] = 0;
        }
        let q = analyze_quadrants(320, 180, &rgb);
        let err = validate_quadrants(&q).expect_err("missing blue channel must fail");
        assert!(err.contains("Blue quadrant"));
        assert!(err.contains("White quadrant"));
    }

    #[test]
    fn decodes_4x4_tokens_accurately() {
        let tokens = generate_test_tokens(0x1234_5678_9ABC_DEF0);
        assert_ne!(tokens[0], tokens[1]);
        assert_ne!(tokens[1], tokens[2]);
        for tok in tokens {
            let rgb = make_token_frame(640, 360, tok);
            let decoded = decode_token_4x4(640, 360, &rgb).expect("decode token");
            assert_eq!(decoded, tok);
        }
    }

    #[test]
    fn rejects_flat_frame_in_token_decoder() {
        let flat = vec![128u8; 320 * 180 * 3];
        assert!(decode_token_4x4(320, 180, &flat).is_err());
    }
}
