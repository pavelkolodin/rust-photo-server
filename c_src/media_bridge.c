#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

#include <libheif/heif.h>
#include <libheif/heif_properties.h>
#include <webp/encode.h>
#include <webp/types.h>
#include <turbojpeg.h>

typedef struct RpsRawImage {
    uint8_t* data;
    uint32_t width;
    uint32_t height;
} RpsRawImage;

static void write_err(char* err_buf, size_t err_cap, const char* msg) {
    if (err_buf != NULL && err_cap > 0) {
        if (msg == NULL) {
            msg = "unknown error";
        }
        snprintf(err_buf, err_cap, "%s", msg);
    }
}

void rps_heif_init(void) {
    heif_init(NULL);
}

void rps_free_buf(uint8_t* ptr) {
    if (ptr != NULL) {
        free(ptr);
    }
}

void rps_free_webp_buf(uint8_t* ptr) {
    if (ptr != NULL) {
        WebPFree(ptr);
    }
}

void rps_free_tj_buf(uint8_t* ptr) {
    if (ptr != NULL) {
        tjFree(ptr);
    }
}

/*
 * Decode HEIC / HEIF / AVIF buffer into tightly packed 8-bit RGB24.
 * - Automatically applies ISOBMFF geometric transformations (irot, imir, clap).
 * - Converts 10/12-bit HDR smartphone photos to 8-bit RGB.
 * - Uses embedded HEIF thumbnail if its resolution >= target_max_side and orientation matches.
 * - If no ISOBMFF transform properties exist on the primary item, extracts embedded Exif block
 *   (if present) so the caller can apply fallback EXIF Orientation.
 */
int rps_decode_heif(
    const uint8_t* file_data,
    size_t file_len,
    uint32_t target_max_side,
    RpsRawImage* out_img,
    uint8_t** out_exif_buf,
    size_t* out_exif_len,
    int* out_has_isobmff_transform,
    char* err_buf,
    size_t err_cap
) {
    if (out_img == NULL || file_data == NULL || file_len == 0) {
        write_err(err_buf, err_cap, "invalid arguments to rps_decode_heif");
        return -1;
    }

    out_img->data = NULL;
    out_img->width = 0;
    out_img->height = 0;
    if (out_exif_buf) *out_exif_buf = NULL;
    if (out_exif_len) *out_exif_len = 0;
    if (out_has_isobmff_transform) *out_has_isobmff_transform = 0;

    heif_context* ctx = heif_context_alloc();
    if (ctx == NULL) {
        write_err(err_buf, err_cap, "heif_context_alloc failed");
        return -1;
    }

    heif_context_set_max_decoding_threads(ctx, 2);

    heif_image_handle* primary_handle = NULL;
    heif_image_handle* thumb_handle = NULL;
    heif_decoding_options* dec_opts = NULL;
    heif_image* himg = NULL;
    int rc = -1;

    heif_error err = heif_context_read_from_memory_without_copy(ctx, file_data, file_len, NULL);
    if (err.code != heif_error_Ok) {
        write_err(err_buf, err_cap, err.message);
        goto cleanup;
    }

    err = heif_context_get_primary_image_handle(ctx, &primary_handle);
    if (err.code != heif_error_Ok || primary_handle == NULL) {
        write_err(err_buf, err_cap, err.message);
        goto cleanup;
    }

    heif_item_id primary_id = 0;
    int has_transform = 0;
    if (heif_context_get_primary_image_ID(ctx, &primary_id).code == heif_error_Ok) {
        int n_props = heif_item_get_transformation_properties(ctx, primary_id, NULL, 0);
        if (n_props > 0) {
            has_transform = 1;
        }
    }
    if (out_has_isobmff_transform) {
        *out_has_isobmff_transform = has_transform;
    }

    /* Extract embedded Exif only if container lacks irot/imir/clap boxes */
    if (!has_transform && out_exif_buf != NULL && out_exif_len != NULL) {
        heif_item_id exif_id = 0;
        int n_exif = heif_image_handle_get_list_of_metadata_block_IDs(
            primary_handle, "Exif", &exif_id, 1
        );
        if (n_exif > 0) {
            size_t meta_sz = heif_image_handle_get_metadata_size(primary_handle, exif_id);
            if (meta_sz > 4 && meta_sz < (16u * 1024u * 1024u)) {
                uint8_t* exif_mem = (uint8_t*)malloc(meta_sz);
                if (exif_mem != NULL) {
                    heif_error merr = heif_image_handle_get_metadata(primary_handle, exif_id, exif_mem);
                    if (merr.code == heif_error_Ok) {
                        *out_exif_buf = exif_mem;
                        *out_exif_len = meta_sz;
                    } else {
                        free(exif_mem);
                    }
                }
            }
        }
    }

    const heif_image_handle* decode_target = primary_handle;

    /* Check if embedded HEIF thumbnail satisfies target_max_side with matching orientation */
    int pw = heif_image_handle_get_width(primary_handle);
    int ph = heif_image_handle_get_height(primary_handle);
    if (pw > 0 && ph > 0 && target_max_side > 0) {
        heif_item_id thumb_id = 0;
        int n_thumbs = heif_image_handle_get_list_of_thumbnail_IDs(primary_handle, &thumb_id, 1);
        if (n_thumbs > 0) {
            if (heif_image_handle_get_thumbnail(primary_handle, thumb_id, &thumb_handle).code == heif_error_Ok
                && thumb_handle != NULL) {
                int tw = heif_image_handle_get_width(thumb_handle);
                int th = heif_image_handle_get_height(thumb_handle);
                uint32_t tmax = (uint32_t)(tw > th ? tw : th);
                if (tw > 0 && th > 0 && tmax >= target_max_side && ((pw >= ph) == (tw >= th))) {
                    int64_t lhs = (int64_t)pw * (int64_t)th;
                    int64_t rhs = (int64_t)tw * (int64_t)ph;
                    int64_t diff = lhs > rhs ? (lhs - rhs) : (rhs - lhs);
                    if (diff * 20 <= lhs) {
                        decode_target = thumb_handle;
                    }
                }
            }
        }
    }

    dec_opts = heif_decoding_options_alloc();
    if (dec_opts != NULL) {
        dec_opts->ignore_transformations = 0;
        dec_opts->convert_hdr_to_8bit = 1;
    }

    err = heif_decode_image(
        decode_target,
        &himg,
        heif_colorspace_RGB,
        heif_chroma_interleaved_RGB,
        dec_opts
    );
    if (err.code != heif_error_Ok || himg == NULL) {
        /* If thumbnail decode failed for any reason, retry primary handle */
        if (decode_target == thumb_handle) {
            err = heif_decode_image(
                primary_handle,
                &himg,
                heif_colorspace_RGB,
                heif_chroma_interleaved_RGB,
                dec_opts
            );
        }
        if (err.code != heif_error_Ok || himg == NULL) {
            write_err(err_buf, err_cap, err.message);
            goto cleanup;
        }
    }

    int w = heif_image_get_width(himg, heif_channel_interleaved);
    int h = heif_image_get_height(himg, heif_channel_interleaved);
    if (w <= 0 || h <= 0 || w > 32768 || h > 32768) {
        write_err(err_buf, err_cap, "decoded HEIF has invalid dimensions");
        goto cleanup;
    }

#if LIBHEIF_HAVE_VERSION(1, 20, 0)
    size_t stride = 0;
    const uint8_t* plane = heif_image_get_plane_readonly2(himg, heif_channel_interleaved, &stride);
#else
    int stride_i = 0;
    const uint8_t* plane = heif_image_get_plane_readonly(himg, heif_channel_interleaved, &stride_i);
    size_t stride = stride_i > 0 ? (size_t)stride_i : 0;
#endif

    size_t row_bytes = (size_t)w * 3u;
    if (plane == NULL || stride < row_bytes) {
        write_err(err_buf, err_cap, "heif_image_get_plane_readonly returned invalid plane");
        goto cleanup;
    }

    size_t total_bytes = row_bytes * (size_t)h;
    uint8_t* rgb = (uint8_t*)malloc(total_bytes);
    if (rgb == NULL) {
        write_err(err_buf, err_cap, "out of memory allocating HEIF RGB buffer");
        goto cleanup;
    }

    if (stride == row_bytes) {
        memcpy(rgb, plane, total_bytes);
    } else {
        for (size_t y = 0; y < (size_t)h; y++) {
            memcpy(rgb + y * row_bytes, plane + y * stride, row_bytes);
        }
    }

    out_img->data = rgb;
    out_img->width = (uint32_t)w;
    out_img->height = (uint32_t)h;
    rc = 0;

cleanup:
    if (rc != 0 && out_exif_buf != NULL && *out_exif_buf != NULL) {
        free(*out_exif_buf);
        *out_exif_buf = NULL;
        if (out_exif_len) *out_exif_len = 0;
    }
    if (himg != NULL) heif_image_release(himg);
    if (dec_opts != NULL) heif_decoding_options_free(dec_opts);
    if (thumb_handle != NULL) heif_image_handle_release(thumb_handle);
    if (primary_handle != NULL) heif_image_handle_release(primary_handle);
    heif_context_free(ctx);
    return rc;
}

/*
 * Decode JPEG using libjpeg-turbo with hardware IDCT downscaling (1/8, 1/4, 3/8, 1/2, ...).
 * Selects the smallest DCT scaling factor whose output max side is still >= target_max_side.
 */
int rps_decode_jpeg_scaled(
    const uint8_t* jpeg_data,
    size_t jpeg_len,
    uint32_t target_max_side,
    RpsRawImage* out_img,
    char* err_buf,
    size_t err_cap
) {
    if (jpeg_data == NULL || jpeg_len == 0 || out_img == NULL) {
        write_err(err_buf, err_cap, "invalid arguments to rps_decode_jpeg_scaled");
        return -1;
    }

    out_img->data = NULL;
    out_img->width = 0;
    out_img->height = 0;

    tjhandle tj = tjInitDecompress();
    if (tj == NULL) {
        write_err(err_buf, err_cap, "tjInitDecompress failed");
        return -1;
    }

    int width = 0, height = 0, subsamp = 0, colorspace = 0;
    if (tjDecompressHeader3(tj, jpeg_data, (unsigned long)jpeg_len, &width, &height, &subsamp, &colorspace) != 0) {
        write_err(err_buf, err_cap, tjGetErrorStr2(tj));
        tjDestroy(tj);
        return -1;
    }

    if (width <= 0 || height <= 0 || width > 32768 || height > 32768) {
        write_err(err_buf, err_cap, "JPEG dimensions out of bounds");
        tjDestroy(tj);
        return -1;
    }

    int scaled_w = width;
    int scaled_h = height;
    uint32_t orig_max = (uint32_t)(width > height ? width : height);

    if (target_max_side > 0 && orig_max > target_max_side) {
        int num_factors = 0;
        const tjscalingfactor* factors = tjGetScalingFactors(&num_factors);
        if (factors != NULL && num_factors > 0) {
            int best_w = width;
            int best_h = height;
            for (int i = 0; i < num_factors; i++) {
                if (factors[i].num > factors[i].denom || factors[i].denom <= 0) {
                    continue; /* Never DCT-upscale */
                }
                int sw = TJSCALED(width, factors[i]);
                int sh = TJSCALED(height, factors[i]);
                uint32_t smax = (uint32_t)(sw > sh ? sw : sh);
                if (smax >= target_max_side && sw < best_w) {
                    best_w = sw;
                    best_h = sh;
                }
            }
            scaled_w = best_w;
            scaled_h = best_h;
        }
    }

    size_t row_bytes = (size_t)scaled_w * 3u;
    size_t total_bytes = row_bytes * (size_t)scaled_h;
    uint8_t* rgb = (uint8_t*)malloc(total_bytes);
    if (rgb == NULL) {
        write_err(err_buf, err_cap, "out of memory allocating JPEG RGB buffer");
        tjDestroy(tj);
        return -1;
    }

    if (tjDecompress2(
            tj,
            jpeg_data,
            (unsigned long)jpeg_len,
            rgb,
            scaled_w,
            (int)row_bytes,
            scaled_h,
            TJPF_RGB,
            TJFLAG_FASTDCT
        ) != 0) {
        /* Some malformed JPEGs have non-fatal warnings; check tjGetErrorCode if available */
        if (tjGetErrorCode(tj) == TJERR_FATAL) {
            write_err(err_buf, err_cap, tjGetErrorStr2(tj));
            free(rgb);
            tjDestroy(tj);
            return -1;
        }
    }

    tjDestroy(tj);
    out_img->data = rgb;
    out_img->width = (uint32_t)scaled_w;
    out_img->height = (uint32_t)scaled_h;
    return 0;
}

/*
 * Encode RGB24 buffer to lossy WebP using libwebp.
 */
int rps_encode_webp_rgb(
    const uint8_t* rgb,
    uint32_t width,
    uint32_t height,
    float quality,
    uint8_t** out_buf,
    size_t* out_len
) {
    if (rgb == NULL || width == 0 || height == 0 || out_buf == NULL || out_len == NULL) {
        return -1;
    }
    *out_buf = NULL;
    *out_len = 0;

    WebPConfig cfg;
    if (!WebPConfigInit(&cfg)) {
        return -1;
    }
    cfg.quality = quality;
    cfg.method = 2; /* Fast server-side encoding with high compression ratio */
    cfg.pass = 1;
    if (!WebPValidateConfig(&cfg)) {
        return -1;
    }

    WebPPicture pic;
    if (!WebPPictureInit(&pic)) {
        return -1;
    }
    pic.use_argb = 0;
    pic.width = (int)width;
    pic.height = (int)height;

    if (!WebPPictureImportRGB(&pic, rgb, (int)(width * 3u))) {
        WebPPictureFree(&pic);
        return -1;
    }

    WebPMemoryWriter writer;
    WebPMemoryWriterInit(&writer);
    pic.writer = WebPMemoryWrite;
    pic.custom_ptr = &writer;

    int ok = WebPEncode(&cfg, &pic);
    WebPPictureFree(&pic);

    if (!ok || writer.mem == NULL || writer.size == 0) {
        WebPMemoryWriterClear(&writer);
        return -1;
    }

    *out_buf = writer.mem;
    *out_len = writer.size;
    return 0;
}

/*
 * Encode RGB24 buffer to JPEG using libjpeg-turbo.
 */
int rps_encode_jpeg_rgb(
    const uint8_t* rgb,
    uint32_t width,
    uint32_t height,
    int quality,
    uint8_t** out_buf,
    size_t* out_len
) {
    if (rgb == NULL || width == 0 || height == 0 || out_buf == NULL || out_len == NULL) {
        return -1;
    }
    *out_buf = NULL;
    *out_len = 0;

    tjhandle tj = tjInitCompress();
    if (tj == NULL) {
        return -1;
    }

    unsigned char* jpeg_buf = NULL;
    unsigned long jpeg_size = 0;
    int rc = tjCompress2(
        tj,
        rgb,
        (int)width,
        (int)(width * 3u),
        (int)height,
        TJPF_RGB,
        &jpeg_buf,
        &jpeg_size,
        TJSAMP_420,
        quality,
        TJFLAG_FASTDCT
    );
    tjDestroy(tj);

    if (rc != 0 || jpeg_buf == NULL || jpeg_size == 0) {
        if (jpeg_buf != NULL) {
            tjFree(jpeg_buf);
        }
        return -1;
    }

    *out_buf = (uint8_t*)jpeg_buf;
    *out_len = (size_t)jpeg_size;
    return 0;
}
