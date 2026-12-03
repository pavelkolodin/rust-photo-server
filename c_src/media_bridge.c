#define _GNU_SOURCE
#include <dlfcn.h>

#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

#include <libheif/heif.h>
/* NOTE: heif_properties.h is deliberately NOT included. It exists only since libheif
 * 1.17 (Ubuntu 22.04 ships 1.12, Debian 12 ships 1.15 and has no such header), and the
 * single function we need from it is resolved with dlsym below. */
#include <webp/encode.h>
#include <webp/types.h>
#include <turbojpeg.h>

/*
 * libheif <= 1.18 declares its types only as `struct heif_error { ... };` (no typedefs),
 * while 1.19+ provides both. C11 allows identical typedef redefinitions, so declaring
 * them unconditionally keeps one source file valid against every libheif from 1.12 to
 * the current release. Without this, code written for Debian 13 fails on Ubuntu 24.04
 * with "unknown type name 'heif_error'" / "unknown type name 'heif_context'".
 */
typedef struct heif_error heif_error;
typedef struct heif_context heif_context;
typedef struct heif_image_handle heif_image_handle;
typedef struct heif_image heif_image;
typedef struct heif_decoding_options heif_decoding_options;
typedef enum heif_colorspace heif_colorspace;
typedef enum heif_chroma heif_chroma;

/*
 * libheif is extremely version-dependent, but the *runtime* library and the *compile-time*
 * headers can disagree (e.g. headers from Ubuntu 24.04 = 1.17 used against a mixed system,
 * or simply a binary built on Debian 13 deployed to an older host). Optional functions are
 * therefore resolved with dlsym and only called when the symbol really exists.
 */
#include <dlfcn.h>

static void* rps_sym(const char* name) {
    return dlsym(RTLD_DEFAULT, name);
}

/* Kept for optional-feature probes (e.g. libheif >= 1.24 decoding-option setters). */
#if defined(__GNUC__)
__attribute__((unused))
#endif
static int rps_has_symbol(const char* name) {
    return rps_sym(name) != NULL;
}

/* Cap the number of decoder threads (heif_context_set_max_decoding_threads, libheif 1.13+). */
typedef void (*rps_set_threads_fn)(struct heif_context*, int);

static void rps_set_decoding_threads(struct heif_context* ctx, int max_threads) {
#if defined(RPS_LIBHEIF_HAVE_THREAD_SETTING) && RPS_LIBHEIF_HAVE_THREAD_SETTING == 2
    heif_context_set_max_decoding_threads(ctx, max_threads); /* pinned by the build */
#else
    rps_set_threads_fn fn = (rps_set_threads_fn)rps_sym("heif_context_set_max_decoding_threads");
    if (fn != NULL) {
        fn(ctx, max_threads);
    }
#endif
}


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

/*
 * Single place where every libheif error is checked. The heif_error value is passed
 * through a call boundary, which keeps it genuinely "used" for the optimizer and
 * silences -Wunused-but-set-variable emitted by some GCC versions/build flags
 * (the `if (err.code != heif_error_Ok)` check alone can be optimized away on builds
 * where the failure branch is proven unreachable).
 * Returns 1 when the operation succeeded, 0 otherwise (error text is copied to err_buf).
 */

/*
 * Read the interleaved pixel plane. libheif 1.20 replaced heif_image_get_plane_readonly()
 * (int stride) with heif_image_get_plane_readonly2() (size_t stride); both are resolved at
 * run time so that a binary built against newer headers also starts on older libraries
 * (a direct reference to the 1.20 symbol makes the dynamic loader abort with
 * "undefined symbol: heif_image_get_plane_readonly2" before main() even runs).
 */
typedef const uint8_t* (*rps_get_plane2_fn)(const struct heif_image*, enum heif_channel, size_t*);
typedef const uint8_t* (*rps_get_plane_fn)(const struct heif_image*, enum heif_channel, int*);

static const uint8_t* rps_image_plane(const struct heif_image* img, enum heif_channel channel,
                                      size_t* stride_out) {
    *stride_out = 0;
    rps_get_plane2_fn fn2 = (rps_get_plane2_fn)rps_sym("heif_image_get_plane_readonly2");
    if (fn2 != NULL) {
        size_t stride = 0;
        const uint8_t* plane = fn2(img, channel, &stride);
        *stride_out = stride;
        return plane;
    }
    rps_get_plane_fn fn1 = (rps_get_plane_fn)rps_sym("heif_image_get_plane_readonly");
    if (fn1 != NULL) {
        int stride = 0;
        const uint8_t* plane = fn1(img, channel, &stride);
        *stride_out = stride > 0 ? (size_t)stride : 0;
        return plane;
    }
    return NULL;
}

/*
 * Does the primary item carry ISOBMFF geometric transformations (irot / imir / clap)?
 * The API exists since libheif 1.17 (heif_item_get_transformation_properties). It is
 * resolved at run time so that a binary built on a newer distribution still starts and
 * works on an older libheif (where the answer is simply "unknown" -> 0, and the caller
 * falls back to the EXIF orientation found in the embedded Exif block).
 */
typedef int (*rps_transform_props_fn)(const struct heif_context*, heif_item_id, uint32_t*, int);

static int rps_has_isobmff_transforms(struct heif_context* ctx, heif_item_id item_id) {
    rps_transform_props_fn fn =
        (rps_transform_props_fn)rps_sym("heif_item_get_transformation_properties");
    if (fn == NULL) {
        return 0; /* library too old to know: rely on EXIF orientation */
    }
    return fn(ctx, item_id, NULL, 0) > 0;
}

/*
 * The C struct `heif_decoding_options` is filled in by the *library* (heif_decoding_options_alloc),
 * but its field offsets are baked into our binary from the *headers*. If a binary compiled on
 * one distribution runs against a libheif of a different minor version (e.g. built on Debian 13
 * with 1.23 headers, deployed to a host with 1.17), writing those fields would corrupt the
 * neighbouring flags. Therefore struct writes happen only when the runtime library has the
 * very same major.minor as the headers we compiled against. heif_get_version_number() exists
 * since libheif 1.4, so it is always available.
 */
#if defined(__GNUC__)
__attribute__((unused))
#endif
static int rps_runtime_matches_headers(void) {
    return heif_get_version_number() == LIBHEIF_NUMERIC_VERSION;
}

static int rps_heif_ok(heif_error err, char* err_buf, size_t err_cap) {
    if (err.code == heif_error_Ok) {
        return 1;
    }
    write_err(err_buf, err_cap, err.message);
    return 0;
}

/*
 * heif_init()/heif_deinit() (needed to load decoder plugins such as libde265/dav1d on
 * Debian/Ubuntu) appeared in libheif 1.17. On older libraries decoding works without it,
 * and the global initialization is purely optional, so we resolve it at run time.
 */
typedef int (*rps_heif_init_fn)(void*);

void rps_heif_init(void) {
#if !defined(RPS_LIBHEIF_HAVE_INIT) || RPS_LIBHEIF_HAVE_INIT == 0
    rps_heif_init_fn fn = (rps_heif_init_fn)rps_sym("heif_init");
    if (fn != NULL) {
        fn(NULL);
    }
#else
    heif_init(NULL);
#endif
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

    struct heif_context* ctx = heif_context_alloc();
    if (ctx == NULL) {
        write_err(err_buf, err_cap, "heif_context_alloc failed");
        return -1;
    }

    rps_set_decoding_threads(ctx, 2);

    struct heif_image_handle* primary_handle = NULL;
    struct heif_image_handle* thumb_handle = NULL;
    struct heif_decoding_options* dec_opts = NULL;
    struct heif_image* himg = NULL;
    int rc = -1;

    if (!rps_heif_ok(
            heif_context_read_from_memory_without_copy(ctx, file_data, file_len, NULL),
            err_buf,
            err_cap
        )) {
        goto cleanup;
    }

    if (!rps_heif_ok(
            heif_context_get_primary_image_handle(ctx, &primary_handle),
            err_buf,
            err_cap
        )
        || primary_handle == NULL) {
        goto cleanup;
    }

    heif_item_id primary_id = 0;
    int has_transform = 0;
    if (rps_heif_ok(heif_context_get_primary_image_ID(ctx, &primary_id), NULL, 0)) {
        has_transform = rps_has_isobmff_transforms(ctx, primary_id);
    }
    /* On libheif < 1.17 (and whenever the symbol is missing) has_transform stays 0, so
     * the embedded Exif orientation is used below; containers that carry both irot and
     * Exif orientation could then be rotated twice - the documented price of support
     * for those old libraries. */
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
#if !defined(RPS_LIBHEIF_HAVE_METADATA_WITH_SIZE) || RPS_LIBHEIF_HAVE_METADATA_WITH_SIZE == 0
#  if LIBHEIF_HAVE_VERSION(1, 19, 0) && defined(RPS_LIBHEIF_METADATA_WITH_SIZE_HEADER) \
      && RPS_LIBHEIF_METADATA_WITH_SIZE_HEADER == 1
#    define RPS_HEIF_GET_METADATA(h, id, buf, sz) \
                    heif_image_handle_get_metadata_with_size((h), (id), (buf), (sz))
#  else
                    /* Header offers only the classic call (libheif <= 1.23); the buffer
                     * was allocated with exactly heif_image_handle_get_metadata_size(). */
#    define RPS_HEIF_GET_METADATA(h, id, buf, sz) heif_image_handle_get_metadata((h), (id), (buf))
#  endif
#else
#  define RPS_HEIF_GET_METADATA(h, id, buf, sz) \
                    heif_image_handle_get_metadata_with_size((h), (id), (buf), (sz))
#endif
                    const int metadata_read_ok = rps_heif_ok(
                        RPS_HEIF_GET_METADATA(primary_handle, exif_id, exif_mem, meta_sz),
                        NULL,
                        0
                    );
#undef RPS_HEIF_GET_METADATA
                    if (metadata_read_ok) {
                        *out_exif_buf = exif_mem;
                        *out_exif_len = meta_sz;
                    } else {
                        free(exif_mem);
                    }
                }
            }
        }
    }

    const struct heif_image_handle* decode_target = primary_handle;

    /* Check if embedded HEIF thumbnail satisfies target_max_side with matching orientation */
    int pw = heif_image_handle_get_width(primary_handle);
    int ph = heif_image_handle_get_height(primary_handle);
    if (pw > 0 && ph > 0 && target_max_side > 0) {
        heif_item_id thumb_id = 0;
        int n_thumbs = heif_image_handle_get_list_of_thumbnail_IDs(primary_handle, &thumb_id, 1);
        if (n_thumbs > 0) {
            if (rps_heif_ok(
                    heif_image_handle_get_thumbnail(primary_handle, thumb_id, &thumb_handle),
                    NULL,
                    0
                )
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
        /* The struct layout of `heif_decoding_options` changed between libheif releases
         * (new fields inserted in the middle), therefore:
         *   1. it is *never* created on the stack, only via heif_decoding_options_alloc(),
         *      which is the pattern documented by libheif itself;
         *   2. its fields are written only when the installed headers expose them and no
         *      setter exists (libheif <= 1.23), otherwise the official setters are used
         *      (libheif >= 1.24). If neither is available the alloc() defaults are kept.
         * Which branch is compiled is decided by build.rs from the real header text, so
         * no version-number guessing happens here. */
#if defined(RPS_LIBHEIF_HAVE_DECODING_OPTIONS_SETTERS) && RPS_LIBHEIF_HAVE_DECODING_OPTIONS_SETTERS == 1
        heif_decoding_options_set_ignore_transformations(dec_opts, 0);
        heif_decoding_options_set_convert_hdr_to_8bit(dec_opts, 1);
#elif defined(RPS_LIBHEIF_DECODING_OPTIONS_DIRECT_FIELDS) && RPS_LIBHEIF_DECODING_OPTIONS_DIRECT_FIELDS == 1
        /* ignore_transformations = 0  -> ISOBMFF irot/imir/clap are applied by libheif;
         * convert_hdr_to_8bit = 1      -> 10/12-bit HDR photos come out as 8-bit RGB.
         * Written only when the runtime library matches the headers we compiled against,
         * otherwise the struct offsets could belong to a different libheif layout. */
        if (rps_runtime_matches_headers()) {
            dec_opts->ignore_transformations = 0;
            dec_opts->convert_hdr_to_8bit = 1;
        }
#else
        (void)dec_opts; /* keep defaults provided by heif_decoding_options_alloc() */
#endif
    }

    int decoded_ok = rps_heif_ok(
        heif_decode_image(
            decode_target,
            &himg,
            heif_colorspace_RGB,
            heif_chroma_interleaved_RGB,
            dec_opts
        ),
        err_buf,
        err_cap
    );
    if (!decoded_ok || himg == NULL) {
        /* If thumbnail decode failed for any reason, retry primary handle */
        if (decode_target == thumb_handle) {
            decoded_ok = rps_heif_ok(
                heif_decode_image(
                    primary_handle,
                    &himg,
                    heif_colorspace_RGB,
                    heif_chroma_interleaved_RGB,
                    dec_opts
                ),
                err_buf,
                err_cap
            );
        }
        if (!decoded_ok || himg == NULL) {
            goto cleanup;
        }
    }

    int w = heif_image_get_width(himg, heif_channel_interleaved);
    int h = heif_image_get_height(himg, heif_channel_interleaved);
    if (w <= 0 || h <= 0 || w > 32768 || h > 32768) {
        write_err(err_buf, err_cap, "decoded HEIF has invalid dimensions");
        goto cleanup;
    }

    size_t stride = 0;
    const uint8_t* plane = rps_image_plane(himg, heif_channel_interleaved, &stride);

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
