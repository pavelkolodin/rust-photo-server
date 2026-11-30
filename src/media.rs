use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use bytes::Bytes;
use exif::{In, Tag};
use fast_image_resize::images::{Image as FirImage, ImageRef as FirImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbImage};
use tokio::process::Command as TokioCommand;
use tokio::sync::{Notify, Semaphore};

use crate::cache::{make_cache_key, ByteLruCache, ResizeVariant};
use crate::config::{LocationConfig, OutputFormat};
use crate::ffi;
use crate::scanner::{FileEntry, MediaKind};

pub struct MediaProcessor {
    cache: Arc<ByteLruCache>,
    semaphore: Arc<Semaphore>,
    inflight: Arc<Mutex<HashMap<u64, Arc<Notify>>>>,
}

struct InflightGuard {
    map: Arc<Mutex<HashMap<u64, Arc<Notify>>>>,
    key: u64,
    notify: Arc<Notify>,
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.map.lock() {
            guard.remove(&self.key);
        }
        self.notify.notify_waiters();
    }
}

impl MediaProcessor {
    pub fn new(cache: Arc<ByteLruCache>) -> Self {
        ffi::ensure_heif_initialized();
        let parallelism = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 32);

        Self {
            cache,
            semaphore: Arc::new(Semaphore::new(parallelism)),
            inflight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn cache(&self) -> &ByteLruCache {
        &self.cache
    }

    pub async fn get_resized(
        &self,
        loc: &LocationConfig,
        index: usize,
        entry: &FileEntry,
        variant: ResizeVariant,
    ) -> Result<Bytes> {
        let key = make_cache_key(loc.id, variant, index);

        // 1. Instant lock-light LRU cache hit
        if let Some(cached) = self.cache.get(key) {
            return Ok(cached);
        }

        // 2. Coalesce identical concurrent cache-miss requests
        enum InflightRole {
            Leader(InflightGuard),
            Follower(Arc<Notify>),
        }

        let role = {
            let mut map = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = map.get(&key) {
                InflightRole::Follower(Arc::clone(existing))
            } else {
                let notify = Arc::new(Notify::new());
                map.insert(key, Arc::clone(&notify));
                InflightRole::Leader(InflightGuard {
                    map: Arc::clone(&self.inflight),
                    key,
                    notify,
                })
            }
        };

        if let InflightRole::Follower(notify) = role {
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            // Double-check cache in case leader finished right before enable()
            if let Some(cached) = self.cache.get_quiet(key) {
                return Ok(cached);
            }
            notified.await;
            if let Some(cached) = self.cache.get_quiet(key) {
                return Ok(cached);
            }
            // Fallback if cache capacity was 0 or smaller than blob: compute directly
        } else {
            // Keep `_guard` alive until leader scope ends
            let InflightRole::Leader(_guard) = role else {
                unreachable!()
            };
            return self.compute_and_cache(key, loc, entry, variant).await;
        }

        self.compute_and_cache(key, loc, entry, variant).await
    }

    async fn compute_and_cache(
        &self,
        key: u64,
        loc: &LocationConfig,
        entry: &FileEntry,
        variant: ResizeVariant,
    ) -> Result<Bytes> {
        let _permit = self
            .semaphore
            .clone()
            .acquire_owned()
            .await
            .context("media processor semaphore closed")?;

        if let Some(cached) = self.cache.get_quiet(key) {
            return Ok(cached);
        }

        const WEBP_MAX_SIDE: u32 = 16_383;

        let (target_max_side, decode_hint_max_side, format) = match variant {
            ResizeVariant::Thumb => (loc.thumbsize, loc.thumbsize, loc.format),
            ResizeVariant::Big => (loc.bigsize, loc.bigsize, loc.format),
            ResizeVariant::Full => (WEBP_MAX_SIDE, 0, OutputFormat::Webp),
        };
        let quality = loc.jpeg_quality;
        let file_path: PathBuf = loc.dir_path.join(&*entry.name);
        let kind = entry.kind;

        let blob = match kind {
            MediaKind::Video => {
                extract_video_first_frame(&file_path, target_max_side, quality, format).await?
            }
            MediaKind::Jpeg | MediaKind::Heif | MediaKind::OtherImage => {
                tokio::task::spawn_blocking(move || {
                    process_still_image(
                        &file_path,
                        kind,
                        target_max_side,
                        decode_hint_max_side,
                        quality,
                        format,
                    )
                })
                .await
                .context("image resize worker task panicked")??
            }
        };

        self.cache.insert(key, blob.clone());
        Ok(blob)
    }
}

/// Computes resized `(width, height)` preserving aspect ratio such that `max(w, h) <= max_side`.
/// Never upscales images that are already smaller than `max_side`.
#[inline]
pub fn calc_target_dimensions(src_w: u32, src_h: u32, max_side: u32) -> (u32, u32) {
    let src_w = src_w.max(1);
    let src_h = src_h.max(1);
    let max_side = max_side.max(1);

    if src_w <= max_side && src_h <= max_side {
        return (src_w, src_h);
    }

    if src_w >= src_h {
        let dst_w = max_side;
        let dst_h = (((u64::from(src_h) * u64::from(max_side)) + (u64::from(src_w) / 2))
            / u64::from(src_w))
        .max(1) as u32;
        (dst_w, dst_h)
    } else {
        let dst_h = max_side;
        let dst_w = (((u64::from(src_w) * u64::from(max_side)) + (u64::from(src_h) / 2))
            / u64::from(src_h))
        .max(1) as u32;
        (dst_w, dst_h)
    }
}

fn simd_resize_rgb(src_rgb: &[u8], src_w: u32, src_h: u32, max_side: u32) -> Result<RgbImage> {
    let (dst_w, dst_h) = calc_target_dimensions(src_w, src_h, max_side);
    if dst_w == src_w && dst_h == src_h {
        let expected = (src_w as usize) * (src_h as usize) * 3;
        return RgbImage::from_raw(src_w, src_h, src_rgb[..expected].to_vec())
            .context("failed to construct RgbImage from raw buffer");
    }

    let src_view = FirImageRef::new(src_w, src_h, src_rgb, PixelType::U8x3)
        .context("invalid source RGB buffer for SIMD resize")?;
    let mut dst_img = FirImage::new(dst_w, dst_h, PixelType::U8x3);

    let opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom));
    let mut resizer = Resizer::new();
    resizer
        .resize(&src_view, &mut dst_img, &opts)
        .context("SIMD image resize failed")?;

    RgbImage::from_raw(dst_w, dst_h, dst_img.into_vec())
        .context("failed to wrap resized buffer in RgbImage")
}

fn apply_exif_orientation(rgb: RgbImage, exif_orientation: u8) -> RgbImage {
    if exif_orientation <= 1 || exif_orientation > 8 {
        return rgb;
    }
    let Some(orientation) = Orientation::from_exif(exif_orientation) else {
        return rgb;
    };
    let mut dyn_img = DynamicImage::ImageRgb8(rgb);
    dyn_img.apply_orientation(orientation);
    dyn_img.into_rgb8()
}

fn read_exif_orientation_from_container(file_bytes: &[u8]) -> u8 {
    let mut cursor = Cursor::new(file_bytes);
    let Ok(exif_data) = exif::Reader::new().read_from_container(&mut cursor) else {
        return 1;
    };
    exif_data
        .get_field(Tag::Orientation, In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .map(|v| v as u8)
        .filter(|&v| (1..=8).contains(&v))
        .unwrap_or(1)
}

fn read_exif_orientation_from_heif_block(exif_block: &[u8]) -> u8 {
    if exif_block.len() < 8 {
        return 1;
    }

    // Per ISO/IEC 23008-12 Annex A.2.1: first 4 bytes are big-endian offset to TIFF header
    let offset_from_prefix = 4_usize.saturating_add(u32::from_be_bytes([
        exif_block[0],
        exif_block[1],
        exif_block[2],
        exif_block[3],
    ]) as usize);

    let candidate_slices: [&[u8]; 2] = [
        if offset_from_prefix < exif_block.len() {
            &exif_block[offset_from_prefix..]
        } else {
            &[]
        },
        exif_block,
    ];

    for slice in candidate_slices {
        if let Some(pos) = slice
            .windows(4)
            .take(32)
            .position(|w| w == b"II*\0" || w == b"MM\0*")
        {
            if let Ok(parsed) = exif::Reader::new().read_raw(slice[pos..].to_vec()) {
                if let Some(v) = parsed
                    .get_field(Tag::Orientation, In::PRIMARY)
                    .and_then(|f| f.value.get_uint(0))
                {
                    let o = v as u8;
                    if (1..=8).contains(&o) {
                        return o;
                    }
                }
            }
        }
    }

    1
}

fn encode_output(rgb: &RgbImage, quality: u8, format: OutputFormat) -> Result<Bytes> {
    match format {
        OutputFormat::Webp => {
            ffi::encode_webp_rgb(rgb.as_raw(), rgb.width(), rgb.height(), quality)
        }
        OutputFormat::Jpeg => {
            ffi::encode_jpeg_rgb(rgb.as_raw(), rgb.width(), rgb.height(), quality)
        }
    }
}

fn process_still_image(
    path: &Path,
    kind: MediaKind,
    target_max_side: u32,
    decode_hint_max_side: u32,
    quality: u8,
    format: OutputFormat,
) -> Result<Bytes> {
    let file_bytes =
        fs::read(path).with_context(|| format!("failed to read '{}'", path.display()))?;

    let final_rgb: RgbImage = match kind {
        MediaKind::Jpeg => {
            let orientation = read_exif_orientation_from_container(&file_bytes);
            match ffi::decode_jpeg_scaled(&file_bytes, decode_hint_max_side) {
                Ok(raw) => {
                    let resized =
                        simd_resize_rgb(raw.as_slice(), raw.width, raw.height, target_max_side)?;
                    apply_exif_orientation(resized, orientation)
                }
                Err(_) => {
                    // Fallback to pure-Rust decoder for unusual progressive/CMYK JPEGs
                    decode_and_resize_generic(&file_bytes, target_max_side, Some(orientation))?
                }
            }
        }
        MediaKind::Heif => {
            let decoded = ffi::decode_heif(&file_bytes, decode_hint_max_side)
                .with_context(|| format!("failed to decode HEIF '{}'", path.display()))?;
            let fallback_orientation = if decoded.has_isobmff_transform {
                1
            } else {
                decoded
                    .embedded_exif
                    .as_deref()
                    .map(read_exif_orientation_from_heif_block)
                    .unwrap_or(1)
            };
            let resized = simd_resize_rgb(
                decoded.image.as_slice(),
                decoded.image.width,
                decoded.image.height,
                target_max_side,
            )?;
            apply_exif_orientation(resized, fallback_orientation)
        }
        MediaKind::OtherImage => decode_and_resize_generic(&file_bytes, target_max_side, None)?,
        MediaKind::Video => bail!("internal error: video passed to still image decoder"),
    };

    encode_output(&final_rgb, quality, format)
}

fn decode_and_resize_generic(
    file_bytes: &[u8],
    target_max_side: u32,
    known_exif_orientation: Option<u8>,
) -> Result<RgbImage> {
    let reader = ImageReader::new(Cursor::new(file_bytes))
        .with_guessed_format()
        .context("failed to guess image format")?;
    let mut decoder = reader
        .into_decoder()
        .context("failed to initialize image decoder")?;

    let decoder_orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let dyn_img = DynamicImage::from_decoder(decoder).context("failed to decode image pixels")?;

    // Flatten transparency onto neutral dark gray (#202020) if alpha channel is present
    let rgb = match dyn_img {
        DynamicImage::ImageRgb8(rgb) => rgb,
        other => {
            if other.color().has_alpha() {
                let rgba = other.to_rgba8();
                let mut out = RgbImage::new(rgba.width(), rgba.height());
                for (src, dst) in rgba.pixels().zip(out.pixels_mut()) {
                    let a = u16::from(src[3]);
                    let inv = 255_u16 - a;
                    let bg = 32_u16;
                    dst[0] = ((u16::from(src[0]) * a + bg * inv + 127) / 255) as u8;
                    dst[1] = ((u16::from(src[1]) * a + bg * inv + 127) / 255) as u8;
                    dst[2] = ((u16::from(src[2]) * a + bg * inv + 127) / 255) as u8;
                }
                out
            } else {
                other.to_rgb8()
            }
        }
    };

    let resized = simd_resize_rgb(rgb.as_raw(), rgb.width(), rgb.height(), target_max_side)?;

    if decoder_orientation != Orientation::NoTransforms {
        let mut d = DynamicImage::ImageRgb8(resized);
        d.apply_orientation(decoder_orientation);
        Ok(d.into_rgb8())
    } else {
        let exif_o = known_exif_orientation
            .unwrap_or_else(|| read_exif_orientation_from_container(file_bytes));
        Ok(apply_exif_orientation(resized, exif_o))
    }
}

/// Extracts the first frame of a video file on the fly via `ffmpeg` (auto-applying MP4
/// displaymatrix camera rotation), scales it to `target_max_side`, and encodes to WebP/JPEG.
async fn extract_video_first_frame(
    path: &Path,
    target_max_side: u32,
    quality: u8,
    format: OutputFormat,
) -> Result<Bytes> {
    let scale_filter = format!(
        "scale=w='min({max},iw)':h='min({max},ih)':force_original_aspect_ratio=decrease",
        max = target_max_side.max(16)
    );

    let mut cmd = TokioCommand::new("ffmpeg");
    cmd.kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .arg("-nostdin")
        .arg("-loglevel")
        .arg("error")
        .arg("-threads")
        .arg("2")
        .arg("-i")
        .arg(path)
        .arg("-frames:v")
        .arg("1")
        .arg("-vf")
        .arg(&scale_filter)
        .arg("-f")
        .arg("image2pipe")
        .arg("-vcodec")
        .arg("ppm")
        .arg("-");

    let output = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .with_context(|| format!("ffmpeg timed out extracting frame from '{}'", path.display()))?
        .with_context(|| format!("failed to spawn ffmpeg for '{}'", path.display()))?;

    if !output.status.success() || output.stdout.is_empty() {
        let stderr_msg = String::from_utf8_lossy(&output.stderr);
        bail!(
            "ffmpeg failed on '{}' (status {}): {}",
            path.display(),
            output.status,
            stderr_msg.trim()
        );
    }

    let ppm_bytes = output.stdout;
    tokio::task::spawn_blocking(move || {
        let dyn_img = image::load_from_memory_with_format(&ppm_bytes, ImageFormat::Pnm)
            .context("failed to parse PPM frame output from ffmpeg")?;
        let rgb = dyn_img.into_rgb8();
        let resized = simd_resize_rgb(rgb.as_raw(), rgb.width(), rgb.height(), target_max_side)?;
        encode_output(&resized, quality, format)
    })
    .await
    .context("video frame encode worker panicked")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calc_target_dimensions_16_9_horizontal_and_vertical() {
        // Horizontal 16:9 (4000x2250) -> 300x169
        assert_eq!(calc_target_dimensions(4000, 2250, 300), (300, 169));
        // Vertical 9:16 (2250x4000) -> 169x300
        assert_eq!(calc_target_dimensions(2250, 4000, 300), (169, 300));
        // Bigsize 1500: 4000x2250 -> 1500x844
        assert_eq!(calc_target_dimensions(4000, 2250, 1500), (1500, 844));
        // Small image (800x600) with bigsize 1500 -> never upscaled!
        assert_eq!(calc_target_dimensions(800, 600, 1500), (800, 600));
    }

    #[test]
    fn test_exif_orientations_preserve_corners() {
        // 4x2 asymmetric image: top-left pixel = RED (255,0,0)
        let mut src = RgbImage::new(4, 2);
        src.put_pixel(0, 0, image::Rgb([255, 0, 0]));

        // Orientation 6 = Rotate 90 CW => dimensions become 2x4, top-left (0,0) moves to top-right (1,0)
        let rot90 = apply_exif_orientation(src.clone(), 6);
        assert_eq!((rot90.width(), rot90.height()), (2, 4));
        assert_eq!(rot90.get_pixel(1, 0).0, [255, 0, 0]);

        // Orientation 8 = Rotate 270 CW => dimensions become 2x4, top-left (0,0) moves to bottom-left (0,3)
        let rot270 = apply_exif_orientation(src.clone(), 8);
        assert_eq!((rot270.width(), rot270.height()), (2, 4));
        assert_eq!(rot270.get_pixel(0, 3).0, [255, 0, 0]);

        // Orientation 3 = Rotate 180 => dimensions stay 4x2, top-left (0,0) moves to bottom-right (3,1)
        let rot180 = apply_exif_orientation(src, 3);
        assert_eq!((rot180.width(), rot180.height()), (4, 2));
        assert_eq!(rot180.get_pixel(3, 1).0, [255, 0, 0]);
    }
}
