//! The gallery view model: which files are visible under the active list filter
//! and which of them belong to the requested page.
//!
//! Both the server-rendered pages (`html`) and the JSON API (`api`) are built on
//! top of this module, so an HTML page and the JSON that later updates it always
//! describe exactly the same slice of the same view.

use crate::lists::{ListStore, UNKNOWN_LIST_NAME};
use crate::scanner::FileEntry;

/// A gallery list filter as it appears in the URL (`?list=N`, `?list=unknown`, ...).
pub type ListFilter = Option<String>;

/// Indices (into `files`) visible under the given list filter, in display order.
///
/// `None` means "all files", [`UNKNOWN_LIST_NAME`] means "files that belong to no list".
pub fn view_indices(lists: &ListStore, files: &[FileEntry], filter: Option<&str>) -> Vec<usize> {
    match filter {
        None => (0..files.len()).collect(),
        Some(UNKNOWN_LIST_NAME) => lists.filter_unknown(files),
        Some(name) => lists.filter_by_list(name, files),
    }
}

/// `true` if the file still belongs to the view selected by `filter`.
///
/// Used after a tag toggle: a file that was just removed from the list being
/// viewed (or that just joined any list while `unknown` is viewed) must leave
/// the view.
pub fn file_in_view(
    lists: &ListStore,
    files: &[FileEntry],
    filter: Option<&str>,
    index: usize,
) -> bool {
    let Some(entry) = files.get(index) else {
        return false;
    };
    match filter {
        None => true,
        Some(UNKNOWN_LIST_NAME) => lists.active_lists_for(&entry.name).is_empty(),
        Some(name) => lists.is_active(name, &entry.name),
    }
}

/// Position of `index` inside a filtered `sequence` (which is sorted ascending).
///
/// When the file is part of the sequence this is its own position. When it is
/// not (it has just left the filtered view) this is the position of the next
/// file that is still in the view, which is the one that takes its place.
pub fn position_in_sequence(sequence: &[usize], index: usize) -> usize {
    sequence
        .partition_point(|&i| i < index)
        .min(sequence.len().saturating_sub(1))
}

/// One page of a filtered view: the files to show and the counters around them.
#[derive(Debug, Clone)]
pub struct GalleryPage {
    pub filter: ListFilter,
    /// Thumbnails per page (`thumbpage` of the location, at least 1).
    pub per_page: usize,
    /// Number of files visible under the filter.
    pub total: usize,
    pub total_pages: usize,
    /// The requested page clamped into `1..=total_pages`.
    pub page: usize,
    /// Offsets of the page in the filtered view: `start..end`.
    pub start: usize,
    pub end: usize,
    /// Indices (into `files`) of the files of the page, in display order.
    pub indices: Vec<usize>,
}

impl GalleryPage {
    /// Computes the page of the view selected by `filter`.
    pub fn new(
        lists: &ListStore,
        files: &[FileEntry],
        filter: Option<&str>,
        requested_page: usize,
        per_page: usize,
    ) -> Self {
        let visible = view_indices(lists, files, filter);
        Self::from_indices(&visible, filter, requested_page, per_page)
    }

    /// Same as [`GalleryPage::new`], for an already computed list of visible files.
    pub fn from_indices(
        visible: &[usize],
        filter: Option<&str>,
        requested_page: usize,
        per_page: usize,
    ) -> Self {
        let per_page = per_page.max(1);
        let total = visible.len();
        let total_pages = if total == 0 {
            1
        } else {
            total.div_ceil(per_page)
        };
        let page = requested_page.max(1).min(total_pages);
        let start = (page - 1) * per_page;
        let end = (start + per_page).min(total);

        Self {
            filter: filter.map(str::to_string),
            per_page,
            total,
            total_pages,
            page,
            start,
            end,
            indices: visible[start..end].to_vec(),
        }
    }

    /// Number of the first file of the page as shown to the user (1-based, 0 when empty).
    pub fn first(&self) -> usize {
        if self.total == 0 {
            0
        } else {
            self.start + 1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::MediaKind;
    use std::fs;
    use std::path::PathBuf;

    fn entry(name: &str) -> FileEntry {
        FileEntry::new(name.into(), 10, MediaKind::Jpeg)
    }

    fn temp_lists(tag: &str, files: &[(&str, &str)]) -> (PathBuf, ListStore) {
        let dir = std::env::temp_dir().join(format!(
            "rps-gallery-{tag}-{}-{}",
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
        let store = ListStore::load(&dir, "/t");
        (dir, store)
    }

    #[test]
    fn test_view_indices_and_file_in_view() {
        let (dir, lists) = temp_lists("view", &[("N", "b.jpg\n"), ("AA", "b.jpg\nc.jpg\n")]);
        let files = vec![entry("a.jpg"), entry("b.jpg"), entry("c.jpg"), entry("d.jpg")];

        assert_eq!(view_indices(&lists, &files, None), vec![0, 1, 2, 3]);
        assert_eq!(view_indices(&lists, &files, Some("N")), vec![1]);
        assert_eq!(view_indices(&lists, &files, Some("AA")), vec![1, 2]);
        assert_eq!(
            view_indices(&lists, &files, Some(UNKNOWN_LIST_NAME)),
            vec![0, 3]
        );

        assert!(file_in_view(&lists, &files, None, 1));
        assert!(file_in_view(&lists, &files, Some("N"), 1));
        assert!(!file_in_view(&lists, &files, Some("N"), 0));
        assert!(file_in_view(&lists, &files, Some(UNKNOWN_LIST_NAME), 0));
        assert!(!file_in_view(&lists, &files, Some(UNKNOWN_LIST_NAME), 1));
        assert!(!file_in_view(&lists, &files, None, 99));

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_position_in_sequence() {
        let seq = [10, 20, 30, 40];
        assert_eq!(position_in_sequence(&seq, 20), 1);
        // 25 is not in the sequence: the next file (30) takes its place.
        assert_eq!(position_in_sequence(&seq, 25), 2);
        // Past the end: the last file stays on screen.
        assert_eq!(position_in_sequence(&seq, 99), 3);
        assert_eq!(position_in_sequence(&[], 5), 0);
    }

    #[test]
    fn test_gallery_page_slices_and_clamps() {
        let (dir, lists) = temp_lists("page", &[("N", "b.jpg\nd.jpg\n")]);
        let files: Vec<FileEntry> = ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg"]
            .iter()
            .map(|n| entry(n))
            .collect();

        let p1 = GalleryPage::new(&lists, &files, None, 1, 2);
        assert_eq!((p1.total, p1.total_pages, p1.page), (5, 3, 1));
        assert_eq!((p1.start, p1.end, p1.first()), (0, 2, 1));
        assert_eq!(p1.indices, vec![0, 1]);

        let p3 = GalleryPage::new(&lists, &files, None, 3, 2);
        assert_eq!((p3.start, p3.end, p3.first()), (4, 5, 5));
        assert_eq!(p3.indices, vec![4]);

        // Out of range pages are clamped; per_page is never zero.
        let clamped = GalleryPage::new(&lists, &files, None, 99, 2);
        assert_eq!(clamped.page, 3);
        let zero = GalleryPage::new(&lists, &files, None, 0, 0);
        assert_eq!((zero.page, zero.per_page, zero.total_pages), (1, 1, 5));

        // A filtered view: only the files of the list, on their own pages.
        let filtered = GalleryPage::new(&lists, &files, Some("N"), 1, 1);
        assert_eq!((filtered.total, filtered.total_pages), (2, 2));
        assert_eq!(filtered.indices, vec![1]);
        assert_eq!(filtered.filter.as_deref(), Some("N"));

        // An empty view still has one (empty) page.
        let empty = GalleryPage::new(&lists, &files, Some("missing"), 7, 50);
        assert_eq!((empty.total, empty.total_pages, empty.page), (0, 1, 1));
        assert!(empty.indices.is_empty());
        assert_eq!(empty.first(), 0);

        fs::remove_dir_all(&dir).ok();
    }
}
