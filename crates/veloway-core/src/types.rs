use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StreetViewProvider {
    #[default]
    Panoramax,
    Google,
}

fn default_ftp_watts() -> u16 {
    200
}

fn default_auto_pause() -> bool {
    true
}

fn default_weekly_goal_km() -> f64 {
    80.0
}

fn default_remote_debug_url() -> String {
    "https://veloway.homylab.dev/v1/telemetry".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    pub rider_name: String,
    pub weight_kg: f64,
    pub bike_weight_kg: f64,
    pub max_hr: u16,
    pub resting_hr: u16,
    pub slope_intensity_pct: f64,
    pub google_street_view_api_key: String,
    pub street_view_provider: StreetViewProvider,
    pub use_simulator: bool,
    pub routes_dir: String,
    #[serde(default = "default_ftp_watts")]
    pub ftp_watts: u16,
    #[serde(default = "default_auto_pause")]
    pub auto_pause: bool,
    #[serde(default = "default_weekly_goal_km")]
    pub weekly_goal_km: f64,
    #[serde(default)]
    pub remote_debug_enabled: bool,
    #[serde(default = "default_remote_debug_url")]
    pub remote_debug_url: String,
    #[serde(default)]
    pub remote_debug_token: String,
}

impl Default for UserProfile {
    fn default() -> Self {
        Self {
            rider_name: "Cycliste".to_string(),
            weight_kg: 75.0,
            bike_weight_kg: 9.0,
            max_hr: 175,
            resting_hr: 60,
            slope_intensity_pct: 100.0,
            google_street_view_api_key: String::new(),
            street_view_provider: StreetViewProvider::Panoramax,
            use_simulator: false,
            routes_dir: String::new(),
            ftp_watts: default_ftp_watts(),
            auto_pause: default_auto_pause(),
            weekly_goal_km: default_weekly_goal_km(),
            remote_debug_enabled: false,
            remote_debug_url: default_remote_debug_url(),
            remote_debug_token: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SensorState {
    pub trainer_connected: bool,
    pub trainer_name: Option<String>,
    pub hr_connected: bool,
    pub hr_name: Option<String>,
    pub scanning: bool,
    pub simulator_active: bool,
    pub last_error: Option<String>,
    #[serde(default)]
    pub live_power_w: f64,
    #[serde(default)]
    pub live_cadence_rpm: f64,
    #[serde(default)]
    pub live_hr_bpm: Option<u16>,
    #[serde(default)]
    pub last_trainer_command: Option<String>,
    #[serde(default)]
    pub discovered_devices: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VisualMode {
    Video,
    #[default]
    #[serde(rename = "streetview")]
    StreetView,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Difficulty {
    #[default]
    Plat,
    Vallonne,
    Montagne,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilePreviewPoint {
    pub dist_m: f64,
    pub alt_m: f64,
    pub grade_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteSummary {
    pub id: String,
    pub name: String,
    pub region: String,
    pub country: String,
    pub visual_mode: VisualMode,
    pub distance_m: f64,
    pub elevation_gain_m: f64,
    pub max_grade_pct: f64,
    pub avg_grade_pct: f64,
    pub difficulty: Difficulty,
    pub estimated_minutes: u32,
    pub favorite: bool,
    pub thumbnail_url: Option<String>,
    pub best_time_sec: Option<f64>,
    pub ride_count: u32,
    pub profile_preview: Vec<ProfilePreviewPoint>,
    #[serde(default)]
    pub resume_distance_m: Option<f64>,
    #[serde(default)]
    pub video_cached_local: bool,
    #[serde(default)]
    pub video_optimized_60fps: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemCapabilities {
    pub ffmpeg_available: bool,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub updater_supported: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugLogSnapshot {
    pub log: String,
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub supported: bool,
    pub available: bool,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub notes: Option<String>,
    pub pub_date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub progress_pct: f64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutePoint {
    pub dist_m: f64,
    pub lat: f64,
    pub lon: f64,
    pub alt_m: f64,
    pub grade_pct: f64,
    pub bearing_deg: f64,
    pub video_sec: Option<f64>,
    pub pano_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteDetail {
    #[serde(flatten)]
    pub summary: RouteSummary,
    pub video_url: Option<String>,
    pub points: Vec<RoutePoint>,
    pub last_ride_best: Option<RideRecord>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum GhostConfig {
    #[default]
    None,
    PersonalBest,
    #[serde(rename_all = "camelCase")]
    Pacer {
        target_watts: f64,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RideState {
    #[default]
    Idle,
    Running,
    Paused,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkoutBlock {
    pub label: String,
    pub duration_sec: u32,
    pub target_ftp_pct: u16,
    pub cadence_hint_rpm: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkoutPreset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub total_duration_sec: u32,
    pub blocks: Vec<WorkoutBlock>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveWorkoutState {
    pub workout_id: String,
    pub workout_name: String,
    pub block_index: usize,
    pub total_blocks: usize,
    pub block_label: String,
    pub block_elapsed_sec: f64,
    pub block_remaining_sec: f64,
    pub block_duration_sec: u32,
    pub target_watts: u16,
    pub cadence_hint_rpm: Option<u16>,
    pub next_block_label: Option<String>,
    pub next_target_watts: Option<u16>,
    pub bias_pct: f64,
    pub total_elapsed_sec: f64,
    pub total_duration_sec: u32,
    pub completed: bool,
    pub blocks: Vec<WorkoutBlock>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedRideFile {
    pub filename: String,
    pub mime_type: String,
    pub content: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RideTelemetry {
    pub state: RideState,
    pub route_id: Option<String>,
    pub elapsed_sec: f64,
    pub distance_m: f64,
    pub remaining_m: f64,
    pub progress_pct: f64,
    pub speed_kmh: f64,
    pub power_w: f64,
    pub cadence_rpm: f64,
    pub heart_rate_bpm: Option<u16>,
    pub hr_zone: Option<u8>,
    pub grade_pct: f64,
    pub sent_grade_pct: f64,
    pub altitude_m: f64,
    pub elevation_gain_so_far_m: f64,
    pub lat: f64,
    pub lon: f64,
    pub bearing_deg: f64,
    pub video_target_sec: Option<f64>,
    pub video_playback_rate: f64,
    pub current_pano_url: Option<String>,
    pub next_pano_urls: Vec<String>,
    pub ghost_distance_m: Option<f64>,
    pub ghost_delta_sec: Option<f64>,
    pub avg_speed_kmh: f64,
    pub avg_power_w: f64,
    pub avg_hr_bpm: Option<f64>,
    pub max_hr_bpm: Option<u16>,
    #[serde(default)]
    pub power_3s_w: f64,
    #[serde(default)]
    pub watts_per_kg: f64,
    #[serde(default)]
    pub upcoming_grade_pct: f64,
    #[serde(default)]
    pub eta_sec: Option<f64>,
    #[serde(default)]
    pub kilojoules: f64,
    #[serde(default)]
    pub auto_paused: bool,
    #[serde(default)]
    pub workout: Option<ActiveWorkoutState>,
    #[serde(default)]
    pub vam_mph: Option<f64>,
    #[serde(default)]
    pub remaining_elevation_gain_m: f64,
    #[serde(default)]
    pub paused_sec: f64,
    #[serde(default)]
    pub current_pause_sec: f64,
    #[serde(default)]
    pub pause_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RideSample {
    pub elapsed_sec: f64,
    pub distance_m: f64,
    pub speed_kmh: f64,
    pub power_w: f64,
    pub cadence_rpm: f64,
    pub heart_rate_bpm: Option<u16>,
    pub grade_pct: f64,
    pub altitude_m: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RideRecord {
    pub id: String,
    pub route_id: String,
    pub route_name: String,
    pub started_at_iso: String,
    pub duration_sec: f64,
    pub distance_m: f64,
    pub elevation_gain_m: f64,
    pub avg_speed_kmh: f64,
    pub avg_power_w: f64,
    pub max_power_w: f64,
    pub avg_hr_bpm: Option<f64>,
    pub max_hr_bpm: Option<u16>,
    pub is_personal_best: bool,
    pub previous_best_sec: Option<f64>,
    pub samples: Vec<RideSample>,
    #[serde(default)]
    pub normalized_power_w: f64,
    #[serde(default)]
    pub kilojoules: f64,
    #[serde(default)]
    pub avg_cadence_rpm: f64,
    #[serde(default)]
    pub hr_zone_sec: [f64; 5],
    #[serde(default)]
    pub workout_name: Option<String>,
    #[serde(default)]
    pub paused_sec: f64,
    #[serde(default)]
    pub pause_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub region: String,
    pub country: String,
    pub distance_m: f64,
    pub elevation_gain_m: f64,
    pub difficulty: Difficulty,
    pub codec: String,
    pub size_label: String,
    pub source_name: String,
    pub page_url: String,
    pub download_url: Option<String>,
    pub installed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadStatus {
    Downloading,
    Extracting,
    Ready,
    Error,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub catalog_id: String,
    pub status: DownloadStatus,
    pub progress_pct: f64,
    pub message: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimulatorInput {
    pub power_w: f64,
    pub cadence_rpm: f64,
    pub heart_rate_bpm: Option<u16>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghost_config_serializes_as_contract() {
        let none_json = serde_json::to_string(&GhostConfig::None).expect("serialize none");
        assert_eq!(none_json, r#"{"mode":"none"}"#);

        let pb_json = serde_json::to_string(&GhostConfig::PersonalBest).expect("serialize pb");
        assert_eq!(pb_json, r#"{"mode":"personalBest"}"#);

        let pacer_json = serde_json::to_string(&GhostConfig::Pacer {
            target_watts: 220.0,
        })
        .expect("pacer");
        assert_eq!(pacer_json, r#"{"mode":"pacer","targetWatts":220.0}"#);
    }

    #[test]
    fn visual_mode_and_difficulty_serialize_as_contract() {
        assert_eq!(
            serde_json::to_string(&VisualMode::StreetView).expect("streetview"),
            r#""streetview""#
        );
        assert_eq!(
            serde_json::to_string(&VisualMode::Video).expect("video"),
            r#""video""#
        );
        assert_eq!(
            serde_json::to_string(&Difficulty::Vallonne).expect("vallonne"),
            r#""vallonne""#
        );
        assert_eq!(
            serde_json::to_string(&DownloadStatus::Cancelled).expect("cancelled"),
            r#""cancelled""#
        );
    }

    #[test]
    fn system_capabilities_and_route_cache_flags_serialize_camel_case() {
        let caps = SystemCapabilities {
            ffmpeg_available: true,
            app_version: "1.0.0".to_string(),
            updater_supported: true,
        };
        assert_eq!(
            serde_json::to_string(&caps).expect("caps"),
            r#"{"ffmpegAvailable":true,"appVersion":"1.0.0","updaterSupported":true}"#
        );

        let update = UpdateCheckResult {
            supported: true,
            available: true,
            current_version: "1.0.0".to_string(),
            latest_version: Some("1.1.0".to_string()),
            notes: Some("Notes".to_string()),
            pub_date: Some("2026-12-28T18:00:00Z".to_string()),
        };
        let update_val = serde_json::to_value(&update).expect("update value");
        assert_eq!(update_val.get("supported"), Some(&serde_json::json!(true)));
        assert_eq!(update_val.get("available"), Some(&serde_json::json!(true)));
        assert_eq!(
            update_val.get("currentVersion"),
            Some(&serde_json::json!("1.0.0"))
        );
        assert_eq!(
            update_val.get("latestVersion"),
            Some(&serde_json::json!("1.1.0"))
        );
        assert_eq!(
            update_val.get("pubDate"),
            Some(&serde_json::json!("2026-12-28T18:00:00Z"))
        );

        let progress = UpdateProgress {
            stage: "downloading".to_string(),
            downloaded_bytes: 512,
            total_bytes: Some(1024),
            progress_pct: 50.0,
            message: "Téléchargement…".to_string(),
        };
        let progress_val = serde_json::to_value(&progress).expect("progress value");
        assert_eq!(
            progress_val.get("downloadedBytes"),
            Some(&serde_json::json!(512))
        );
        assert_eq!(
            progress_val.get("totalBytes"),
            Some(&serde_json::json!(1024))
        );
        assert_eq!(
            progress_val.get("progressPct"),
            Some(&serde_json::json!(50.0))
        );

        let summary = RouteSummary {
            id: "r1".to_string(),
            name: "Test".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 1000.0,
            elevation_gain_m: 50.0,
            max_grade_pct: 5.0,
            avg_grade_pct: 3.0,
            difficulty: Difficulty::Plat,
            estimated_minutes: 5,
            favorite: false,
            thumbnail_url: None,
            best_time_sec: None,
            ride_count: 0,
            profile_preview: Vec::new(),
            resume_distance_m: None,
            video_cached_local: true,
            video_optimized_60fps: true,
        };
        let val = serde_json::to_value(&summary).expect("summary value");
        assert_eq!(val.get("videoCachedLocal"), Some(&serde_json::json!(true)));
        assert_eq!(
            val.get("videoOptimized60fps"),
            Some(&serde_json::json!(true))
        );

        let dbg = DebugLogSnapshot {
            log: "line1\nline2".to_string(),
            file_path: Some("/tmp/debug-telemetry.log".to_string()),
        };
        assert_eq!(
            serde_json::to_string(&dbg).expect("debug log snapshot"),
            r#"{"log":"line1\nline2","filePath":"/tmp/debug-telemetry.log"}"#
        );
    }

    #[test]
    fn user_profile_remote_debug_fields_default_on_legacy_json() {
        let legacy = r#"{
            "riderName": "Thibault",
            "weightKg": 74.0,
            "bikeWeightKg": 8.5,
            "maxHr": 182,
            "restingHr": 55,
            "slopeIntensityPct": 100.0,
            "googleStreetViewApiKey": "",
            "streetViewProvider": "panoramax",
            "useSimulator": false,
            "routesDir": ""
        }"#;
        let parsed: UserProfile = serde_json::from_str(legacy).expect("deserialize legacy profile");
        assert!(!parsed.remote_debug_enabled);
        assert_eq!(
            parsed.remote_debug_url,
            "https://veloway.homylab.dev/v1/telemetry"
        );
        assert_eq!(parsed.remote_debug_token, "");

        let val = serde_json::to_value(&parsed).expect("serialize profile");
        assert_eq!(
            val.get("remoteDebugEnabled"),
            Some(&serde_json::json!(false))
        );
        assert_eq!(
            val.get("remoteDebugUrl"),
            Some(&serde_json::json!(
                "https://veloway.homylab.dev/v1/telemetry"
            ))
        );
        assert_eq!(val.get("remoteDebugToken"), Some(&serde_json::json!("")));
    }
}
