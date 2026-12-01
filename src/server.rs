use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderValue, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::Deserialize;
use tokio::fs::File as TokioFile;
use tokio_util::io::ReaderStream;
use tracing::warn;

use crate::cache::ResizeVariant;
use crate::config::LocationConfig;
use crate::html::{self, ListFilter};
use crate::lists::{normalize_list_name, ListStore};
use crate::media::MediaProcessor;
use crate::scanner::FileEntry;

/// RFC 5987 `attr-char` safe characters that do not need percent-encoding in `filename*=UTF-8''...`
const RFC5987_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'!')
    .remove(b'#')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'-')
    .remove(b'.')
    .remove(b'^')
    .remove(b'_')
    .remove(b'`')
    .remove(b'|')
    .remove(b'~');

pub struct LocationState {
    pub config: LocationConfig,
    pub files: Vec<FileEntry>,
    pub media: Arc<MediaProcessor>,
    /// Named lists (`LIST-*.txt`) of this gallery directory, kept in RAM.
    pub lists: Arc<ListStore>,
}

pub struct RootState {
    pub locations_summary: Vec<(LocationConfig, usize)>,
    pub media: Arc<MediaProcessor>,
}

#[derive(Debug, Deserialize, Default)]
pub struct GalleryQuery {
    pub page: Option<usize>,
    /// Optional list filter (`?list=N`, `?list=unknown`).
    pub list: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct BigViewQuery {
    pub raw: Option<u8>,
    /// Optional list filter inherited from the thumbnail grid.
    pub list: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct ToggleQuery {
    /// Name of the list to toggle membership in.
    pub name: Option<String>,
    /// Current list filter to preserve.
    pub list: Option<String>,
    /// Current gallery page to return to.
    pub page: Option<usize>,
    /// Position in the sequence of the big viewer to return to (if toggled from `big`).
    pub big: Option<usize>,
}

/// Validates a raw `?list=` value coming from the URL.
///
/// Anything that is not a well-formed list name (or the `unknown` pseudo list) is
/// silently ignored, which simply means "no filter applied".
fn sanitize_filter(raw: Option<&str>) -> ListFilter {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.eq_ignore_ascii_case(crate::lists::UNKNOWN_LIST_NAME) {
        return Some(crate::lists::UNKNOWN_LIST_NAME.to_string());
    }
    normalize_list_name(raw)
}

pub fn build_router(
    locations: Vec<Arc<LocationState>>,
    media: Arc<MediaProcessor>,
) -> Router {
    let mut router = Router::new();
    let mut has_root_location = false;

    let mut summary = Vec::with_capacity(locations.len());

    for loc_state in locations {
        let prefix = loc_state.config.url_prefix.clone();
        summary.push((loc_state.config.clone(), loc_state.files.len()));

        if prefix == "/" {
            has_root_location = true;
            router = router
                .route("/", get(handle_gallery).with_state(Arc::clone(&loc_state)))
                .route(
                    "/page/:page",
                    get(handle_gallery_page_path).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    "/th/:id",
                    get(handle_thumb).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    "/big/:id",
                    get(handle_big_viewer).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    "/big_img/:id",
                    get(handle_big_image).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    "/full/:id",
                    get(handle_full).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    "/original/:id",
                    get(handle_original).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    "/tag/:id",
                    get(handle_toggle_tag).with_state(Arc::clone(&loc_state)),
                );
        } else {
            let trailing = format!("{prefix}/");
            let page_route = format!("{prefix}/page/:page");
            let th_route = format!("{prefix}/th/:id");
            let big_route = format!("{prefix}/big/:id");
            let big_img_route = format!("{prefix}/big_img/:id");
            let full_route = format!("{prefix}/full/:id");
            let orig_route = format!("{prefix}/original/:id");
            let tag_route = format!("{prefix}/tag/:id");

            router = router
                .route(
                    &prefix,
                    get(handle_gallery).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    &trailing,
                    get(handle_gallery).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    &page_route,
                    get(handle_gallery_page_path).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    &th_route,
                    get(handle_thumb).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    &big_route,
                    get(handle_big_viewer).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    &big_img_route,
                    get(handle_big_image).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    &full_route,
                    get(handle_full).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    &orig_route,
                    get(handle_original).with_state(Arc::clone(&loc_state)),
                )
                .route(
                    &tag_route,
                    get(handle_toggle_tag).with_state(Arc::clone(&loc_state)),
                );
        }
    }

    if !has_root_location {
        let root_state = Arc::new(RootState {
            locations_summary: summary,
            media,
        });
        router = router.route("/", get(handle_root_index).with_state(root_state));
    }

    router
}

/// Resolves `<index-from-0>` in O(1), with fallback lookup by exact filename if a non-numeric
/// string was requested directly.
fn resolve_file_id<'a>(files: &'a [FileEntry], id: &str) -> Option<(usize, &'a FileEntry)> {
    if let Ok(idx) = id.parse::<usize>() {
        if let Some(entry) = files.get(idx) {
            return Some((idx, entry));
        }
    }
    files
        .iter()
        .enumerate()
        .find(|(_, f)| &*f.name == id)
}

async fn handle_root_index(State(state): State<Arc<RootState>>) -> Html<String> {
    let stats = state.media.cache().stats();
    Html(html::render_root_index(&state.locations_summary, stats))
}

async fn handle_gallery(
    State(state): State<Arc<LocationState>>,
    Query(query): Query<GalleryQuery>,
) -> Html<String> {
    let page = query.page.unwrap_or(1).max(1);
    let filter = sanitize_filter(query.list.as_deref());
    Html(html::render_gallery_page(
        &state.config,
        &state.lists,
        &state.files,
        filter.as_deref(),
        page,
    ))
}

async fn handle_gallery_page_path(
    State(state): State<Arc<LocationState>>,
    AxumPath(page): AxumPath<usize>,
    Query(query): Query<GalleryQuery>,
) -> Html<String> {
    let filter = sanitize_filter(query.list.as_deref());
    Html(html::render_gallery_page(
        &state.config,
        &state.lists,
        &state.files,
        filter.as_deref(),
        page.max(1),
    ))
}

async fn handle_thumb(
    State(state): State<Arc<LocationState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Some((index, entry)) = resolve_file_id(&state.files, &id) else {
        return (StatusCode::NOT_FOUND, "Thumbnail index not found").into_response();
    };

    match state
        .media
        .get_resized(&state.config, index, entry, ResizeVariant::Thumb)
        .await
    {
        Ok(blob) => (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(state.config.format.content_type()),
                ),
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, max-age=600"),
                ),
            ],
            blob,
        )
            .into_response(),
        Err(err) => {
            warn!(
                location = %state.config.url_prefix,
                index,
                file = %entry.name,
                error = %err,
                "Failed to generate thumbnail on the fly"
            );
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                "Failed to render thumbnail",
            )
                .into_response()
        }
    }
}

async fn handle_big_viewer(
    State(state): State<Arc<LocationState>>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<BigViewQuery>,
) -> Response {
    let Some((index, _entry)) = resolve_file_id(&state.files, &id) else {
        return (StatusCode::NOT_FOUND, "Image index not found").into_response();
    };

    if query.raw == Some(1) {
        return serve_big_resized_blob(&state, index).await;
    }

    let filter = sanitize_filter(query.list.as_deref());
    // Navigation sequence: the whole gallery, or only the files of the active list.
    let sequence = html::view_indices(&state.lists, &state.files, filter.as_deref());
    let position = sequence
        .iter()
        .position(|&i| i == index)
        .unwrap_or_else(|| {
            // The file is not part of the filtered subset (e.g. the filter was just
            // changed): fall back to the full gallery sequence so Prev/Next still work.
            index
        });

    if sequence.is_empty() {
        return Html(html::render_big_viewer_page(
            &state.config,
            &state.lists,
            &state.files,
            &[index],
            0,
            filter.as_deref(),
        ))
        .into_response();
    }

    Html(html::render_big_viewer_page(
        &state.config,
        &state.lists,
        &state.files,
        &sequence,
        position,
        filter.as_deref(),
    ))
    .into_response()
}

/// `GET /<prefix>/tag/<index>?name=<list>&list=<filter>&page=<n>&big=<pos>`
///
/// Toggles membership of the file in the given list and redirects the browser back to
/// the page it came from (thumbnail grid or big viewer), preserving filter and page.
/// The modified list is flushed to its `LIST-*.txt` file by the background task.
async fn handle_toggle_tag(
    State(state): State<Arc<LocationState>>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ToggleQuery>,
    uri: Uri,
) -> Response {
    let Some((index, entry)) = resolve_file_id(&state.files, &id) else {
        return (StatusCode::NOT_FOUND, "Image index not found").into_response();
    };

    let Some(raw_name) = query.name.as_deref() else {
        return (StatusCode::BAD_REQUEST, "Missing 'name' query parameter").into_response();
    };
    let Some(name) = normalize_list_name(raw_name) else {
        return (StatusCode::BAD_REQUEST, "Invalid list name").into_response();
    };
    if !state.lists.list_exists(&name) {
        return (StatusCode::NOT_FOUND, "Unknown list").into_response();
    }

    if state.lists.toggle(&name, &entry.name).is_none() {
        return (StatusCode::NOT_FOUND, "Unknown list").into_response();
    }

    let filter = sanitize_filter(query.list.as_deref());

    // Redirect back to where the click happened.
    let target = if query.big.is_some() {
        let page = query.page.unwrap_or(1).max(1);
        html::big_view_redirect_url(&state.config.url_prefix, filter.as_deref(), page, index)
    } else {
        // Return to the same filtered grid page. The page number is clamped by the
        // renderer, so it stays valid even if the file just left the filtered subset.
        let page = query.page.unwrap_or(1).max(1);
        html::gallery_redirect_url(&state.config.url_prefix, filter.as_deref(), page)
    };

    // Preserve the fragment/anchor-free path in logs.
    tracing::debug!(
        location = %state.config.url_prefix,
        file = %entry.name,
        list = %name,
        from = %uri,
        to = %target,
        "List membership toggled"
    );

    match HeaderValue::from_str(&target) {
        Ok(loc) => (StatusCode::SEE_OTHER, [(header::LOCATION, loc)]).into_response(),
        Err(_) => {
            // Extremely unlikely (percent-encoded URL); fall back to the gallery root.
            (StatusCode::SEE_OTHER, [(header::LOCATION, HeaderValue::from_static("/"))])
                .into_response()
        }
    }
}

async fn handle_big_image(
    State(state): State<Arc<LocationState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Some((index, _entry)) = resolve_file_id(&state.files, &id) else {
        return (StatusCode::NOT_FOUND, "Image index not found").into_response();
    };
    serve_big_resized_blob(&state, index).await
}

async fn serve_big_resized_blob(state: &LocationState, index: usize) -> Response {
    let entry = &state.files[index];
    match state
        .media
        .get_resized(&state.config, index, entry, ResizeVariant::Big)
        .await
    {
        Ok(blob) => (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(state.config.format.content_type()),
                ),
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, max-age=600"),
                ),
            ],
            blob,
        )
            .into_response(),
        Err(err) => {
            warn!(
                location = %state.config.url_prefix,
                index,
                file = %entry.name,
                error = %err,
                "Failed to generate big resized image on the fly"
            );
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                "Failed to render big image",
            )
                .into_response()
        }
    }
}

/// Serves full-resolution image inline in browser (`GET /<section>/full/<index>`):
/// - If original is `.heic`/`.heif`/`.tiff` or video, transcodes full resolution on the fly to WebP.
/// - Otherwise streams the original image inline (`Content-Disposition: inline`) without saving dialog.
async fn handle_full(
    State(state): State<Arc<LocationState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Some((index, entry)) = resolve_file_id(&state.files, &id) else {
        return (StatusCode::NOT_FOUND, "Image index not found").into_response();
    };

    if entry.needs_webp_for_browser_inline() {
        match state
            .media
            .get_resized(&state.config, index, entry, ResizeVariant::Full)
            .await
        {
            Ok(blob) => {
                let webp_name = entry.webp_inline_filename();
                let disposition = build_content_disposition_inline(&webp_name);
                let mut resp = (StatusCode::OK, blob).into_response();
                let headers = resp.headers_mut();
                headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/webp"));
                headers.insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, max-age=600"),
                );
                if let Ok(cd) = HeaderValue::from_str(&disposition) {
                    headers.insert(header::CONTENT_DISPOSITION, cd);
                }
                resp
            }
            Err(err) => {
                warn!(
                    location = %state.config.url_prefix,
                    index,
                    file = %entry.name,
                    error = %err,
                    "Failed to generate full-resolution WebP image on the fly"
                );
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "Failed to render full-resolution image",
                )
                    .into_response()
            }
        }
    } else {
        stream_disk_file(&state, index, entry, false).await
    }
}

fn build_content_disposition(kind: &str, filename: &str) -> String {
    let ascii_fallback: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' && c != ';' {
                c
            } else if c == ' ' {
                ' '
            } else {
                '_'
            }
        })
        .collect();
    let ascii_fallback = if ascii_fallback.trim().is_empty() {
        "file".to_string()
    } else {
        ascii_fallback
    };

    let encoded_utf8 = utf8_percent_encode(filename, RFC5987_ENCODE_SET);
    format!("{kind}; filename=\"{ascii_fallback}\"; filename*=UTF-8''{encoded_utf8}")
}

pub fn build_content_disposition_attachment(filename: &str) -> String {
    build_content_disposition("attachment", filename)
}

pub fn build_content_disposition_inline(filename: &str) -> String {
    build_content_disposition("inline", filename)
}

async fn handle_original(
    State(state): State<Arc<LocationState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Some((index, entry)) = resolve_file_id(&state.files, &id) else {
        return (StatusCode::NOT_FOUND, "Original file index not found").into_response();
    };
    stream_disk_file(&state, index, entry, true).await
}

async fn stream_disk_file(
    state: &LocationState,
    index: usize,
    entry: &FileEntry,
    as_attachment: bool,
) -> Response {
    let full_path = state.config.dir_path.join(&*entry.name);
    let file = match TokioFile::open(&full_path).await {
        Ok(f) => f,
        Err(err) => {
            warn!(
                location = %state.config.url_prefix,
                index,
                path = %full_path.display(),
                error = %err,
                "Original file missing or unreadable on disk"
            );
            return (StatusCode::NOT_FOUND, "Original file not found on disk").into_response();
        }
    };

    let file_len = match file.metadata().await {
        Ok(m) => m.len(),
        Err(_) => entry.size,
    };

    let disposition = if as_attachment {
        build_content_disposition_attachment(&entry.name)
    } else {
        build_content_disposition_inline(&entry.name)
    };
    let stream = ReaderStream::with_capacity(file, 64 * 1024);
    let body = Body::from_stream(stream);

    let mut resp = Response::new(body);
    *resp.status_mut() = StatusCode::OK;
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(entry.mime_type()),
    );
    if let Ok(cl) = HeaderValue::from_str(&file_len.to_string()) {
        headers.insert(header::CONTENT_LENGTH, cl);
    }
    if let Ok(cd) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, cd);
    }

    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_content_disposition_filename() {
        let h = build_content_disposition_attachment("20260815_142310.heic");
        assert_eq!(
            h,
            "attachment; filename=\"20260815_142310.heic\"; filename*=UTF-8''20260815_142310.heic"
        );

        let inl = build_content_disposition_inline("20260815_142310.webp");
        assert_eq!(
            inl,
            "inline; filename=\"20260815_142310.webp\"; filename*=UTF-8''20260815_142310.webp"
        );

        let cyr = build_content_disposition_attachment("Отпуск 2026 (S22).jpg");
        assert!(cyr.starts_with("attachment; filename=\"______ 2026 (S22).jpg\"; filename*=UTF-8''"));
        assert!(cyr.contains("%D0%9E%D1%82%D0%BF%D1%83%D1%81%D0%BA"));
    }
}
