//! Works out what was typed in the address bar.

use crate::settings::SearchSettings;
use blitz_traits::net::Url;
use std::path::Path;

pub const BLANK: &str = "about:blank";
pub const NEW_TAB: &str = "crust:new-tab";
pub const HISTORY: &str = "crust:history";
pub const BOOKMARKS: &str = "crust:bookmarks";
pub const SETTINGS: &str = "crust:settings";
pub const EXTENSIONS: &str = "crust:extensions";
pub const DOWNLOADS: &str = "crust:downloads";
pub const TASK_MANAGER: &str = "crust:task-manager";
pub const ACTION: &str = "crust:action";

/// One of Crust's own pages.
pub fn own(page: &str) -> Url {
    Url::parse(page).expect("Crust's own addresses are valid")
}

/// Reads an address, or searches for the text using default search settings.
pub fn read(text: &str) -> Url {
    read_with_search(text, &SearchSettings::default())
}

/// Reads an address, or searches using the user's configured search engines and shortcuts.
pub fn read_with_search(text: &str, search: &SearchSettings) -> Url {
    let text = text.trim();
    // A blank document, including its fragment or query, stays on this computer.
    if starts_with(text, BLANK) {
        let suffix = &text[BLANK.len()..];
        if (suffix.is_empty() || suffix.starts_with(['?', '#']))
            && let Ok(url) = Url::parse(&format!("{BLANK}{suffix}"))
        {
            return url;
        }
    }
    if starts_with(text, "crust://") {
        let normalized = format!("crust:{}", &text["crust://".len()..]);
        if let Ok(url) = Url::parse(&normalized) {
            return url;
        }
    }
    let known = ["http://", "https://", "file://", "crust:"];
    if known.iter().any(|start| starts_with(text, start))
        && let Ok(url) = Url::parse(text)
    {
        return url;
    }
    let host = text.split(['/', '?', '#']).next().unwrap_or_default();
    let name = host.split(':').next().unwrap_or_default();
    let here = name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1";
    let is_address = here || name.trim_matches('.').contains('.');
    if is_address && !text.contains(char::is_whitespace) {
        let scheme = if here { "http" } else { "https" };
        if let Ok(url) = Url::parse(&format!("{scheme}://{text}")) {
            return url;
        }
    }
    let query_url = search.search_url_for(text);
    Url::parse(&query_url).unwrap_or_else(|_| own(NEW_TAB))
}

/// Reads what another program wants Crust to open: an address, or a file on this computer.
pub fn given(text: &str, search: &SearchSettings) -> Url {
    let path = Path::new(text);
    let file = path.is_absolute().then(|| Url::from_file_path(path).ok());
    file.flatten()
        .unwrap_or_else(|| read_with_search(text, search))
}

/// Whether an address belongs to another program that people expect to open.
pub fn is_for_a_program(to: &Url) -> bool {
    matches!(to.scheme(), "mailto" | "tel" | "sms")
}

/// Whether a page may send you to `to`. Websites can't open files on this
/// computer or Crust's own pages.
pub fn may_open(from: &Url, to: &Url) -> bool {
    match to.scheme() {
        "http" | "https" => true,
        "file" => matches!(from.scheme(), "file" | "crust"),
        "crust" => from.scheme() == "crust",
        _ => false,
    }
}

fn starts_with(text: &str, start: &str) -> bool {
    text.get(..start.len())
        .is_some_and(|text| text.eq_ignore_ascii_case(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_programs_can_open_files() {
        let search = SearchSettings::default();
        let file = given(r"C:\some folder\page.html", &search);
        assert_eq!(file.as_str(), "file:///C:/some%20folder/page.html");
        let site = given("https://example.com/a?b", &search);
        assert_eq!(site.as_str(), "https://example.com/a?b");
    }

    #[test]
    fn reads_addresses() {
        let reads = |text: &str, url: &str| assert_eq!(read(text).as_str(), url);
        reads("example.com", "https://example.com/");
        reads(" HTTP://example.com/a ", "http://example.com/a");
        reads("example.com:8080/a?b#c", "https://example.com:8080/a?b#c");
        reads("localhost:3000", "http://localhost:3000/");
        reads("crust:history", "crust:history");
        reads("crust://settings", "crust:settings");
        reads("crust://extensions", "crust:extensions");
    }

    #[test]
    fn blank_documents_are_not_searches() {
        let search = SearchSettings::default();
        for text in [
            "about:blank",
            " ABOUT:BLANK ",
            "About:Blank#part",
            "about:blank?test#here",
        ] {
            let url = read(text);
            assert_eq!(url.scheme(), "about");
            assert_eq!(url.path(), "blank");
            assert_eq!(url, given(text, &search));
        }
        assert_eq!(
            read("about:blank?test#here").as_str(),
            "about:blank?test#here"
        );
        assert_eq!(read("about:blanket").scheme(), "https");
        assert!(!may_open(&own("https://example.org"), &own(BLANK)));
    }

    #[test]
    fn searches_for_everything_else() {
        let default_prefix = "https://html.duckduckgo.com/html/";
        for text in [
            "toast",
            "what is 1.5 + 2",
            "C++",
            "javascript:alert(1)",
            "é",
            "",
        ] {
            assert!(read(text).as_str().starts_with(default_prefix), "{text}");
        }
        assert!(read("a&b=c d").as_str().ends_with("?q=a%26b%3Dc+d"));
    }

    #[test]
    fn websites_cannot_open_files_or_crusts_own_pages() {
        let site = own("https://example.com/");
        assert!(may_open(&site, &own("http://example.org/")));
        assert!(!may_open(&site, &own("file:///C:/Windows/win.ini")));
        assert!(!may_open(&site, &own(HISTORY)));
        assert!(!may_open(&site, &own(SETTINGS)));
        assert!(!may_open(&site, &own("javascript:alert(1)")));
        assert!(may_open(&own(HISTORY), &site));
    }
}
