//! URL builders, escaping and text formatting shared by the pages.
//!
//! Nothing in this file produces markup: it only turns gallery state into
//! already-escaped strings that [`super::components`] and [`super::pages`] embed.

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

use crate::lists::{ListStore, UNKNOWN_LIST_NAME};
use crate::scanner::FileEntry;

/// Characters that must be percent-encoded inside a URL query value.
const QUERY_VALUE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Percent-encodes a value for use inside a URL query string.
pub fn enc_query_value(s: &str) -> String {
    utf8_percent_encode(s, QUERY_VALUE_SET).to_string()
}

pub(super) fn format_file_size_short(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes}B")
    } else if b < 10.0 * KIB {
        format!("{:.1}K", b / KIB)
    } else if b < MIB {
        format!("{:.0}K", b / KIB)
    } else if b < 100.0 * MIB {
        format!("{:.1}M", b / MIB)
    } else if b < GIB {
        format!("{:.0}M", b / MIB)
    } else {
        format!("{:.2}G", b / GIB)
    }
}

pub(super) fn format_file_size_detailed(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MIB {
        format!("{:.1} KB", b / KIB)
    } else if b < GIB {
        format!("{:.2} MB", b / MIB)
    } else {
        format!("{:.2} GB", b / GIB)
    }
}

pub(super) fn loc_url(prefix: &str, suffix: &str) -> String {
    if suffix.is_empty() {
        return prefix.to_string();
    }
    if prefix == "/" {
        format!("/{suffix}")
    } else {
        format!("{prefix}/{suffix}")
    }
}

/// A gallery list filter as it appears in the URL (`?list=N`, `?list=unknown`, ...).
pub type ListFilter = Option<String>;

/// Builds `?list=..&page=..` (omitting `page=1` and an absent filter).
fn filter_query(filter: Option<&str>, page: Option<usize>) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(2);
    if let Some(f) = filter {
        parts.push(format!("list={}", enc_query_value(f)));
    }
    if let Some(p) = page {
        if p > 1 {
            parts.push(format!("page={p}"));
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

/// URL of the thumbnail grid, optionally filtered by a list.
pub(super) fn gallery_url(prefix: &str, filter: Option<&str>, page: usize) -> String {
    format!("{prefix}{}", filter_query(filter, Some(page)))
}

/// URL of the big viewer page for `index`, preserving the current filter and page.
pub(super) fn big_view_url(
    prefix: &str,
    filter: Option<&str>,
    page: usize,
    index: usize,
) -> String {
    let base = loc_url(prefix, &format!("big/{index}"));
    format!("{base}{}", filter_query(filter, Some(page)))
}

/// URL of the thumbnail grid for the given filter and page; used after a toggle so
/// that the browser returns exactly where the click happened.
pub fn gallery_redirect_url(prefix: &str, filter: Option<&str>, page: usize) -> String {
    gallery_url(prefix, filter, page)
}

/// URL of the big viewer page for `index`; used after a toggle made from the big view.
pub fn big_view_redirect_url(
    prefix: &str,
    filter: Option<&str>,
    page: usize,
    index: usize,
) -> String {
    big_view_url(prefix, filter, page, index)
}

/// URL that toggles membership of file `index` in list `name` and redirects back.
///
/// The current context (list filter, gallery page, big-view position) is passed along
/// so that the browser returns to exactly the same place after the toggle.
pub(super) fn toggle_url(
    prefix: &str,
    name: &str,
    index: usize,
    filter: Option<&str>,
    page: usize,
    big_index: Option<usize>,
) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(4);
    parts.push(format!("name={}", enc_query_value(name)));
    if let Some(f) = filter {
        parts.push(format!("list={}", enc_query_value(f)));
    }
    if page > 1 {
        parts.push(format!("page={page}"));
    }
    if let Some(b) = big_index {
        parts.push(format!("big={b}"));
    }
    format!(
        "{}?{}",
        loc_url(prefix, &format!("tag/{index}")),
        parts.join("&")
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PagerToken {
    Page(usize),
    Ellipsis,
}

/// Builds compact router-style pagination tokens: `1 ... 32 33 34 35 36 ... 4051`.
pub(super) fn build_pagination_tokens(current_page: usize, total_pages: usize) -> Vec<PagerToken> {
    if total_pages <= 1 {
        return vec![PagerToken::Page(1)];
    }

    let cur = current_page.clamp(1, total_pages);
    let radius = 2_usize;
    let win_start = cur.saturating_sub(radius).max(1);
    let win_end = (cur + radius).min(total_pages);

    let mut tokens = Vec::with_capacity(12);
    tokens.push(PagerToken::Page(1));

    if win_start > 2 {
        if win_start == 3 {
            tokens.push(PagerToken::Page(2));
        } else {
            tokens.push(PagerToken::Ellipsis);
        }
    }

    for p in win_start..=win_end {
        if p != 1 && p != total_pages {
            tokens.push(PagerToken::Page(p));
        }
    }

    if win_end + 1 < total_pages {
        if win_end + 2 == total_pages {
            tokens.push(PagerToken::Page(total_pages - 1));
        } else {
            tokens.push(PagerToken::Ellipsis);
        }
    }

    if total_pages > 1 {
        tokens.push(PagerToken::Page(total_pages));
    }

    tokens
}

/// Indices (into `files`) visible under the given list filter.
///
/// `None` means "all files", [`UNKNOWN_LIST_NAME`] means "files that belong to no list".
pub fn view_indices(lists: &ListStore, files: &[FileEntry], filter: Option<&str>) -> Vec<usize> {
    match filter {
        None => (0..files.len()).collect(),
        Some(UNKNOWN_LIST_NAME) => lists.filter_unknown(files),
        Some(name) => lists.filter_by_list(name, files),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pagination_tokens_pattern() {
        let toks = build_pagination_tokens(34, 4051);
        assert_eq!(
            toks,
            vec![
                PagerToken::Page(1),
                PagerToken::Ellipsis,
                PagerToken::Page(32),
                PagerToken::Page(33),
                PagerToken::Page(34),
                PagerToken::Page(35),
                PagerToken::Page(36),
                PagerToken::Ellipsis,
                PagerToken::Page(4051),
            ]
        );
    }

    #[test]
    fn test_escape_html_and_query_encoding() {
        assert_eq!(
            escape_html("<a href=\"x\">&'</a>"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;&lt;/a&gt;"
        );
        assert_eq!(enc_query_value("a b&c"), "a%20b%26c");
        assert_eq!(enc_query_value("list-N_1.txt~"), "list-N_1.txt~");
    }

    #[test]
    fn test_urls_keep_filter_and_page() {
        assert_eq!(gallery_url("/s1", None, 1), "/s1");
        assert_eq!(gallery_url("/s1", Some("N"), 3), "/s1?list=N&page=3");
        assert_eq!(big_view_url("/", None, 1, 7), "/big/7");
        assert_eq!(
            big_view_url("/s1", Some("N"), 3, 7),
            "/s1/big/7?list=N&page=3"
        );
        assert_eq!(toggle_url("/s1", "D", 4, None, 1, None), "/s1/tag/4?name=D");
        assert_eq!(
            toggle_url("/s1", "N", 4, Some("N"), 2, Some(5)),
            "/s1/tag/4?name=N&list=N&page=2&big=5"
        );
    }
}
