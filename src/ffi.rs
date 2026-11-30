use std::ffi::{c_char, c_float, c_int, CStr};
use std::ptr;
use std::sync::Once;

use anyhow::{bail, Result};
use bytes::Bytes;

#[repr(C)]
struct RpsRawImage {
    data: *mut u8,
    width: u32,
    height: u32,
}

extern "C" {
    fn rps_heif_init();
    fn rps_free_buf(ptr: *mut u8);
    fn rps_free_webp_buf(ptr: *mut u8);
    fn rps_free_tj_buf(ptr: *mut u8);

    fn rps_decode_heif(
        file_data: *const u8,
        file_len: usize,
        target_max_side: u32,
        out_img: *mut RpsRawImage,
        out_exif_buf: *mut *mut u8,
        out_exif_len: *mut usize,
        out_has_isobmff_transform: *mut c_int,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> c_int;

    fn rps_decode_jpeg_scaled(
        jpeg_data: *const u8,
        jpeg_len: usize,
        target_max_side: u32,
        out_img: *mut RpsRawImage,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> c_int;

    fn rps_encode_webp_rgb(
        rgb: *const u8,
        width: u32,
        height: u32,
        quality: c_float,
        out_buf: *mut *mut u8,
        out_len: *mut usize,
    ) -> c_int;

    fn rps_encode_jpeg_rgb(
        rgb: *const u8,
        width: u32,
        height: u32,
        quality: c_int,
        out_buf: *mut *mut u8,
        out_len: *mut usize,
    ) -> c_int;
}

static HEIF_INIT: Once = Once::new();

/// Initializes `libheif` once per process so Debian external decoder plugins
/// (`libde265`, `dav1d`) are loaded.
pub fn ensure_heif_initialized() {
    HEIF_INIT.call_once(|| unsafe {
        rps_heif_init();
    });
}

/// Zero-copy RAII owner of a tightly packed RGB24 buffer allocated by C `malloc`.
pub struct RawRgbBuffer {
    ptr: *mut u8,
    len: usize,
    pub width: u32,
    pub height: u32,
}

unsafe impl Send for RawRgbBuffer {}
unsafe impl Sync for RawRgbBuffer {}

impl RawRgbBuffer {
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for RawRgbBuffer {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                rps_free_buf(self.ptr);
            }
            self.ptr = ptr::null_mut();
        }
    }
}

pub struct HeifDecoded {
    pub image: RawRgbBuffer,
    pub embedded_exif: Option<Vec<u8>>,
    pub has_isobmff_transform: bool,
}

fn c_err_to_string(buf: &[c_char]) -> String {
    unsafe {
        CStr::from_ptr(buf.as_ptr())
            .to_string_lossy()
            .into_owned()
    }
}

pub fn decode_heif(file_bytes: &[u8], target_max_side: u32) -> Result<HeifDecoded> {
    ensure_heif_initialized();

    let mut raw = RpsRawImage {
        data: ptr::null_mut(),
        width: 0,
        height: 0,
    };
    let mut exif_ptr: *mut u8 = ptr::null_mut();
    let mut exif_len: usize = 0;
    let mut has_transform: c_int = 0;
    let mut err_buf = [0 as c_char; 256];

    let rc = unsafe {
        rps_decode_heif(
            file_bytes.as_ptr(),
            file_bytes.len(),
            target_max_side,
            &mut raw,
            &mut exif_ptr,
            &mut exif_len,
            &mut has_transform,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };

    let embedded_exif = if !exif_ptr.is_null() {
        let vec = if exif_len > 0 {
            unsafe { std::slice::from_raw_parts(exif_ptr, exif_len).to_vec() }
        } else {
            Vec::new()
        };
        unsafe {
            rps_free_buf(exif_ptr);
        }
        if vec.is_empty() { None } else { Some(vec) }
    } else {
        None
    };

    if rc != 0 || raw.data.is_null() || raw.width == 0 || raw.height == 0 {
        if !raw.data.is_null() {
            unsafe {
                rps_free_buf(raw.data);
            }
        }
        bail!("libheif decode failed: {}", c_err_to_string(&err_buf));
    }

    let len = (raw.width as usize)
        .checked_mul(raw.height as usize)
        .and_then(|px| px.checked_mul(3))
        .expect("RGB buffer byte size fits in usize");

    Ok(HeifDecoded {
        image: RawRgbBuffer {
            ptr: raw.data,
            len,
            width: raw.width,
            height: raw.height,
        },
        embedded_exif,
        has_isobmff_transform: has_transform != 0,
    })
}

pub fn decode_jpeg_scaled(jpeg_bytes: &[u8], target_max_side: u32) -> Result<RawRgbBuffer> {
    let mut raw = RpsRawImage {
        data: ptr::null_mut(),
        width: 0,
        height: 0,
    };
    let mut err_buf = [0 as c_char; 256];

    let rc = unsafe {
        rps_decode_jpeg_scaled(
            jpeg_bytes.as_ptr(),
            jpeg_bytes.len(),
            target_max_side,
            &mut raw,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };

    if rc != 0 || raw.data.is_null() || raw.width == 0 || raw.height == 0 {
        if !raw.data.is_null() {
            unsafe {
                rps_free_buf(raw.data);
            }
        }
        bail!("turbojpeg decode failed: {}", c_err_to_string(&err_buf));
    }

    let len = (raw.width as usize)
        .checked_mul(raw.height as usize)
        .and_then(|px| px.checked_mul(3))
        .expect("RGB buffer byte size fits in usize");

    Ok(RawRgbBuffer {
        ptr: raw.data,
        len,
        width: raw.width,
        height: raw.height,
    })
}

pub fn encode_webp_rgb(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Bytes> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(3))
        .unwrap_or(0);
    if expected == 0 || rgb.len() < expected {
        bail!("invalid RGB buffer size for WebP encoding");
    }

    let mut out_ptr: *mut u8 = ptr::null_mut();
    let mut out_len: usize = 0;

    let rc = unsafe {
        rps_encode_webp_rgb(
            rgb.as_ptr(),
            width,
            height,
            f32::from(quality.clamp(1, 100)),
            &mut out_ptr,
            &mut out_len,
        )
    };

    if rc != 0 || out_ptr.is_null() || out_len == 0 {
        if !out_ptr.is_null() {
            unsafe {
                rps_free_webp_buf(out_ptr);
            }
        }
        bail!("libwebp encoding failed");
    }

    let bytes = Bytes::copy_from_slice(unsafe { std::slice::from_raw_parts(out_ptr, out_len) });
    unsafe {
        rps_free_webp_buf(out_ptr);
    }
    Ok(bytes)
}

pub fn encode_jpeg_rgb(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Bytes> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(3))
        .unwrap_or(0);
    if expected == 0 || rgb.len() < expected {
        bail!("invalid RGB buffer size for JPEG encoding");
    }

    let mut out_ptr: *mut u8 = ptr::null_mut();
    let mut out_len: usize = 0;

    let rc = unsafe {
        rps_encode_jpeg_rgb(
            rgb.as_ptr(),
            width,
            height,
            c_int::from(quality.clamp(1, 100)),
            &mut out_ptr,
            &mut out_len,
        )
    };

    if rc != 0 || out_ptr.is_null() || out_len == 0 {
        if !out_ptr.is_null() {
            unsafe {
                rps_free_tj_buf(out_ptr);
            }
        }
        bail!("turbojpeg encoding failed");
    }

    let bytes = Bytes::copy_from_slice(unsafe { std::slice::from_raw_parts(out_ptr, out_len) });
    unsafe {
        rps_free_tj_buf(out_ptr);
    }
    Ok(bytes)
}
