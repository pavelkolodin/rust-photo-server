//! Reusable markup fragments shared by the pages: icons, pager, tag chips and the
//! list filter bar. Styling of every fragment lives in `style.css`.

use std::fmt::Write;

use super::urls::{build_pagination_tokens, escape_html, gallery_url, PagerToken};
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
pub(super) fn icon(path: &str) -> String {
    format!(
        "<svg class=\"ico\" viewBox=\"0 0 24 24\" width=\"18\" height=\"18\" aria-hidden=\"true\"><path d=\"{path}\"/></svg>"
    )
}

// ---------------------------------------------------------------------------
// Pagination
// ---------------------------------------------------------------------------

/// Renders the router-style pagination bar used at the top and at the bottom of the grid.
pub(super) fn render_pager_html(
    prefix: &str,
    filter: Option<&str>,
    current_page: usize,
    total_pages: usize,
) -> String {
    let mut html = String::with_capacity(512);
    html.push_str("<nav class=\"pager\">");
    html.push_str("<span class=\"pager-lbl\">Page:</span>");

    if current_page > 1 {
        let _ = write!(
            html,
            "<a class=\"pg-btn pg-arrow\" href=\"{}\" title=\"Previous page\">{}</a>",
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
                    "<a class=\"pg-btn\" href=\"{}\">{p}</a>",
                    escape_html(&gallery_url(prefix, filter, p))
                );
            }
        }
    }

    if current_page < total_pages {
        let _ = write!(
            html,
            "<a class=\"pg-btn pg-arrow\" href=\"{}\" title=\"Next page\">{}</a>",
            escape_html(&gallery_url(prefix, filter, current_page + 1)),
            icon(ICON_CHEVRON_RIGHT)
        );
    }

    html.push_str("</nav>");
    html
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

/// Renders one clickable tag chip.
pub(super) fn render_tag_link(href: &str, name: &str, active: bool, hint: &str) -> String {
    format!(
        "<a class=\"{}\" href=\"{}\" title=\"{}\">{}</a>",
        tag_class(name, active),
        escape_html(href),
        escape_html(hint),
        escape_html(name)
    )
}

/// Renders the tag strip of the thumbnail grid: links to every known list plus the
/// special `unknown` pseudo list (files that belong to no list at all).
pub(super) fn render_list_filter_bar(
    loc: &LocationConfig,
    lists: &ListStore,
    files: &[FileEntry],
    current: Option<&str>,
) -> String {
    let names = lists.list_names();
    let (counts, unknown_count) = lists.counts_for_files(files);
    let prefix = &loc.url_prefix;

    let mut html = String::with_capacity(256 + names.len() * 80);
    html.push_str("<div class=\"tagbar\"><span class=\"tagbar-lbl\">Lists:</span>");

    // "All files" pseudo filter
    if current.is_none() {
        html.push_str("<span class=\"tag tag-all\">All</span>");
    } else {
        let _ = write!(
            html,
            "<a class=\"tag tag-off\" href=\"{}\" title=\"Show all files\">All</a>",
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
            "<a class=\"{cls}\" href=\"{}\" title=\"{}\">{}<span class=\"tag-cnt\">{count}</span></a>",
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
        "<a class=\"{}\" href=\"{}\" title=\"{}\">unknown<span class=\"tag-cnt\">{unknown_count}</span></a>",
        if active_unknown {
            "tag tag-unk-on"
        } else {
            "tag tag-off"
        },
        escape_html(&unknown_href),
        escape_html(&unknown_hint)
    );

    html.push_str("</div>");
    html
}
