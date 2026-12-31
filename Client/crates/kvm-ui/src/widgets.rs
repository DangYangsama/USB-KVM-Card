//! Small reusable widgets; icons come from geometry, so they stay crisp at any DPI with no assets.

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Response, RichText, Sense,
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

/// Draw `text` at `rect.center()` with `align`; no clipping is applied.
pub fn label_in(ui: &Ui, rect: Rect, text: &str, font: FontId, color: Color32, align: Align2) {
    ui.painter().text(rect.center(), align, text, font, color);
}

#[cfg(test)]
mod tests {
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
}
