//! The three pages of the site: root index, thumbnail grid and big viewer.
//!
//! Every page is plain markup wrapped into the shared skeleton by
//! [`super::page_shell`]; all styling lives in `style.css`.

use std::fmt::Write;

use super::components::{
    icon, render_list_filter_bar, render_pager_html, render_tag_link, ICON_BACK, ICON_CHEVRON_LEFT,
    ICON_CHEVRON_RIGHT, ICON_DOWNLOAD, ICON_OPEN_IN_NEW,
};
use super::urls::{
    big_view_url, escape_html, format_file_size_detailed, format_file_size_short, gallery_url,
    loc_url, toggle_url, view_indices,
};
use super::{page_shell, VIEWER_SCRIPT};
use crate::cache::CacheStats;
use crate::config::LocationConfig;
use crate::lists::{ListStore, DELETE_LIST_NAME};
use crate::scanner::FileEntry;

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

    page_shell("rust-photo-server", "page-root", &body)
}

/// Renders a gallery thumbnail grid page with fixed-size thumbnail slots (preventing layout
/// shift) and identical top and bottom pagination bars.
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
        total_files.div_ceil(per_page)
    };
    let current_page = requested_page.clamp(1, total_pages);

    let start_idx = (current_page - 1) * per_page;
    let end_idx = (start_idx + per_page).min(total_files);

    let esc_prefix = escape_html(&loc.url_prefix);
    let pager_bar = render_pager_html(&loc.url_prefix, filter, current_page, total_pages);
    let filter_bar = render_list_filter_bar(loc, lists, files, filter);
    let ts = loc.thumbsize;
    let dl_icon = icon(ICON_DOWNLOAD);

    let filter_label = match filter {
        None => "all files".to_string(),
        Some(name) => format!("list: {name}"),
    };

    let mut body = String::with_capacity(4096 + (end_idx.saturating_sub(start_idx)) * 420);

    let _ = write!(
        body,
        "<header class=\"hdr\">\
<span class=\"hdr-title\">{esc_prefix}</span>\
<span class=\"hdr-info\">Filter: {filter_label} &middot; Files: {total_files} &middot; \
Showing: {first}..{end_idx} &middot; Page {current_page} of {total_pages}</span>\
</header>\
<main class=\"content\">",
        first = if total_files == 0 { 0 } else { start_idx + 1 },
    );

    // Top pagination bar
    body.push_str(&pager_bar);

    if total_files == 0 {
        body.push_str(
            "<div class=\"empty\">No supported image or video files found in this directory (or in this list).</div>",
        );
    } else {
        // The thumbnail size is the only dynamic style value; it is passed to the
        // stylesheet as the `--ts` custom property.
        let _ = write!(body, "<div class=\"grid\" style=\"--ts:{ts}px\">");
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

            // Tags of the lists this file belongs to (selected chips), then the always
            // visible reserved `D` chip (red when active, outlined when not).
            let mut tags_html = String::with_capacity(96);
            let d_active = lists.is_active(DELETE_LIST_NAME, &entry.name);
            for name in lists.active_lists_for(&entry.name) {
                if name == DELETE_LIST_NAME {
                    continue;
                }
                let href = toggle_url(&loc.url_prefix, &name, abs_idx, filter, current_page, None);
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
                tags_html.push_str(&render_tag_link(&href, DELETE_LIST_NAME, d_active, hint));
            }

            let _ = write!(
                body,
                "<div class=\"th\">\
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
        body.push_str("</div>");
    }

    // Bottom: list filter bar sits above the identical pagination bar
    body.push_str(&filter_bar);
    body.push_str(&pager_bar);
    body.push_str("</main>");

    let title = format!(
        "{} [page {current_page}/{total_pages}] - rust-photo-server",
        loc.url_prefix
    );
    page_shell(&title, "page-gallery", &body)
}

/// Renders the Big Image HTML viewer page (`/<prefix>/big/<index>`):
/// - App bar left: `Gallery` button; center: `Prev` / `Next`; right: `Full` (opens the
///   full-size image in a new tab) and `Download`.
/// - Toolbar under the app bar: filename, position/count, original file size on the left;
///   the tag strip on the right. The tag strip shows **all** known lists: selected chips for
///   the lists the file belongs to (click removes the file from that list), outlined chips
///   otherwise (click adds it).
/// - Clicking the big image itself opens the same `Full` URL in a new tab.
/// - Keyboard: `←` / `→` flip through the sequence, `Esc` returns to the gallery.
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

    // Tag strip: every known list is rendered, active ones as selected chips, the rest as
    // outlined chips.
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
            " &middot; <span class=\"bar-filter\">filter: {}</span>",
            escape_html(name)
        ),
    };

    let prev_icon = icon(ICON_CHEVRON_LEFT);
    let next_icon = icon(ICON_CHEVRON_RIGHT);

    let mut body = String::with_capacity(4096);
    let _ = write!(
        body,
        "<header class=\"bar\">\
<div class=\"bar-grp\">\
<a id=\"lnk-back\" class=\"btn\" href=\"{back_href}\" title=\"Back to gallery page {gallery_page_num}\">{back_icon}Gallery (p. {gallery_page_num})</a>\
</div>\
<div class=\"bar-grp\">",
        back_icon = icon(ICON_BACK),
    );

    if let Some(ref p_url) = prev_href {
        let _ = write!(
            body,
            "<a id=\"lnk-prev\" class=\"btn\" href=\"{p_url}\" title=\"Previous photo\">{prev_icon}Prev</a>"
        );
    } else {
        let _ = write!(
            body,
            "<span class=\"btn btn-off\" title=\"First photo\">{prev_icon}Prev</span>"
        );
    }

    if let Some(ref n_url) = next_href {
        let _ = write!(
            body,
            "<a id=\"lnk-next\" class=\"btn\" href=\"{n_url}\" title=\"Next photo\">Next{next_icon}</a>"
        );
    } else {
        let _ = write!(
            body,
            "<span class=\"btn btn-off\" title=\"Last photo\">Next{next_icon}</span>"
        );
    }

    let _ = write!(
        body,
        "</div>\
<div class=\"bar-grp\">\
<a id=\"lnk-full\" class=\"btn\" href=\"{full_href}\" target=\"_blank\" rel=\"noopener\" title=\"Open full-resolution image in new tab\">{open_icon}Full</a>\
<a class=\"btn\" href=\"{orig_href}\" download title=\"Download original file\">{dl_icon}Download</a>\
</div>\
</header>\
<div class=\"subbar\">\
<div class=\"fn-box\"><strong>{esc_name}</strong><span class=\"fn-meta\">{pos1} / {seq_len} &middot; idx {index} &middot; {size_txt} &middot; all {total}{filter_label}</span></div>\
<div class=\"tags-box\" id=\"tags\">{tags_html}</div>\
</div>\
<main class=\"stage\">\
<a class=\"img-wrap\" href=\"{full_href}\" target=\"_blank\" rel=\"noopener\" title=\"Open full-resolution image in new tab\">\
<img class=\"big-img\" src=\"{img_src}\" alt=\"{esc_name}\">\
</a>\
</main>\
<script>\n{VIEWER_SCRIPT}</script>",
        pos1 = position + 1,
        seq_len = sequence.len(),
        open_icon = icon(ICON_OPEN_IN_NEW),
        dl_icon = icon(ICON_DOWNLOAD),
    );

    let title = format!(
        "{} [{}/{}] - {}",
        entry.name,
        position + 1,
        sequence.len(),
        loc.url_prefix
    );
    page_shell(&title, "page-viewer", &body)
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
        let files = vec![FileEntry {
            name: "IMG_0001.HEIC".into(),
            size: 4_200_000,
            kind: MediaKind::Heif,
        }];
        let html = render_gallery_page(&loc, &lists, &files, None, 1);
        assert!(html.contains("<html lang=\"en\">"));
        assert!(html.contains("width=\"300\" height=\"300\""));
        assert!(html.contains("object-fit:contain"));
        assert!(html.contains("class=\"grid\" style=\"--ts:300px\""));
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
        assert!(html
            .contains("id=\"lnk-full\" class=\"btn\" href=\"/section1/full/1\" target=\"_blank\""));
        assert!(html.contains("<a class=\"img-wrap\" href=\"/section1/full/1\" target=\"_blank\""));
        // Active list -> selected tag that removes the file; D always shown as outlined.
        assert!(html.contains("class=\"tag tag-on\" href=\"/section1/tag/1?name=N&amp;big=1\""));
        assert!(html.contains("class=\"tag tag-d-off\" href=\"/section1/tag/1?name=D&amp;big=1\""));
        // All other lists are present as outlined (inactive) tags in the big view.
        assert!(
            html.contains("class=\"tag tag-off\" href=\"/section1/tag/1?name=empty&amp;big=1\"")
        );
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
