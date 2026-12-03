//! HTML rendering: the only module of the crate that produces markup.
//!
//! Everything that concerns the layout is kept together here:
//!
//! * [`urls`]       — escaping, URL/query builders and text formatting (no markup);
//! * [`components`] — reusable markup fragments: pager, tag chips, list filter bar, icons;
//! * [`pages`]      — the three pages: root index, thumbnail grid, big viewer;
//! * `style.css`    — the single stylesheet of the whole site;
//! * `common.js`    — helpers shared by the two client scripts (XHR, chips, error line);
//! * `gallery.js`   — thumbnail grid as a single-page app (pager, filters, tag chips);
//! * `viewer.js`    — big viewer: keyboard navigation and tag chips without reload.
//!
//! To restyle the site edit `style.css` only. To change the document skeleton
//! (doctype, `<head>`, meta tags) edit [`page_shell`]. No other module of the
//! crate contains HTML, CSS or JavaScript.

mod components;
mod pages;
mod urls;

pub use pages::{
    build_big_viewer_model, render_big_viewer_page, render_gallery_page, render_root_index,
    BigViewerModel,
};
pub use urls::{big_view_redirect_url, escape_html, gallery_redirect_url};
pub(crate) use components::{render_pager_inner, render_tagbar_inner};
pub(crate) use pages::{render_gallery_info, render_gallery_title};
pub(crate) use urls::format_file_size_short;

/// The single stylesheet of the whole site, inlined into every page.
const STYLESHEET: &str = include_str!("style.css");

/// Helpers shared by `gallery.js` and `viewer.js`.
const COMMON_SCRIPT: &str = include_str!("common.js");

/// Thumbnail grid: pagination, list filters and tag chips without reloading the page.
const GALLERY_SCRIPT: &str = include_str!("gallery.js");

/// Big viewer: keyboard navigation and tag chips without reloading the page.
const VIEWER_SCRIPT: &str = include_str!("viewer.js");

/// Wraps a script body into a `<script>` element.
fn script_tag(js: &str) -> String {
    format!("<script>\n{js}</script>")
}

/// Wraps the content of a page into the document skeleton shared by all pages:
/// doctype, `<head>` with the inlined stylesheet and `<body class="…" …>`.
///
/// `title` is escaped here; `body` must already contain valid markup.
/// `body_attrs` holds additional attributes of `<body>` (each one preceded by a
/// space, or empty); it is used by the pages that ship a client script.
fn page_shell(title: &str, body_class: &str, body_attrs: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{}</title><style>\n{}</style></head><body class=\"{}\"{}>{}</body></html>",
        escape_html(title),
        STYLESHEET,
        body_class,
        body_attrs,
        body
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_page_shell_escapes_title_and_inlines_stylesheet_once() {
        let html = page_shell("a <b> & \"c\"", "page-test", "", "<main>ok</main>");
        assert!(html.starts_with("<!DOCTYPE html><html lang=\"en\">"));
        assert!(html.contains("<title>a &lt;b&gt; &amp; &quot;c&quot;</title>"));
        assert!(html.contains("<body class=\"page-test\"><main>ok</main></body></html>"));
        assert_eq!(html.matches("<style>").count(), 1);
        assert!(html.contains("--md-primary"));

        let with_attrs = page_shell("t", "page-viewer", " data-index=\"7\"", "<main>ok</main>");
        assert!(with_attrs.contains("<body class=\"page-viewer\" data-index=\"7\">"));
    }

    #[test]
    fn test_stylesheet_and_scripts_are_self_contained() {
        // No external resources: the pages must work in an isolated LAN without internet.
        assert!(!STYLESHEET.contains("http://") && !STYLESHEET.contains("https://"));
        assert!(!STYLESHEET.contains("@import") && !STYLESHEET.contains("url("));
        for script in [COMMON_SCRIPT, GALLERY_SCRIPT, VIEWER_SCRIPT] {
            assert!(!script.contains("http://") && !script.contains("https://"));
            // A literal closing tag inside a script body would end the element early.
            assert!(!script.to_ascii_lowercase().contains("</script"));
        }
        assert_eq!(script_tag("x = 1;"), "<script>\nx = 1;</script>");
    }
}
