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
    load_zip_stream_config, open_zip_range_stream, parse_zip_range_header, ZipRangeResult,
    MAX_OPEN_RANGE_CHUNK_BYTES,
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
    if range_header.is_none() {
        let mut resp = Response::new(Body::empty());
        *resp.status_mut() = StatusCode::OK;
        resp.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
        resp.headers_mut()
            .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        if let Ok(val) = HeaderValue::from_str(&cfg.length.to_string()) {
            resp.headers_mut().insert(header::CONTENT_LENGTH, val);
        }
        return resp;
    }

    match parse_zip_range_header(range_header, cfg.length, MAX_OPEN_RANGE_CHUNK_BYTES) {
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
    match parse_zip_range_header(range_header, cfg.length, MAX_OPEN_RANGE_CHUNK_BYTES) {
        ZipRangeResult::Unsatisfiable { total } => build_unsatisfiable_response(total),
        ZipRangeResult::Partial { start, end, total } => {
            let Ok(stream) = open_zip_range_stream(&cfg, start, end).await else {
                return StatusCode::BAD_GATEWAY.into_response();
            };
            let chunk_len = end - start + 1;
            let mut resp = Response::new(Body::from_stream(stream));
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
