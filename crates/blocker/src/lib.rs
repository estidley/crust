//! Ad and tracker blocking for Crust.
//!
//! Takes filter lists in the common Adblock Plus / uBlock Origin format and
//! answers two questions: should this request be blocked, and which elements
//! should be hidden on this page. It never touches the network itself.

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use std::fmt;

/// A set of compiled filter rules.
pub struct Blocker {
    engine: Engine,
}

/// The request or page address could not be understood.
#[derive(Debug, PartialEq, Eq)]
pub struct InvalidUrl;

impl fmt::Display for InvalidUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid request or page address")
    }
}

impl std::error::Error for InvalidUrl {}

impl Blocker {
    /// Compiles one or more filter lists into a single rule set.
    pub fn new<'a>(lists: impl IntoIterator<Item = &'a str>) -> Self {
        let mut filters = FilterSet::new(false);
        for list in lists {
            filters.add_filter_list(list.to_owned(), ParseOptions::default());
        }
        Self {
            engine: Engine::new_with_filter_set(filters),
        }
    }

    /// Whether `page` should be stopped from loading `url`.
    ///
    /// `kind` is what the page wants it for, such as `script`, `image` or `xhr`.
    pub fn blocks(&self, url: &str, page: &str, kind: &str) -> Result<bool, InvalidUrl> {
        let request = Request::new(url, page, kind, "GET").map_err(|_| InvalidUrl)?;
        Ok(self.engine.check_network_request(&request).should_block())
    }

    /// CSS selectors for elements the lists hide on this page, in a stable order.
    pub fn hidden_elements(&self, page: &str) -> Vec<String> {
        let resources = self.engine.url_cosmetic_resources(page);
        let mut selectors: Vec<_> = resources.hide_selectors.into_iter().collect();
        selectors.sort();
        selectors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "||ads.example^\n@@||ads.example/allowed^\n||tracker.example^$third-party\nsite.example##.sponsor";
    const PAGE: &str = "https://site.example";

    #[test]
    fn blocks_ads_but_not_lookalikes() {
        let b = Blocker::new([LIST]);
        assert_eq!(
            b.blocks("https://ads.example/ad.js", PAGE, "script"),
            Ok(true)
        );
        assert_eq!(
            b.blocks("https://notads.example/ad.js", PAGE, "script"),
            Ok(false)
        );
    }

    #[test]
    fn exceptions_win() {
        let b = Blocker::new([LIST]);
        assert_eq!(
            b.blocks("https://ads.example/allowed", PAGE, "script"),
            Ok(false)
        );
    }

    #[test]
    fn third_party_rules_spare_the_site_itself() {
        let b = Blocker::new([LIST]);
        let tracker = "https://tracker.example/a";
        assert_eq!(b.blocks(tracker, PAGE, "script"), Ok(true));
        assert_eq!(
            b.blocks(tracker, "https://tracker.example", "script"),
            Ok(false)
        );
    }

    #[test]
    fn lists_add_up() {
        let url = "https://annoyance.example/a";
        assert_eq!(Blocker::new([LIST]).blocks(url, PAGE, "script"), Ok(false));
        let both = Blocker::new([LIST, "||annoyance.example^"]);
        assert_eq!(both.blocks(url, PAGE, "script"), Ok(true));
        assert_eq!(
            both.blocks("https://ads.example/ad.js", PAGE, "script"),
            Ok(true)
        );
    }

    #[test]
    fn hides_elements_only_on_their_site() {
        let b = Blocker::new([LIST]);
        assert_eq!(b.hidden_elements(PAGE), [".sponsor"]);
        assert!(b.hidden_elements("https://other.example").is_empty());
    }

    #[test]
    fn rejects_broken_addresses() {
        assert_eq!(
            Blocker::new([LIST]).blocks("broken", PAGE, "script"),
            Err(InvalidUrl)
        );
    }
}

/// Brave Shields-style policy, persistence and per-tab block logs, shared by both versions.
pub mod shields;
