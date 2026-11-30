use std::cmp::Ordering;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use tracing::{info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Jpeg,
    Heif,
    OtherImage,
    Video,
}

impl MediaKind {
    pub fn from_extension(ext_lower: &str, video_enabled: bool) -> Option<Self> {
        match ext_lower {
            "jpg" | "jpeg" | "jpe" => Some(Self::Jpeg),
            "heic" | "heif" | "hif" | "avif" => Some(Self::Heif),
            "png" | "webp" | "gif" | "bmp" | "tif" | "tiff" => Some(Self::OtherImage),
            "mp4" | "mov" | "m4v" | "webm" | "mkv" | "3gp" if video_enabled => Some(Self::Video),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: Box<str>,
    pub size: u64,
    pub kind: MediaKind,
}

impl FileEntry {
    pub fn mime_type(&self) -> &'static str {
        let ext = Path::new(&*self.name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if ext.eq_ignore_ascii_case("jpg")
            || ext.eq_ignore_ascii_case("jpeg")
            || ext.eq_ignore_ascii_case("jpe")
        {
            "image/jpeg"
        } else if ext.eq_ignore_ascii_case("heic") || ext.eq_ignore_ascii_case("hif") {
            "image/heic"
        } else if ext.eq_ignore_ascii_case("heif") {
            "image/heif"
        } else if ext.eq_ignore_ascii_case("avif") {
            "image/avif"
        } else if ext.eq_ignore_ascii_case("png") {
            "image/png"
        } else if ext.eq_ignore_ascii_case("webp") {
            "image/webp"
        } else if ext.eq_ignore_ascii_case("gif") {
            "image/gif"
        } else if ext.eq_ignore_ascii_case("bmp") {
            "image/bmp"
        } else if ext.eq_ignore_ascii_case("tif") || ext.eq_ignore_ascii_case("tiff") {
            "image/tiff"
        } else if ext.eq_ignore_ascii_case("mp4") || ext.eq_ignore_ascii_case("m4v") {
            "video/mp4"
        } else if ext.eq_ignore_ascii_case("mov") {
            "video/quicktime"
        } else if ext.eq_ignore_ascii_case("webm") {
            "video/webm"
        } else if ext.eq_ignore_ascii_case("mkv") {
            "video/x-matroska"
        } else if ext.eq_ignore_ascii_case("3gp") {
            "video/3gpp"
        } else {
            "application/octet-stream"
        }
    }

    /// Returns `true` if the file format cannot be reliably rendered as a still image
    /// directly inside standard browsers (e.g. `.heic`/`.heif`, `.tiff`, or video files),
    /// requiring on-the-fly full-resolution WebP conversion for the "Full" view.
    pub fn needs_webp_for_browser_inline(&self) -> bool {
        if self.kind == MediaKind::Video {
            return true;
        }
        let ext = Path::new(&*self.name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        ext.eq_ignore_ascii_case("heic")
            || ext.eq_ignore_ascii_case("heif")
            || ext.eq_ignore_ascii_case("hif")
            || ext.eq_ignore_ascii_case("tif")
            || ext.eq_ignore_ascii_case("tiff")
    }

    pub fn webp_inline_filename(&self) -> String {
        let stem = Path::new(&*self.name)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("image");
        format!("{stem}.webp")
    }
}

/// Checks whether `ffmpeg` CLI is available in `PATH` for extracting the first frame of videos.
pub fn detect_ffmpeg() -> bool {
    match Command::new("ffmpeg").arg("-version").output() {
        Ok(out) if out.status.success() => true,
        _ => {
            warn!("'ffmpeg' binary not found in PATH; video files (.mp4/.mov/...) will be skipped during directory scan");
            false
        }
    }
}

/// Performs a single non-recursive pass over `dir_path`, collecting supported media files into RAM.
pub fn scan_directory_once(
    url_prefix: &str,
    dir_path: &Path,
    video_enabled: bool,
) -> Result<Vec<FileEntry>> {
    let started = Instant::now();

    let meta = fs::metadata(dir_path)
        .with_context(|| format!("Location '{url_prefix}': directory '{}' does not exist or is inaccessible", dir_path.display()))?;
    if !meta.is_dir() {
        bail!(
            "Location '{url_prefix}': path '{}' is not a directory",
            dir_path.display()
        );
    }

    let read_dir = fs::read_dir(dir_path).with_context(|| {
        format!(
            "Location '{url_prefix}': failed to read directory '{}'",
            dir_path.display()
        )
    })?;

    let mut entries: Vec<FileEntry> = Vec::new();
    let mut skipped: usize = 0;
    let mut total_bytes: u64 = 0;

    for dir_entry_res in read_dir {
        let dir_entry = match dir_entry_res {
            Ok(e) => e,
            Err(err) => {
                warn!("Location '{url_prefix}': error reading dir entry: {err}");
                skipped += 1;
                continue;
            }
        };

        let os_name = dir_entry.file_name();
        let Some(name_str) = os_name.to_str() else {
            // Skip invalid non-UTF-8 filenames that cannot be cleanly represented in HTML
            skipped += 1;
            continue;
        };

        if name_str.starts_with('.') {
            skipped += 1;
            continue;
        }

        // Check extension before calling stat() to avoid extra syscalls on irrelevant files
        let Some(ext_os) = Path::new(name_str).extension() else {
            skipped += 1;
            continue;
        };
        let Some(ext_str) = ext_os.to_str() else {
            skipped += 1;
            continue;
        };
        if ext_str.len() > 8 {
            skipped += 1;
            continue;
        }
        let mut ext_buf = [0u8; 8];
        let ext_bytes = ext_str.as_bytes();
        for (dst, &src) in ext_buf.iter_mut().zip(ext_bytes.iter()) {
            *dst = src.to_ascii_lowercase();
        }
        let ext_lower = std::str::from_utf8(&ext_buf[..ext_bytes.len()]).unwrap_or("");

        let Some(kind) = MediaKind::from_extension(ext_lower, video_enabled) else {
            skipped += 1;
            continue;
        };

        // Non-recursive: skip subdirectories
        let Ok(ft) = dir_entry.file_type() else {
            skipped += 1;
            continue;
        };
        if ft.is_dir() {
            skipped += 1;
            continue;
        }

        let file_meta = if ft.is_symlink() {
            fs::metadata(dir_entry.path())
        } else {
            dir_entry.metadata()
        };

        let Ok(file_meta) = file_meta else {
            skipped += 1;
            continue;
        };
        if !file_meta.is_file() || file_meta.len() == 0 {
            skipped += 1;
            continue;
        }

        let size = file_meta.len();
        total_bytes = total_bytes.saturating_add(size);

        entries.push(FileEntry {
            name: name_str.into(),
            size,
            kind,
        });
    }

    entries.sort_unstable_by(|a, b| natural_cmp(&a.name, &b.name));
    entries.shrink_to_fit();

    info!(
        location = url_prefix,
        path = %dir_path.display(),
        media_files = entries.len(),
        skipped_entries = skipped,
        total_size_mb = format!("{:.1}", total_bytes as f64 / (1024.0 * 1024.0)),
        elapsed_ms = started.elapsed().as_millis(),
        "Directory scan completed and indexed in RAM"
    );

    Ok(entries)
}

/// Zero-allocation natural filename comparison (case-insensitive ASCII with numeric runs,
/// falling back to exact byte order for deterministic tie-breaking).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut ia = 0;
    let mut ib = 0;

    while ia < ab.len() && ib < bb.len() {
        let ca = ab[ia];
        let cb = bb[ib];

        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            // Skip leading zeros while remembering run length for tie-breaking
            let start_a = ia;
            while ia < ab.len() && ab[ia] == b'0' {
                ia += 1;
            }
            let nz_a = ia;
            while ia < ab.len() && ab[ia].is_ascii_digit() {
                ia += 1;
            }

            let start_b = ib;
            while ib < bb.len() && bb[ib] == b'0' {
                ib += 1;
            }
            let nz_b = ib;
            while ib < bb.len() && bb[ib].is_ascii_digit() {
                ib += 1;
            }

            let digits_a = &ab[nz_a..ia];
            let digits_b = &bb[nz_b..ib];

            match digits_a.len().cmp(&digits_b.len()) {
                Ordering::Equal => match digits_a.cmp(digits_b) {
                    Ordering::Equal => {
                        let full_len_a = ia - start_a;
                        let full_len_b = ib - start_b;
                        if full_len_a != full_len_b {
                            return full_len_a.cmp(&full_len_b);
                        }
                    }
                    non_eq => return non_eq,
                },
                non_eq => return non_eq,
            }
        } else {
            let la = ca.to_ascii_lowercase();
            let lb = cb.to_ascii_lowercase();
            if la != lb {
                return la.cmp(&lb);
            }
            ia += 1;
            ib += 1;
        }
    }

    match ab.len().cmp(&bb.len()) {
        Ordering::Equal => a.cmp(b),
        non_eq => non_eq,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_natural_cmp() {
        let mut names = vec![
            "IMG_10.jpg",
            "IMG_2.jpg",
            "20260815_142315.HEIC",
            "20260815_142310.jpg",
            "IMG_1.jpg",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec![
                "20260815_142310.jpg",
                "20260815_142315.HEIC",
                "IMG_1.jpg",
                "IMG_2.jpg",
                "IMG_10.jpg",
            ]
        );
    }
}
