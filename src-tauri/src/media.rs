#![forbid(unsafe_code)]

use std::net::TcpListener as StdTcpListener;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use tower_http::cors::CorsLayer;
use tower_http::services::ServeFile;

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
