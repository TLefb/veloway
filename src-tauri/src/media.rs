#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::net::TcpListener as StdTcpListener;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use tower_http::cors::CorsLayer;
use tower_http::services::ServeFile;
use veloway_core::{
    load_zip_stream_config, parse_zip_range_header, probe_remote_content_length,
    read_zip_or_remote_slice, RouteLibrary, ZipRangeResult, MAX_SERVED_SLICE,
};

const MAX_REMOTE_URL_CACHE_ENTRIES: usize = 128;

#[derive(Clone)]
struct MediaState {
    routes_dir: Arc<RwLock<PathBuf>>,
    remote_url_cache: Arc<RwLock<HashMap<String, (PathBuf, SystemTime, String)>>>,
}

impl MediaState {
    fn new(routes_dir: Arc<RwLock<PathBuf>>) -> Self {
        Self {
            routes_dir,
            remote_url_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

pub fn bind_media_listener() -> std::io::Result<(StdTcpListener, u16)> {
    let listener = StdTcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    Ok((listener, port))
}

pub async fn serve_media(std_listener: StdTcpListener, routes_dir: Arc<RwLock<PathBuf>>) {
    let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else {
        return;
    };
    let state = MediaState::new(routes_dir);
    let app = Router::new()
        .route(
            "/media/zip-stream/{route_id}",
            get(serve_zip_stream).head(serve_zip_stream_head),
        )
        .route(
            "/media/remote-stream/{route_id}",
            get(serve_remote_stream).head(serve_remote_stream_head),
        )
        .route("/media/{route_id}/{filename}", get(serve_route_file))
        .layer(CorsLayer::permissive())
        .with_state(state);
    let _ = axum::serve(listener, app).await;
}

fn is_safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.contains('/')
        && !segment.contains('\\')
        && !segment.contains(':')
        && !segment.contains('\0')
}

async fn serve_route_file(
    State(state): State<MediaState>,
    Path((route_id, filename)): Path<(String, String)>,
    request: Request,
) -> Response {
    if !is_safe_segment(&route_id) || !is_safe_segment(&filename) {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let base_dir = state
        .routes_dir
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let file_path = base_dir.join(&route_id).join(&filename);
    if !file_path.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }

    let mut service = ServeFile::new(&file_path);
    match service.try_call(request).await {
        Ok(response) => response.map(Body::new),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn build_unsatisfiable_response(total: u64) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
    if let Ok(val) = HeaderValue::from_str(&format!("bytes */{total}")) {
        resp.headers_mut().insert(header::CONTENT_RANGE, val);
    }
    resp.headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    resp
}

fn build_stream_head_response(range_header: Option<&str>, total_len: u64) -> Response {
    if range_header.is_none() {
        let mut resp = Response::new(Body::empty());
        *resp.status_mut() = StatusCode::OK;
        resp.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
        resp.headers_mut()
            .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        if let Ok(val) = HeaderValue::from_str(&total_len.to_string()) {
            resp.headers_mut().insert(header::CONTENT_LENGTH, val);
        }
        return resp;
    }

    match parse_zip_range_header(range_header, total_len, MAX_SERVED_SLICE) {
        ZipRangeResult::Unsatisfiable { total } => build_unsatisfiable_response(total),
        ZipRangeResult::Partial { start, end, total } => {
            let chunk_len = end - start + 1;
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
            resp.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
            resp.headers_mut()
                .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            if let Ok(val) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
                resp.headers_mut().insert(header::CONTENT_RANGE, val);
            }
            if let Ok(val) = HeaderValue::from_str(&chunk_len.to_string()) {
                resp.headers_mut().insert(header::CONTENT_LENGTH, val);
            }
            resp
        }
    }
}

async fn serve_cached_remote_range(
    url: &str,
    base_offset: u64,
    total_len: u64,
    range_header: Option<&str>,
) -> Response {
    match parse_zip_range_header(range_header, total_len, MAX_SERVED_SLICE) {
        ZipRangeResult::Unsatisfiable { total } => build_unsatisfiable_response(total),
        ZipRangeResult::Partial { .. } => {
            let Ok(slice) =
                read_zip_or_remote_slice(url, base_offset, total_len, range_header).await
            else {
                return StatusCode::BAD_GATEWAY.into_response();
            };
            let chunk_len = slice.data.len();
            let mut resp = Response::new(Body::from(slice.data));
            *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
            resp.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
            resp.headers_mut()
                .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            if let Ok(val) = HeaderValue::from_str(&format!(
                "bytes {}-{}/{}",
                slice.start, slice.end, slice.total
            )) {
                resp.headers_mut().insert(header::CONTENT_RANGE, val);
            }
            if let Ok(val) = HeaderValue::from_str(&chunk_len.to_string()) {
                resp.headers_mut().insert(header::CONTENT_LENGTH, val);
            }
            resp
        }
    }
}

fn remote_http_video_url(state: &MediaState, route_id: &str) -> Option<String> {
    let base_dir = state
        .routes_dir
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let manifest_path = base_dir.join(route_id).join("route.json");
    let mtime = std::fs::metadata(&manifest_path).ok()?.modified().ok()?;

    {
        let cache = state
            .remote_url_cache
            .read()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((cached_path, cached_mtime, cached_url)) = cache.get(route_id) {
            if *cached_path == manifest_path && *cached_mtime == mtime {
                return Some(cached_url.clone());
            }
        }
    }

    let library = RouteLibrary::new(base_dir);
    let manifest = library.load_manifest(route_id).ok()?;
    let resolved = manifest
        .video_url
        .as_deref()
        .map(str::trim)
        .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
        .map(str::to_string);

    let mut cache = state
        .remote_url_cache
        .write()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(ref url) = resolved {
        if cache.len() >= MAX_REMOTE_URL_CACHE_ENTRIES && !cache.contains_key(route_id) {
            cache.clear();
        }
        cache.insert(route_id.to_string(), (manifest_path, mtime, url.clone()));
    } else {
        cache.remove(route_id);
    }

    resolved
}

async fn serve_zip_stream_head(
    State(state): State<MediaState>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let base_dir = state
        .routes_dir
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let route_dir = base_dir.join(&route_id);
    let Some(cfg) = load_zip_stream_config(&route_dir) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    build_stream_head_response(range_header, cfg.length)
}

async fn serve_zip_stream(
    State(state): State<MediaState>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let base_dir = state
        .routes_dir
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let route_dir = base_dir.join(&route_id);
    let Some(cfg) = load_zip_stream_config(&route_dir) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    serve_cached_remote_range(&cfg.zip_url, cfg.offset, cfg.length, range_header).await
}

async fn serve_remote_stream_head(
    State(state): State<MediaState>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(video_url) = remote_http_video_url(&state, &route_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(total_len) = probe_remote_content_length(&video_url).await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    build_stream_head_response(range_header, total_len)
}

async fn serve_remote_stream(
    State(state): State<MediaState>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(video_url) = remote_http_video_url(&state, &route_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(total_len) = probe_remote_content_length(&video_url).await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    serve_cached_remote_range(&video_url, 0, total_len, range_header).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;
    use veloway_core::{Difficulty, RouteManifest, RoutePoint, VisualMode};

    #[test]
    fn is_safe_segment_rejects_traversal_and_windows_drive_colons() {
        assert!(is_safe_segment("col-du-galibier"));
        assert!(is_safe_segment("video_60fps.mp4"));
        assert!(!is_safe_segment(""));
        assert!(!is_safe_segment("."));
        assert!(!is_safe_segment(".."));
        assert!(!is_safe_segment("a/b"));
        assert!(!is_safe_segment("a\\b"));
        assert!(!is_safe_segment("D:secret.mp4"));
        assert!(!is_safe_segment("C:\\Windows\\win.ini"));
        assert!(!is_safe_segment("bad\0name"));
    }

    #[test]
    fn remote_http_video_url_caches_by_mtime_and_invalidates_on_change() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "veloway-media-cache-test-{}-{unique}",
            std::process::id()
        ));
        let library = RouteLibrary::new(root.clone());
        let mut manifest = RouteManifest {
            id: "remote-cache-test".to_string(),
            name: "Remote Cache Test".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 1000.0,
            elevation_gain_m: 50.0,
            max_grade_pct: 5.0,
            avg_grade_pct: 3.0,
            difficulty: Difficulty::Vallonne,
            video_file: None,
            video_url: Some("https://cdn.example.com/v1.mp4".to_string()),
            thumbnail_file: None,
            thumbnail_url: None,
            points: vec![RoutePoint {
                dist_m: 0.0,
                lat: 45.0,
                lon: 6.0,
                alt_m: 500.0,
                grade_pct: 3.0,
                bearing_deg: 0.0,
                video_sec: Some(0.0),
                pano_url: None,
            }],
        };
        library.save_manifest(&manifest).expect("save manifest v1");

        let state = MediaState::new(Arc::new(RwLock::new(root.clone())));
        assert_eq!(
            remote_http_video_url(&state, "remote-cache-test").as_deref(),
            Some("https://cdn.example.com/v1.mp4")
        );
        assert_eq!(
            state
                .remote_url_cache
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .len(),
            1
        );
        assert_eq!(
            remote_http_video_url(&state, "remote-cache-test").as_deref(),
            Some("https://cdn.example.com/v1.mp4")
        );

        std::thread::sleep(std::time::Duration::from_millis(20));
        manifest.video_url = Some("https://cdn.example.com/v2.mp4".to_string());
        library.save_manifest(&manifest).expect("save manifest v2");
        assert_eq!(
            remote_http_video_url(&state, "remote-cache-test").as_deref(),
            Some("https://cdn.example.com/v2.mp4")
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
