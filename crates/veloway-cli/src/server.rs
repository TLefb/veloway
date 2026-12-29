use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, Mutex};
use tokio::task::JoinHandle;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tracing::{info, warn};
use veloway_core::catalog::{
    curated_catalog_entries, fetch_catalog, install_catalog_entry_with_cancel,
};
use veloway_core::{
    all_workouts, begin_route_operation, cache_and_optimize_route_video_with_cancel,
    cleanup_stale_temp_files, ensure_demo_routes, ensure_starter_routes, export_ride_gpx,
    export_ride_tcx, format_ride_debug_line, french_youtube_catalog_entries,
    is_ffmpeg_available_in, route_cancel_error, tools_dir_for_routes, CatalogEntry,
    DebugLogSnapshot, DownloadProgress, DownloadStatus, ExportedRideFile, GhostConfig,
    PanoramaxClient, RideEngine, RideRecord, RideState, RideTelemetry, RouteDetail, RouteLibrary,
    RouteManifest, RoutePoint, RouteSummary, SensorHub, SensorState, SimulatorInput, Storage,
    SystemCapabilities, TrainerCommand, UpdateCheckResult, UserProfile, VelowayError,
    VideoPreloader, VisualMode, WorkoutPreset,
};

use crate::media::serve_media;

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
    pub offline_seed: bool,
    pub preload_videos: bool,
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
    pub preloader: VideoPreloader,
    pub engine: Arc<Mutex<RideEngine>>,
    pub event_tx: broadcast::Sender<ServerEvent>,
    pub offline_seed: bool,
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
    #[serde(default)]
    start_distance_m: Option<f64>,
    #[serde(default)]
    workout_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkoutBiasRequest {
    bias_pct: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportQuery {
    #[serde(default)]
    format: Option<String>,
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportZwoRequest {
    filename: String,
    zwo_content: String,
}

fn build_route_summary(
    library: &RouteLibrary,
    manifest: &RouteManifest,
    favorites: &HashSet<String>,
    history: &[RideRecord],
    checkpoints: &HashMap<String, f64>,
) -> RouteSummary {
    let mut summary = library.build_summary(manifest, favorites, history, Some("/media"));
    RouteLibrary::apply_checkpoint(&mut summary, checkpoints);
    summary
}

fn build_route_detail(
    library: &RouteLibrary,
    manifest: &RouteManifest,
    favorites: &HashSet<String>,
    history: &[RideRecord],
    checkpoints: &HashMap<String, f64>,
) -> RouteDetail {
    let mut detail = library.build_detail(manifest, favorites, history, Some("/media"));
    RouteLibrary::apply_checkpoint(&mut detail.summary, checkpoints);
    detail
}

fn needs_initial_panoramas(points: &[RoutePoint], start_dist_m: f64, end_dist_m: f64) -> bool {
    let mut total = 0usize;
    let mut populated = 0usize;
    for p in points {
        if p.dist_m < start_dist_m || p.dist_m > end_dist_m {
            continue;
        }
        total += 1;
        if p.pano_url.is_some() {
            populated += 1;
        }
    }
    if total == 0 {
        return false;
    }
    populated == 0 || (total >= 20 && populated * 4 < total)
}

fn window_needs_panoramas(
    points: &[RoutePoint],
    start_dist_m: f64,
    end_dist_m: f64,
    step_m: f64,
) -> bool {
    if step_m <= 15.0 {
        return points
            .iter()
            .any(|p| p.dist_m >= start_dist_m && p.dist_m <= end_dist_m && p.pano_url.is_none());
    }
    let spacing = step_m.max(20.0);
    let mut last_covered_dist: Option<f64> = None;
    for p in points {
        if p.dist_m < start_dist_m || p.dist_m > end_dist_m {
            continue;
        }
        if p.pano_url.is_some() {
            last_covered_dist = Some(p.dist_m);
            continue;
        }
        if last_covered_dist.is_none_or(|d| p.dist_m - d >= spacing) {
            return true;
        }
    }
    false
}

fn persist_panorama_updates(library: &RouteLibrary, route_id: &str, updates: &[(usize, String)]) {
    if updates.is_empty() {
        return;
    }
    if let Ok(mut manifest) = library.load_manifest(route_id) {
        for (idx, url) in updates {
            if let Some(point) = manifest.points.get_mut(*idx) {
                point.pano_url = Some(url.clone());
            }
        }
        if manifest.thumbnail_url.is_none() {
            manifest.thumbnail_url = manifest.points.iter().find_map(|p| p.pano_url.clone());
        }
        let _ = library.save_manifest(&manifest);
    }
}

pub struct ServerRuntime {
    pub state: SharedState,
    pub router: Router,
    tasks: Vec<JoinHandle<()>>,
    _watcher: Option<RecommendedWatcher>,
}

impl ServerRuntime {
    pub fn shutdown(self) {
        self.state.preloader.shutdown();
        self.state.sensor_hub.set_ride_active(false);
        self.state.sensor_hub.send_simulation_grade(0.0);
        self.state.sensor_hub.shutdown_ble();
        for task in self.tasks {
            task.abort();
        }
    }
}

pub async fn build_server(config: &ServerConfig) -> Result<ServerRuntime> {
    let storage = Storage::new(config.data_dir.clone());
    let library = RouteLibrary::new(storage.routes_dir());
    std::fs::create_dir_all(library.routes_dir())?;
    cleanup_stale_temp_files(library.routes_dir());

    if config.offline_seed {
        let _ = ensure_demo_routes(&library)?;
    } else {
        match tokio::time::timeout(Duration::from_secs(45), ensure_starter_routes(&library)).await {
            Ok(Ok(manifests)) if !manifests.is_empty() => {}
            Ok(Ok(_)) => {
                let _ = ensure_demo_routes(&library)?;
            }
            Ok(Err(err)) => {
                warn!("Échec de l'installation des parcours de démarrage : {err}");
                let _ = ensure_demo_routes(&library)?;
            }
            Err(_) => {
                warn!("Délai dépassé lors de l'installation des parcours de démarrage");
                let _ = ensure_demo_routes(&library)?;
            }
        }
    }

    let mut profile = storage.load_profile()?;
    let simulator_enabled = config.simulator || profile.use_simulator;
    if config.simulator && !profile.use_simulator {
        profile.use_simulator = true;
        let _ = storage.save_profile(&profile);
    }

    let sensor_hub = SensorHub::new(simulator_enabled);
    sensor_hub.set_debug_log_file(config.data_dir.join("debug-telemetry.log"));
    sensor_hub.configure_remote_debug(
        profile.remote_debug_enabled,
        profile.remote_debug_url.clone(),
        profile.remote_debug_token.clone(),
    );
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
    let preloader = VideoPreloader::new();

    let state = Arc::new(AppState {
        storage,
        library,
        sensor_hub,
        preloader,
        engine,
        event_tx,
        offline_seed: config.offline_seed,
    });

    let mut tasks = vec![
        state.sensor_hub.spawn_background_loop(),
        state.sensor_hub.spawn_remote_debug_loop(),
        spawn_sensor_event_bridge(state.clone()),
        spawn_engine_loop(state.clone()),
    ];
    if !config.offline_seed {
        tasks.push(spawn_panoramax_lookahead(state.clone()));
    }
    if config.preload_videos {
        let lib_for_preload = state.library.clone();
        let storage_for_preload = state.storage.clone();
        let tx_progress = state.event_tx.clone();
        let tx_ready = state.event_tx.clone();
        tasks.push(state.preloader.spawn_loop(
            move || lib_for_preload.clone(),
            move || storage_for_preload.load_favorites().unwrap_or_default(),
            move |progress| {
                let _ = tx_progress.send(ServerEvent::DownloadProgress { data: progress });
            },
            move |_route_id| {
                let _ = tx_ready.send(ServerEvent::RoutesChanged);
            },
        ));
        state.preloader.trigger_scan();
    }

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
        let mut ticker = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_secs(1),
            Duration::from_secs(1),
        );
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                res = rx.recv() => {
                    match res {
                        Ok(sensor_state) => {
                            let _ = state
                                .event_tx
                                .send(ServerEvent::Sensors { data: sensor_state });
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = ticker.tick() => {
                    let is_running = {
                        let engine = state.engine.lock().await;
                        engine.state() == RideState::Running
                    };
                    if !is_running {
                        let _ = state.event_tx.send(ServerEvent::Sensors {
                            data: state.sensor_hub.state(),
                        });
                    }
                }
            }
        }
    })
}

fn spawn_engine_loop(state: SharedState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(100));
        let mut last_tick = Instant::now();
        let mut last_debug_log_at: Option<Instant> = None;
        loop {
            interval.tick().await;
            let now = Instant::now();
            let dt = now.duration_since(last_tick).as_secs_f64().clamp(0.01, 0.5);
            last_tick = now;

            let reading = state.sensor_hub.reading();
            let (telemetry, trainer_cmd, ride_active, should_emit) = {
                let mut engine = state.engine.lock().await;
                let was_in_ride = matches!(engine.state(), RideState::Running | RideState::Paused);
                let (tel, cmd) = engine.tick(dt, &reading);
                let in_ride = matches!(tel.state, RideState::Running | RideState::Paused);
                let ride_active = tel.state == RideState::Running && !tel.auto_paused;
                (tel, cmd, ride_active, was_in_ride || in_ride)
            };
            state.sensor_hub.set_ride_active(ride_active);

            if let Some(cmd) = trainer_cmd {
                match cmd {
                    TrainerCommand::SimGrade(grade_pct) => {
                        state.sensor_hub.send_simulation_grade(grade_pct);
                    }
                    TrainerCommand::ErgWatts(watts) => {
                        state.sensor_hub.send_target_power(watts);
                    }
                }
            }

            if matches!(telemetry.state, RideState::Running | RideState::Paused) {
                state.preloader.mark_ride_active_sync();
                if last_debug_log_at
                    .is_none_or(|ts| now.saturating_duration_since(ts) >= Duration::from_secs(1))
                {
                    last_debug_log_at = Some(now);
                    state
                        .sensor_hub
                        .record_debug_line(format_ride_debug_line(&telemetry));
                }
            } else {
                state.preloader.set_ride_inactive();
                last_debug_log_at = None;
            }

            if should_emit {
                let _ = state.event_tx.send(ServerEvent::Telemetry {
                    data: Box::new(telemetry),
                });
            }
        }
    })
}

fn spawn_panoramax_lookahead(state: SharedState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let panoramax = PanoramaxClient::new();
        let mut interval = tokio::time::interval(Duration::from_millis(2500));
        let mut attempted_up_to: Option<(String, f64)> = None;

        loop {
            interval.tick().await;
            let context = {
                let engine = state.engine.lock().await;
                engine.active_route_context()
            };

            let Some((route_id, VisualMode::StreetView, dist_m, mut points)) = context else {
                attempted_up_to = None;
                continue;
            };

            let window_end = dist_m + 2000.0;
            let fetch_start = match &attempted_up_to {
                Some((prev_id, prev_end)) if prev_id == &route_id => {
                    if window_end < *prev_end + 250.0 {
                        continue;
                    }
                    dist_m.max(*prev_end - 60.0)
                }
                _ => dist_m,
            };

            if !window_needs_panoramas(&points, fetch_start, window_end, 10.0) {
                attempted_up_to = Some((route_id, window_end));
                continue;
            }

            if let Ok(updates) = tokio::time::timeout(
                Duration::from_secs(12),
                panoramax.populate_window(&mut points, fetch_start, window_end, 10.0),
            )
            .await
            {
                attempted_up_to = Some((route_id.clone(), window_end));
                if !updates.is_empty() {
                    persist_panorama_updates(&state.library, &route_id, &updates);
                    let telemetry = {
                        let mut engine = state.engine.lock().await;
                        engine.apply_panoramas(&route_id, &updates);
                        engine.telemetry()
                    };
                    let _ = state.event_tx.send(ServerEvent::Telemetry {
                        data: Box::new(telemetry),
                    });
                }
            }
        }
    })
}

fn is_relevant_route_watch_event(event: &notify::Event) -> bool {
    let is_mutation = matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    );
    veloway_core::is_relevant_route_watch_event(is_mutation, &event.paths)
}

fn spawn_routes_watcher(
    state: SharedState,
) -> (Option<RecommendedWatcher>, Option<JoinHandle<()>>) {
    let routes_dir = state.library.routes_dir().to_path_buf();
    let (tx, mut rx) = mpsc::unbounded_channel::<()>();

    let watcher_result = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res {
            if is_relevant_route_watch_event(&event) {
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
    let preloader = state.preloader.clone();
    let task = tokio::spawn(async move {
        while rx.recv().await.is_some() {
            tokio::time::sleep(Duration::from_millis(250)).await;
            while rx.try_recv().is_ok() {}
            preloader.trigger_scan();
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
        .route(
            "/api/sensors/test-resistance",
            post(test_trainer_resistance),
        )
        .route("/api/simulator/input", post(set_simulator_input))
        .route("/api/system/capabilities", get(get_system_capabilities))
        .route("/api/system/update-check", get(get_update_check))
        .route("/api/system/debug-log", get(get_debug_log))
        .route("/api/routes", get(list_routes))
        .route("/api/routes/import-gpx", post(import_gpx))
        .route("/api/routes/{id}", get(get_route).delete(delete_route))
        .route("/api/routes/{id}/favorite", post(toggle_favorite))
        .route("/api/routes/{id}/cache-video", post(cache_route_video))
        .route("/api/routes/{id}/cancel-video", post(cancel_route_video))
        .route("/api/workouts", get(list_workouts))
        .route("/api/workouts/import-zwo", post(import_zwo_workout))
        .route("/api/ride/start", post(start_ride))
        .route("/api/ride/pause", post(pause_ride))
        .route("/api/ride/resume", post(resume_ride))
        .route("/api/ride/slope-intensity", post(set_slope_intensity))
        .route("/api/ride/workout-bias", post(set_workout_bias))
        .route("/api/ride/workout-skip", post(skip_workout_block))
        .route("/api/ride/finish", post(finish_ride))
        .route("/api/ride/telemetry", get(get_telemetry))
        .route("/api/history", get(list_history))
        .route("/api/history/{id}", delete(delete_history_entry))
        .route("/api/history/{id}/export", get(export_ride))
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
    let runtime = build_server(&config).await?;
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

async fn get_system_capabilities(State(state): State<SharedState>) -> Json<SystemCapabilities> {
    let tools_dir = tools_dir_for_routes(state.library.routes_dir());
    Json(SystemCapabilities {
        ffmpeg_available: is_ffmpeg_available_in(&tools_dir),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        updater_supported: false,
    })
}

async fn get_update_check() -> Json<UpdateCheckResult> {
    Json(UpdateCheckResult {
        supported: false,
        available: false,
        current_version: env!("CARGO_PKG_VERSION").to_string(),
        latest_version: None,
        notes: None,
        pub_date: None,
    })
}

async fn get_debug_log(State(state): State<SharedState>) -> Json<DebugLogSnapshot> {
    Json(DebugLogSnapshot {
        log: state.sensor_hub.debug_log_text(),
        file_path: state.sensor_hub.debug_log_path(),
    })
}

async fn cache_route_video(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<RouteSummary>, ApiError> {
    let cancel_guard = begin_route_operation(&id);
    let _preload_guard = state.preloader.begin_foreground(&id).await;
    if cancel_guard.is_cancelled() {
        let err = route_cancel_error();
        let _ = state.event_tx.send(ServerEvent::DownloadProgress {
            data: DownloadProgress {
                catalog_id: id.clone(),
                status: DownloadStatus::Error,
                progress_pct: 0.0,
                message: err.to_string(),
            },
        });
        return Err(ApiError(err));
    }
    let cancel_token = cancel_guard.token();
    let event_tx = state.event_tx.clone();
    let error_emitted = Arc::new(AtomicBool::new(false));
    let error_emitted_cb = Arc::clone(&error_emitted);
    let manifest = cache_and_optimize_route_video_with_cancel(
        &state.library,
        &id,
        &cancel_token,
        move |progress| {
            if progress.status == DownloadStatus::Error {
                error_emitted_cb.store(true, Ordering::Release);
            }
            let _ = event_tx.send(ServerEvent::DownloadProgress { data: progress });
        },
    )
    .await
    .map_err(|err| {
        if !error_emitted.swap(true, Ordering::AcqRel) {
            let _ = state.event_tx.send(ServerEvent::DownloadProgress {
                data: DownloadProgress {
                    catalog_id: id.clone(),
                    status: DownloadStatus::Error,
                    progress_pct: 0.0,
                    message: err.to_string(),
                },
            });
        }
        ApiError(err)
    })?;

    let _ = state.event_tx.send(ServerEvent::RoutesChanged);

    let favorites = state.storage.load_favorites()?;
    let history = state.storage.load_history()?;
    let checkpoints = state.storage.load_checkpoints()?;
    let summary = build_route_summary(
        &state.library,
        &manifest,
        &favorites,
        &history,
        &checkpoints,
    );
    Ok(Json(summary))
}

async fn cancel_route_video(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
) -> StatusCode {
    state.preloader.cancel_route(&id).await;
    StatusCode::NO_CONTENT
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
    profile.slope_intensity_pct = profile.slope_intensity_pct.clamp(0.0, 150.0);
    if !profile.weekly_goal_km.is_finite() {
        profile.weekly_goal_km = 80.0;
    }
    profile.weekly_goal_km = profile.weekly_goal_km.clamp(10.0, 500.0);
    state.storage.save_profile(&profile)?;
    {
        let mut engine = state.engine.lock().await;
        engine.reload_profile(profile.clone());
    }
    state.sensor_hub.set_use_simulator(profile.use_simulator);
    state.sensor_hub.configure_remote_debug(
        profile.remote_debug_enabled,
        profile.remote_debug_url.clone(),
        profile.remote_debug_token.clone(),
    );
    Ok(Json(profile))
}

async fn get_sensors(State(state): State<SharedState>) -> Json<SensorState> {
    Json(state.sensor_hub.state())
}

async fn scan_sensors(State(state): State<SharedState>) -> Json<SensorState> {
    Json(state.sensor_hub.trigger_scan())
}

async fn test_trainer_resistance(State(state): State<SharedState>) -> Json<SensorState> {
    Json(state.sensor_hub.trigger_resistance_test())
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
    let checkpoints = state.storage.load_checkpoints()?;
    let summaries = manifests
        .iter()
        .map(|m| build_route_summary(&state.library, m, &favorites, &history, &checkpoints))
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
    let checkpoints = state.storage.load_checkpoints()?;
    let detail = build_route_detail(
        &state.library,
        &manifest,
        &favorites,
        &history,
        &checkpoints,
    );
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
    let checkpoints = state.storage.load_checkpoints()?;
    let summary = build_route_summary(
        &state.library,
        &manifest,
        &favorites,
        &history,
        &checkpoints,
    );
    Ok(Json(summary))
}

async fn list_workouts(State(state): State<SharedState>) -> Json<Vec<WorkoutPreset>> {
    Json(all_workouts(&state.storage))
}

async fn import_zwo_workout(
    State(state): State<SharedState>,
    Json(req): Json<ImportZwoRequest>,
) -> Result<Json<WorkoutPreset>, ApiError> {
    let preset = state
        .storage
        .save_zwo_workout(&req.filename, &req.zwo_content)?;
    Ok(Json(preset))
}

async fn delete_route(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.preloader.notify_route_deleted(&id).await?;
    state.library.delete_route(&id)?;
    let _ = state.event_tx.send(ServerEvent::RoutesChanged);
    Ok(StatusCode::NO_CONTENT)
}

async fn start_ride(
    State(state): State<SharedState>,
    Json(req): Json<StartRideRequest>,
) -> Result<Json<RideTelemetry>, ApiError> {
    let manifest = state.library.load_manifest(&req.route_id)?;
    if manifest.visual_mode == VisualMode::Video {
        let has_local_video = manifest
            .video_file
            .as_deref()
            .is_some_and(|f| state.library.route_dir(&manifest.id).join(f).is_file());
        if !has_local_video {
            return Err(ApiError(VelowayError::InvalidRoute(
                "La vidéo locale de ce parcours n'est pas encore prête.".to_string(),
            )));
        }
    }

    let (mut telemetry, context) = {
        let mut engine = state.engine.lock().await;
        let tel = engine.start_ride_with_options(
            &req.route_id,
            req.ghost,
            req.start_distance_m.unwrap_or(0.0),
            req.workout_id.as_deref(),
        )?;
        let ctx = engine.active_route_context();
        (tel, ctx)
    };

    if !state.offline_seed {
        if let Some((active_id, VisualMode::StreetView, dist_m, mut points)) = context {
            if needs_initial_panoramas(&points, dist_m, dist_m + 1200.0) {
                let panoramax = PanoramaxClient::new();
                if let Ok(updates) = tokio::time::timeout(
                    Duration::from_secs(4),
                    panoramax.populate_window(&mut points, dist_m, dist_m + 1200.0, 10.0),
                )
                .await
                {
                    if !updates.is_empty() {
                        persist_panorama_updates(&state.library, &active_id, &updates);
                        let mut engine = state.engine.lock().await;
                        engine.apply_panoramas(&active_id, &updates);
                        telemetry = engine.telemetry();
                    }
                }
            }
        }
    }

    state
        .sensor_hub
        .set_ride_active(telemetry.state == RideState::Running && !telemetry.auto_paused);
    state.preloader.set_ride_active(true).await;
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
    state.sensor_hub.set_ride_active(false);
    state.sensor_hub.send_simulation_grade(0.0);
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
    state
        .sensor_hub
        .set_ride_active(telemetry.state == RideState::Running && !telemetry.auto_paused);
    let _ = state.event_tx.send(ServerEvent::Telemetry {
        data: Box::new(telemetry.clone()),
    });
    Ok(Json(telemetry))
}

async fn set_workout_bias(
    State(state): State<SharedState>,
    Json(req): Json<WorkoutBiasRequest>,
) -> Result<Json<RideTelemetry>, ApiError> {
    let telemetry = {
        let mut engine = state.engine.lock().await;
        engine.set_workout_bias(req.bias_pct)?
    };
    let _ = state.event_tx.send(ServerEvent::Telemetry {
        data: Box::new(telemetry.clone()),
    });
    Ok(Json(telemetry))
}

async fn skip_workout_block(
    State(state): State<SharedState>,
) -> Result<Json<RideTelemetry>, ApiError> {
    let telemetry = {
        let mut engine = state.engine.lock().await;
        engine.skip_workout_block()?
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
    state.sensor_hub.set_ride_active(false);
    state.sensor_hub.send_simulation_grade(0.0);
    state.preloader.set_ride_active(false).await;
    let _ = state.event_tx.send(ServerEvent::Telemetry {
        data: Box::new(telemetry),
    });
    let _ = state.event_tx.send(ServerEvent::RoutesChanged);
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

async fn delete_history_entry(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<RideRecord>>, ApiError> {
    let records = state.storage.delete_ride(&id)?;
    let _ = state.event_tx.send(ServerEvent::RoutesChanged);
    Ok(Json(records))
}

async fn export_ride(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ExportQuery>,
) -> Result<Json<ExportedRideFile>, ApiError> {
    let records = state.storage.load_history()?;
    let record = records
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| VelowayError::RouteNotFound(id))?;
    let route = state.library.load_manifest(&record.route_id).ok();
    let fmt = query
        .format
        .as_deref()
        .unwrap_or("gpx")
        .trim()
        .to_ascii_lowercase();
    let exported = match fmt.as_str() {
        "gpx" => export_ride_gpx(&record, route.as_ref()),
        "tcx" => export_ride_tcx(&record, route.as_ref()),
        _ => {
            return Err(ApiError(VelowayError::InvalidState(format!(
                "Format d'export non pris en charge : {fmt}"
            ))));
        }
    };
    Ok(Json(exported))
}

async fn get_catalog(State(state): State<SharedState>) -> Json<Vec<CatalogEntry>> {
    let entries = fetch_catalog(&state.library, None).await;
    Json(entries)
}

async fn install_catalog(
    State(state): State<SharedState>,
    Json(req): Json<InstallCatalogRequest>,
) -> Result<Json<RouteSummary>, ApiError> {
    let cancel_guard = begin_route_operation(&req.catalog_id);
    let _preload_guard = state.preloader.begin_foreground(&req.catalog_id).await;
    if cancel_guard.is_cancelled() {
        let err = route_cancel_error();
        let _ = state.event_tx.send(ServerEvent::DownloadProgress {
            data: DownloadProgress {
                catalog_id: req.catalog_id.clone(),
                status: DownloadStatus::Error,
                progress_pct: 0.0,
                message: err.to_string(),
            },
        });
        return Err(ApiError(err));
    }
    let cancel_token = cancel_guard.token();
    let entry = if let Some(preset) = curated_catalog_entries()
        .into_iter()
        .chain(french_youtube_catalog_entries())
        .find(|e| e.id == req.catalog_id)
    {
        preset
    } else {
        let catalog = tokio::select! {
            biased;
            _ = cancel_token.cancelled() => {
                let err = route_cancel_error();
                let _ = state.event_tx.send(ServerEvent::DownloadProgress {
                    data: DownloadProgress {
                        catalog_id: req.catalog_id.clone(),
                        status: DownloadStatus::Error,
                        progress_pct: 0.0,
                        message: err.to_string(),
                    },
                });
                return Err(ApiError(err));
            }
            catalog = fetch_catalog(&state.library, None) => catalog,
        };
        if cancel_guard.is_cancelled() {
            let err = route_cancel_error();
            let _ = state.event_tx.send(ServerEvent::DownloadProgress {
                data: DownloadProgress {
                    catalog_id: req.catalog_id.clone(),
                    status: DownloadStatus::Error,
                    progress_pct: 0.0,
                    message: err.to_string(),
                },
            });
            return Err(ApiError(err));
        }
        catalog
            .into_iter()
            .find(|e| e.id == req.catalog_id)
            .ok_or_else(|| {
                let err = VelowayError::CatalogNotFound(req.catalog_id.clone());
                let _ = state.event_tx.send(ServerEvent::DownloadProgress {
                    data: DownloadProgress {
                        catalog_id: req.catalog_id.clone(),
                        status: DownloadStatus::Error,
                        progress_pct: 0.0,
                        message: err.to_string(),
                    },
                });
                err
            })?
    };

    if cancel_guard.is_cancelled() {
        let err = route_cancel_error();
        let _ = state.event_tx.send(ServerEvent::DownloadProgress {
            data: DownloadProgress {
                catalog_id: req.catalog_id.clone(),
                status: DownloadStatus::Error,
                progress_pct: 0.0,
                message: err.to_string(),
            },
        });
        return Err(ApiError(err));
    }

    let event_tx = state.event_tx.clone();
    let error_emitted = Arc::new(AtomicBool::new(false));
    let error_emitted_cb = Arc::clone(&error_emitted);
    let manifest =
        install_catalog_entry_with_cancel(&entry, &state.library, &cancel_token, move |progress| {
            if progress.status == DownloadStatus::Error {
                error_emitted_cb.store(true, Ordering::Release);
            }
            let _ = event_tx.send(ServerEvent::DownloadProgress { data: progress });
        })
        .await
        .map_err(|err| {
            if !error_emitted.swap(true, Ordering::AcqRel) {
                let _ = state.event_tx.send(ServerEvent::DownloadProgress {
                    data: DownloadProgress {
                        catalog_id: req.catalog_id.clone(),
                        status: DownloadStatus::Error,
                        progress_pct: 0.0,
                        message: err.to_string(),
                    },
                });
            }
            ApiError(err)
        })?;

    let _ = state.event_tx.send(ServerEvent::RoutesChanged);

    let favorites = state.storage.load_favorites()?;
    let history = state.storage.load_history()?;
    let checkpoints = state.storage.load_checkpoints()?;
    let summary = build_route_summary(
        &state.library,
        &manifest,
        &favorites,
        &history,
        &checkpoints,
    );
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
    let checkpoints = state.storage.load_checkpoints()?;
    let summary = build_route_summary(
        &state.library,
        &manifest,
        &favorites,
        &history,
        &checkpoints,
    );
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
