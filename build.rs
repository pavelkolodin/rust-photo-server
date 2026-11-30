fn main() {
    println!("cargo:rerun-if-changed=c_src/media_bridge.c");

    // First probe with cargo_metadata(false) to gather include directories before compiling static C bridge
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

    let mut build = cc::Build::new();
    build.file("c_src/media_bridge.c");
    build.flag_if_supported("-std=c11");
    build.flag_if_supported("-O3");
    build.flag_if_supported("-Wall");
    build.flag_if_supported("-Wextra");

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

    pkg_config::Config::new().probe("libheif").unwrap();
    pkg_config::Config::new().probe("libwebp").unwrap();
    pkg_config::Config::new().probe("libturbojpeg").unwrap();
}
