//! Keep the Boss Chat thumb steady when GPUI replaces estimated row heights.

use super::*;

#[derive(Clone, Copy, PartialEq)]
struct ScrollPosition {
    offset: Pixels,
    maximum: Pixels,
}

impl ScrollPosition {
    // Map the fraction of remaining travel on either side of the anchor.
    // Both ends of the track still reach the corresponding end of the list.
    fn map(self, offset: Pixels, to: Self) -> Pixels {
        if offset < self.offset {
            to.offset * (offset / self.offset)
        } else if offset > self.offset {
            let fraction = (offset - self.offset) / (self.maximum - self.offset);
            to.offset + (to.maximum - to.offset) * fraction
        } else {
            to.offset
        }
    }

    fn measured(rows: &ListState, bottom: Pixels) -> Self {
        // GPUI includes padding in a seek but excludes it from the scrollbar
        // extent and the offset it reports for the implicit tail.
        let mut maximum = rows.max_offset_for_scrollbar().y;
        if maximum > Pixels::ZERO {
            maximum += bottom;
        }
        let offset = if rows.logical_scroll_top().item_ix == rows.item_count() {
            maximum
        } else {
            -rows.scroll_px_offset_for_scrollbar().y
        };
        Self {
            offset: offset.clamp(Pixels::ZERO, maximum),
            maximum,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct BossScrollbarAnchor {
    measured: ScrollPosition,
    track: ScrollPosition,
}

#[derive(Clone)]
struct BossChatScrollbar {
    rows: ListState,
    bottom: Pixels,
    viewport: gpui::Size<Pixels>,
    before: ScrollPosition,
    anchor: Rc<Cell<Option<BossScrollbarAnchor>>>,
}

impl BossChatReading {
    pub(in crate::app) fn scrollbar(
        &self,
        rows: ListState,
        bottom: Pixels,
    ) -> impl scrollbar::Scrollable + Clone + use<> {
        BossChatScrollbar {
            before: ScrollPosition::measured(&rows, bottom),
            viewport: rows.viewport_bounds().size,
            rows,
            bottom,
            anchor: self.scrollbar_anchor.clone(),
        }
    }
}

impl BossChatScrollbar {
    fn track_position(&self, measured: ScrollPosition) -> ScrollPosition {
        match self.anchor.get() {
            Some(anchor) if anchor.measured.maximum == measured.maximum => ScrollPosition {
                offset: anchor.measured.map(measured.offset, anchor.track),
                maximum: anchor.track.maximum,
            },
            _ => measured,
        }
    }
}

impl scrollbar::Scrollable for BossChatScrollbar {
    fn viewport_height(&self) -> Pixels {
        self.rows.viewport_bounds().size.height
    }

    fn max_offset(&self) -> Pixels {
        // The overlay reads geometry after layout. A wheel event has already
        // moved the list *before* layout. Pair that thumb position with the
        // new measurements so replacing estimates never counts as scrolling.
        let after = ScrollPosition::measured(&self.rows, self.bottom);
        if self.viewport != self.rows.viewport_bounds().size
            || self.before.maximum == Pixels::ZERO
            || after.offset == Pixels::ZERO
            || after.offset == after.maximum
        {
            self.anchor.set(None);
        } else if self.before != after {
            self.anchor.set(Some(BossScrollbarAnchor {
                measured: after,
                track: self.track_position(self.before),
            }));
        } else if self
            .anchor
            .get()
            .is_some_and(|a| a.measured.maximum != after.maximum)
        {
            self.anchor.set(None);
        }
        self.track_position(after).maximum
    }

    fn scrolled(&self) -> Pixels {
        self.track_position(ScrollPosition::measured(&self.rows, self.bottom))
            .offset
    }

    fn scroll_to(&self, offset: Pixels) {
        let target = self
            .anchor
            .get()
            .map_or(offset, |anchor| anchor.track.map(offset, anchor.measured));
        self.rows
            .set_offset_from_scrollbar(point(Pixels::ZERO, -target));
    }
}
