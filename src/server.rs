use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use tokio::fs::File as TokioFile;
use tokio_util::io::ReaderStream;
use tracing::warn;

use crate::api;
use crate::cache::ResizeVariant;
use crate::config::LocationConfig;
use crate::gallery::{self, GalleryPage};
use crate::html;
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

#[derive(Debug, Deserialize, Default)]
pub struct ItemsQuery {
    /// List filter of the view (`?list=N`, `?list=unknown`).
    pub list: Option<String>,
    /// Offset of the first requested file in the filtered view.
    pub offset: Option<usize>,
    /// How many files to return (1..=`thumbpage`).
    pub limit: Option<usize>,
}

/// Validates a raw `?list=` value coming from the URL.
///
/// Anything that is not a well-formed list name (or the `unknown` pseudo list) is
/// silently ignored, which simply means "no filter applied".
fn sanitize_filter(raw: Option<&str>) -> Option<String> {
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
                )
                .route(
                    "/api/items",
                    get(handle_api_items).with_state(Arc::clone(&loc_state)),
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
            let api_items_route = format!("{prefix}/api/items");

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
                )
                .route(
                    &api_items_route,
                    get(handle_api_items).with_state(Arc::clone(&loc_state)),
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
    let sequence = gallery::view_indices(&state.lists, &state.files, filter.as_deref());

    if sequence.is_empty() {
        // Nothing to navigate through: show the requested file alone.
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

    // The file may be outside the filtered subset (the filter was changed, or the
    // file has just left the list being viewed): then the next file of the
    // sequence is shown instead of falling back to a wrong position.
    let position = gallery::position_in_sequence(&sequence, index);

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

/// `GET /<prefix>/api/items?list=<filter>&offset=<n>&limit=<n>`
///
/// JSON list of the files to draw as thumbnails: ids, names, tag states, plus
/// the counters and the markup (pager, list filter bar, header line) of the page
/// they belong to. This is what `gallery.js` asks for when a page or a list
/// filter is selected, and when one more file is needed after a removal.
async fn handle_api_items(
    State(state): State<Arc<LocationState>>,
    Query(query): Query<ItemsQuery>,
) -> Response {
    let filter = sanitize_filter(query.list.as_deref());
    let per_page = state.config.thumbpage.max(1);
    let visible = gallery::view_indices(&state.lists, &state.files, filter.as_deref());

    let offset = query.offset.unwrap_or(0);
    let limit = query.limit.unwrap_or(per_page).clamp(1, per_page);

    // The page that contains `offset`; its markup is what the client shows
    // around the requested files.
    let page = GalleryPage::from_indices(&visible, filter.as_deref(), offset / per_page + 1, per_page);

    let items = if offset < page.end {
        let rel = offset - page.start;
        let end = (rel + limit).min(page.indices.len());
        page.indices[rel..end]
            .iter()
            .map(|&i| api::item_dto(&state.lists, &state.files, i))
            .collect()
    } else {
        // Past the end of the view: nothing left to append.
        Vec::new()
    };

    json_response(
        StatusCode::OK,
        &api::ItemsResponse {
            gallery: api::gallery_state(&state.config, &state.lists, &state.files, &page),
            items,
        },
    )
}

/// `GET /<prefix>/tag/<index>?name=<list>&list=<filter>&page=<n>&big=<pos>`
///
/// Toggles membership of the file in the given list.
///
/// * XHR (`X-Requested-With: XMLHttpRequest`, what `gallery.js` and `viewer.js`
///   send): answers JSON with the new state and everything the client has to
///   repaint, see [`api::ToggleResponse`].
/// * plain navigation (JavaScript off): 303 redirect back to the page the click
///   happened on, preserving filter and page.
///
/// The modified list is flushed to its `LIST-*.txt` file by the background task.
async fn handle_toggle_tag(
    State(state): State<Arc<LocationState>>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ToggleQuery>,
    headers: HeaderMap,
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

    let Some(active) = state.lists.toggle(&name, &entry.name) else {
        return (StatusCode::NOT_FOUND, "Unknown list").into_response();
    };

    let filter = sanitize_filter(query.list.as_deref());
    let in_view = gallery::file_in_view(&state.lists, &state.files, filter.as_deref(), index);

    tracing::debug!(
        location = %state.config.url_prefix,
        file = %entry.name,
        list = %name,
        active,
        in_view,
        from = %uri,
        "List membership toggled"
    );

    if is_xhr(&headers) {
        return toggle_json(
            &state,
            index,
            &name,
            active,
            in_view,
            filter.as_deref(),
            &query,
        );
    }

    // Redirect back to where the click happened.
    let target = if query.big.is_some() {
        // Big viewer: if the file has just left the filtered sequence, the next
        // file of the sequence takes its place.
        viewer_redirect_url(&state, index, filter.as_deref())
    } else {
        // Return to the same filtered grid page. The page number is clamped by the
        // renderer, so it stays valid even if the file just left the filtered subset.
        let page = query.page.unwrap_or(1).max(1);
        html::gallery_redirect_url(&state.config.url_prefix, filter.as_deref(), page)
    };

    match HeaderValue::from_str(&target) {
        Ok(loc) => (StatusCode::SEE_OTHER, [(header::LOCATION, loc)]).into_response(),
        Err(_) => {
            // Extremely unlikely (percent-encoded URL); fall back to the gallery root.
            (StatusCode::SEE_OTHER, [(header::LOCATION, HeaderValue::from_static("/"))])
                .into_response()
        }
    }
}

/// `true` if the request comes from the client scripts: `RPS.getJSON` in
/// `common.js` marks every XHR with `X-Requested-With: XMLHttpRequest`.
fn is_xhr(headers: &HeaderMap) -> bool {
    headers
        .get("x-requested-with")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("XMLHttpRequest"))
}

/// JSON answer that must never be cached.
fn json_response<T: Serialize>(status: StatusCode, body: &T) -> Response {
    match serde_json::to_vec(body) {
        Ok(bytes) => (
            status,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json; charset=utf-8"),
                ),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            ],
            bytes,
        )
            .into_response(),
        Err(err) => {
            warn!(error = %err, "Failed to serialize JSON response");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to serialize JSON response",
            )
                .into_response()
        }
    }
}

/// Builds the JSON answer of an XHR tag toggle.
///
/// In the grid (`big` absent) the toggled file stays on screen and only its
/// chips change, unless it has left the list being viewed. In the big viewer
/// (`big` present) a file that leaves the filtered sequence is replaced by the
/// next file of the sequence, whose state is sent along.
fn toggle_json(
    state: &LocationState,
    index: usize,
    name: &str,
    active: bool,
    in_view: bool,
    filter: Option<&str>,
    query: &ToggleQuery,
) -> Response {
    let files = &state.files;
    let lists = &state.lists;
    let prefix = &state.config.url_prefix;

    let response = if query.big.is_some() {
        let sequence = gallery::view_indices(lists, files, filter);
        if sequence.is_empty() {
            // The last file of the sequence is gone: nothing left to show.
            api::ToggleResponse {
                id: index,
                name: name.to_string(),
                active,
                in_view,
                lists: Vec::new(),
                gallery: None,
                viewer: None,
                empty: true,
                back_url: Some(html::gallery_redirect_url(prefix, filter, 1)),
            }
        } else {
            let position = gallery::position_in_sequence(&sequence, index);
            let shown = sequence[position];
            let viewer = (shown != index).then(|| {
                api::ViewerStateDto::from(html::build_big_viewer_model(
                    &state.config,
                    lists,
                    files,
                    &sequence,
                    position,
                    filter,
                ))
            });
            api::ToggleResponse {
                id: index,
                name: name.to_string(),
                active,
                in_view,
                lists: api::list_states(lists, &files[shown].name),
                gallery: None,
                viewer,
                empty: false,
                back_url: None,
            }
        }
    } else {
        let page = GalleryPage::new(
            lists,
            files,
            filter,
            query.page.unwrap_or(1).max(1),
            state.config.thumbpage,
        );
        api::ToggleResponse {
            id: index,
            name: name.to_string(),
            active,
            in_view,
            lists: api::list_states(lists, &files[index].name),
            gallery: Some(api::gallery_state(&state.config, lists, files, &page)),
            viewer: None,
            empty: false,
            back_url: None,
        }
    };

    json_response(StatusCode::OK, &response)
}

/// Where a plain (non-XHR) tag toggle made in the big viewer returns to: the
/// same file if it is still in the filtered sequence, otherwise the next file
/// of the sequence (or the grid when nothing is left).
fn viewer_redirect_url(state: &LocationState, index: usize, filter: Option<&str>) -> String {
    let prefix = &state.config.url_prefix;
    let sequence = gallery::view_indices(&state.lists, &state.files, filter);
    if sequence.is_empty() {
        return html::gallery_redirect_url(prefix, filter, 1);
    }
    let position = gallery::position_in_sequence(&sequence, index);
    let page = position / state.config.thumbpage.max(1) + 1;
    html::big_view_redirect_url(prefix, filter, page, sequence[position])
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

    use axum::body::to_bytes;
    use std::fs;
    use std::path::PathBuf;

    use crate::cache::ByteLruCache;
    use crate::config::OutputFormat;
    use crate::scanner::MediaKind;

    /// A location with five files `IMG_0000.JPG` .. `IMG_0004.JPG` (indices 0..4).
    fn test_location(
        tag: &str,
        thumbpage: usize,
        lists: &[(&str, &str)],
    ) -> (PathBuf, Arc<LocationState>) {
        let dir = std::env::temp_dir().join(format!(
            "rps-server-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        for (list, content) in lists {
            fs::write(dir.join(format!("LIST-{list}.txt")), content).unwrap();
        }
        let files: Vec<FileEntry> = (0..5)
            .map(|i| {
                FileEntry::new(
                    format!("IMG_{i:04}.JPG").into(),
                    1000 + i as u64,
                    MediaKind::Jpeg,
                )
            })
            .collect();
        let state = Arc::new(LocationState {
            config: LocationConfig {
                id: 0,
                url_prefix: "/section1".to_string(),
                dir_path: dir.clone(),
                thumbsize: 300,
                bigsize: 1500,
                thumbpage,
                jpeg_quality: 85,
                format: OutputFormat::Webp,
            },
            files,
            media: Arc::new(MediaProcessor::new(Arc::new(ByteLruCache::new(1024)))),
            lists: Arc::new(ListStore::load(&dir, "/section1")),
        });
        (dir, state)
    }

    fn xhr_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-requested-with",
            HeaderValue::from_static("XMLHttpRequest"),
        );
        headers
    }

    async fn json_body(resp: Response) -> serde_json::Value {
        let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn test_api_items_returns_ids_and_page_markup() {
        let (dir, state) = test_location(
            "items",
            2,
            &[("N", "IMG_0001.JPG\nIMG_0003.JPG\n"), ("D", "IMG_0003.JPG\n")],
        );

        // Second file of the filtered view (offset 1 of list N, one item).
        let resp = handle_api_items(
            State(Arc::clone(&state)),
            Query(ItemsQuery {
                list: Some("N".to_string()),
                offset: Some(1),
                limit: Some(1),
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "application/json; charset=utf-8"
        );
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        let json = json_body(resp).await;
        assert_eq!(json["gallery"]["filter"], "N");
        assert_eq!(json["gallery"]["total"], 2);
        assert_eq!(json["gallery"]["total_pages"], 1);
        assert_eq!(json["gallery"]["page"], 1);
        assert_eq!(json["gallery"]["offset"], 0);
        assert_eq!(json["items"].as_array().unwrap().len(), 1);
        assert_eq!(json["items"][0]["id"], 3);
        assert_eq!(json["items"][0]["name"], "IMG_0003.JPG");
        assert_eq!(json["items"][0]["tags"][0], "N");
        assert_eq!(json["items"][0]["d"], true);

        // A whole page of the unfiltered view.
        let resp = handle_api_items(
            State(Arc::clone(&state)),
            Query(ItemsQuery {
                list: None,
                offset: Some(2),
                limit: None,
            }),
        )
        .await;
        let json = json_body(resp).await;
        assert_eq!(json["gallery"]["page"], 2);
        assert_eq!(json["gallery"]["offset"], 2);
        assert_eq!(json["gallery"]["total"], 5);
        let ids: Vec<i64> = json["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|it| it["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, vec![2, 3]);

        // Past the end of the view: no items, but still a valid page description.
        let resp = handle_api_items(
            State(Arc::clone(&state)),
            Query(ItemsQuery {
                list: Some("N".to_string()),
                offset: Some(50),
                limit: Some(1),
            }),
        )
        .await;
        let json = json_body(resp).await;
        assert!(json["items"].as_array().unwrap().is_empty());
        assert_eq!(json["gallery"]["page"], 1);

        fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn test_toggle_xhr_answers_json_and_plain_request_redirects() {
        let (dir, state) = test_location("toggle", 50, &[]);
        let uri = Uri::from_static("/section1/tag/1?name=D&list=unknown");

        // XHR from gallery.js: the file leaves the `unknown` view.
        let resp = handle_toggle_tag(
            State(Arc::clone(&state)),
            AxumPath("1".to_string()),
            Query(ToggleQuery {
                name: Some("D".to_string()),
                list: Some("unknown".to_string()),
                page: Some(1),
                big: None,
            }),
            xhr_headers(),
            uri.clone(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let json = json_body(resp).await;
        assert_eq!(json["id"], 1);
        assert_eq!(json["name"], "D");
        assert_eq!(json["active"], true);
        assert_eq!(json["in_view"], false);
        assert_eq!(json["lists"][0]["name"], "D");
        assert_eq!(json["lists"][0]["active"], true);
        assert_eq!(json["gallery"]["total"], 4);
        assert_eq!(json["gallery"]["page"], 1);
        assert!(json["gallery"]["tagbar_html"]
            .as_str()
            .unwrap()
            .contains("data-filter=\"D\""));
        assert!(json.get("viewer").is_none());
        assert!(state.lists.is_active("D", "IMG_0001.JPG"));

        // The same URL without the XHR header: redirect back to the filtered page.
        let resp = handle_toggle_tag(
            State(Arc::clone(&state)),
            AxumPath("1".to_string()),
            Query(ToggleQuery {
                name: Some("D".to_string()),
                list: Some("unknown".to_string()),
                page: Some(1),
                big: None,
            }),
            HeaderMap::new(),
            uri,
        )
        .await;
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        assert_eq!(resp.headers()[header::LOCATION], "/section1?list=unknown");
        assert!(!state.lists.is_active("D", "IMG_0001.JPG"));

        // Unknown list / bad name are still rejected.
        let resp = handle_toggle_tag(
            State(Arc::clone(&state)),
            AxumPath("1".to_string()),
            Query(ToggleQuery {
                name: Some("nope".to_string()),
                ..Default::default()
            }),
            xhr_headers(),
            Uri::from_static("/section1/tag/1?name=nope"),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn test_toggle_that_keeps_the_file_in_view() {
        let (dir, state) = test_location("inview", 2, &[("N", "IMG_0000.JPG\nIMG_0002.JPG\nIMG_0004.JPG\n")]);
        let resp = handle_toggle_tag(
            State(Arc::clone(&state)),
            AxumPath("2".to_string()),
            Query(ToggleQuery {
                name: Some("D".to_string()),
                list: Some("N".to_string()),
                page: Some(2),
                big: None,
            }),
            xhr_headers(),
            Uri::from_static("/section1/tag/2?name=D&list=N&page=2"),
        )
        .await;
        let json = json_body(resp).await;
        assert_eq!(json["active"], true);
        assert_eq!(json["in_view"], true);
        assert_eq!(json["gallery"]["total"], 3);
        assert_eq!(json["gallery"]["page"], 2);
        assert_eq!(json["gallery"]["offset"], 2);

        fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn test_viewer_toggle_shows_the_next_file_of_the_sequence() {
        let (dir, state) = test_location(
            "viewer",
            2,
            &[("N", "IMG_0000.JPG\nIMG_0002.JPG\nIMG_0004.JPG\n")],
        );

        // The middle file (index 2, position 1) is removed from the list being viewed.
        let resp = handle_toggle_tag(
            State(Arc::clone(&state)),
            AxumPath("2".to_string()),
            Query(ToggleQuery {
                name: Some("N".to_string()),
                list: Some("N".to_string()),
                page: Some(1),
                big: Some(1),
            }),
            xhr_headers(),
            Uri::from_static("/section1/tag/2?name=N&list=N&page=1&big=1"),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let json = json_body(resp).await;
        assert_eq!(json["in_view"], false);
        assert!(json.get("gallery").is_none());
        assert_eq!(json["viewer"]["index"], 4);
        assert_eq!(json["viewer"]["position"], 1);
        assert_eq!(json["viewer"]["sequence_len"], 2);
        assert_eq!(json["viewer"]["page"], 1);
        assert_eq!(json["viewer"]["self_url"], "/section1/big/4?list=N");
        assert_eq!(json["viewer"]["img_url"], "/section1/big_img/4");
        assert_eq!(json["viewer"]["full_url"], "/section1/full/4");
        assert_eq!(json["viewer"]["orig_url"], "/section1/original/4");
        assert!(json["viewer"]["prev_html"]
            .as_str()
            .unwrap()
            .contains("href=\"/section1/big/0?list=N\""));
        assert!(json["viewer"]["next_html"]
            .as_str()
            .unwrap()
            .contains("btn-off"));
        assert!(json["viewer"]["back_html"]
            .as_str()
            .unwrap()
            .contains("href=\"/section1?list=N\""));
        // The chips describe the file that is now on screen (index 4, still in N).
        assert_eq!(json["lists"][0]["name"], "D");
        assert_eq!(json["lists"][0]["active"], false);
        assert_eq!(json["lists"][1]["name"], "N");
        assert_eq!(json["lists"][1]["active"], true);

        // The last file of the sequence (index 4, position 2): the previous one
        // stays on screen, now as the only file of the sequence.
        let resp = handle_toggle_tag(
            State(Arc::clone(&state)),
            AxumPath("4".to_string()),
            Query(ToggleQuery {
                name: Some("N".to_string()),
                list: Some("N".to_string()),
                page: Some(2),
                big: Some(2),
            }),
            xhr_headers(),
            Uri::from_static("/section1/tag/4?name=N&list=N&page=2&big=2"),
        )
        .await;
        let json = json_body(resp).await;
        assert_eq!(json["viewer"]["index"], 0);
        assert_eq!(json["viewer"]["position"], 0);
        assert_eq!(json["viewer"]["sequence_len"], 1);
        assert_eq!(json["viewer"]["page"], 1);
        assert_eq!(json["viewer"]["self_url"], "/section1/big/0?list=N");
        assert!(json["viewer"]["next_html"]
            .as_str()
            .unwrap()
            .contains("btn-off"));
        assert!(json["viewer"]["prev_html"]
            .as_str()
            .unwrap()
            .contains("btn-off"));
        assert_eq!(json["lists"][0]["name"], "D");
        assert_eq!(json["lists"][1]["name"], "N");
        assert_eq!(json["lists"][1]["active"], true);

        // A toggle that keeps the file in the sequence changes only the chips.
        let resp = handle_toggle_tag(
            State(Arc::clone(&state)),
            AxumPath("0".to_string()),
            Query(ToggleQuery {
                name: Some("D".to_string()),
                list: Some("N".to_string()),
                page: Some(1),
                big: Some(0),
            }),
            xhr_headers(),
            Uri::from_static("/section1/tag/0?name=D&list=N&page=1&big=0"),
        )
        .await;
        let json = json_body(resp).await;
        assert_eq!(json["in_view"], true);
        assert!(json.get("viewer").is_none());
        assert_eq!(json["lists"][0]["active"], true);
        assert_eq!(json["lists"][1]["active"], true);

        fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn test_viewer_toggle_of_the_last_file_reports_empty_sequence() {
        let (dir, state) = test_location(
            "viewer-empty",
            2,
            &[("N", "IMG_0003.JPG\nIMG_0004.JPG\n")],
        );

        // Without JavaScript: removing the last file of the sequence redirects
        // to the file before it.
        let resp = handle_toggle_tag(
            State(Arc::clone(&state)),
            AxumPath("4".to_string()),
            Query(ToggleQuery {
                name: Some("N".to_string()),
                list: Some("N".to_string()),
                page: Some(2),
                big: Some(1),
            }),
            HeaderMap::new(),
            Uri::from_static("/section1/tag/4?name=N&list=N&page=2&big=1"),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        assert_eq!(resp.headers()[header::LOCATION], "/section1/big/3?list=N");

        // Removing the very last file leaves nothing to show.
        let resp = handle_toggle_tag(
            State(Arc::clone(&state)),
            AxumPath("3".to_string()),
            Query(ToggleQuery {
                name: Some("N".to_string()),
                list: Some("N".to_string()),
                page: Some(2),
                big: Some(1),
            }),
            xhr_headers(),
            Uri::from_static("/section1/tag/3?name=N&list=N&page=2&big=1"),
        )
        .await;
        let json = json_body(resp).await;
        assert_eq!(json["in_view"], false);
        assert_eq!(json["empty"], true);
        assert_eq!(json["back_url"], "/section1?list=N");
        assert!(json.get("viewer").is_none());
        assert!(json["lists"].as_array().unwrap().is_empty());

        fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn test_viewer_redirect_and_page_fall_back_to_the_next_file() {
        let (dir, state) = test_location(
            "viewer-redirect",
            2,
            &[("N", "IMG_0000.JPG\nIMG_0002.JPG\nIMG_0004.JPG\n")],
        );

        // Without JavaScript the toggle redirects to the next file of the sequence.
        let resp = handle_toggle_tag(
            State(Arc::clone(&state)),
            AxumPath("2".to_string()),
            Query(ToggleQuery {
                name: Some("N".to_string()),
                list: Some("N".to_string()),
                page: Some(1),
                big: Some(1),
            }),
            HeaderMap::new(),
            Uri::from_static("/section1/tag/2?name=N&list=N&page=1&big=1"),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        assert_eq!(resp.headers()[header::LOCATION], "/section1/big/4?list=N");

        // Opening the big view of a file that is not in the filtered sequence
        // shows the next file of the sequence (and must not panic).
        let resp = handle_big_viewer(
            State(Arc::clone(&state)),
            AxumPath("1".to_string()),
            Query(BigViewQuery {
                raw: None,
                list: Some("N".to_string()),
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        let html = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(html.contains("data-index=\"4\" data-position=\"1\""));
        assert!(html.contains("/section1/big_img/4"));

        // The same request on the unfiltered gallery shows the file itself.
        let resp = handle_big_viewer(
            State(Arc::clone(&state)),
            AxumPath("1".to_string()),
            Query(BigViewQuery::default()),
        )
        .await;
        let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        let html = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(html.contains("data-index=\"1\" data-position=\"1\""));

        fs::remove_dir_all(&dir).ok();
    }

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
