use std::{borrow::Cow, cell::OnceCell, rc::Rc};

use boa_ast::{LinearPosition, LinearSpan, Position};
use boa_gc::{Finalize, Trace};

struct Inner {
    text: Text,
    /// Where the lines start, for functions that are compiled after their script.
    lines: OnceCell<Lines>,
}
impl Inner {
    fn new(source_text: &boa_ast::SourceText) -> Self {
        Self {
            text: Text::new(source_text.get_code_points_from_pos(LinearPosition::new(0))),
            lines: OnceCell::new(),
        }
    }
}

/// The text of a script, kept for `Function.prototype.toString` and for functions compiled on
/// their first call. Spans count UTF-16 units, but most scripts are mostly ASCII: those that only
/// use the first 256 characters take a byte for each, and others are kept as UTF-8.
enum Text {
    Latin1(Box<[u8]>),
    /// With the UTF-16 unit and the byte where every few hundred units a character starts.
    Utf8 {
        text: Box<str>,
        marks: Box<[(u32, u32)]>,
        units: usize,
    },
    /// Text with a lone surrogate, which UTF-8 can't hold.
    Utf16(Box<[u16]>),
}

/// UTF-16 units between the marks of a UTF-8 text.
const MARK_EVERY: usize = 512;

impl Text {
    #[allow(clippy::cast_possible_truncation)]
    fn new(units: &[u16]) -> Self {
        if units.iter().all(|&unit| unit < 0x100) {
            return Self::Latin1(units.iter().map(|&unit| unit as u8).collect());
        }
        let Ok(text) = String::from_utf16(units) else {
            return Self::Utf16(units.into());
        };
        let mut marks = Vec::with_capacity(units.len() / MARK_EVERY + 1);
        let (mut unit, mut next) = (0, 0);
        for (byte, character) in text.char_indices() {
            if unit >= next {
                marks.push((unit as u32, byte as u32));
                next = unit + MARK_EVERY;
            }
            unit += character.len_utf16();
        }
        if marks.is_empty() {
            marks.push((0, 0));
        }
        Self::Utf8 {
            text: text.into_boxed_str(),
            marks: marks.into_boxed_slice(),
            units: units.len(),
        }
    }

    /// How many UTF-16 units the text has.
    fn len(&self) -> usize {
        match self {
            Self::Latin1(text) => text.len(),
            Self::Utf8 { units, .. } => *units,
            Self::Utf16(text) => text.len(),
        }
    }

    /// The UTF-16 units from one on.
    fn units_from(&self, at: usize) -> Box<dyn Iterator<Item = u16> + '_> {
        match self {
            Self::Latin1(text) => Box::new(
                text[at.min(text.len())..]
                    .iter()
                    .map(|&unit| u16::from(unit)),
            ),
            Self::Utf8 { text, marks, .. } => {
                let mark = marks.partition_point(|mark| mark.0 as usize <= at).max(1) - 1;
                let (unit, byte) = marks[mark];
                Box::new(
                    text[byte as usize..]
                        .encode_utf16()
                        .skip(at - unit as usize),
                )
            }
            Self::Utf16(text) => Box::new(text[at.min(text.len())..].iter().copied()),
        }
    }

    fn units(&self, span: LinearSpan) -> Cow<'_, [u16]> {
        let (start, end) = (span.start().pos(), span.end().pos());
        match self {
            Self::Utf16(text) => Cow::Borrowed(&text[start..end]),
            _ => Cow::Owned(self.units_from(start).take(end - start).collect()),
        }
    }
}

/// What it takes to tell the line and column of a place in a script.
struct Lines {
    /// The UTF-16 units where the lines after the first one start.
    starts: Box<[u32]>,
    /// The units after the characters that take two of them, which are one column.
    pairs: Box<[u32]>,
}

impl Lines {
    /// Finds the lines the way the parser counts them: `\r\n` is one line break.
    #[allow(clippy::cast_possible_truncation)]
    fn new(text: &Text) -> Self {
        let (mut starts, mut pairs) = (Vec::new(), Vec::new());
        if let Text::Latin1(text) = text {
            for (i, &unit) in text.iter().enumerate() {
                if unit == b'\n' || unit == b'\r' && text.get(i + 1) != Some(&b'\n') {
                    starts.push(i as u32 + 1);
                }
            }
        } else {
            let mut units = text.units_from(0).enumerate().peekable();
            while let Some((i, unit)) = units.next() {
                let mut followed_by = |test: fn(u16) -> bool| {
                    units.peek().is_some_and(|&(_, unit)| test(unit))
                };
                match unit {
                    0xD if followed_by(|unit| unit == 0xA) => {}
                    0xA | 0xD | 0x2028 | 0x2029 => starts.push(i as u32 + 1),
                    0xD800..=0xDBFF if followed_by(|unit| (0xDC00..=0xDFFF).contains(&unit)) => {
                        units.next();
                        pairs.push(i as u32 + 2);
                    }
                    _ => {}
                }
            }
        }
        Self {
            starts: starts.into(),
            pairs: pairs.into(),
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn position(&self, at: usize) -> Position {
        let at = at as u32;
        let line = self.starts.partition_point(|&start| start <= at);
        let start = line.checked_sub(1).map_or(0, |line| self.starts[line]);
        let pairs = |to| self.pairs.partition_point(|&after| after <= to) as u32;
        Position::new(line as u32 + 1, at - start - (pairs(at) - pairs(start)) + 1)
    }
}

#[derive(Default, Trace, Finalize, Clone)]
pub(crate) struct SourceText {
    #[unsafe_ignore_trace]
    source_text: Option<Rc<Inner>>,
}

impl SourceText {
    #[must_use]
    pub(crate) fn new(source_text: boa_ast::SourceText) -> Self {
        Self {
            source_text: Some(Rc::new(Inner::new(&source_text))),
        }
    }

    /// [`Self::new`] for a script whose functions will be compiled later.
    pub(crate) fn with_lines(source_text: &boa_ast::SourceText) -> Self {
        let inner = Inner::new(source_text);
        inner.lines.get_or_init(|| Lines::new(&inner.text));
        Self {
            source_text: Some(Rc::new(inner)),
        }
    }

    fn new_empty() -> Self {
        Self { source_text: None }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.source_text.is_none()
    }

    /// The line and column of a place in the text, as the parser counted them.
    pub(crate) fn position(&self, at: LinearPosition) -> Option<Position> {
        let inner = self.source_text.as_deref()?;
        if at.pos() > inner.text.len() {
            return None;
        }
        let lines = inner.lines.get_or_init(|| Lines::new(&inner.text));
        Some(lines.position(at.pos()))
    }
}

/// Contains pointer to source code and span of the object.
#[derive(Default, Clone)]
pub struct SpannedSourceText {
    source_text: SourceText,
    span: Option<LinearSpan>,
}

impl SpannedSourceText {
    pub(crate) fn new(source_text: SourceText, span: Option<LinearSpan>) -> Self {
        Self { source_text, span }
    }

    pub(crate) fn new_source_only(source_text: SourceText) -> Self {
        Self {
            source_text,
            span: None,
        }
    }

    pub(crate) fn new_empty() -> Self {
        Self {
            source_text: SourceText::new_empty(),
            span: None,
        }
    }

    /// Creates new [`SpannedSourceText`] with the same [`SourceText`] but without its span.
    pub(crate) fn clone_only_source(&self) -> Self {
        Self {
            source_text: self.source_text.clone(),
            span: None,
        }
    }

    /// Returns the [`SourceText`].
    /// Where the text is in its script.
    pub(crate) fn span(&self) -> Option<LinearSpan> {
        self.span
    }

    #[must_use]
    pub(crate) fn source_text(&self) -> SourceText {
        self.source_text.clone()
    }

    /// Test if the span is empty.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        let span_is_empty = if let Some(x) = self.span {
            x.is_empty()
        } else {
            true
        };
        span_is_empty || self.source_text.is_empty()
    }

    /// Gets inner code points.
    #[must_use]
    pub fn to_code_points(&self) -> Option<Cow<'_, [u16]>> {
        let inner = self.source_text.source_text.as_deref()?;
        Some(inner.text.units(self.span?))
    }
}

impl std::fmt::Debug for SpannedSourceText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceTextSpanned").finish()
    }
}
impl std::fmt::Debug for SourceText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceTextInner").finish()
    }
}
