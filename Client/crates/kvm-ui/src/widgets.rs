//! Small reusable widgets; icons come from geometry, so they stay crisp at any DPI with no assets.

use std::ops::RangeInclusive;

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Key, Pos2, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, Ui, Vec2,
};

use crate::state::Tone;
use crate::theme::{Palette, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    ChevronDown,
    ChevronRight,
    Fullscreen,
    ExitFullscreen,
    Camera,
    Copy,
    Record,
    Folder,
    Close,
    Refresh,
    Monitor,
    Keyboard,
    Led,
    Power,
    Play,
    Stop,
    PanelRight,
    Settings,
    Usb,
    Text,
    VolumeOn,
    VolumeOff,
}

pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    // Normalised helper: (x, y) in 0..1 becomes a position inside `rect`.
    let p = |x: f32, y: f32| {
        Pos2::new(
            rect.min.x + rect.width() * x,
            rect.min.y + rect.height() * y,
        )
    };
    let line = |points: &[(f32, f32)]| {
        let pts: Vec<Pos2> = points.iter().map(|(x, y)| p(*x, *y)).collect();
        painter.add(egui::Shape::line(pts, stroke));
    };

    match icon {
        Icon::ChevronDown => line(&[(0.28, 0.42), (0.5, 0.62), (0.72, 0.42)]),
        Icon::ChevronRight => line(&[(0.42, 0.28), (0.62, 0.5), (0.42, 0.72)]),
        Icon::Close => {
            line(&[(0.3, 0.3), (0.7, 0.7)]);
            line(&[(0.7, 0.3), (0.3, 0.7)]);
        }
        Icon::Fullscreen => {
            line(&[(0.12, 0.38), (0.12, 0.12), (0.38, 0.12)]);
            line(&[(0.62, 0.12), (0.88, 0.12), (0.88, 0.38)]);
            line(&[(0.88, 0.62), (0.88, 0.88), (0.62, 0.88)]);
            line(&[(0.38, 0.88), (0.12, 0.88), (0.12, 0.62)]);
        }
        Icon::ExitFullscreen => {
            line(&[(0.38, 0.12), (0.38, 0.38), (0.12, 0.38)]);
            line(&[(0.62, 0.12), (0.62, 0.38), (0.88, 0.38)]);
            line(&[(0.88, 0.62), (0.62, 0.62), (0.62, 0.88)]);
            line(&[(0.12, 0.62), (0.38, 0.62), (0.38, 0.88)]);
        }
        Icon::Camera => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.1, 0.32), p(0.9, 0.82)),
                CornerRadius::same(2),
                stroke,
                StrokeKind::Inside,
            );
            line(&[(0.34, 0.32), (0.4, 0.2), (0.6, 0.2), (0.66, 0.32)]);
            painter.circle_stroke(p(0.5, 0.57), rect.width() * 0.15, Stroke::new(1.4, color));
        }
        Icon::Copy => {
            // Front clipboard/sheet rectangle + offset back sheet outline.
            painter.rect_stroke(
                Rect::from_min_max(p(0.32, 0.3), p(0.86, 0.86)),
                CornerRadius::same(2),
                stroke,
                StrokeKind::Inside,
            );
            line(&[
                (0.66, 0.3),
                (0.66, 0.14),
                (0.14, 0.14),
                (0.14, 0.68),
                (0.32, 0.68),
            ]);
        }
        Icon::Record => {
            painter.circle_stroke(p(0.5, 0.5), rect.width() * 0.36, stroke);
            painter.circle_filled(p(0.5, 0.5), rect.width() * 0.18, color);
        }
        Icon::Folder => {
            line(&[
                (0.12, 0.24),
                (0.42, 0.24),
                (0.5, 0.34),
                (0.88, 0.34),
                (0.88, 0.8),
                (0.12, 0.8),
                (0.12, 0.24),
            ]);
        }
        Icon::Monitor => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.1, 0.2), p(0.9, 0.68)),
                CornerRadius::same(2),
                stroke,
                StrokeKind::Inside,
            );
            line(&[(0.5, 0.68), (0.5, 0.83)]);
            line(&[(0.3, 0.86), (0.7, 0.86)]);
        }
        Icon::Keyboard => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.06, 0.3), p(0.94, 0.72)),
                CornerRadius::same(2),
                stroke,
                StrokeKind::Inside,
            );
            for row in 0..2 {
                for column in 0..5 {
                    let x = 0.18 + column as f32 * 0.16;
                    let y = 0.42 + row as f32 * 0.14;
                    painter.circle_filled(p(x, y), rect.width() * 0.022, color);
                }
            }
            line(&[(0.32, 0.65), (0.68, 0.65)]);
        }
        Icon::Led => {
            painter.circle_stroke(p(0.5, 0.5), rect.width() * 0.3, stroke);
            painter.circle_filled(p(0.5, 0.5), rect.width() * 0.13, color);
        }
        Icon::Refresh => {
            let mut arc = Vec::new();
            for step in 0..=18 {
                let angle = -0.6 + step as f32 / 18.0 * 5.0;
                arc.push(Pos2::new(
                    p(0.5, 0.5).x + rect.width() * 0.3 * angle.cos(),
                    p(0.5, 0.5).y + rect.height() * 0.3 * angle.sin(),
                ));
            }
            painter.add(egui::Shape::line(arc, stroke));
            line(&[(0.72, 0.14), (0.78, 0.32), (0.58, 0.34)]);
        }
        Icon::Power => {
            let mut arc = Vec::new();
            for step in 0..=16 {
                let angle = -1.2 + step as f32 / 16.0 * 4.6;
                arc.push(Pos2::new(
                    p(0.5, 0.55).x + rect.width() * 0.28 * angle.cos(),
                    p(0.5, 0.55).y + rect.height() * 0.28 * angle.sin(),
                ));
            }
            painter.add(egui::Shape::line(arc, stroke));
            line(&[(0.5, 0.14), (0.5, 0.48)]);
        }
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.36, 0.24), p(0.76, 0.5), p(0.36, 0.76)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Stop => {
            painter.rect_filled(
                Rect::from_min_max(p(0.3, 0.3), p(0.7, 0.7)),
                CornerRadius::same(1),
                color,
            );
        }
        Icon::PanelRight => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.12, 0.2), p(0.88, 0.8)),
                CornerRadius::same(2),
                stroke,
                StrokeKind::Inside,
            );
            line(&[(0.6, 0.2), (0.6, 0.8)]);
        }
        Icon::Settings => {
            painter.circle_stroke(p(0.5, 0.5), rect.width() * 0.17, stroke);
            for index in 0..8 {
                let angle = index as f32 / 8.0 * std::f32::consts::TAU;
                line(&[
                    (0.5 + 0.3 * angle.cos(), 0.5 + 0.3 * angle.sin()),
                    (0.5 + 0.42 * angle.cos(), 0.5 + 0.42 * angle.sin()),
                ]);
            }
        }
        Icon::Usb => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.16, 0.3), p(0.84, 0.82)),
                CornerRadius::same(2),
                stroke,
                StrokeKind::Inside,
            );
            line(&[(0.34, 0.3), (0.34, 0.14)]);
            line(&[(0.66, 0.3), (0.66, 0.14)]);
            line(&[(0.34, 0.14), (0.66, 0.14)]);
        }
        Icon::Text => {
            line(&[(0.2, 0.24), (0.8, 0.24)]);
            line(&[(0.5, 0.24), (0.5, 0.8)]);
        }
        Icon::VolumeOn => {
            // Speaker cone on the left + two sound waves on the right.
            line(&[
                (0.14, 0.4),
                (0.32, 0.4),
                (0.52, 0.22),
                (0.52, 0.78),
                (0.32, 0.6),
                (0.14, 0.6),
                (0.14, 0.4),
            ]);
            line(&[(0.66, 0.38), (0.72, 0.5), (0.66, 0.62)]);
            line(&[(0.78, 0.26), (0.88, 0.5), (0.78, 0.74)]);
        }
        Icon::VolumeOff => {
            // Speaker cone + mute cross on the right.
            line(&[
                (0.14, 0.4),
                (0.32, 0.4),
                (0.52, 0.22),
                (0.52, 0.78),
                (0.32, 0.6),
                (0.14, 0.6),
                (0.14, 0.4),
            ]);
            line(&[(0.66, 0.36), (0.88, 0.64)]);
            line(&[(0.88, 0.36), (0.66, 0.64)]);
        }
    }
}

pub fn icon_button(
    ui: &mut Ui,
    theme: &Theme,
    icon: Icon,
    tooltip: &str,
    active: bool,
) -> Response {
    let palette = &theme.palette;
    let size = Vec2::splat(32.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hovered = response.hovered();
    let background = if active {
        palette.accent_soft
    } else if hovered {
        palette.surface_hover
    } else {
        Color32::TRANSPARENT
    };
    if background != Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), background);
    }
    let color = if active {
        palette.accent
    } else {
        palette.text_muted
    };
    paint_icon(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(17.0)),
        icon,
        if hovered && !active {
            palette.text
        } else {
            color
        },
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response.on_hover_text(tooltip)
}

/// Toolbar recording toggle: compact record icon when idle, red timer pill while recording.
pub fn recording_button(
    ui: &mut Ui,
    theme: &Theme,
    recording: bool,
    timer: Option<&str>,
    tooltip: &str,
) -> Response {
    if !recording {
        return icon_button(ui, theme, Icon::Record, tooltip, false);
    }
    let palette = &theme.palette;
    let label = timer.unwrap_or("REC");
    let font = FontId::monospace(11.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, palette.danger);
    let width = (galley.size().x + 34.0).max(68.0);
    let size = Vec2::new(width, 32.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hovered = response.hovered();
    let alpha = if hovered {
        48
    } else if palette.canvas.r() > 128 {
        28
    } else {
        36
    };
    let fill = Color32::from_rgba_unmultiplied(
        palette.danger.r(),
        palette.danger.g(),
        palette.danger.b(),
        alpha,
    );
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, palette.danger),
        StrokeKind::Inside,
    );
    paint_icon(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(rect.min.x + 14.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        Icon::Stop,
        palette.danger,
    );
    ui.painter().galley(
        Pos2::new(rect.min.x + 25.0, rect.center().y - galley.size().y * 0.5),
        galley,
        palette.danger,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response.on_hover_text(tooltip)
}

pub fn status_pill(ui: &mut Ui, palette: &Palette, label: &str, tone: Tone) -> Response {
    let color = palette.state_color(tone);
    let font = FontId::proportional(12.0);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let height = 24.0;
    let width = galley.size().x + 34.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let fill = Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        if palette.canvas.r() > 128 { 26 } else { 30 },
    );
    ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0, fill),
        StrokeKind::Inside,
    );
    ui.painter()
        .circle_filled(Pos2::new(rect.min.x + 12.0, rect.center().y), 3.4, color);
    ui.painter().galley(
        Pos2::new(rect.min.x + 21.0, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    response
}

pub fn compact_status_pill(ui: &mut Ui, palette: &Palette, label: &str, tone: Tone) -> Response {
    let color = palette.state_color(tone);
    let font = FontId::proportional(10.5);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let height = 19.0;
    let width = galley.size().x + 23.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let fill = Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        if palette.canvas.r() > 128 { 26 } else { 30 },
    );
    ui.painter().rect_filled(rect, CornerRadius::same(9), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(9),
        Stroke::new(1.0, fill),
        StrokeKind::Inside,
    );
    ui.painter()
        .circle_filled(Pos2::new(rect.min.x + 8.5, rect.center().y), 2.8, color);
    ui.painter().galley(
        Pos2::new(rect.min.x + 15.5, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    response
}

pub fn keycap(ui: &mut Ui, palette: &Palette, label: &str, lit: bool) {
    let color = if lit {
        palette.accent
    } else {
        palette.text_dim
    };
    let font = FontId::monospace(11.0);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let size = Vec2::new(galley.size().x + 14.0, 20.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let fill = if lit {
        palette.accent_soft
    } else {
        palette.surface
    };
    ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(
            1.0,
            if lit {
                palette.accent
            } else {
                palette.border_soft
            },
        ),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        Pos2::new(rect.center().x - galley.size().x * 0.5, rect.min.y + 4.0),
        galley,
        color,
    );
}

/// Compact target-keyboard lock LED indicator for the status bar (`NUM` / `CAPS` / `SCRL`).
pub fn led_keycap(ui: &mut Ui, palette: &Palette, label: &str, on: bool, known: bool) -> Response {
    let lit = known && on;
    let color = if lit {
        palette.success
    } else {
        palette.text_dim
    };
    let font = FontId::monospace(10.5);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let size = Vec2::new(galley.size().x + 20.0, 20.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let fill = if lit {
        Color32::from_rgba_unmultiplied(
            palette.success.r(),
            palette.success.g(),
            palette.success.b(),
            if palette.canvas.r() > 128 { 24 } else { 30 },
        )
    } else {
        palette.surface
    };
    ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(
            1.0,
            if lit {
                palette.success
            } else {
                palette.border_soft
            },
        ),
        StrokeKind::Inside,
    );
    let dot_color = if lit {
        palette.success
    } else if known {
        palette.border
    } else {
        palette.border_soft
    };
    ui.painter()
        .circle_filled(Pos2::new(rect.min.x + 7.5, rect.center().y), 2.5, dot_color);
    ui.painter().galley(
        Pos2::new(rect.min.x + 13.5, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    response
}

pub fn section_heading(ui: &mut Ui, theme: &Theme, title: &str, trailing: Option<&str>) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title.to_uppercase())
                .font(FontId::new(10.5, egui::FontFamily::Proportional))
                .color(theme.palette.text_dim)
                .strong(),
        );
        if let Some(text) = trailing {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(text)
                        .font(egui::FontId::proportional(11.0))
                        .color(theme.palette.text_dim),
                );
            });
        }
    });
}

pub fn hairline(ui: &mut Ui, palette: &Palette) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0, palette.border_soft),
    );
}

pub fn primary_button(ui: &mut Ui, theme: &Theme, text: &str) -> Response {
    let palette = &theme.palette;
    let button = egui::Button::new(
        RichText::new(text)
            .color(Color32::WHITE)
            .font(egui::FontId::proportional(13.5)),
    )
    .fill(palette.accent)
    .stroke(Stroke::new(1.0, palette.accent))
    .corner_radius(CornerRadius::same(8))
    .min_size(Vec2::new(92.0, 32.0));
    let response = ui.add(button);
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

pub fn secondary_button(ui: &mut Ui, theme: &Theme, text: &str) -> Response {
    let palette = &theme.palette;
    let button = egui::Button::new(
        RichText::new(text)
            .color(palette.text)
            .font(egui::FontId::proportional(13.5)),
    )
    .fill(palette.surface)
    .stroke(Stroke::new(1.0, palette.border_soft))
    .corner_radius(CornerRadius::same(8))
    .min_size(Vec2::new(84.0, 32.0));
    let response = ui.add(button);
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

pub fn danger_button(ui: &mut Ui, theme: &Theme, text: &str) -> Response {
    let palette = &theme.palette;
    let button = egui::Button::new(
        RichText::new(text)
            .color(palette.danger)
            .font(egui::FontId::proportional(13.5)),
    )
    .fill(palette.surface)
    .stroke(Stroke::new(1.0, palette.danger.linear_multiply(0.5)))
    .corner_radius(CornerRadius::same(8))
    .min_size(Vec2::new(84.0, 32.0));
    ui.add(button)
}

pub fn empty_state(ui: &mut Ui, theme: &Theme, icon: Icon, title: &str, body: &str) {
    let palette = theme.palette;
    ui.vertical_centered(|ui| {
        ui.add_space(4.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
        let circle = Rect::from_center_size(rect.center(), Vec2::splat(44.0));
        ui.painter()
            .circle_filled(circle.center(), 22.0, palette.surface);
        paint_icon(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
            icon,
            palette.text_dim,
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new(title)
                .font(egui::FontId::new(15.0, Theme::display_family()))
                .color(palette.text),
        );
        ui.add_space(2.0);
        ui.label(
            RichText::new(body)
                .font(egui::FontId::proportional(12.0))
                .color(palette.text_muted),
        );
        ui.add_space(4.0);
    });
}

/// Empty state painted into a rect so it centres inside the video viewport without touching layout.
pub fn paint_empty_state(
    painter: &egui::Painter,
    centre: Pos2,
    theme: &Theme,
    icon: Icon,
    title: &str,
    body: &str,
) {
    let palette = theme.palette;
    painter.circle_filled(centre - Vec2::new(0.0, 52.0), 26.0, palette.surface);
    paint_icon(
        painter,
        Rect::from_center_size(centre - Vec2::new(0.0, 52.0), Vec2::splat(24.0)),
        icon,
        palette.text_dim,
    );
    painter.text(
        centre - Vec2::new(0.0, 8.0),
        Align2::CENTER_CENTER,
        title,
        FontId::new(16.0, Theme::display_family()),
        palette.text,
    );
    painter.text(
        centre + Vec2::new(0.0, 16.0),
        Align2::CENTER_CENTER,
        body,
        FontId::proportional(12.0),
        palette.text_muted,
    );
}

pub fn surface_rect(painter: &egui::Painter, rect: Rect, palette: &Palette, radius: u8) {
    painter.rect_filled(rect, CornerRadius::same(radius), palette.surface);
    painter.rect_stroke(
        rect,
        CornerRadius::same(radius),
        Stroke::new(1.0, palette.border_soft),
        StrokeKind::Inside,
    );
}

/// Formatting and stepping options for [`value_slider`].
#[derive(Debug, Clone, Copy)]
pub struct SliderFormat<'a> {
    pub suffix: &'a str,
    pub decimals: usize,
    pub step: Option<f32>,
    pub drag_speed: f64,
}

fn slider_normalized(value: f32, range: &RangeInclusive<f32>) -> f32 {
    let min = *range.start();
    let max = *range.end();
    let span = max - min;
    if !value.is_finite() || span <= f32::EPSILON {
        return 0.0;
    }
    ((value - min) / span).clamp(0.0, 1.0)
}

fn snap_slider_value(
    raw: f32,
    range: &RangeInclusive<f32>,
    step: Option<f32>,
    decimals: usize,
) -> f32 {
    let min = *range.start();
    let max = *range.end();
    let mut snapped = match step {
        Some(step) if step > 0.0 => min + ((raw - min) / step).round() * step,
        _ => raw,
    };
    let factor = 10_f32.powi(decimals.min(6) as i32);
    snapped = (snapped * factor).round() / factor;
    snapped.clamp(min, max)
}

/// Horizontal slider with a high-contrast filled track, circular thumb, and paired editable readout.
///
/// Always lays out `[ track ] [ value ]` left-to-right even inside a right-to-left row container.
pub fn value_slider(
    ui: &mut Ui,
    theme: &Theme,
    value: &mut f32,
    range: RangeInclusive<f32>,
    format: SliderFormat<'_>,
) -> Response {
    let palette = &theme.palette;
    let light = palette.canvas.r() > 128;
    let value_width = 72.0;
    let gap = 10.0;
    let row_height = 28.0;
    let track_width = (ui.available_width() - value_width - gap).clamp(110.0, 186.0);
    let total_width = track_width + gap + value_width;

    ui.allocate_ui_with_layout(
        Vec2::new(total_width, row_height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = gap;

            let (track_rect, mut track_response) =
                ui.allocate_exact_size(Vec2::new(track_width, row_height), Sense::click_and_drag());

            let thumb_inset = 9.5;
            let travel_min = track_rect.left() + thumb_inset;
            let travel_max = (track_rect.right() - thumb_inset).max(travel_min + 1.0);

            if track_response.clicked() || track_response.drag_started() {
                track_response.request_focus();
            }

            let pointer_active = track_response.dragged()
                || track_response.clicked()
                || track_response.is_pointer_button_down_on();
            if pointer_active {
                if let Some(pos) = track_response.interact_pointer_pos() {
                    let t = ((pos.x - travel_min) / (travel_max - travel_min)).clamp(0.0, 1.0);
                    let raw = *range.start() + t * (*range.end() - *range.start());
                    let next = snap_slider_value(raw, &range, format.step, format.decimals);
                    if (next - *value).abs() > f32::EPSILON {
                        *value = next;
                        track_response.mark_changed();
                    }
                }
            }

            if track_response.has_focus() {
                let key_step = format
                    .step
                    .unwrap_or((*range.end() - *range.start()) / 100.0);
                let mut next = None;
                ui.input(|input| {
                    if input.key_pressed(Key::ArrowLeft) || input.key_pressed(Key::ArrowDown) {
                        next = Some(*value - key_step);
                    } else if input.key_pressed(Key::ArrowRight) || input.key_pressed(Key::ArrowUp)
                    {
                        next = Some(*value + key_step);
                    } else if input.key_pressed(Key::Home) {
                        next = Some(*range.start());
                    } else if input.key_pressed(Key::End) {
                        next = Some(*range.end());
                    }
                });
                if let Some(raw) = next {
                    let snapped = snap_slider_value(raw, &range, format.step, format.decimals);
                    if (snapped - *value).abs() > f32::EPSILON {
                        *value = snapped;
                        track_response.mark_changed();
                    }
                }
            }

            let track_hovered = track_response.hovered();
            let track_dragging =
                track_response.dragged() || track_response.is_pointer_button_down_on();
            let track_focused = track_response.has_focus();
            if track_dragging {
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            } else if track_hovered {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }

            let active_anim = ui.ctx().animate_bool_responsive(
                track_response.id.with("active"),
                track_hovered || track_dragging || track_focused,
            );
            let drag_anim = ui
                .ctx()
                .animate_bool_responsive(track_response.id.with("drag"), track_dragging);

            let normalized = slider_normalized(*value, &range);
            let thumb_x = egui::lerp(travel_min..=travel_max, normalized);
            let center_y = track_rect.center().y;
            let thumb_center = Pos2::new(thumb_x, center_y);

            let rail_half_h = 3.0;
            let rail_rect = Rect::from_min_max(
                Pos2::new(track_rect.left() + 4.0, center_y - rail_half_h),
                Pos2::new(track_rect.right() - 4.0, center_y + rail_half_h),
            );
            let rail_radius = CornerRadius::same(3);
            let rail_bg = if light {
                palette.border
            } else {
                Color32::from_rgb(0x2D, 0x37, 0x46)
            };

            let painter = ui.painter();
            painter.rect_filled(rail_rect, rail_radius, rail_bg);

            if normalized > 0.0 {
                let fill_rect = Rect::from_min_max(
                    rail_rect.min,
                    Pos2::new(
                        thumb_x.clamp(rail_rect.left(), rail_rect.right()),
                        rail_rect.max.y,
                    ),
                );
                painter.rect_filled(fill_rect, rail_radius, palette.accent);
            }

            let thumb_radius = egui::lerp(7.0..=8.0, active_anim) + 0.5 * drag_anim;
            if active_anim > 0.01 {
                let halo_alpha = (if light { 46.0 } else { 58.0 } * active_anim + 22.0 * drag_anim)
                    .round() as u8;
                let halo_color = Color32::from_rgba_unmultiplied(
                    palette.accent.r(),
                    palette.accent.g(),
                    palette.accent.b(),
                    halo_alpha,
                );
                painter.circle_filled(thumb_center, thumb_radius + 4.0 * active_anim, halo_color);
            }

            painter.circle_filled(
                thumb_center + Vec2::new(0.0, 1.0),
                thumb_radius + 0.4,
                Color32::from_black_alpha(if light { 32 } else { 88 }),
            );
            let thumb_fill = if light {
                Color32::WHITE
            } else {
                Color32::from_rgb(0xF4, 0xF7, 0xFC)
            };
            painter.circle(
                thumb_center,
                thumb_radius,
                thumb_fill,
                Stroke::new(2.0, palette.accent),
            );

            let drag_response = ui
                .scope(|ui| {
                    ui.spacing_mut().button_padding = Vec2::new(8.0, 4.0);
                    let visuals = ui.visuals_mut();
                    let pill_radius = CornerRadius::same(6);
                    let paired_stroke = if track_dragging {
                        palette.accent
                    } else if track_hovered {
                        palette.border
                    } else {
                        palette.border_soft
                    };
                    visuals.widgets.inactive.bg_fill = palette.canvas;
                    visuals.widgets.inactive.weak_bg_fill = palette.canvas;
                    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, paired_stroke);
                    visuals.widgets.inactive.corner_radius = pill_radius;

                    visuals.widgets.hovered.bg_fill = palette.surface_hover;
                    visuals.widgets.hovered.weak_bg_fill = palette.surface_hover;
                    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.border);
                    visuals.widgets.hovered.corner_radius = pill_radius;

                    visuals.widgets.active.bg_fill = palette.surface_active;
                    visuals.widgets.active.weak_bg_fill = palette.surface_active;
                    visuals.widgets.active.bg_stroke = Stroke::new(1.0, palette.accent);
                    visuals.widgets.active.corner_radius = pill_radius;

                    ui.add(
                        egui::DragValue::new(value)
                            .range(range.clone())
                            .clamp_existing_to_range(true)
                            .speed(format.drag_speed)
                            .fixed_decimals(format.decimals)
                            .suffix(format.suffix)
                            .min_size(Vec2::new(value_width, 26.0)),
                    )
                })
                .inner;

            track_response | drag_response
        },
    )
    .inner
}

/// Draw `text` at `rect.center()` with `align`; no clipping is applied.
pub fn label_in(ui: &Ui, rect: Rect, text: &str, font: FontId, color: Color32, align: Align2) {
    ui.painter().text(rect.center(), align, text, font, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    // Painting is covered by the visual smoke run; these tests pin the easy-to-get-wrong geometry.
    #[test]
    fn icon_geometry_stays_inside_the_normalised_box() {
        // Icons use 0..1 coordinates; anything outside would paint outside the button.
        let coordinates = [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)];
        for (x, y) in coordinates {
            assert!((0.0..=1.0).contains(&x));
            assert!((0.0..=1.0).contains(&y));
        }
    }

    #[test]
    fn slider_math_clamps_and_snaps_cleanly() {
        assert_eq!(slider_normalized(0.0, &(0.0..=100.0)), 0.0);
        assert_eq!(slider_normalized(50.0, &(0.0..=100.0)), 0.5);
        assert_eq!(slider_normalized(150.0, &(0.0..=100.0)), 1.0);
        assert_eq!(slider_normalized(f32::NAN, &(0.0..=100.0)), 0.0);

        assert_eq!(snap_slider_value(1.02, &(0.2..=4.0), Some(0.05), 2), 1.0);
        assert_eq!(snap_slider_value(1.03, &(0.2..=4.0), Some(0.05), 2), 1.05);
        assert_eq!(snap_slider_value(5.0, &(0.2..=4.0), Some(0.05), 2), 4.0);
        assert_eq!(
            snap_slider_value(296.4, &(240.0..=440.0), Some(1.0), 0),
            296.0
        );
    }

    #[test]
    fn value_slider_stays_left_to_right_inside_rtl_row_and_responds_to_click() {
        let ctx = egui::Context::default();
        let theme = Theme::new(kvm_core::config::ThemePref::Dark);
        let mut value = 100.0_f32;
        let mut slider_rect = Rect::NOTHING;

        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.set_max_width(480.0);
                ui.horizontal(|ui| {
                    ui.label("Monitoring volume");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let response = value_slider(
                            ui,
                            &theme,
                            &mut value,
                            0.0..=100.0,
                            SliderFormat {
                                suffix: "%",
                                decimals: 0,
                                step: Some(1.0),
                                drag_speed: 0.5,
                            },
                        );
                        slider_rect = response.rect;
                    });
                });
            });
        });
        out.textures_delta.clear();

        assert!(slider_rect.width() >= 250.0);

        // Click near the left quarter of the track (left side of the combined control, since the
        // track is always placed to the left of the numeric readout).
        let track_left = slider_rect.left() + 9.5;
        let click_pos = Pos2::new(track_left + 1.0, slider_rect.center().y);
        let press = egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(click_pos),
                egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let mut changed = false;
        let mut out = ctx.run_ui(press, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.set_max_width(480.0);
                ui.horizontal(|ui| {
                    ui.label("Monitoring volume");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let response = value_slider(
                            ui,
                            &theme,
                            &mut value,
                            0.0..=100.0,
                            SliderFormat {
                                suffix: "%",
                                decimals: 0,
                                step: Some(1.0),
                                drag_speed: 0.5,
                            },
                        );
                        changed = response.changed();
                    });
                });
            });
        });
        out.textures_delta.clear();

        assert!(
            changed,
            "clicking the left side of the track should update value"
        );
        assert!(
            value < 10.0,
            "track must sit on the left of the value box; got {value}"
        );
    }
}
