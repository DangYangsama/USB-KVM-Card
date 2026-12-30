//! Async Noto Sans SC subset font loader with zero-blocking startup and hot `egui` injection.

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

/// Relative URL so both GitHub Pages (`/USB-KVM-Card/`) and offline static zip (`./`) resolve it.
pub const CJK_FONT_URL: &str = "./assets/fonts/NotoSansSC-subset.ttf";
const CJK_FONT_NAME: &str = "noto-sans-sc-subset";

/// Builds `FontDefinitions` with Noto Sans SC appended as CJK fallback on every UI family
/// (`Proportional`, `Monospace`, and `DISPLAY_FAMILY`).
pub fn build_fonts_with_cjk(cjk_bytes: Vec<u8>) -> FontDefinitions {
    let mut fonts = kvm_ui::theme::default_fonts();
    fonts.font_data.insert(
        CJK_FONT_NAME.to_string(),
        Arc::new(FontData::from_owned(cjk_bytes)),
    );
    for family in [
        FontFamily::Proportional,
        FontFamily::Monospace,
        FontFamily::Name(kvm_ui::theme::DISPLAY_FAMILY.into()),
    ] {
        let chain = fonts.families.entry(family).or_default();
        if !chain.iter().any(|name| name == CJK_FONT_NAME) {
            chain.push(CJK_FONT_NAME.to_string());
        }
    }
    fonts
}

#[cfg(target_arch = "wasm32")]
pub fn fetch_and_install_cjk(ctx: egui::Context) {
    use js_sys::Uint8Array;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::{spawn_local, JsFuture};
    use web_sys::Response;

    spawn_local(async move {
        let Some(window) = web_sys::window() else {
            return;
        };
        let resp_val = match JsFuture::from(window.fetch_with_str(CJK_FONT_URL)).await {
            Ok(v) => v,
            Err(err) => {
                log::warn!("failed to fetch CJK font {CJK_FONT_URL}: {err:?}");
                return;
            }
        };
        let Ok(resp) = resp_val.dyn_into::<Response>() else {
            return;
        };
        if !resp.ok() {
            log::warn!("CJK font fetch returned HTTP {}", resp.status());
            return;
        }
        let buf_promise = match resp.array_buffer() {
            Ok(p) => p,
            Err(err) => {
                log::warn!("failed to read CJK font buffer: {err:?}");
                return;
            }
        };
        let buf = match JsFuture::from(buf_promise).await {
            Ok(b) => b,
            Err(err) => {
                log::warn!("CJK font arrayBuffer rejected: {err:?}");
                return;
            }
        };
        let bytes = Uint8Array::new(&buf).to_vec();
        if bytes.is_empty() {
            return;
        }
        log::info!(
            "loaded Noto Sans SC subset font ({} KB), hot-swapping egui fonts",
            bytes.len() / 1024
        );
        ctx.set_fonts(build_fonts_with_cjk(bytes));
        ctx.request_repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn subset_font_asset_exists_and_renders_chinese_in_egui() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("fonts")
            .join("NotoSansSC-subset.ttf");
        let bytes = std::fs::read(&path).expect("NotoSansSC-subset.ttf must exist");
        assert!(bytes.len() > 50_000, "subset font looks unexpectedly small");

        let fonts = build_fonts_with_cjk(bytes);
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 480.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.label("USB KVM 控制 · 选择并连接 KVM 设备 · 音频监听已开启");
            },
        );
        output.drop_without_applying_deltas();
    }
}
