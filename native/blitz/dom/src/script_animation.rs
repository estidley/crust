//! Animations that scripts start with `element.animate()`.
//!
//! They run as CSS animations: their keyframes are rules in style sheets that pages don't see, and
//! the element gets its `animation` from a declaration block that isn't its style attribute.

use std::collections::HashMap;

use blitz_traits::node_id::NodeId;
use style::context::QuirksMode;
use style::invalidation::element::restyle_hints::RestyleHint;
use style::properties::parse_style_attribute;
use style::servo_arc::Arc as ServoArc;
use style::stylesheets::{CssRuleType, DocumentStyleSheet, Origin};

use crate::BaseDocument;

/// How many different sets of keyframes a document keeps.
const MOST_KEYFRAMES: usize = 512;

/// The keyframes of a document's scripts, by their text.
#[derive(Default)]
pub(crate) struct ScriptKeyframes {
    /// With the number in their name. Old ones have small numbers.
    sheets: HashMap<String, (u64, DocumentStyleSheet)>,
    /// How many there have been so far.
    count: u64,
}

impl BaseDocument {
    /// Makes keyframes known and says what they are called. There are two of each, `NAMEa` and
    /// `NAMEb`: an animation starts over when it gets the other name.
    pub fn script_keyframes(&mut self, frames: &str) -> String {
        if let Some((number, _)) = self.script_keyframes.sheets.get(frames) {
            return format!("-crust-{number}");
        }
        if self.script_keyframes.sheets.len() >= MOST_KEYFRAMES {
            let first = self.script_keyframes.count - MOST_KEYFRAMES as u64 / 2;
            let sheets = &mut self.script_keyframes.sheets;
            for (_, (_, sheet)) in sheets.extract_if(|_, (number, _)| *number <= first) {
                self.stylist.remove_stylesheet(sheet, &self.guard.read());
            }
        }
        self.script_keyframes.count += 1;
        let name = format!("-crust-{}", self.script_keyframes.count);
        let rules = format!("@keyframes {name}a {{{frames}}} @keyframes {name}b {{{frames}}}");
        let sheet = self.make_stylesheet(rules, Origin::User);
        self.stylist
            .append_stylesheet(sheet.clone(), &self.guard.read());
        self.nodes.touch();
        let number = self.script_keyframes.count;
        self.script_keyframes
            .sheets
            .insert(frames.to_owned(), (number, sheet));
        name
    }

    /// Sets the declarations that go before the ones of the page's style sheets.
    pub fn set_script_animation(&mut self, node_id: NodeId, declarations: Option<&str>) {
        let block = declarations.map(|declarations| {
            ServoArc::new(self.guard.wrap(parse_style_attribute(
                declarations,
                &self.url.url_extra_data(),
                None,
                QuirksMode::NoQuirks,
                CssRuleType::Style,
            )))
        });
        let Some(node) = self.nodes.get_mut(node_id) else {
            return;
        };
        let Some(element) = node.element_data_mut() else {
            return;
        };
        element.script_animation = block;
        node.set_restyle_hint(RestyleHint::RESTYLE_SELF);
    }
}
