use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=c_src/media_bridge.c");
    println!("cargo:rerun-if-changed=build.rs");

    // Probe with cargo_metadata(false) to gather include directories before compiling
    // the static C bridge.
    let heif_inc = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("libheif")
        .expect("libheif not found via pkg-config. On Debian 13 install: sudo apt install libheif-dev pkg-config");

    let webp_inc = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("libwebp")
        .expect("libwebp not found via pkg-config. On Debian 13 install: sudo apt install libwebp-dev pkg-config");

    let turbojpeg_inc = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("libturbojpeg")
        .expect("libturbojpeg not found via pkg-config. On Debian 13 install: sudo apt install libturbojpeg0-dev pkg-config");

    // ---------------------------------------------------------------------
    // Feature detection for the libheif headers that are actually installed.
    //
    // libheif is a moving target: between 1.12 (Ubuntu 22.04), 1.15 (Debian 12),
    // 1.17 (Ubuntu 24.04) and 1.23 (Debian 13) functions are added, the struct
    // `heif_decoding_options` grows new fields in the middle, and the headers are
    // split into many small files (1.19+). Instead of hardcoding assumptions we
    // look at the real header text and tell the C compiler what it may use.
    // ---------------------------------------------------------------------
    let heif_version = detect_libheif_version(&heif_inc.include_paths);
    let heif_major = heif_version.as_ref().map(|v| v.0).unwrap_or(0);
    let heif_minor = heif_version.as_ref().map(|v| v.1).unwrap_or(0);

    let headers_text = concat_heif_headers(&heif_inc.include_paths);
    let macro_text = concat_heif_macros(&heif_inc.include_paths);
    let has_thread_setting = headers_text.contains("heif_context_set_max_decoding_threads(");
    let has_metadata_with_size = headers_text.contains("heif_image_handle_get_metadata_with_size(");
    // The setter arrives *as a macro* in libheif 1.20+, so macros must be inspected too.
    let has_heif_init = headers_text.contains("heif_init(") || macro_text.contains("define heif_init");
    let has_transform_properties =
        headers_text.contains("heif_item_get_transformation_properties(");
    let has_options_setters =
        headers_text.contains("heif_decoding_options_set_convert_hdr_to_8bit(")
            || macro_text.contains("#define heif_decoding_options_set_convert_hdr_to_8bit");

    match &heif_version {
        Some((maj, min, pat)) => println!(
            "cargo:warning=libheif {maj}.{min}.{pat} headers detected \
             (threads-setting={has_thread_setting}, transform-properties={has_transform_properties}, \
             metadata_with_size={has_metadata_with_size}, decoding-options-setters={has_options_setters})"
        ),
        None => println!(
            "cargo:warning=could not parse libheif version from headers; \
             assuming >= 1.20 API"
        ),
    }

    // Minimum supported version: the code relies on heif_decoding_options_alloc,
    // heif_image_handle_get_metadata_size and heif_get_version_number.
    if heif_major > 0 && (heif_major, heif_minor) < (1, 12) {
        panic!(
            "libheif {heif_major}.{heif_minor} is too old: this project needs libheif >= 1.12 \
             (Debian 12+, Ubuntu 22.04+)."
        );
    }

    let mut build = cc::Build::new();
    build.file("c_src/media_bridge.c");
    build.flag_if_supported("-std=c11");
    build.flag_if_supported("-O3");
    build.flag_if_supported("-Wall");
    build.flag_if_supported("-Wextra");

    // Pass the detected capabilities to the C preprocessor. Each one can also be
    // overridden manually, e.g. RPS_LIBHEIF_HAVE_THREAD_SETTING=1 cargo build
    let mut cap_flag = |name: &str, value: bool| {
        if std::env::var(name).is_err() {
            build.define(name, Some(if value { "1" } else { "0" }));
        }
    };
    // Optional libheif functions are resolved with dlsym at run time by default, so the
    // resulting binary also works with a *different* libheif version than the one it was
    // compiled against. Set the variable to 2 to hard-pin the direct call instead.
    cap_flag("RPS_LIBHEIF_HAVE_THREAD_SETTING", false);
    let _ = (has_thread_setting, has_transform_properties);
    cap_flag("RPS_LIBHEIF_HAVE_INIT", has_heif_init);
    cap_flag("RPS_LIBHEIF_HAVE_METADATA_WITH_SIZE", has_metadata_with_size);
    cap_flag("RPS_LIBHEIF_HAVE_DECODING_OPTIONS_SETTERS", has_options_setters);
    // `heif_decoding_options` exposes plain struct fields (no setters) up to libheif 1.23.
    // Writing them is safe there because the struct always comes from
    // heif_decoding_options_alloc(), whose size is defined by the linked library.
    cap_flag(
        "RPS_LIBHEIF_DECODING_OPTIONS_DIRECT_FIELDS",
        !has_options_setters,
    );
    // Only declare heif_image_handle_get_metadata_with_size() when the *linked* headers
    // (sysroot / pkg-config of the target system) actually provide it.
    let target_heif_version = std::env::var("RPS_LIBHEIF_VERSION")
        .ok()
        .and_then(|raw| {
            let mut it = raw.split('.');
            Some((
                it.next()?.trim().parse::<u32>().ok()?,
                it.next().unwrap_or("0").trim().parse::<u32>().ok()?,
            ))
        });
    let metadata_with_size_header = target_heif_version
        .as_ref()
        .map(|(maj, min)| (*maj, *min) >= (1, 19))
        .unwrap_or(false);
    cap_flag(
        "RPS_LIBHEIF_METADATA_WITH_SIZE_HEADER",
        metadata_with_size_header,
    );

    for path in heif_inc
        .include_paths
        .iter()
        .chain(webp_inc.include_paths.iter())
        .chain(turbojpeg_inc.include_paths.iter())
    {
        build.include(path);
    }

    // Emit -lrps_media_bridge BEFORE shared libs so GNU ld --as-needed resolves symbols in one pass
    build.compile("rps_media_bridge");

    // libheif before 1.16 was built without dlopen support in some distros, but the
    // dynamic lookup we use for optional functions lives in glibc itself.
    println!("cargo:rustc-link-lib=dl");

    pkg_config::Config::new().probe("libheif").unwrap();
    pkg_config::Config::new().probe("libwebp").unwrap();
    pkg_config::Config::new().probe("libturbojpeg").unwrap();
}

/// Reads `LIBHEIF_VERSION "X.Y.Z"` from the installed `heif_version.h`.
fn detect_libheif_version(include_paths: &[PathBuf]) -> Option<(u32, u32, u32)> {
    for dir in include_paths {
        for rel in ["libheif/heif_version.h", "heif_version.h"] {
            let candidate = dir.join(rel);
            if let Ok(text) = fs::read_to_string(&candidate) {
                if let Some(v) = parse_version_define(&text) {
                    return Some(v);
                }
            }
        }
    }
    // Fallback: parse the runtime version reported by pkg-config output ordering is not
    // reliable, so just give up and let the C side use its own LIBHEIF_HAVE_VERSION().
    None
}

/// Concatenates preprocessor macro definitions (not function bodies) of libheif headers.
fn concat_heif_macros(include_paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for dir in include_paths {
        for d in [dir.join("libheif"), dir.clone()] {
            let Ok(entries) = fs::read_dir(&d) else { continue };
            let mut files: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().map(|e| e == "h").unwrap_or(false)
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.starts_with("heif"))
                            .unwrap_or(false)
                })
                .collect();
            files.sort();
            for f in files {
                if let Ok(text) = fs::read_to_string(&f) {
                    for line in text.lines() {
                        if line.starts_with("#define") || line.starts_with("# define") {
                            out.push_str(line);
                            out.push('\n');
                        }
                    }
                }
            }
        }
    }
    out
}

fn parse_version_define(text: &str) -> Option<(u32, u32, u32)> {
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with("#define LIBHEIF_VERSION ") {
            continue;
        }
        let value = line.split('"').nth(1)?;
        let mut it = value.split('.');
        let maj = it.next()?.trim().parse().ok()?;
        let min = it.next()?.trim().parse().ok()?;
        let pat = it.next().unwrap_or("0").trim().parse().unwrap_or(0);
        return Some((maj, min, pat));
    }
    None
}

/// Concatenates every `heif*.h` of the installed libheif package.
///
/// Needed because since libheif 1.19 the API is split into `heif_context.h`,
/// `heif_decoding.h`, ... and a symbol may live in any of them.
fn concat_heif_headers(include_paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for dir in include_paths {
        let heif_dir = dir.join("libheif");
        let dirs = [heif_dir, dir.clone()];
        for d in dirs {
            let Ok(entries) = fs::read_dir(&d) else { continue };
            let mut files: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().map(|e| e == "h").unwrap_or(false)
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.starts_with("heif"))
                            .unwrap_or(false)
                })
                .collect();
            files.sort();
            for f in files {
                if let Ok(text) = fs::read_to_string(&f) {
                    out.push_str(&text);
                    out.push('\n');
                }
            }
        }
    }
    out
}

#[allow(dead_code)]
fn exists(path: &Path) -> bool {
    path.exists()
}
