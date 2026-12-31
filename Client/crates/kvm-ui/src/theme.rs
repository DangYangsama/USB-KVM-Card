//! Palette, typography and `egui` style; fonts are injected by the shell, never loaded here.

use egui::{
    Color32, CornerRadius, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, Style,
    TextStyle, ThemePreference, Vec2, Visuals,
};

use kvm_core::config::ThemePref;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub canvas: Color32,
    pub panel: Color32,
    pub surface: Color32,
    pub surface_hover: Color32,
    pub surface_active: Color32,
    pub border: Color32,
    pub border_soft: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub text_dim: Color32,
    pub accent: Color32,
    /// Accent with reduced alpha, for selection fills.
    pub accent_soft: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    /// Colour behind the video picture.
    pub video_backdrop: Color32,
}

pub const DARK: Palette = Palette {
    canvas: Color32::from_rgb(0x0B, 0x0E, 0x12),
    panel: Color32::from_rgb(0x10, 0x14, 0x19),
    surface: Color32::from_rgb(0x15, 0x1A, 0x21),
    surface_hover: Color32::from_rgb(0x1C, 0x23, 0x2C),
    surface_active: Color32::from_rgb(0x24, 0x2D, 0x38),
    border: Color32::from_rgb(0x25, 0x2C, 0x36),
    border_soft: Color32::from_rgb(0x1B, 0x21, 0x28),
    text: Color32::from_rgb(0xE9, 0xED, 0xF3),
    text_muted: Color32::from_rgb(0x8C, 0x96, 0xA6),
    text_dim: Color32::from_rgb(0x5E, 0x68, 0x78),
    accent: Color32::from_rgb(0x4C, 0x8D, 0xFF),
    accent_soft: Color32::from_rgba_premultiplied(0x1E, 0x33, 0x5A, 0xFF),
    success: Color32::from_rgb(0x35, 0xD0, 0xA0),
    warning: Color32::from_rgb(0xF0, 0xB3, 0x4C),
    danger: Color32::from_rgb(0xF0, 0x61, 0x6D),
    video_backdrop: Color32::from_rgb(0x05, 0x07, 0x0A),
};

pub const LIGHT: Palette = Palette {
    canvas: Color32::from_rgb(0xF1, 0xF4, 0xF8),
    panel: Color32::from_rgb(0xFC, 0xFD, 0xFE),
    surface: Color32::from_rgb(0xF6, 0xF8, 0xFB),
    surface_hover: Color32::from_rgb(0xEC, 0xF0, 0xF6),
    surface_active: Color32::from_rgb(0xE0, 0xE7, 0xF1),
    border: Color32::from_rgb(0xD8, 0xDF, 0xE8),
    border_soft: Color32::from_rgb(0xE7, 0xEC, 0xF2),
    text: Color32::from_rgb(0x13, 0x1A, 0x24),
    text_muted: Color32::from_rgb(0x5A, 0x66, 0x76),
    text_dim: Color32::from_rgb(0x8A, 0x94, 0xA3),
    accent: Color32::from_rgb(0x2D, 0x6B, 0xE4),
    accent_soft: Color32::from_rgba_premultiplied(0xD8, 0xE4, 0xFA, 0xFF),
    success: Color32::from_rgb(0x18, 0x9E, 0x76),
    warning: Color32::from_rgb(0xB9, 0x7B, 0x18),
    danger: Color32::from_rgb(0xD1, 0x3B, 0x47),
    video_backdrop: Color32::from_rgb(0x1A, 0x1F, 0x26),
};

impl Palette {
    pub const fn for_theme(theme: ThemePref) -> Self {
        match theme {
            ThemePref::Dark => DARK,
            ThemePref::Light => LIGHT,
        }
    }

    pub const fn state_color(&self, state: crate::state::Tone) -> Color32 {
        match state {
            crate::state::Tone::Neutral => self.text_muted,
            crate::state::Tone::Accent => self.accent,
            crate::state::Tone::Success => self.success,
            crate::state::Tone::Warning => self.warning,
            crate::state::Tone::Danger => self.danger,
        }
    }
}

pub const DISPLAY_FAMILY: &str = "display";

/// The palette currently in use, cached by the app so views do not need a lookup.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub palette: Palette,
    pub pref: ThemePref,
}

impl Theme {
    pub const fn new(pref: ThemePref) -> Self {
        Self {
            palette: Palette::for_theme(pref),
            pref,
        }
    }

    /// Family used for titles.
    pub fn display_family() -> FontFamily {
        FontFamily::Name(DISPLAY_FAMILY.into())
    }
}

pub fn card_frame(palette: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.border_soft))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(12))
}

/// Softer frame used for nested groups inside a card.
pub fn inset_frame(palette: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(palette.canvas)
        .stroke(Stroke::new(1.0, palette.border_soft))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(10))
}

pub fn window_frame(palette: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(20))
        .shadow(Shadow {
            offset: [0, 18],
            blur: 48,
            spread: 0,
            color: Color32::from_black_alpha(140),
        })
}

/// `egui`'s bundled fonts plus the `display` heading family; shells extend these to keep names stable.
pub fn default_fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    ensure_display_family(&mut fonts);
    fonts
}

/// `epaint` panics on an undefined [`FontFamily`], so every installed set must carry `display`.
pub fn ensure_display_family(fonts: &mut FontDefinitions) {
    let display = FontFamily::Name(DISPLAY_FAMILY.into());
    if fonts.families.contains_key(&display) {
        return;
    }
    let proportional = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    fonts.families.insert(display, proportional);
}

/// Apply the full style for `pref`; fonts come from the shell because this crate never reads files.
pub fn install(ctx: &egui::Context, pref: ThemePref, fonts: FontDefinitions) {
    ctx.set_fonts(fonts);
    let dark = build_style(DARK);
    let light = build_style(LIGHT);
    ctx.set_style_of(egui::Theme::Dark, dark);
    ctx.set_style_of(egui::Theme::Light, light);
    set_preference(ctx, pref);
}

/// Switch the active theme without rebuilding fonts.
pub fn set_preference(ctx: &egui::Context, pref: ThemePref) {
    ctx.set_theme(match pref {
        ThemePref::Dark => ThemePreference::Dark,
        ThemePref::Light => ThemePreference::Light,
    });
}

fn build_style(palette: Palette) -> Style {
    let mut style = Style::default();

    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(14.0, 7.0);
    style.spacing.interact_size = Vec2::new(48.0, 30.0);
    style.spacing.window_margin = Margin::same(18);
    style.spacing.menu_margin = Margin::same(10);
    style.spacing.indent = 18.0;
    style.spacing.slider_width = 160.0;
    style.spacing.slider_rail_height = 6.0;
    style.spacing.combo_width = 170.0;
    style.spacing.text_edit_width = 220.0;
    style.animation_time = 0.12;

    style.text_styles = [
        (
            TextStyle::Heading,
            FontId::new(19.0, Theme::display_family()),
        ),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(13.5, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(11.5, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Monospace),
        ),
    ]
    .into();

    style.visuals = visuals(palette);
    style
}

fn visuals(palette: Palette) -> Visuals {
    let light = palette.canvas == LIGHT.canvas;
    let mut visuals = if light {
        Visuals::light()
    } else {
        Visuals::dark()
    };

    visuals.dark_mode = !light;
    visuals.panel_fill = palette.panel;
    visuals.window_fill = palette.surface;
    visuals.window_stroke = Stroke::new(1.0, palette.border);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.extreme_bg_color = palette.canvas;
    visuals.faint_bg_color = palette.surface;
    visuals.override_text_color = Some(palette.text);
    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.warning;
    visuals.error_fg_color = palette.danger;
    visuals.selection.bg_fill = palette.accent.linear_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, palette.accent);
    visuals.button_frame = true;
    visuals.indent_has_left_vline = false;
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = egui::style::HandleShape::Circle;
    visuals.window_shadow = Shadow {
        offset: [0, 16],
        blur: 44,
        spread: 0,
        color: Color32::from_black_alpha(if light { 40 } else { 150 }),
    };
    visuals.popup_shadow = Shadow {
        offset: [0, 10],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(if light { 30 } else { 130 }),
    };

    let radius = CornerRadius::same(8);
    visuals.widgets.noninteractive.bg_fill = palette.panel;
    visuals.widgets.noninteractive.weak_bg_fill = palette.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border_soft);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.noninteractive.corner_radius = radius;

    visuals.widgets.inactive.bg_fill = palette.surface;
    visuals.widgets.inactive.weak_bg_fill = palette.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette.border_soft);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.inactive.corner_radius = radius;

    visuals.widgets.hovered.bg_fill = palette.surface_hover;
    visuals.widgets.hovered.weak_bg_fill = palette.surface_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.hovered.corner_radius = radius;

    visuals.widgets.active.bg_fill = palette.surface_active;
    visuals.widgets.active.weak_bg_fill = palette.surface_active;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.active.corner_radius = radius;

    visuals.widgets.open.bg_fill = palette.surface_hover;
    visuals.widgets.open.weak_bg_fill = palette.surface_hover;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.open.corner_radius = radius;

    visuals
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palettes_differ_between_themes() {
        assert_ne!(DARK.canvas, LIGHT.canvas);
        assert_eq!(Palette::for_theme(ThemePref::Dark).canvas, DARK.canvas);
        assert_eq!(Palette::for_theme(ThemePref::Light).panel, LIGHT.panel);
    }

    #[test]
    fn every_installed_font_set_has_the_heading_family() {
        // `epaint` panics for an undefined family, so the definitions must always carry `display`.
        let fonts = default_fonts();
        assert!(fonts
            .families
            .contains_key(&FontFamily::Name(DISPLAY_FAMILY.into())));
        assert!(!fonts
            .families
            .get(&FontFamily::Name(DISPLAY_FAMILY.into()))
            .expect("display family")
            .is_empty());

        let mut stripped = FontDefinitions::default();
        assert!(!stripped
            .families
            .contains_key(&FontFamily::Name(DISPLAY_FAMILY.into())));
        ensure_display_family(&mut stripped);
        assert!(stripped
            .families
            .contains_key(&FontFamily::Name(DISPLAY_FAMILY.into())));
    }
}
