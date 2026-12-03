//! JSON API of the gallery: the XHR endpoints used by `gallery.js` (thumbnail
//! grid) and `viewer.js` (big viewer) to update the page in place instead of
//! reloading it.
//!
//! * `GET /<prefix>/api/items?list=<filter>&offset=<n>&limit=<n>` — the files to
//!   draw as thumbnails (ids + names + tag states) plus everything needed to
//!   redraw the pager, the list filter bar and the header line.
//! * `GET /<prefix>/tag/<id>?name=<list>&list=<filter>&page=<n>[&big=<pos>]`
//!   with the `X-Requested-With: XMLHttpRequest` header — toggles list membership
//!   and answers with the new state. Without that header the same URL keeps its
//!   old behaviour (303 redirect), so the links still work with JavaScript off.
//!
//! The types below are the wire format; the handlers live in `server.rs`.

use serde::Serialize;

use crate::config::LocationConfig;
use crate::gallery::{GalleryPage, ListFilter};
use crate::html::{self, BigViewerModel};
use crate::lists::{ListStore, DELETE_LIST_NAME};
use crate::scanner::FileEntry;

/// One thumbnail of the grid.
#[derive(Debug, Clone, Serialize)]
pub struct ItemDto {
    /// Index of the file in the gallery; the only thing the client needs to build
    /// the URLs of the thumbnail, the big view and the original.
    pub id: usize,
    pub name: String,
    /// File size, already formatted for display (`4.2M`).
    pub size: String,
    /// Names of the lists the file belongs to, except the reserved `D` list.
    pub tags: Vec<String>,
    /// `true` if the file is in the reserved delete list `D`.
    pub d: bool,
}

/// Everything around the grid that depends on the view: counters, the current
/// page, and the markup of the pager, the list filter bar and the header line.
#[derive(Debug, Clone, Serialize)]
pub struct GalleryStateDto {
    pub filter: ListFilter,
    pub per_page: usize,
    /// Number of files visible under the filter.
    pub total: usize,
    pub total_pages: usize,
    pub page: usize,
    /// Offset of the first thumbnail of the page in the filtered view.
    pub offset: usize,
    pub title: String,
    pub info_html: String,
    pub pager_html: String,
    pub tagbar_html: String,
}

/// Answer of `GET /<prefix>/api/items`.
#[derive(Debug, Clone, Serialize)]
pub struct ItemsResponse {
    pub gallery: GalleryStateDto,
    pub items: Vec<ItemDto>,
}

/// Membership state of one list for one file.
#[derive(Debug, Clone, Serialize)]
pub struct ListStateDto {
    pub name: String,
    pub active: bool,
}

/// What the big viewer has to show after the displayed file left the filtered
/// sequence: the next file of the sequence takes its place.
#[derive(Debug, Clone, Serialize)]
pub struct ViewerStateDto {
    pub index: usize,
    /// Position of the file in the (new) sequence and its length.
    pub position: usize,
    pub sequence_len: usize,
    /// Gallery page the `Back` button returns to.
    pub page: usize,
    pub name: String,
    pub meta_html: String,
    pub title: String,
    pub self_url: String,
    pub img_url: String,
    pub full_url: String,
    pub orig_url: String,
    pub back_html: String,
    pub prev_html: String,
    pub next_html: String,
}

impl From<BigViewerModel> for ViewerStateDto {
    fn from(m: BigViewerModel) -> Self {
        Self {
            index: m.index,
            position: m.position,
            sequence_len: m.sequence_len,
            page: m.page,
            name: m.name,
            meta_html: m.meta_html,
            title: m.title,
            self_url: m.self_url,
            img_url: m.img_url,
            full_url: m.full_url,
            orig_url: m.orig_url,
            back_html: m.back_html,
            prev_html: m.prev_html,
            next_html: m.next_html,
        }
    }
}

/// Answer of an XHR tag toggle.
#[derive(Debug, Clone, Serialize)]
pub struct ToggleResponse {
    /// File whose membership was toggled.
    pub id: usize,
    /// The list that was toggled and its new state (`true` = the file is in it).
    pub name: String,
    pub active: bool,
    /// `false` if the file no longer belongs to the list filter of the page.
    pub in_view: bool,
    /// Chips to draw for the file that stays on screen: the toggled file in the
    /// grid, the file shown after the toggle in the big viewer.
    pub lists: Vec<ListStateDto>,
    /// Grid only: counters and markup around the grid after the toggle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gallery: Option<GalleryStateDto>,
    /// Big viewer only: set when another file has to be shown instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viewer: Option<ViewerStateDto>,
    /// Big viewer only: the filtered sequence is empty now, nothing left to show.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub empty: bool,
    /// Where to go when `empty` is set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub back_url: Option<String>,
}

/// Describes one file of the grid for the client.
pub fn item_dto(lists: &ListStore, files: &[FileEntry], index: usize) -> ItemDto {
    let entry = &files[index];
    let mut tags = Vec::new();
    let mut d = false;
    for name in lists.active_lists_for(&entry.name) {
        if name == DELETE_LIST_NAME {
            d = true;
        } else {
            tags.push(name);
        }
    }
    ItemDto {
        id: index,
        name: entry.name.to_string(),
        size: html::format_file_size_short(entry.size),
        tags,
        d,
    }
}

/// Membership state of every known list for one file (display order, `D` first).
pub fn list_states(lists: &ListStore, file_name: &str) -> Vec<ListStateDto> {
    lists
        .states_for(file_name)
        .into_iter()
        .map(|(name, active)| ListStateDto { name, active })
        .collect()
}

/// Counters and surrounding markup of a gallery page.
pub fn gallery_state(
    loc: &LocationConfig,
    lists: &ListStore,
    files: &[FileEntry],
    page: &GalleryPage,
) -> GalleryStateDto {
    let filter = page.filter.as_deref();
    GalleryStateDto {
        filter: page.filter.clone(),
        per_page: page.per_page,
        total: page.total,
        total_pages: page.total_pages,
        page: page.page,
        offset: page.start,
        title: html::render_gallery_title(&loc.url_prefix, page.page, page.total_pages),
        info_html: html::render_gallery_info(
            filter,
            page.total,
            page.first(),
            page.end,
            page.page,
            page.total_pages,
        ),
        pager_html: html::render_pager_inner(&loc.url_prefix, filter, page.page, page.total_pages),
        tagbar_html: html::render_tagbar_inner(loc, lists, files, filter),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::MediaKind;
    use std::fs;
    use std::path::PathBuf;

    fn sample_loc() -> LocationConfig {
        LocationConfig {
            id: 0,
            url_prefix: "/section1".to_string(),
            dir_path: PathBuf::from("/tmp/section1path"),
            thumbsize: 300,
            bigsize: 1500,
            thumbpage: 2,
            jpeg_quality: 85,
            format: crate::config::OutputFormat::Webp,
        }
    }

    fn lists_with(tag: &str, files: &[(&str, &str)]) -> (PathBuf, ListStore) {
        let dir = std::env::temp_dir().join(format!(
            "rps-api-{tag}-{}-{}",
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
        let store = ListStore::load(&dir, "/section1");
        (dir, store)
    }

    #[test]
    fn test_item_dto_separates_delete_list() {
        let (dir, lists) = lists_with(
            "item",
            &[("N", "a.jpg\nb.jpg\n"), ("AA", "b.jpg\n"), ("D", "b.jpg\n")],
        );
        let files = vec![
            FileEntry::new("a.jpg".into(), 4_200_000, MediaKind::Jpeg),
            FileEntry::new("b.jpg".into(), 512, MediaKind::Jpeg),
            FileEntry::new("c.jpg".into(), 0, MediaKind::Jpeg),
        ];

        let a = item_dto(&lists, &files, 0);
        assert_eq!((a.id, a.name.as_str(), a.size.as_str()), (0, "a.jpg", "4.0M"));
        assert_eq!(a.tags, vec!["N".to_string()]);
        assert!(!a.d);

        let b = item_dto(&lists, &files, 1);
        assert_eq!(b.tags, vec!["AA".to_string(), "N".to_string()]);
        assert!(b.d);
        assert_eq!(b.size, "512B");

        let c = item_dto(&lists, &files, 2);
        assert!(c.tags.is_empty() && !c.d);

        // Every known list with its state: D first, then natural order.
        let states = list_states(&lists, "b.jpg");
        let names: Vec<&str> = states.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["D", "AA", "N"]);
        assert!(states.iter().all(|s| s.active));
        let states_a = list_states(&lists, "a.jpg");
        assert_eq!(
            states_a.iter().map(|s| s.active).collect::<Vec<bool>>(),
            vec![false, false, true]
        );

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_gallery_state_and_items_serialize() {
        let (dir, lists) = lists_with("state", &[("N", "b.jpg\n")]);
        let loc = sample_loc();
        let files = vec![
            FileEntry::new("a.jpg".into(), 1, MediaKind::Jpeg),
            FileEntry::new("b.jpg".into(), 2, MediaKind::Jpeg),
            FileEntry::new("c.jpg".into(), 3, MediaKind::Jpeg),
        ];
        let page = GalleryPage::new(&lists, &files, Some("N"), 1, loc.thumbpage);
        let response = ItemsResponse {
            gallery: gallery_state(&loc, &lists, &files, &page),
            items: vec![item_dto(&lists, &files, 1)],
        };
        let json = serde_json::to_value(&response).unwrap();

        assert_eq!(json["gallery"]["filter"], "N");
        assert_eq!(json["gallery"]["total"], 1);
        assert_eq!(json["gallery"]["page"], 1);
        assert_eq!(json["gallery"]["offset"], 0);
        assert_eq!(json["gallery"]["per_page"], 2);
        assert!(json["gallery"]["pager_html"]
            .as_str()
            .unwrap()
            .contains("pg-cur"));
        assert!(json["gallery"]["tagbar_html"]
            .as_str()
            .unwrap()
            .contains("data-filter=\"N\""));
        assert!(json["gallery"]["info_html"]
            .as_str()
            .unwrap()
            .contains("list: N"));
        assert_eq!(json["items"][0]["id"], 1);
        assert_eq!(json["items"][0]["name"], "b.jpg");
        assert_eq!(json["items"][0]["tags"][0], "N");
        assert_eq!(json["items"][0]["d"], false);

        // Absent optional parts are not serialized at all.
        let toggle = ToggleResponse {
            id: 1,
            name: "D".to_string(),
            active: true,
            in_view: false,
            lists: list_states(&lists, "b.jpg"),
            gallery: None,
            viewer: None,
            empty: false,
            back_url: None,
        };
        let json = serde_json::to_value(&toggle).unwrap();
        assert!(json.get("gallery").is_none());
        assert!(json.get("viewer").is_none());
        assert!(json.get("empty").is_none());
        assert!(json.get("back_url").is_none());
        assert_eq!(json["lists"][0]["name"], "D");
        assert_eq!(json["in_view"], false);

        fs::remove_dir_all(&dir).ok();
    }
}
