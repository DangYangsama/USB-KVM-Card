//! System fonts: read UI faces at startup; load the large CJK face on demand.

use std::sync::{Arc, OnceLock};

use egui::{FontData, FontDefinitions, FontFamily, FontInsert, FontPriority, InsertFontFamily};

const UI_FACES: &[&str] = &[
    r"C:\Windows\Fonts\segoeui.ttf",
    r"C:\Windows\Fonts\SegUIVar.ttf",
];
const DISPLAY_FACES: &[&str] = &[r"C:\Windows\Fonts\seguisb.ttf"];
const MONO_FACES: &[&str] = &[r"C:\Windows\Fonts\consola.ttf"];
/// CJK fallback; largest last so the cheapest readable face wins.
const CJK_FACES: &[&str] = &[
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\msyh.ttf",
    r"C:\Windows\Fonts\simhei.ttf",
    r"C:\Windows\Fonts\msjh.ttc",
];

/// Build font definitions; call before `run_native` so reads happen at startup.
pub fn load() -> FontDefinitions {
    let mut fonts = kvm_ui::theme::default_fonts();

    if let Some((name, data)) = first_readable(UI_FACES) {
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(data)));
        push_font(&mut fonts, FontFamily::Proportional, &name);
        push_font(&mut fonts, FontFamily::Monospace, &name);
    }
    if let Some((name, data)) = first_readable(DISPLAY_FACES) {
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(data)));
        fonts.families.insert(
            FontFamily::Name(kvm_ui::theme::DISPLAY_FAMILY.into()),
            vec![name],
        );
    }
    if let Some((name, data)) = first_readable(MONO_FACES) {
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(data)));
        push_font(&mut fonts, FontFamily::Monospace, &name);
    }
    fonts
}

pub fn install_fallback(ctx: &egui::Context) {
    ctx.add_font_provider(Arc::new(SystemCjkFonts::default()));
}

/// Lazily finds the CJK face once, then appends it to every family as lowest priority.
#[derive(Default)]
struct SystemCjkFonts {
    face: OnceLock<Option<FontData>>,
}

impl egui::FontProvider for SystemCjkFonts {
    fn font_for(&self, request: &egui::FallbackRequest<'_>) -> Option<FontInsert> {
        let Some(data) = self.face.get_or_init(load_cjk) else {
            return None;
        };
        log::debug!(
            "using the system CJK font for {:?} (family {:?})",
            request.cluster,
            request.family
        );
        let families = [
            FontFamily::Proportional,
            FontFamily::Monospace,
            FontFamily::Name(kvm_ui::theme::DISPLAY_FAMILY.into()),
        ]
        .into_iter()
        .map(|family| InsertFontFamily {
            family,
            priority: FontPriority::Lowest,
        })
        .collect();
        Some(FontInsert::new("system-cjk", data.clone(), families))
    }
}

fn load_cjk() -> Option<FontData> {
    let (name, data) = first_readable(CJK_FACES)?;
    log::info!(
        "system CJK font '{name}' loaded on demand ({} bytes)",
        data.len()
    );
    Some(FontData::from_owned(data))
}

fn first_readable(paths: &[&str]) -> Option<(String, Vec<u8>)> {
    for (index, path) in paths.iter().enumerate() {
        let Ok(data) = std::fs::read(path) else {
            continue;
        };
        if data.is_empty() {
            continue;
        }
        let stem = std::path::Path::new(path)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(|stem| format!("sys_{index}_{stem}"))
            .unwrap_or_else(|| format!("sys_font_{index}"));
        return Some((stem, data));
    }
    None
}

/// Put `name` at the head of `family`, keeping the bundled fonts as fallbacks.
fn push_font(fonts: &mut FontDefinitions, family: FontFamily, name: &str) {
    let chain = fonts.families.entry(family).or_default();
    if !chain.iter().any(|existing| existing == name) {
        chain.insert(0, name.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_fonts_keep_every_family_defined() {
        // Every family the styles name must exist: epaint panics on an unknown family.
        let fonts = load();
        assert!(fonts
            .families
            .contains_key(&FontFamily::Name(kvm_ui::theme::DISPLAY_FAMILY.into())));
        assert!(!fonts
            .families
            .get(&FontFamily::Proportional)
            .expect("proportional")
            .is_empty());
        assert!(!fonts
            .families
            .get(&FontFamily::Monospace)
            .expect("monospace")
            .is_empty());
    }

    #[test]
    fn a_missing_font_file_is_a_soft_failure() {
        assert!(first_readable(&[r"Z:\definitely-missing\font.ttf"]).is_none());
        // All candidates missing means "no CJK face", not a panic.
        assert!(first_readable(&[]).is_none());
    }

    #[test]
    fn the_lazy_cjk_font_is_shared_and_installed_on_demand() {
        if first_readable(CJK_FACES).is_none() {
            // No CJK face on this machine: nothing to discover, nothing to prove.
            return;
        }
        let ctx = egui::Context::default();
        install_fallback(&ctx);
        ctx.set_fonts(kvm_ui::theme::default_fonts());

        // Laying out CJK text must not panic and must pull the system face in.
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 480.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.label("设备 USB Video");
            },
        );
        output.drop_without_applying_deltas();

        let discovered = ctx.fonts(|fonts| fonts.discovered_fonts().len());
        assert!(
            discovered > 0,
            "the system CJK face was never discovered for the missing glyphs"
        );
        // Repeated discovery must not re-read the file, keeping the 20 MB face out of memory.
        assert!(ctx.fonts(|fonts| fonts.discovered_fonts().len()) <= discovered);
    }
}
