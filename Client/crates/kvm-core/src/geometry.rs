//! Map the pointer through the drawn video rect, never the window (chrome, letterbox, DPI differ).

use serde::{Deserialize, Serialize};

use crate::protocol::COORD_MAX;

/// In logical UI points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn from_size(width: f32, height: f32) -> Self {
        Self::new(0.0, 0.0, width, height)
    }

    pub const fn right(&self) -> f32 {
        self.x + self.width
    }

    pub const fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub const fn center_x(&self) -> f32 {
        self.x + self.width * 0.5
    }

    pub const fn center_y(&self) -> f32 {
        self.y + self.height * 0.5
    }

    pub fn is_usable(&self) -> bool {
        self.width > 0.0 && self.height > 0.0
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    /// Keep aspect ratio and centre; letterbox bars are outside pointer mapping.
    #[default]
    Fit,
    Stretch,
}

impl DisplayMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Stretch => "Stretch",
        }
    }

    pub const ALL: [Self; 2] = [Self::Fit, Self::Stretch];
}

pub fn content_rect(container: Rect, source_size: (u32, u32), mode: DisplayMode) -> Rect {
    let (source_width, source_height) = (source_size.0 as f32, source_size.1 as f32);
    if mode == DisplayMode::Stretch || source_width <= 0.0 || source_height <= 0.0 {
        return container;
    }
    if !container.is_usable() {
        return container;
    }
    let scale = (container.width / source_width).min(container.height / source_height);
    let width = source_width * scale;
    let height = source_height * scale;
    Rect::new(
        container.x + (container.width - width) * 0.5,
        container.y + (container.height - height) * 0.5,
        width,
        height,
    )
}

/// `None` outside the content rect so toolbar or letterbox clicks cannot move the remote pointer.
pub fn remote_position(point: (f32, f32), content: Rect, _mode: DisplayMode) -> Option<(u16, u16)> {
    if !content.is_usable() || !content.contains(point.0, point.1) {
        return None;
    }
    Some((
        scale_axis(point.0 - content.x, content.width),
        scale_axis(point.1 - content.y, content.height),
    ))
}

/// Clamp to the nearest picture edge; used while a button is held so the release still lands.
pub fn remote_position_clamped(point: (f32, f32), content: Rect) -> Option<(u16, u16)> {
    if !content.is_usable() {
        return None;
    }
    Some((
        scale_axis(point.0 - content.x, content.width),
        scale_axis(point.1 - content.y, content.height),
    ))
}

fn scale_axis(offset: f32, span: f32) -> u16 {
    if span <= 0.0 {
        return 0;
    }
    let ratio = (offset / span).clamp(0.0, 1.0);
    (ratio * COORD_MAX as f32).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewport() -> Rect {
        Rect::new(0.0, 0.0, 1000.0, 600.0)
    }

    #[test]
    fn fit_mode_letterboxes_a_wide_source() {
        // 16:9 in 1000x600 gives 1000x562.5, vertically centred at y = 18.75.
        let content = content_rect(viewport(), (1920, 1080), DisplayMode::Fit);
        assert!((content.width - 1000.0).abs() < 0.01);
        assert!((content.height - 562.5).abs() < 0.01);
        assert!((content.y - 18.75).abs() < 0.01);
    }

    #[test]
    fn stretch_mode_fills_the_viewport() {
        let content = content_rect(viewport(), (1920, 1080), DisplayMode::Stretch);
        assert_eq!(content, viewport());
    }

    #[test]
    fn corners_map_to_the_full_hid_range() {
        let content = content_rect(viewport(), (1000, 600), DisplayMode::Fit);
        assert_eq!(
            remote_position((0.0, 0.0), content, DisplayMode::Fit),
            Some((0, 0))
        );
        assert_eq!(
            remote_position((1000.0, 600.0), content, DisplayMode::Fit),
            Some((COORD_MAX, COORD_MAX))
        );
        assert_eq!(
            remote_position((500.0, 300.0), content, DisplayMode::Fit),
            Some((COORD_MAX / 2 + 1, COORD_MAX / 2 + 1))
        );
    }

    #[test]
    fn letterbox_area_is_not_mapped_in_fit_mode() {
        let content = content_rect(viewport(), (1920, 1080), DisplayMode::Fit);
        assert_eq!(
            remote_position((500.0, 2.0), content, DisplayMode::Fit),
            None
        );
        assert_eq!(
            remote_position((500.0, 598.0), content, DisplayMode::Fit),
            None
        );
    }

    #[test]
    fn points_outside_the_viewport_are_not_mapped_in_stretch_mode() {
        let content = content_rect(viewport(), (1920, 1080), DisplayMode::Stretch);
        assert_eq!(
            remote_position((1200.0, -50.0), content, DisplayMode::Stretch),
            None
        );
        assert_eq!(
            remote_position((500.0, 601.0), content, DisplayMode::Stretch),
            None
        );
        assert_eq!(
            remote_position((1000.0, 600.0), content, DisplayMode::Stretch),
            Some((COORD_MAX, COORD_MAX))
        );
    }

    #[test]
    fn dragging_outside_the_picture_clamps_to_its_edge() {
        let content = content_rect(viewport(), (1920, 1080), DisplayMode::Fit);
        assert_eq!(
            remote_position_clamped((500.0, 2.0), content),
            Some((COORD_MAX / 2 + 1, 0))
        );
        assert_eq!(
            remote_position_clamped((-20.0, 300.0), content),
            Some((0, COORD_MAX / 2 + 1))
        );
        assert_eq!(
            remote_position_clamped((500.0, 300.0), content),
            remote_position((500.0, 300.0), content, DisplayMode::Fit)
        );
    }

    #[test]
    fn zero_sized_viewport_is_rejected() {
        let content = content_rect(
            Rect::new(0.0, 0.0, 0.0, 0.0),
            (1920, 1080),
            DisplayMode::Fit,
        );
        assert_eq!(
            remote_position((10.0, 10.0), content, DisplayMode::Fit),
            None
        );
        assert_eq!(remote_position_clamped((10.0, 10.0), content), None);
    }

    #[test]
    fn asymmetric_letterbox_keeps_the_picture_centred() {
        let content = content_rect(
            Rect::new(100.0, 50.0, 400.0, 900.0),
            (1920, 1080),
            DisplayMode::Fit,
        );
        assert!((content.width - 400.0).abs() < 0.01);
        assert!((content.height - 225.0).abs() < 0.01);
        assert!((content.x - 100.0).abs() < 0.01);
        assert!((content.y - (50.0 + (900.0 - 225.0) / 2.0)).abs() < 0.01);
    }

    #[test]
    fn mapping_error_is_within_one_hid_unit() {
        let content = content_rect(viewport(), (1920, 1080), DisplayMode::Fit);
        for step in 0..=100 {
            let x = content.x + content.width * (step as f32 / 100.0);
            let y = content.y + content.height * (step as f32 / 100.0);
            let (rx, ry) = remote_position((x, y), content, DisplayMode::Fit).expect("mapped");
            let expected = (step as f32 / 100.0) * COORD_MAX as f32;
            assert!((rx as f32 - expected).abs() <= 1.0);
            assert!((ry as f32 - expected).abs() <= 1.0);
        }
    }
}
