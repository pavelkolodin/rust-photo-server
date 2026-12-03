//! Reusable markup fragments shared by the pages: icons, pager, tag chips and the
//! list filter bar. Styling of every fragment lives in `style.css`.
//!
//! Fragments that the client scripts replace after an XHR (the pager, the list
//! filter bar) are exposed as "inner" builders, so the server-rendered page and
//! the JSON API always carry byte-identical markup.

use std::fmt::Write;

use super::urls::{
    build_pagination_tokens, escape_html, gallery_url, toggle_url, PagerToken,
};
use crate::config::LocationConfig;
use crate::lists::{ListStore, DELETE_LIST_NAME, UNKNOWN_LIST_NAME};
use crate::scanner::FileEntry;

// ---------------------------------------------------------------------------
// Icons
// ---------------------------------------------------------------------------

/// Path data of the inline icons (24x24 grid). Inlined as SVG markup so that the
/// pages stay self-contained: no icon font and no network request.
pub(super) const ICON_BACK: &str = "M20 11H7.83l5.59-5.59L12 4l-8 8 8 8 1.41-1.41L7.83 13H20v-2z";
pub(super) const ICON_CHEVRON_LEFT: &str = "M15.41 7.41L14 6l-6 6 6 6 1.41-1.41L10.83 12z";
pub(super) const ICON_CHEVRON_RIGHT: &str = "M10 6L8.59 7.41 13.17 12l-4.58 4.59L10 18l6-6z";
pub(super) const ICON_OPEN_IN_NEW: &str = "M19 19H5V5h7V3H5c-1.11 0-2 .9-2 2v14c0 1.1.89 2 2 2h14c1.1 0 2-.9 2-2v-7h-2v7zM14 3v2h3.59l-9.83 9.83 1.41 1.41L19 6.41V10h2V3h-7z";
pub(super) const ICON_DOWNLOAD: &str = "M19 9h-4V3H9v6H5l7 7 7-7zM5 18v2h14v-2H5z";

/// Renders one inline icon. It inherits the text colour of its parent (`.ico`).
pub(crate) fn icon(path: &str) -> String {
    format!(
        "<svg class=\"ico\" viewBox=\"0 0 24 24\" width=\"18\" height=\"18\" aria-hidden=\"true\"><path d=\"{path}\"/></svg>"
    )
}

// ---------------------------------------------------------------------------
// Pagination
// ---------------------------------------------------------------------------

/// Contents of the router-style pagination bar (without the `<nav>` wrapper).
///
/// Every button carries `data-page`, which is what `gallery.js` uses to request
/// the new set of thumbnails instead of following the link.
pub(crate) fn render_pager_inner(
    prefix: &str,
    filter: Option<&str>,
    current_page: usize,
    total_pages: usize,
) -> String {
    let mut html = String::with_capacity(512);
    html.push_str("<span class=\"pager-lbl\">Page:</span>");

    if current_page > 1 {
        let _ = write!(
            html,
            "<a class=\"pg-btn pg-arrow\" data-page=\"{}\" href=\"{}\" title=\"Previous page\">{}</a>",
            current_page - 1,
            escape_html(&gallery_url(prefix, filter, current_page - 1)),
            icon(ICON_CHEVRON_LEFT)
        );
    }

    for tok in build_pagination_tokens(current_page, total_pages) {
        match tok {
            PagerToken::Ellipsis => {
                html.push_str("<span class=\"pg-dots\">...</span>");
            }
            PagerToken::Page(p) if p == current_page => {
                let _ = write!(html, "<span class=\"pg-cur\">{p}</span>");
            }
            PagerToken::Page(p) => {
                let _ = write!(
                    html,
                    "<a class=\"pg-btn\" data-page=\"{p}\" href=\"{}\">{p}</a>",
                    escape_html(&gallery_url(prefix, filter, p))
                );
            }
        }
    }

    if current_page < total_pages {
        let _ = write!(
            html,
            "<a class=\"pg-btn pg-arrow\" data-page=\"{}\" href=\"{}\" title=\"Next page\">{}</a>",
            current_page + 1,
            escape_html(&gallery_url(prefix, filter, current_page + 1)),
            icon(ICON_CHEVRON_RIGHT)
        );
    }

    html
}

/// The pagination bar used at the top and at the bottom of the grid.
pub(crate) fn render_pager_html(
    prefix: &str,
    filter: Option<&str>,
    current_page: usize,
    total_pages: usize,
) -> String {
    format!(
        "<nav class=\"pager\">{}</nav>",
        render_pager_inner(prefix, filter, current_page, total_pages)
    )
}

// ---------------------------------------------------------------------------
// Tag chips
// ---------------------------------------------------------------------------

/// CSS classes of a tag chip: the selected (tonal) and unselected (outlined) look of a
/// regular list, and the red look of the reserved `D` list. Defined in `style.css`.
fn tag_class(name: &str, active: bool) -> &'static str {
    if name == DELETE_LIST_NAME {
        if active {
            "tag tag-d"
        } else {
            "tag tag-d-off"
        }
    } else if active {
        "tag tag-on"
    } else {
        "tag tag-off"
    }
}

/// Renders one clickable tag chip. `data-name` tells the client scripts which
/// list the chip toggles; without JavaScript the link itself still works.
pub(crate) fn render_tag_link(href: &str, name: &str, active: bool, hint: &str) -> String {
    format!(
        "<a class=\"{}\" data-name=\"{}\" href=\"{}\" title=\"{}\">{}</a>",
        tag_class(name, active),
        escape_html(name),
        escape_html(href),
        escape_html(hint),
        escape_html(name)
    )
}

/// Contents of the list filter bar (without the wrapping `<div>`): links to every
/// known list plus the special `unknown` pseudo list (files that belong to no
/// list at all). `data-filter` is what `gallery.js` uses to switch the view.
pub(crate) fn render_tagbar_inner(
    loc: &LocationConfig,
    lists: &ListStore,
    files: &[FileEntry],
    current: Option<&str>,
) -> String {
    let names = lists.list_names();
    let (counts, unknown_count) = lists.counts_for_files(files);
    let prefix = &loc.url_prefix;

    let mut html = String::with_capacity(256 + names.len() * 100);
    html.push_str("<span class=\"tagbar-lbl\">Lists:</span>");

    // "All files" pseudo filter
    if current.is_none() {
        html.push_str("<span class=\"tag tag-all\">All</span>");
    } else {
        let _ = write!(
            html,
            "<a class=\"tag tag-off\" data-filter=\"\" href=\"{}\" title=\"Show all files\">All</a>",
            escape_html(&gallery_url(prefix, None, 1))
        );
    }

    for name in names.iter() {
        let active = current == Some(name.as_str());
        let count = counts.get(name).copied().unwrap_or(0);
        let href = gallery_url(prefix, Some(name), 1);
        let hint = format!("Show only files of list '{name}' ({count})");
        let cls = tag_class(name, active);
        let _ = write!(
            html,
            "<a class=\"{cls}\" data-filter=\"{}\" href=\"{}\" title=\"{}\">{}<span class=\"tag-cnt\">{count}</span></a>",
            escape_html(name),
            escape_html(&href),
            escape_html(&hint),
            escape_html(name)
        );
    }

    // "unknown" pseudo list
    let active_unknown = current == Some(UNKNOWN_LIST_NAME);
    let unknown_href = gallery_url(prefix, Some(UNKNOWN_LIST_NAME), 1);
    let unknown_hint = format!("Show only files that belong to no list ({unknown_count})");
    let _ = write!(
        html,
        "<a class=\"{}\" data-filter=\"{UNKNOWN_LIST_NAME}\" href=\"{}\" title=\"{}\">unknown<span class=\"tag-cnt\">{unknown_count}</span></a>",
        if active_unknown {
            "tag tag-unk-on"
        } else {
            "tag tag-off"
        },
        escape_html(&unknown_href),
        escape_html(&unknown_hint)
    );

    html
}

/// The list filter bar of the thumbnail grid.
pub(crate) fn render_list_filter_bar(
    loc: &LocationConfig,
    lists: &ListStore,
    files: &[FileEntry],
    current: Option<&str>,
) -> String {
    format!(
        "<div class=\"tagbar\">{}</div>",
        render_tagbar_inner(loc, lists, files, current)
    )
}

// ---------------------------------------------------------------------------
// Big viewer: navigation buttons and tag strip
// ---------------------------------------------------------------------------

/// `Gallery` button of the big viewer: back to the grid page the file belongs to.
pub(crate) fn render_viewer_back_link(href: &str, page: usize) -> String {
    format!(
        "<a id=\"lnk-back\" class=\"btn\" href=\"{}\" title=\"Back to gallery page {page}\">{}Gallery (p. {page})</a>",
        escape_html(href),
        icon(ICON_BACK)
    )
}

/// `Prev` button of the big viewer; a disabled placeholder when there is none.
pub(crate) fn render_viewer_prev_link(href: Option<&str>) -> String {
    match href {
        Some(url) => format!(
            "<a id=\"lnk-prev\" class=\"btn\" href=\"{}\" title=\"Previous photo\">{}Prev</a>",
            escape_html(url),
            icon(ICON_CHEVRON_LEFT)
        ),
        None => format!(
            "<span id=\"lnk-prev\" class=\"btn btn-off\" title=\"First photo\">{}Prev</span>",
            icon(ICON_CHEVRON_LEFT)
        ),
    }
}

/// `Next` button of the big viewer; a disabled placeholder when there is none.
pub(crate) fn render_viewer_next_link(href: Option<&str>) -> String {
    match href {
        Some(url) => format!(
            "<a id=\"lnk-next\" class=\"btn\" href=\"{}\" title=\"Next photo\">Next{}</a>",
            escape_html(url),
            icon(ICON_CHEVRON_RIGHT)
        ),
        None => format!(
            "<span id=\"lnk-next\" class=\"btn btn-off\" title=\"Last photo\">Next{}</span>",
            icon(ICON_CHEVRON_RIGHT)
        ),
    }
}

/// Tag strip of the big viewer: **all** known lists are rendered, selected chips
/// for the lists the file belongs to (click removes the file from that list),
/// outlined chips otherwise (click adds it).
pub(crate) fn render_viewer_tags(
    prefix: &str,
    index: usize,
    position: usize,
    page: usize,
    filter: Option<&str>,
    states: &[(String, bool)],
) -> String {
    let mut html = String::with_capacity(128);
    for (name, active) in states {
        let href = toggle_url(prefix, name, index, filter, page, Some(position));
        let hint = if *active {
            format!("Remove this file from list '{name}'")
        } else {
            format!("Add this file to list '{name}'")
        };
        html.push_str(&render_tag_link(&href, name, *active, &hint));
    }
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pager_buttons_carry_data_page() {
        let inner = render_pager_inner("/s1", Some("N"), 3, 9);
        assert!(inner.contains("<span class=\"pg-cur\">3</span>"));
        assert!(inner.contains(
            "<a class=\"pg-btn\" data-page=\"2\" href=\"/s1?list=N&amp;page=2\">2</a>"
        ));
        assert!(inner.contains("data-page=\"4\" href=\"/s1?list=N&amp;page=4\""));
        // Previous/Next arrows are ordinary buttons with data-page as well.
        assert!(inner.contains("pg-btn pg-arrow\" data-page=\"2\""));
        assert!(inner.contains("pg-btn pg-arrow\" data-page=\"4\""));
        assert!(!inner.contains("data-page=\"3\""));

        let nav = render_pager_html("/s1", None, 1, 1);
        assert_eq!(nav, "<nav class=\"pager\"><span class=\"pager-lbl\">Page:</span><span class=\"pg-cur\">1</span></nav>");
    }

    #[test]
    fn test_tag_link_escapes_name_and_carries_data_name() {
        let chip = render_tag_link("/s1/tag/4?name=a%20b", "a b", true, "Remove from list 'a b'");
        assert_eq!(
            chip,
            "<a class=\"tag tag-on\" data-name=\"a b\" href=\"/s1/tag/4?name=a%20b\" title=\"Remove from list &#39;a b&#39;\">a b</a>"
        );
        let evil = render_tag_link("/s1/tag/4?name=x", "<b>", false, "h\"i");
        assert!(evil.contains("data-name=\"&lt;b&gt;\""));
        assert!(evil.contains("title=\"h&quot;i\""));
        assert!(evil.ends_with(">&lt;b&gt;</a>"));
    }
}
