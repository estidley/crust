//! Finds words on a page.

use crate::{BaseDocument, NodeId, ScrollBehavior};

/// The words somebody looks for, and where they are.
#[derive(Default)]
pub struct Found {
    /// In lowercase.
    words: Vec<char>,
    /// The node with the text, and the part of its text. In the order of the page.
    pub places: Vec<(NodeId, usize, usize)>,
    /// Which one of them people look at.
    pub now: usize,
}

impl BaseDocument {
    /// Looks for words, and goes on by `step` places. Nothing is found without words.
    pub fn find_words(&mut self, words: &str, step: isize) {
        let words: Vec<char> = words.chars().flat_map(char::to_lowercase).collect();
        let is_new = words != self.found.words;
        // The page may have changed, so what was found before is worth nothing.
        let places = self.places_of(&words);
        let first = if is_new {
            // The first one that people can see, or that comes after what they see.
            let top = self.viewport_scroll().y;
            let seen = |place: &(NodeId, usize, usize)| self.height_of(*place).0 >= top;
            places.iter().position(seen).unwrap_or(0)
        } else {
            let count = places.len().max(1) as isize;
            (self.found.now as isize + step).rem_euclid(count) as usize
        };
        self.found = Found {
            words,
            places,
            now: first,
        };
        self.show_found();
    }

    fn places_of(&self, words: &[char]) -> Vec<(NodeId, usize, usize)> {
        let mut places = Vec::new();
        let root = self.try_root_element().map(|root| root.id);
        let mut left: Vec<NodeId> = root.into_iter().collect();
        while !words.is_empty()
            && let Some(id) = left.pop()
        {
            let Some(node) = self.get_node(id) else {
                continue;
            };
            let layout = node.element_data();
            let layout = layout.and_then(|element| element.inline_layout_data.as_ref());
            if let Some(layout) = layout {
                let found = parts_with(&layout.text, words);
                places.extend(found.into_iter().map(|(start, end)| (id, start, end)));
            }
            if let Some(children) = node.layout_children.borrow().as_ref() {
                left.extend(children.iter().rev());
            }
        }
        places
    }

    /// Where a place begins and ends, from the top of the page.
    fn height_of(&self, (id, start, _): (NodeId, usize, usize)) -> (f64, f64) {
        let Some(node) = self.get_node(id) else {
            return (0.0, 0.0);
        };
        let scroll = node.scroll_offset();
        let top = f64::from(node.absolute_position(scroll.x as f32, scroll.y as f32).y);
        let layout = node.element_data();
        let layout = layout.and_then(|element| element.inline_layout_data.as_ref());
        let line = layout.and_then(|layout| {
            let mut lines = layout.layout.lines();
            let line = lines.find(|line| line.text_range().contains(&start))?;
            let line = line.metrics();
            Some((line.block_min_coord, line.block_max_coord))
        });
        let (from, to) = line.unwrap_or_default();
        let scale = self.viewport().scale_f64();
        (top + f64::from(from) / scale, top + f64::from(to) / scale)
    }

    fn show_found(&mut self) {
        let Some(place) = self.found.places.get(self.found.now) else {
            return;
        };
        let (from, to) = self.height_of(*place);
        let scroll = self.viewport_scroll();
        let height = f64::from(self.viewport().window_size.1) / self.viewport().scale_f64();
        if (from < scroll.y || to > scroll.y + height)
            && let Some(root) = self.try_root_element().map(|root| root.id)
        {
            let middle = (from + to - height) / 2.0;
            self.scroll_to(root, scroll.x, middle.max(0.0), ScrollBehavior::Instant);
        }
    }
}

/// The parts of a text that say the same as `words`, whatever the case.
fn parts_with(text: &str, words: &[char]) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let mut from = 0;
    while let Some((at, first)) = text[from..].char_indices().next() {
        let start = from + at;
        let end = end_of(&text[start..], words).map(|length| start + length);
        parts.extend(end.map(|end| (start, end)));
        from = end.unwrap_or(start + first.len_utf8());
    }
    parts
}

/// How much of the text is the words, if it starts with them.
fn end_of(text: &str, words: &[char]) -> Option<usize> {
    let mut words = words.iter();
    for (at, letter) in text.char_indices() {
        if words.len() == 0 {
            return Some(at);
        }
        for small in letter.to_lowercase() {
            if words.next() != Some(&small) {
                return None;
            }
        }
    }
    (words.len() == 0).then_some(text.len())
}

#[cfg(test)]
mod tests {
    use super::parts_with;

    #[test]
    fn case_does_not_matter() {
        let words: Vec<char> = "stra\u{df}e".chars().collect();
        let text = "Stra\u{df}e, STRA\u{1e9e}E und Stra";
        assert_eq!(parts_with(text, &words), [(0, 7), (9, 17)]);
        assert_eq!(parts_with("aaaa", &['a', 'a']), [(0, 2), (2, 4)]);
        assert!(parts_with("", &['a']).is_empty());
    }
}
