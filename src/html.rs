use std::fmt::Write;

use crate::cache::CacheStats;
use crate::config::LocationConfig;
use crate::scanner::FileEntry;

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

fn page_url(prefix: &str, page: usize) -> String {
    if page <= 1 {
        prefix.to_string()
    } else {
        format!("{prefix}?page={page}")
    }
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

fn render_pager_html(prefix: &str, current_page: usize, total_pages: usize) -> String {
    let mut html = String::with_capacity(512);
    html.push_str("<nav class=\"pager\">");
    html.push_str("<span class=\"pager-lbl\">Page:</span>");

    if current_page > 1 {
        let _ = write!(
            html,
            "<a class=\"pg-btn\" href=\"{}\" title=\"Previous page\">&laquo;</a>",
            escape_html(&page_url(prefix, current_page - 1))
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
                    escape_html(&page_url(prefix, p))
                );
            }
        }
    }

    if current_page < total_pages {
        let _ = write!(
            html,
            "<a class=\"pg-btn\" href=\"{}\" title=\"Next page\">&raquo;</a>",
            escape_html(&page_url(prefix, current_page + 1))
        );
    }

    html.push_str("</nav>");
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

/// Renders a gallery thumbnail grid page with fixed-size thumbnail slots (preventing layout shift)
/// and identical top and bottom pagination bars.
pub fn render_gallery_page(
    loc: &LocationConfig,
    files: &[FileEntry],
    requested_page: usize,
) -> String {
    let total_files = files.len();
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
    let pager_bar = render_pager_html(&loc.url_prefix, current_page, total_pages);
    let ts = loc.thumbsize;

    let mut html = String::with_capacity(4096 + (end_idx.saturating_sub(start_idx)) * 340);

    let _ = write!(
        html,
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{esc_prefix} [page {current_page}/{total_pages}] - rust-photo-server</title>\
<style>\
*{{box-sizing:border-box}}\
body{{margin:0;padding:4px;font:12px/1.3 Tahoma,Verdana,Arial,sans-serif;background:#e4e7eb;color:#111}}\
.hdr{{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px;padding:4px 8px;background:#cfd6de;border:1px solid #8c96a0;margin-bottom:4px}}\
.hdr-title{{font-weight:bold;font-size:13px}}\
.hdr-info{{font-family:monospace;font-size:11px;color:#223}}\
.pager{{display:flex;flex-wrap:wrap;align-items:center;gap:3px;padding:4px 6px;background:#dce1e7;border:1px solid #8c96a0;margin:4px 0}}\
.pager-lbl{{margin-right:4px;color:#333;font-weight:bold}}\
.pg-btn,.pg-cur{{display:inline-block;padding:2px 6px;border:1px solid #8c96a0;text-decoration:none;font-family:monospace;font-size:12px}}\
.pg-btn{{background:#f5f7f9;color:#003380}}\
.pg-btn:hover{{background:#fff;border-color:#335}}\
.pg-cur{{background:#34495e;color:#fff;border-color:#22303f;font-weight:bold}}\
.pg-dots{{padding:0 4px;color:#444;font-family:monospace}}\
.grid{{display:flex;flex-wrap:wrap;align-items:flex-start;gap:0;padding:1px 0 0 1px}}\
.th{{display:inline-flex;flex-direction:column;width:{card_w}px;border:1px solid #8c96a0;margin:-1px 0 0 -1px;background:#cdd3da}}\
.th-link{{display:block;width:{ts}px;height:{ts}px;line-height:0;background:#1e2226;overflow:hidden}}\
.th-link img{{display:block;width:{ts}px;height:{ts}px;object-fit:contain}}\
.th-meta{{width:{ts}px;height:21px;display:flex;align-items:center;gap:3px;padding:2px 3px;background:#eef1f4;border-top:1px solid #9aa2ab;font-size:11px;line-height:15px}}\
.th-sz{{flex:0 0 auto;font-family:monospace;font-size:10px;color:#222;background:#dde2e8;padding:0 3px;border:1px solid #b5bcc4}}\
.th-fn{{flex:1 1 0;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:#111}}\
.th-dl{{flex:0 0 auto;display:inline-block;padding:0 4px;font-weight:bold;font-size:12px;line-height:14px;color:#002b66;background:#d2e0f0;border:1px solid #7a97b8;text-decoration:none}}\
.th-dl:hover{{background:#b5cde8;color:#000}}\
.empty{{padding:16px;background:#fff;border:1px solid #8c96a0;margin:4px 0}}\
</style></head><body>",
        ts = ts,
        card_w = ts + 2
    );

    let _ = write!(
        html,
        "<div class=\"hdr\">\
<span class=\"hdr-title\">{esc_prefix}</span>\
<span class=\"hdr-info\">Files: {total_files} | Showing: {}..{} | Page {current_page} of {total_pages}</span>\
</div>",
        if total_files == 0 { 0 } else { start_idx + 1 },
        end_idx
    );

    // Top pagination bar
    html.push_str(&pager_bar);

    if total_files == 0 {
        html.push_str(
            "<div class=\"empty\">No supported image or video files found in this directory.</div>",
        );
    } else {
        html.push_str("<div class=\"grid\">");
        for (idx, entry) in files[start_idx..end_idx].iter().enumerate() {
            let abs_idx = start_idx + idx;
            let esc_name = escape_html(&entry.name);
            let big_href = escape_html(&loc_url(&loc.url_prefix, &format!("big/{abs_idx}")));
            let th_src = escape_html(&loc_url(&loc.url_prefix, &format!("th/{abs_idx}")));
            let orig_href = escape_html(&loc_url(&loc.url_prefix, &format!("original/{abs_idx}")));
            let size_txt = format_file_size_short(entry.size);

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
</div>"
            );
        }
        html.push_str("</div>");
    }

    // Bottom identical pagination bar
    html.push_str(&pager_bar);

    html.push_str("</body></html>");
    html
}

/// Renders the Big Image HTML viewer page (`/section1/big/<index>`):
/// - Top status bar left side: `Gallery` button followed immediately by `Prev` and `Next` buttons.
/// - Top status bar center: filename, index/count, original file size.
/// - Top status bar right side: `Full` button (opens full-size image in new tab) and `Download` button.
/// - Clicking the big image itself opens the same `Full` URL in a new tab.
pub fn render_big_viewer_page(
    loc: &LocationConfig,
    files: &[FileEntry],
    index: usize,
) -> String {
    let total = files.len();
    let entry = &files[index];
    let esc_name = escape_html(&entry.name);
    let esc_prefix = escape_html(&loc.url_prefix);

    let gallery_page_num = (index / loc.thumbpage.max(1)) + 1;
    let back_href = escape_html(&page_url(&loc.url_prefix, gallery_page_num));
    let img_src = escape_html(&loc_url(&loc.url_prefix, &format!("big_img/{index}")));
    let full_href = escape_html(&loc_url(&loc.url_prefix, &format!("full/{index}")));
    let orig_href = escape_html(&loc_url(&loc.url_prefix, &format!("original/{index}")));
    let size_txt = format_file_size_detailed(entry.size);

    let prev_href = if index > 0 {
        Some(escape_html(&loc_url(
            &loc.url_prefix,
            &format!("big/{}", index - 1),
        )))
    } else {
        None
    };

    let next_href = if index + 1 < total {
        Some(escape_html(&loc_url(
            &loc.url_prefix,
            &format!("big/{}", index + 1),
        )))
    } else {
        None
    };

    let mut html = String::with_capacity(3072);
    let _ = write!(
        html,
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{esc_name} [{idx1}/{total}] - {esc_prefix}</title>\
<style>\
*{{box-sizing:border-box}}\
body{{margin:0;padding:4px;font:12px/1.3 Tahoma,Verdana,Arial,sans-serif;background:#22262a;color:#e8ecef}}\
.bar{{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px;padding:4px 8px;background:#cfd6de;color:#111;border:1px solid #7f8891;margin-bottom:4px}}\
.bar-grp{{display:flex;flex-wrap:wrap;align-items:center;gap:4px}}\
.btn{{display:inline-block;padding:2px 8px;background:#eef2f6;border:1px solid #7f8891;color:#002b66;text-decoration:none;font-weight:bold;user-select:none}}\
a.btn:hover{{background:#fff;color:#000}}\
.btn-off{{background:#d7dde3;color:#7a828a;border-color:#9ea6ae;cursor:default}}\
.fn-box{{font-family:monospace;font-size:12px;word-break:break-all}}\
.stage{{text-align:center;padding:2px 0}}\
.img-wrap{{display:inline-block;line-height:0;border:1px solid #555c63;background:#111;cursor:zoom-in}}\
.big-img{{display:block;max-width:calc(100vw - 12px);max-height:calc(100vh - 48px);width:auto;height:auto}}\
</style></head><body>\
<div class=\"bar\">\
<div class=\"bar-grp\">\
<a id=\"lnk-back\" class=\"btn\" href=\"{back_href}\" title=\"Back to gallery page {gallery_page_num}\">&larr; Gallery (p. {gallery_page_num})</a>",
        idx1 = index + 1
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
<div class=\"fn-box\"><strong>{esc_name}</strong> &nbsp; [{idx1} / {total}, idx={index}] &nbsp; ({size_txt})</div>\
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
        idx1 = index + 1
    );

    html
}

#[cfg(test)]
mod tests {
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
        let files = vec![FileEntry {
            name: "IMG_0001.HEIC".into(),
            size: 4_200_000,
            kind: MediaKind::Heif,
        }];
        let html = render_gallery_page(&loc, &files, 1);
        assert!(html.contains("<html lang=\"en\">"));
        assert!(html.contains("width=\"300\" height=\"300\""));
        assert!(html.contains("object-fit:contain"));
        assert!(!html.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)));
    }

    #[test]
    fn test_big_viewer_statusbar_and_full_link() {
        let loc = sample_loc();
        let files = vec![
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
        ];
        let html = render_big_viewer_page(&loc, &files, 1);
        assert!(!html.contains("nav-strip"));
        assert!(html.contains("id=\"lnk-back\""));
        assert!(html.contains("id=\"lnk-prev\" class=\"btn\" href=\"/section1/big/0\""));
        assert!(html.contains("id=\"lnk-next\" class=\"btn\" href=\"/section1/big/2\""));
        assert!(html.contains("id=\"lnk-full\" class=\"btn\" href=\"/section1/full/1\" target=\"_blank\""));
        assert!(html.contains("<a class=\"img-wrap\" href=\"/section1/full/1\" target=\"_blank\""));
        assert!(!html.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)));
    }
}
