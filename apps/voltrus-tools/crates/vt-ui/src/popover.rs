//! Where a popover menu opens and how tall it may be, so a long one (the
//! fourteen simulators of "New simulator") stays inside the window and
//! scrolls instead of running off its bottom edge.

use gpui::{Corner, Pixels, px};

/// Below this much room under its anchor a popover opens above it instead,
/// when there is more room there.
pub const MIN_ROOM: f32 = 200.0;

/// Where a popover goes: under its anchor or above it, and the height its
/// list may take before it scrolls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub max_height: Pixels,
    pub above: bool,
}

impl Fit {
    /// The corner of the popover that sits at its anchor: a top corner when
    /// it opens below, a bottom one above. `right`: aligned on the anchor's
    /// right edge.
    pub fn corner(self, right: bool) -> Corner {
        match (self.above, right) {
            (false, false) => Corner::TopLeft,
            (false, true) => Corner::TopRight,
            (true, false) => Corner::BottomLeft,
            (true, true) => Corner::BottomRight,
        }
    }

    /// The gap between anchor and popover, signed for the side it opens on.
    pub fn offset_y(self, gap: Pixels) -> Pixels {
        if self.above { -gap } else { gap }
    }
}

/// Fits a popover anchored at `anchor_y` (from the window's top), `gap` from
/// its anchor, in a window `window_height` tall, keeping `margin` from the
/// window's edges.
pub fn fit(anchor_y: Pixels, gap: Pixels, window_height: Pixels, margin: Pixels) -> Fit {
    let (anchor_y, gap, height, margin) = (
        f32::from(anchor_y),
        f32::from(gap),
        f32::from(window_height),
        f32::from(margin),
    );
    let below = height - anchor_y - gap - margin;
    let above = anchor_y - gap - margin;
    let (room, above) = if below >= MIN_ROOM || below >= above {
        (below, false)
    } else {
        (above, true)
    };
    Fit {
        max_height: px(room.max(0.0)),
        above,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_under_the_title_bar_takes_the_room_down_to_the_bottom_margin() {
        // The sidebar's "+" in the smallest window (960 × 600).
        let fit = fit(px(52.0), px(8.0), px(600.0), px(12.0));
        assert!(!fit.above);
        assert_eq!(fit.max_height, px(528.0));
        assert_eq!(fit.corner(false), Corner::TopLeft);
        assert_eq!(fit.offset_y(px(8.0)), px(8.0));
    }

    #[test]
    fn near_the_bottom_it_opens_above() {
        let fit = fit(px(820.0), px(2.0), px(900.0), px(12.0));
        assert!(fit.above);
        assert_eq!(fit.max_height, px(806.0));
        assert_eq!(fit.corner(true), Corner::BottomRight);
        assert_eq!(fit.offset_y(px(2.0)), px(-2.0));
    }

    #[test]
    fn it_never_asks_for_a_negative_height() {
        let fit = fit(px(10.0), px(8.0), px(12.0), px(12.0));
        assert_eq!(fit.max_height, px(0.0));
    }

    #[test]
    fn enough_room_below_wins_over_more_room_above() {
        let fit = fit(px(600.0), px(4.0), px(900.0), px(12.0));
        assert!(!fit.above, "284 px below is enough");
        assert_eq!(fit.max_height, px(284.0));
    }
}
