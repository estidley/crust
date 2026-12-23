//! Boxes with `position: sticky`, which stay in view while the box around them scrolls past.

use crate::{BaseDocument, Node};
use blitz_traits::node_id::NodeId;
use style::computed_values::position::T as Position;
use style::values::computed::{CSSPixelLength, Inset};
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use taffy::{Point, Rect};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Sticky {
    node: NodeId,
    /// Where layout put it.
    base: Point<f32>,
    /// How far it is from there.
    by: Point<f32>,
    /// Whether it stays where it is in the window when the page scrolls a bit further.
    is_stuck: bool,
}

/// How far a box moves in one axis, and whether its place in the window is what decides that.
/// `start` and `end` are what it keeps from the edges of `port`, and `room` is what it stays in.
fn shift(
    own: (f32, f32),
    port: (f32, f32),
    room: (f32, f32),
    start: Option<f32>,
    end: Option<f32>,
) -> (f32, bool) {
    let mut by = 0.0;
    let mut is_stuck = false;
    if let Some(end) = end {
        let wanted = port.1 - end - own.1;
        let most = (room.0 - own.0).min(0.0);
        if wanted < 0.0 {
            by = wanted.max(most);
            is_stuck = wanted > most;
        }
    }
    if let Some(start) = start {
        let wanted = port.0 + start - own.0;
        let most = (room.1 - own.1).max(0.0);
        if wanted > by {
            by = wanted.min(most).max(by);
            is_stuck = wanted < most;
        }
    }
    (by, is_stuck)
}

impl Node {
    /// Where the box is, before anything inside it scrolls.
    fn origin(&self) -> Point<f32> {
        let place = self.absolute_position(0.0, 0.0);
        Point {
            x: place.x + self.scroll_offset().x as f32,
            y: place.y + self.scroll_offset().y as f32,
        }
    }

    /// The box inside border and padding.
    fn inner_box(&self) -> Rect<f32> {
        let (layout, origin) = (self.final_layout(), self.origin());
        let (border, padding) = (layout.border, layout.padding);
        Rect {
            left: origin.x + border.left + padding.left,
            top: origin.y + border.top + padding.top,
            right: origin.x + layout.size.width - border.right - padding.right,
            bottom: origin.y + layout.size.height - border.bottom - padding.bottom,
        }
    }
}

impl BaseDocument {
    /// Remembers a box if it is sticky. Called when its layout is known.
    pub(crate) fn note_sticky(&mut self, node_id: NodeId, base: Point<f32>) {
        if self.nodes[node_id].position() == Position::Sticky {
            self.sticky.push(Sticky {
                node: node_id,
                base,
                by: Point::ZERO,
                is_stuck: false,
            });
        }
    }

    /// Moves all sticky boxes to where they are now. Needed after layout and after scrolling.
    pub(crate) fn place_sticky(&mut self) {
        if self.sticky.is_empty() {
            return;
        }
        let mut all = std::mem::take(&mut self.sticky);
        let scale = self.viewport.scale();
        let mut has_moved = false;
        for sticky in &mut all {
            let (by, is_stuck) = self.sticky_shift(sticky).unwrap_or_default();
            sticky.is_stuck = is_stuck;
            sticky.by = by.map(|by| (by * scale).round() / scale);
            let Some(node) = self.nodes.get_mut(sticky.node) else {
                continue;
            };
            let place = Point {
                x: sticky.base.x + sticky.by.x,
                y: sticky.base.y + sticky.by.y,
            };
            if node.final_layout().location != place {
                node.final_layout_mut().location = place;
                has_moved = true;
            }
        }
        self.sticky = all;
        if has_moved {
            self.nodes.bump_geometry_generation();
        }
    }

    /// How far a box is from where layout put it, because it is sticky.
    pub(crate) fn sticky_offset(&self, node_id: NodeId) -> Point<f32> {
        let sticky = self.sticky.iter().find(|sticky| sticky.node == node_id);
        sticky.map_or(Point::ZERO, |sticky| sticky.by)
    }

    /// Whether a sticky box keeps its place in the window while the page scrolls.
    pub fn is_stuck(&self, node_id: NodeId) -> bool {
        let mut all = self.sticky.iter();
        all.any(|sticky| sticky.node == node_id && sticky.is_stuck)
    }

    fn sticky_shift(&self, sticky: &Sticky) -> Option<(Point<f32>, bool)> {
        let node = self.get_node(sticky.node)?;
        let around = |node: &Node| self.get_node(node.containing_block()?);
        let parent = around(node)?;

        // Cells of a table can go wherever the table is.
        let mut room = parent;
        while room.display_style().is_some_and(|display| {
            display.outside() == DisplayOutside::InternalTable
                && display.inside() != DisplayInside::TableCell
        }) {
            room = around(room)?;
        }
        let mut scroller = Some(parent);
        while let Some(node) = scroller.filter(|node| !node.is_scroll_container()) {
            scroller = around(node);
        }

        // Everything is measured in the window, or in the page if the page doesn't move it.
        let page = if node.is_viewport_anchored() {
            crate::Point::ZERO
        } else {
            self.viewport_scroll()
        };
        let port = match scroller {
            Some(scroller) => scroller.inner_box(),
            None => {
                let (width, height) = self.viewport.window_size;
                let scale = self.viewport.scale();
                Rect {
                    left: page.x as f32,
                    top: page.y as f32,
                    right: page.x as f32 + width as f32 / scale,
                    bottom: page.y as f32 + height as f32 / scale,
                }
            }
        };
        let mut space = room.inner_box();
        if scroller.is_some_and(|scroller| scroller.id == room.id) {
            let (layout, scrolled) = (room.final_layout(), room.scroll_offset());
            let padding = layout.padding;
            space.left -= scrolled.x as f32;
            space.top -= scrolled.y as f32;
            space.right = space.left + room.scroll_width() - padding.left - padding.right;
            space.bottom = space.top + room.scroll_height() - padding.top - padding.bottom;
        }

        let layout = node.final_layout();
        let (size, margin) = (layout.size, layout.margin);
        let place = parent.absolute_position(sticky.base.x, sticky.base.y);
        let style = node.primary_styles()?;
        let position = style.get_position();
        let inset = |inset: &Inset, whole: f32| match inset {
            Inset::LengthPercentage(length) => {
                Some(length.resolve(CSSPixelLength::new(whole)).px())
            }
            _ => None,
        };
        let (width, height) = (port.right - port.left, port.bottom - port.top);
        let (x, _) = shift(
            (place.x, place.x + size.width),
            (port.left, port.right),
            (space.left + margin.left, space.right - margin.right),
            inset(&position.left, width),
            inset(&position.right, width),
        );
        let (y, is_stuck) = shift(
            (place.y, place.y + size.height),
            (port.top, port.bottom),
            (space.top + margin.top, space.bottom - margin.bottom),
            inset(&position.top, height),
            inset(&position.bottom, height),
        );
        Some((Point { x, y }, is_stuck && scroller.is_none()))
    }
}

#[cfg(test)]
mod tests {
    use super::shift;

    #[test]
    fn boxes_stick_only_as_long_as_there_is_room() {
        let port = (100.0, 700.0);
        // Not reached yet, stuck, and pushed out by the end of its container
        assert_eq!(shift((150.0, 190.0), port, (0.0, 900.0), Some(10.0), None), (0.0, false));
        assert_eq!(shift((50.0, 90.0), port, (0.0, 900.0), Some(10.0), None), (60.0, true));
        assert_eq!(shift((50.0, 90.0), port, (0.0, 120.0), Some(10.0), None), (30.0, false));
        // The same at the lower edge
        assert_eq!(shift((800.0, 840.0), port, (0.0, 900.0), None, Some(5.0)), (-145.0, true));
        assert_eq!(shift((800.0, 840.0), port, (780.0, 900.0), None, Some(5.0)), (-20.0, false));
        assert_eq!(shift((50.0, 90.0), port, (0.0, 900.0), None, None), (0.0, false));
    }
}
