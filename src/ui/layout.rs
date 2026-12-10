//! The places of the bars, the video and the OSD on the screen (Settings, Display, Bar).

use egui::{Rect, pos2};

use super::theme;
use crate::settings::{BarMode, BarPosition, Scale};

/// A side bar is at least this wide; it fills the black area beside a narrower picture when that is wider.
pub const SIDE_BAR_MIN: f32 = 104.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// The visible bars: the edge and the rectangle, from the screen edge (also below a cutout).
    pub bars: Vec<(Edge, Rect)>,
    /// The area that the video surface fits into.
    pub video_area: Rect,
    /// The picture: the video fitted into its area, centred.
    pub picture: Rect,
    /// Where the OSD texts go: inside the safe area, not below a bar, and on the picture when the bars are beside
    /// it.
    pub osd: Rect,
}

/// `full`: the whole surface; `safe`: without the cutout. `aspect`: width ÷ height of the video.
pub fn layout(
    full: Rect,
    safe: Rect,
    position: BarPosition,
    mode: BarMode,
    visible: bool,
    aspect: f32,
    scale: Scale,
) -> Screen {
    let aspect = if aspect.is_finite() && aspect > 0.1 {
        aspect
    } else {
        16.0 / 9.0
    };
    let mut bars = Vec::new();
    if visible || mode != BarMode::AutoHide {
        match position {
            BarPosition::Top => {
                let bottom = safe.top() + theme::BAR_HEIGHT;
                bars.push((Edge::Top, Rect::from_min_max(full.min, pos2(full.right(), bottom))));
            }
            BarPosition::Left | BarPosition::Right | BarPosition::Both => {
                let sides = if position == BarPosition::Both { 2.0 } else { 1.0 };
                // The black area beside a picture of the full height.
                let free = (full.width() - full.height() * aspect).max(0.0) / sides;
                if position != BarPosition::Right {
                    let w = (safe.left() - full.left() + SIDE_BAR_MIN).max(free);
                    bars.push((
                        Edge::Left,
                        Rect::from_min_max(full.min, pos2(full.left() + w, full.bottom())),
                    ));
                }
                if position != BarPosition::Left {
                    let w = (full.right() - safe.right() + SIDE_BAR_MIN).max(free);
                    bars.push((
                        Edge::Right,
                        Rect::from_min_max(pos2(full.right() - w, full.top()), full.max),
                    ));
                }
            }
        }
    }

    let without_bars = |mut r: Rect| {
        for (edge, b) in &bars {
            match edge {
                Edge::Top => r.min.y = r.min.y.max(b.bottom()),
                Edge::Left => r.min.x = r.min.x.max(b.right()),
                Edge::Right => r.max.x = r.max.x.min(b.left()),
            }
        }
        r
    };
    let video_area = if mode == BarMode::Beside {
        without_bars(full)
    } else {
        full
    };
    let picture = match scale {
        Scale::Fit => fit(video_area, aspect),
        Scale::Fill => fill(video_area, aspect),
        Scale::Stretch => video_area,
    };
    let mut osd = without_bars(safe).shrink(theme::EDGE);
    if mode == BarMode::Beside {
        osd = osd.intersect(picture.shrink(theme::SPACE_2));
    }
    Screen {
        bars,
        video_area,
        picture,
        osd,
    }
}

/// The largest rectangle of `aspect` in `area`, centred.
pub fn fit(area: Rect, aspect: f32) -> Rect {
    let (w, h) = if area.width() / area.height() > aspect {
        (area.height() * aspect, area.height())
    } else {
        (area.width(), area.width() / aspect)
    };
    Rect::from_center_size(area.center(), egui::vec2(w, h))
}

/// The smallest rectangle of `aspect` that covers `area`, centred: the picture is cut at two edges.
pub fn fill(area: Rect, aspect: f32) -> Rect {
    let (w, h) = if area.width() / area.height() > aspect {
        (area.width(), area.width() / aspect)
    } else {
        (area.height() * aspect, area.height())
    };
    Rect::from_center_size(area.center(), egui::vec2(w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2400 × 1080 phone at 2.625 pixels per point, with a cutout of 49 points on the left.
    fn phone() -> (Rect, Rect) {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(914.0, 411.0));
        let safe = Rect::from_min_max(pos2(49.0, 0.0), pos2(914.0, 411.0));
        (full, safe)
    }

    #[test]
    fn auto_hide_hidden_has_no_bars_and_the_full_video() {
        let (full, safe) = phone();
        let s = layout(
            full,
            safe,
            BarPosition::Top,
            BarMode::AutoHide,
            false,
            16.0 / 9.0,
            Scale::Fit,
        );
        assert!(s.bars.is_empty());
        assert_eq!(s.video_area, full);
        assert!((s.picture.height() - 411.0).abs() < 0.01);
    }

    #[test]
    fn top_bar_beside_moves_the_video_down() {
        let (full, safe) = phone();
        let s = layout(
            full,
            safe,
            BarPosition::Top,
            BarMode::Beside,
            false,
            16.0 / 9.0,
            Scale::Fit,
        );
        assert_eq!(
            s.bars,
            vec![(Edge::Top, Rect::from_min_max(pos2(0.0, 0.0), pos2(914.0, 48.0)))]
        );
        assert_eq!(s.video_area.top(), 48.0);
        assert!((s.picture.height() - 363.0).abs() < 0.01);
        assert!(s.osd.top() >= s.picture.top());
    }

    #[test]
    fn side_bars_use_the_black_areas_and_keep_out_of_the_cutout() {
        let (full, safe) = phone();
        let s = layout(
            full,
            safe,
            BarPosition::Both,
            BarMode::Beside,
            true,
            16.0 / 9.0,
            Scale::Fit,
        );
        let (left, right) = (s.bars[0].1, s.bars[1].1);
        // Left: the cutout (49) and the minimum width; right: the minimum width.
        assert_eq!(left.width(), 49.0 + SIDE_BAR_MIN);
        assert_eq!(right.width(), SIDE_BAR_MIN);
        assert_eq!(s.video_area.left(), left.right());
        assert_eq!(s.video_area.right(), right.left());
        assert!(s.picture.width() <= s.video_area.width() + 0.01);
    }

    #[test]
    fn fill_covers_the_area_and_cuts_the_picture() {
        let (full, safe) = phone();
        let s = layout(
            full,
            safe,
            BarPosition::Top,
            BarMode::AutoHide,
            false,
            16.0 / 9.0,
            Scale::Fill,
        );
        assert!((s.picture.width() - 914.0).abs() < 0.01);
        assert!(s.picture.height() > 411.0);
        assert_eq!(s.picture.center(), full.center());
        let s = layout(
            full,
            safe,
            BarPosition::Top,
            BarMode::AutoHide,
            false,
            16.0 / 9.0,
            Scale::Stretch,
        );
        assert_eq!(s.picture, full);
    }

    #[test]
    fn a_wide_black_area_is_filled_by_the_bar() {
        // A 4:3 picture on a wide screen: the black areas are wider than the minimum.
        let (full, safe) = phone();
        let s = layout(
            full,
            safe,
            BarPosition::Right,
            BarMode::Always,
            true,
            4.0 / 3.0,
            Scale::Fit,
        );
        let free = 914.0 - 411.0 * 4.0 / 3.0;
        assert!((s.bars[0].1.width() - free).abs() < 0.01);
        // Over the video: the video keeps the full screen, the OSD keeps out of the bar.
        assert_eq!(s.video_area, full);
        assert!(s.osd.right() <= s.bars[0].1.left());
    }
}
