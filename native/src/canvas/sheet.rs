//! The pixels of a canvas, and the rules for drawing on them.

use super::letters::{Font, Line};
use blitz_traits::shell::ShellProvider;
use kurbo::{Affine, Arc as Bow, BezPath, PathEl, Point, Rect, Shape, Vec2};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, IntRect, LineCap, LineJoin,
    LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, PremultipliedColorU8,
    RadialGradient, Shader, SpreadMode, Stroke, StrokeDash, SweepGradient, Transform,
};

/// The most pixels one canvas may have. They take 256 MB.
const MOST_PIXELS: u64 = 1 << 26;
/// How far from the truth a curve may be, in pixels.
const CLOSE_ENOUGH: f64 = 0.1;

/// Pixels that the window can show without copying them.
#[derive(Clone)]
pub struct Pixels(pub Pixmap);

impl AsRef<[u8]> for Pixels {
    fn as_ref(&self) -> &[u8] {
        self.0.data()
    }
}

/// A picture that can be drawn.
pub struct Picture {
    pub pixels: Arc<Pixels>,
    /// Whether the page may read it. Pictures of other sites can be shown, but not read.
    pub clean: bool,
}

/// What shapes are filled with.
#[derive(Clone)]
pub enum Ink {
    Color(Color),
    Gradient(Rc<RefCell<Gradient>>),
    Tiles(Rc<Tiles>),
}

pub struct Gradient {
    pub kind: GradientKind,
    stops: Vec<(f32, Color)>,
}

#[derive(Clone, Copy)]
pub enum GradientKind {
    Line(Point, Point),
    Circles(Point, f64, Point, f64),
    /// Around a point, from an angle on.
    Cone(Point, f64),
}

impl Gradient {
    pub fn new(kind: GradientKind) -> Self {
        let stops = Vec::new();
        Self { kind, stops }
    }

    pub fn stop(&mut self, offset: f32, color: Color) {
        let at = self.stops.partition_point(|(place, _)| *place <= offset);
        self.stops.insert(at, (offset, color));
    }
}

/// A picture that repeats.
pub struct Tiles {
    pub pixels: Arc<Pixels>,
    pub clean: bool,
    pub across: bool,
    pub down: bool,
    pub matrix: Cell<Affine>,
}

#[derive(Clone)]
pub struct Shadow {
    pub color: Color,
    pub blur: f64,
    pub by: Vec2,
}

impl Shadow {
    fn shows(&self) -> bool {
        self.color.alpha() > 0.0 && (self.blur > 0.0 || self.by != Vec2::ZERO)
    }
}

/// Everything `save` keeps and `restore` brings back.
#[derive(Clone)]
pub struct State {
    pub matrix: Affine,
    pub fill: Ink,
    pub stroke: Ink,
    pub alpha: f32,
    pub blend: BlendMode,
    pub width: f64,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter: f64,
    pub dash: Rc<[f64]>,
    pub dash_offset: f64,
    pub shadow: Shadow,
    clip: Option<Rc<Mask>>,
    pub smooth: bool,
    pub quality: &'static str,
    pub font: Rc<Font>,
    pub align: &'static str,
    pub baseline: &'static str,
    pub direction: &'static str,
}

impl Default for State {
    fn default() -> Self {
        Self {
            matrix: Affine::IDENTITY,
            fill: Ink::Color(Color::BLACK),
            stroke: Ink::Color(Color::BLACK),
            alpha: 1.0,
            blend: BlendMode::SourceOver,
            width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter: 10.0,
            dash: Rc::new([]),
            dash_offset: 0.0,
            shadow: Shadow {
                color: Color::TRANSPARENT,
                blur: 0.0,
                by: Vec2::ZERO,
            },
            clip: None,
            smooth: true,
            quality: "low",
            font: Rc::default(),
            align: "start",
            baseline: "alphabetic",
            direction: "inherit",
        }
    }
}

/// A path, as the canvas functions build it.
#[derive(Clone, Default)]
pub struct Trail(pub BezPath);

impl Trail {
    pub fn go(&mut self, to: Point) {
        self.0.move_to(to);
    }

    /// Lines and curves need a point to start from.
    fn start(&mut self, at: Point) {
        if self.0.elements().is_empty() {
            self.0.move_to(at);
        }
    }

    pub fn line(&mut self, to: Point) {
        self.start(to);
        self.0.line_to(to);
    }

    pub fn bend(&mut self, by: Point, to: Point) {
        self.start(by);
        self.0.quad_to(by, to);
    }

    pub fn curve(&mut self, by: Point, and: Point, to: Point) {
        self.start(by);
        self.0.curve_to(by, and, to);
    }

    pub fn close(&mut self) {
        if !self.0.elements().is_empty() {
            self.0.close_path();
        }
    }

    pub fn rect(&mut self, matrix: Affine, rect: [f64; 4]) {
        let [x, y, width, height] = rect;
        let corners = [
            (x, y),
            (x + width, y),
            (x + width, y + height),
            (x, y + height),
        ];
        let corners = corners.map(|corner| matrix * Point::from(corner));
        self.0.move_to(corners[0]);
        corners[1..]
            .iter()
            .for_each(|&corner| self.0.line_to(corner));
        self.0.close_path();
        self.0.move_to(corners[0]);
    }

    /// Part of an ellipse, with a line to where it starts.
    pub fn bow(
        &mut self,
        matrix: Affine,
        center: Point,
        radii: Vec2,
        turned: f64,
        angles: [f64; 2],
        back: bool,
    ) {
        const ROUND: f64 = std::f64::consts::TAU;
        // Standard 4-segment cubic Bezier circle constant: 4/3 * tan(pi/8).
        const KAPPA: f64 = 0.552_284_749_830_793_6;
        let [from, to] = angles;
        let sweep = match (to - from, back) {
            (sweep, false) if sweep >= ROUND => ROUND,
            (sweep, true) if sweep <= -ROUND => -ROUND,
            (sweep, false) => sweep.rem_euclid(ROUND),
            (sweep, true) => -(-sweep).rem_euclid(ROUND),
        };
        // Fast exact 4-cubic approximation for full upright circles/ellipses (e.g. ctx.arc(x, y, r, 0, 2*PI)).
        if turned == 0.0 && sweep.abs() >= ROUND - 1e-6 && from == 0.0 {
            let (cx, cy, rx, ry) = (center.x, center.y, radii.x, radii.y);
            let (kx, ky) = (rx * KAPPA, ry * KAPPA);
            let sign = if sweep >= 0.0 { 1.0 } else { -1.0 };
            let p0 = matrix * Point::new(cx + rx, cy);
            let p1 = matrix * Point::new(cx, cy + sign * ry);
            let p2 = matrix * Point::new(cx - rx, cy);
            let p3 = matrix * Point::new(cx, cy - sign * ry);
            self.line(p0);
            self.0.curve_to(
                matrix * Point::new(cx + rx, cy + sign * ky),
                matrix * Point::new(cx + kx, cy + sign * ry),
                p1,
            );
            self.0.curve_to(
                matrix * Point::new(cx - kx, cy + sign * ry),
                matrix * Point::new(cx - rx, cy + sign * ky),
                p2,
            );
            self.0.curve_to(
                matrix * Point::new(cx - rx, cy - sign * ky),
                matrix * Point::new(cx - kx, cy - sign * ry),
                p3,
            );
            self.0.curve_to(
                matrix * Point::new(cx + kx, cy - sign * ry),
                matrix * Point::new(cx + rx, cy - sign * ky),
                p0,
            );
            return;
        }
        let bow = Bow::new(center, radii, from, sweep, turned);
        let spin = Affine::translate(center.to_vec2()) * Affine::rotate(turned);
        let on = |angle: f64| spin * Point::new(radii.x * angle.cos(), radii.y * angle.sin());
        self.line(matrix * on(from));
        let size = matrix.determinant().abs().sqrt().max(1e-6);
        bow.to_cubic_beziers(CLOSE_ENOUGH / size, |by, and, to| {
            self.0.curve_to(matrix * by, matrix * and, matrix * to);
        });
    }

    /// Rounds off the corner at `corner`, on the way to `to`.
    pub fn round(&mut self, matrix: Affine, corner: Point, to: Point, radius: f64) {
        self.start(matrix * corner);
        let start = self.0.current_position().unwrap_or_default();
        if matrix.determinant() == 0.0 {
            return;
        }
        let start = matrix.inverse() * start;
        let (one, two) = (start - corner, to - corner);
        let turn = one.cross(two);
        if radius == 0.0 || turn.abs() < 1e-9 || one == Vec2::ZERO || two == Vec2::ZERO {
            return self.line(matrix * corner);
        }
        let (one, two) = (one.normalize(), two.normalize());
        let half = one.dot(two).clamp(-1.0, 1.0).acos() / 2.0;
        let touch = radius / half.tan();
        let center = corner + (one + two).normalize() * (radius / half.sin());
        let angle = |at: Point| (at - center).atan2();
        let angles = [angle(corner + one * touch), angle(corner + two * touch)];
        self.bow(
            matrix,
            center,
            Vec2::new(radius, radius),
            0.0,
            angles,
            turn > 0.0,
        );
    }
}

pub struct Sheet {
    pub width: u32,
    pub height: u32,
    /// Nothing, while there's nothing on it.
    pixels: Option<Arc<Pixels>>,
    pub state: State,
    saved: Vec<State>,
    pub trail: Trail,
    /// Whether the page may still read it.
    pub clean: bool,
    /// Whether it changed since the window last showed it.
    pub fresh: bool,
    pub shell: Option<Arc<dyn ShellProvider>>,
    /// It has no transparent parts.
    pub opaque: bool,
    /// Gives the next picture and its size, if something else draws on it. It learns
    /// whether the window shows the picture, or a script only reads it.
    pub feed: Option<Feed>,
}

pub type Feed = Box<dyn Fn(bool) -> Option<(Vec<u8>, u32, u32)>>;

impl Sheet {
    pub fn new(width: u32, height: u32, opaque: bool) -> Self {
        Self {
            width,
            height,
            pixels: None,
            state: State::default(),
            saved: Vec::new(),
            trail: Trail::default(),
            clean: true,
            fresh: true,
            shell: None,
            opaque,
            feed: None,
        }
    }

    /// Starts over, as setting the size does.
    pub fn reset(&mut self, width: u32, height: u32) {
        let shell = self.shell.take();
        *self = Self::new(width, height, self.opaque);
        self.shell = shell;
        self.fresh = false;
        self.touch();
    }

    /// Asks the window to show what changed.
    pub fn touch(&mut self) {
        if !std::mem::replace(&mut self.fresh, true)
            && let Some(shell) = &self.shell
        {
            shell.request_redraw();
        }
    }

    pub fn save(&mut self) {
        // A page that never restores would otherwise take all the memory there is.
        if self.saved.len() < 100_000 {
            self.saved.push(self.state.clone());
        }
    }

    /// Returns whether there was anything to bring back.
    pub fn restore(&mut self) -> bool {
        let Some(state) = self.saved.pop() else {
            return false;
        };
        self.state = state;
        true
    }

    fn blank(&self) -> Option<Arc<Pixels>> {
        let size = u64::from(self.width) * u64::from(self.height);
        let mut pixels = (size <= MOST_PIXELS)
            .then(|| Pixmap::new(self.width, self.height))
            .flatten()?;
        if self.opaque {
            pixels.fill(Color::BLACK);
        }
        Some(Arc::new(Pixels(pixels)))
    }

    /// What is on it now. Empty and enormous canvases have no pixels.
    pub fn shown(&mut self) -> Option<&Arc<Pixels>> {
        self.picture(false)
    }

    /// What the window should show now.
    pub fn for_window(&mut self) -> Option<&Arc<Pixels>> {
        self.picture(true)
    }

    fn picture(&mut self, shows: bool) -> Option<&Arc<Pixels>> {
        if let Some((data, width, height)) = self.feed.as_ref().and_then(|feed| feed(shows)) {
            let size = tiny_skia::IntSize::from_wh(width, height);
            let picture = size.and_then(|size| Pixmap::from_vec(data, size));
            (self.width, self.height) = (width, height);
            self.pixels = picture.map(|picture| Arc::new(Pixels(picture)));
        }
        if self.pixels.is_none() {
            self.pixels = self.blank();
        }
        self.pixels.as_ref()
    }

    /// Splits it into what's drawn on and how.
    fn open(&mut self) -> Option<(&mut Pixmap, &State)> {
        self.touch();
        self.shown()?;
        let pixels = Arc::make_mut(self.pixels.as_mut()?);
        Some((&mut pixels.0, &self.state))
    }

    /// Draws a shape. `shade` gives the paint for a place, and `only` is where it may go.
    fn cover(&mut self, path: &Path, rule: FillRule, shade: Shade, only: Option<&Mask>) {
        let opaque = self.opaque;
        let Some((pixels, state)) = self.open() else {
            return;
        };
        let both = match (state.clip.as_deref(), only) {
            (Some(clip), Some(only)) => Some(shared(clip, only)),
            _ => None,
        };
        let clip = both.as_ref().or(state.clip.as_deref()).or(only);
        if state.shadow.shows() && state.blend != BlendMode::Source {
            cast(pixels, path, rule, shade, state, clip);
        }
        let Some(shader) = shade(Transform::identity()) else {
            return;
        };
        let mut paint = Paint {
            shader,
            blend_mode: state.blend,
            ..Paint::default()
        };
        let place = Transform::identity();
        if reaches_everywhere(state.blend) {
            let Some(mut layer) = Pixmap::new(pixels.width(), pixels.height()) else {
                return;
            };
            paint.blend_mode = BlendMode::SourceOver;
            layer.fill_path(path, &paint, rule, place, None);
            let paint = PixmapPaint {
                blend_mode: state.blend,
                ..PixmapPaint::default()
            };
            pixels.draw_pixmap(0, 0, layer.as_ref(), &paint, place, clip);
        } else {
            pixels.fill_path(path, &paint, rule, place, clip);
        }
        if opaque && state.blend != BlendMode::SourceOver {
            fill_behind(pixels);
        }
    }

    fn cover_with_ink(&mut self, path: &Path, rule: FillRule, ink: &Ink) {
        let (matrix, alpha, smooth) = (self.state.matrix, self.state.alpha, self.state.smooth);
        match ink {
            Ink::Color(color) => {
                let mut color = *color;
                color.apply_opacity(alpha);
                self.cover(path, rule, &|_| Some(Shader::SolidColor(color)), None);
            }
            Ink::Gradient(gradient) => {
                let gradient = gradient.borrow();
                let shade = |place: Transform| {
                    let mut shader = gradient_shader(&gradient, place.pre_concat(skia(matrix)))?;
                    shader.apply_opacity(alpha);
                    Some(shader)
                };
                self.cover(path, rule, &shade, None);
            }
            Ink::Tiles(tiles) => {
                self.clean &= tiles.clean;
                let matrix = matrix * tiles.matrix.get();
                let pixels = &tiles.pixels.0;
                let quality = if smooth {
                    FilterQuality::Bilinear
                } else {
                    FilterQuality::Nearest
                };
                let shade = |place: Transform| {
                    let place = place.pre_concat(skia(matrix));
                    let spread = SpreadMode::Repeat;
                    Some(tiny_skia::Pattern::new(
                        pixels.as_ref(),
                        spread,
                        quality,
                        alpha,
                        place,
                    ))
                };
                let only = (!tiles.across || !tiles.down).then(|| {
                    const FAR: f64 = 1e5;
                    let side = |repeats: bool, size: u32| {
                        if repeats {
                            (-FAR, FAR)
                        } else {
                            (0.0, f64::from(size))
                        }
                    };
                    let (left, right) = side(tiles.across, pixels.width());
                    let (top, bottom) = side(tiles.down, pixels.height());
                    let mut trail = Trail::default();
                    trail.rect(matrix, [left, top, right - left, bottom - top]);
                    let mut mask = Mask::new(self.width.max(1), self.height.max(1))?;
                    let path = path_of(&trail.0)?;
                    mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
                    Some(mask)
                });
                match only {
                    Some(None) => {}
                    only => self.cover(path, rule, &shade, only.flatten().as_ref()),
                }
            }
        }
    }

    pub fn fill(&mut self, trail: &BezPath, rule: FillRule) {
        if let Some(path) = path_of(trail) {
            let ink = self.state.fill.clone();
            self.cover_with_ink(&path, rule, &ink);
        }
    }

    /// Fills the context's own current path without cloning `BezPath` or `Color` ink.
    pub fn fill_current(&mut self, rule: FillRule) {
        let Some(path) = path_of(&self.trail.0) else {
            return;
        };
        if let Ink::Color(mut color) = self.state.fill {
            color.apply_opacity(self.state.alpha);
            self.cover(&path, rule, &|_| Some(Shader::SolidColor(color)), None);
        } else {
            let ink = self.state.fill.clone();
            self.cover_with_ink(&path, rule, &ink);
        }
    }

    /// Draws the outline of a path that is already in place.
    pub fn stroke(&mut self, trail: &BezPath) {
        if let Some(path) = self.outline(trail) {
            let ink = self.state.stroke.clone();
            self.cover_with_ink(&path, FillRule::Winding, &ink);
        }
    }

    /// Strokes the context's own current path without cloning `BezPath`.
    pub fn stroke_current(&mut self) {
        if let Some(path) = self.outline(&self.trail.0) {
            if let Ink::Color(mut color) = self.state.stroke {
                color.apply_opacity(self.state.alpha);
                self.cover(
                    &path,
                    FillRule::Winding,
                    &|_| Some(Shader::SolidColor(color)),
                    None,
                );
            } else {
                let ink = self.state.stroke.clone();
                self.cover_with_ink(&path, FillRule::Winding, &ink);
            }
        }
    }

    /// Fast axis-aligned `strokeRect`, falling back to full path stroking when needed.
    pub fn stroke_rect(&mut self, rect: [f64; 4]) {
        let state = &self.state;
        let solid = !self.opaque || state.blend == BlendMode::SourceOver;
        let plain = !state.shadow.shows()
            && !reaches_everywhere(state.blend)
            && solid
            && state.dash.is_empty()
            && state.matrix == Affine::IDENTITY
            && state.width > 0.0;
        let [x, y, w, h] = rect;
        if plain
            && w != 0.0
            && h != 0.0
            && let Ink::Color(mut color) = state.stroke
        {
            let x0 = x.min(x + w);
            let y0 = y.min(y + h);
            let x1 = x.max(x + w);
            let y1 = y.max(y + h);
            let half = state.width * 0.5;
            let outer_l = (x0 - half) as f32;
            let outer_r = (x1 + half) as f32;
            let outer_t = (y0 - half) as f32;
            let outer_b = (y1 + half) as f32;
            let inner_l = (x0 + half) as f32;
            let inner_r = (x1 - half) as f32;
            let inner_t = (y0 + half) as f32;
            let inner_b = (y1 - half) as f32;
            color.apply_opacity(state.alpha);
            let paint = Paint {
                shader: Shader::SolidColor(color),
                blend_mode: state.blend,
                ..Paint::default()
            };
            if let Some((pixels, state)) = self.open() {
                let clip = state.clip.as_deref();
                if inner_l >= inner_r || inner_t >= inner_b {
                    if let Some(full) =
                        tiny_skia::Rect::from_ltrb(outer_l, outer_t, outer_r, outer_b)
                    {
                        pixels.fill_rect(full, &paint, Transform::identity(), clip);
                    }
                } else {
                    for edge in [
                        tiny_skia::Rect::from_ltrb(outer_l, outer_t, outer_r, inner_t),
                        tiny_skia::Rect::from_ltrb(outer_l, inner_b, outer_r, outer_b),
                        tiny_skia::Rect::from_ltrb(outer_l, inner_t, inner_l, inner_b),
                        tiny_skia::Rect::from_ltrb(inner_r, inner_t, outer_r, inner_b),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        pixels.fill_rect(edge, &paint, Transform::identity(), clip);
                    }
                }
            }
            return;
        }
        let mut trail = Trail::default();
        trail.rect(self.state.matrix, rect);
        // The next path's first point would draw a dot.
        trail.0.pop();
        self.stroke(&trail.0);
    }

    /// What a line along a path covers.
    fn outline(&self, trail: &BezPath) -> Option<Path> {
        let state = &self.state;
        // Lines are as thick as the canvas is scaled now, not when the path was made.
        let matrix = state.matrix;
        if matrix.determinant().abs() < 1e-12 {
            return None;
        }
        let straight = matrix == Affine::IDENTITY;
        let path = if straight {
            path_of(trail)?
        } else {
            path_of(&(matrix.inverse() * trail.clone()))?
        };
        let place = skia(matrix);
        let scale = tiny_skia::PathStroker::compute_resolution_scale(&place);
        let stroke = Stroke {
            width: state.width as f32,
            miter_limit: state.miter as f32,
            line_cap: state.cap,
            line_join: state.join,
            dash: None,
        };
        let path = if state.dash.is_empty() {
            path
        } else {
            let lengths = state.dash.iter().map(|&length| length as f32).collect();
            match StrokeDash::new(lengths, state.dash_offset as f32) {
                Some(dash) => path.dash(&dash, scale)?,
                None => path,
            }
        };
        let path = path.stroke(&stroke, scale)?;
        if straight {
            Some(path)
        } else {
            path.transform(place)
        }
    }

    /// Keeps everything that follows inside a path.
    pub fn clip(&mut self, trail: &BezPath, rule: FillRule) {
        let Some(mut mask) = Mask::new(self.width.max(1), self.height.max(1)) else {
            return;
        };
        // An empty path leaves no room for anything.
        if let Some(path) = path_of(trail) {
            mask.fill_path(&path, rule, true, Transform::identity());
        }
        if let Some(clip) = &self.state.clip {
            mask = shared(clip, &mask);
        }
        self.state.clip = Some(Rc::new(mask));
    }

    pub fn is_inside(&self, trail: &BezPath, rule: FillRule, at: Point) -> bool {
        let around = trail.winding(at);
        match rule {
            FillRule::Winding => around != 0,
            FillRule::EvenOdd => around % 2 != 0,
        }
    }

    pub fn is_on_line(&self, trail: &BezPath, at: Point) -> bool {
        self.outline(trail).is_some_and(|path| {
            let mut line = BezPath::new();
            let point = |point: tiny_skia::Point| Point::new(point.x.into(), point.y.into());
            for segment in path.segments() {
                use tiny_skia::PathSegment::{Close, CubicTo, LineTo, MoveTo, QuadTo};
                match segment {
                    MoveTo(to) => line.move_to(point(to)),
                    LineTo(to) => line.line_to(point(to)),
                    QuadTo(by, to) => line.quad_to(point(by), point(to)),
                    CubicTo(by, and, to) => line.curve_to(point(by), point(and), point(to)),
                    Close => line.close_path(),
                }
            }
            line.winding(at) != 0
        })
    }

    pub fn fill_rect(&mut self, rect: [f64; 4]) {
        let state = &self.state;
        let solid = !self.opaque || state.blend == BlendMode::SourceOver;
        let plain = !state.shadow.shows() && !reaches_everywhere(state.blend) && solid;
        if let (true, Ink::Color(color), Some(place)) = (plain, &state.fill, self.placed(rect)) {
            let mut color = *color;
            color.apply_opacity(state.alpha);
            let paint = Paint {
                shader: Shader::SolidColor(color),
                blend_mode: state.blend,
                ..Paint::default()
            };
            if let Some((pixels, state)) = self.open() {
                let clip = state.clip.as_deref();
                pixels.fill_rect(place, &paint, Transform::identity(), clip);
            }
            return;
        }
        let mut trail = Trail::default();
        trail.rect(self.state.matrix, rect);
        self.fill(&trail.0, FillRule::Winding);
    }

    /// Where a rectangle ends up, if it's still an upright one that shows.
    fn placed(&self, rect: [f64; 4]) -> Option<tiny_skia::Rect> {
        let [a, b, c, d, _, _] = self.state.matrix.as_coeffs();
        if b != 0.0 || c != 0.0 || a == 0.0 || d == 0.0 {
            return None;
        }
        let [x, y, width, height] = rect;
        let rect = Rect::new(x, y, x + width, y + height).abs();
        let rect = self.state.matrix.transform_rect_bbox(rect);
        // Far outside, the numbers would be too large for the painter.
        let room = Rect::new(
            -1.0,
            -1.0,
            f64::from(self.width) + 1.0,
            f64::from(self.height) + 1.0,
        );
        let rect = rect.intersect(room);
        let [left, top] = [rect.x0, rect.y0].map(|side| side as f32);
        let [right, bottom] = [rect.x1, rect.y1].map(|side| side as f32);
        tiny_skia::Rect::from_ltrb(left, top, right, bottom)
            .filter(|rect| rect.width() > 0.0 && rect.height() > 0.0)
    }

    pub fn clear(&mut self, rect: [f64; 4]) {
        let [x, y, width, height] = rect;
        let all = Rect::new(0.0, 0.0, self.width.into(), self.height.into());
        let place = self.placed(rect);
        let covers = |rect: Rect| rect.union(all) == rect;
        if self.state.clip.is_none()
            && place.is_some()
            && covers(
                self.state
                    .matrix
                    .transform_rect_bbox(Rect::new(x, y, x + width, y + height).abs()),
            )
        {
            self.touch();
            // New pixels come for free. The window may still hold the old ones.
            match self.pixels.as_mut().and_then(Arc::get_mut) {
                Some(pixels) if !self.opaque => pixels.0.fill(Color::TRANSPARENT),
                _ => self.pixels = None,
            }
            return;
        }
        let mut trail = Trail::default();
        trail.rect(self.state.matrix, rect);
        let Some(path) = path_of(&trail.0) else {
            return;
        };
        let opaque = self.opaque;
        if let Some((pixels, state)) = self.open() {
            let paint = Paint {
                blend_mode: BlendMode::Clear,
                ..Paint::default()
            };
            let (rule, clip) = (FillRule::Winding, state.clip.as_deref());
            match place {
                Some(place) => pixels.fill_rect(place, &paint, Transform::identity(), clip),
                None => pixels.fill_path(&path, &paint, rule, Transform::identity(), clip),
            }
            if opaque {
                fill_behind(pixels);
            }
        }
    }

    /// Draws a part of a picture. Both places are x, y, width and height.
    pub fn stamp(&mut self, picture: &Pixels, from: [f64; 4], to: [f64; 4]) {
        let whole = |[x, y, width, height]: [f64; 4]| Rect::new(x, y, x + width, y + height).abs();
        let (from, to) = (whole(from), whole(to));
        let size = Rect::new(
            0.0,
            0.0,
            picture.0.width().into(),
            picture.0.height().into(),
        );
        if from.width() == 0.0 || from.height() == 0.0 {
            return;
        }
        // What's outside the picture isn't drawn, and the rest stays where it is.
        let grow = Affine::translate(to.origin().to_vec2())
            * Affine::scale_non_uniform(to.width() / from.width(), to.height() / from.height())
            * Affine::translate(-from.origin().to_vec2());
        let from = from.intersect(size);
        if from.width() <= 0.0 || from.height() <= 0.0 {
            return;
        }
        let mut matrix = self.state.matrix * grow;
        let mut trail = Trail::default();
        trail.rect(matrix, [from.x0, from.y0, from.width(), from.height()]);
        let Some(path) = path_of(&trail.0) else {
            return;
        };
        let [a, b, c, d, e, f] = matrix.as_coeffs();
        let exact = [a, b, c, d] == [1.0, 0.0, 0.0, 1.0] && e.fract() == 0.0 && f.fract() == 0.0;
        let smooth = self.state.smooth && !exact;
        if !smooth && b == 0.0 && c == 0.0 && a > 0.0 && d > 0.0 && self.is_plain() {
            return self.copy_over(picture, from, matrix);
        }
        let mut source = None;
        if smooth {
            // Neighbours in the same picture must not show at the edges.
            let (left, top) = (from.x0.floor(), from.y0.floor());
            let (right, bottom) = (from.x1.ceil(), from.y1.ceil());
            if from != size {
                let part = [left, top, right - left, bottom - top].map(|side| side as u32);
                let [x, y, width, height] = part;
                let part = IntRect::from_xywh(x as i32, y as i32, width, height);
                source = part.and_then(|part| picture.0.clone_rect(part));
                matrix *= Affine::translate((left, top));
            }
            // Much smaller pictures look rough unless every pixel counts.
            let mut scale = [a.hypot(b), c.hypot(d)];
            while scale[0] <= 0.5 || scale[1] <= 0.5 {
                let now = source.as_ref().unwrap_or(&picture.0);
                let halves = scale.map(|scale| scale <= 0.5);
                let Some(smaller) = halved(now, halves) else {
                    break;
                };
                let [x, y] = [
                    f64::from(now.width()) / f64::from(smaller.width()),
                    f64::from(now.height()) / f64::from(smaller.height()),
                ];
                if x == 1.0 && y == 1.0 {
                    break;
                }
                matrix *= Affine::scale_non_uniform(x, y);
                scale = [scale[0] * x, scale[1] * y];
                source = Some(smaller);
            }
        }
        let quality = if smooth {
            FilterQuality::Bilinear
        } else {
            FilterQuality::Nearest
        };
        let source = source.as_ref().unwrap_or(&picture.0).as_ref();
        let alpha = self.state.alpha;
        let shade = |place: Transform| {
            let place = place.pre_concat(skia(matrix));
            Some(tiny_skia::Pattern::new(
                source,
                SpreadMode::Pad,
                quality,
                alpha,
                place,
            ))
        };
        self.cover(&path, FillRule::Winding, &shade, None);
    }

    /// Whether what's drawn simply covers what was there.
    fn is_plain(&self) -> bool {
        let state = &self.state;
        state.blend == BlendMode::SourceOver && state.clip.is_none() && !state.shadow.shows()
    }

    /// Draws a part of a picture that isn't turned or smoothed. Games do this all the time.
    fn copy_over(&mut self, picture: &Pixels, from: Rect, matrix: Affine) {
        let [a, _, _, d, e, f] = matrix.as_coeffs();
        let alpha = (self.state.alpha * 255.0).round() as u8;
        let Some((pixels, _)) = self.open() else {
            return;
        };
        let place = matrix.transform_rect_bbox(from);
        // Pixels belong to whatever is at their middle.
        let range = |from: f64, to: f64, size: u32| {
            let side = |at: f64| (at - 0.5).ceil().clamp(0.0, size.into()) as usize;
            side(from)..side(to)
        };
        let (across, down) = (
            range(place.x0, place.x1, pixels.width()),
            range(place.y0, place.y1, pixels.height()),
        );
        let source = |at: usize, scale: f64, by: f64, from: f64, to: f64| {
            let at = ((at as f64 + 0.5 - by) / scale).floor();
            at.clamp(from.floor(), to.ceil() - 1.0) as usize
        };
        let (width, picture_width) = (pixels.width() as usize, picture.0.width() as usize);
        let columns: Vec<_> = across
            .clone()
            .map(|x| source(x, a, e, from.x0, from.x1))
            .collect();
        let Some(&first) = columns.first() else {
            return;
        };
        let (all, _) = picture.0.data().as_chunks::<4>();
        let (target, _) = pixels.data_mut().as_chunks_mut::<4>();
        for y in down {
            let row = &all[source(y, d, f, from.y0, from.y1) * picture_width..][..picture_width];
            let target = &mut target[y * width..][across.clone()];
            if a == 1.0 && alpha == 255 {
                target
                    .iter_mut()
                    .zip(&row[first..])
                    .for_each(|(to, &from)| over(to, from));
            } else {
                let columns = columns.iter().map(|&x| faded(row[x], alpha));
                target
                    .iter_mut()
                    .zip(columns)
                    .for_each(|(to, from)| over(to, from));
            }
        }
    }

    /// Fills text. What was drawn before in the same way is quick to draw again.
    pub fn fill_line(&mut self, line: &Line, place: Affine) {
        let matrix = self.state.matrix * place;
        let [a, b, c, d, e, f] = matrix.as_coeffs();
        let room = line.ink.width() * line.ink.height() < 1e6;
        if let (true, true, Ink::Color(color)) = (self.is_plain(), room, &self.state.fill)
            && [a, b, c, d] == [1.0, 0.0, 0.0, 1.0]
            && e.abs().max(f.abs()) < 1e6
        {
            let mut color = *color;
            color.apply_opacity(self.state.alpha);
            let color = color.premultiply().to_color_u8();
            let color = [color.red(), color.green(), color.blue(), color.alpha()];
            // Letters land on quarters of pixels, as in other browsers.
            let quarters = [e, f].map(|at| (at * 4.0).round() as i64);
            let parts = quarters.map(|at| at.rem_euclid(4) as u8);
            let mut stencils = line.stencils.borrow_mut();
            let known = stencils.iter().find(|stencil| stencil.parts == parts);
            let stencil = match known {
                Some(stencil) => Rc::clone(stencil),
                None => {
                    let stencil = Rc::new(Stencil::new(line, parts));
                    stencils.push(Rc::clone(&stencil));
                    stencil
                }
            };
            let [x, y] = quarters.map(|at| at.div_euclid(4));
            if let (Some((pixels, _)), Some(mask)) = (self.open(), &stencil.mask) {
                through(pixels, mask, [x + stencil.at[0], y + stencil.at[1]], color);
            }
            return;
        }
        self.fill(&(matrix * line.shape.clone()), FillRule::Winding);
    }

    /// The pixels of a part, as red, green, blue and alpha.
    pub fn read(&mut self, x: i64, y: i64, width: u32, height: u32) -> Vec<u8> {
        let mut all = vec![0; width as usize * height as usize * 4];
        let (own_width, own_height) = (i64::from(self.width), i64::from(self.height));
        let Some(pixels) = self.shown() else {
            return all;
        };
        let pixels = pixels.0.pixels();
        for row in 0..i64::from(height) {
            let from = y + row;
            if !(0..own_height).contains(&from) {
                continue;
            }
            let first = (-x).clamp(0, width.into());
            let last = (own_width - x).clamp(first, width.into());
            let start = (row * i64::from(width) + first) as usize * 4;
            let source = (from * own_width + x + first) as usize;
            let source = &pixels[source..source + (last - first) as usize];
            let (target, _) = all[start..].as_chunks_mut::<4>();
            for (target, pixel) in target.iter_mut().zip(source) {
                let color = pixel.demultiply();
                *target = [color.red(), color.green(), color.blue(), color.alpha()];
            }
        }
        all
    }

    /// Puts pixels in place, without mixing. `part` is what to use of them.
    pub fn write(&mut self, data: &[u8], width: u32, at: [i64; 2], part: [i64; 4]) {
        let (own_width, own_height) = (i64::from(self.width), i64::from(self.height));
        let opaque = self.opaque;
        let Some((pixels, _)) = self.open() else {
            return;
        };
        let [left, top, right, bottom] = part;
        let left = left.max(0).max(-at[0]);
        let right = right.min(width.into()).min(own_width - at[0]);
        let height = (data.len() / 4) as i64 / i64::from(width.max(1));
        let rows = top.max(0).max(-at[1])..bottom.min(height).min(own_height - at[1]);
        if left >= right {
            return;
        }
        let pixels = pixels.pixels_mut();
        for row in rows {
            let from = ((row * i64::from(width) + left) * 4) as usize;
            let to = ((row + at[1]) * own_width + at[0] + left) as usize;
            let (source, _) = data[from..].as_chunks::<4>();
            let target = &mut pixels[to..to + (right - left) as usize];
            for (target, &[red, green, blue, alpha]) in target.iter_mut().zip(source) {
                let alpha = if opaque { 255 } else { alpha };
                *target = tiny_skia::ColorU8::from_rgba(red, green, blue, alpha).premultiply();
            }
        }
    }
}

/// A line of text as it covers pixels.
pub struct Stencil {
    /// How many quarters of a pixel it is moved right and down.
    parts: [u8; 2],
    /// Where the mask begins.
    at: [i64; 2],
    /// Nothing, if there's nothing to see.
    mask: Option<Mask>,
}

impl Stencil {
    fn new(line: &Line, parts: [u8; 2]) -> Self {
        let by = Vec2::new(f64::from(parts[0]) / 4.0, f64::from(parts[1]) / 4.0);
        let room = (line.ink + by).expand().inflate(1.0, 1.0);
        let mask = Mask::new(room.width() as u32, room.height() as u32).and_then(|mut mask| {
            let path =
                path_of(&(Affine::translate(by - room.origin().to_vec2()) * line.shape.clone()))?;
            mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
            Some(mask)
        });
        let at = [room.x0 as i64, room.y0 as i64];
        Self { parts, at, mask }
    }
}

/// Paints through a mask.
fn through(pixels: &mut Pixmap, mask: &Mask, [x, y]: [i64; 2], color: [u8; 4]) {
    let (width, height) = (i64::from(pixels.width()), i64::from(pixels.height()));
    let (across, down) = (i64::from(mask.width()), i64::from(mask.height()));
    let (left, right) = (x.max(0), (x + across).min(width));
    if left >= right {
        return;
    }
    let (target, _) = pixels.data_mut().as_chunks_mut::<4>();
    for row in y.max(0)..(y + down).min(height) {
        let covers = &mask.data()[((row - y) * across + left - x) as usize..];
        let target = &mut target[(row * width + left) as usize..(row * width + right) as usize];
        for (to, &cover) in target.iter_mut().zip(covers) {
            if cover > 0 {
                over(to, faded(color, cover));
            }
        }
    }
}

/// A 255th of a product of two bytes.
fn scaled(one: u8, two: u8) -> u8 {
    let product = u32::from(one) * u32::from(two) + 128;
    ((product + (product >> 8)) >> 8) as u8
}

fn faded(color: [u8; 4], alpha: u8) -> [u8; 4] {
    if alpha == 255 {
        color
    } else {
        color.map(|part| scaled(part, alpha))
    }
}

/// Puts a color over another one. In both, the alpha is already part of the colors.
fn over(target: &mut [u8; 4], source: [u8; 4]) {
    match source[3] {
        0 => {}
        255 => *target = source,
        alpha => {
            for (to, from) in target.iter_mut().zip(source) {
                *to = from.saturating_add(scaled(*to, 255 - alpha));
            }
        }
    }
}

/// Gives the paint for a shape that is moved by the transform.
type Shade<'a> = &'a dyn Fn(Transform) -> Option<Shader<'a>>;

/// Some ways of mixing also change what's outside the shape.
fn reaches_everywhere(blend: BlendMode) -> bool {
    matches!(
        blend,
        BlendMode::Source
            | BlendMode::SourceIn
            | BlendMode::SourceOut
            | BlendMode::DestinationIn
            | BlendMode::DestinationAtop
    )
}

/// Keeps a canvas without transparent parts that way.
fn fill_behind(pixels: &mut Pixmap) {
    for pixel in pixels.pixels_mut() {
        let (red, green, blue) = (pixel.red(), pixel.green(), pixel.blue());
        *pixel = PremultipliedColorU8::from_rgba(red, green, blue, 255).unwrap_or(*pixel);
    }
}

/// Where both masks let things through.
fn shared(one: &Mask, two: &Mask) -> Mask {
    let mut both = one.clone();
    for (one, two) in both.data_mut().iter_mut().zip(two.data()) {
        *one = (u16::from(*one) * u16::from(*two) / 255) as u8;
    }
    both
}

fn gradient_shader(gradient: &Gradient, place: Transform) -> Option<Shader<'static>> {
    let point = |point: Point| tiny_skia::Point::from_xy(point.x as f32, point.y as f32);
    let stops = gradient.stops.iter();
    let stops: Vec<_> = stops
        .map(|&(at, color)| GradientStop::new(at, color))
        .collect();
    let spread = SpreadMode::Pad;
    if stops.is_empty() {
        return None;
    }
    match gradient.kind {
        GradientKind::Line(from, to) if from == to => None,
        GradientKind::Line(from, to) => {
            LinearGradient::new(point(from), point(to), stops, spread, place)
        }
        GradientKind::Circles(from, small, to, large) if from == to && small == large => None,
        GradientKind::Circles(from, small, to, large) => {
            let (small, large) = (small as f32, large as f32);
            RadialGradient::new(point(from), small, point(to), large, stops, spread, place)
        }
        GradientKind::Cone(center, angle) => {
            let center = point(center);
            let place = place.pre_rotate_at(angle.to_degrees() as f32, center.x, center.y);
            SweepGradient::new(center, 0.0, 360.0, stops, spread, place)
        }
    }
}

/// Draws the shadow of a shape.
fn cast(
    pixels: &mut Pixmap,
    path: &Path,
    rule: FillRule,
    shade: Shade,
    state: &State,
    clip: Option<&Mask>,
) {
    let shadow = &state.shadow;
    let soft = shadow.blur / 2.0;
    let margin = (soft * 3.0).ceil();
    let bounds = path.bounds();
    let shape = Rect::new(
        bounds.left().into(),
        bounds.top().into(),
        bounds.right().into(),
        bounds.bottom().into(),
    );
    let room = Rect::new(0.0, 0.0, pixels.width().into(), pixels.height().into());
    let place = (shape + shadow.by).inflate(margin + 1.0, margin + 1.0);
    let place = place.intersect(room.inflate(margin, margin)).expand();
    if place.width() <= 0.0 || place.height() <= 0.0 {
        return;
    }
    let Some(mut layer) = Pixmap::new(place.width() as u32, place.height() as u32) else {
        return;
    };
    let by = shadow.by - place.origin().to_vec2();
    let by = Transform::from_translate(by.x as f32, by.y as f32);
    let (Some(shader), Some(path)) = (shade(by), path.clone().transform(by)) else {
        return;
    };
    let paint = Paint {
        shader,
        ..Paint::default()
    };
    layer.fill_path(&path, &paint, rule, Transform::identity(), None);
    let mut alphas: Vec<_> = layer.pixels().iter().map(|pixel| pixel.alpha()).collect();
    if soft > 0.0 {
        alphas = soften(&alphas, layer.width() as usize, soft);
        alphas = soften(&alphas, layer.height() as usize, soft);
    }
    for (pixel, alpha) in layer.pixels_mut().iter_mut().zip(alphas) {
        let mut color = shadow.color;
        color.apply_opacity(f32::from(alpha) / 255.0);
        *pixel = color.premultiply().to_color_u8();
    }
    let paint = PixmapPaint {
        blend_mode: state.blend,
        ..PixmapPaint::default()
    };
    let (x, y) = (place.x0 as i32, place.y0 as i32);
    pixels.draw_pixmap(x, y, layer.as_ref(), &paint, Transform::identity(), clip);
}

/// Blurs rows, and turns them into columns. Doing it twice blurs both ways.
fn soften(alphas: &[u8], width: usize, soft: f64) -> Vec<u8> {
    let height = alphas.len() / width;
    // Three averages in a row come close to a real blur.
    let reach = ((soft * 3.0 * std::f64::consts::TAU.sqrt() / 4.0 + 0.5) as usize).max(1);
    let mut turned = vec![0; alphas.len()];
    let (mut row, mut next) = (vec![0_u32; width], vec![0_u32; width]);
    for (at, line) in alphas.chunks_exact(width).enumerate() {
        // Finer steps, so that three rounds don't add up to a visible error.
        row.iter_mut()
            .zip(line)
            .for_each(|(to, &from)| *to = u32::from(from) << 8);
        for round in 0..3 {
            let before = (reach - usize::from(round == 1 && reach.is_multiple_of(2))) / 2;
            let after = reach - before;
            let mut sum: u32 = row.iter().take(after).sum();
            for (x, next) in next.iter_mut().enumerate() {
                *next = sum / reach as u32;
                sum += row.get(x + after).copied().unwrap_or_default();
                sum -= x.checked_sub(before).map_or(0, |left| row[left]);
            }
            std::mem::swap(&mut row, &mut next);
        }
        for (x, value) in row.iter().enumerate() {
            turned[x * height + at] = ((value + 128) >> 8).min(255) as u8;
        }
    }
    turned
}

/// A picture with half the width, half the height, or both.
fn halved(pixels: &Pixmap, [across, down]: [bool; 2]) -> Option<Pixmap> {
    let (width, height) = (pixels.width(), pixels.height());
    let half = |size: u32, halve: bool| if halve { size.div_ceil(2) } else { size };
    let mut small = Pixmap::new(half(width, across), half(height, down))?;
    let (data, small_width) = (pixels.pixels(), small.width());
    for (at, pixel) in small.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (at as u32 % small_width, at as u32 / small_width);
        let spot = |x: u32, y: u32| data[(y.min(height - 1) * width + x.min(width - 1)) as usize];
        let left = if across { [x * 2, x * 2 + 1] } else { [x; 2] };
        let top = if down { [y * 2, y * 2 + 1] } else { [y; 2] };
        let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| spot(left[x], top[y]));
        let mix = |part: fn(&PremultipliedColorU8) -> u8| {
            (four.iter().map(|one| u16::from(part(one))).sum::<u16>() / 4) as u8
        };
        let [red, green, blue, alpha] = [
            mix(|one| one.red()),
            mix(|one| one.green()),
            mix(|one| one.blue()),
            mix(|one| one.alpha()),
        ];
        *pixel = PremultipliedColorU8::from_rgba(red, green, blue, alpha)?;
    }
    Some(small)
}

fn skia(matrix: Affine) -> Transform {
    let [a, b, c, d, e, f] = matrix.as_coeffs().map(|number| number as f32);
    Transform::from_row(a, b, c, d, e, f)
}

/// The same path for the painter. Nothing, if there's nothing to paint.
fn path_of(trail: &BezPath) -> Option<Path> {
    let mut path = PathBuilder::new();
    let two = |point: Point| (point.x as f32, point.y as f32);
    for step in trail {
        match step {
            PathEl::MoveTo(to) => {
                let (x, y) = two(to);
                path.move_to(x, y);
            }
            PathEl::LineTo(to) => {
                let (x, y) = two(to);
                path.line_to(x, y);
            }
            PathEl::QuadTo(by, to) => {
                let ((a, b), (x, y)) = (two(by), two(to));
                path.quad_to(a, b, x, y);
            }
            PathEl::CurveTo(by, and, to) => {
                let ((a, b), (c, d), (x, y)) = (two(by), two(and), two(to));
                path.cubic_to(a, b, c, d, x, y);
            }
            PathEl::ClosePath => path.close(),
        }
    }
    path.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(sheet: &mut Sheet, x: i64, y: i64) -> [u8; 4] {
        sheet.read(x, y, 1, 1).try_into().expect("one pixel")
    }

    fn red() -> Ink {
        Ink::Color(Color::from_rgba8(255, 0, 0, 255))
    }

    #[test]
    fn rectangles_land_where_the_matrix_puts_them() {
        let mut sheet = Sheet::new(20, 20, false);
        sheet.state.fill = red();
        sheet.state.matrix = Affine::translate((5.0, 5.0)) * Affine::scale(2.0);
        sheet.fill_rect([0.0, 0.0, 3.0, 3.0]);
        assert_eq!(pixel(&mut sheet, 5, 5), [255, 0, 0, 255]);
        assert_eq!(pixel(&mut sheet, 10, 10), [255, 0, 0, 255]);
        assert_eq!(pixel(&mut sheet, 11, 11), [0; 4]);
        sheet.state.matrix = Affine::IDENTITY;
        sheet.clear([0.0, 0.0, 20.0, 20.0]);
        assert_eq!(pixel(&mut sheet, 5, 5), [0; 4]);
    }

    #[test]
    fn paths_keep_all_their_lines() {
        let mut sheet = Sheet::new(10, 10, false);
        let mut trail = Trail::default();
        trail.go(Point::new(1.0, 1.0));
        for (x, y) in [(9.0, 1.0), (9.0, 9.0), (1.0, 9.0)] {
            trail.line(Point::new(x, y));
        }
        trail.close();
        sheet.fill(&trail.0, FillRule::Winding);
        assert_eq!(pixel(&mut sheet, 2, 2)[3], 255);
        assert_eq!(pixel(&mut sheet, 8, 2)[3], 255);
    }

    #[test]
    fn pictures_can_be_drawn_without_smoothing() {
        let mut small = Sheet::new(2, 2, false);
        small.state.fill = red();
        small.fill_rect([0.0, 0.0, 1.0, 1.0]);
        let picture = Arc::clone(small.shown().expect("it has pixels"));
        let mut sheet = Sheet::new(10, 10, false);
        sheet.stamp(&picture, [0.0, 0.0, 2.0, 2.0], [-1.0, -1.0, 2.0, 2.0]);
        assert_eq!(sheet.read(0, 0, 10, 10), [0; 400]);
        sheet.state.smooth = false;
        sheet.stamp(&picture, [0.0, 0.0, 2.0, 2.0], [1.0, 1.0, 8.0, 8.0]);
        assert_eq!(pixel(&mut sheet, 1, 1), [255, 0, 0, 255]);
        assert_eq!(pixel(&mut sheet, 4, 4), [255, 0, 0, 255]);
        assert_eq!(pixel(&mut sheet, 5, 4), [0; 4]);
        assert_eq!(pixel(&mut sheet, 0, 0), [0; 4]);
        sheet.stamp(&picture, [0.0, 0.0, 2.0, 2.0], [90.0, 90.0, 8.0, 8.0]);
        sheet.state.alpha = 0.5;
        sheet.stamp(&picture, [0.0, 0.0, 1.0, 1.0], [8.0, 8.0, 1.0, 1.0]);
        assert_eq!(pixel(&mut sheet, 8, 8), [255, 0, 0, 128]);
    }

    #[test]
    fn reading_outside_gives_nothing() {
        let mut sheet = Sheet::new(4, 4, false);
        sheet.state.fill = red();
        sheet.fill_rect([0.0, 0.0, 4.0, 4.0]);
        let all = sheet.read(-2, -2, 8, 8);
        assert_eq!(all.len(), 8 * 8 * 4);
        assert_eq!(all[..4], [0; 4]);
        assert_eq!(all[(2 * 8 + 2) * 4..][..4], [255, 0, 0, 255]);
        assert_eq!(all[(2 * 8 + 6) * 4..][..4], [0; 4]);
        sheet.read(i64::from(i32::MAX), i64::from(i32::MIN), 2, 2);
    }

    #[test]
    fn writing_stays_inside() {
        let mut sheet = Sheet::new(4, 4, false);
        let data = [9, 8, 7, 255].repeat(16);
        sheet.write(&data, 4, [2, 2], [0, 0, 4, 4]);
        sheet.write(&data, 4, [-9, 90], [0, 0, 4, 4]);
        assert_eq!(pixel(&mut sheet, 1, 1), [0; 4]);
        assert_eq!(pixel(&mut sheet, 3, 3), [9, 8, 7, 255]);
    }

    #[test]
    fn clips_and_saved_states_work_together() {
        let mut sheet = Sheet::new(10, 10, false);
        sheet.state.fill = red();
        sheet.save();
        let mut trail = Trail::default();
        trail.rect(Affine::IDENTITY, [0.0, 0.0, 5.0, 10.0]);
        sheet.clip(&trail.0, FillRule::Winding);
        sheet.fill_rect([0.0, 0.0, 10.0, 5.0]);
        assert!(sheet.restore() && !sheet.restore());
        assert_eq!(pixel(&mut sheet, 2, 2), [255, 0, 0, 255]);
        assert_eq!(pixel(&mut sheet, 7, 2), [0; 4]);
        sheet.fill_rect([6.0, 6.0, 2.0, 2.0]);
        assert_eq!(pixel(&mut sheet, 7, 7), [255, 0, 0, 255]);
    }

    #[test]
    fn enormous_canvases_stay_empty() {
        let mut sheet = Sheet::new(u32::MAX, u32::MAX, false);
        sheet.fill_rect([0.0, 0.0, 10.0, 10.0]);
        assert!(sheet.shown().is_none());
    }

    #[test]
    fn blurring_keeps_the_weight() {
        let mut line = vec![0; 41];
        line[20] = 255;
        let soft = soften(&line, 41, 2.0);
        let sum: u32 = soft.iter().map(|&value| u32::from(value)).sum();
        assert!((240..=270).contains(&sum), "{sum}");
        assert!(soft[20] > soft[18] && soft[18] > soft[14]);
    }
}
