//! HTML rendering: the only module of the crate that produces markup.
//!
//! Everything that concerns the layout is kept together here:
//!
//! * [`urls`]       — escaping, URL/query builders and text formatting (no markup);
//! * [`components`] — reusable markup fragments: pager, tag chips, list filter bar, icons;
//! * [`pages`]      — the three pages: root index, thumbnail grid, big viewer;
//! * `style.css`    — the single stylesheet of the whole site;
//! * `viewer.js`    — keyboard navigation of the big viewer.
//!
//! To restyle the site edit `style.css` only. To change the document skeleton
//! (doctype, `<head>`, meta tags) edit [`page_shell`]. No other module of the
//! crate contains HTML, CSS or JavaScript.

mod components;
mod pages;
mod urls;

pub use pages::{render_big_viewer_page, render_gallery_page, render_root_index};
pub use urls::{
    big_view_redirect_url, escape_html, gallery_redirect_url, view_indices, ListFilter,
};

/// The single stylesheet of the whole site, inlined into every page.
const STYLESHEET: &str = include_str!("style.css");

/// Keyboard navigation of the big viewer page.
const VIEWER_SCRIPT: &str = include_str!("viewer.js");

/// Wraps the content of a page into the document skeleton shared by all pages:
/// doctype, `<head>` with the inlined stylesheet and `<body class="…">`.
///
/// `title` is escaped here; `body` must already contain valid markup.
fn page_shell(title: &str, body_class: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{}</title><style>\n{}</style></head><body class=\"{}\">{}</body></html>",
        escape_html(title),
        STYLESHEET,
        body_class,
        body
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_page_shell_escapes_title_and_inlines_stylesheet_once() {
        let html = page_shell("a <b> & \"c\"", "page-test", "<main>ok</main>");
        assert!(html.starts_with("<!DOCTYPE html><html lang=\"en\">"));
        assert!(html.contains("<title>a &lt;b&gt; &amp; &quot;c&quot;</title>"));
        assert!(html.contains("<body class=\"page-test\"><main>ok</main></body></html>"));
        assert_eq!(html.matches("<style>").count(), 1);
        assert!(html.contains("--md-primary"));
    }

    #[test]
    fn test_stylesheet_and_script_are_self_contained() {
        // No external resources: the pages must work in an isolated LAN without internet.
        assert!(!STYLESHEET.contains("http://") && !STYLESHEET.contains("https://"));
        assert!(!STYLESHEET.contains("@import") && !STYLESHEET.contains("url("));
        assert!(!VIEWER_SCRIPT.contains("http://") && !VIEWER_SCRIPT.contains("https://"));
    }
}
