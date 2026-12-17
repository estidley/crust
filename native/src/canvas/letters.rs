//! Turns text into shapes, for canvases.

use super::sheet::Stencil;
use kurbo::{Affine, BezPath, Point, Rect, Shape};
use parley::{
    FontContext, FontFamily, FontStyle, FontWeight, FontWidth, LayoutContext, PositionedLayoutItem,
    StyleProperty,
};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long shapes of words are kept. Fonts that arrive late show up after this time.
const KEEP: Duration = Duration::from_secs(2);
const MOST_KEPT: usize = 1000;

#[derive(Clone, PartialEq)]
pub struct Font {
    /// How CSS writes it.
    pub name: String,
    pub families: String,
    pub size: f32,
    pub style: String,
    pub weight: f32,
    /// In percent.
    pub width: f32,
    pub letter_spacing: f32,
    pub word_spacing: f32,
}

impl Default for Font {
    fn default() -> Self {
        Self {
            name: "10px sans-serif".to_owned(),
            families: "sans-serif".to_owned(),
            size: 10.0,
            style: "normal".to_owned(),
            weight: 400.0,
            width: 100.0,
            letter_spacing: 0.0,
            word_spacing: 0.0,
        }
    }
}

/// One line of text as a shape. It starts at 0, 0, on the line that letters stand on.
pub struct Line {
    pub shape: BezPath,
    /// What the shape covers.
    pub ink: Rect,
    pub width: f64,
    pub ascent: f64,
    pub descent: f64,
    /// How the height of the letters is divided above and below the line.
    pub above: f64,
    pub below: f64,
    /// How it covers pixels, for the places where it was drawn before.
    pub stencils: RefCell<Vec<Rc<Stencil>>>,
}

#[derive(Default)]
struct Memory {
    context: LayoutContext<()>,
    lines: HashMap<String, Rc<Line>>,
    /// What `lines` is for.
    font: Rc<Font>,
    since: Option<Instant>,
}

thread_local! {
    static MEMORY: RefCell<Memory> = RefCell::default();
}

/// Lays out one line of text.
pub fn line(fonts: &mut FontContext, font: &Rc<Font>, text: &str) -> Rc<Line> {
    MEMORY.with_borrow_mut(|memory| {
        let old = memory.since.is_none_or(|since| since.elapsed() > KEEP);
        if old || memory.font != *font || memory.lines.len() > MOST_KEPT {
            memory.lines.clear();
            memory.font = Rc::clone(font);
            memory.since = Some(Instant::now());
        }
        if let Some(line) = memory.lines.get(text) {
            return Rc::clone(line);
        }
        // Words stand alone: spaces don't move closer to some letters. This makes lines as
        // wide as in other browsers. Some languages change the order of words, so that's not
        // for them.
        let line =
            if text.len() > 1 && text.contains(' ') && text.chars().all(|one| one < '\u{590}') {
                let words = text.split_inclusive(' ').flat_map(|word| {
                    let (word, space) = word
                        .strip_suffix(' ')
                        .map_or((word, ""), |word| (word, " "));
                    [word, space].into_iter().filter(|part| !part.is_empty())
                });
                let words: Vec<_> = words.map(|word| memory.known(fonts, word)).collect();
                joined(&words)
            } else {
                return memory.known(fonts, text);
            };
        let line = Rc::new(line);
        memory.lines.insert(text.to_owned(), Rc::clone(&line));
        line
    })
}

impl Memory {
    fn known(&mut self, fonts: &mut FontContext, text: &str) -> Rc<Line> {
        if let Some(line) = self.lines.get(text) {
            return Rc::clone(line);
        }
        let line = Rc::new(lay_out(&mut self.context, fonts, &self.font, text));
        self.lines.insert(text.to_owned(), Rc::clone(&line));
        line
    }
}

/// Puts words next to each other.
fn joined(words: &[Rc<Line>]) -> Line {
    let mut line = Line {
        shape: BezPath::new(),
        ink: Rect::ZERO,
        width: 0.0,
        ascent: words[0].ascent,
        descent: words[0].descent,
        above: words[0].above,
        below: words[0].below,
        stencils: RefCell::default(),
    };
    for word in words {
        line.shape
            .extend(Affine::translate((line.width, 0.0)) * word.shape.clone());
        line.width += word.width;
    }
    if !line.shape.is_empty() {
        line.ink = line.shape.bounding_box();
    }
    line
}

fn lay_out(
    context: &mut LayoutContext<()>,
    fonts: &mut FontContext,
    font: &Font,
    text: &str,
) -> Line {
    // Without letters there would be no font to measure.
    let words = if text.is_empty() { " " } else { text };
    let mut builder = context.ranged_builder(fonts, words, 1.0, false);
    let style = FontStyle::parse_css(&font.style).unwrap_or_default();
    for property in [
        StyleProperty::FontFamily(FontFamily::Source(font.families.as_str().into())),
        StyleProperty::FontSize(font.size),
        StyleProperty::FontStyle(style),
        StyleProperty::FontWeight(FontWeight::new(font.weight)),
        StyleProperty::FontWidth(FontWidth::from_percentage(font.width)),
        StyleProperty::LetterSpacing(font.letter_spacing),
        StyleProperty::WordSpacing(font.word_spacing),
    ] {
        builder.push_default(property);
    }
    let mut layout = builder.build(words);
    layout.break_all_lines(None);

    let mut line = Line {
        shape: BezPath::new(),
        ink: Rect::ZERO,
        width: 0.0,
        ascent: 0.0,
        descent: 0.0,
        above: f64::from(font.size) * 0.8,
        below: f64::from(font.size) * 0.2,
        stencils: RefCell::default(),
    };
    let runs = layout.lines().flat_map(|line| line.items());
    let runs = runs.filter_map(|item| match item {
        PositionedLayoutItem::GlyphRun(run) => Some(run),
        PositionedLayoutItem::InlineBox(_) => None,
    });
    for (at, run) in runs.enumerate() {
        let shaped = run.run();
        let data = shaped.font();
        line.width = line.width.max(f64::from(run.offset() + run.advance()));
        let Ok(face) = FontRef::from_index(data.data.as_ref(), data.index) else {
            continue;
        };
        if at == 0 {
            let metrics = shaped.font_metrics();
            // Windows rounds these, and so do other browsers there.
            line.ascent = f64::from(metrics.ascent.round());
            line.descent = f64::from(metrics.descent.round());
            if let Ok(table) = face.os2() {
                let up = f64::from(table.s_typo_ascender());
                let down = -f64::from(table.s_typo_descender());
                if up + down > 0.0 {
                    line.above = f64::from(font.size) * up / (up + down);
                    line.below = f64::from(font.size) - line.above;
                }
            }
        }
        let coords = shaped.normalized_coords().iter();
        let coords: Vec<_> = coords
            .map(|&one| NormalizedCoord::from_bits(one.to_bits()))
            .collect();
        let outlines = face.outline_glyphs();
        let size = Size::new(shaped.font_size());
        let synthesis = shaped.synthesis();
        let lean = synthesis.skew().map_or(Affine::IDENTITY, |angle| {
            Affine::skew(-f64::from(angle).to_radians().tan(), 0.0)
        });
        // Fonts without a bold version get thicker by drawing them twice.
        let bolder = synthesis
            .embolden()
            .then(|| f64::from(shaped.font_size()) / 24.0);
        for glyph in run.positioned_glyphs() {
            let Some(outline) = outlines.get(GlyphId::new(glyph.id)) else {
                continue;
            };
            let mut pen = Pen::default();
            let settings = DrawSettings::unhinted(size, LocationRef::new(&coords));
            if outline.draw(settings, &mut pen).is_err() {
                continue;
            }
            let baseline = f64::from(run.baseline());
            let (x, y) = (f64::from(glyph.x), f64::from(glyph.y) - baseline);
            let place = Affine::translate((x, y)) * lean;
            line.shape.extend(place * pen.0.clone());
            if let Some(by) = bolder {
                line.shape
                    .extend(Affine::translate((by, 0.0)) * place * pen.0);
            }
        }
    }
    if text.is_empty() {
        line.width = 0.0;
    }
    if !line.shape.is_empty() {
        line.ink = line.shape.bounding_box();
    }
    line
}

/// Collects an outline. Fonts count upwards, canvases downwards.
#[derive(Default)]
struct Pen(BezPath);

fn point(x: f32, y: f32) -> Point {
    Point::new(x.into(), (-y).into())
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(point(x, y));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(point(x, y));
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to(point(cx, cy), point(x, y));
    }

    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.curve_to(point(ax, ay), point(bx, by), point(x, y));
    }

    fn close(&mut self) {
        self.0.close_path();
    }
}
