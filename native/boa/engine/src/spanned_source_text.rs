use std::{borrow::Cow, cell::OnceCell, rc::Rc};

use boa_ast::{LinearPosition, LinearSpan, Position};
use boa_gc::{Finalize, Trace};

struct Inner {
    text: Text,
    /// Lines and columns at every few thousand code units, made when a function is first
    /// compiled after its script.
    checkpoints: OnceCell<Box<[Checkpoint]>>,
}
impl Inner {
    fn new(source_text: &boa_ast::SourceText) -> Self {
        Self {
            text: Text::new(source_text.get_code_points_from_pos(LinearPosition::new(0))),
            checkpoints: OnceCell::new(),
        }
    }
}

/// The text of a script, kept for `Function.prototype.toString` and for functions compiled on
/// their first call. Spans count UTF-16 units, but most scripts are mostly ASCII: those that only
/// use the first 256 characters take a byte for each, and others are kept as UTF-8.
enum Text {
    Latin1(Box<[u8]>),
    /// With the UTF-16 unit and the byte where every few thousand units a character starts.
    Utf8 {
        text: Box<str>,
        marks: Box<[(u32, u32)]>,
        units: usize,
    },
    /// Text with a lone surrogate, which UTF-8 can't hold.
    Utf16(Box<[u16]>),
}

/// UTF-16 units between the marks of a UTF-8 text.
const MARK_EVERY: usize = 4096;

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

/// A place in a script, with its line and column.
#[derive(Clone, Copy)]
struct Checkpoint {
    at: u32,
    line: u32,
    column: u32,
}

/// Code units between checkpoints.
const CHECKPOINT_EVERY: usize = 4096;

/// Counts lines and columns from `from` to `to` the way the parser counts them: `\r\n` is one
/// line break, and a surrogate pair is one column. Notes a checkpoint every few thousand units.
fn walk(text: &Text, from: Checkpoint, to: usize, mut note: impl FnMut(Checkpoint)) -> Checkpoint {
    let mut units = text.units_from(from.at as usize).peekable();
    let (mut i, mut line, mut column) = (from.at as usize, from.line, from.column);
    let mut next_note = i + CHECKPOINT_EVERY;
    while i < to {
        let Some(unit) = units.next() else { break };
        i += 1;
        match unit {
            0xD => {
                if units.next_if_eq(&0xA).is_some() {
                    i += 1;
                }
                (line, column) = (line + 1, 1);
            }
            0xA | 0x2028 | 0x2029 => (line, column) = (line + 1, 1),
            0xD800..=0xDBFF
                if units
                    .next_if(|unit| (0xDC00..=0xDFFF).contains(unit))
                    .is_some() =>
            {
                (i, column) = (i + 1, column + 1);
            }
            _ => column += 1,
        }
        if i >= next_note {
            note(Checkpoint {
                at: i as u32,
                line,
                column,
            });
            next_note = i + CHECKPOINT_EVERY;
        }
    }
    Checkpoint {
        at: i as u32,
        line,
        column,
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
        let start = Checkpoint {
            at: 0,
            line: 1,
            column: 1,
        };
        let checkpoints = inner.checkpoints.get_or_init(|| {
            let mut checkpoints = vec![start];
            walk(&inner.text, start, inner.text.len(), |checkpoint| {
                checkpoints.push(checkpoint);
            });
            checkpoints.into_boxed_slice()
        });
        let index = checkpoints.partition_point(|checkpoint| checkpoint.at as usize <= at.pos());
        let end = walk(&inner.text, checkpoints[index - 1], at.pos(), |_| {});
        Some(Position::new(end.line, end.column))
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
