//! Named file lists (`LIST-*.txt`) support.
//!
//! Every gallery directory may contain an arbitrary number of text files named
//! `LIST-<name>.txt` (for example `LIST-N.txt`, `LIST-AA.txt`, `LIST-new.txt`).
//! Each such file is a plain list of **real file names** (one name per line) that
//! live in the very same directory. File names are the only stable identifier:
//! numeric indices are never written to these files, so the lists stay meaningful
//! when files are added to or deleted from the directory between server restarts.
//!
//! The reserved list name [`DELETE_LIST_NAME`] (`D`) always exists even if there is
//! no `LIST-D.txt` on disk (it is then treated as an empty list). It is the list of
//! files that are scheduled for deletion.
//!
//! All lists are kept in RAM as hash sets (one `HashSet<String>` per list) and are
//! periodically flushed back to their `LIST-<name>.txt` files by a background task
//! ([`spawn_flusher`]) — only lists that were modified since the previous flush are
//! rewritten. Image/video files themselves are never modified, moved or deleted.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tracing::{error, info, warn};

use crate::scanner::{natural_cmp, FileEntry};

/// Reserved (system) list name: files that are going to be deleted.
pub const DELETE_LIST_NAME: &str = "D";

/// Pseudo list shown in the UI: files that do not belong to any real list.
pub const UNKNOWN_LIST_NAME: &str = "unknown";

/// Prefix of a list file (`LIST-N.txt` -> `LIST-`).
pub const LIST_FILE_PREFIX: &str = "LIST-";

/// Suffix of a list file (`LIST-N.txt` -> `.txt`).
pub const LIST_FILE_SUFFIX: &str = ".txt";

/// How often the background task writes modified lists back to disk.
pub const FLUSH_INTERVAL: Duration = Duration::from_secs(5);

/// Maximum accepted length of a list name (protects against absurd file names).
const MAX_LIST_NAME_LEN: usize = 64;

/// An empty `HashSet` shared by read-only accessors for absent lists.
struct ListEntry {
    /// Actual file name on disk (`LIST-N.txt`), preserved as-is so that odd casing
    /// or an unusual extension case is never "fixed" behind the user's back.
    file_name: String,
    /// File names that belong to this list (hash set, as required).
    members: Arc<HashSet<String>>,
    /// Monotonic modification counter, used to detect concurrent edits while a
    /// flush is in progress.
    version: u64,
}

struct Inner {
    lists: BTreeMap<String, ListEntry>,
    /// Sorted list names, [`DELETE_LIST_NAME`] always first. Cached because the tag
    /// bar is rendered on every page.
    names: Vec<String>,
    /// Lists modified since the last successful flush.
    dirty: BTreeSet<String>,
    /// Set when any name was added/removed since the last rebuild of `names`.
    names_dirty: bool,
}

/// In-memory registry of all `LIST-*.txt` files of one gallery location.
pub struct ListStore {
    dir: PathBuf,
    url_prefix: String,
    inner: Mutex<Inner>,
}

/// Statistics of a single flush round, used for logging.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FlushReport {
    pub written: usize,
    pub failed: usize,
    pub elapsed_ms: u128,
}

/// Returns the list name encoded in a directory entry name, e.g.
/// `"LIST-N.txt"` -> `Some("N")`, `"LIST-.txt"` -> `None`, `"LIST-a.txt.bak"` -> `None`.
///
/// Matching of the `LIST-` prefix and the `.txt` suffix is ASCII-case-insensitive
/// (`list-n.TXT` is accepted too).
pub fn list_name_from_filename(file_name: &str) -> Option<&str> {
    if file_name.len() <= LIST_FILE_PREFIX.len() + LIST_FILE_SUFFIX.len() {
        return None;
    }
    let name_bytes = file_name.as_bytes();
    let prefix_len = LIST_FILE_PREFIX.len();
    if !name_bytes[..prefix_len].eq_ignore_ascii_case(LIST_FILE_PREFIX.as_bytes()) {
        return None;
    }
    let suffix_len = LIST_FILE_SUFFIX.len();
    if !name_bytes[file_name.len() - suffix_len..].eq_ignore_ascii_case(LIST_FILE_SUFFIX.as_bytes())
    {
        return None;
    }
    let name = &file_name[prefix_len..file_name.len() - suffix_len];
    if name.is_empty() {
        return None;
    }
    Some(name)
}

/// Normalizes and validates a list name coming from disk or from an URL.
///
/// Rejects empty names, names with path separators or control characters, hidden
/// names, `.`/`..`, and the reserved pseudo name [`UNKNOWN_LIST_NAME`].
pub fn normalize_list_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    if name.is_empty() || name.len() > MAX_LIST_NAME_LEN {
        return None;
    }
    if name.starts_with('.') || name == "." || name == ".." {
        return None;
    }
    if name
        .chars()
        .any(|c| c.is_control() || c == '/' || c == '\\' || c == '\0')
    {
        return None;
    }
    if name.eq_ignore_ascii_case(UNKNOWN_LIST_NAME) {
        return None;
    }
    Some(name.to_string())
}

/// Extracts a bare file name from a line of a list file.
///
/// Tolerates Windows line endings, a UTF-8 BOM on the first line, surrounding
/// whitespace, full paths (only the last component is kept) and `#` comments.
fn parse_list_line(line: &str) -> Option<String> {
    let line = line.trim_matches('\u{feff}').trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let base = line
        .rsplit_once('/')
        .map(|(_, right)| right)
        .unwrap_or(line);
    let base = base
        .rsplit_once('\\')
        .map(|(_, right)| right)
        .unwrap_or(base)
        .trim();
    if base.is_empty() || base == "." || base == ".." {
        return None;
    }
    Some(base.to_string())
}

impl ListStore {
    /// Scans `dir` for `LIST-*.txt` files and loads every list into memory.
    ///
    /// Never fails: a missing/unreadable directory simply produces a store with the
    /// reserved [`DELETE_LIST_NAME`] list only.
    pub fn load(dir: &Path, url_prefix: &str) -> Self {
        let store = Self {
            dir: dir.to_path_buf(),
            url_prefix: url_prefix.to_string(),
            inner: Mutex::new(Inner {
                lists: BTreeMap::new(),
                names: vec![DELETE_LIST_NAME.to_string()],
                dirty: BTreeSet::new(),
                names_dirty: false,
            }),
        };

        // The reserved delete list always exists, even without a file on disk.
        {
            let mut inner = store.lock();
            inner.lists.insert(
                DELETE_LIST_NAME.to_string(),
                ListEntry {
                    file_name: format!("{LIST_FILE_PREFIX}{DELETE_LIST_NAME}{LIST_FILE_SUFFIX}"),
                    members: Arc::new(HashSet::new()),
                    version: 0,
                },
            );
        }

        let read_dir = match fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(err) => {
                warn!(
                    location = url_prefix,
                    path = %dir.display(),
                    error = %err,
                    "Cannot scan directory for LIST-*.txt files; only the reserved 'D' list is available"
                );
                return store;
            }
        };

        let mut loaded = 0usize;
        let mut total_members = 0usize;

        for entry_res in read_dir {
            let entry = match entry_res {
                Ok(e) => e,
                Err(err) => {
                    warn!(location = url_prefix, error = %err, "Error reading dir entry while scanning lists");
                    continue;
                }
            };
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_file() && !ft.is_symlink() {
                continue;
            }
            let os_name = entry.file_name();
            let Some(file_name) = os_name.to_str() else { continue };
            let Some(raw_list_name) = list_name_from_filename(file_name) else {
                continue;
            };
            let Some(list_name) = normalize_list_name(raw_list_name) else {
                warn!(
                    location = url_prefix,
                    file = file_name,
                    "Ignoring list file with an unsupported name"
                );
                continue;
            };

            let path = entry.path();
            let bytes = match fs::read(&path) {
                Ok(b) => b,
                Err(err) => {
                    warn!(
                        location = url_prefix,
                        file = file_name,
                        error = %err,
                        "Failed to read list file; treating it as empty"
                    );
                    Vec::new()
                }
            };
            let text = String::from_utf8_lossy(&bytes);
            let mut members: HashSet<String> = HashSet::with_capacity(64);
            for line in text.lines() {
                if let Some(name) = parse_list_line(line) {
                    members.insert(name);
                }
            }
            members.shrink_to_fit();
            total_members += members.len();
            loaded += 1;

            let mut inner = store.lock();
            inner.lists.insert(
                list_name.clone(),
                ListEntry {
                    file_name: file_name.to_string(),
                    members: Arc::new(members),
                    version: 0,
                },
            );
            inner.names_dirty = true;
        }

        {
            let mut inner = store.lock();
            store.rebuild_names(&mut inner);
            info!(
                location = url_prefix,
                path = %dir.display(),
                lists = loaded,
                total_entries = total_members,
                names = ?inner.names,
                "Named lists (LIST-*.txt) loaded into RAM"
            );
        }

        store
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding this lock must not take the whole gallery down.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn rebuild_names(&self, inner: &mut Inner) {
        if !inner.names_dirty && !inner.names.is_empty() {
            return;
        }
        let mut names: Vec<String> = inner.lists.keys().cloned().collect();
        names.sort_by(|a, b| {
            // Reserved "D" list always first, then natural order.
            let a_reserved = a == DELETE_LIST_NAME;
            let b_reserved = b == DELETE_LIST_NAME;
            b_reserved
                .cmp(&a_reserved)
                .then_with(|| natural_cmp(a, b))
        });
        inner.names = names;
        inner.names_dirty = false;
    }

    /// All known list names, [`DELETE_LIST_NAME`] first, rest in natural order.
    pub fn list_names(&self) -> Vec<String> {
        let mut inner = self.lock();
        self.rebuild_names(&mut inner);
        inner.names.clone()
    }

    /// `true` if `list` is a known list (the reserved `D` list always is).
    pub fn list_exists(&self, list: &str) -> bool {
        let inner = self.lock();
        inner.lists.contains_key(list)
    }

    /// `true` if `file_name` belongs to `list`.
    pub fn is_active(&self, list: &str, file_name: &str) -> bool {
        let inner = self.lock();
        inner
            .lists
            .get(list)
            .map(|e| e.members.contains(file_name))
            .unwrap_or(false)
    }

    /// Names of all lists that `file_name` belongs to (natural order, `D` first).
    pub fn active_lists_for(&self, file_name: &str) -> Vec<String> {
        self.states_for(file_name)
            .into_iter()
            .filter(|(_, active)| *active)
            .map(|(name, _)| name)
            .collect()
    }

    /// State of every known list for `file_name` as `(name, is_member)` pairs,
    /// in display order ([`DELETE_LIST_NAME`] first, the rest in natural order).
    pub fn states_for(&self, file_name: &str) -> Vec<(String, bool)> {
        let mut inner = self.lock();
        self.rebuild_names(&mut inner);
        inner
            .names
            .iter()
            .map(|name| {
                let active = inner
                    .lists
                    .get(name)
                    .map(|e| e.members.contains(file_name))
                    .unwrap_or(false);
                (name.clone(), active)
            })
            .collect()
    }

    /// Adds `file_name` to `list` when it is absent there and removes it otherwise.
    ///
    /// Returns the new membership state, or `None` when `list` is not a known list.
    /// The change is only marked in memory; the corresponding `LIST-*.txt` file is
    /// rewritten by the periodic flusher (or by [`ListStore::flush_pending`]).
    pub fn toggle(&self, list: &str, file_name: &str) -> Option<bool> {
        let mut inner = self.lock();
        let entry = inner.lists.get_mut(list)?;
        let members = Arc::make_mut(&mut entry.members);
        let now_active = if members.remove(file_name) {
            false
        } else {
            members.insert(file_name.to_string());
            true
        };
        entry.version = entry.version.wrapping_add(1);
        inner.dirty.insert(list.to_string());
        Some(now_active)
    }

    /// `true` if some list has unflushed changes.
    pub fn has_pending(&self) -> bool {
        !self.lock().dirty.is_empty()
    }

    /// Writes every modified list back to its `LIST-*.txt` file (blocking I/O).
    ///
    /// Writes are atomic (temporary file in the same directory + `rename`) so that a
    /// crash never leaves a half-written list behind. Only list files are written;
    /// image/video files are never touched.
    pub fn flush_pending(&self) -> FlushReport {
        let started = Instant::now();
        let mut report = FlushReport::default();

        // Snapshot the dirty lists and forget about them; concurrent edits will
        // re-mark the list as dirty (thanks to the version counter).
        let snapshot: Vec<(String, String, Arc<HashSet<String>>, u64)> = {
            let mut inner = self.lock();
            let dirty: Vec<String> = inner.dirty.iter().cloned().collect();
            inner.dirty.clear();
            dirty
                .into_iter()
                .filter_map(|name| {
                    inner.lists.get(&name).map(|e| {
                        (
                            name.clone(),
                            e.file_name.clone(),
                            Arc::clone(&e.members),
                            e.version,
                        )
                    })
                })
                .collect()
        };

        for (name, file_name, members, version) in snapshot {
            match write_list_file(&self.dir, &file_name, &members) {
                Ok(()) => {
                    report.written += 1;
                }
                Err(err) => {
                    report.failed += 1;
                    error!(
                        location = %self.url_prefix,
                        list = %name,
                        file = %file_name,
                        error = %err,
                        "Failed to write list file; it will be retried on the next flush"
                    );
                    // Retry on the next round.
                    self.lock().dirty.insert(name.clone());
                }
            }

            // If somebody toggled this list while we were writing, keep it dirty.
            let mut inner = self.lock();
            if let Some(entry) = inner.lists.get(&name) {
                if entry.version != version {
                    inner.dirty.insert(name.clone());
                }
            }
        }

        report.elapsed_ms = started.elapsed().as_millis();
        if report.written > 0 || report.failed > 0 {
            info!(
                interval_secs = FLUSH_INTERVAL.as_secs(),
                written = report.written,
                failed = report.failed,
                elapsed_ms = report.elapsed_ms,
                "Modified lists flushed to LIST-*.txt files"
            );
        }
        report
    }

    /// Indices of files (in the given sorted slice) that belong to `list`.
    pub fn filter_by_list(&self, list: &str, files: &[FileEntry]) -> Vec<usize> {
        let inner = self.lock();
        let Some(entry) = inner.lists.get(list) else {
            return Vec::new();
        };
        files
            .iter()
            .enumerate()
            .filter(|(_, f)| entry.members.contains(&*f.name))
            .map(|(i, _)| i)
            .collect()
    }

    /// Indices of files that belong to no list at all (the "unknown" pseudo list).
    pub fn filter_unknown(&self, files: &[FileEntry]) -> Vec<usize> {
        let inner = self.lock();
        // Union of all lists, built in a single pass over the lists (not over files)
        // so that a directory of 50 000 files with a handful of lists stays fast.
        let mut covered: HashSet<&str> = HashSet::new();
        for entry in inner.lists.values() {
            for name in entry.members.iter() {
                covered.insert(name.as_str());
            }
        }
        files
            .iter()
            .enumerate()
            .filter(|(_, f)| !covered.contains(&*f.name))
            .map(|(i, _)| i)
            .collect()
    }

    /// Number of files of the given slice that belong to each list, plus the number
    /// of files that belong to no list. Single pass over `files`.
    pub fn counts_for_files(&self, files: &[FileEntry]) -> (HashMap<String, usize>, usize) {
        let inner = self.lock();
        let mut per_list: HashMap<String, usize> = HashMap::with_capacity(inner.lists.len());
        for name in inner.lists.keys() {
            per_list.insert(name.clone(), 0);
        }
        let mut unknown = 0usize;
        for file in files {
            let mut hit = false;
            for (name, entry) in inner.lists.iter() {
                if entry.members.contains(&*file.name) {
                    *per_list.entry(name.clone()).or_insert(0) += 1;
                    hit = true;
                }
            }
            if !hit {
                unknown += 1;
            }
        }
        (per_list, unknown)
    }
}

/// Writes `members` into `<dir>/<file_name>` atomically.
fn write_list_file(dir: &Path, file_name: &str, members: &HashSet<String>) -> std::io::Result<()> {
    let final_path = dir.join(file_name);
    let tmp_path = dir.join(format!(".{file_name}.tmp"));

    let mut body = String::with_capacity(members.len() * 32);
    for name in members {
        body.push_str(name);
        body.push('\n');
    }

    {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(body.as_bytes())?;
        file.flush()?;
        // Best effort durability; ignore filesystems that do not support fsync.
        let _ = file.sync_all();
    }

    match fs::rename(&tmp_path, &final_path) {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            // Some setups (e.g. certain network shares) refuse rename over an
            // existing file; fall back to a direct in-place rewrite.
            let _ = fs::remove_file(&tmp_path);
            match fs::write(&final_path, body.as_bytes()) {
                Ok(()) => Ok(()),
                Err(write_err) => Err(std::io::Error::new(
                    write_err.kind(),
                    format!("rename failed ({rename_err}); direct write failed too ({write_err})"),
                )),
            }
        }
    }
}

/// Spawns the background task that flushes modified lists every `interval`
/// (5 seconds by default, see [`FLUSH_INTERVAL`]).
pub fn spawn_flusher(store: Arc<ListStore>, interval: Duration) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The first tick of a tokio interval is immediate; skip it.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if !store.has_pending() {
                continue;
            }
            let store_for_task = Arc::clone(&store);
            match tokio::task::spawn_blocking(move || store_for_task.flush_pending()).await {
                Ok(_) => {}
                Err(err) => error!(error = %err, "List flusher task failed"),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::MediaKind;

    fn entry(name: &str) -> FileEntry {
        FileEntry::new(name.into(), 10, MediaKind::Jpeg)
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rps-lists-{}-{}-{:?}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_list_name_from_filename() {
        assert_eq!(list_name_from_filename("LIST-N.txt"), Some("N"));
        assert_eq!(list_name_from_filename("LIST-AA.txt"), Some("AA"));
        assert_eq!(list_name_from_filename("LIST-new.txt"), Some("new"));
        assert_eq!(list_name_from_filename("list-d.TXT"), Some("d"));
        assert_eq!(list_name_from_filename("LIST-.txt"), None);
        assert_eq!(list_name_from_filename("LIST-N.txt.bak"), None);
        assert_eq!(list_name_from_filename("OTHER-N.txt"), None);
        assert_eq!(list_name_from_filename("LIST-N.text"), None);
    }

    #[test]
    fn test_normalize_list_name() {
        assert_eq!(normalize_list_name(" N "), Some("N".to_string()));
        assert_eq!(normalize_list_name("new"), Some("new".to_string()));
        assert_eq!(normalize_list_name(""), None);
        assert_eq!(normalize_list_name("../etc"), None);
        assert_eq!(normalize_list_name("a/b"), None);
        assert_eq!(normalize_list_name(".hidden"), None);
        assert_eq!(normalize_list_name("unknown"), None);
        assert_eq!(normalize_list_name("UNKNOWN"), None);
    }

    #[test]
    fn test_load_toggle_and_flush() {
        let dir = temp_dir("toggle");
        fs::write(dir.join("LIST-N.txt"), "a.jpg\r\nb.jpg\n\n# comment\nc.jpg\n").unwrap();
        fs::write(dir.join("LIST-AA.txt"), "b.jpg\n").unwrap();

        let store = ListStore::load(&dir, "/t");
        assert_eq!(
            store.list_names(),
            vec![
                DELETE_LIST_NAME.to_string(),
                "AA".to_string(),
                "N".to_string()
            ]
        );
        assert!(store.is_active("N", "a.jpg"));
        assert!(!store.is_active("D", "a.jpg"));
        assert_eq!(store.active_lists_for("b.jpg"), vec!["AA".to_string(), "N".to_string()]);
        assert!(!store.has_pending());

        assert_eq!(store.toggle("D", "a.jpg"), Some(true));
        assert!(store.is_active("D", "a.jpg"));
        assert!(store.has_pending());
        assert_eq!(store.toggle("N", "a.jpg"), Some(false));
        assert!(!store.is_active("N", "a.jpg"));
        assert_eq!(store.toggle("missing", "a.jpg"), None);

        let report = store.flush_pending();
        assert_eq!(report.written, 2);
        assert_eq!(report.failed, 0);
        assert!(!store.has_pending());

        let d_contents = fs::read_to_string(dir.join("LIST-D.txt")).unwrap();
        assert_eq!(d_contents, "a.jpg\n");
        let n_contents = fs::read_to_string(dir.join("LIST-N.txt")).unwrap();
        let mut n_lines: Vec<&str> = n_contents.lines().collect();
        n_lines.sort_unstable();
        assert_eq!(n_lines, vec!["b.jpg", "c.jpg"]);

        // Reload from disk: the reserved list is gone because its file now exists.
        let reloaded = ListStore::load(&dir, "/t");
        assert!(reloaded.is_active("D", "a.jpg"));
        assert!(reloaded.is_active("N", "b.jpg"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_reserved_delete_list_always_exists() {
        let dir = temp_dir("reserved");
        let store = ListStore::load(&dir, "/t");
        assert_eq!(store.list_names(), vec![DELETE_LIST_NAME.to_string()]);
        assert!(store.list_exists("D"));
        assert_eq!(store.toggle("D", "x.jpg"), Some(true));
        // Even a not yet existing list file is created on flush.
        assert_eq!(store.flush_pending().written, 1);
        assert!(dir.join("LIST-D.txt").exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_filters_and_counts() {
        let dir = temp_dir("filters");
        fs::write(dir.join("LIST-N.txt"), "b.jpg\nghost.jpg\n").unwrap();
        let store = ListStore::load(&dir, "/t");
        let files = vec![entry("a.jpg"), entry("b.jpg"), entry("c.jpg")];

        assert_eq!(store.filter_by_list("N", &files), vec![1]);
        assert_eq!(store.filter_unknown(&files), vec![0, 2]);
        assert_eq!(
            store.states_for("b.jpg"),
            vec![(DELETE_LIST_NAME.to_string(), false), ("N".to_string(), true)]
        );
        assert_eq!(
            store.states_for("a.jpg"),
            vec![(DELETE_LIST_NAME.to_string(), false), ("N".to_string(), false)]
        );
        let (counts, unknown) = store.counts_for_files(&files);
        assert_eq!(counts.get("N").copied().unwrap_or(0), 1);
        assert_eq!(counts.get("D").copied().unwrap_or(0), 0);
        assert_eq!(unknown, 2);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_parse_list_line() {
        assert_eq!(parse_list_line("IMG_1.jpg"), Some("IMG_1.jpg".to_string()));
        assert_eq!(
            parse_list_line("  /mnt/photos/IMG_1.jpg  "),
            Some("IMG_1.jpg".to_string())
        );
        assert_eq!(parse_list_line(""), None);
        assert_eq!(parse_list_line("   "), None);
        assert_eq!(parse_list_line("# note"), None);
        assert_eq!(parse_list_line("\u{feff}IMG_2.jpg"), Some("IMG_2.jpg".to_string()));
    }
}
