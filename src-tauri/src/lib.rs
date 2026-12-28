#![forbid(unsafe_code)]

mod media;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Notify;
use tokio::time::MissedTickBehavior;
use veloway_core::{
    ensure_demo_routes, fetch_catalog as fetch_remote_catalog, install_catalog_entry, CatalogEntry,
    GhostConfig, PanoramaxClient, RideEngine, RideRecord, RideState, RideTelemetry, RouteDetail,
    RouteLibrary, RouteSummary, SensorHub, SensorState, SimulatorInput, Storage, UserProfile,
    VelowayError,
};

const EVENT_TELEMETRY: &str = "veloway:telemetry";
const EVENT_SENSORS: &str = "veloway:sensors";
const EVENT_ROUTES_CHANGED: &str = "veloway:routesChanged";
const EVENT_DOWNLOAD_PROGRESS: &str = "veloway:downloadProgress";

struct AppState {
    storage: Storage,
    routes_dir: Arc<RwLock<PathBuf>>,
    engine: Arc<Mutex<RideEngine>>,
    sensors: SensorHub,
    media_base_url: String,
    catalog_cache: RwLock<Vec<CatalogEntry>>,
    watcher: Mutex<Option<RecommendedWatcher>>,
    watched_dir: Mutex<PathBuf>,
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

    state
        .storage
        .save_profile(&profile)
        .map_err(|e| e.to_string())?;
    state.sensors.set_use_simulator(profile.use_simulator);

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
        let rebuilt = if dir_changed && engine.state() == RideState::Idle {
            RideEngine::new(state.storage.clone(), RouteLibrary::new(new_routes_dir)).ok()
        } else {
            None
        };
        if let Some(new_engine) = rebuilt {
            *engine = new_engine;
        } else {
            engine.reload_profile(profile.clone());
        }
    }

    if dir_changed {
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
    let media_base = state.media_base_url.as_str();

    Ok(manifests
        .iter()
        .map(|manifest| library.build_summary(manifest, &favorites, &history, Some(media_base)))
        .collect())
}

#[tauri::command]
fn get_route(state: State<'_, AppState>, id: String) -> Result<RouteDetail, String> {
    let library = state.current_library();
    let manifest = library.load_manifest(&id).map_err(|e| e.to_string())?;
    let favorites = state.storage.load_favorites().map_err(|e| e.to_string())?;
    let history = state.storage.load_history().map_err(|e| e.to_string())?;

    Ok(library.build_detail(
        &manifest,
        &favorites,
        &history,
        Some(state.media_base_url.as_str()),
    ))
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
fn delete_route(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<(), String> {
    let library = state.current_library();
    library.delete_route(&id).map_err(|e| e.to_string())?;
    let _ = app.emit(EVENT_ROUTES_CHANGED, ());
    Ok(())
}

#[tauri::command]
fn start_ride(
    app: AppHandle,
    state: State<'_, AppState>,
    route_id: String,
    ghost: GhostConfig,
) -> Result<RideTelemetry, String> {
    let telemetry = {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine
            .start_ride(&route_id, ghost)
            .map_err(|e| e.to_string())?
    };
    let _ = app.emit(EVENT_TELEMETRY, telemetry.clone());
    Ok(telemetry)
}

#[tauri::command]
fn pause_ride(app: AppHandle, state: State<'_, AppState>) -> Result<RideTelemetry, String> {
    let telemetry = {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.pause_ride().map_err(|e| e.to_string())?
    };
    let _ = app.emit(EVENT_TELEMETRY, telemetry.clone());
    Ok(telemetry)
}

#[tauri::command]
fn resume_ride(app: AppHandle, state: State<'_, AppState>) -> Result<RideTelemetry, String> {
    let telemetry = {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.resume_ride().map_err(|e| e.to_string())?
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
fn finish_ride(app: AppHandle, state: State<'_, AppState>) -> Result<RideRecord, String> {
    let (record, telemetry) = {
        let mut engine = state.engine.lock().unwrap_or_else(|e| e.into_inner());
        let record = engine.finish_ride().map_err(|e| e.to_string())?;
        let telemetry = engine.telemetry();
        (record, telemetry)
    };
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
            let entries = fetch_remote_catalog(&library, None).await;
            let found = entries.iter().find(|e| e.id == catalog_id).cloned();
            {
                let mut cache = state
                    .catalog_cache
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                *cache = entries;
            }
            found.ok_or_else(|| VelowayError::CatalogNotFound(catalog_id.clone()).to_string())?
        }
    };

    let progress_app = app.clone();
    let manifest = install_catalog_entry(&entry, &library, move |progress| {
        let _ = progress_app.emit(EVENT_DOWNLOAD_PROGRESS, progress);
    })
    .await
    .map_err(|e| e.to_string())?;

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

fn create_routes_watcher(
    routes_dir: &Path,
    notify_signal: Arc<Notify>,
) -> Option<RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
        if matches!(result, Ok(event) if !event.kind.is_access()) {
            notify_signal.notify_one();
        }
    })
    .ok()?;
    let _ = watcher.watch(routes_dir, RecursiveMode::Recursive);
    Some(watcher)
}

pub fn run() {
    let builder = tauri::Builder::default()
        .setup(|app| {
            let data_dir = default_data_dir();
            let _ = fs::create_dir_all(&data_dir);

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

            let library = RouteLibrary::new(routes_dir.clone());
            let _ = ensure_demo_routes(&library);

            let engine = Arc::new(Mutex::new(RideEngine::new(storage.clone(), library)?));
            let sensors = SensorHub::new(profile.use_simulator);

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
            let app_for_sensors = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                sensors_for_ble.spawn_background_loop();
                let mut rx = sensors_for_ble.subscribe_state();
                let _ = app_for_sensors.emit(EVENT_SENSORS, sensors_for_ble.state());
                loop {
                    match rx.recv().await {
                        Ok(sensor_state) => {
                            let _ = app_for_sensors.emit(EVENT_SENSORS, sensor_state);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let _ = app_for_sensors.emit(EVENT_SENSORS, sensors_for_ble.state());
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            let engine_for_tick = engine.clone();
            let sensors_for_tick = sensors.clone();
            let app_for_tick = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_millis(100));
                interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
                let mut last_tick = Instant::now();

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

                    match current_state {
                        RideState::Running => {
                            let reading = sensors_for_tick.reading();
                            let (telemetry, ftms_grade) = {
                                let mut guard =
                                    engine_for_tick.lock().unwrap_or_else(|e| e.into_inner());
                                guard.tick(dt_sec, &reading)
                            };
                            if let Some(grade_pct) = ftms_grade {
                                sensors_for_tick.send_simulation_grade(grade_pct);
                            }
                            let _ = app_for_tick.emit(EVENT_TELEMETRY, telemetry);
                        }
                        RideState::Paused => {
                            let telemetry = {
                                let guard =
                                    engine_for_tick.lock().unwrap_or_else(|e| e.into_inner());
                                guard.telemetry()
                            };
                            let _ = app_for_tick.emit(EVENT_TELEMETRY, telemetry);
                        }
                        RideState::Idle | RideState::Finished => {}
                    }
                }
            });

            let app_for_watcher = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    routes_notify.notified().await;
                    loop {
                        tokio::select! {
                            _ = routes_notify.notified() => {}
                            _ = tokio::time::sleep(Duration::from_millis(400)) => {
                                break;
                            }
                        }
                    }
                    let _ = app_for_watcher.emit(EVENT_ROUTES_CHANGED, ());
                }
            });

            app.manage(AppState {
                storage,
                routes_dir: shared_routes_dir,
                engine,
                sensors,
                media_base_url,
                catalog_cache: RwLock::new(Vec::new()),
                watcher: Mutex::new(watcher),
                watched_dir: Mutex::new(routes_dir),
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_profile,
            save_profile,
            get_sensor_state,
            scan_sensors,
            set_simulator_input,
            list_routes,
            get_route,
            toggle_favorite,
            delete_route,
            start_ride,
            pause_ride,
            resume_ride,
            set_slope_intensity,
            finish_ride,
            get_telemetry,
            list_history,
            fetch_catalog,
            install_catalog_route,
            import_gpx_streetview,
        ]);

    if let Err(err) = builder.run(tauri::generate_context!()) {
        eprintln!("Erreur fatale Veloway : {err}");
    }
}
