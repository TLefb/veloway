use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, Mutex};
use tokio::task::JoinHandle;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tracing::{info, warn};
use veloway_core::catalog::{curated_catalog_entries, fetch_catalog, install_catalog_entry};
use veloway_core::{
    ensure_demo_routes, CatalogEntry, DownloadProgress, GhostConfig, RideEngine, RideRecord,
    RideState, RideTelemetry, RouteDetail, RouteLibrary, RouteManifest, RouteSummary, SensorHub,
    SensorState, SimulatorInput, Storage, UserProfile, VelowayError,
};

use crate::media::serve_media;
use crate::video::{ffmpeg_available, generate_alpine_demo_video};

const DEFAULT_SIM_POWER_W: f64 = 185.0;
const DEFAULT_SIM_CADENCE_RPM: f64 = 82.0;
const DEFAULT_SIM_HR_BPM: u16 = 138;

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub simulator: bool,
    pub static_dir: Option<PathBuf>,
    pub generate_demo_video: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServerEvent {
    Telemetry { data: Box<RideTelemetry> },
    Sensors { data: SensorState },
    RoutesChanged,
    DownloadProgress { data: DownloadProgress },
}

pub struct AppState {
    pub storage: Storage,
    pub library: RouteLibrary,
    pub sensor_hub: SensorHub,
    pub engine: Arc<Mutex<RideEngine>>,
    pub event_tx: broadcast::Sender<ServerEvent>,
}

pub type SharedState = Arc<AppState>;

pub struct ApiError(VelowayError);

impl From<VelowayError> for ApiError {
    fn from(value: VelowayError) -> Self {
        Self(value)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self.0 {
            VelowayError::RouteNotFound(_) | VelowayError::CatalogNotFound(_) => {
                StatusCode::NOT_FOUND
            }
            VelowayError::InvalidRoute(_)
            | VelowayError::InvalidState(_)
            | VelowayError::Xml(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, self.0.to_string()).into_response()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartRideRequest {
    route_id: String,
    #[serde(default)]
    ghost: GhostConfig,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SlopeIntensityRequest {
    pct: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallCatalogRequest {
    catalog_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportGpxRequest {
    name: String,
    region: String,
    gpx_content: String,
    #[serde(default)]
    country: Option<String>,
}

fn rewrite_media_url(library: &RouteLibrary, route_id: &str, file: Option<&str>) -> Option<String> {
    let filename = file?;
    if filename.starts_with("http://") || filename.starts_with("https://") {
        return Some(filename.to_string());
    }
    let full_path = library.route_dir(route_id).join(filename);
    if full_path.is_file() {
        Some(format!("/media/{route_id}/{filename}"))
    } else {
        None
    }
}

fn build_route_summary(
    library: &RouteLibrary,
    manifest: &RouteManifest,
    favorites: &HashSet<String>,
    history: &[RideRecord],
) -> RouteSummary {
    let mut summary = library.build_summary(manifest, favorites, history, Some("/media"));
    summary.thumbnail_url =
        rewrite_media_url(library, &manifest.id, manifest.thumbnail_file.as_deref());
    summary
}

fn build_route_detail(
    library: &RouteLibrary,
    manifest: &RouteManifest,
    favorites: &HashSet<String>,
    history: &[RideRecord],
) -> RouteDetail {
    let mut detail = library.build_detail(manifest, favorites, history, Some("/media"));
    detail.summary.thumbnail_url =
        rewrite_media_url(library, &manifest.id, manifest.thumbnail_file.as_deref());
    detail.video_url = rewrite_media_url(library, &manifest.id, manifest.video_file.as_deref());
    detail
}

pub struct ServerRuntime {
    pub state: SharedState,
    pub router: Router,
    tasks: Vec<JoinHandle<()>>,
    _watcher: Option<RecommendedWatcher>,
}

impl ServerRuntime {
    pub fn shutdown(self) {
        for task in self.tasks {
            task.abort();
        }
    }
}

pub fn build_server(config: &ServerConfig) -> Result<ServerRuntime> {
    let storage = Storage::new(config.data_dir.clone());
    let library = RouteLibrary::new(storage.routes_dir());
    std::fs::create_dir_all(library.routes_dir())?;

    let _ = ensure_demo_routes(&library)?;
    if config.simulator && config.generate_demo_video && ffmpeg_available() {
        if let Err(err) = generate_alpine_demo_video(&library, "alpe-dhuez-21-virages") {
            warn!("Impossible de générer la vidéo de démonstration : {err}");
        }
    }

    let mut profile = storage.load_profile()?;
    let simulator_enabled = config.simulator || profile.use_simulator;
    if config.simulator && !profile.use_simulator {
        profile.use_simulator = true;
        let _ = storage.save_profile(&profile);
    }

    let sensor_hub = SensorHub::new(simulator_enabled);
    if simulator_enabled {
        sensor_hub.set_simulator_input(SimulatorInput {
            power_w: DEFAULT_SIM_POWER_W,
            cadence_rpm: DEFAULT_SIM_CADENCE_RPM,
            heart_rate_bpm: Some(DEFAULT_SIM_HR_BPM),
        });
    }

    let engine = Arc::new(Mutex::new(RideEngine::new(
        storage.clone(),
        library.clone(),
    )?));
    let (event_tx, _) = broadcast::channel(128);

    let state = Arc::new(AppState {
        storage,
        library,
        sensor_hub,
        engine,
        event_tx,
    });

    let mut tasks = Vec::new();
    tasks.push(state.sensor_hub.spawn_background_loop());
    tasks.push(spawn_sensor_event_bridge(state.clone()));
    tasks.push(spawn_engine_loop(state.clone()));

    let (watcher, watcher_task) = spawn_routes_watcher(state.clone());
    if let Some(task) = watcher_task {
        tasks.push(task);
    }

    let router = build_router(state.clone(), config.static_dir.as_ref());

    Ok(ServerRuntime {
        state,
        router,
        tasks,
        _watcher: watcher,
    })
}

fn spawn_sensor_event_bridge(state: SharedState) -> JoinHandle<()> {
    let mut rx = state.sensor_hub.subscribe_state();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(sensor_state) => {
                    let _ = state
                        .event_tx
                        .send(ServerEvent::Sensors { data: sensor_state });
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

fn spawn_engine_loop(state: SharedState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(100));
        let mut last_tick = Instant::now();
        loop {
            interval.tick().await;
            let now = Instant::now();
            let dt = now.duration_since(last_tick).as_secs_f64().clamp(0.01, 0.5);
            last_tick = now;

            let reading = state.sensor_hub.reading();
            let (telemetry, ftms_grade, should_emit) = {
                let mut engine = state.engine.lock().await;
                let was_running = engine.state() == RideState::Running;
                let (tel, grade) = engine.tick(dt, &reading);
                let is_running = tel.state == RideState::Running;
                (tel, grade, was_running || is_running)
            };

            if let Some(grade_pct) = ftms_grade {
                state.sensor_hub.send_simulation_grade(grade_pct);
            }

            if should_emit {
                let _ = state.event_tx.send(ServerEvent::Telemetry {
                    data: Box::new(telemetry),
                });
            }
        }
    })
}

fn spawn_routes_watcher(
    state: SharedState,
) -> (Option<RecommendedWatcher>, Option<JoinHandle<()>>) {
    let routes_dir = state.library.routes_dir().to_path_buf();
    let (tx, mut rx) = mpsc::unbounded_channel::<()>();

    let watcher_result = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res {
            let relevant = matches!(
                event.kind,
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
            );
            if relevant {
                let _ = tx.send(());
            }
        }
    });

    let Ok(mut watcher) = watcher_result else {
        return (None, None);
    };

    if watcher
        .watch(&routes_dir, RecursiveMode::Recursive)
        .is_err()
    {
        return (None, None);
    }

    let event_tx = state.event_tx.clone();
    let task = tokio::spawn(async move {
        while rx.recv().await.is_some() {
            tokio::time::sleep(Duration::from_millis(250)).await;
            while rx.try_recv().is_ok() {}
            let _ = event_tx.send(ServerEvent::RoutesChanged);
        }
    });

    (Some(watcher), Some(task))
}

fn build_router(state: SharedState, static_dir: Option<&PathBuf>) -> Router {
    let router = Router::new()
        .route("/api/profile", get(get_profile).put(save_profile))
        .route("/api/sensors", get(get_sensors))
        .route("/api/sensors/scan", post(scan_sensors))
        .route("/api/simulator/input", post(set_simulator_input))
        .route("/api/routes", get(list_routes))
        .route("/api/routes/import-gpx", post(import_gpx))
        .route("/api/routes/{id}", get(get_route).delete(delete_route))
        .route("/api/routes/{id}/favorite", post(toggle_favorite))
        .route("/api/ride/start", post(start_ride))
        .route("/api/ride/pause", post(pause_ride))
        .route("/api/ride/resume", post(resume_ride))
        .route("/api/ride/slope-intensity", post(set_slope_intensity))
        .route("/api/ride/finish", post(finish_ride))
        .route("/api/ride/telemetry", get(get_telemetry))
        .route("/api/history", get(list_history))
        .route("/api/catalog", get(get_catalog))
        .route("/api/catalog/install", post(install_catalog))
        .route("/media/{route_id}/{filename}", get(serve_media))
        .route("/ws", get(ws_handler))
        .with_state(state)
        .layer(CorsLayer::permissive());

    if let Some(dir) = static_dir {
        let index_file = dir.join("index.html");
        let service = ServeDir::new(dir).fallback(ServeFile::new(index_file));
        router.fallback_service(service)
    } else {
        router
    }
}

pub async fn run_server(config: ServerConfig) -> Result<()> {
    let runtime = build_server(&config)?;
    let addr: SocketAddr = format!("{}:{}", config.host, config.port)
        .parse()
        .with_context(|| {
            format!(
                "Adresse d'écoute invalide : {}:{}",
                config.host, config.port
            )
        })?;

    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("Impossible d'écouter sur {addr}"))?;

    info!("Serveur Veloway démarré sur http://{addr}");
    println!("Serveur Veloway disponible sur http://{addr}");

    axum::serve(listener, runtime.router.clone())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .context("Erreur du serveur HTTP")?;

    runtime.shutdown();
    Ok(())
}

async fn get_profile(State(state): State<SharedState>) -> Result<Json<UserProfile>, ApiError> {
    let profile = state.storage.load_profile()?;
    Ok(Json(profile))
}

async fn save_profile(
    State(state): State<SharedState>,
    Json(mut profile): Json<UserProfile>,
) -> Result<Json<UserProfile>, ApiError> {
    if profile.routes_dir.trim().is_empty() {
        profile.routes_dir = state.storage.routes_dir().to_string_lossy().into_owned();
    }
    state.storage.save_profile(&profile)?;
    {
        let mut engine = state.engine.lock().await;
        engine.reload_profile(profile.clone());
    }
    state.sensor_hub.set_use_simulator(profile.use_simulator);
    Ok(Json(profile))
}

async fn get_sensors(State(state): State<SharedState>) -> Json<SensorState> {
    Json(state.sensor_hub.state())
}

async fn scan_sensors(State(state): State<SharedState>) -> Json<SensorState> {
    Json(state.sensor_hub.trigger_scan())
}

async fn set_simulator_input(
    State(state): State<SharedState>,
    Json(input): Json<SimulatorInput>,
) -> StatusCode {
    state.sensor_hub.set_simulator_input(input);
    StatusCode::NO_CONTENT
}

async fn list_routes(
    State(state): State<SharedState>,
) -> Result<Json<Vec<RouteSummary>>, ApiError> {
    let manifests = state.library.list_manifests()?;
    let favorites = state.storage.load_favorites()?;
    let history = state.storage.load_history()?;
    let summaries = manifests
        .iter()
        .map(|m| build_route_summary(&state.library, m, &favorites, &history))
        .collect();
    Ok(Json(summaries))
}

async fn get_route(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<RouteDetail>, ApiError> {
    let manifest = state.library.load_manifest(&id)?;
    let favorites = state.storage.load_favorites()?;
    let history = state.storage.load_history()?;
    let detail = build_route_detail(&state.library, &manifest, &favorites, &history);
    Ok(Json(detail))
}

async fn toggle_favorite(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<RouteSummary>, ApiError> {
    let manifest = state.library.load_manifest(&id)?;
    let _ = state.storage.toggle_favorite(&id)?;
    let favorites = state.storage.load_favorites()?;
    let history = state.storage.load_history()?;
    let summary = build_route_summary(&state.library, &manifest, &favorites, &history);
    Ok(Json(summary))
}

async fn delete_route(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.library.delete_route(&id)?;
    let _ = state.event_tx.send(ServerEvent::RoutesChanged);
    Ok(StatusCode::NO_CONTENT)
}

async fn start_ride(
    State(state): State<SharedState>,
    Json(req): Json<StartRideRequest>,
) -> Result<Json<RideTelemetry>, ApiError> {
    let telemetry = {
        let mut engine = state.engine.lock().await;
        engine.start_ride(&req.route_id, req.ghost)?
    };
    let _ = state.event_tx.send(ServerEvent::Telemetry {
        data: Box::new(telemetry.clone()),
    });
    Ok(Json(telemetry))
}

async fn pause_ride(State(state): State<SharedState>) -> Result<Json<RideTelemetry>, ApiError> {
    let telemetry = {
        let mut engine = state.engine.lock().await;
        engine.pause_ride()?
    };
    let _ = state.event_tx.send(ServerEvent::Telemetry {
        data: Box::new(telemetry.clone()),
    });
    Ok(Json(telemetry))
}

async fn resume_ride(State(state): State<SharedState>) -> Result<Json<RideTelemetry>, ApiError> {
    let telemetry = {
        let mut engine = state.engine.lock().await;
        engine.resume_ride()?
    };
    let _ = state.event_tx.send(ServerEvent::Telemetry {
        data: Box::new(telemetry.clone()),
    });
    Ok(Json(telemetry))
}

async fn set_slope_intensity(
    State(state): State<SharedState>,
    Json(req): Json<SlopeIntensityRequest>,
) -> Result<StatusCode, ApiError> {
    let clamped = req.pct.clamp(0.0, 150.0);
    {
        let mut engine = state.engine.lock().await;
        engine.set_slope_intensity(clamped);
    }
    if let Ok(mut profile) = state.storage.load_profile() {
        profile.slope_intensity_pct = clamped;
        let _ = state.storage.save_profile(&profile);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn finish_ride(State(state): State<SharedState>) -> Result<Json<RideRecord>, ApiError> {
    let (record, telemetry) = {
        let mut engine = state.engine.lock().await;
        let rec = engine.finish_ride()?;
        let tel = engine.telemetry();
        (rec, tel)
    };
    let _ = state.event_tx.send(ServerEvent::Telemetry {
        data: Box::new(telemetry),
    });
    Ok(Json(record))
}

async fn get_telemetry(State(state): State<SharedState>) -> Json<RideTelemetry> {
    let telemetry = {
        let engine = state.engine.lock().await;
        engine.telemetry()
    };
    Json(telemetry)
}

async fn list_history(State(state): State<SharedState>) -> Result<Json<Vec<RideRecord>>, ApiError> {
    let records = state.storage.load_history()?;
    Ok(Json(records))
}

async fn get_catalog(State(state): State<SharedState>) -> Json<Vec<CatalogEntry>> {
    let entries = fetch_catalog(&state.library, None).await;
    Json(entries)
}

async fn install_catalog(
    State(state): State<SharedState>,
    Json(req): Json<InstallCatalogRequest>,
) -> Result<Json<RouteSummary>, ApiError> {
    let entry = if let Some(preset) = curated_catalog_entries()
        .into_iter()
        .find(|e| e.id == req.catalog_id)
    {
        preset
    } else {
        let catalog = fetch_catalog(&state.library, None).await;
        catalog
            .into_iter()
            .find(|e| e.id == req.catalog_id)
            .ok_or_else(|| VelowayError::CatalogNotFound(req.catalog_id.clone()))?
    };

    let event_tx = state.event_tx.clone();
    let manifest = install_catalog_entry(&entry, &state.library, move |progress| {
        let _ = event_tx.send(ServerEvent::DownloadProgress { data: progress });
    })
    .await?;

    let _ = state.event_tx.send(ServerEvent::RoutesChanged);

    let favorites = state.storage.load_favorites()?;
    let history = state.storage.load_history()?;
    let summary = build_route_summary(&state.library, &manifest, &favorites, &history);
    Ok(Json(summary))
}

async fn import_gpx(
    State(state): State<SharedState>,
    Json(req): Json<ImportGpxRequest>,
) -> Result<Json<RouteSummary>, ApiError> {
    let country = req.country.as_deref().unwrap_or("France");
    let manifest =
        state
            .library
            .import_gpx_streetview(&req.name, &req.region, country, &req.gpx_content)?;
    let _ = state.event_tx.send(ServerEvent::RoutesChanged);

    let favorites = state.storage.load_favorites()?;
    let history = state.storage.load_history()?;
    let summary = build_route_summary(&state.library, &manifest, &favorites, &history);
    Ok(Json(summary))
}

async fn ws_handler(ws: WebSocketUpgrade, State(state): State<SharedState>) -> Response {
    ws.on_upgrade(move |socket| handle_ws_socket(socket, state))
}

async fn handle_ws_socket(mut socket: WebSocket, state: SharedState) {
    let initial_sensors = ServerEvent::Sensors {
        data: state.sensor_hub.state(),
    };
    if let Ok(json) = serde_json::to_string(&initial_sensors) {
        if socket.send(Message::Text(json.into())).await.is_err() {
            return;
        }
    }

    let initial_telemetry = {
        let engine = state.engine.lock().await;
        ServerEvent::Telemetry {
            data: Box::new(engine.telemetry()),
        }
    };
    if let Ok(json) = serde_json::to_string(&initial_telemetry) {
        if socket.send(Message::Text(json.into())).await.is_err() {
            return;
        }
    }

    let mut rx = state.event_tx.subscribe();
    loop {
        tokio::select! {
            event = rx.recv() => {
                match event {
                    Ok(ev) => {
                        if let Ok(json) = serde_json::to_string(&ev) {
                            if socket.send(Message::Text(json.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}
