//! Which part of an element can be seen, for `IntersectionObserver`.

use crate::{BaseDocument, BoundingRect, NodeId};
use markup5ever::local_name;
use style::computed_values::overflow_x::T as Overflow;
use stylo_taffy::CopyStyleGetters as _;

/// How far a root's edge is moved outwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Margin {
    Pixels(f64),
    /// A part of the root's width (left and right) or height (top and bottom).
    Part(f64),
}

impl Margin {
    fn of(self, size: f64) -> f64 {
        match self {
            Margin::Pixels(pixels) => pixels,
            Margin::Part(part) => part * size,
        }
    }
}

/// What [`BaseDocument::sighting`] found. Everything is relative to the viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sighting {
    pub target: BoundingRect,
    pub root: BoundingRect,
    /// The part of the target that shows inside the root. It can be empty and still count, for
    /// example for a target without a height. `None` if the target doesn't touch the root.
    pub seen: Option<BoundingRect>,
}

impl Sighting {
    /// How much of the target shows, from 0 to 1. `None` if it doesn't touch the root.
    pub fn ratio(&self) -> Option<f64> {
        let seen = self.seen?;
        let whole = self.target.width * self.target.height;
        Some(if whole > 0.0 {
            (seen.width * seen.height / whole).min(1.0)
        } else {
            1.0
        })
    }
}

impl BoundingRect {
    /// What two rects share. Rects that only touch share an edge without a size.
    fn shared_with(self, other: BoundingRect) -> Option<BoundingRect> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = (self.x + self.width).min(other.x + other.width) - x;
        let height = (self.y + self.height).min(other.y + other.height) - y;
        (width >= 0.0 && height >= 0.0).then_some(BoundingRect {
            x,
            y,
            width,
            height,
        })
    }
}

impl BaseDocument {
    /// Works out how much of `target` shows inside `root`, or inside the viewport if there is no
    /// root. `margins` move the root's top, right, bottom and left edge outwards.
    ///
    /// Uses the layout as it is, so resolve the document first.
    pub fn sighting(
        &self,
        target: NodeId,
        root: Option<NodeId>,
        margins: [Margin; 4],
    ) -> Option<Sighting> {
        let node = self.get_node(target)?;
        let nothing = BoundingRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
        let inner = match root {
            Some(root) if self.clips(root) => self.padding_rect(root),
            Some(root) => self.get_client_bounding_rect(root),
            None => {
                let viewport = self.viewport();
                let scale = viewport.scale_f64();
                Some(BoundingRect {
                    width: f64::from(viewport.window_size.0) / scale,
                    height: f64::from(viewport.window_size.1) / scale,
                    ..nothing
                })
            }
        }
        .unwrap_or(nothing);
        let [top, right, bottom, left] = margins;
        let (top, left) = (top.of(inner.height), left.of(inner.width));
        let area = BoundingRect {
            x: inner.x - left,
            y: inner.y - top,
            width: (inner.width + left + right.of(inner.width)).max(0.0),
            height: (inner.height + top + bottom.of(inner.height)).max(0.0),
        };

        if !node.flags.is_in_document() || !node.has_boxes() {
            return Some(Sighting {
                target: nothing,
                root: area,
                seen: None,
            });
        }
        let whole = self.get_client_bounding_rect(target)?;

        // Boxes on the way to the root hide what sticks out of them.
        let mut seen = Some(whole);
        let mut inside_root = root.is_none();
        let mut around = node.containing_block();
        while let Some(id) = around {
            if Some(id) == root {
                inside_root = true;
                break;
            }
            if self.clips(id) {
                let edge = self.padding_rect(id);
                seen = seen.and_then(|seen| seen.shared_with(edge?));
            }
            around = self.get_node(id)?.containing_block();
        }
        Some(Sighting {
            target: whole,
            root: area,
            seen: seen
                .filter(|_| inside_root)
                .and_then(|seen| seen.shared_with(area)),
        })
    }

    /// Whether a box hides what sticks out of it. What the page's own box and `<body>` ask for
    /// is up to the viewport.
    fn clips(&self, id: NodeId) -> bool {
        let Some(node) = self.get_node(id) else {
            return false;
        };
        let hides = |id: NodeId| {
            self.get_node(id)
                .and_then(|node| node.primary_styles())
                .is_some_and(|style| {
                    style.clone_overflow_x() != Overflow::Visible
                        || style.clone_overflow_y() != Overflow::Visible
                })
        };
        let page = self.root_element().id;
        let is_body = node.parent == Some(page) && node.data.is_element_with_tag_name(&local_name!("body"));
        hides(id) && id != page && !(is_body && !hides(page))
    }

    /// The box inside an element's border.
    fn padding_rect(&self, id: NodeId) -> Option<BoundingRect> {
        let rect = self.get_client_bounding_rect(id)?;
        let border = self.get_node(id)?.final_layout().border;
        Some(BoundingRect {
            x: rect.x + f64::from(border.left),
            y: rect.y + f64::from(border.top),
            width: (rect.width - f64::from(border.left + border.right)).max(0.0),
            height: (rect.height - f64::from(border.top + border.bottom)).max(0.0),
        })
    }

    /// The sizes that `ResizeObserver` reports: the content box, the border box, and where the
    /// content starts inside the padding. Everything is zero without a box.
    pub fn observed_size(&self, id: NodeId) -> [f64; 6] {
        let node = self
            .get_node(id)
            .filter(|node| node.flags.is_in_document() && node.has_boxes());
        let Some(node) = node else {
            return [0.0; 6];
        };
        let layout = node.unrounded_layout();
        [
            layout.content_box_width(),
            layout.content_box_height(),
            layout.size.width,
            layout.size.height,
            layout.padding.left,
            layout.padding.top,
        ]
        .map(|value| crate::document::snap_to_layout_unit(f64::from(value)))
    }
}
