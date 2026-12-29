use std::io::SeekFrom;
use std::path::Path;

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
use veloway_core::{
    load_zip_stream_config, parse_zip_range_header, probe_remote_content_length,
    read_zip_or_remote_slice, ZipRangeResult, MAX_SERVED_SLICE,
};

use crate::server::SharedState;

fn is_safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && !segment.starts_with('.')
        && !segment.contains('/')
        && !segment.contains('\\')
        && !segment.contains(':')
        && !segment.contains("..")
        && !segment.contains('\0')
}

pub fn mime_type_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("svg") => "image/svg+xml",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

enum ByteRangeParse {
    None,
    Valid(u64, u64),
    Unsatisfiable,
}

fn parse_byte_range(header_val: &str, file_size: u64) -> ByteRangeParse {
    let trimmed = header_val.trim();
    let Some(spec) = trimmed.strip_prefix("bytes=") else {
        return ByteRangeParse::Unsatisfiable;
    };
    let first_range = spec.split(',').next().unwrap_or("").trim();
    let Some((start_str, end_str)) = first_range.split_once('-') else {
        return ByteRangeParse::Unsatisfiable;
    };

    if file_size == 0 {
        return ByteRangeParse::Unsatisfiable;
    }

    if start_str.is_empty() {
        let Ok(suffix) = end_str.trim().parse::<u64>() else {
            return ByteRangeParse::Unsatisfiable;
        };
        if suffix == 0 {
            return ByteRangeParse::Unsatisfiable;
        }
        let start = file_size.saturating_sub(suffix);
        return ByteRangeParse::Valid(start, file_size - 1);
    }

    let Ok(start) = start_str.trim().parse::<u64>() else {
        return ByteRangeParse::Unsatisfiable;
    };
    if start >= file_size {
        return ByteRangeParse::Unsatisfiable;
    }

    let end = if end_str.trim().is_empty() {
        file_size - 1
    } else {
        let Ok(parsed_end) = end_str.trim().parse::<u64>() else {
            return ByteRangeParse::Unsatisfiable;
        };
        if parsed_end < start {
            return ByteRangeParse::Unsatisfiable;
        }
        parsed_end.min(file_size - 1)
    };

    ByteRangeParse::Valid(start, end)
}

pub async fn serve_media(
    State(state): State<SharedState>,
    AxumPath((route_id, filename)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) || !is_safe_segment(&filename) {
        return (StatusCode::BAD_REQUEST, "Chemin média invalide").into_response();
    }

    let routes_dir = state.library.routes_dir().to_path_buf();
    let candidate = routes_dir.join(&route_id).join(&filename);

    let Ok(canon_routes) = tokio::fs::canonicalize(&routes_dir).await else {
        return (StatusCode::NOT_FOUND, "Média introuvable").into_response();
    };
    let Ok(canon_file) = tokio::fs::canonicalize(&candidate).await else {
        return (StatusCode::NOT_FOUND, "Média introuvable").into_response();
    };
    if !canon_file.starts_with(&canon_routes) {
        return (StatusCode::FORBIDDEN, "Accès refusé").into_response();
    }

    let Ok(metadata) = tokio::fs::metadata(&canon_file).await else {
        return (StatusCode::NOT_FOUND, "Média introuvable").into_response();
    };
    if !metadata.is_file() {
        return (StatusCode::NOT_FOUND, "Média introuvable").into_response();
    }

    let file_size = metadata.len();
    let content_type = mime_type_for_path(&canon_file);

    let range_result = match headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        Some(range_header) => parse_byte_range(range_header, file_size),
        None => ByteRangeParse::None,
    };

    match range_result {
        ByteRangeParse::Unsatisfiable => {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            if let Ok(val) = HeaderValue::from_str(&format!("bytes */{file_size}")) {
                resp.headers_mut().insert(header::CONTENT_RANGE, val);
            }
            resp.headers_mut()
                .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            resp
        }
        ByteRangeParse::Valid(start, end) => {
            let Ok(mut file) = File::open(&canon_file).await else {
                return (StatusCode::INTERNAL_SERVER_ERROR, "Erreur de lecture média")
                    .into_response();
            };
            if file.seek(SeekFrom::Start(start)).await.is_err() {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Erreur de positionnement média",
                )
                    .into_response();
            }
            let chunk_len = end - start + 1;
            let limited = file.take(chunk_len);
            let stream = ReaderStream::new(limited);
            let mut resp = Response::new(Body::from_stream(stream));
            *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
            resp.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
            resp.headers_mut()
                .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            if let Ok(val) = HeaderValue::from_str(&format!("bytes {start}-{end}/{file_size}")) {
                resp.headers_mut().insert(header::CONTENT_RANGE, val);
            }
            if let Ok(val) = HeaderValue::from_str(&chunk_len.to_string()) {
                resp.headers_mut().insert(header::CONTENT_LENGTH, val);
            }
            resp
        }
        ByteRangeParse::None => {
            let Ok(file) = File::open(&canon_file).await else {
                return (StatusCode::INTERNAL_SERVER_ERROR, "Erreur de lecture média")
                    .into_response();
            };
            let stream = ReaderStream::new(file);
            let mut resp = Response::new(Body::from_stream(stream));
            *resp.status_mut() = StatusCode::OK;
            resp.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
            resp.headers_mut()
                .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            if let Ok(val) = HeaderValue::from_str(&file_size.to_string()) {
                resp.headers_mut().insert(header::CONTENT_LENGTH, val);
            }
            resp
        }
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
    bad_gateway_msg: &'static str,
) -> Response {
    match parse_zip_range_header(range_header, total_len, MAX_SERVED_SLICE) {
        ZipRangeResult::Unsatisfiable { total } => build_unsatisfiable_response(total),
        ZipRangeResult::Partial { .. } => {
            let Ok(slice) =
                read_zip_or_remote_slice(url, base_offset, total_len, range_header).await
            else {
                return (StatusCode::BAD_GATEWAY, bad_gateway_msg).into_response();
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

fn remote_http_video_url(state: &SharedState, route_id: &str) -> Option<String> {
    let manifest = state.library.load_manifest(route_id).ok()?;
    let url = manifest.video_url.as_deref()?.trim();
    if url.starts_with("http://") || url.starts_with("https://") {
        Some(url.to_string())
    } else {
        None
    }
}

pub async fn serve_zip_stream_head(
    State(state): State<SharedState>,
    AxumPath(route_id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return (StatusCode::BAD_REQUEST, "Chemin média invalide").into_response();
    }
    let route_dir = state.library.route_dir(&route_id);
    let Some(cfg) = load_zip_stream_config(&route_dir) else {
        return (StatusCode::NOT_FOUND, "Flux ZIP introuvable").into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    build_stream_head_response(range_header, cfg.length)
}

pub async fn serve_zip_stream(
    State(state): State<SharedState>,
    AxumPath(route_id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return (StatusCode::BAD_REQUEST, "Chemin média invalide").into_response();
    }
    let route_dir = state.library.route_dir(&route_id);
    let Some(cfg) = load_zip_stream_config(&route_dir) else {
        return (StatusCode::NOT_FOUND, "Flux ZIP introuvable").into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    serve_cached_remote_range(
        &cfg.zip_url,
        cfg.offset,
        cfg.length,
        range_header,
        "Flux vidéo ZIP distant temporairement inaccessible",
    )
    .await
}

pub async fn serve_remote_stream_head(
    State(state): State<SharedState>,
    AxumPath(route_id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return (StatusCode::BAD_REQUEST, "Chemin média invalide").into_response();
    }
    let Some(video_url) = remote_http_video_url(&state, &route_id) else {
        return (StatusCode::NOT_FOUND, "Flux vidéo distant introuvable").into_response();
    };
    let Ok(total_len) = probe_remote_content_length(&video_url).await else {
        return (
            StatusCode::BAD_GATEWAY,
            "Flux vidéo distant temporairement inaccessible",
        )
            .into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    build_stream_head_response(range_header, total_len)
}

pub async fn serve_remote_stream(
    State(state): State<SharedState>,
    AxumPath(route_id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !is_safe_segment(&route_id) {
        return (StatusCode::BAD_REQUEST, "Chemin média invalide").into_response();
    }
    let Some(video_url) = remote_http_video_url(&state, &route_id) else {
        return (StatusCode::NOT_FOUND, "Flux vidéo distant introuvable").into_response();
    };
    let Ok(total_len) = probe_remote_content_length(&video_url).await else {
        return (
            StatusCode::BAD_GATEWAY,
            "Flux vidéo distant temporairement inaccessible",
        )
            .into_response();
    };

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    serve_cached_remote_range(
        &video_url,
        0,
        total_len,
        range_header,
        "Flux vidéo distant temporairement inaccessible",
    )
    .await
}
