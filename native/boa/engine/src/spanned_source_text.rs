use std::borrow::Cow;
use std::rc::Rc;

use boa_ast::{LinearPosition, LinearSpan};
use boa_gc::{Finalize, Trace};
use boa_string::{JsStr, JsString};

enum Inner {
    Latin1(Box<[u8]>),
    Utf16(Box<[u16]>),
}

impl Inner {
    fn new(source_text: boa_ast::SourceText) -> Self {
        let slice = source_text.get_code_points_from_pos(LinearPosition::new(0));
        if slice.iter().all(|&cu| cu <= u16::from(u8::MAX)) {
            let bytes: Box<[u8]> = slice.iter().map(|&cu| cu as u8).collect();
            Self::Latin1(bytes)
        } else {
            Self::Utf16(slice.into())
        }
    }

    fn slice_to_js_string(&self, span: LinearSpan) -> JsString {
        let range = span.start().pos()..span.end().pos();
        match self {
            Self::Latin1(bytes) => JsString::from(JsStr::latin1(&bytes[range])),
            Self::Utf16(units) => JsString::from(JsStr::utf16(&units[range])),
        }
    }

    fn slice_to_code_points(&self, span: LinearSpan) -> Cow<'_, [u16]> {
        let range = span.start().pos()..span.end().pos();
        match self {
            Self::Latin1(bytes) => {
                Cow::Owned(bytes[range].iter().map(|&b| u16::from(b)).collect())
            }
            Self::Utf16(units) => Cow::Borrowed(&units[range]),
        }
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
            source_text: Some(Rc::new(Inner::new(source_text))),
        }
    }

    fn new_empty() -> Self {
        Self { source_text: None }
    }

    #[inline]
    fn inner(&self) -> Option<&Inner> {
        self.source_text.as_deref()
    }

    fn is_empty(&self) -> bool {
        self.source_text.is_none()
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

    /// Creates new SpannedSourceText with the same SourceText but without its span.
    pub(crate) fn clone_only_source(&self) -> Self {
        Self {
            source_text: self.source_text.clone(),
            span: None,
        }
    }

    /// Returns the SourceText.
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

    /// Gets the spanned source text as a JsString.
    #[must_use]
    pub fn to_js_string(&self) -> Option<JsString> {
        if let (Some(source_text), Some(span)) = (self.source_text.inner(), self.span) {
            Some(source_text.slice_to_js_string(span))
        } else {
            None
        }
    }

    /// Gets inner code points.
    #[must_use]
    pub fn to_code_points(&self) -> Option<Cow<'_, [u16]>> {
        if let (Some(source_text), Some(span)) = (self.source_text.inner(), self.span) {
            Some(source_text.slice_to_code_points(span))
        } else {
            None
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(text: &str) -> boa_ast::SourceText {
        let mut src = boa_ast::SourceText::with_capacity(text.len());
        for ch in text.chars() {
            src.collect_code_point(ch as u32);
        }
        src
    }

    #[test]
    fn latin1_source_text_slices_to_js_string_and_code_points() {
        let text = "function caf\u{00E9}(x) { return x + 1; }";
        let st = SourceText::new(collect(text));
        assert!(matches!(st.inner(), Some(Inner::Latin1(_))));
        let span = LinearSpan::new(
            LinearPosition::new(0),
            LinearPosition::new(text.encode_utf16().count()),
        );
        let spanned = SpannedSourceText::new(st, Some(span));
        assert_eq!(
            spanned.to_js_string().unwrap().to_std_string_escaped(),
            text
        );
        assert_eq!(
            spanned.to_code_points().unwrap().as_ref(),
            &text.encode_utf16().collect::<Vec<u16>>()[..]
        );
    }

    #[test]
    fn utf16_source_text_handles_bmp_and_surrogate_pairs() {
        let text = "function f() { return '\u{1F980}\u{03C0}'; }";
        let st = SourceText::new(collect(text));
        assert!(matches!(st.inner(), Some(Inner::Utf16(_))));
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let span = LinearSpan::new(LinearPosition::new(0), LinearPosition::new(utf16.len()));
        let spanned = SpannedSourceText::new(st, Some(span));
        assert_eq!(
            spanned.to_js_string().unwrap().to_std_string_escaped(),
            text
        );
        assert_eq!(spanned.to_code_points().unwrap().as_ref(), &utf16[..]);
    }
}
