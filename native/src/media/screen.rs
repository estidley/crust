//! Shows a video on the page, with buttons if the page wants them.

use super::Player;
use crate::canvas::letters::{Font, line};
use crate::canvas::sheet::Pixels;
use anyrender::{AntiAliasing, PaintScene, RenderContext, Scene};
use blitz_dom::node::{ComputedStyles, Widget};
use blitz_dom::{CopyStyleGetters, IntrinsicSizes};
use blitz_traits::events::{UiEvent, UiEventData};
use kurbo::{Affine, BezPath, Circle, Point, Rect, RoundedRect, Shape, Vec2};
use parley::FontContext;
use peniko::{
    Blob, Color, Fill, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageQuality,
    ImageSampler,
};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};
use style::values::computed::ObjectFit;

const BAR: f64 = 40.0;
const EDGE: f64 = 12.0;
const BUTTON: f64 = 16.0;
/// Toast, as everywhere in Crust.
const CRUST: Color = Color::from_rgb8(0xe8, 0xa3, 0x4c);
const WHITE: Color = Color::from_rgb8(0xff, 0xf4, 0xe6);
const SHADE: Color = Color::from_rgba8(0x2b, 0x1a, 0x10, 0xcc);
const FAINT: Color = Color::from_rgba8(0xff, 0xf4, 0xe6, 0x55);

pub struct Screen {
    player: Weak<Player>,
    fonts: Arc<Mutex<FontContext>>,
    has_bar: bool,
    /// How large it is in the window, in the page's pixels.
    size: (f64, f64),
}

impl Screen {
    pub fn new(player: Weak<Player>, fonts: Arc<Mutex<FontContext>>) -> Self {
        Self {
            player,
            fonts,
            has_bar: false,
            size: (0.0, 0.0),
        }
    }

    /// Where the line is that shows how far it is.
    fn track(&self) -> Rect {
        let (width, height) = self.size;
        let (left, right) = (EDGE * 2.0 + BUTTON, width - EDGE * 2.0 - 80.0);
        let middle = height - BAR / 2.0;
        Rect::new(left, middle - 2.0, right.max(left), middle + 2.0)
    }

    fn draw_bar(&self, player: &Player, scene: &mut Scene, scale: Affine) {
        let (width, height) = self.size;
        let mut paint = |matrix: Affine, color: Color, shape: &BezPath| {
            let smooth = AntiAliasing::Enabled;
            scene.fill(Fill::NonZero, matrix, color, None, shape, smooth);
        };
        let bar = Rect::new(0.0, height - BAR, width, height);
        paint(scale, SHADE, &bar.to_path(0.1));

        let (left, middle) = (EDGE, height - BAR / 2.0);
        let half = BUTTON / 2.0;
        let mut button = BezPath::new();
        if player.is_paused() {
            button.move_to((left, middle - half));
            button.line_to((left + BUTTON, middle));
            button.line_to((left, middle + half));
            button.close_path();
        } else {
            for x in [left, left + BUTTON * 0.6] {
                let stripe = Rect::new(x, middle - half, x + BUTTON * 0.35, middle + half);
                button.extend(stripe.path_elements(0.1));
            }
        }
        paint(scale, WHITE, &button.to_path(0.1));

        let (time, duration) = player.times();
        let known = duration.is_finite() && duration > 0.0;
        let done = if known {
            (time / duration).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let track = self.track();
        let until = track.x0 + track.width() * done;
        let part = Rect::new(track.x0, track.y0, until, track.y1);
        for (shape, color) in [(track, FAINT), (part, CRUST)] {
            let shape = RoundedRect::from_rect(shape, 2.0);
            paint(scale, color, &shape.to_path(0.1));
        }
        let knob = Circle::new(Point::new(until, middle), 6.0);
        paint(scale, CRUST, &knob.to_path(0.1));

        let text = if known {
            format!("{} / {}", clock(time), clock(duration))
        } else {
            clock(time)
        };
        // The page may be laying out text right now. Then the time shows up a moment later.
        if let Ok(mut fonts) = self.fonts.try_lock() {
            let font = Rc::new(Font {
                size: 12.0,
                ..Font::default()
            });
            let text = line(&mut fonts, &font, &text);
            let place = Vec2::new(width - EDGE - text.width, middle + 4.0);
            let place = scale * Affine::translate(place);
            paint(place, WHITE, &text.shape.to_path(0.1));
        }
    }
}

fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn image_of(pixels: &Arc<Pixels>) -> ImageData {
    ImageData {
        data: Blob::new(Arc::clone(pixels) as _),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::AlphaPremultiplied,
        width: pixels.0.width(),
        height: pixels.0.height(),
    }
}

/// Where a picture goes in a place of another shape.
fn fit(picture: (f64, f64), room: (f64, f64), how: ObjectFit) -> Rect {
    let (across, down) = (room.0 / picture.0, room.1 / picture.1);
    let scale = match how {
        ObjectFit::Cover => across.max(down),
        ObjectFit::None => 1.0,
        // Nobody stretches videos on purpose, and that's also what they start with here.
        _ => across.min(down),
    };
    let (width, height) = (picture.0 * scale, picture.1 * scale);
    let (x, y) = ((room.0 - width) / 2.0, (room.1 - height) / 2.0);
    Rect::new(x, y, x + width, y + height)
}

impl Widget for Screen {
    fn attribute_changed(&mut self, name: &str, _: Option<&str>, value: Option<&str>) {
        if name == "controls" {
            self.has_bar = value.is_some();
            if let Some(player) = self.player.upgrade() {
                player.shared.redraw();
            }
        }
    }

    fn keeps_events(&self) -> bool {
        false
    }

    fn intrinsic_sizes(&self) -> IntrinsicSizes {
        let player = self.player.upgrade();
        let size = player.and_then(|player| {
            let state = player.shared.lock();
            let poster = state.poster.as_ref();
            let poster = poster.map(|poster| (poster.0.width(), poster.0.height()));
            state.size.or(poster)
        });
        size.map_or_else(IntrinsicSizes::default, |(width, height)| IntrinsicSizes {
            width: Some(width as f32),
            height: Some(height as f32),
            ratio: Some(width as f32 / height as f32),
        })
    }

    fn handle_event(&mut self, event: &UiEvent) {
        let UiEventData::PointerDown(event) = &event.data else {
            return;
        };
        let Some(player) = self.player.upgrade().filter(|_| self.has_bar) else {
            return;
        };
        let at = Point::new(event.coords.client_x.into(), event.coords.client_y.into());
        let track = self.track();
        let in_bar = at.y > self.size.1 - BAR;
        if in_bar && at.x >= track.x0 - 6.0 && at.x <= track.x1 + 6.0 {
            let (_, duration) = player.times();
            if duration.is_finite() && track.width() > 0.0 {
                let part = ((at.x - track.x0) / track.width()).clamp(0.0, 1.0);
                player.jump(part * duration);
            }
        } else {
            player.toggle();
        }
        player.shared.redraw();
    }

    fn paint(
        &mut self,
        _: &mut dyn RenderContext,
        styles: &ComputedStyles,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Scene {
        let mut scene = Scene::new();
        let Some(player) = self.player.upgrade() else {
            return scene;
        };
        let room = (f64::from(width), f64::from(height));
        let how = styles.clone_object_fit();
        let image = {
            let mut state = player.shared.lock();
            if let Some((across, down)) = state.size {
                let place = fit((across.into(), down.into()), room, how);
                let pixels = |side: f64| side.round().max(1.0) as u32;
                let size = (pixels(place.width()), pixels(place.height()));
                if state.shown.replace(size) != Some(size) {
                    state.until = Some(std::time::Instant::now() + super::LINGER);
                    player.shared.news.notify_all();
                }
            }
            if player.shared.fresh.swap(false, Ordering::Relaxed) || state.displayed.is_none() {
                let pixels = state.frame.as_ref().or(state.poster.as_ref());
                state.displayed = pixels.map(image_of);
            }
            state.displayed.clone()
        };
        if let Some(image) = image {
            let size = (f64::from(image.width), f64::from(image.height));
            let place = fit(size, room, how);
            let matrix = Affine::translate(place.origin().to_vec2())
                * Affine::scale_non_uniform(place.width() / size.0, place.height() / size.1);
            let brush = ImageBrush {
                image,
                sampler: ImageSampler::new().with_quality(ImageQuality::Medium),
            };
            let seen = place.intersect(Rect::new(0.0, 0.0, room.0, room.1));
            let (fill, all) = (Fill::NonZero, Affine::IDENTITY);
            let smooth = AntiAliasing::Enabled;
            scene.fill(fill, all, brush.as_ref(), Some(matrix), &seen, smooth);
        }
        self.size = (room.0 / scale, room.1 / scale);
        if self.has_bar {
            self.draw_bar(&player, &mut scene, Affine::scale(scale));
        }
        scene
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_player_releases_the_displayed_frame_after_canvas_use() {
        use std::time::{Duration, Instant};
        let pixels = Arc::new(Pixels(tiny_skia::Pixmap::new(16, 16).unwrap()));
        let weak = Arc::downgrade(&pixels);
        let mut state = super::super::State {
            displayed: Some(image_of(&pixels)),
            frame: Some(pixels),
            ..Default::default()
        };
        assert!(!state.rest_frame());
        state.compact = true;
        state.canvas_until = Some(Instant::now() + Duration::from_secs(10));
        assert!(!state.rest_frame());
        assert_eq!(weak.strong_count(), 2);
        state.canvas_until = Some(Instant::now());
        assert!(state.rest_frame());
        assert!(state.refresh_frame);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn times_read_like_a_clock() {
        assert_eq!(clock(5.9), "0:05");
        assert_eq!(clock(61.0), "1:01");
        assert_eq!(clock(3_725.0), "1:02:05");
        assert_eq!(clock(f64::NAN), "0:00");
    }

    #[test]
    fn videos_keep_their_shape() {
        let room = (200.0, 200.0);
        let inside = fit((100.0, 50.0), room, ObjectFit::Contain);
        assert_eq!(inside, Rect::new(0.0, 50.0, 200.0, 150.0));
        let over = fit((100.0, 50.0), room, ObjectFit::Cover);
        assert_eq!(over, Rect::new(-100.0, 0.0, 300.0, 200.0));
    }
}
