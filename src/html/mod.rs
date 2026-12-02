use std::fmt::Write;

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

use crate::cache::CacheStats;
use crate::config::LocationConfig;
use crate::lists::{ListStore, DELETE_LIST_NAME, UNKNOWN_LIST_NAME};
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

pub fn format_file_size_short(bytes: u64) -> String {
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

pub fn format_file_size_detailed(bytes: u64) -> String {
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

fn loc_url(prefix: &str, suffix: &str) -> String {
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
fn gallery_url(prefix: &str, filter: Option<&str>, page: usize) -> String {
    format!("{prefix}{}", filter_query(filter, Some(page)))
}

/// URL of the big viewer page for `index`, preserving the current filter and page.
fn big_view_url(prefix: &str, filter: Option<&str>, page: usize, index: usize) -> String {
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
fn toggle_url(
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
pub enum PagerToken {
    Page(usize),
    Ellipsis,
}

/// Builds compact router-style pagination tokens: `1 ... 32 33 34 35 36 ... 4051`.
pub fn build_pagination_tokens(current_page: usize, total_pages: usize) -> Vec<PagerToken> {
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

fn render_pager_html(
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
            "<a class=\"pg-btn\" href=\"{}\" title=\"Previous page\">&laquo;</a>",
            escape_html(&gallery_url(prefix, filter, current_page - 1))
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
            "<a class=\"pg-btn\" href=\"{}\" title=\"Next page\">&raquo;</a>",
            escape_html(&gallery_url(prefix, filter, current_page + 1))
        );
    }

    html.push_str("</nav>");
    html
}

/// CSS shared by the tag chips (green outline + barely visible grey background, and the
/// special red/pink styling of the reserved `D` list).
const TAG_CSS: &str = concat!(
    ".tag{display:inline-block;padding:0 4px;border:1px solid #5cb85c;border-radius:2px;",
    "color:#1d7a1d;background:rgba(128,128,128,.13);text-decoration:none;",
    "font:bold 10px/14px Tahoma,Verdana,Arial,sans-serif;white-space:nowrap}\n",
    "a.tag:hover{background:rgba(92,184,92,.30);color:#0b5c0b}\n",
    ".tag-off{border-color:#aab1b9;color:#7c848d;background:transparent;font-weight:normal}\n",
    "a.tag-off:hover{background:rgba(92,184,92,.20);border-color:#5cb85c;color:#1d7a1d}\n",
    ".tag-d{border-color:#e0566f;color:#b31434;font-weight:bold;background:rgba(224,86,111,.14)}\n",
    "a.tag-d:hover{background:rgba(224,86,111,.30);color:#8a0f27}\n",
    ".tag-d-off{border-color:rgba(224,86,111,.45);color:rgba(179,20,52,.42);font-weight:bold;background:transparent}\n",
    "a.tag-d-off:hover{border-color:#e0566f;color:#b31434;background:rgba(224,86,111,.18)}\n",
);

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
fn render_tag_link(
    href: &str,
    name: &str,
    active: bool,
    hint: &str,
) -> String {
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
fn render_list_filter_bar(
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
            "<a class=\"{cls}\" href=\"{}\" title=\"{}\">{}<span class=\"tag-cnt\"> {count}</span></a>",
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
        "<a class=\"{}\" href=\"{}\" title=\"{}\">unknown<span class=\"tag-cnt\"> {unknown_count}</span></a>",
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

/// Renders the root overview page (`/`) when `/` itself is not mapped as a gallery location.
pub fn render_root_index(
    locations: &[(LocationConfig, usize)],
    cache_stats: CacheStats,
) -> String {
    let mut html = String::with_capacity(2048);
    html.push_str(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>rust-photo-server</title><style>\
body{margin:0;padding:12px;font:12px/1.4 Tahoma,Verdana,Arial,sans-serif;background:#eaedf0;color:#111}\
h1{margin:0 0 10px 0;font-size:15px;padding:6px 8px;background:#cfd6de;border:1px solid #8c96a0}\
table{border-collapse:collapse;width:100%;max-width:760px;background:#fff}\
th,td{border:1px solid #9aa2ab;padding:5px 8px;text-align:left}\
th{background:#dde3e9}\
a{color:#003380;text-decoration:none;font-weight:bold}a:hover{text-decoration:underline}\
.stat{margin-top:10px;padding:6px 8px;max-width:742px;background:#f7f8fa;border:1px solid #9aa2ab;font-family:monospace;font-size:11px}\
</style></head><body>\
<h1>rust-photo-server :: Gallery Sections</h1>\
<table><thead><tr><th>Section (URL)</th><th>Files in RAM</th><th>Thumb / Big</th><th>Per Page</th></tr></thead><tbody>",
    );

    for (loc, count) in locations {
        let esc_prefix = escape_html(&loc.url_prefix);
        let _ = write!(
            html,
            "<tr><td><a href=\"{esc_prefix}\">{esc_prefix}</a></td><td>{count}</td><td>{}px / {}px</td><td>{}</td></tr>",
            loc.thumbsize, loc.bigsize, loc.thumbpage
        );
    }

    let _ = write!(
        html,
        "</tbody></table>\
<div class=\"stat\">LRU memcache: {} / {} ({} blobs, hits: {}, misses: {}, evictions: {})</div>\
</body></html>",
        format_file_size_detailed(cache_stats.used_bytes as u64),
        format_file_size_detailed(cache_stats.max_bytes as u64),
        cache_stats.entries,
        cache_stats.hits,
        cache_stats.misses,
        cache_stats.evictions,
    );

    html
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

/// Renders a gallery thumbnail grid page with fixed-size thumbnail slots (preventing layout shift)
/// and identical top and bottom pagination bars.
///
/// The bottom status area carries the list filter bar (all known lists + `unknown`); each
/// thumbnail shows the tags of the lists the file belongs to plus the always-visible `D` tag.
#[allow(clippy::too_many_arguments)]
pub fn render_gallery_page(
    loc: &LocationConfig,
    lists: &ListStore,
    files: &[FileEntry],
    filter: Option<&str>,
    requested_page: usize,
) -> String {
    let visible = view_indices(lists, files, filter);
    let total_files = visible.len();
    let per_page = loc.thumbpage.max(1);
    let total_pages = if total_files == 0 {
        1
    } else {
        (total_files + per_page - 1) / per_page
    };
    let current_page = requested_page.clamp(1, total_pages);

    let start_idx = (current_page - 1) * per_page;
    let end_idx = (start_idx + per_page).min(total_files);

    let esc_prefix = escape_html(&loc.url_prefix);
    let pager_bar = render_pager_html(&loc.url_prefix, filter, current_page, total_pages);
    let filter_bar = render_list_filter_bar(loc, lists, files, filter);
    let ts = loc.thumbsize;

    let filter_label = match filter {
        None => "all files".to_string(),
        Some(name) => format!("list: {name}"),
    };

    let mut html = String::with_capacity(4096 + (end_idx.saturating_sub(start_idx)) * 420);

    let _ = write!(
        html,
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{esc_prefix} [page {current_page}/{total_pages}] - rust-photo-server</title>\
<style>\
*{{box-sizing:border-box}}\n\
body{{margin:0;padding:4px;font:12px/1.3 Tahoma,Verdana,Arial,sans-serif;background:#e4e7eb;color:#111}}\n\
.hdr{{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px;padding:4px 8px;background:#cfd6de;border:1px solid #8c96a0;margin-bottom:4px}}\n\
.hdr-title{{font-weight:bold;font-size:13px}}\n\
.hdr-info{{font-family:monospace;font-size:11px;color:#223}}\n\
.pager{{display:flex;flex-wrap:wrap;align-items:center;gap:3px;padding:4px 6px;background:#dce1e7;border:1px solid #8c96a0;margin:4px 0}}\n\
.pager-lbl{{margin-right:4px;color:#333;font-weight:bold}}\n\
.pg-btn,.pg-cur{{display:inline-block;padding:2px 6px;border:1px solid #8c96a0;text-decoration:none;font-family:monospace;font-size:12px}}\n\
.pg-btn{{background:#f5f7f9;color:#003380}}\n\
.pg-btn:hover{{background:#fff;border-color:#335}}\n\
.pg-cur{{background:#34495e;color:#fff;border-color:#22303f;font-weight:bold}}\n\
.pg-dots{{padding:0 4px;color:#444;font-family:monospace}}\n\
.tagbar{{display:flex;flex-wrap:wrap;align-items:center;gap:3px;padding:4px 6px;background:#e9edf1;border:1px solid #8c96a0;margin:4px 0}}\n\
.tagbar-lbl{{margin-right:4px;color:#333;font-weight:bold}}\n\
.tag-cnt{{font-weight:normal;opacity:.75}}\n\
.tag-all{{border-color:#34495e;color:#fff;background:#34495e;font-weight:bold}}\n\
.tag-unk-on{{border-color:#6b6bff;color:#20208f;background:rgba(107,107,255,.15);font-weight:bold}}\n\
{TAG_CSS}\n\
.grid{{display:flex;flex-wrap:wrap;align-items:flex-start;gap:0;padding:1px 0 0 1px}}\n\
.th{{display:inline-flex;flex-direction:column;justify-content:flex-end;align-self:flex-start;height:{card_h}px;width:{card_w}px;border:1px solid #8c96a0;margin:-1px 0 0 -1px;background:#cdd3da}}\n\
.th-tags{{margin-top:auto}}\n\
.th-link{{display:block;width:{ts}px;height:{ts}px;line-height:0;background:#1e2226;overflow:hidden}}\n\
.th-link img{{display:block;width:{ts}px;height:{ts}px;object-fit:contain}}\n\
.th-meta{{width:{ts}px;height:21px;display:flex;align-items:center;gap:3px;padding:2px 3px;background:#eef1f4;border-top:1px solid #9aa2ab;font-size:11px;line-height:15px}}\n\
.th-sz{{flex:0 0 auto;font-family:monospace;font-size:10px;color:#222;background:#dde2e8;padding:0 3px;border:1px solid #b5bcc4}}\n\
.th-fn{{flex:1 1 0;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:#111}}\n\
.th-dl{{flex:0 0 auto;display:inline-block;padding:0 4px;font-weight:bold;font-size:12px;line-height:14px;color:#002b66;background:#d2e0f0;border:1px solid #7a97b8;text-decoration:none}}\n\
.th-dl:hover{{background:#b5cde8;color:#000}}\n\
.th-tags{{width:{ts}px;display:flex;flex-wrap:wrap;align-items:center;gap:2px;padding:2px 3px;background:#e6eaee;border-top:1px solid #c2c8cf;min-height:19px}}\n\
.empty{{padding:16px;background:#fff;border:1px solid #8c96a0;margin:4px 0}}\n\
</style></head><body>",
        ts = ts,
        card_w = ts + 2,
        card_h = ts + 41
    );

    let _ = write!(
        html,
        "<div class=\"hdr\">\
<span class=\"hdr-title\">{esc_prefix}</span>\
<span class=\"hdr-info\">Filter: {filter_label} | Files: {total_files} | Showing: {}..{} | Page {current_page} of {total_pages}</span>\
</div>",
        if total_files == 0 { 0 } else { start_idx + 1 },
        end_idx
    );

    // Top pagination bar
    html.push_str(&pager_bar);

    if total_files == 0 {
        html.push_str(
            "<div class=\"empty\">No supported image or video files found in this directory (or in this list).</div>",
        );
    } else {
        html.push_str("<div class=\"grid\">");
        for &abs_idx in &visible[start_idx..end_idx] {
            let entry = &files[abs_idx];
            let esc_name = escape_html(&entry.name);
            let big_href = escape_html(&big_view_url(
                &loc.url_prefix,
                filter,
                current_page,
                abs_idx,
            ));
            let th_src = escape_html(&loc_url(&loc.url_prefix, &format!("th/{abs_idx}")));
            let orig_href = escape_html(&loc_url(&loc.url_prefix, &format!("original/{abs_idx}")));
            let size_txt = format_file_size_short(entry.size);

            // Tags of the lists this file belongs to (green chips), then the always
            // visible reserved `D` chip (red when active, pale pink when not).
            let mut tags_html = String::with_capacity(96);
            let d_active = lists.is_active(DELETE_LIST_NAME, &entry.name);
            for name in lists.active_lists_for(&entry.name) {
                if name == DELETE_LIST_NAME {
                    continue;
                }
                let href = toggle_url(
                    &loc.url_prefix,
                    &name,
                    abs_idx,
                    filter,
                    current_page,
                    None,
                );
                let hint = format!("Remove from list '{name}'");
                tags_html.push_str(&render_tag_link(&href, &name, true, &hint));
            }
            {
                let href = toggle_url(
                    &loc.url_prefix,
                    DELETE_LIST_NAME,
                    abs_idx,
                    filter,
                    current_page,
                    None,
                );
                let hint = if d_active {
                    "Remove from the delete list 'D'"
                } else {
                    "Add to the delete list 'D'"
                };
                tags_html.push_str(&render_tag_link(
                    &href,
                    DELETE_LIST_NAME,
                    d_active,
                    hint,
                ));
            }

            let _ = write!(
                html,
                "<div class=\"th\">\
<a class=\"th-link\" href=\"{big_href}\" title=\"#{abs_idx}: {esc_name}\">\
<img src=\"{th_src}\" width=\"{ts}\" height=\"{ts}\" alt=\"{esc_name}\" loading=\"lazy\">\
</a>\
<div class=\"th-meta\">\
<span class=\"th-sz\">{size_txt}</span>\
<span class=\"th-fn\" title=\"{esc_name}\">{esc_name}</span>\
<a class=\"th-dl\" href=\"{orig_href}\" download title=\"Download original: {esc_name}\">&#8595;</a>\
</div>\
<div class=\"th-tags\">{tags_html}</div>\
</div>"
            );
        }
        html.push_str("</div>");
    }

    // Bottom: list filter bar sits above the identical pagination bar
    html.push_str(&filter_bar);
    html.push_str(&pager_bar);

    html.push_str("</body></html>");
    html
}

/// Renders the Big Image HTML viewer page (`/<prefix>/big/<index>`):
/// - Top status bar left side: `Gallery` button followed immediately by the tag strip.
/// - Tag strip shows **all** known lists: green chips for the lists the file belongs to
///   (click removes the file from that list), grey chips otherwise (click adds it).
/// - Top status bar center: filename, position/count, original file size.
/// - Top status bar right side: `Full` button (opens full-size image in new tab) and `Download` button.
/// - Clicking the big image itself opens the same `Full` URL in a new tab.
pub fn render_big_viewer_page(
    loc: &LocationConfig,
    lists: &ListStore,
    files: &[FileEntry],
    sequence: &[usize],
    position: usize,
    filter: Option<&str>,
) -> String {
    let total = files.len();
    let index = sequence[position];
    let entry = &files[index];
    let esc_name = escape_html(&entry.name);
    let esc_prefix = escape_html(&loc.url_prefix);

    let per_page = loc.thumbpage.max(1);
    let gallery_page_num = (position / per_page) + 1;
    let back_href = escape_html(&gallery_url(&loc.url_prefix, filter, gallery_page_num));
    let img_src = escape_html(&loc_url(&loc.url_prefix, &format!("big_img/{index}")));
    let full_href = escape_html(&loc_url(&loc.url_prefix, &format!("full/{index}")));
    let orig_href = escape_html(&loc_url(&loc.url_prefix, &format!("original/{index}")));
    let size_txt = format_file_size_detailed(entry.size);

    let prev_href = if position > 0 {
        Some(escape_html(&big_view_url(
            &loc.url_prefix,
            filter,
            gallery_page_num,
            sequence[position - 1],
        )))
    } else {
        None
    };

    let next_href = if position + 1 < sequence.len() {
        Some(escape_html(&big_view_url(
            &loc.url_prefix,
            filter,
            gallery_page_num,
            sequence[position + 1],
        )))
    } else {
        None
    };

    // Tag strip: every known list is rendered, active ones in green, the rest in grey.
    let mut tags_html = String::with_capacity(128);
    for name in lists.list_names() {
        let active = lists.is_active(&name, &entry.name);
        let href = toggle_url(
            &loc.url_prefix,
            &name,
            index,
            filter,
            gallery_page_num,
            Some(position),
        );
        let hint = if active {
            format!("Remove this file from list '{name}'")
        } else {
            format!("Add this file to list '{name}'")
        };
        tags_html.push_str(&render_tag_link(&href, &name, active, &hint));
    }

    let filter_label = match filter {
        None => String::new(),
        Some(name) => format!(
            " <span class=\"bar-filter\">filter: {}</span>",
            escape_html(name)
        ),
    };

    let mut html = String::with_capacity(4096);
    let _ = write!(
        html,
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{esc_name} [{pos1}/{seq_len}] - {esc_prefix}</title>\
<style>\
*{{box-sizing:border-box}}\n\
body{{margin:0;padding:4px;font:12px/1.3 Tahoma,Verdana,Arial,sans-serif;background:#22262a;color:#e8ecef}}\n\
.bar{{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px;padding:4px 8px;background:#cfd6de;color:#111;border:1px solid #7f8891;margin-bottom:4px}}\n\
.bar-grp{{display:flex;flex-wrap:wrap;align-items:center;gap:4px}}\n\
.btn{{display:inline-block;padding:2px 8px;background:#eef2f6;border:1px solid #7f8891;color:#002b66;text-decoration:none;font-weight:bold;user-select:none}}\n\
a.btn:hover{{background:#fff;color:#000}}\n\
.btn-off{{background:#d7dde3;color:#7a828a;border-color:#9ea6ae;cursor:default}}\n\
.fn-box{{font-family:monospace;font-size:12px;word-break:break-all}}\n\
.bar-filter{{color:#3b4a5a;font-style:italic}}\n\
.tags-box{{display:flex;flex-wrap:wrap;align-items:center;gap:2px;padding:1px 0;max-width:100%}}\n\
{TAG_CSS}\n\
.stage{{text-align:center;padding:2px 0}}\n\
.img-wrap{{display:inline-block;line-height:0;border:1px solid #555c63;background:#111;cursor:zoom-in}}\n\
.big-img{{display:block;max-width:calc(100vw - 12px);max-height:calc(100vh - 48px);width:auto;height:auto}}\n\
</style></head><body>\
<div class=\"bar\">\
<div class=\"bar-grp\">\
<a id=\"lnk-back\" class=\"btn\" href=\"{back_href}\" title=\"Back to gallery page {gallery_page_num}\">&larr; Gallery (p. {gallery_page_num})</a>\
</div>\
<div class=\"bar-grp tags-box\" id=\"tags\">{tags_html}</div>\
<div class=\"bar-grp\">",
        pos1 = position + 1,
        seq_len = sequence.len()
    );

    if let Some(ref p_url) = prev_href {
        let _ = write!(
            html,
            "<a id=\"lnk-prev\" class=\"btn\" href=\"{p_url}\" title=\"Previous photo\">&#9664; Prev</a>"
        );
    } else {
        html.push_str("<span class=\"btn btn-off\" title=\"First photo\">&#9664; Prev</span>");
    }

    if let Some(ref n_url) = next_href {
        let _ = write!(
            html,
            "<a id=\"lnk-next\" class=\"btn\" href=\"{n_url}\" title=\"Next photo\">Next &#9654;</a>"
        );
    } else {
        html.push_str("<span class=\"btn btn-off\" title=\"Last photo\">Next &#9654;</span>");
    }

    let _ = write!(
        html,
        "</div>\
<div class=\"fn-box\"><strong>{esc_name}</strong> &nbsp; [{pos1} / {seq_len}, idx={index}]{filter_label} &nbsp; ({size_txt}) &nbsp; (all: {total})</div>\
<div class=\"bar-grp\">\
<a id=\"lnk-full\" class=\"btn\" href=\"{full_href}\" target=\"_blank\" rel=\"noopener\" title=\"Open full-resolution image in new tab\">Full</a>\
<a class=\"btn\" href=\"{orig_href}\" download title=\"Download original file\">&#8595; Download</a>\
</div>\
</div>\
<div class=\"stage\">\
<a class=\"img-wrap\" href=\"{full_href}\" target=\"_blank\" rel=\"noopener\" title=\"Open full-resolution image in new tab\">\
<img class=\"big-img\" src=\"{img_src}\" alt=\"{esc_name}\">\
</a>\
</div>\
<script>\
document.addEventListener('keydown',function(e){{\
if(e.key==='ArrowLeft'){{var p=document.getElementById('lnk-prev');if(p)location.href=p.href;}}\
else if(e.key==='ArrowRight'){{var n=document.getElementById('lnk-next');if(n)location.href=n.href;}}\
else if(e.key==='Escape'){{var b=document.getElementById('lnk-back');if(b)location.href=b.href;}}\
}});\
</script>\
</body></html>",
        pos1 = position + 1,
        seq_len = sequence.len()
    );

    html
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::config::OutputFormat;
    use crate::scanner::MediaKind;

    fn sample_loc() -> LocationConfig {
        LocationConfig {
            id: 0,
            url_prefix: "/section1".to_string(),
            dir_path: PathBuf::from("/tmp/section1path"),
            thumbsize: 300,
            bigsize: 1500,
            thumbpage: 50,
            jpeg_quality: 85,
            format: OutputFormat::Webp,
        }
    }

    fn empty_lists() -> ListStore {
        ListStore::load(
            &std::env::temp_dir().join("rps-html-test-nonexistent"),
            "/section1",
        )
    }

    fn lists_with(tag: &str, files: &[(&str, &str)]) -> ListStore {
        let dir = std::env::temp_dir().join(format!(
            "rps-html-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        for (list, content) in files {
            fs::write(dir.join(format!("LIST-{list}.txt")), content).unwrap();
        }
        ListStore::load(&dir, "/section1")
    }

    fn sample_files() -> Vec<FileEntry> {
        vec![
            FileEntry {
                name: "IMG_0001.JPG".into(),
                size: 1000,
                kind: MediaKind::Jpeg,
            },
            FileEntry {
                name: "IMG_0002.HEIC".into(),
                size: 2000,
                kind: MediaKind::Heif,
            },
            FileEntry {
                name: "IMG_0003.JPG".into(),
                size: 3000,
                kind: MediaKind::Jpeg,
            },
        ]
    }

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
    fn test_gallery_fixed_thumb_dimensions_and_english_ui() {
        let loc = sample_loc();
        let lists = empty_lists();
        let files = vec![FileEntry {
            name: "IMG_0001.HEIC".into(),
            size: 4_200_000,
            kind: MediaKind::Heif,
        }];
        let html = render_gallery_page(&loc, &lists, &files, None, 1);
        assert!(html.contains("<html lang=\"en\">"));
        assert!(html.contains("width=\"300\" height=\"300\""));
        assert!(html.contains("object-fit:contain"));
        assert!(!html.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)));
    }

    #[test]
    fn test_gallery_shows_green_tags_and_always_d_tag() {
        let loc = sample_loc();
        let lists = lists_with("g1", &[("N", "IMG_0001.JPG\n"), ("AA", "IMG_0002.HEIC\n")]);
        let files = sample_files();
        let html = render_gallery_page(&loc, &lists, &files, None, 1);

        // Green tag for list N on the first thumbnail, D chip on every thumbnail.
        assert!(html.contains(">N</a>"));
        assert!(html.contains(">AA</a>"));
        assert_eq!(html.matches(">D</a>").count(), 3);
        assert!(html.contains("class=\"tag tag-d-off\""));
        assert!(html.contains("href=\"/section1/tag/0?name=N\""));

        // Filter bar contains all lists plus the "unknown" pseudo list.
        assert!(html.contains("Lists:"));
        assert!(html.contains(">unknown"));
        assert!(html.contains("list=unknown"));
    }

    #[test]
    fn test_big_viewer_statusbar_and_full_link() {
        let loc = sample_loc();
        let lists = lists_with("g2", &[("N", "IMG_0002.HEIC\n"), ("AA", "IMG_0001.JPG\n"), ("empty", "")]);
        let files = sample_files();
        let sequence: Vec<usize> = (0..files.len()).collect();
        let html = render_big_viewer_page(&loc, &lists, &files, &sequence, 1, None);

        assert!(html.contains("id=\"lnk-back\""));
        assert!(html.contains("id=\"lnk-prev\" class=\"btn\" href=\"/section1/big/0\""));
        assert!(html.contains("id=\"lnk-next\" class=\"btn\" href=\"/section1/big/2\""));
        assert!(html.contains(
            "id=\"lnk-full\" class=\"btn\" href=\"/section1/full/1\" target=\"_blank\""
        ));
        assert!(html.contains("<a class=\"img-wrap\" href=\"/section1/full/1\" target=\"_blank\""));
        // Active list -> green tag that removes the file; D always shown as pale pink.
        assert!(html.contains("class=\"tag tag-on\" href=\"/section1/tag/1?name=N&amp;big=1\""));
        assert!(html.contains("class=\"tag tag-d-off\" href=\"/section1/tag/1?name=D&amp;big=1\""));
        // All other lists are present as grey (inactive) tags in the big view.
        assert!(html.contains("class=\"tag tag-off\" href=\"/section1/tag/1?name=empty&amp;big=1\""));
        assert!(!html.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)));
    }

    #[test]
    fn test_filtered_gallery_uses_global_indices() {
        let loc = sample_loc();
        let lists = lists_with("g3", &[("N", "IMG_0001.JPG\nIMG_0003.JPG\n")]);
        let files = sample_files();
        let html = render_gallery_page(&loc, &lists, &files, Some("N"), 1);
        assert!(html.contains("/section1/big/0?list=N"));
        assert!(html.contains("/section1/big/2?list=N"));
        assert!(html.contains("/section1/th/0"));
        assert!(!html.contains("/section1/th/1"));
        assert!(html.contains("Files: 2"));
    }

    #[test]
    fn test_unknown_filter_lists_only_untagged_files() {
        let loc = sample_loc();
        let lists = lists_with("g4", &[("N", "IMG_0001.JPG\n")]);
        let files = sample_files();
        let html = render_gallery_page(&loc, &lists, &files, Some("unknown"), 1);
        assert!(html.contains("Files: 2"));
        assert!(!html.contains("/section1/th/0"));
        assert!(html.contains("/section1/th/1"));
        assert!(html.contains("/section1/th/2"));
    }
}
