#![forbid(unsafe_code)]

mod media;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::UpdaterExt;
use tokio::sync::Notify;
use tokio::time::MissedTickBehavior;
use veloway_core::{
    all_workouts, begin_route_operation, cache_and_optimize_route_video_with_cancel,
    cleanup_stale_temp_files, curated_catalog_entries, ensure_demo_routes, ensure_starter_routes,
    export_ride_gpx, export_ride_tcx, fetch_catalog as fetch_remote_catalog,
    format_ride_debug_line, french_youtube_catalog_entries, install_catalog_entry_with_cancel,
    is_ffmpeg_available_in, route_cancel_error, terminate_active_video_processes,
    tools_dir_for_routes, CatalogEntry, DebugLogSnapshot, DownloadProgress, DownloadStatus,
    ExportedRideFile, GhostConfig, PanoramaxClient, RideEngine, RideRecord, RideState,
    RideTelemetry, RouteDetail, RouteLibrary, RoutePoint, RouteSummary, SensorHub, SensorState,
    SimulatorInput, Storage, SystemCapabilities, TrainerCommand, UpdateCheckResult, UpdateProgress,
    UserProfile, VelowayError, VideoPreloader, VisualMode, WorkoutPreset,
};

const EVENT_TELEMETRY: &str = "veloway:telemetry";
const EVENT_SENSORS: &str = "veloway:sensors";
const EVENT_ROUTES_CHANGED: &str = "veloway:routesChanged";
const EVENT_DOWNLOAD_PROGRESS: &str = "veloway:downloadProgress";
const EVENT_UPDATE_PROGRESS: &str = "veloway://update-progress";

struct AppState {
    storage: Storage,
    routes_dir: Arc<RwLock<PathBuf>>,
    engine: Arc<Mutex<RideEngine>>,
    sensors: SensorHub,
    preloader: VideoPreloader,
    media_base_url: String,
    catalog_cache: RwLock<Vec<CatalogEntry>>,
    watcher: Mutex<Option<RecommendedWatcher>>,
    watched_dir: Mutex<PathBuf>,
    exit_cleanup_done: AtomicBool,
}

impl AppState {
    fn current_routes_dir(&self) -> PathBuf {
        self.routes_dir
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn current_library(&self) -> RouteLibrary {
        RouteLibrary::new(self.current_routes_dir())
    }
}

fn default_data_dir() -> PathBuf {
    if let Some(base) = dirs::data_local_dir() {
        #[cfg(target_os = "windows")]
        {
            return base.join("Veloway");
        }
        #[cfg(not(target_os = "windows"))]
        {
            return base.join("veloway");
        }
    }
    PathBuf::from(".veloway")
}

#[tauri::command]
fn get_system_capabilities(state: State<'_, AppState>) -> SystemCapabilities {
    let routes_dir = state.current_routes_dir();
    let tools_dir = tools_dir_for_routes(&routes_dir);
    SystemCapabilities {
        ffmpeg_available: is_ffmpeg_available_in(&tools_dir),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        updater_supported: true,
    }
}

#[tauri::command]
fn get_debug_log(state: State<'_, AppState>) -> DebugLogSnapshot {
    DebugLogSnapshot {
        log: state.sensors.debug_log_text(),
        file_path: state.sensors.debug_log_path(),
    }
}

#[tauri::command]
async fn check_for_update(app: AppHandle) -> Result<UpdateCheckResult, String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    match updater.check().await.map_err(|e| e.to_string())? {
        Some(update) => Ok(UpdateCheckResult {
            supported: true,
            available: true,
            current_version,
            latest_version: Some(update.version),
            notes: update.body,
            pub_date: update.date.map(|d| d.to_string()),
        }),
        None => Ok(UpdateCheckResult {
            supported: true,
            available: false,
            current_version,
            latest_version: None,
            notes: None,
            pub_date: None,
        }),
    }
}

#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Err("Aucune mise à jour disponible".to_string());
    };

    let downloaded = Arc::new(AtomicU64::new(0));
    let downloaded_for_chunk = downloaded.clone();
    let downloaded_for_finish = downloaded.clone();
    let app_for_chunk = app.clone();
    let app_for_finish = app.clone();

    update
        .download_and_install(
            move |chunk_len, content_len| {
                let total_downloaded = downloaded_for_chunk
                    .fetch_add(chunk_len as u64, Ordering::Relaxed)
                    .saturating_add(chunk_len as u64);
                let progress_pct = match content_len {
                    Some(total) if total > 0 => {
                        ((total_downloaded as f64) / (total as f64) * 100.0).clamp(0.0, 99.0)
                    }
                    _ => 0.0,
                };
                let message = match content_len {
                    Some(total) if total > 0 => format!(
                        "Téléchargement : {:.1} / {:.1} Mo",
                        (total_downloaded as f64) / (1024.0 * 1024.0),
                        (total as f64) / (1024.0 * 1024.0)
                    ),
                    _ => format!(
                        "Téléchargement : {:.1} Mo",
                        (total_downloaded as f64) / (1024.0 * 1024.0)
                    ),
                };
                let _ = app_for_chunk.emit(
                    EVENT_UPDATE_PROGRESS,
                    UpdateProgress {
                        stage: "downloading".to_string(),
                        downloaded_bytes: total_downloaded,
                        total_bytes: content_len,
                        progress_pct,
                        message,
                    },
                );
            },
            move || {
                let total_downloaded = downloaded_for_finish.load(Ordering::Relaxed);
                let _ = app_for_finish.emit(
                    EVENT_UPDATE_PROGRESS,
                    UpdateProgress {
                        stage: "installing".to_string(),
                        downloaded_bytes: total_downloaded,
                        total_bytes: Some(total_downloaded),
                        progress_pct: 100.0,
                        message: "Installation de la mise à jour…".to_string(),
                    },
                );
            },
        )
        .await
        .map_err(|e| e.to_string())?;

    app.restart()
}

#[tauri::command]
async fn cache_route_video(
    app: AppHandle,
    state: State<'_, AppState>,
    route_id: String,
) -> Result<RouteSummary, String> {
    let cancel_guard = begin_route_operation(&route_id);
    let _preload_guard = state.preloader.begin_foreground(&route_id).await;
    if cancel_guard.is_cancelled() {
        let msg = route_cancel_error().to_string();
        let _ = app.emit(
            EVENT_DOWNLOAD_PROGRESS,
            DownloadProgress {
                catalog_id: route_id.clone(),
                status: DownloadStatus::Error,
                progress_pct: 0.0,
                message: msg.clone(),
            },
        );
        return Err(msg);
    }
    let cancel_token = cancel_guard.token();
    let library = state.current_library();
    let progress_app = app.clone();
    let error_emitted = Arc::new(AtomicBool::new(false));
    let error_emitted_cb = Arc::clone(&error_emitted);
    let manifest = cache_and_optimize_route_video_with_cancel(
        &library,
        &route_id,
        &cancel_token,
        move |progress| {
            if progress.status == DownloadStatus::Error {
                error_emitted_cb.store(true, Ordering::Release);
            }
            let _ = progress_app.emit(EVENT_DOWNLOAD_PROGRESS, progress);
        },
    )
    .await
    .map_err(|e| {
        let msg = e.to_string();
        if !error_emitted.swap(true, Ordering::AcqRel) {
            let _ = app.emit(
                EVENT_DOWNLOAD_PROGRESS,
                DownloadProgress {
                    catalog_id: route_id.clone(),
                    status: DownloadStatus::Error,
                    progress_pct: 0.0,
                    message: msg.clone(),
                },
            );
        }
        msg
    })?;

    let favorites = state.storage.load_favorites().unwrap_or_default();
    let history = state.storage.load_history().unwrap_or_default();
    let checkpoints = state.storage.load_checkpoints().unwrap_or_default();
    let mut summary = library.build_summary(
        &manifest,
        &favorites,
        &history,
        Some(state.media_base_url.as_str()),
    );
    RouteLibrary::apply_checkpoint(&mut summary, &checkpoints);
    let _ = app.emit(EVENT_ROUTES_CHANGED, ());
    Ok(summary)
}

#[tauri::command]
async fn cancel_route_video(state: State<'_, AppState>, route_id: String) -> Result<(), String> {
    state.preloader.cancel_route(&route_id).await;
    Ok(())
}

#[tauri::command]
fn get_profile(state: State<'_, AppState>) -> Result<UserProfile, String> {
    state.storage.load_profile().map_err(|e| e.to_string())
}

#[tauri::command]
fn save_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    mut profile: UserProfile,
) -> Result<UserProfile, String> {
    if profile.routes_dir.trim().is_empty() {
        profile.routes_dir = state.storage.routes_dir().to_string_lossy().into_owned();
    }
    profile.slope_intensity_pct = profile.slope_intensity_pct.clamp(0.0, 150.0);
    if !profile.weekly_goal_km.is_finite() {
        profile.weekly_goal_km = 80.0;
    }
    profile.weekly_goal_km = profile.weekly_goal_km.clamp(10.0, 500.0);

    state
        .storage
        .save_profile(&profile)
        .map_err(|e| e.to_string())?;
    state.sensors.set_use_simulator(profile.use_simulator);
    state.sensors.configure_remote_debug(
        profile.remote_debug_enabled,
        profile.remote_debug_url.clone(),
        profile.remote_debug_token.clone(),
    );

    let new_routes_dir = PathBuf::from(profile.routes_dir.trim());
    let _ = fs::create_dir_all(&new_routes_dir);

    let dir_changed = {
        let mut guard = state.routes_dir.write().unwrap_or_else(|e| e.into_inner());
        if *guard != new_routes_dir {
            *guard = new_routes_dir.clone();
            true
        } else {
            false
        }
    };

    if dir_changed {
        let mut watched = state.watched_dir.lock().unwrap_or_else(|e| e.into_inner());
        let mut watcher_guard = state.watcher.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut watcher) = *watcher_guard {
            let _ = watcher.unwatch(watched.as_path());
            let _ = watcher.watch(&new_routes_dir, RecursiveMode::Recursive);
        }
        *watched = new_routes_dir.clone();
    }

    {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        if dir_changed {
            engine.set_library(RouteLibrary::new(new_routes_dir));
        }
        engine.reload_profile(profile.clone());
    }

    if dir_changed {
        state.preloader.trigger_scan();
        let _ = app.emit(EVENT_ROUTES_CHANGED, ());
    }

    Ok(profile)
}

#[tauri::command]
fn get_sensor_state(state: State<'_, AppState>) -> SensorState {
    state.sensors.state()
}

#[tauri::command]
fn scan_sensors(state: State<'_, AppState>) -> SensorState {
    state.sensors.trigger_scan()
}

#[tauri::command]
async fn test_trainer_resistance(state: State<'_, AppState>) -> Result<SensorState, String> {
    Ok(state.sensors.trigger_resistance_test())
}

#[tauri::command]
fn set_simulator_input(
    state: State<'_, AppState>,
    power_w: f64,
    cadence_rpm: f64,
    heart_rate_bpm: Option<u16>,
) {
    state.sensors.set_simulator_input(SimulatorInput {
        power_w,
        cadence_rpm,
        heart_rate_bpm,
    });
}

#[tauri::command]
fn list_routes(state: State<'_, AppState>) -> Result<Vec<RouteSummary>, String> {
    let library = state.current_library();
    let manifests = library.list_manifests().map_err(|e| e.to_string())?;
    let favorites = state.storage.load_favorites().map_err(|e| e.to_string())?;
    let history = state.storage.load_history().map_err(|e| e.to_string())?;
    let checkpoints = state
        .storage
        .load_checkpoints()
        .map_err(|e| e.to_string())?;
    let media_base = state.media_base_url.as_str();

    Ok(manifests
        .iter()
        .map(|manifest| {
            let mut summary =
                library.build_summary(manifest, &favorites, &history, Some(media_base));
            RouteLibrary::apply_checkpoint(&mut summary, &checkpoints);
            summary
        })
        .collect())
}

#[tauri::command]
fn get_route(state: State<'_, AppState>, id: String) -> Result<RouteDetail, String> {
    let library = state.current_library();
    let manifest = library.load_manifest(&id).map_err(|e| e.to_string())?;
    let favorites = state.storage.load_favorites().map_err(|e| e.to_string())?;
    let history = state.storage.load_history().map_err(|e| e.to_string())?;
    let checkpoints = state
        .storage
        .load_checkpoints()
        .map_err(|e| e.to_string())?;

    let mut detail = library.build_detail(
        &manifest,
        &favorites,
        &history,
        Some(state.media_base_url.as_str()),
    );
    RouteLibrary::apply_checkpoint(&mut detail.summary, &checkpoints);
    Ok(detail)
}

#[tauri::command]
fn toggle_favorite(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<RouteSummary, String> {
    let library = state.current_library();
    let manifest = library.load_manifest(&id).map_err(|e| e.to_string())?;
    state
        .storage
        .toggle_favorite(&id)
        .map_err(|e| e.to_string())?;
    let favorites = state.storage.load_favorites().map_err(|e| e.to_string())?;
    let history = state.storage.load_history().map_err(|e| e.to_string())?;
    let checkpoints = state
        .storage
        .load_checkpoints()
        .map_err(|e| e.to_string())?;
    let mut summary = library.build_summary(
        &manifest,
        &favorites,
        &history,
        Some(state.media_base_url.as_str()),
    );
    RouteLibrary::apply_checkpoint(&mut summary, &checkpoints);
    let _ = app.emit(EVENT_ROUTES_CHANGED, ());
    Ok(summary)
}

#[tauri::command]
fn list_workouts(state: State<'_, AppState>) -> Vec<WorkoutPreset> {
    all_workouts(&state.storage)
}

#[tauri::command]
fn import_zwo_workout(
    state: State<'_, AppState>,
    filename: String,
    zwo_content: String,
) -> Result<WorkoutPreset, String> {
    state
        .storage
        .save_zwo_workout(&filename, &zwo_content)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_route(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    state
        .preloader
        .notify_route_deleted(&id)
        .await
        .map_err(|e| e.to_string())?;
    let library = state.current_library();
    library.delete_route(&id).map_err(|e| e.to_string())?;
    let _ = app.emit(EVENT_ROUTES_CHANGED, ());
    Ok(())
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

#[tauri::command]
async fn start_ride(
    app: AppHandle,
    state: State<'_, AppState>,
    route_id: String,
    ghost: GhostConfig,
    start_distance_m: Option<f64>,
    workout_id: Option<String>,
) -> Result<RideTelemetry, String> {
    let library = state.current_library();
    let manifest = library
        .load_manifest(&route_id)
        .map_err(|e| e.to_string())?;
    if manifest.visual_mode == VisualMode::Video {
        let has_local_video = manifest
            .video_file
            .as_deref()
            .is_some_and(|f| library.route_dir(&manifest.id).join(f).is_file());
        if !has_local_video {
            return Err("La vidéo locale de ce parcours n'est pas encore prête.".to_string());
        }
    }

    let start_dist = start_distance_m.unwrap_or(0.0);
    let (mut telemetry, context) = {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        let tel = engine
            .start_ride_with_options(&route_id, ghost, start_dist, workout_id.as_deref())
            .map_err(|e| e.to_string())?;
        let ctx = engine.active_route_context();
        (tel, ctx)
    };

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
                    let library = state.current_library();
                    persist_panorama_updates(&library, &active_id, &updates);
                    let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
                    engine.apply_panoramas(&active_id, &updates);
                    telemetry = engine.telemetry();
                }
            }
        }
    }

    state
        .sensors
        .set_ride_active(telemetry.state == RideState::Running && !telemetry.auto_paused);
    state.preloader.set_ride_active(true).await;
    let _ = app.emit(EVENT_TELEMETRY, telemetry.clone());
    Ok(telemetry)
}

#[tauri::command]
fn pause_ride(app: AppHandle, state: State<'_, AppState>) -> Result<RideTelemetry, String> {
    let telemetry = {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.pause_ride().map_err(|e| e.to_string())?
    };
    state.sensors.set_ride_active(false);
    state.sensors.send_simulation_grade(0.0);
    let _ = app.emit(EVENT_TELEMETRY, telemetry.clone());
    Ok(telemetry)
}

#[tauri::command]
fn resume_ride(app: AppHandle, state: State<'_, AppState>) -> Result<RideTelemetry, String> {
    let telemetry = {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.resume_ride().map_err(|e| e.to_string())?
    };
    state
        .sensors
        .set_ride_active(telemetry.state == RideState::Running && !telemetry.auto_paused);
    let _ = app.emit(EVENT_TELEMETRY, telemetry.clone());
    Ok(telemetry)
}

#[tauri::command]
fn set_workout_bias(
    app: AppHandle,
    state: State<'_, AppState>,
    bias_pct: f64,
) -> Result<RideTelemetry, String> {
    let telemetry = {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine
            .set_workout_bias(bias_pct)
            .map_err(|e| e.to_string())?
    };
    let _ = app.emit(EVENT_TELEMETRY, telemetry.clone());
    Ok(telemetry)
}

#[tauri::command]
fn skip_workout_block(app: AppHandle, state: State<'_, AppState>) -> Result<RideTelemetry, String> {
    let telemetry = {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.skip_workout_block().map_err(|e| e.to_string())?
    };
    let _ = app.emit(EVENT_TELEMETRY, telemetry.clone());
    Ok(telemetry)
}

#[tauri::command]
fn set_slope_intensity(state: State<'_, AppState>, pct: f64) {
    let clamped = pct.clamp(0.0, 150.0);
    {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.set_slope_intensity(clamped);
    }
    if let Ok(mut profile) = state.storage.load_profile() {
        profile.slope_intensity_pct = clamped;
        let _ = state.storage.save_profile(&profile);
    }
}

#[tauri::command]
async fn finish_ride(app: AppHandle, state: State<'_, AppState>) -> Result<RideRecord, String> {
    let (record, telemetry) = {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        let record = engine.finish_ride().map_err(|e| e.to_string())?;
        let telemetry = engine.telemetry();
        (record, telemetry)
    };
    state.sensors.set_ride_active(false);
    state.sensors.send_simulation_grade(0.0);
    state.preloader.set_ride_active(false).await;
    let _ = app.emit(EVENT_TELEMETRY, telemetry);
    let _ = app.emit(EVENT_ROUTES_CHANGED, ());
    Ok(record)
}

#[tauri::command]
fn get_telemetry(state: State<'_, AppState>) -> RideTelemetry {
    let engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
    engine.telemetry()
}

#[tauri::command]
fn list_history(state: State<'_, AppState>) -> Result<Vec<RideRecord>, String> {
    state.storage.load_history().map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_history_entry(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<RideRecord>, String> {
    let records = state.storage.delete_ride(&id).map_err(|e| e.to_string())?;
    let _ = app.emit(EVENT_ROUTES_CHANGED, ());
    Ok(records)
}

#[tauri::command]
fn export_ride(
    state: State<'_, AppState>,
    ride_id: String,
    format: String,
) -> Result<ExportedRideFile, String> {
    let records = state.storage.load_history().map_err(|e| e.to_string())?;
    let record = records
        .into_iter()
        .find(|r| r.id == ride_id)
        .ok_or_else(|| format!("Sortie introuvable : {ride_id}"))?;
    let library = state.current_library();
    let route = library.load_manifest(&record.route_id).ok();
    match format.trim().to_ascii_lowercase().as_str() {
        "gpx" => Ok(export_ride_gpx(&record, route.as_ref())),
        "tcx" => Ok(export_ride_tcx(&record, route.as_ref())),
        other => Err(format!("Format d'export non pris en charge : {other}")),
    }
}

#[tauri::command]
async fn fetch_catalog(state: State<'_, AppState>) -> Result<Vec<CatalogEntry>, String> {
    let library = state.current_library();
    let entries = fetch_remote_catalog(&library, None).await;
    {
        let mut cache = state
            .catalog_cache
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *cache = entries.clone();
    }
    Ok(entries)
}

#[tauri::command]
async fn install_catalog_route(
    app: AppHandle,
    state: State<'_, AppState>,
    catalog_id: String,
) -> Result<RouteSummary, String> {
    let cancel_guard = begin_route_operation(&catalog_id);
    let _preload_guard = state.preloader.begin_foreground(&catalog_id).await;
    if cancel_guard.is_cancelled() {
        let msg = route_cancel_error().to_string();
        let _ = app.emit(
            EVENT_DOWNLOAD_PROGRESS,
            DownloadProgress {
                catalog_id: catalog_id.clone(),
                status: DownloadStatus::Error,
                progress_pct: 0.0,
                message: msg.clone(),
            },
        );
        return Err(msg);
    }
    let cancel_token = cancel_guard.token();
    let library = state.current_library();
    let cached_entry = {
        let cache = state
            .catalog_cache
            .read()
            .unwrap_or_else(|e| e.into_inner());
        cache.iter().find(|entry| entry.id == catalog_id).cloned()
    };

    let entry = match cached_entry {
        Some(entry) => entry,
        None => {
            if let Some(preset) = curated_catalog_entries()
                .into_iter()
                .chain(french_youtube_catalog_entries())
                .find(|e| e.id == catalog_id)
            {
                preset
            } else {
                let entries = tokio::select! {
                    biased;
                    _ = cancel_token.cancelled() => {
                        let msg = route_cancel_error().to_string();
                        let _ = app.emit(
                            EVENT_DOWNLOAD_PROGRESS,
                            DownloadProgress {
                                catalog_id: catalog_id.clone(),
                                status: DownloadStatus::Error,
                                progress_pct: 0.0,
                                message: msg.clone(),
                            },
                        );
                        return Err(msg);
                    }
                    entries = fetch_remote_catalog(&library, None) => entries,
                };
                if cancel_guard.is_cancelled() {
                    let msg = route_cancel_error().to_string();
                    let _ = app.emit(
                        EVENT_DOWNLOAD_PROGRESS,
                        DownloadProgress {
                            catalog_id: catalog_id.clone(),
                            status: DownloadStatus::Error,
                            progress_pct: 0.0,
                            message: msg.clone(),
                        },
                    );
                    return Err(msg);
                }
                let found = entries.iter().find(|e| e.id == catalog_id).cloned();
                {
                    let mut cache = state
                        .catalog_cache
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *cache = entries;
                }
                found.ok_or_else(|| {
                    let msg = VelowayError::CatalogNotFound(catalog_id.clone()).to_string();
                    let _ = app.emit(
                        EVENT_DOWNLOAD_PROGRESS,
                        DownloadProgress {
                            catalog_id: catalog_id.clone(),
                            status: DownloadStatus::Error,
                            progress_pct: 0.0,
                            message: msg.clone(),
                        },
                    );
                    msg
                })?
            }
        }
    };

    if cancel_guard.is_cancelled() {
        let msg = route_cancel_error().to_string();
        let _ = app.emit(
            EVENT_DOWNLOAD_PROGRESS,
            DownloadProgress {
                catalog_id: catalog_id.clone(),
                status: DownloadStatus::Error,
                progress_pct: 0.0,
                message: msg.clone(),
            },
        );
        return Err(msg);
    }

    let progress_app = app.clone();
    let error_emitted = Arc::new(AtomicBool::new(false));
    let error_emitted_cb = Arc::clone(&error_emitted);
    let manifest =
        install_catalog_entry_with_cancel(&entry, &library, &cancel_token, move |progress| {
            if progress.status == DownloadStatus::Error {
                error_emitted_cb.store(true, Ordering::Release);
            }
            let _ = progress_app.emit(EVENT_DOWNLOAD_PROGRESS, progress);
        })
        .await
        .map_err(|e| {
            let msg = e.to_string();
            if !error_emitted.swap(true, Ordering::AcqRel) {
                let _ = app.emit(
                    EVENT_DOWNLOAD_PROGRESS,
                    DownloadProgress {
                        catalog_id: catalog_id.clone(),
                        status: DownloadStatus::Error,
                        progress_pct: 0.0,
                        message: msg.clone(),
                    },
                );
            }
            msg
        })?;

    let favorites = state.storage.load_favorites().map_err(|e| e.to_string())?;
    let history = state.storage.load_history().map_err(|e| e.to_string())?;
    let summary = library.build_summary(
        &manifest,
        &favorites,
        &history,
        Some(state.media_base_url.as_str()),
    );
    let _ = app.emit(EVENT_ROUTES_CHANGED, ());
    Ok(summary)
}

#[tauri::command]
async fn import_gpx_streetview(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    region: String,
    gpx_content: String,
) -> Result<RouteSummary, String> {
    let library = state.current_library();
    let mut manifest = library
        .import_gpx_streetview(&name, &region, "France", &gpx_content)
        .map_err(|e| e.to_string())?;

    let panoramax = PanoramaxClient::new();
    let populated = tokio::time::timeout(
        Duration::from_secs(4),
        panoramax.populate_route_panoramas(&mut manifest.points, 250.0),
    )
    .await;
    if matches!(populated, Ok(count) if count > 0) {
        let _ = library.save_manifest(&manifest);
    }

    let favorites = state.storage.load_favorites().map_err(|e| e.to_string())?;
    let history = state.storage.load_history().map_err(|e| e.to_string())?;
    let summary = library.build_summary(
        &manifest,
        &favorites,
        &history,
        Some(state.media_base_url.as_str()),
    );
    let _ = app.emit(EVENT_ROUTES_CHANGED, ());
    Ok(summary)
}

fn is_relevant_route_watch_event(event: &Event) -> bool {
    let is_mutation = matches!(
        event.kind,
        notify::EventKind::Create(_) | notify::EventKind::Modify(_) | notify::EventKind::Remove(_)
    );
    veloway_core::is_relevant_route_watch_event(is_mutation, &event.paths)
}

fn create_routes_watcher(
    routes_dir: &Path,
    notify_signal: Arc<Notify>,
) -> Option<RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
        if let Ok(event) = result {
            if is_relevant_route_watch_event(&event) {
                notify_signal.notify_one();
            }
        }
    })
    .ok()?;
    let _ = watcher.watch(routes_dir, RecursiveMode::Recursive);
    Some(watcher)
}

pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let data_dir = default_data_dir();
            let _ = fs::create_dir_all(&data_dir);
            let debug_log_path = data_dir.join("debug-telemetry.log");

            let storage = Storage::new(data_dir);
            let profile = storage.load_profile().unwrap_or_else(|_| UserProfile {
                routes_dir: storage.routes_dir().to_string_lossy().into_owned(),
                ..UserProfile::default()
            });
            let routes_dir = if profile.routes_dir.trim().is_empty() {
                storage.routes_dir()
            } else {
                PathBuf::from(profile.routes_dir.trim())
            };
            let _ = fs::create_dir_all(&routes_dir);
            cleanup_stale_temp_files(&routes_dir);

            let library = RouteLibrary::new(routes_dir.clone());

            let engine = Arc::new(Mutex::new(RideEngine::new(storage.clone(), library)?));
            let sensors = SensorHub::new(profile.use_simulator);
            let preloader = VideoPreloader::new();
            sensors.set_debug_log_file(debug_log_path);
            sensors.configure_remote_debug(
                profile.remote_debug_enabled,
                profile.remote_debug_url.clone(),
                profile.remote_debug_token.clone(),
            );

            let (media_listener, media_port) = media::bind_media_listener()?;
            let media_base_url = format!("http://127.0.0.1:{media_port}/media");
            let shared_routes_dir = Arc::new(RwLock::new(routes_dir.clone()));

            let routes_notify = Arc::new(Notify::new());
            let watcher = create_routes_watcher(&routes_dir, routes_notify.clone());

            let media_routes_dir = shared_routes_dir.clone();
            tauri::async_runtime::spawn(async move {
                media::serve_media(media_listener, media_routes_dir).await;
            });

            let sensors_for_ble = sensors.clone();
            let engine_for_sensors = engine.clone();
            let app_for_sensors = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                sensors_for_ble.spawn_background_loop();
                sensors_for_ble.spawn_remote_debug_loop();
                let mut rx = sensors_for_ble.subscribe_state();
                let _ = app_for_sensors.emit(EVENT_SENSORS, sensors_for_ble.state());
                let mut ticker = tokio::time::interval_at(
                    tokio::time::Instant::now() + Duration::from_secs(1),
                    Duration::from_secs(1),
                );
                ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        res = rx.recv() => {
                            match res {
                                Ok(sensor_state) => {
                                    let _ = app_for_sensors.emit(EVENT_SENSORS, sensor_state);
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                    let _ = app_for_sensors.emit(EVENT_SENSORS, sensors_for_ble.state());
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            }
                        }
                        _ = ticker.tick() => {
                            let is_running = {
                                let guard = engine_for_sensors
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                guard.state() == RideState::Running
                            };
                            if !is_running {
                                let _ = app_for_sensors.emit(EVENT_SENSORS, sensors_for_ble.state());
                            }
                        }
                    }
                }
            });

            let (awake_tx, awake_rx) = std::sync::mpsc::channel::<bool>();
            let _ = std::thread::Builder::new()
                .name("veloway-keepawake".to_string())
                .spawn(move || {
                    let mut guard: Option<keepawake::KeepAwake> = None;
                    while let Ok(keep_awake) = awake_rx.recv() {
                        if keep_awake {
                            if guard.is_none() {
                                guard = keepawake::Builder::default()
                                    .display(true)
                                    .idle(true)
                                    .create()
                                    .ok();
                            }
                        } else {
                            guard = None;
                        }
                    }
                });

            let engine_for_tick = engine.clone();
            let sensors_for_tick = sensors.clone();
            let preloader_for_tick = preloader.clone();
            let app_for_tick = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_millis(100));
                interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
                let mut last_tick = Instant::now();
                let mut last_debug_log_at: Option<Instant> = None;
                let mut last_awake_requested = false;

                loop {
                    interval.tick().await;
                    let now = Instant::now();
                    let dt_sec = now
                        .saturating_duration_since(last_tick)
                        .as_secs_f64()
                        .clamp(0.02, 0.5);
                    last_tick = now;

                    let current_state = {
                        let guard = engine_for_tick.lock().unwrap_or_else(|e| e.into_inner());
                        guard.state()
                    };

                    let should_keep_awake =
                        matches!(current_state, RideState::Running | RideState::Paused);
                    if should_keep_awake != last_awake_requested {
                        last_awake_requested = should_keep_awake;
                        let _ = awake_tx.send(should_keep_awake);
                    }

                    match current_state {
                        RideState::Running | RideState::Paused => {
                            let reading = sensors_for_tick.reading();
                            let (telemetry, trainer_cmd) = {
                                let mut guard =
                                    engine_for_tick.lock().unwrap_or_else(|e| e.into_inner());
                                guard.tick(dt_sec, &reading)
                            };
                            sensors_for_tick.set_ride_active(
                                telemetry.state == RideState::Running && !telemetry.auto_paused,
                            );
                            if matches!(telemetry.state, RideState::Running | RideState::Paused) {
                                preloader_for_tick.mark_ride_active_sync();
                            } else {
                                preloader_for_tick.set_ride_inactive();
                            }
                            if let Some(cmd) = trainer_cmd {
                                match cmd {
                                    TrainerCommand::SimGrade(grade_pct) => {
                                        sensors_for_tick.send_simulation_grade(grade_pct);
                                    }
                                    TrainerCommand::ErgWatts(watts) => {
                                        sensors_for_tick.send_target_power(watts);
                                    }
                                }
                            }
                            if matches!(telemetry.state, RideState::Running | RideState::Paused)
                                && last_debug_log_at.is_none_or(|ts| {
                                    now.saturating_duration_since(ts) >= Duration::from_secs(1)
                                })
                            {
                                last_debug_log_at = Some(now);
                                sensors_for_tick
                                    .record_debug_line(format_ride_debug_line(&telemetry));
                            }
                            let _ = app_for_tick.emit(EVENT_TELEMETRY, telemetry);
                        }
                        RideState::Idle | RideState::Finished => {
                            sensors_for_tick.set_ride_active(false);
                            preloader_for_tick.set_ride_inactive();
                            last_debug_log_at = None;
                        }
                    }
                }
            });

            let app_for_watcher = app.handle().clone();
            let preloader_for_watcher = preloader.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    routes_notify.notified().await;
                    let max_deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
                    loop {
                        let idle_deadline =
                            tokio::time::Instant::now() + Duration::from_millis(400);
                        let sleep_until = idle_deadline.min(max_deadline);
                        tokio::select! {
                            _ = routes_notify.notified() => {
                                if tokio::time::Instant::now() >= max_deadline {
                                    break;
                                }
                            }
                            _ = tokio::time::sleep_until(sleep_until) => {
                                break;
                            }
                        }
                    }
                    preloader_for_watcher.trigger_scan();
                    let _ = app_for_watcher.emit(EVENT_ROUTES_CHANGED, ());
                }
            });

            let routes_dir_for_seed = shared_routes_dir.clone();
            let routes_dir_for_preload = shared_routes_dir.clone();
            let storage_for_preload = storage.clone();
            let app_for_seed = app.handle().clone();
            let app_for_preload_progress = app.handle().clone();
            let app_for_preload_ready = app.handle().clone();
            let preloader_for_seed = preloader.clone();
            tauri::async_runtime::spawn(async move {
                let dir = routes_dir_for_seed
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let seed_library = RouteLibrary::new(dir);
                let seeded = tokio::time::timeout(
                    Duration::from_secs(45),
                    ensure_starter_routes(&seed_library),
                )
                .await;
                match seeded {
                    Ok(Ok(manifests)) if !manifests.is_empty() => {
                        let _ = app_for_seed.emit(EVENT_ROUTES_CHANGED, ());
                    }
                    _ => {
                        if seed_library
                            .list_manifests()
                            .map(|m| m.is_empty())
                            .unwrap_or(true)
                        {
                            let _ = ensure_demo_routes(&seed_library);
                        }
                        let _ = app_for_seed.emit(EVENT_ROUTES_CHANGED, ());
                    }
                }
                let _ = preloader_for_seed.spawn_loop(
                    move || {
                        let dir = routes_dir_for_preload
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        RouteLibrary::new(dir)
                    },
                    move || storage_for_preload.load_favorites().unwrap_or_default(),
                    move |progress| {
                        let _ = app_for_preload_progress.emit(EVENT_DOWNLOAD_PROGRESS, progress);
                    },
                    move |_route_id| {
                        let _ = app_for_preload_ready.emit(EVENT_ROUTES_CHANGED, ());
                    },
                );
                preloader_for_seed.trigger_scan();
            });

            let engine_for_pano = engine.clone();
            let routes_dir_for_pano = shared_routes_dir.clone();
            let app_for_pano = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let panoramax = PanoramaxClient::new();
                let mut interval = tokio::time::interval(Duration::from_millis(2500));
                interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
                let mut attempted_up_to: Option<(String, f64)> = None;

                loop {
                    interval.tick().await;
                    let context = {
                        let guard = engine_for_pano.lock().unwrap_or_else(|e| e.into_inner());
                        guard.active_route_context()
                    };

                    let Some((route_id, VisualMode::StreetView, dist_m, mut points)) = context
                    else {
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
                            let dir = routes_dir_for_pano
                                .read()
                                .unwrap_or_else(|e| e.into_inner())
                                .clone();
                            let library = RouteLibrary::new(dir);
                            persist_panorama_updates(&library, &route_id, &updates);
                            let telemetry = {
                                let mut guard =
                                    engine_for_pano.lock().unwrap_or_else(|e| e.into_inner());
                                guard.apply_panoramas(&route_id, &updates);
                                guard.telemetry()
                            };
                            let _ = app_for_pano.emit(EVENT_TELEMETRY, telemetry);
                        }
                    }
                }
            });

            app.manage(AppState {
                storage,
                routes_dir: shared_routes_dir,
                engine,
                sensors,
                preloader,
                media_base_url,
                catalog_cache: RwLock::new(Vec::new()),
                watcher: Mutex::new(watcher),
                watched_dir: Mutex::new(routes_dir),
                exit_cleanup_done: AtomicBool::new(false),
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                perform_exit_cleanup(window.app_handle());
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_system_capabilities,
            get_debug_log,
            check_for_update,
            install_update,
            cache_route_video,
            cancel_route_video,
            get_profile,
            save_profile,
            get_sensor_state,
            scan_sensors,
            test_trainer_resistance,
            set_simulator_input,
            list_routes,
            get_route,
            toggle_favorite,
            delete_route,
            list_workouts,
            import_zwo_workout,
            start_ride,
            pause_ride,
            resume_ride,
            set_workout_bias,
            skip_workout_block,
            set_slope_intensity,
            finish_ride,
            get_telemetry,
            list_history,
            delete_history_entry,
            export_ride,
            fetch_catalog,
            install_catalog_route,
            import_gpx_streetview,
        ]);

    match builder.build(tauri::generate_context!()) {
        Ok(app) => {
            app.run(|app_handle, event| {
                if matches!(
                    event,
                    tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
                ) {
                    perform_exit_cleanup(app_handle);
                }
            });
        }
        Err(err) => {
            eprintln!("Erreur fatale Veloway : {err}");
        }
    }
}

fn perform_exit_cleanup(app_handle: &AppHandle) {
    let Some(state) = app_handle.try_state::<AppState>() else {
        return;
    };
    if state.exit_cleanup_done.swap(true, Ordering::AcqRel) {
        return;
    }
    {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        let ride_state = engine.state();
        if matches!(ride_state, RideState::Running | RideState::Paused) {
            let telemetry = engine.telemetry();
            if ride_state == RideState::Running {
                let _ = engine.pause_ride();
            }
            if telemetry.elapsed_sec > 5.0
                && telemetry.distance_m > 0.0
                && telemetry.progress_pct < 98.0
            {
                if let Some(ref route_id) = telemetry.route_id {
                    let _ = state.storage.set_checkpoint(route_id, telemetry.distance_m);
                }
            }
        }
    }
    state.preloader.shutdown();
    terminate_active_video_processes();
    state.sensors.set_ride_active(false);
    state.sensors.send_simulation_grade(0.0);
    state.sensors.shutdown_ble();
    if tokio::runtime::Handle::try_current().is_err() {
        let sensors_wait = state.sensors.clone();
        tauri::async_runtime::block_on(async move {
            sensors_wait
                .wait_for_ble_shutdown(Duration::from_millis(1200))
                .await;
        });
    }
}
