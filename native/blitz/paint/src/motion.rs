//! Whether something that an animation moves can be seen in a picture.

use anyrender::{Paint, recording::RenderCommand};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};
use peniko::{ImageAlphaType, ImageData, ImageFormat};
use std::cell::RefCell;

/// Looks through a picture in the order in which it is painted. What moves counts as seen unless
/// something that isn't transparent comes on top of it later.
pub(crate) fn is_seen(commands: &[RenderCommand], width: u32, height: u32) -> bool {
    let (begins, ends) = (crate::render::motion_mark(true), crate::render::motion_mark(false));
    let window = Rect::new(0.0, 0.0, width.into(), height.into());
    let mut seen: Vec<Rect> = Vec::new();
    let mut layers: Vec<Layer> = Vec::new();
    // For each moving element around: whether it is hidden, though not all that is in it.
    let mut moving: Vec<bool> = Vec::new();
    for command in commands {
        let area = match command {
            RenderCommand::PushLayer(layer) => {
                // It may be half transparent, or become so by a mask.
                layers.push(Layer::new(layer.transform, &layer.clip, false));
                continue;
            }
            RenderCommand::PushClipLayer(layer) => {
                layers.push(Layer::new(layer.transform, &layer.clip, true));
                continue;
            }
            RenderCommand::PushMaskLayer(layer) => {
                layers.push(Layer::new(layer.transform, &layer.clip, false));
                continue;
            }
            RenderCommand::PopLayer => {
                layers.pop();
                continue;
            }
            RenderCommand::Fill(fill) if fill.transform == ends => {
                moving.pop();
                continue;
            }
            RenderCommand::Fill(fill) if fill.transform == begins => {
                moving.push(fill.shape.is_empty());
                (!fill.shape.is_empty()).then(|| fill.shape.bounding_box())
            }
            RenderCommand::Fill(fill) if !moving.is_empty() => {
                Some(fill.transform.transform_rect_bbox(fill.shape.bounding_box()))
            }
            RenderCommand::Stroke(stroke) if !moving.is_empty() => {
                let area = stroke.shape.bounding_box().inflate(stroke.style.width, stroke.style.width);
                Some(stroke.transform.transform_rect_bbox(area))
            }
            RenderCommand::Fill(fill) if !seen.is_empty() => {
                let is_solid = match &fill.brush {
                    Paint::Solid(color) => color.components[3] >= 1.0,
                    Paint::Image(image) => {
                        image.sampler.alpha >= 1.0 && is_opaque(&image.image)
                    }
                    _ => false,
                };
                if is_solid && layers.iter().all(|layer| layer.is_solid) {
                    let image = match &fill.brush {
                        Paint::Image(image) => {
                            let to_page = fill.transform * fill.brush_transform.unwrap_or_default();
                            let size = (image.image.width.into(), image.image.height.into());
                            Some((to_page.inverse(), Rect::from_origin_size(Point::ORIGIN, size)))
                        }
                        _ => None,
                    };
                    let cover = Layer::new(fill.transform, &fill.shape, true);
                    seen.retain(|area| {
                        let is_covered = cover.contains(*area)
                            && layers.iter().all(|layer| layer.contains(*area))
                            && image.is_none_or(|(to_image, all)| {
                                corners(*area).iter().all(|at| all.contains(to_image * *at))
                            });
                        !is_covered
                    });
                }
                continue;
            }
            // How far these reach isn't noted.
            RenderCommand::GlyphRun(_) | RenderCommand::BoxShadow(_)
                if moving.last().is_some_and(|is_hidden| *is_hidden) =>
            {
                Some(window)
            }
            // Letters are inside of the area that was marked, and shadows come with a box.
            _ => continue,
        };
        let shown = |area: Rect| {
            let rest = layers.iter().fold(area.intersect(window), |rest, layer| {
                rest.intersect(layer.bounds)
            });
            // Something without a size may be about to grow.
            let touches = |other: Rect| {
                area.x0 <= other.x1 && area.x1 >= other.x0 && area.y0 <= other.y1 && area.y1 >= other.y0
            };
            (touches(window) && layers.iter().all(|layer| touches(layer.bounds))).then_some(rest)
        };
        if let Some(area) = area.and_then(shown) {
            seen.push(area);
        }
    }
    !seen.is_empty()
}

struct Layer<'a> {
    to_shape: Affine,
    shape: &'a BezPath,
    bounds: Rect,
    is_solid: bool,
}

impl<'a> Layer<'a> {
    fn new(transform: Affine, shape: &'a BezPath, is_solid: bool) -> Self {
        Self {
            to_shape: transform.inverse(),
            shape,
            bounds: transform.transform_rect_bbox(shape.bounding_box()),
            is_solid,
        }
    }

    /// Whether the whole area is inside. A shape without dents contains it if it contains its
    /// corners.
    fn contains(&self, area: Rect) -> bool {
        self.bounds.contains_rect(area)
            && has_no_dents(self.shape)
            && corners(area).iter().all(|at| self.shape.contains(self.to_shape * *at))
    }
}

/// The corners, a little further in, as edges are smoothed.
fn corners(area: Rect) -> [Point; 4] {
    let inset = |length: f64| (length / 4.0).min(0.01);
    let area = area.inset((-inset(area.width()), -inset(area.height())));
    let Rect { x0, y0, x1, y1 } = area;
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(Point::from)
}

fn has_no_dents(shape: &BezPath) -> bool {
    let mut points: Vec<Point> = Vec::new();
    for element in shape.elements() {
        match *element {
            PathEl::MoveTo(_) if !points.is_empty() => return false,
            PathEl::MoveTo(a) | PathEl::LineTo(a) => points.push(a),
            PathEl::QuadTo(a, b) => points.extend([a, b]),
            PathEl::CurveTo(a, b, c) => points.extend([a, b, c]),
            PathEl::ClosePath => {}
        }
    }
    points.dedup_by(|a, b| a.distance(*b) < 1e-6);
    if points.len() > 1 && points[0].distance(points[points.len() - 1]) < 1e-6 {
        points.pop();
    }
    let count = points.len();
    let (mut left, mut right, mut turned) = (false, false, 0.0);
    for i in 0..count {
        let (a, b, c) = (points[i], points[(i + 1) % count], points[(i + 2) % count]);
        let (before, after) = (b - a, c - b);
        let turn = before.cross(after);
        left |= turn < -1e-6;
        right |= turn > 1e-6;
        turned += turn.atan2(before.dot(after));
    }
    // Once around, not twice as in a star.
    count > 2 && !(left && right) && turned.abs() < 1.5 * std::f64::consts::TAU
}

/// Whether no part of an image lets anything through. Looked up once for each image.
fn is_opaque(image: &ImageData) -> bool {
    const REMEMBERED: usize = 64;
    thread_local! {
        static KNOWN: RefCell<Vec<(u64, bool)>> = const { RefCell::new(Vec::new()) };
    }
    if !matches!(image.format, ImageFormat::Rgba8 | ImageFormat::Bgra8)
        || !matches!(image.alpha_type, ImageAlphaType::Alpha | ImageAlphaType::AlphaPremultiplied)
    {
        return false;
    }
    let id = image.data.id();
    KNOWN.with_borrow_mut(|known| {
        if let Some((_, is_opaque)) = known.iter().find(|(known, _)| *known == id) {
            return *is_opaque;
        }
        let is_opaque = image.data.data().iter().skip(3).step_by(4).all(|alpha| *alpha == u8::MAX);
        if known.len() == REMEMBERED {
            known.remove(0);
        }
        known.push((id, is_opaque));
        is_opaque
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyrender::{AntiAliasing, PaintScene, Scene};
    use peniko::{Blob, Color, Fill, ImageBrush};
    use std::sync::Arc;

    #[test]
    fn only_images_without_holes_cover_what_moves() {
        let is_seen_behind = |last_alpha: u8, size: f64| {
            let mut pixels = vec![255_u8; 4 * 4 * 4];
            pixels[63] = last_alpha;
            let image = ImageBrush::new(ImageData {
                data: Blob::new(Arc::new(pixels)),
                format: ImageFormat::Rgba8,
                alpha_type: ImageAlphaType::Alpha,
                width: 4,
                height: 4,
            });
            let mut scene = Scene::new();
            let smooth = AntiAliasing::Enabled;
            let place = Rect::new(10.0, 10.0, 20.0, 20.0);
            let clear = Color::TRANSPARENT;
            for begins in [true, false] {
                let mark = crate::render::motion_mark(begins);
                scene.fill(Fill::NonZero, mark, clear, None, &place, smooth);
            }
            let cover = Rect::new(0.0, 0.0, 40.0, 40.0);
            let bigger = Some(Affine::scale(size / 4.0));
            scene.fill(Fill::NonZero, Affine::IDENTITY, image.as_ref(), bigger, &cover, smooth);
            is_seen(&scene.commands, 100, 100)
        };
        assert!(!is_seen_behind(255, 40.0));
        assert!(is_seen_behind(254, 40.0));
        assert!(is_seen_behind(255, 15.0));
    }
}
