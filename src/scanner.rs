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

/// Timestamp value for files whose name contains no recognizable `YYYYMMDD` date.
/// Such entries sort after all dated files.
pub const UNKNOWN_TIMESTAMP: u64 = u64::MAX;

const MILLIS_PER_DAY: u64 = 86_400_000;

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: Box<str>,
    pub size: u64,
    pub kind: MediaKind,
    /// Capture time extracted from `name`, in milliseconds since the Unix epoch.
    /// `UNKNOWN_TIMESTAMP` when the name has no valid date.
    pub timestamp: u64,
}

impl FileEntry {
    pub fn new(name: Box<str>, size: u64, kind: MediaKind) -> Self {
        let timestamp = timestamp_from_filename(&name);
        Self {
            name,
            size,
            kind,
            timestamp,
        }
    }

    /// Orders entries for the gallery index: capture time ascending, undated files last,
    /// natural filename order as a deterministic tie-breaker.
    pub fn cmp_gallery(&self, other: &Self) -> Ordering {
        self.timestamp
            .cmp(&other.timestamp)
            .then_with(|| natural_cmp(&self.name, &other.name))
    }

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

/// The inclusive year range accepted for a `YYYYMMDD` date found in a filename.
///
/// Restricting the range keeps random 8-digit numbers (serial numbers, counters)
/// from being interpreted as dates.
const MIN_FILENAME_YEAR: u32 = 1970;
const MAX_FILENAME_YEAR: u32 = 2199;

/// How far an embedded Unix timestamp may be from the date found in the same name.
/// Covers timezone differences between the camera clock and the epoch conversion.
const MAX_EPOCH_SKEW_MS: u64 = 2 * MILLIS_PER_DAY;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FilenameDate {
    days_since_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DigitRun {
    start: usize,
    end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DateMatch {
    date: FilenameDate,
    run_index: usize,
    end: usize,
}

/// Extracts a capture timestamp from a filename.
///
/// The returned value is milliseconds since the Unix epoch built from the
/// **filename only** (filesystem metadata and file contents are never consulted).
///
/// Recognized shapes (separators may be `_`, `-`, space, or anything else):
///
/// * `YYYYMMDD_HHMMSS.jpg` -> date + time
/// * `PXL_YYYYMMDD_HHMMSSmmm.jpg` -> date + time with fractional seconds
/// * `YELLYYYYMMDD_HHMMSSmmm.jpg` -> date directly followed by time
/// * `YYYYMMDD_HHMMSSnnn.jpg` -> `HHMMSS` + 1-3 fractional digits
///
/// If the digits after the date are not a plausible time, they are tried as a
/// Unix timestamp (seconds or milliseconds) that must agree with the date within
/// [`MAX_EPOCH_SKEW_MS`]. When only a date is found, midnight of that date is used.
///
/// Returns [`UNKNOWN_TIMESTAMP`] if no valid `YYYYMMDD` date exists.
pub fn timestamp_from_filename(name: &str) -> u64 {
    let bytes = name.as_bytes();
    let runs = digit_runs(bytes);
    let Some(found) = find_filename_date(bytes, &runs) else {
        return UNKNOWN_TIMESTAMP;
    };

    let date_midnight_ms = found.date.days_since_epoch.saturating_mul(MILLIS_PER_DAY);

    // Digits immediately following the date inside the same run
    // (e.g. `20230315202914.jpg`), otherwise the next digit run.
    let time_token = if found.end < runs[found.run_index].end {
        Some(&bytes[found.end..runs[found.run_index].end])
    } else {
        runs.get(found.run_index + 1)
            .map(|run| &bytes[run.start..run.end])
    };

    if let Some(token) = time_token {
        if let Some(time_ms) = parse_hhmmss_fraction(token) {
            return date_midnight_ms.saturating_add(time_ms);
        }
        if let Some(epoch_ms) = parse_unix_timestamp(token) {
            if epoch_ms.abs_diff(date_midnight_ms) <= MAX_EPOCH_SKEW_MS {
                return epoch_ms;
            }
        }
    }

    date_midnight_ms
}

/// Collects maximal runs of ASCII digits. Non-ASCII bytes (UTF-8 filenames) are
/// treated as ordinary separators.
fn digit_runs(bytes: &[u8]) -> Vec<DigitRun> {
    let mut runs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        runs.push(DigitRun { start, end: i });
    }
    runs
}

/// Finds the most plausible `YYYYMMDD` date in the digit runs.
///
/// Priority: an exactly 8-digit run, then an 8-digit prefix of a longer run
/// (`YYYYMMDDHHMMSS...`), then an 8-digit window inside a longer run (tolerates
/// numeric prefixes). This ordering avoids inventing a date inside an opaque
/// number when a clean date is present elsewhere in the name.
fn find_filename_date(bytes: &[u8], runs: &[DigitRun]) -> Option<DateMatch> {
    for (run_index, run) in runs.iter().enumerate() {
        if run.end - run.start == 8 {
            if let Some(date) = parse_yyyymmdd(&bytes[run.start..run.end]) {
                return Some(DateMatch {
                    date,
                    run_index,
                    end: run.end,
                });
            }
        }
    }

    for (run_index, run) in runs.iter().enumerate() {
        let len = run.end - run.start;
        if len > 8 {
            if let Some(date) = parse_yyyymmdd(&bytes[run.start..run.start + 8]) {
                return Some(DateMatch {
                    date,
                    run_index,
                    end: run.start + 8,
                });
            }
        }
    }

    for (run_index, run) in runs.iter().enumerate() {
        let len = run.end - run.start;
        if len > 8 {
            for offset in 1..=len - 8 {
                let start = run.start + offset;
                if let Some(date) = parse_yyyymmdd(&bytes[start..start + 8]) {
                    return Some(DateMatch {
                        date,
                        run_index,
                        end: start + 8,
                    });
                }
            }
        }
    }

    None
}

fn parse_yyyymmdd(digits: &[u8]) -> Option<FilenameDate> {
    debug_assert_eq!(digits.len(), 8);
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }

    let year = decimal_value(&digits[0..4])? as u32;
    let month = decimal_value(&digits[4..6])? as u32;
    let day = decimal_value(&digits[6..8])? as u32;

    if !(MIN_FILENAME_YEAR..=MAX_FILENAME_YEAR).contains(&year) {
        return None;
    }
    if !(1..=12).contains(&month) {
        return None;
    }
    if day == 0 || day > days_in_month(year, month) {
        return None;
    }

    Some(FilenameDate {
        days_since_epoch: days_from_civil(year, month, day),
    })
}

fn decimal_value(digits: &[u8]) -> Option<u64> {
    let mut value = 0_u64;
    for &digit in digits {
        if !digit.is_ascii_digit() {
            return None;
        }
        value = value
            .checked_mul(10)?
            .checked_add(u64::from(digit - b'0'))?;
    }
    Some(value)
}

#[allow(clippy::manual_is_multiple_of)]
fn is_leap_year(year: u32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
///
/// Howard Hinnant's `days_from_civil` algorithm; uses only integer arithmetic so
/// it works in `const`-less runtime code and never depends on the system timezone.
fn days_from_civil(year: u32, month: u32, day: u32) -> u64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = i64::from(month) + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) as u64
}

/// Parses `HHMMSS`, `HHMMSSn`, `HHMMSSnn`, or `HHMMSSnnn` into milliseconds
/// since midnight. The whole run must be consumed: a 7-9 digit number that is
/// not a valid time is left for the Unix-timestamp fallback.
fn parse_hhmmss_fraction(digits: &[u8]) -> Option<u64> {
    if !(6..=9).contains(&digits.len()) || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }

    let hour = decimal_value(&digits[0..2])?;
    let minute = decimal_value(&digits[2..4])?;
    let second = decimal_value(&digits[4..6])?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }

    let fraction = decimal_value(&digits[6..])?;
    let millis = match digits.len() {
        6 => 0,
        7 => fraction.saturating_mul(100),
        8 => fraction.saturating_mul(10),
        9 => fraction,
        _ => return None,
    };

    Some((hour * 3600 + minute * 60 + second) * 1000 + millis)
}

/// Parses a Unix timestamp expressed in seconds (9-10 significant digits) or
/// milliseconds (11-13 significant digits), returning milliseconds.
///
/// Leading zeroes are ignored for this interpretation so that a zero-padded
/// epoch value is still recognized.
fn parse_unix_timestamp(digits: &[u8]) -> Option<u64> {
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let first_nonzero = digits.iter().position(|&d| d != b'0')?;
    let significant = &digits[first_nonzero..];
    let value = decimal_value(significant)?;

    match significant.len() {
        9 | 10 => value.checked_mul(1000),
        11..=13 => Some(value),
        _ => None,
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

    let meta = fs::metadata(dir_path).with_context(|| {
        format!(
            "Location '{url_prefix}': directory '{}' does not exist or is inaccessible",
            dir_path.display()
        )
    })?;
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

        entries.push(FileEntry::new(name_str.into(), size, kind));
    }

    entries.sort_unstable_by(FileEntry::cmp_gallery);
    entries.shrink_to_fit();

    let undated = entries
        .iter()
        .filter(|entry| entry.timestamp == UNKNOWN_TIMESTAMP)
        .count();

    info!(
        location = url_prefix,
        path = %dir_path.display(),
        media_files = entries.len(),
        undated_files = undated,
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

    fn utc_ms(year: u32, month: u32, day: u32, hour: u64, min: u64, sec: u64, ms: u64) -> u64 {
        (days_from_civil(year, month, day) * MILLIS_PER_DAY)
            + (hour * 3600 + min * 60 + sec) * 1000
            + ms
    }

    #[test]
    fn test_days_from_civil_matches_known_epochs() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10_957);
        assert_eq!(days_from_civil(2023, 3, 15), 19_431);
        assert_eq!(days_from_civil(2024, 2, 29), 19_782);
        assert_eq!(days_from_civil(2026, 11, 27), 20_784);
        assert_eq!(days_from_civil(1970, 1, 2), 1);
    }

    #[test]
    fn test_timestamp_from_filename_examples() {
        assert_eq!(
            timestamp_from_filename("20230315_202914.jpg"),
            utc_ms(2023, 3, 15, 20, 29, 14, 0)
        );
        assert_eq!(
            timestamp_from_filename("PXL_20250426_175258348.PHOTOSPHERE.jpg"),
            utc_ms(2025, 4, 26, 17, 52, 58, 348)
        );
        assert_eq!(
            timestamp_from_filename("PXL_20261127_191802253.jpg"),
            utc_ms(2026, 11, 27, 19, 18, 2, 253)
        );
        assert_eq!(
            timestamp_from_filename("YELL20261128_183953227.jpg"),
            utc_ms(2026, 11, 28, 18, 39, 53, 227)
        );
        assert_eq!(
            timestamp_from_filename("20230315_202914.jpg"),
            1_678_912_154_000
        );
        assert_eq!(
            timestamp_from_filename("PXL_20261127_191802253.jpg"),
            1_795_807_082_253
        );
    }

    #[test]
    fn test_timestamp_from_filename_variants() {
        // Dashes / spaces and single-digit fractional seconds.
        assert_eq!(
            timestamp_from_filename("IMG-20240102-030405.jpg"),
            utc_ms(2024, 1, 2, 3, 4, 5, 0)
        );
        assert_eq!(
            timestamp_from_filename("photo_20240102_0304057.jpg"),
            utc_ms(2024, 1, 2, 3, 4, 5, 700)
        );
        assert_eq!(
            timestamp_from_filename("photo 20240102 03040512.jpg"),
            utc_ms(2024, 1, 2, 3, 4, 5, 120)
        );
        // Date directly glued to the time, without a separator.
        assert_eq!(
            timestamp_from_filename("YELL20261128183953227.jpg"),
            utc_ms(2026, 11, 28, 18, 39, 53, 227)
        );
        // Date only: midnight of that day.
        assert_eq!(
            timestamp_from_filename("scan_20200229.jpeg"),
            utc_ms(2020, 2, 29, 0, 0, 0, 0)
        );
    }

    #[test]
    fn test_timestamp_from_filename_unix_fallback() {
        let epoch_s = 1_678_912_154_u64;
        let epoch_ms = epoch_s * 1000;
        assert_eq!(
            timestamp_from_filename(&format!("PXL_20230315_{epoch_s}.jpg")),
            epoch_ms
        );
        assert_eq!(
            timestamp_from_filename(&format!("PXL_20230315_{epoch_ms}.jpg")),
            epoch_ms
        );
        // Epoch seconds may sit on the next calendar day because of a timezone.
        assert_eq!(
            timestamp_from_filename("PXL_20230315_1678958594.jpg"),
            1_678_958_594_000
        );
        // A 9-digit number that is a plausible HHMMSSmmm is treated as time.
        assert_eq!(
            timestamp_from_filename("PXL_20230315_123456789.jpg"),
            utc_ms(2023, 3, 15, 12, 34, 56, 789)
        );
        // Unrelated large number: keep the date, do not trust the number.
        assert_eq!(
            timestamp_from_filename("PXL_20230315_9999999999999.jpg"),
            utc_ms(2023, 3, 15, 0, 0, 0, 0)
        );
    }

    #[test]
    fn test_timestamp_from_filename_rejects_bad_dates() {
        for name in [
            "IMG_0001.jpg",
            "IMG_20231301_120000.jpg", // month 13
            "IMG_20230229_120000.jpg", // 2023 is not a leap year
            "IMG_20230001_120000.jpg", // month 0
            "IMG_20230100_120000.jpg", // day 0
            "IMG_19691231_235959.jpg", // before supported year range
            "IMG_12345678.jpg",        // no plausible date
        ] {
            assert_eq!(
                timestamp_from_filename(name),
                UNKNOWN_TIMESTAMP,
                "unexpected timestamp for {name}"
            );
        }
    }

    #[test]
    fn test_timestamp_from_filename_bad_time_falls_back_to_midnight() {
        assert_eq!(
            timestamp_from_filename("20230315_256000.jpg"),
            utc_ms(2023, 3, 15, 0, 0, 0, 0)
        );
        assert_eq!(
            timestamp_from_filename("20230315_126000.jpg"),
            utc_ms(2023, 3, 15, 0, 0, 0, 0)
        );
    }

    #[test]
    fn test_gallery_order_date_then_undated() {
        let mut files = [
            FileEntry::new(
                "PXL_20250426_175258348.PHOTOSPHERE.jpg".into(),
                1,
                MediaKind::Jpeg,
            ),
            FileEntry::new("IMG_0001.jpg".into(), 2, MediaKind::Jpeg),
            FileEntry::new("20230315_202914.jpg".into(), 3, MediaKind::Jpeg),
            FileEntry::new("YELL20261128_183953227.jpg".into(), 4, MediaKind::Jpeg),
            FileEntry::new("PXL_20261127_191802253.jpg".into(), 5, MediaKind::Jpeg),
            FileEntry::new("scan_20200229.jpeg".into(), 6, MediaKind::Jpeg),
            FileEntry::new("IMG_0002.jpg".into(), 7, MediaKind::Jpeg),
        ];
        files.sort_unstable_by(FileEntry::cmp_gallery);

        let names: Vec<&str> = files.iter().map(|f| &*f.name).collect();
        assert_eq!(
            names,
            vec![
                "scan_20200229.jpeg",
                "20230315_202914.jpg",
                "PXL_20250426_175258348.PHOTOSPHERE.jpg",
                "PXL_20261127_191802253.jpg",
                "YELL20261128_183953227.jpg",
                "IMG_0001.jpg",
                "IMG_0002.jpg",
            ]
        );
        assert_eq!(files[5].timestamp, UNKNOWN_TIMESTAMP);
        assert_eq!(files[6].timestamp, UNKNOWN_TIMESTAMP);
    }

    #[test]
    fn test_scan_directory_orders_by_filename_timestamp() {
        let dir = std::env::temp_dir().join(format!(
            "rps-scan-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        for name in [
            "PXL_20261127_191802253.jpg",
            "IMG_0001.jpg",
            "20230315_202914.jpg",
            "YELL20261128_183953227.jpg",
            "PXL_20250426_175258348.PHOTOSPHERE.jpg",
            "IMG_0002.jpg",
        ] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        // Ignored: empty file, unknown extension, hidden.
        fs::write(dir.join("20200101_010101.jpg"), b"").unwrap();
        fs::write(dir.join("notes.txt"), b"x").unwrap();
        fs::write(dir.join(".hidden.jpg"), b"x").unwrap();

        let files = scan_directory_once("/test", &dir, false).unwrap();
        let names: Vec<&str> = files.iter().map(|f| &*f.name).collect();
        assert_eq!(
            names,
            vec![
                "20230315_202914.jpg",
                "PXL_20250426_175258348.PHOTOSPHERE.jpg",
                "PXL_20261127_191802253.jpg",
                "YELL20261128_183953227.jpg",
                "IMG_0001.jpg",
                "IMG_0002.jpg",
            ]
        );
        fs::remove_dir_all(&dir).ok();
    }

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
