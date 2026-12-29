pub mod ble;
pub mod catalog;
pub mod demo;
pub mod elevation;
pub mod engine;
pub mod export;
pub mod french_catalog;
pub mod ftms;
pub mod ghost;
pub mod physics;
pub mod route;
pub mod storage;
pub mod types;
pub mod video_cache;
pub mod workout;
pub mod zip_stream;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum VelowayError {
    #[error("erreur d'entrée/sortie : {0}")]
    Io(#[from] std::io::Error),
    #[error("erreur JSON : {0}")]
    Json(#[from] serde_json::Error),
    #[error("erreur réseau : {0}")]
    Http(#[from] reqwest::Error),
    #[error("erreur XML : {0}")]
    Xml(String),
    #[error("erreur d'archive ZIP : {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("erreur de protocole Bluetooth : {0}")]
    Protocol(String),
    #[error("erreur Bluetooth : {0}")]
    Bluetooth(String),
    #[error("parcours introuvable : {0}")]
    RouteNotFound(String),
    #[error("entrée de catalogue introuvable : {0}")]
    CatalogNotFound(String),
    #[error("données de parcours invalides : {0}")]
    InvalidRoute(String),
    #[error("état de sortie invalide : {0}")]
    InvalidState(String),
}

pub type Result<T> = std::result::Result<T, VelowayError>;

pub use ble::{format_ride_debug_line, SensorHub, SensorReading, TrainerCommand};
pub use catalog::{
    curated_catalog_entries, fetch_catalog, install_catalog_entry,
    install_catalog_entry_with_cancel, install_incyclist_api_route, INCYCLIST_PUBLIC_API,
    MEISTERLAMPE_API, VANGESTEL_CATALOG_URL,
};
pub use demo::{ensure_demo_routes, ensure_starter_routes, generate_route_thumbnail_svg};
pub use elevation::{
    assign_slope_weighted_video_times, bearing_deg, compute_grades_and_gain, haversine_distance_m,
    resample_track, smooth_elevation_savgol, ElevationStats, RawTrackPoint, SlopeRateLimiter,
};
pub use engine::RideEngine;
pub use export::{export_ride_gpx, export_ride_tcx};
pub use french_catalog::{
    find_french_youtube_spec, french_youtube_catalog_entries, french_youtube_starter_specs,
    install_youtube_hd_route, FrenchYouTubeSpec, FRENCH_YOUTUBE_HD_SPECS,
};
pub use ftms::{
    encode_indoor_bike_simulation, encode_request_control, encode_reset, encode_set_target_power,
    encode_start_resume, encode_stop_pause, parse_cycling_power_measurement,
    parse_heart_rate_measurement, parse_indoor_bike_data, IndoorBikeSample, CPS_SERVICE,
    CYCLING_POWER_MEASUREMENT, FTMS_CONTROL_POINT, FTMS_SERVICE, HEART_RATE_MEASUREMENT,
    HRS_SERVICE, INDOOR_BIKE_DATA, TACX_FEC_SERVICE,
};
pub use ghost::{GhostStatus, GhostTracker};
pub use physics::{heart_rate_zone, CyclingPhysics};
pub use route::{
    build_profile_preview, estimate_minutes, fetch_osrm_road_track, google_street_view_url,
    parse_epm_or_rlv_xml, parse_gpx, sample_at_distance, slugify, PanoramaxClient, RouteLibrary,
    RouteManifest, SampledPoint,
};
pub use storage::Storage;
pub use types::{
    ActiveWorkoutState, CatalogEntry, DebugLogSnapshot, Difficulty, DownloadProgress,
    DownloadStatus, ExportedRideFile, GhostConfig, ProfilePreviewPoint, RideRecord, RideSample,
    RideState, RideTelemetry, RouteDetail, RoutePoint, RouteSummary, SensorState, SimulatorInput,
    StreetViewProvider, SystemCapabilities, UpdateCheckResult, UpdateProgress, UserProfile,
    VisualMode, WorkoutBlock, WorkoutPreset,
};
pub use video_cache::{
    begin_route_operation, cache_and_optimize_route_video,
    cache_and_optimize_route_video_with_cancel, cancel_route_video_download,
    cancel_route_video_download_with_token, cleanup_stale_temp_files, is_ffmpeg_available,
    is_ffmpeg_available_in, is_relevant_route_watch_event, is_storage_full_error,
    needs_video_transcode, optimize_local_video_file, parse_ffprobe_output, parse_youtube_video_id,
    probe_video_duration_secs, resolve_ffprobe_bin_for_routes, route_cancel_error,
    route_needs_local_preparation, sort_pending_preload_routes, terminate_active_video_processes,
    tools_dir_for_routes, ForegroundPreloadGuard, RouteCancelGuard, RouteCancelToken,
    VideoPreloader, VideoStreamProbe,
};
pub use workout::{
    all_workouts, builtin_workouts, find_workout, find_workout_with_storage, parse_zwo_workout,
    WorkoutRunner,
};
pub use zip_stream::{
    find_zip_stream_spec, install_remote_zip_stream_route, load_zip_stream_config,
    save_zip_stream_config, zip_stream_catalog_entries, ZipStreamConfig, ZipStreamSpec,
    BUILTIN_ZIP_STREAM_SPECS, ZIP_STREAM_CONFIG_FILE,
};
