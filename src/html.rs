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
    html.push_str("<span class=\"pager-lbl\">Стр.:</span>");

    if current_page > 1 {
        let _ = write!(
            html,
            "<a class=\"pg-btn\" href=\"{}\" title=\"Предыдущая страница\">&laquo;</a>",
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
            "<a class=\"pg-btn\" href=\"{}\" title=\"Следующая страница\">&raquo;</a>",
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
        "<!DOCTYPE html><html lang=\"ru\"><head><meta charset=\"utf-8\">\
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
<h1>rust-photo-server :: Разделы галереи</h1>\
<table><thead><tr><th>Раздел (URL)</th><th>Файлов в RAM</th><th>Миниатюра / Big</th><th>На странице</th></tr></thead><tbody>",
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

/// Renders a gallery thumbnail grid page with identical top and bottom pagination bars.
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

    let mut html = String::with_capacity(4096 + (end_idx.saturating_sub(start_idx)) * 320);

    let _ = write!(
        html,
        "<!DOCTYPE html><html lang=\"ru\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{esc_prefix} [стр. {current_page}/{total_pages}] - rust-photo-server</title>\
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
.grid{{display:flex;flex-wrap:wrap;align-items:flex-end;gap:0;padding:1px 0 0 1px}}\
.th{{display:inline-flex;flex-direction:column;border:1px solid #8c96a0;margin:-1px 0 0 -1px;background:#cdd3da}}\
.th-link{{display:block;line-height:0;background:#1e2226;min-width:92px;min-height:64px;text-align:center}}\
.th-link img{{display:block;margin:0 auto;max-width:{ts}px;max-height:{ts}px;width:auto;height:auto}}\
.th-meta{{width:0;min-width:100%;display:flex;align-items:center;gap:3px;padding:2px 3px;background:#eef1f4;border-top:1px solid #9aa2ab;font-size:11px;line-height:15px}}\
.th-sz{{flex:0 0 auto;font-family:monospace;font-size:10px;color:#222;background:#dde2e8;padding:0 3px;border:1px solid #b5bcc4}}\
.th-fn{{flex:1 1 0;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:#111}}\
.th-dl{{flex:0 0 auto;display:inline-block;padding:0 4px;font-weight:bold;font-size:12px;line-height:14px;color:#002b66;background:#d2e0f0;border:1px solid #7a97b8;text-decoration:none}}\
.th-dl:hover{{background:#b5cde8;color:#000}}\
.empty{{padding:16px;background:#fff;border:1px solid #8c96a0;margin:4px 0}}\
</style></head><body>",
        ts = loc.thumbsize
    );

    let _ = write!(
        html,
        "<div class=\"hdr\">\
<span class=\"hdr-title\">{esc_prefix}</span>\
<span class=\"hdr-info\">Файлов: {total_files} | Показаны: {}..{} | Стр. {current_page} из {total_pages}</span>\
</div>",
        if total_files == 0 { 0 } else { start_idx + 1 },
        end_idx
    );

    // Top pagination bar
    html.push_str(&pager_bar);

    if total_files == 0 {
        html.push_str("<div class=\"empty\">В каталоге не найдено поддерживаемых изображений или видеофайлов.</div>");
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
<img src=\"{th_src}\" alt=\"{esc_name}\" loading=\"lazy\">\
</a>\
<div class=\"th-meta\">\
<span class=\"th-sz\">{size_txt}</span>\
<span class=\"th-fn\" title=\"{esc_name}\">{esc_name}</span>\
<a class=\"th-dl\" href=\"{orig_href}\" download title=\"Скачать оригинал: {esc_name}\">&#8595;</a>\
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

/// Renders the Big Image HTML viewer page (`/section1/big/<index>`) with left/right
/// semi-transparent strips occupying 10% of image width each.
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
        "<!DOCTYPE html><html lang=\"ru\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{esc_name} [{idx1}/{total}] - {esc_prefix}</title>\
<style>\
*{{box-sizing:border-box}}\
body{{margin:0;padding:4px;font:12px/1.3 Tahoma,Verdana,Arial,sans-serif;background:#22262a;color:#e8ecef}}\
.bar{{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px;padding:4px 8px;background:#cfd6de;color:#111;border:1px solid #7f8891;margin-bottom:4px}}\
.bar a{{display:inline-block;padding:2px 7px;background:#eef2f6;border:1px solid #7f8891;color:#002b66;text-decoration:none;font-weight:bold}}\
.bar a:hover{{background:#fff;color:#000}}\
.fn-box{{font-family:monospace;font-size:12px;word-break:break-all}}\
.stage{{text-align:center;padding:2px 0}}\
.img-wrap{{position:relative;display:inline-block;line-height:0;border:1px solid #555c63;background:#111}}\
.big-img{{display:block;max-width:calc(100vw - 12px);max-height:calc(100vh - 48px);width:auto;height:auto}}\
.nav-strip{{position:absolute;top:15%;bottom:15%;width:10%;min-width:24px;display:flex;align-items:center;justify-content:center;background:rgba(0,0,0,0.34);color:rgba(255,255,255,0.88);text-decoration:none;font-size:22px;line-height:1;user-select:none}}\
.nav-strip:hover{{background:rgba(0,0,0,0.62);color:#fff}}\
.nav-prev{{left:0;border-right:1px solid rgba(255,255,255,0.22)}}\
.nav-next{{right:0;border-left:1px solid rgba(255,255,255,0.22)}}\
.nav-off{{opacity:0.18;pointer-events:none}}\
</style></head><body>\
<div class=\"bar\">\
<div><a id=\"lnk-back\" href=\"{back_href}\">&larr; Галерея (стр. {gallery_page_num})</a></div>\
<div class=\"fn-box\"><strong>{esc_name}</strong> &nbsp; [{idx1} / {total}, idx={index}] &nbsp; ({size_txt})</div>\
<div><a href=\"{orig_href}\" download>&#8595; Скачать оригинал</a></div>\
</div>\
<div class=\"stage\">\
<div class=\"img-wrap\">\
<img class=\"big-img\" src=\"{img_src}\" alt=\"{esc_name}\">",
        idx1 = index + 1
    );

    if let Some(ref p_url) = prev_href {
        let _ = write!(
            html,
            "<a id=\"lnk-prev\" class=\"nav-strip nav-prev\" href=\"{p_url}\" title=\"Влево (предыдущее фото)\">&#9664;</a>"
        );
    } else {
        html.push_str("<span class=\"nav-strip nav-prev nav-off\">&#9664;</span>");
    }

    if let Some(ref n_url) = next_href {
        let _ = write!(
            html,
            "<a id=\"lnk-next\" class=\"nav-strip nav-next\" href=\"{n_url}\" title=\"Вправо (следующее фото)\">&#9654;</a>"
        );
    } else {
        html.push_str("<span class=\"nav-strip nav-next nav-off\">&#9654;</span>");
    }

    html.push_str(
        "</div></div>\
<script>\
document.addEventListener('keydown',function(e){\
if(e.key==='ArrowLeft'){var p=document.getElementById('lnk-prev');if(p)location.href=p.href;}\
else if(e.key==='ArrowRight'){var n=document.getElementById('lnk-next');if(n)location.href=n.href;}\
else if(e.key==='Escape'){var b=document.getElementById('lnk-back');if(b)location.href=b.href;}\
});\
</script>\
</body></html>",
    );

    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pagination_tokens_pattern() {
        // 1 ... 32 33 34 35 36 ... 4051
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
}
