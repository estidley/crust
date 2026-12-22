//! Scrolling on the window's side.
//!
//! A page paints more than what is visible, see [`Picture`]. The window moves that picture as soon
//! as somebody scrolls, and the page follows when its scripts leave it the time to.

use anyrender::{PaintScene, Scene};
use blitz_dom::node::ScrollbarColor;
use blitz_dom::util::Color;
use kurbo::{Affine, BezPath, Point, Rect, RoundedRect};
use peniko::Fill;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How wide the scrollbar is, in pixels of the window.
pub const BAR: f64 = 15.0;
/// How far the ends of the scrollbar and the arrow keys scroll.
const LINE: f64 = 40.0;
/// How much of what is visible a page up or down scrolls.
const PAGE: f64 = 0.875;
/// How fast the picture catches up with the wheel: after this time a third of the way is left.
const EASE: Duration = Duration::from_millis(45);
/// When a pressed end of the scrollbar begins to repeat, and how often it does.
const FIRST_REPEAT: Duration = Duration::from_millis(300);
const REPEAT: Duration = Duration::from_millis(60);

/// What a page looked like when it was painted last.
#[derive(Default)]
pub struct Picture {
    /// From the back to the front, and whether each stays where it is when the page scrolls.
    pub parts: Vec<(Arc<Scene>, bool)>,
    /// Where the wheel scrolls something else than the page, in pixels of the screen, and whether
    /// that place stays.
    pub wheels: Vec<(Rect, bool)>,
    pub place: Place,
    /// How many scroll steps of the window the page had heard of.
    pub heard: u64,
    pub bar: Option<Look>,
}

/// Where a page is scrolled to, in its own pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub at: f64,
    /// The first and last places people can scroll to.
    pub from: f64,
    pub to: f64,
    /// How much is visible at once.
    pub visible: f64,
    /// Pixels of the screen for each of the page's.
    pub scale: f64,
}

impl Place {
    fn clamp(&self, at: f64) -> f64 {
        at.max(self.from).min(self.to.max(self.from))
    }
}

/// The colors of a scrollbar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    track: Color,
    thumb: Color,
    /// While the pointer is on it.
    lit: Color,
}

impl Look {
    /// What the page wants, or what fits its background.
    pub fn new(wanted: &ScrollbarColor, back: Option<Color>) -> Self {
        if let ScrollbarColor::Colors { thumb, track } = wanted {
            let color = |color: &style::color::AbsoluteColor| {
                let [red, green, blue, alpha] = *color
                    .to_color_space(style::color::ColorSpace::Srgb)
                    .raw_components();
                Color::new([red, green, blue, alpha])
            };
            let thumb = color(thumb);
            return Self {
                track: color(track),
                thumb,
                lit: thumb,
            };
        }
        let is_dark = back.is_some_and(|back| {
            let [red, green, blue, alpha] = back.components;
            alpha > 0.5 && 0.299 * red + 0.587 * green + 0.114 * blue < 0.4
        });
        let gray = |light: u8| Color::from_rgb8(light, light, light);
        if is_dark {
            Self {
                track: gray(0x2C),
                thumb: gray(0x9F),
                lit: gray(0xD1),
            }
        } else {
            Self {
                track: gray(0xFC),
                thumb: gray(0x8B),
                lit: gray(0x63),
            }
        }
    }
}

/// A step that the page may not know of yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    By(f64),
    To(f64),
}

/// Where the window shows a page, which can be ahead of the page.
#[derive(Default)]
pub struct Glide {
    /// Steps with their numbers.
    steps: Vec<(u64, Step)>,
    count: u64,
    /// How far the picture is behind where it is going, and since when.
    behind: f64,
    since: Option<Instant>,
}

impl Glide {
    fn goal(&self, place: &Place) -> f64 {
        let steps = self.steps.iter();
        steps.fold(place.at, |at, (_, step)| match step {
            Step::By(by) => place.clamp(at + by),
            Step::To(to) => place.clamp(*to),
        })
    }

    /// Adds a step and says its number.
    pub fn go(&mut self, step: Step, place: &Place, now: Instant) -> u64 {
        let before = self.shown(place, now);
        self.count += 1;
        self.steps.push((self.count, step));
        if let Step::By(_) = step {
            self.behind = before - self.goal(place);
            self.since = Some(now);
        } else {
            self.behind = 0.0;
        }
        self.count
    }

    /// The page has done these steps itself, or something else instead.
    pub fn heard(&mut self, count: u64) {
        self.steps.retain(|(number, _)| *number > count);
    }

    pub fn shown(&mut self, place: &Place, now: Instant) -> f64 {
        if let Some(since) = self.since.replace(now) {
            let passed = now.saturating_duration_since(since);
            self.behind *= (-passed.as_secs_f64() / EASE.as_secs_f64()).exp();
        }
        if self.behind.abs() * place.scale < 0.5 {
            self.behind = 0.0;
            self.since = None;
        }
        self.goal(place) + self.behind
    }

    pub fn is_moving(&self) -> bool {
        self.behind != 0.0
    }
}

/// The scrollbar next to a page. Everything is in pixels of the screen.
#[derive(Clone, Copy)]
pub struct Bar {
    left: f64,
    width: f64,
    height: f64,
    thumb: f64,
    length: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    /// How far below the top of the thumb.
    Thumb(f64),
    /// The step that the rest of the scrollbar makes.
    Rest(f64),
}

impl Bar {
    /// `width` and `height` are the page's, with the scrollbar.
    pub fn new(width: f64, height: f64, scale: f64, place: &Place, shown: f64) -> Self {
        let bar = (BAR * scale).round();
        let track = (height - 2.0 * bar).max(0.0);
        let room = place.to - place.from;
        let part = place.visible / (place.visible + room).max(1.0);
        let length = (track * part).max(bar * 1.2).min(track);
        let done = if room > 0.0 {
            ((shown - place.from) / room).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self {
            left: width - bar,
            width: bar,
            height,
            thumb: bar + (track - length) * done,
            length,
        }
    }

    pub fn contains(&self, at: Point) -> bool {
        at.x >= self.left && at.x < self.left + self.width && at.y >= 0.0 && at.y < self.height
    }

    /// What is at this height.
    pub fn spot(&self, y: f64, place: &Place) -> Spot {
        let below = y - self.thumb;
        let step = if y < self.width {
            -LINE
        } else if y >= self.height - self.width {
            LINE
        } else if below < 0.0 {
            -PAGE * place.visible
        } else if below >= self.length {
            PAGE * place.visible
        } else {
            return Spot::Thumb(below);
        };
        Spot::Rest(step)
    }

    /// Where the page has to be for the thumb to be at this height.
    pub fn place_for(&self, top: f64, place: &Place) -> f64 {
        let way = self.height - 2.0 * self.width - self.length;
        let done = if way > 0.0 {
            ((top - self.width) / way).clamp(0.0, 1.0)
        } else {
            0.0
        };
        place.from + (place.to - place.from) * done
    }

    /// `pointer` is where the pointer is, if it's on the scrollbar.
    pub fn draw(&self, look: &Look, pointer: Option<f64>, is_held: bool) -> Scene {
        let mut scene = Scene::new();
        let mut fill = |color: Color, shape: &dyn Fn(&mut Scene, Color)| shape(&mut scene, color);
        let smooth = anyrender::AntiAliasing::Enabled;
        let track = Rect::new(self.left, 0.0, self.left + self.width, self.height);
        fill(look.track, &|scene, color| {
            scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &track, smooth);
        });
        if self.length <= 0.0 {
            return scene;
        }
        let side = self.width * 0.2;
        let thumb = Rect::new(
            self.left + side,
            self.thumb,
            self.left + self.width - side,
            self.thumb + self.length,
        );
        let on_thumb = pointer.is_some_and(|y| y >= thumb.y0 && y < thumb.y1);
        let color = if on_thumb || is_held {
            look.lit
        } else {
            look.thumb
        };
        let thumb = RoundedRect::from_rect(thumb, thumb.width() / 2.0);
        fill(color, &|scene, color| {
            scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &thumb, smooth);
        });
        for (middle, up, lit) in [
            (
                self.width / 2.0,
                1.0,
                pointer.is_some_and(|y| y < self.width),
            ),
            (
                self.height - self.width / 2.0,
                -1.0,
                pointer.is_some_and(|y| y >= self.height - self.width),
            ),
        ] {
            let (half, tall) = (self.width * 0.27, self.width * 0.15 * up);
            let center = self.left + self.width / 2.0;
            let mut arrow = BezPath::new();
            arrow.move_to((center, middle - tall));
            arrow.line_to((center + half, middle + tall));
            arrow.line_to((center - half, middle + tall));
            arrow.close_path();
            fill(if lit { look.lit } else { look.thumb }, &|scene, color| {
                scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &arrow, smooth);
            });
        }
        scene
    }
}

/// What the pointer does on the scrollbar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hold {
    /// It pulls the thumb, this far below its top.
    Thumb(f64),
    /// It presses something else, which steps again at this time.
    Rest { step: f64, next: Instant },
}

impl Hold {
    pub fn new(spot: Spot, now: Instant) -> Self {
        match spot {
            Spot::Thumb(below) => Self::Thumb(below),
            Spot::Rest(step) => Self::Rest {
                step,
                next: now + FIRST_REPEAT,
            },
        }
    }

    /// The step to make now, if it's time for one.
    pub fn repeat(&mut self, now: Instant) -> Option<f64> {
        match self {
            Self::Rest { step, next } if *next <= now => {
                *next = now + REPEAT;
                Some(*step)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Place = Place {
        at: 100.0,
        from: 0.0,
        to: 1000.0,
        visible: 500.0,
        scale: 1.0,
    };

    #[test]
    fn the_picture_moves_before_the_page_does() {
        let mut glide = Glide::default();
        let now = Instant::now();
        assert_eq!(glide.go(Step::By(100.0), &LONG, now), 1);
        assert_eq!(glide.go(Step::By(100.0), &LONG, now), 2);
        assert!((glide.shown(&LONG, now) - 100.0).abs() < 1e-6);
        let soon = now + Duration::from_millis(50);
        let shown = glide.shown(&LONG, soon);
        assert!(shown > 200.0 && shown < 300.0, "{shown}");
        let later = now + Duration::from_secs(1);
        assert!((glide.shown(&LONG, later) - 300.0).abs() < 1e-6);
        assert!(!glide.is_moving());
        // The page has done one of them.
        glide.heard(1);
        let halfway = Place { at: 200.0, ..LONG };
        assert!((glide.shown(&halfway, later) - 300.0).abs() < 1e-6);
        glide.heard(2);
        let done = Place { at: 300.0, ..LONG };
        assert!((glide.shown(&done, later) - 300.0).abs() < 1e-6);
    }

    #[test]
    fn the_picture_stops_at_the_ends_and_goes_back_when_the_page_refuses() {
        let mut glide = Glide::default();
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        glide.go(Step::By(5000.0), &LONG, now);
        assert!((glide.shown(&LONG, later) - 1000.0).abs() < 1e-6);
        glide.heard(1);
        assert!((glide.shown(&LONG, later) - 100.0).abs() < 1e-6);
        let locked = Place {
            from: 100.0,
            to: 100.0,
            ..LONG
        };
        glide.go(Step::By(50.0), &locked, later);
        assert!((glide.shown(&locked, later) - 100.0).abs() < 1e-6);
    }

    #[test]
    fn the_thumb_can_be_pulled_to_both_ends() {
        let bar = Bar::new(800.0, 600.0, 1.0, &LONG, 0.0);
        assert!(bar.contains(Point::new(790.0, 300.0)) && !bar.contains(Point::new(780.0, 300.0)));
        assert_eq!(bar.spot(5.0, &LONG), Spot::Rest(-LINE));
        assert_eq!(bar.spot(595.0, &LONG), Spot::Rest(LINE));
        assert_eq!(bar.spot(20.0, &LONG), Spot::Thumb(5.0));
        assert_eq!(bar.spot(500.0, &LONG), Spot::Rest(437.5));
        assert!(bar.place_for(0.0, &LONG).abs() < 1e-6);
        assert!((bar.place_for(600.0, &LONG) - 1000.0).abs() < 1e-6);
        let there = bar.place_for(200.0, &LONG);
        let moved = Bar::new(800.0, 600.0, 1.0, &LONG, there);
        assert_eq!(moved.spot(200.5, &LONG), Spot::Thumb(200.5 - moved.thumb));
        assert!((moved.thumb - 200.0).abs() < 1e-6);
    }

    #[test]
    fn a_pressed_end_repeats() {
        let now = Instant::now();
        let mut hold = Hold::new(Spot::Rest(40.0), now);
        assert_eq!(hold.repeat(now), None);
        assert_eq!(hold.repeat(now + FIRST_REPEAT), Some(40.0));
        assert_eq!(hold.repeat(now + FIRST_REPEAT), None);
        assert_eq!(Hold::new(Spot::Thumb(3.0), now).repeat(now + REST), None);
    }

    const REST: Duration = Duration::from_secs(9);
}
