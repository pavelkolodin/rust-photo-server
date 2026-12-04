//! The three pages of the site: root index, thumbnail grid and big viewer.
//!
//! Every page is plain markup wrapped into the shared skeleton by
//! [`super::page_shell`]; all styling lives in `style.css`.
//!
//! The thumbnail grid and the big viewer are rendered here for the first request
//! and then updated in place by `gallery.js` / `viewer.js`: the fragments those
//! scripts replace (pager, list filter bar, header line, viewer buttons) are
//! produced by the same functions that render the page, so both stay identical.

use std::fmt::Write;

use super::components::{
    icon, render_list_filter_bar, render_pager_html, render_tag_link, render_viewer_back_link,
    render_viewer_next_link, render_viewer_prev_link, render_viewer_tags, ICON_DOWNLOAD,
    ICON_OPEN_IN_NEW,
};
use super::urls::{
    big_view_url, escape_html, format_file_size_detailed, format_file_size_short, gallery_url,
    loc_url, toggle_url,
};
use super::{page_shell, script_tag, COMMON_SCRIPT, GALLERY_SCRIPT, VIEWER_SCRIPT};
use crate::cache::CacheStats;
use crate::config::LocationConfig;
use crate::gallery::GalleryPage;
use crate::lists::{ListStore, DELETE_LIST_NAME};
use crate::scanner::FileEntry;

/// Shown inside the grid when the view contains no files at all.
const EMPTY_GALLERY_HTML: &str = "<div class=\"empty\">No supported image or video files found in this directory (or in this list).</div>";

/// Non-blocking error line used by the client scripts (`position: fixed`, so it
/// never takes part in the layout).
const TOAST_HTML: &str = "<div id=\"toast\" class=\"toast\" role=\"status\" hidden></div>";

/// Renders the root overview page (`/`) when `/` itself is not mapped as a gallery location.
pub fn render_root_index(locations: &[(LocationConfig, usize)], cache_stats: CacheStats) -> String {
    let mut body = String::with_capacity(2048);
    body.push_str(
        "<header class=\"hdr\">\
<span class=\"hdr-title\">rust-photo-server</span>\
<span class=\"hdr-info\">Gallery sections</span>\
</header>\
<main class=\"content\">\
<table class=\"sections\">\
<thead><tr><th>Section (URL)</th><th>Files in RAM</th><th>Thumb / Big</th><th>Per Page</th></tr></thead>\
<tbody>",
    );

    for (loc, count) in locations {
        let esc_prefix = escape_html(&loc.url_prefix);
        let _ = write!(
            body,
            "<tr><td><a href=\"{esc_prefix}\">{esc_prefix}</a></td><td>{count}</td><td>{}px / {}px</td><td>{}</td></tr>",
            loc.thumbsize, loc.bigsize, loc.thumbpage
        );
    }

    let _ = write!(
        body,
        "</tbody></table>\
<div class=\"stat\">LRU memcache: {} / {} ({} blobs, hits: {}, misses: {}, evictions: {})</div>\
</main>",
        format_file_size_detailed(cache_stats.used_bytes as u64),
        format_file_size_detailed(cache_stats.max_bytes as u64),
        cache_stats.entries,
        cache_stats.hits,
        cache_stats.misses,
        cache_stats.evictions,
    );

    page_shell("rust-photo-server", "page-root", "", &body)
}

/// Contents of the header status line of the gallery (`Filter: … · Files: … ·
/// Showing: … · Page … of …`). Also sent as JSON after every XHR.
pub(crate) fn render_gallery_info(
    filter: Option<&str>,
    total: usize,
    first: usize,
    end: usize,
    page: usize,
    total_pages: usize,
) -> String {
    let filter_label = match filter {
        None => "all files".to_string(),
        Some(name) => format!("list: {}", escape_html(name)),
    };
    format!(
        "Filter: {filter_label} &middot; Files: {total} &middot; Showing: {first}..{end} &middot; Page {page} of {total_pages}"
    )
}

/// `<title>` of a gallery page.
pub(crate) fn render_gallery_title(prefix: &str, page: usize, total_pages: usize) -> String {
    format!("{prefix} [page {page}/{total_pages}] - rust-photo-server")
}

/// Renders a gallery thumbnail grid page with fixed-size thumbnail slots (preventing layout
/// shift) and identical top and bottom pagination bars.
///
/// The bottom status area carries the list filter bar (all known lists + `unknown`); each
/// thumbnail shows the tags of the lists the file belongs to plus the always-visible `D` tag.
///
/// The grid element carries the state `gallery.js` starts from (`data-*` attributes) and
/// the page includes that script, so from here on pagination, list filters and tag
/// toggles update the page in place instead of reloading it. Without JavaScript every
/// link still leads to a server-rendered page.
pub fn render_gallery_page(
    loc: &LocationConfig,
    lists: &ListStore,
    files: &[FileEntry],
    filter: Option<&str>,
    requested_page: usize,
) -> String {
    let page = GalleryPage::new(lists, files, filter, requested_page, loc.thumbpage);
    let filter = page.filter.as_deref();

    let esc_prefix = escape_html(&loc.url_prefix);
    let ts = loc.thumbsize;
    let dl_icon = icon(ICON_DOWNLOAD);

    let mut body = String::with_capacity(4096 + page.indices.len() * 460);

    let _ = write!(
        body,
        "<header class=\"hdr\">\
<span class=\"hdr-title\">{esc_prefix}</span>\
<span class=\"hdr-info\">{}</span>\
</header>\
<main class=\"content\">",
        render_gallery_info(
            filter,
            page.total,
            page.first(),
            page.end,
            page.page,
            page.total_pages
        ),
    );

    // Top pagination bar
    body.push_str(&render_pager_html(
        &loc.url_prefix,
        filter,
        page.page,
        page.total_pages,
    ));

    // The grid is always present, even when the view is empty: the client script
    // keeps its height while the set of thumbnails is being replaced.
    // The thumbnail size is the only dynamic style value; it is passed to the
    // stylesheet as the `--ts` custom property.
    let _ = write!(
        body,
        "<div class=\"grid\" id=\"grid\" style=\"--ts:{ts}px\" data-prefix=\"{esc_prefix}\" \
data-api=\"{}\" data-ts=\"{ts}\" data-per-page=\"{}\" data-page=\"{}\" data-filter=\"{}\" \
data-total=\"{}\" data-total-pages=\"{}\">",
        escape_html(&loc_url(&loc.url_prefix, "api/items")),
        page.per_page,
        page.page,
        escape_html(filter.unwrap_or("")),
        page.total,
        page.total_pages,
    );

    if page.total == 0 {
        body.push_str(EMPTY_GALLERY_HTML);
    } else {
        for &abs_idx in &page.indices {
            let entry = &files[abs_idx];
            let esc_name = escape_html(&entry.name);
            let big_href = escape_html(&big_view_url(
                &loc.url_prefix,
                filter,
                page.page,
                abs_idx,
            ));
            let th_src = escape_html(&loc_url(&loc.url_prefix, &format!("th/{abs_idx}")));
            let orig_href = escape_html(&loc_url(&loc.url_prefix, &format!("original/{abs_idx}")));
            let size_txt = format_file_size_short(entry.size);

            // Tags of the lists this file belongs to (selected chips), then the always
            // visible reserved `D` chip (red when active, outlined when not).
            let mut tags_html = String::with_capacity(96);
            let d_active = lists.is_active(DELETE_LIST_NAME, &entry.name);
            for name in lists.active_lists_for(&entry.name) {
                if name == DELETE_LIST_NAME {
                    continue;
                }
                let href = toggle_url(&loc.url_prefix, &name, abs_idx, filter, page.page, None);
                let hint = format!("Remove from list '{name}'");
                tags_html.push_str(&render_tag_link(&href, &name, true, &hint));
            }
            {
                let href = toggle_url(
                    &loc.url_prefix,
                    DELETE_LIST_NAME,
                    abs_idx,
                    filter,
                    page.page,
                    None,
                );
                let hint = if d_active {
                    "Remove from the delete list 'D'"
                } else {
                    "Add to the delete list 'D'"
                };
                tags_html.push_str(&render_tag_link(&href, DELETE_LIST_NAME, d_active, hint));
            }

            let _ = write!(
                body,
                "<div class=\"th\" data-id=\"{abs_idx}\">\
<a class=\"th-link\" href=\"{big_href}\" title=\"#{abs_idx}: {esc_name}\">\
<img src=\"{th_src}\" width=\"{ts}\" height=\"{ts}\" alt=\"{esc_name}\" loading=\"lazy\">\
</a>\
<div class=\"th-meta\">\
<span class=\"th-sz\">{size_txt}</span>\
<span class=\"th-fn\" title=\"{esc_name}\">{esc_name}</span>\
<a class=\"th-dl\" href=\"{orig_href}\" download title=\"Download original: {esc_name}\">{dl_icon}</a>\
</div>\
<div class=\"th-tags\">{tags_html}</div>\
</div>"
            );
        }
    }
    body.push_str("</div>");

    // Bottom: list filter bar sits above the identical pagination bar
    body.push_str(&render_list_filter_bar(loc, lists, files, filter));
    body.push_str(&render_pager_html(
        &loc.url_prefix,
        filter,
        page.page,
        page.total_pages,
    ));
    body.push_str("</main>");

    // Download icon reused by gallery.js when it builds a thumbnail card, the
    // error line, and the scripts themselves.
    let _ = write!(
        body,
        "<template id=\"ico-download\">{dl_icon}</template>{TOAST_HTML}{}{}",
        script_tag(COMMON_SCRIPT),
        script_tag(GALLERY_SCRIPT),
    );

    let title = render_gallery_title(&loc.url_prefix, page.page, page.total_pages);
    page_shell(&title, "page-gallery", "", &body)
}

/// Everything the big viewer shows about the file currently on screen.
///
/// The page is rendered from this model, and the very same model is sent as JSON
/// when a tag toggle makes the next file of the sequence take the place of the
/// current one (`viewer.js` then swaps the image, the buttons and the tag strip
/// without reloading the page).
#[derive(Debug, Clone)]
pub struct BigViewerModel {
    pub index: usize,
    /// Position of the file in the navigation sequence.
    pub position: usize,
    pub sequence_len: usize,
    /// Gallery page the `Gallery` button returns to.
    pub page: usize,
    pub name: String,
    /// Status line in the left control panel (already escaped markup).
    pub meta_html: String,
    pub title: String,
    /// URL of this very page (`/big/<index>?list=…&page=…`).
    pub self_url: String,
    pub img_url: String,
    pub full_url: String,
    pub orig_url: String,
    /// Markup of the `Gallery` / `Prev` / `Next` buttons.
    pub back_html: String,
    pub prev_html: String,
    pub next_html: String,
    /// Tag chips: every known list with its membership state for this file.
    pub lists: Vec<(String, bool)>,
}

/// Builds the model of the big viewer for `sequence[position]`.
pub fn build_big_viewer_model(
    loc: &LocationConfig,
    lists: &ListStore,
    files: &[FileEntry],
    sequence: &[usize],
    position: usize,
    filter: Option<&str>,
) -> BigViewerModel {
    let total = files.len();
    let index = sequence[position];
    let entry = &files[index];

    let per_page = loc.thumbpage.max(1);
    let page = (position / per_page) + 1;

    let prev_href = if position > 0 {
        Some(big_view_url(
            &loc.url_prefix,
            filter,
            page,
            sequence[position - 1],
        ))
    } else {
        None
    };
    let next_href = if position + 1 < sequence.len() {
        Some(big_view_url(
            &loc.url_prefix,
            filter,
            page,
            sequence[position + 1],
        ))
    } else {
        None
    };

    let filter_label = match filter {
        None => String::new(),
        Some(name) => format!(
            " &middot; <span class=\"bar-filter\">filter: {}</span>",
            escape_html(name)
        ),
    };
    let meta_html = format!(
        "{pos1} / {seq_len} &middot; idx {index} &middot; {size_txt} &middot; all {total}{filter_label}",
        pos1 = position + 1,
        seq_len = sequence.len(),
        size_txt = format_file_size_detailed(entry.size),
    );

    BigViewerModel {
        index,
        position,
        sequence_len: sequence.len(),
        page,
        name: entry.name.to_string(),
        meta_html,
        title: format!(
            "{} [{}/{}] - {}",
            entry.name,
            position + 1,
            sequence.len(),
            loc.url_prefix
        ),
        self_url: big_view_url(&loc.url_prefix, filter, page, index),
        img_url: loc_url(&loc.url_prefix, &format!("big_img/{index}")),
        full_url: loc_url(&loc.url_prefix, &format!("full/{index}")),
        orig_url: loc_url(&loc.url_prefix, &format!("original/{index}")),
        back_html: render_viewer_back_link(&gallery_url(&loc.url_prefix, filter, page), page),
        prev_html: render_viewer_prev_link(prev_href.as_deref()),
        next_html: render_viewer_next_link(next_href.as_deref()),
        lists: lists.states_for(&entry.name),
    }
}

/// Renders the Big Image HTML viewer page (`/<prefix>/big/<index>`):
/// - The two former top horizontal bars (app bar + toolbar) are merged into a
///   single vertical control panel on the left, fixed at 20% of the viewport
///   width (`flex: 0 0 20%` in `style.css`). Top to bottom it holds, all at
///   full panel width and in fixed slots: `Gallery`, `Prev`, `Next`, `Full`
///   (opens the full-size image in a new tab), `Download`, the filename
///   (a fixed-width field exactly 5 text lines tall, wrapped letter-by-letter
///   with `word-break: break-all` and clipped after 5 lines), the status line
///   (position/count, original file size; exactly 3 lines tall) and the tag
///   strip, which takes the remaining panel height and scrolls inside the
///   panel. Nothing in the panel can change its width or move another
///   control, whatever the filename or list names are.
/// - The tag strip shows **all** known lists: selected chips for the lists
///   the file belongs to (click removes the file from that list), outlined
///   chips otherwise (click adds it).
/// - The photo stage takes the remaining 80% of the width and the full
///   viewport height with zero padding/margin; the image is constrained by
///   `max-width/max-height: 100%` of the stage, so its longest side always
///   touches the stage edge (no white fields, frames or shadows around it).
/// - Clicking the big image itself opens the same `Full` URL in a new tab.
/// - Keyboard: `←` / `→` flip through the sequence, `Esc` returns to the gallery.
///
/// With JavaScript enabled a click on a tag chip toggles the list membership via XHR and
/// repaints the strip in place; if the file leaves the filtered sequence being viewed, the
/// next file of the sequence is shown instead, again without reloading the page.
pub fn render_big_viewer_page(
    loc: &LocationConfig,
    lists: &ListStore,
    files: &[FileEntry],
    sequence: &[usize],
    position: usize,
    filter: Option<&str>,
) -> String {
    let m = build_big_viewer_model(loc, lists, files, sequence, position, filter);
    let tags_html = render_viewer_tags(
        &loc.url_prefix,
        m.index,
        m.position,
        m.page,
        filter,
        &m.lists,
    );
    let esc_name = escape_html(&m.name);
    let esc_full = escape_html(&m.full_url);
    let esc_img = escape_html(&m.img_url);

    // State viewer.js starts from.
    let body_attrs = format!(
        " data-prefix=\"{}\" data-filter=\"{}\" data-index=\"{}\" data-position=\"{}\" data-page=\"{}\"",
        escape_html(&loc.url_prefix),
        escape_html(filter.unwrap_or("")),
        m.index,
        m.position,
        m.page,
    );

    let mut body = String::with_capacity(4096);
    let _ = write!(
        body,
        "<div class=\"viewer-layout\">\
<aside class=\"viewer-panel\">\
{}\
{}\
{}\
<a id=\"lnk-full\" class=\"btn\" href=\"{esc_full}\" target=\"_blank\" rel=\"noopener\" title=\"Open full-resolution image in new tab\">{}Full</a>\
<a id=\"lnk-dl\" class=\"btn\" href=\"{}\" download title=\"Download original file\">{}Download</a>\
<div class=\"fn-box\" title=\"{esc_name}\"><strong>{esc_name}</strong></div>\
<div class=\"fn-meta\">{}</div>\
<div class=\"tags-box\" id=\"tags\">{tags_html}</div>\
</aside>\
<main class=\"stage\">\
<a class=\"img-wrap\" href=\"{esc_full}\" target=\"_blank\" rel=\"noopener\" title=\"Open full-resolution image in new tab\">\
<img class=\"big-img\" src=\"{esc_img}\" alt=\"{esc_name}\">\
</a>\
</main>\
</div>\
{TOAST_HTML}{}{}",
        m.back_html,
        m.prev_html,
        m.next_html,
        icon(ICON_OPEN_IN_NEW),
        escape_html(&m.orig_url),
        icon(ICON_DOWNLOAD),
        m.meta_html,
        script_tag(COMMON_SCRIPT),
        script_tag(VIEWER_SCRIPT),
    );

    page_shell(&m.title, "page-viewer", &body_attrs, &body)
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
            FileEntry::new("IMG_0001.JPG".into(), 1000, MediaKind::Jpeg),
            FileEntry::new("IMG_0002.HEIC".into(), 2000, MediaKind::Heif),
            FileEntry::new("IMG_0003.JPG".into(), 3000, MediaKind::Jpeg),
        ]
    }

    fn sample_stats() -> CacheStats {
        CacheStats {
            used_bytes: 1024,
            max_bytes: 4096,
            entries: 3,
            hits: 7,
            misses: 2,
            evictions: 1,
        }
    }

    #[test]
    fn test_gallery_fixed_thumb_dimensions_and_english_ui() {
        let loc = sample_loc();
        let lists = empty_lists();
        let files = vec![FileEntry::new("IMG_0001.HEIC".into(), 4_200_000, MediaKind::Heif)];
        let html = render_gallery_page(&loc, &lists, &files, None, 1);
        assert!(html.contains("<html lang=\"en\">"));
        assert!(html.contains("width=\"300\" height=\"300\""));
        assert!(html.contains("object-fit:contain"));
        assert!(html.contains("class=\"grid\" id=\"grid\" style=\"--ts:300px\""));
        assert!(!html.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)));
    }

    #[test]
    fn test_gallery_shows_green_tags_and_always_d_tag() {
        let loc = sample_loc();
        let lists = lists_with("g1", &[("N", "IMG_0001.JPG\n"), ("AA", "IMG_0002.HEIC\n")]);
        let files = sample_files();
        let html = render_gallery_page(&loc, &lists, &files, None, 1);

        // Selected tag for list N on the first thumbnail, D chip on every thumbnail.
        assert!(html.contains(">N</a>"));
        assert!(html.contains(">AA</a>"));
        assert_eq!(html.matches(">D</a>").count(), 3);
        assert!(html.contains("class=\"tag tag-d-off\" data-name=\"D\""));
        assert!(html.contains("href=\"/section1/tag/0?name=N\""));

        // Filter bar contains all lists plus the "unknown" pseudo list.
        assert!(html.contains("Lists:"));
        assert!(html.contains(">unknown"));
        assert!(html.contains("list=unknown"));
    }

    #[test]
    fn test_gallery_carries_state_and_script_for_the_client() {
        let loc = sample_loc();
        let lists = lists_with("g6", &[("N", "IMG_0002.HEIC\n")]);
        let files = sample_files();
        let html = render_gallery_page(&loc, &lists, &files, Some("N"), 1);

        // What gallery.js reads on startup.
        assert!(html.contains("data-prefix=\"/section1\""));
        assert!(html.contains("data-api=\"/section1/api/items\""));
        assert!(html.contains("data-ts=\"300\""));
        assert!(html.contains("data-per-page=\"50\""));
        assert!(html.contains("data-page=\"1\""));
        assert!(html.contains("data-filter=\"N\""));
        assert!(html.contains("data-total=\"1\""));
        assert!(html.contains("data-total-pages=\"1\""));
        // Cards and chips are identifiable without parsing the markup.
        assert!(html.contains("<div class=\"th\" data-id=\"1\">"));
        assert!(html.contains("data-name=\"D\" href=\"/section1/tag/1?name=D&amp;list=N\""));
        // Pager buttons and filter chips carry their target.
        assert!(html.contains("data-filter=\"N\" href=\"/section1?list=N\""));
        assert!(html.contains("data-filter=\"unknown\""));
        // The page ships the scripts, the reusable icon and the error line.
        assert!(html.contains("<template id=\"ico-download\">"));
        assert!(html.contains("<div id=\"toast\""));
        assert_eq!(html.matches("<script>").count(), 2);
        assert!(html.contains("data-page=\"1\"") || html.contains("pg-cur"));

        // An unfiltered view has an empty data-filter (the client reads it as null).
        let all = render_gallery_page(&loc, &lists, &files, None, 1);
        assert!(all.contains("data-filter=\"\""));
        assert!(all.contains("data-total=\"3\""));
    }

    #[test]
    fn test_gallery_empty_view_keeps_the_grid_element() {
        let loc = sample_loc();
        let lists = lists_with("g7", &[("N", "IMG_0001.JPG\nIMG_0002.HEIC\nIMG_0003.JPG\n")]);
        let files = sample_files();
        let html = render_gallery_page(&loc, &lists, &files, Some("missing"), 3);
        assert!(html.contains("data-total=\"0\""));
        assert!(html.contains("data-total-pages=\"1\""));
        assert!(html.contains("data-page=\"1\""));
        assert!(html.contains("<div class=\"grid\" id=\"grid\""));
        assert!(html.contains("<div class=\"empty\">No supported image or video files"));
        assert!(!html.contains("class=\"th\""));
    }

    #[test]
    fn test_gallery_info_escapes_filter_name() {
        assert_eq!(
            render_gallery_info(None, 10, 1, 10, 1, 1),
            "Filter: all files &middot; Files: 10 &middot; Showing: 1..10 &middot; Page 1 of 1"
        );
        let info = render_gallery_info(Some("<b>&x"), 0, 0, 0, 1, 1);
        assert!(info.contains("list: &lt;b&gt;&amp;x"));
        assert!(!info.contains("<b>"));
        assert_eq!(
            render_gallery_title("/s1", 2, 7),
            "/s1 [page 2/7] - rust-photo-server"
        );
    }

    #[test]
    fn test_big_viewer_statusbar_and_full_link() {
        let loc = sample_loc();
        let lists = lists_with(
            "g2",
            &[
                ("N", "IMG_0002.HEIC\n"),
                ("AA", "IMG_0001.JPG\n"),
                ("empty", ""),
            ],
        );
        let files = sample_files();
        let sequence: Vec<usize> = (0..files.len()).collect();
        let html = render_big_viewer_page(&loc, &lists, &files, &sequence, 1, None);

        assert!(html.contains("id=\"lnk-back\""));
        assert!(html.contains("id=\"lnk-prev\" class=\"btn\" href=\"/section1/big/0\""));
        assert!(html.contains("id=\"lnk-next\" class=\"btn\" href=\"/section1/big/2\""));
        assert!(html.contains("id=\"lnk-full\" class=\"btn\" href=\"/section1/full/1\" target=\"_blank\""));
        assert!(html.contains("<a class=\"img-wrap\" href=\"/section1/full/1\" target=\"_blank\""));
        // Active list -> selected tag that removes the file; D always shown as outlined.
        assert!(html.contains("class=\"tag tag-on\" data-name=\"N\" href=\"/section1/tag/1?name=N&amp;big=1\""));
        assert!(html.contains("class=\"tag tag-d-off\" data-name=\"D\" href=\"/section1/tag/1?name=D&amp;big=1\""));
        // All other lists are present as outlined (inactive) tags in the big view.
        assert!(html
            .contains("class=\"tag tag-off\" data-name=\"empty\" href=\"/section1/tag/1?name=empty&amp;big=1\""));
        assert!(!html.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)));
    }

    #[test]
    fn test_big_viewer_left_panel_layout() {
        let loc = sample_loc();
        let lists = lists_with("g9", &[("N", "IMG_0002.HEIC\n")]);
        let files = sample_files();
        let sequence: Vec<usize> = (0..files.len()).collect();
        let html = render_big_viewer_page(&loc, &lists, &files, &sequence, 1, None);

        // The two former top bars are gone; everything lives in one left
        // panel next to the photo stage.
        assert!(!html.contains("<header class=\"bar\">"));
        assert!(!html.contains("class=\"subbar\""));
        assert!(!html.contains("class=\"bar-grp\""));
        assert!(html.contains("<div class=\"viewer-layout\">"));
        assert!(html.contains("<aside class=\"viewer-panel\">"));
        assert!(html.contains("<main class=\"stage\">"));
        // Panel order: buttons, then filename, status line and tag strip.
        let panel = html.find("<aside class=\"viewer-panel\">").unwrap();
        let back = html.find("id=\"lnk-back\"").unwrap();
        let prev = html.find("id=\"lnk-prev\"").unwrap();
        let next = html.find("id=\"lnk-next\"").unwrap();
        let full = html.find("id=\"lnk-full\"").unwrap();
        let dl = html.find("id=\"lnk-dl\"").unwrap();
        let fname = html.find("class=\"fn-box\"").unwrap();
        let meta = html.find("class=\"fn-meta\"").unwrap();
        let tags = html.find("id=\"tags\"").unwrap();
        let stage = html.find("<main class=\"stage\">").unwrap();
        assert!(panel < back && back < prev && prev < next && next < full);
        assert!(full < dl && dl < fname && fname < meta && meta < tags);
        assert!(tags < stage);
        // The filename field carries the full name for the tooltip when it
        // is clipped after 5 lines, and viewer.js still finds its elements.
        assert!(html.contains("<div class=\"fn-box\" title=\"IMG_0002.HEIC\"><strong>IMG_0002.HEIC</strong></div>"));
        assert!(html.contains("<div class=\"fn-meta\">"));
        assert!(html.contains("<div class=\"tags-box\" id=\"tags\">"));
        // The stylesheet fixes the panel at 20% and the filename at 5 lines.
        assert!(html.contains(".viewer-panel"));
        assert!(html.contains("flex: 0 0 20%"));
        assert!(html.contains("height: 7em; /* 5 lines * 1.4 */"));
        assert!(html.contains("word-break: break-all"));
        assert!(html.contains("overflow-wrap: anywhere"));
        // The photo fills the stage: no padding/margin/frame around it.
        assert!(html.contains(".big-img"));
        assert!(html.contains("max-width: 100%"));
        assert!(html.contains("max-height: 100%"));
    }

    #[test]
    fn test_big_viewer_model_matches_the_page_and_the_json() {
        let loc = sample_loc();
        let lists = lists_with("g8", &[("N", "IMG_0001.JPG\nIMG_0003.JPG\n")]);
        let files = sample_files();
        // The filtered sequence: only the files of list N.
        let sequence = vec![0, 2];
        let model = build_big_viewer_model(&loc, &lists, &files, &sequence, 0, Some("N"));

        assert_eq!((model.index, model.position, model.sequence_len), (0, 0, 2));
        assert_eq!(model.page, 1);
        assert_eq!(model.self_url, "/section1/big/0?list=N");
        assert_eq!(model.img_url, "/section1/big_img/0");
        assert_eq!(model.full_url, "/section1/full/0");
        assert_eq!(model.orig_url, "/section1/original/0");
        assert!(model.prev_html.contains("id=\"lnk-prev\" class=\"btn btn-off\""));
        assert!(model.next_html.contains("href=\"/section1/big/2?list=N\""));
        assert!(model.back_html.contains("href=\"/section1?list=N\""));
        assert!(model.meta_html.contains("1 / 2 &middot; idx 0 &middot; 1000 B &middot; all 3"));
        assert!(model.meta_html.contains("filter: N"));
        assert_eq!(
            model.lists,
            vec![
                ("D".to_string(), false),
                ("N".to_string(), true)
            ]
        );

        // The page is rendered from the very same model, and carries the state
        // viewer.js needs to rebuild the tag strip.
        let html = render_big_viewer_page(&loc, &lists, &files, &sequence, 0, Some("N"));
        assert!(html.contains(&model.prev_html));
        assert!(html.contains(&model.next_html));
        assert!(html.contains(&model.back_html));
        assert!(html.contains(&model.meta_html));
        assert!(html.contains("data-prefix=\"/section1\" data-filter=\"N\" data-index=\"0\" data-position=\"0\" data-page=\"1\""));
        assert!(html.contains("<img class=\"big-img\" src=\"/section1/big_img/0\" alt=\"IMG_0001.JPG\">"));
        assert_eq!(html.matches("<script>").count(), 2);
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

    #[test]
    fn test_root_index_lists_sections_and_cache_stats() {
        let loc = sample_loc();
        let html = render_root_index(&[(loc, 123)], sample_stats());
        assert!(html.contains("<a href=\"/section1\">/section1</a>"));
        assert!(html.contains("<td>123</td>"));
        assert!(html.contains("300px / 1500px"));
        assert!(html
            .contains("LRU memcache: 1.0 KB / 4.0 KB (3 blobs, hits: 7, misses: 2, evictions: 1)"));
    }

    #[test]
    fn test_all_pages_are_self_contained() {
        // One inlined stylesheet, no external stylesheets/scripts/fonts/images.
        let loc = sample_loc();
        let lists = lists_with("g5", &[("N", "IMG_0001.JPG\n")]);
        let files = sample_files();
        let sequence: Vec<usize> = (0..files.len()).collect();
        let pages = [
            render_root_index(&[(loc.clone(), 3)], sample_stats()),
            render_gallery_page(&loc, &lists, &files, None, 1),
            render_big_viewer_page(&loc, &lists, &files, &sequence, 0, None),
        ];
        for html in pages.iter() {
            assert_eq!(html.matches("<style>").count(), 1);
            assert!(!html.contains("<link"));
            assert!(!html.contains("http://") && !html.contains("https://"));
            assert!(!html.contains("url(") && !html.contains("@import"));
        }
    }
}
