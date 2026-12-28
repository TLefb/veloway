#![forbid(unsafe_code)]

use std::net::TcpListener as StdTcpListener;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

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
        .with_state(routes_dir);
    let _ = axum::serve(listener, app).await;
}

fn is_safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.contains('/')
        && !segment.contains('\\')
        && !segment.contains('\0')
}

async fn serve_route_file(
    State(routes_dir): State<Arc<RwLock<PathBuf>>>,
    Path((route_id, filename)): Path<(String, String)>,
    request: Request,
) -> Response {
    if !is_safe_segment(&route_id) || !is_safe_segment(&filename) {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let base_dir = routes_dir.read().unwrap_or_else(|e| e.into_inner()).clone();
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

fn remote_http_video_url(routes_dir: &Arc<RwLock<PathBuf>>, route_id: &str) -> Option<String> {
    let base_dir = routes_dir.read().unwrap_or_else(|e| e.into_inner()).clone();
    let library = RouteLibrary::new(base_dir);
    let manifest = library.load_manifest(route_id).ok()?;
    let url = manifest.video_url.as_deref()?.trim();
    if url.starts_with("http://") || url.starts_with("https://") {
        Some(url.to_string())
    } else {
        None
    }
}

async fn serve_zip_stream_head(
    State(routes_dir): State<Arc<RwLock<PathBuf>>>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let base_dir = routes_dir.read().unwrap_or_else(|e| e.into_inner()).clone();
    let route_dir = base_dir.join(&route_id);
    let Some(cfg) = load_zip_stream_config(&route_dir) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    build_stream_head_response(range_header, cfg.length)
}

async fn serve_zip_stream(
    State(routes_dir): State<Arc<RwLock<PathBuf>>>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let base_dir = routes_dir.read().unwrap_or_else(|e| e.into_inner()).clone();
    let route_dir = base_dir.join(&route_id);
    let Some(cfg) = load_zip_stream_config(&route_dir) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    serve_cached_remote_range(&cfg.zip_url, cfg.offset, cfg.length, range_header).await
}

async fn serve_remote_stream_head(
    State(routes_dir): State<Arc<RwLock<PathBuf>>>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(video_url) = remote_http_video_url(&routes_dir, &route_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(total_len) = probe_remote_content_length(&video_url).await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    build_stream_head_response(range_header, total_len)
}

async fn serve_remote_stream(
    State(routes_dir): State<Arc<RwLock<PathBuf>>>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(video_url) = remote_http_video_url(&routes_dir, &route_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(total_len) = probe_remote_content_length(&video_url).await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    serve_cached_remote_range(&video_url, 0, total_len, range_header).await
}
