use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch, Notify};
use uuid::Uuid;

use crate::ftms::{CPS_SERVICE, FTMS_SERVICE, HRS_SERVICE, TACX_FEC_SERVICE};
use crate::types::{RideTelemetry, SensorState, SimulatorInput};

#[cfg(feature = "ble")]
use btleplug::api::{
    Central, Characteristic, Manager as _, Peripheral as _, ScanFilter, WriteType,
};
#[cfg(feature = "ble")]
use btleplug::platform::{Adapter, Manager, Peripheral, PeripheralId};
#[cfg(feature = "ble")]
use futures::StreamExt;

#[cfg(feature = "ble")]
use crate::ftms::{
    encode_indoor_bike_simulation, encode_request_control, encode_set_target_power,
    encode_start_resume, parse_cycling_power_measurement, parse_heart_rate_measurement,
    parse_indoor_bike_data, CYCLING_POWER_MEASUREMENT, FTMS_CONTROL_POINT, HEART_RATE_MEASUREMENT,
    INDOOR_BIKE_DATA,
};

const TRAINER_STALE_TIMEOUT: Duration = Duration::from_millis(2500);
const HR_STALE_TIMEOUT: Duration = Duration::from_secs(8);
#[cfg(feature = "ble")]
const MAX_DISCOVERED_DEVICES: usize = 12;
const MAX_DEBUG_LOG_LINES: usize = 2000;
const MAX_DEBUG_LOG_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_REMOTE_DEBUG_QUEUE_LINES: usize = 300;
const MAX_REMOTE_DEBUG_BATCH_LINES: usize = 100;
const REMOTE_DEBUG_FLUSH_INTERVAL: Duration = Duration::from_secs(3);
const REMOTE_DEBUG_HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const REMOTE_DEBUG_ERROR_LOG_INTERVAL: Duration = Duration::from_secs(30);
#[cfg(feature = "ble")]
const FTMS_WRITE_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(feature = "ble")]
const BLE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(feature = "ble")]
const BLE_DISCOVER_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(feature = "ble")]
const BLE_SUBSCRIBE_TIMEOUT: Duration = Duration::from_secs(8);
#[cfg(feature = "ble")]
const BLE_SCAN_LOG_INTERVAL: Duration = Duration::from_secs(10);
#[cfg(any(feature = "ble", test))]
const TRAINER_CONNECT_FAIL_REFRESH_THRESHOLD: u8 = 4;
#[cfg(any(feature = "ble", test))]
const FTMS_WRITE_FAIL_REACQUIRE_THRESHOLD: u8 = 3;
#[cfg(any(feature = "ble", test))]
const FTMS_WRITE_FAIL_DISCONNECT_THRESHOLD: u8 = 6;
#[cfg(feature = "ble")]
const TRAINER_CONNECT_ATTEMPTS: usize = 3;
#[cfg(feature = "ble")]
const HR_CONNECT_ATTEMPTS: usize = 2;
#[cfg(feature = "ble")]
const BLE_POST_SCAN_SETTLE: Duration = Duration::from_millis(400);
#[cfg(feature = "ble")]
const BLE_INTER_DEVICE_DELAY: Duration = Duration::from_millis(500);
#[cfg(feature = "ble")]
const BLE_CONNECT_RETRY_DELAY: Duration = Duration::from_millis(500);
#[cfg(any(feature = "ble", test))]
const FTMS_REACQUIRE_BACKOFF: Duration = Duration::from_secs(15);
#[cfg(feature = "ble")]
const HR_SCAN_BACKOFF_MIN_SECS: u64 = 4;
#[cfg(any(feature = "ble", test))]
const HR_SCAN_BACKOFF_MID_SECS: u64 = 15;
#[cfg(any(feature = "ble", test))]
const HR_SCAN_BACKOFF_MAX_SECS: u64 = 30;
#[cfg(feature = "ble")]
const BLE_RX_LOG_INTERVAL: Duration = Duration::from_millis(450);
#[cfg(feature = "ble")]
const BLE_HR_RX_LOG_INTERVAL: Duration = Duration::from_secs(5);
#[cfg(any(feature = "ble", test))]
const TRAINER_SILENT_WATCHDOG: Duration = Duration::from_secs(20);
#[cfg(any(feature = "ble", test))]
const HR_SILENT_WATCHDOG: Duration = Duration::from_secs(30);
pub const MANUFACTURER_ID_GARMIN_TACX: u16 = 0x0087;
pub const MANUFACTURER_ID_POLAR: u16 = 0x006B;

const TRAINER_NAME_KEYWORDS: &[&str] = &[
    "tacx",
    "flux",
    "neo",
    "vortex",
    "bushido",
    "flow",
    "satori",
    "kickr",
    "wahoo",
    "elite",
    "direto",
    "suito",
    "justo",
    "saris",
    "hammer",
    "bkool",
    "jetblack",
    "thinkrider",
    "zwift hub",
    "van rysel",
    "d100",
    "d500",
    "d900",
];

const HR_NAME_KEYWORDS: &[&str] = &[
    "polar",
    "h10",
    "h9",
    "h7",
    "oh1",
    "verity",
    "tickr",
    "hrm",
    "coospo",
    "magene",
    "geonaute",
    "kalenji",
    "decathlon",
    "suunto",
    "whoop",
];

pub fn is_trainer_candidate(name: &str, services: &[Uuid]) -> bool {
    if services
        .iter()
        .any(|u| *u == FTMS_SERVICE || *u == CPS_SERVICE || *u == TACX_FEC_SERVICE)
    {
        return true;
    }
    let lower = name.to_lowercase();
    TRAINER_NAME_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

pub fn is_hr_candidate(name: &str, services: &[Uuid]) -> bool {
    if services.contains(&HRS_SERVICE) {
        return true;
    }
    let lower = name.to_lowercase();
    HR_NAME_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

pub fn is_trainer_manufacturer(manufacturer_ids: &[u16]) -> bool {
    manufacturer_ids.contains(&MANUFACTURER_ID_GARMIN_TACX)
}

pub fn is_hr_manufacturer(manufacturer_ids: &[u16]) -> bool {
    manufacturer_ids.contains(&MANUFACTURER_ID_POLAR)
}

pub fn is_trainer_device(name: &str, services: &[Uuid], manufacturer_ids: &[u16]) -> bool {
    if is_trainer_candidate(name, services) {
        return true;
    }
    !is_hr_candidate(name, services) && is_trainer_manufacturer(manufacturer_ids)
}

pub fn trainer_candidate_priority(name: &str, services: &[Uuid], manufacturer_ids: &[u16]) -> u8 {
    if services.contains(&FTMS_SERVICE) {
        0
    } else if services.contains(&CPS_SERVICE) {
        1
    } else if services.contains(&TACX_FEC_SERVICE) {
        2
    } else {
        let lower = name.to_lowercase();
        if TRAINER_NAME_KEYWORDS.iter().any(|kw| lower.contains(kw)) {
            3
        } else if is_trainer_manufacturer(manufacturer_ids) {
            4
        } else {
            5
        }
    }
}

pub fn is_hr_device(name: &str, services: &[Uuid], manufacturer_ids: &[u16]) -> bool {
    is_hr_candidate(name, services) || is_hr_manufacturer(manufacturer_ids)
}

pub fn format_discovered_device(name: &str, services: &[Uuid]) -> String {
    let mut tags = Vec::new();
    if services.contains(&FTMS_SERVICE) {
        tags.push("FTMS");
    }
    if services.contains(&CPS_SERVICE) {
        tags.push("CPS");
    }
    if services.contains(&TACX_FEC_SERVICE) {
        tags.push("FE-C");
    }
    if services.contains(&HRS_SERVICE) {
        tags.push("HRS");
    }
    let trimmed = name.trim();
    let label = if trimmed.is_empty() {
        "Capteur Bluetooth"
    } else {
        trimmed
    };
    if tags.is_empty() {
        label.to_string()
    } else {
        format!("{label} ({})", tags.join(", "))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrainerCommand {
    SimGrade(f64),
    ErgWatts(u16),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SensorReading {
    pub power_w: f64,
    pub cadence_rpm: f64,
    pub heart_rate_bpm: Option<u16>,
    pub trainer_speed_kmh: f64,
}

pub fn format_ride_debug_line(telemetry: &RideTelemetry) -> String {
    let route = telemetry.route_id.as_deref().unwrap_or("-");
    let hr = telemetry
        .heart_rate_bpm
        .map(|v| format!("{v}bpm"))
        .unwrap_or_else(|| "-".to_string());
    format!(
        "RIDE state={:?} route={} dist={:.0}m grade={:+.1}% sent={:+.1}% pwr={:.0}W cad={:.0}rpm hr={} v={:.1}km/h rate={:.2}x autopause={} pause={:.0}s",
        telemetry.state,
        route,
        telemetry.distance_m,
        telemetry.grade_pct,
        telemetry.sent_grade_pct,
        telemetry.power_w,
        telemetry.cadence_rpm,
        hr,
        telemetry.speed_kmh,
        telemetry.video_playback_rate,
        telemetry.auto_paused,
        telemetry.current_pause_sec,
    )
}

#[cfg(feature = "ble")]
fn format_short_uuid(uuid: Uuid) -> String {
    let s = uuid.to_string();
    if s.ends_with("-0000-1000-8000-00805f9b34fb") && s.starts_with("0000") {
        s[4..8].to_ascii_uppercase()
    } else {
        s
    }
}

#[cfg(any(feature = "ble", test))]
fn format_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(any(feature = "ble", test))]
fn sanitize_indoor_bike_power(
    cadence_rpm: Option<f64>,
    power_w: Option<i16>,
) -> (Option<f64>, bool) {
    if cadence_rpm.is_some_and(|c| c < 5.0) && power_w.is_some_and(|p| p > 500) {
        (Some(0.0), true)
    } else {
        (power_w.map(|p| f64::from(p.max(0))), false)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteDebugConfig {
    pub enabled: bool,
    pub url: String,
    pub token: String,
}

pub fn is_allowed_remote_debug_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url.trim()) else {
        return false;
    };
    match parsed.scheme() {
        "https" => parsed.host_str().is_some(),
        "http" => matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")),
        _ => false,
    }
}

fn rotated_debug_log_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".1");
    PathBuf::from(os)
}

fn rotate_debug_log_file(path: &Path) {
    let backup = rotated_debug_log_path(path);
    let _ = fs::remove_file(&backup);
    if fs::rename(path, &backup).is_err() {
        let _ = fs::write(path, "");
    }
}

#[cfg(any(feature = "ble", test))]
fn should_reacquire_ftms_control(last_reacquire_at: Option<Instant>, now: Instant) -> bool {
    last_reacquire_at.is_none_or(|ts| now.saturating_duration_since(ts) >= FTMS_REACQUIRE_BACKOFF)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FtmsControlResponse {
    pub request_opcode: u8,
    pub result_code: u8,
}

impl FtmsControlResponse {
    pub fn is_success(self) -> bool {
        self.result_code == 0x01
    }

    pub fn is_control_not_permitted(self) -> bool {
        self.result_code == 0x05
    }
}

pub fn parse_ftms_control_response(bytes: &[u8]) -> Option<FtmsControlResponse> {
    if bytes.len() >= 3 && bytes[0] == 0x80 {
        Some(FtmsControlResponse {
            request_opcode: bytes[1],
            result_code: bytes[2],
        })
    } else {
        None
    }
}

#[cfg(any(feature = "ble", test))]
fn next_hr_missing_backoff_secs(current: u64) -> u64 {
    if current < HR_SCAN_BACKOFF_MID_SECS {
        HR_SCAN_BACKOFF_MID_SECS
    } else {
        current.saturating_mul(2).min(HR_SCAN_BACKOFF_MAX_SECS)
    }
}

#[cfg(any(feature = "ble", test))]
fn is_silent_watchdog_triggered(
    connected_at: Instant,
    last_notif_at: Option<Instant>,
    now: Instant,
    timeout: Duration,
) -> bool {
    if now.saturating_duration_since(connected_at) < timeout {
        return false;
    }
    last_notif_at.is_none_or(|ts| now.saturating_duration_since(ts) >= timeout)
}

#[cfg(any(feature = "ble", test))]
fn select_visible_ble_error(
    trainer_connected: bool,
    hr_connected: bool,
    trainer_err: Option<String>,
    hr_err: Option<String>,
) -> Option<String> {
    if !trainer_connected && trainer_err.is_some() {
        return trainer_err;
    }
    if !hr_connected {
        return hr_err;
    }
    None
}

#[cfg(any(feature = "ble", test))]
fn should_refresh_adapters_after_trainer_failure(consecutive_failures: u8) -> bool {
    consecutive_failures >= TRAINER_CONNECT_FAIL_REFRESH_THRESHOLD
}

#[cfg(any(feature = "ble", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FtmsWriteFailureAction {
    None,
    Reacquire,
    ForceDisconnect,
}

#[cfg(any(feature = "ble", test))]
fn classify_ftms_write_failures(consecutive_failures: u8) -> FtmsWriteFailureAction {
    if consecutive_failures >= FTMS_WRITE_FAIL_DISCONNECT_THRESHOLD {
        FtmsWriteFailureAction::ForceDisconnect
    } else if consecutive_failures >= FTMS_WRITE_FAIL_REACQUIRE_THRESHOLD {
        FtmsWriteFailureAction::Reacquire
    } else {
        FtmsWriteFailureAction::None
    }
}

#[cfg(any(feature = "ble", test))]
fn should_force_disconnect_on_write_failures(consecutive_failures: u8, already_used: bool) -> bool {
    !already_used
        && classify_ftms_write_failures(consecutive_failures)
            == FtmsWriteFailureAction::ForceDisconnect
}

#[cfg(any(feature = "ble", test))]
fn should_auto_scan_ble(
    has_trainer: bool,
    has_hr: bool,
    ride_active: bool,
    manual_scan_requested: bool,
    hr_backoff_elapsed: bool,
) -> bool {
    if !has_trainer {
        return true;
    }
    if has_hr {
        return false;
    }
    if manual_scan_requested {
        return true;
    }
    !ride_active && hr_backoff_elapsed
}

#[cfg(any(feature = "ble", test))]
fn should_use_cps_power(
    has_bike_data: bool,
    last_ftms_power_at: Option<Instant>,
    now: Instant,
) -> bool {
    !has_bike_data
        || last_ftms_power_at
            .is_none_or(|ts| now.saturating_duration_since(ts) > TRAINER_STALE_TIMEOUT)
}

#[derive(Debug, Default)]
struct LiveReading {
    reading: SensorReading,
    last_trainer_at: Option<Instant>,
    last_power_at: Option<Instant>,
    last_cadence_at: Option<Instant>,
    last_hr_at: Option<Instant>,
}

struct SensorHubInner {
    state: RwLock<SensorState>,
    live_reading: RwLock<LiveReading>,
    simulator_input: RwLock<SimulatorInput>,
    use_simulator: RwLock<bool>,
    ride_active: AtomicBool,
    shutdown_requested: AtomicBool,
    trainer_cmd_tx: watch::Sender<Option<TrainerCommand>>,
    state_tx: broadcast::Sender<SensorState>,
    scan_notify: Notify,
    reacquire_notify: Notify,
    shutdown_notify: Notify,
    shutdown_done_tx: watch::Sender<bool>,
    debug_log: RwLock<VecDeque<String>>,
    debug_file_path: RwLock<Option<PathBuf>>,
    debug_log_file_lock: Mutex<()>,
    remote_debug: RwLock<RemoteDebugConfig>,
    remote_debug_queue: RwLock<VecDeque<String>>,
}

#[derive(Clone)]
pub struct SensorHub {
    inner: Arc<SensorHubInner>,
}

impl SensorHub {
    pub fn new(use_simulator: bool) -> Self {
        let (trainer_cmd_tx, _trainer_cmd_rx) = watch::channel(None);
        let (state_tx, _state_rx) = broadcast::channel(32);
        let (shutdown_done_tx, _shutdown_done_rx) = watch::channel(false);

        let initial_state = if use_simulator {
            SensorState {
                trainer_connected: true,
                trainer_name: Some("Simulateur Veloway".to_string()),
                hr_connected: true,
                hr_name: Some("Simulateur FC".to_string()),
                scanning: false,
                simulator_active: true,
                last_error: None,
                ..SensorState::default()
            }
        } else {
            SensorState::default()
        };

        let default_sim = SimulatorInput {
            power_w: 0.0,
            cadence_rpm: 0.0,
            heart_rate_bpm: Some(120),
        };

        Self {
            inner: Arc::new(SensorHubInner {
                state: RwLock::new(initial_state),
                live_reading: RwLock::new(LiveReading::default()),
                simulator_input: RwLock::new(default_sim),
                use_simulator: RwLock::new(use_simulator),
                ride_active: AtomicBool::new(false),
                shutdown_requested: AtomicBool::new(false),
                trainer_cmd_tx,
                state_tx,
                scan_notify: Notify::new(),
                reacquire_notify: Notify::new(),
                shutdown_notify: Notify::new(),
                shutdown_done_tx,
                debug_log: RwLock::new(VecDeque::with_capacity(MAX_DEBUG_LOG_LINES)),
                debug_file_path: RwLock::new(None),
                debug_log_file_lock: Mutex::new(()),
                remote_debug: RwLock::new(RemoteDebugConfig::default()),
                remote_debug_queue: RwLock::new(VecDeque::with_capacity(
                    MAX_REMOTE_DEBUG_QUEUE_LINES,
                )),
            }),
        }
    }

    pub fn configure_remote_debug(&self, enabled: bool, url: String, token: String) {
        let trimmed_url = url.trim().to_string();
        let trimmed_token = token.trim().to_string();
        let url_allowed = is_allowed_remote_debug_url(&trimmed_url);
        let just_enabled = {
            let mut cfg = self
                .inner
                .remote_debug
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let changed = enabled && (!cfg.enabled || cfg.url != trimmed_url);
            cfg.enabled = enabled;
            cfg.url = trimmed_url.clone();
            cfg.token = trimmed_token;
            changed
        };
        if !enabled || !url_allowed {
            let mut queue = self
                .inner
                .remote_debug_queue
                .write()
                .unwrap_or_else(|e| e.into_inner());
            queue.clear();
            if enabled && !trimmed_url.is_empty() {
                self.record_local_debug_line(
                    "REMOTE DEBUG BLOCKED insecure non-loopback HTTP URL".to_string(),
                );
            }
        } else if just_enabled {
            self.record_debug_line(format!(
                "REMOTE DEBUG ENABLED version={}",
                env!("CARGO_PKG_VERSION")
            ));
        }
    }

    pub fn spawn_remote_debug_loop(&self) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        tokio::spawn(async move {
            let client = reqwest::Client::builder()
                .timeout(REMOTE_DEBUG_HTTP_TIMEOUT)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new());
            let mut interval = tokio::time::interval(REMOTE_DEBUG_FLUSH_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut last_error_log_at: Option<Instant> = None;
            loop {
                interval.tick().await;
                let cfg = hub
                    .inner
                    .remote_debug
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if !cfg.enabled || !is_allowed_remote_debug_url(&cfg.url) {
                    continue;
                }
                let batch: Vec<String> = {
                    let mut queue = hub
                        .inner
                        .remote_debug_queue
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    let take_count = queue.len().min(MAX_REMOTE_DEBUG_BATCH_LINES);
                    queue.drain(..take_count).collect()
                };
                if batch.is_empty() {
                    continue;
                }
                let payload = serde_json::json!({
                    "appVersion": env!("CARGO_PKG_VERSION"),
                    "source": std::env::consts::OS,
                    "lines": batch,
                });
                let mut req = client.post(&cfg.url).json(&payload);
                if !cfg.token.is_empty() {
                    req = req.bearer_auth(&cfg.token);
                }
                let error_msg = match req.send().await {
                    Ok(resp) if resp.status().is_success() => None,
                    Ok(resp) => Some(format!("REMOTE DEBUG ERROR status={}", resp.status())),
                    Err(err) => Some(format!("REMOTE DEBUG ERROR {err}")),
                };
                if let Some(msg) = error_msg {
                    let now = Instant::now();
                    if last_error_log_at.is_none_or(|ts| {
                        now.saturating_duration_since(ts) >= REMOTE_DEBUG_ERROR_LOG_INTERVAL
                    }) {
                        last_error_log_at = Some(now);
                        hub.record_local_debug_line(msg);
                    }
                }
            }
        })
    }

    pub fn set_ride_active(&self, active: bool) {
        self.inner.ride_active.store(active, Ordering::Release);
    }

    pub fn is_ride_active(&self) -> bool {
        self.inner.ride_active.load(Ordering::Acquire)
    }

    pub fn shutdown_ble(&self) {
        self.send_simulation_grade(0.0);
        self.inner.shutdown_requested.store(true, Ordering::Release);
        self.inner.shutdown_notify.notify_one();
        self.inner.reacquire_notify.notify_one();
        self.inner.scan_notify.notify_one();
    }

    pub fn is_shutdown_requested(&self) -> bool {
        self.inner.shutdown_requested.load(Ordering::Acquire)
    }

    pub async fn wait_for_ble_shutdown(&self, timeout: Duration) {
        let mut rx = self.inner.shutdown_done_tx.subscribe();
        if *rx.borrow() {
            return;
        }
        let _ = tokio::time::timeout(timeout, rx.wait_for(|&done| done)).await;
    }

    pub fn set_debug_log_file(&self, path: PathBuf) {
        let header = format!(
            "{} Veloway v{} debug log",
            chrono::Utc::now().format("%H:%M:%S%.3f"),
            env!("CARGO_PKG_VERSION")
        );
        {
            let _file_lock = self
                .inner
                .debug_log_file_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 0 {
                rotate_debug_log_file(&path);
            }
            let _ = fs::write(&path, format!("{header}\n"));
        }
        {
            let mut file_guard = self
                .inner
                .debug_file_path
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *file_guard = Some(path);
        }
        let mut log_guard = self
            .inner
            .debug_log
            .write()
            .unwrap_or_else(|e| e.into_inner());
        while log_guard.len() >= MAX_DEBUG_LOG_LINES {
            log_guard.pop_front();
        }
        log_guard.push_back(header);
    }

    pub fn record_debug_line(&self, line: String) {
        self.record_debug_line_inner(line, true);
    }

    pub fn record_local_debug_line(&self, line: String) {
        self.record_debug_line_inner(line, false);
    }

    fn record_debug_line_inner(&self, line: String, queue_remote: bool) {
        let entry = format!("{} {line}", chrono::Utc::now().format("%H:%M:%S%.3f"));
        {
            let mut log_guard = self
                .inner
                .debug_log
                .write()
                .unwrap_or_else(|e| e.into_inner());
            while log_guard.len() >= MAX_DEBUG_LOG_LINES {
                log_guard.pop_front();
            }
            log_guard.push_back(entry.clone());
        }
        if queue_remote {
            let should_queue_remote = {
                let cfg = self
                    .inner
                    .remote_debug
                    .read()
                    .unwrap_or_else(|e| e.into_inner());
                cfg.enabled && is_allowed_remote_debug_url(&cfg.url)
            };
            if should_queue_remote {
                let mut queue = self
                    .inner
                    .remote_debug_queue
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                while queue.len() >= MAX_REMOTE_DEBUG_QUEUE_LINES {
                    queue.pop_front();
                }
                queue.push_back(entry.clone());
            }
        }
        let path_opt = self
            .inner
            .debug_file_path
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(path) = path_opt {
            let _file_lock = self
                .inner
                .debug_log_file_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let current_size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if current_size >= MAX_DEBUG_LOG_FILE_BYTES {
                rotate_debug_log_file(&path);
            }
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
                let _ = writeln!(file, "{entry}");
            }
        }
    }

    pub fn debug_log_text(&self) -> String {
        let log_guard = self
            .inner
            .debug_log
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let mut out = String::new();
        for (idx, line) in log_guard.iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            out.push_str(line);
        }
        out
    }

    pub fn debug_log_path(&self) -> Option<String> {
        self.inner
            .debug_file_path
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
    }

    pub fn state(&self) -> SensorState {
        let mut state = self
            .inner
            .state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let reading = self.reading();
        state.live_power_w = reading.power_w;
        state.live_cadence_rpm = reading.cadence_rpm;
        state.live_hr_bpm = reading.heart_rate_bpm;
        state
    }

    pub fn reading(&self) -> SensorReading {
        let use_sim = *self
            .inner
            .use_simulator
            .read()
            .unwrap_or_else(|e| e.into_inner());
        if use_sim {
            let sim = *self
                .inner
                .simulator_input
                .read()
                .unwrap_or_else(|e| e.into_inner());
            SensorReading {
                power_w: sim.power_w.max(0.0),
                cadence_rpm: sim.cadence_rpm.max(0.0),
                heart_rate_bpm: sim.heart_rate_bpm,
                trainer_speed_kmh: 0.0,
            }
        } else {
            let live = self
                .inner
                .live_reading
                .read()
                .unwrap_or_else(|e| e.into_inner());
            let mut reading = live.reading.clone();
            let now = Instant::now();
            if live
                .last_trainer_at
                .is_none_or(|ts| now.saturating_duration_since(ts) > TRAINER_STALE_TIMEOUT)
            {
                reading.power_w = 0.0;
                reading.cadence_rpm = 0.0;
                reading.trainer_speed_kmh = 0.0;
            } else {
                if live
                    .last_power_at
                    .is_none_or(|ts| now.saturating_duration_since(ts) > TRAINER_STALE_TIMEOUT)
                {
                    reading.power_w = 0.0;
                }
                if live
                    .last_cadence_at
                    .is_none_or(|ts| now.saturating_duration_since(ts) > TRAINER_STALE_TIMEOUT)
                {
                    reading.cadence_rpm = 0.0;
                }
            }
            if live
                .last_hr_at
                .is_none_or(|ts| now.saturating_duration_since(ts) > HR_STALE_TIMEOUT)
            {
                reading.heart_rate_bpm = None;
            }
            reading
        }
    }

    pub fn is_simulator_enabled(&self) -> bool {
        *self
            .inner
            .use_simulator
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_use_simulator(&self, enabled: bool) {
        {
            let mut flag = self
                .inner
                .use_simulator
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if *flag == enabled {
                return;
            }
            *flag = enabled;
        }
        let sim = *self
            .inner
            .simulator_input
            .read()
            .unwrap_or_else(|e| e.into_inner());
        self.update_state(|state| {
            if enabled {
                state.simulator_active = true;
                state.trainer_connected = true;
                state.trainer_name = Some("Simulateur Veloway".to_string());
                state.hr_connected = sim.heart_rate_bpm.is_some();
                state.hr_name = sim.heart_rate_bpm.map(|_| "Simulateur FC".to_string());
                state.scanning = false;
                state.last_error = None;
            } else {
                state.simulator_active = false;
                state.trainer_connected = false;
                state.trainer_name = None;
                state.hr_connected = false;
                state.hr_name = None;
            }
        });
        if !enabled {
            self.inner.scan_notify.notify_one();
        }
    }

    pub fn set_simulator_input(&self, input: SimulatorInput) {
        {
            let mut sim = self
                .inner
                .simulator_input
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *sim = input;
        }
        if self.is_simulator_enabled() {
            self.update_state(|state| {
                state.simulator_active = true;
                state.trainer_connected = true;
                state.trainer_name = Some("Simulateur Veloway".to_string());
                state.hr_connected = input.heart_rate_bpm.is_some();
                state.hr_name = input.heart_rate_bpm.map(|_| "Simulateur FC".to_string());
            });
        }
    }

    pub fn send_simulation_grade(&self, grade_pct: f64) {
        let _ = self
            .inner
            .trainer_cmd_tx
            .send(Some(TrainerCommand::SimGrade(grade_pct)));
        let normalized = if grade_pct == 0.0 { 0.0 } else { grade_pct };
        let label = format!("Sim {normalized:+.1} %");
        self.update_state(|state| {
            state.last_trainer_command = Some(label);
        });
    }

    pub fn send_target_power(&self, watts: u16) {
        let _ = self
            .inner
            .trainer_cmd_tx
            .send(Some(TrainerCommand::ErgWatts(watts)));
        let label = format!("ERG {watts} W");
        self.update_state(|state| {
            state.last_trainer_command = Some(label);
        });
    }

    pub fn trigger_resistance_test(&self) -> SensorState {
        self.trigger_resistance_test_with_delay(Duration::from_secs(3))
    }

    fn trigger_resistance_test_with_delay(&self, delay: Duration) -> SensorState {
        self.record_debug_line("SENSOR TEST resistance Sim +6.0 % (3s)".to_string());
        self.send_simulation_grade(6.0);
        let hub = self.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                tokio::time::sleep(delay).await;
                hub.reset_resistance_if_still_test();
            });
        } else {
            let _ = std::thread::Builder::new()
                .name("veloway-resistance-reset".to_string())
                .spawn(move || {
                    std::thread::sleep(delay);
                    hub.reset_resistance_if_still_test();
                });
        }
        self.state()
    }

    fn reset_resistance_if_still_test(&self) {
        let still_test = self
            .inner
            .state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .last_trainer_command
            .as_deref()
            == Some("Sim +6.0 %");
        if still_test {
            self.send_simulation_grade(0.0);
        }
    }

    pub fn subscribe_state(&self) -> broadcast::Receiver<SensorState> {
        self.inner.state_tx.subscribe()
    }

    pub fn trigger_scan(&self) -> SensorState {
        if self.is_simulator_enabled() {
            return self.state();
        }
        self.update_state(|state| {
            state.scanning = true;
            state.last_error = None;
        });
        self.inner.scan_notify.notify_one();
        self.state()
    }

    fn update_state<F>(&self, f: F)
    where
        F: FnOnce(&mut SensorState),
    {
        let mut snapshot = {
            let mut guard = self.inner.state.write().unwrap_or_else(|e| e.into_inner());
            f(&mut guard);
            guard.clone()
        };
        let reading = self.reading();
        snapshot.live_power_w = reading.power_w;
        snapshot.live_cadence_rpm = reading.cadence_rpm;
        snapshot.live_hr_bpm = reading.heart_rate_bpm;
        let _ = self.inner.state_tx.send(snapshot);
    }

    #[cfg(any(feature = "ble", test))]
    fn update_live_reading<F>(&self, f: F)
    where
        F: FnOnce(&mut LiveReading),
    {
        let mut guard = self
            .inner
            .live_reading
            .write()
            .unwrap_or_else(|e| e.into_inner());
        f(&mut guard);
    }

    pub fn spawn_background_loop(&self) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        tokio::spawn(async move {
            #[cfg(feature = "ble")]
            {
                let backend = BtleplugBackend::new(hub);
                backend.run_loop().await;
            }
            #[cfg(not(feature = "ble"))]
            {
                loop {
                    if hub.is_shutdown_requested() {
                        let _ = hub.inner.shutdown_done_tx.send_replace(true);
                        break;
                    }
                    tokio::select! {
                        _ = hub.inner.shutdown_notify.notified() => {
                            let _ = hub.inner.shutdown_done_tx.send_replace(true);
                            break;
                        }
                        _ = hub.inner.scan_notify.notified() => {
                            if !hub.is_simulator_enabled() {
                                hub.update_state(|state| {
                                    state.scanning = false;
                                    state.last_error = Some(
                                        "Support Bluetooth désactivé à la compilation".to_string(),
                                    );
                                });
                            }
                        }
                    }
                }
            }
        })
    }
}

#[cfg(feature = "ble")]
struct ConnectedTrainer {
    peripheral: Peripheral,
    control_point: Option<Characteristic>,
    connected_at: Instant,
    stream_alive: Arc<AtomicBool>,
    reacquire_control: Arc<AtomicBool>,
    last_reacquire_at: Option<Instant>,
    consecutive_write_failures: u8,
    notif_task: Option<tokio::task::JoinHandle<()>>,
}

#[cfg(feature = "ble")]
impl Drop for ConnectedTrainer {
    fn drop(&mut self) {
        if let Some(handle) = self.notif_task.take() {
            handle.abort();
        }
    }
}

#[cfg(feature = "ble")]
struct ConnectedHr {
    peripheral: Peripheral,
    connected_at: Instant,
    stream_alive: Arc<AtomicBool>,
    notif_task: Option<tokio::task::JoinHandle<()>>,
}

#[cfg(feature = "ble")]
impl Drop for ConnectedHr {
    fn drop(&mut self) {
        if let Some(handle) = self.notif_task.take() {
            handle.abort();
        }
    }
}

#[cfg(feature = "ble")]
pub struct BtleplugBackend {
    hub: SensorHub,
}

#[cfg(feature = "ble")]
impl BtleplugBackend {
    pub fn new(hub: SensorHub) -> Self {
        Self { hub }
    }

    async fn write_ftms(
        &self,
        peripheral: &Peripheral,
        ctrl: &Characteristic,
        payload: &[u8],
        write_type: WriteType,
        label: &str,
    ) -> bool {
        match tokio::time::timeout(
            FTMS_WRITE_TIMEOUT,
            peripheral.write(ctrl, payload, write_type),
        )
        .await
        {
            Ok(Ok(())) => true,
            Ok(Err(err)) => {
                self.hub
                    .record_debug_line(format!("FTMS TX error {label}: {err}"));
                false
            }
            Err(_) => {
                self.hub
                    .record_debug_line(format!("FTMS TX timeout {label}"));
                false
            }
        }
    }

    async fn reacquire_ftms_control(&self, conn: &mut ConnectedTrainer) -> bool {
        let now = Instant::now();
        if !should_reacquire_ftms_control(conn.last_reacquire_at, now) {
            return false;
        }
        conn.last_reacquire_at = Some(now);
        let Some(ctrl) = conn.control_point.clone() else {
            return false;
        };
        let req = encode_request_control();
        let req_ok = if self
            .write_ftms(
                &conn.peripheral,
                &ctrl,
                &req,
                WriteType::WithResponse,
                "RequestControl",
            )
            .await
        {
            true
        } else {
            self.write_ftms(
                &conn.peripheral,
                &ctrl,
                &req,
                WriteType::WithoutResponse,
                "RequestControl(no-resp)",
            )
            .await
        };
        if !req_ok {
            conn.consecutive_write_failures = conn.consecutive_write_failures.saturating_add(1);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let start = encode_start_resume();
        let start_ok = self
            .write_ftms(
                &conn.peripheral,
                &ctrl,
                &start,
                WriteType::WithResponse,
                "StartResume",
            )
            .await;
        if start_ok {
            conn.consecutive_write_failures = 0;
        } else {
            conn.consecutive_write_failures = conn.consecutive_write_failures.saturating_add(1);
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
        self.hub
            .record_debug_line("FTMS TX re-acquired control".to_string());
        true
    }

    async fn send_trainer_command(
        &self,
        conn: &mut ConnectedTrainer,
        cmd: TrainerCommand,
        forced_write_failure_reconnect_used: &mut bool,
    ) {
        if conn.control_point.is_none() {
            return;
        }
        if conn.reacquire_control.swap(false, Ordering::AcqRel) {
            let _ = self.reacquire_ftms_control(conn).await;
        }
        let Some(ctrl) = conn.control_point.clone() else {
            return;
        };
        let (payload, log_label) = match cmd {
            TrainerCommand::SimGrade(grade_pct) => {
                let norm = if grade_pct == 0.0 { 0.0 } else { grade_pct };
                let pkt = encode_indoor_bike_simulation(0.0, grade_pct, 0.004, 0.51);
                let label = format!("SimGrade {norm:+.1}%");
                (pkt, label)
            }
            TrainerCommand::ErgWatts(watts) => {
                let pkt = encode_set_target_power(watts.min(2000) as i16);
                let label = format!("ErgWatts {watts}W");
                (pkt, label)
            }
        };
        self.hub
            .record_debug_line(format!("FTMS TX {log_label} hex={}", format_hex(&payload)));
        let ok = self
            .write_ftms(
                &conn.peripheral,
                &ctrl,
                &payload,
                WriteType::WithResponse,
                &log_label,
            )
            .await;
        if ok {
            conn.consecutive_write_failures = 0;
            *forced_write_failure_reconnect_used = false;
        } else {
            conn.consecutive_write_failures = conn.consecutive_write_failures.saturating_add(1);
            match classify_ftms_write_failures(conn.consecutive_write_failures) {
                FtmsWriteFailureAction::None => {}
                FtmsWriteFailureAction::Reacquire => {
                    conn.reacquire_control.store(true, Ordering::Release);
                    self.hub.inner.reacquire_notify.notify_one();
                }
                FtmsWriteFailureAction::ForceDisconnect => {
                    if !*forced_write_failure_reconnect_used {
                        self.hub.record_debug_line(format!(
                            "FTMS TX wedged after {} consecutive failures — forcing reconnect",
                            conn.consecutive_write_failures
                        ));
                        self.hub.inner.reacquire_notify.notify_one();
                    }
                }
            }
        }
    }

    pub async fn run_loop(&self) {
        let mut cached_adapters: Vec<Adapter> = Vec::new();
        let mut trainer: Option<ConnectedTrainer> = None;
        let mut hr_strap: Option<ConnectedHr> = None;
        let mut trainer_cmd_rx = self.hub.inner.trainer_cmd_tx.subscribe();
        let mut hr_missing_backoff_secs: u64 = HR_SCAN_BACKOFF_MIN_SECS;
        let mut last_scan_at: Option<Instant> = None;
        let mut last_scan_log_at: Option<Instant> = None;
        let mut trainer_connect_failures: u8 = 0;
        let mut manual_scan_requested = false;
        let mut forced_write_failure_reconnect_used = false;
        let mut was_ride_active = false;

        loop {
            if self.hub.is_shutdown_requested() {
                if let Some(mut conn) = trainer.take() {
                    self.send_trainer_command(
                        &mut conn,
                        TrainerCommand::SimGrade(0.0),
                        &mut forced_write_failure_reconnect_used,
                    )
                    .await;
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), conn.peripheral.disconnect())
                            .await;
                }
                if let Some(conn) = hr_strap.take() {
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), conn.peripheral.disconnect())
                            .await;
                }
                let _ = self.hub.inner.shutdown_done_tx.send_replace(true);
                return;
            }

            if self.hub.is_simulator_enabled() {
                if let Some(conn) = trainer.take() {
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), conn.peripheral.disconnect())
                            .await;
                    self.hub.update_live_reading(|live| {
                        live.reading.power_w = 0.0;
                        live.reading.cadence_rpm = 0.0;
                        live.reading.trainer_speed_kmh = 0.0;
                        live.last_trainer_at = None;
                        live.last_power_at = None;
                        live.last_cadence_at = None;
                    });
                }
                if let Some(conn) = hr_strap.take() {
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), conn.peripheral.disconnect())
                            .await;
                    self.hub.update_live_reading(|live| {
                        live.reading.heart_rate_bpm = None;
                        live.last_hr_at = None;
                    });
                }
                hr_missing_backoff_secs = HR_SCAN_BACKOFF_MIN_SECS;
                last_scan_at = None;
                last_scan_log_at = None;
                trainer_connect_failures = 0;
                manual_scan_requested = false;
                forced_write_failure_reconnect_used = false;
                was_ride_active = false;
                tokio::select! {
                    _ = self.hub.inner.shutdown_notify.notified() => {}
                    _ = self.hub.inner.scan_notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
                continue;
            }

            let ride_active_now = self.hub.is_ride_active();
            if ride_active_now && !was_ride_active {
                forced_write_failure_reconnect_used = false;
            }
            was_ride_active = ride_active_now;

            if let Some(ref conn) = trainer {
                let connected = conn.peripheral.is_connected().await.unwrap_or(false);
                let stream_ok = conn.stream_alive.load(Ordering::Acquire);
                let last_notif = self
                    .hub
                    .inner
                    .live_reading
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .last_trainer_at;
                let now = Instant::now();
                let watchdog_tripped = is_silent_watchdog_triggered(
                    conn.connected_at,
                    last_notif,
                    now,
                    TRAINER_SILENT_WATCHDOG,
                );
                let tx_wedged = should_force_disconnect_on_write_failures(
                    conn.consecutive_write_failures,
                    forced_write_failure_reconnect_used,
                );
                if !connected || !stream_ok || watchdog_tripped || tx_wedged {
                    let silent_s = now
                        .saturating_duration_since(last_notif.unwrap_or(conn.connected_at))
                        .as_secs_f64();
                    if tx_wedged {
                        forced_write_failure_reconnect_used = true;
                        self.hub.record_debug_line(format!(
                            "BLE TX WEDGED trainer failures={} connected={connected} stream_ok={stream_ok}",
                            conn.consecutive_write_failures
                        ));
                    } else if watchdog_tripped {
                        self.hub.record_debug_line(format!(
                            "BLE WATCHDOG trainer connected={connected} stream_ok={stream_ok} silent={silent_s:.1}s"
                        ));
                    } else {
                        self.hub.record_debug_line(format!(
                            "BLE DISCONNECT trainer connected={connected} stream_ok={stream_ok} silent={silent_s:.1}s"
                        ));
                    }
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), conn.peripheral.disconnect())
                            .await;
                    trainer = None;
                    self.hub.update_live_reading(|live| {
                        live.reading.power_w = 0.0;
                        live.reading.cadence_rpm = 0.0;
                        live.reading.trainer_speed_kmh = 0.0;
                        live.last_trainer_at = None;
                        live.last_power_at = None;
                        live.last_cadence_at = None;
                    });
                    self.hub.update_state(|s| {
                        s.trainer_connected = false;
                        s.trainer_name = None;
                    });
                }
            }

            if let Some(ref conn) = hr_strap {
                let connected = conn.peripheral.is_connected().await.unwrap_or(false);
                let stream_ok = conn.stream_alive.load(Ordering::Acquire);
                let last_notif = self
                    .hub
                    .inner
                    .live_reading
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .last_hr_at;
                let now = Instant::now();
                let watchdog_tripped = is_silent_watchdog_triggered(
                    conn.connected_at,
                    last_notif,
                    now,
                    HR_SILENT_WATCHDOG,
                );
                if !connected || !stream_ok || watchdog_tripped {
                    let silent_s = now
                        .saturating_duration_since(last_notif.unwrap_or(conn.connected_at))
                        .as_secs_f64();
                    if watchdog_tripped {
                        self.hub.record_debug_line(format!(
                            "BLE WATCHDOG hr connected={connected} stream_ok={stream_ok} silent={silent_s:.1}s"
                        ));
                    } else {
                        self.hub.record_debug_line(format!(
                            "BLE DISCONNECT hr connected={connected} stream_ok={stream_ok} silent={silent_s:.1}s"
                        ));
                    }
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), conn.peripheral.disconnect())
                            .await;
                    hr_strap = None;
                    self.hub.update_live_reading(|live| {
                        live.reading.heart_rate_bpm = None;
                        live.last_hr_at = None;
                    });
                    self.hub.update_state(|s| {
                        s.hr_connected = false;
                        s.hr_name = None;
                    });
                }
            }

            if let Some(ref mut conn) = trainer {
                if conn.reacquire_control.swap(false, Ordering::AcqRel)
                    && self.reacquire_ftms_control(conn).await
                {
                    let maybe_cmd = *trainer_cmd_rx.borrow();
                    if let Some(cmd) = maybe_cmd {
                        self.send_trainer_command(
                            conn,
                            cmd,
                            &mut forced_write_failure_reconnect_used,
                        )
                        .await;
                    }
                }
            }

            if trainer.is_none() || hr_strap.is_some() {
                hr_missing_backoff_secs = HR_SCAN_BACKOFF_MIN_SECS;
            }

            let hr_backoff_elapsed = last_scan_at.is_none_or(|ts| {
                Instant::now().saturating_duration_since(ts)
                    >= Duration::from_secs(hr_missing_backoff_secs)
            });
            let should_scan = should_auto_scan_ble(
                trainer.is_some(),
                hr_strap.is_some(),
                self.hub.is_ride_active(),
                manual_scan_requested,
                hr_backoff_elapsed,
            );

            if should_scan {
                let had_trainer_before_scan = trainer.is_some();
                manual_scan_requested = false;
                if cached_adapters.is_empty() {
                    match Self::get_adapters().await {
                        Ok(adapters) => {
                            cached_adapters = adapters;
                        }
                        Err(err) => {
                            self.hub
                                .record_debug_line(format!("BLE ADAPTER ERROR: {err}"));
                            if trainer.is_none() {
                                self.hub.update_state(|s| {
                                    s.scanning = false;
                                    s.last_error = Some(err);
                                });
                            } else {
                                self.hub.update_state(|s| {
                                    s.scanning = false;
                                });
                            }
                        }
                    }
                }
                if !cached_adapters.is_empty() {
                    if let Err(err) = self
                        .scan_once(
                            &cached_adapters,
                            &mut trainer,
                            &mut hr_strap,
                            &mut trainer_connect_failures,
                            &mut last_scan_log_at,
                        )
                        .await
                    {
                        self.hub.record_debug_line(format!("BLE SCAN ERROR: {err}"));
                        if trainer.is_none() {
                            cached_adapters.clear();
                            self.hub.update_state(|s| {
                                s.scanning = false;
                                s.last_error = Some(err);
                            });
                        } else {
                            self.hub.update_state(|s| {
                                s.scanning = false;
                            });
                        }
                    }
                }
                if self.hub.is_shutdown_requested() {
                    continue;
                }
                if !had_trainer_before_scan {
                    if let Some(ref mut conn) = trainer {
                        let maybe_cmd = *trainer_cmd_rx.borrow_and_update();
                        if let Some(cmd) = maybe_cmd {
                            self.send_trainer_command(
                                conn,
                                cmd,
                                &mut forced_write_failure_reconnect_used,
                            )
                            .await;
                        }
                    }
                }
                if trainer.is_some() {
                    trainer_connect_failures = 0;
                } else if should_refresh_adapters_after_trainer_failure(trainer_connect_failures) {
                    self.hub.record_debug_line(
                        "BLE ADAPTER REFRESH after consecutive trainer connect failures"
                            .to_string(),
                    );
                    cached_adapters.clear();
                    trainer_connect_failures = 0;
                }
                last_scan_at = Some(Instant::now());
                if trainer.is_some() && hr_strap.is_none() {
                    if had_trainer_before_scan {
                        hr_missing_backoff_secs =
                            next_hr_missing_backoff_secs(hr_missing_backoff_secs);
                    }
                } else {
                    hr_missing_backoff_secs = HR_SCAN_BACKOFF_MIN_SECS;
                }
            } else if manual_scan_requested {
                manual_scan_requested = false;
                self.hub.update_state(|s| {
                    s.scanning = false;
                });
            }

            tokio::select! {
                _ = self.hub.inner.shutdown_notify.notified() => {}
                _ = self.hub.inner.reacquire_notify.notified() => {}
                changed = trainer_cmd_rx.changed() => {
                    if changed.is_ok() {
                        let maybe_cmd = *trainer_cmd_rx.borrow();
                        if let Some(cmd) = maybe_cmd {
                            if let Some(ref mut conn) = trainer {
                                self.send_trainer_command(
                                    conn,
                                    cmd,
                                    &mut forced_write_failure_reconnect_used,
                                )
                                .await;
                            }
                        }
                    }
                }
                _ = self.hub.inner.scan_notify.notified() => {
                    hr_missing_backoff_secs = HR_SCAN_BACKOFF_MIN_SECS;
                    manual_scan_requested = true;
                }
                _ = tokio::time::sleep(Duration::from_secs(4)) => {}
            }
        }
    }

    async fn get_adapters() -> std::result::Result<Vec<Adapter>, String> {
        let manager = Manager::new()
            .await
            .map_err(|e| format!("Impossible d'initialiser Bluetooth : {e}"))?;
        let adapters = manager
            .adapters()
            .await
            .map_err(|e| format!("Impossible de lister les adaptateurs Bluetooth : {e}"))?;
        if adapters.is_empty() {
            return Err("Aucun adaptateur Bluetooth détecté".to_string());
        }
        Ok(adapters)
    }

    async fn scan_once(
        &self,
        adapters: &[Adapter],
        trainer: &mut Option<ConnectedTrainer>,
        hr_strap: &mut Option<ConnectedHr>,
        trainer_connect_failures: &mut u8,
        last_scan_log_at: &mut Option<Instant>,
    ) -> std::result::Result<(), String> {
        self.hub.update_state(|s| {
            s.scanning = true;
            if trainer.is_none() {
                s.last_error = None;
            }
        });

        let mut active_adapters: Vec<&Adapter> = Vec::new();
        let mut last_adapter_err: Option<String> = None;
        for adapter in adapters {
            match adapter.start_scan(ScanFilter::default()).await {
                Ok(()) => active_adapters.push(adapter),
                Err(e) => {
                    last_adapter_err = Some(format!("Échec du scan Bluetooth : {e}"));
                }
            }
        }
        if active_adapters.is_empty() {
            return Err(last_adapter_err.unwrap_or_else(|| {
                "Aucun adaptateur Bluetooth disponible pour le scan".to_string()
            }));
        }

        tokio::select! {
            _ = self.hub.inner.shutdown_notify.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(4)) => {}
        }
        for adapter in &active_adapters {
            let _ = adapter.stop_scan().await;
        }
        if self.hub.is_shutdown_requested() {
            return Ok(());
        }
        tokio::time::sleep(BLE_POST_SCAN_SETTLE).await;
        if self.hub.is_shutdown_requested() {
            return Ok(());
        }

        let mut peripherals = Vec::new();
        let mut read_any_adapter = false;
        let mut last_read_err: Option<String> = None;
        for adapter in &active_adapters {
            match adapter.peripherals().await {
                Ok(mut list) => {
                    read_any_adapter = true;
                    peripherals.append(&mut list);
                }
                Err(e) => {
                    last_read_err = Some(format!("Échec lecture périphériques Bluetooth : {e}"));
                }
            }
        }
        if !read_any_adapter {
            return Err(last_read_err
                .unwrap_or_else(|| "Échec lecture périphériques Bluetooth".to_string()));
        }

        let total_peripherals = peripherals.len();
        let mut priority_discovered: Vec<String> = Vec::new();
        let mut other_discovered: Vec<String> = Vec::new();
        let mut trainer_candidates: Vec<(u8, Peripheral, String)> = Vec::new();
        let mut hr_candidates: Vec<(Peripheral, String)> = Vec::new();
        let mut trainer_id: Option<PeripheralId> = trainer.as_ref().map(|c| c.peripheral.id());
        let hr_id: Option<PeripheralId> = hr_strap.as_ref().map(|c| c.peripheral.id());
        let mut last_trainer_connect_err: Option<String> = None;
        let mut last_hr_connect_err: Option<String> = None;

        for peripheral in peripherals {
            let props = match peripheral.properties().await {
                Ok(Some(p)) => p,
                _ => continue,
            };

            let raw_name = props.local_name.clone().unwrap_or_default();
            let has_name = !raw_name.trim().is_empty();
            let name = if has_name {
                raw_name.trim().to_string()
            } else {
                "Capteur Bluetooth".to_string()
            };

            let manufacturer_ids: Vec<u16> = props.manufacturer_data.keys().copied().collect();
            let trainer_match = is_trainer_device(&name, &props.services, &manufacturer_ids);
            let hr_match = is_hr_device(&name, &props.services, &manufacturer_ids);

            if has_name || !props.services.is_empty() || trainer_match || hr_match {
                let formatted = format_discovered_device(&name, &props.services);
                if trainer_match || hr_match {
                    if !priority_discovered.contains(&formatted) {
                        priority_discovered.push(formatted);
                    }
                } else if !other_discovered.contains(&formatted) {
                    other_discovered.push(formatted);
                }
            }

            let is_connected_hr = hr_id.as_ref().is_some_and(|id| *id == peripheral.id());
            if trainer_match && !is_connected_hr {
                let priority =
                    trainer_candidate_priority(&name, &props.services, &manufacturer_ids);
                trainer_candidates.push((priority, peripheral.clone(), name.clone()));
            }
            if hr_match {
                hr_candidates.push((peripheral, name));
            }
        }

        trainer_candidates.sort_by_key(|(priority, _, _)| *priority);

        let mut attempted_trainer_connect = false;
        if trainer.is_none() {
            for (_, peripheral, name) in trainer_candidates {
                if self.hub.is_shutdown_requested() {
                    return Ok(());
                }
                attempted_trainer_connect = true;
                match self.connect_trainer(&peripheral, &name).await {
                    Ok(connected_trainer) => {
                        trainer_id = Some(peripheral.id());
                        *trainer = Some(connected_trainer);
                        *trainer_connect_failures = 0;
                        break;
                    }
                    Err(err) => {
                        *trainer_connect_failures = trainer_connect_failures.saturating_add(1);
                        self.hub.record_debug_line(format!(
                            "BLE CONNECT ERROR trainer={name:?}: {err}"
                        ));
                        last_trainer_connect_err = Some(err);
                    }
                }
            }
        }

        if hr_strap.is_none() && !hr_candidates.is_empty() {
            if self.hub.is_shutdown_requested() {
                return Ok(());
            }
            if attempted_trainer_connect {
                tokio::time::sleep(BLE_INTER_DEVICE_DELAY).await;
            }
            for (peripheral, name) in hr_candidates {
                if self.hub.is_shutdown_requested() {
                    return Ok(());
                }
                let is_connected_trainer =
                    trainer_id.as_ref().is_some_and(|id| *id == peripheral.id());
                if is_connected_trainer {
                    continue;
                }
                match self.connect_hr(&peripheral, &name).await {
                    Ok(connected_hr) => {
                        *hr_strap = Some(connected_hr);
                        break;
                    }
                    Err(err) => {
                        self.hub
                            .record_debug_line(format!("BLE CONNECT ERROR hr={name:?}: {err}"));
                        last_hr_connect_err = Some(err);
                    }
                }
            }
        }

        let now = Instant::now();
        if trainer.is_none()
            && last_scan_log_at
                .is_none_or(|ts| now.saturating_duration_since(ts) >= BLE_SCAN_LOG_INTERVAL)
        {
            *last_scan_log_at = Some(now);
            let matched = if priority_discovered.is_empty() {
                "-".to_string()
            } else {
                priority_discovered.join(" | ")
            };
            self.hub.record_debug_line(format!(
                "BLE SCAN adapters={} total={} matched=[{}]",
                active_adapters.len(),
                total_peripherals,
                matched
            ));
        }

        let mut discovered = priority_discovered;
        for item in other_discovered {
            if discovered.len() >= MAX_DISCOVERED_DEVICES {
                break;
            }
            if !discovered.contains(&item) {
                discovered.push(item);
            }
        }
        discovered.truncate(MAX_DISCOVERED_DEVICES);

        let visible_err = select_visible_ble_error(
            trainer.is_some(),
            hr_strap.is_some(),
            last_trainer_connect_err,
            last_hr_connect_err,
        );
        self.hub.update_state(|s| {
            s.scanning = false;
            s.discovered_devices = discovered;
            if let Some(err) = visible_err {
                s.last_error = Some(err);
            }
        });
        Ok(())
    }

    async fn connect_trainer(
        &self,
        peripheral: &Peripheral,
        name: &str,
    ) -> std::result::Result<ConnectedTrainer, String> {
        let already_connected =
            tokio::time::timeout(Duration::from_secs(3), peripheral.is_connected())
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(false);
        let rssi_label = peripheral
            .properties()
            .await
            .ok()
            .flatten()
            .and_then(|p| p.rssi)
            .map(|r| format!("{r}dBm"))
            .unwrap_or_else(|| "-".to_string());
        self.hub.record_debug_line(format!(
            "BLE CONNECTING trainer={name:?} id={} rssi={rssi_label} already_connected={already_connected}",
            peripheral.id()
        ));
        let mut last_err: Option<String> = None;
        let mut connected_ok = false;
        for attempt in 1..=TRAINER_CONNECT_ATTEMPTS {
            match tokio::time::timeout(BLE_CONNECT_TIMEOUT, peripheral.connect()).await {
                Ok(Ok(())) => {
                    connected_ok = true;
                    break;
                }
                Ok(Err(e)) => {
                    let msg = format!("Connexion trainer échouée : {e}");
                    if attempt < TRAINER_CONNECT_ATTEMPTS {
                        self.hub.record_debug_line(format!(
                            "BLE CONNECT RETRY {attempt}/{TRAINER_CONNECT_ATTEMPTS} trainer={name:?}: {e}"
                        ));
                        tokio::time::sleep(BLE_CONNECT_RETRY_DELAY).await;
                    }
                    last_err = Some(msg);
                }
                Err(_) => {
                    let msg = "Connexion trainer expirée (timeout 10 s)".to_string();
                    if attempt < TRAINER_CONNECT_ATTEMPTS {
                        self.hub.record_debug_line(format!(
                            "BLE CONNECT RETRY {attempt}/{TRAINER_CONNECT_ATTEMPTS} trainer={name:?}: timeout"
                        ));
                        tokio::time::sleep(BLE_CONNECT_RETRY_DELAY).await;
                    }
                    last_err = Some(msg);
                }
            }
        }
        if !connected_ok {
            let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
            return Err(last_err.unwrap_or_else(|| "Connexion trainer échouée".to_string()));
        }

        match tokio::time::timeout(BLE_DISCOVER_TIMEOUT, peripheral.discover_services()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
                return Err(format!("Découverte services trainer échouée : {e}"));
            }
            Err(_) => {
                let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
                return Err("Découverte services trainer expirée (timeout 10 s)".to_string());
            }
        }

        let mut chars = peripheral.characteristics();
        let mut bike_data = chars.iter().find(|c| c.uuid == INDOOR_BIKE_DATA).cloned();
        let mut control_point = chars.iter().find(|c| c.uuid == FTMS_CONTROL_POINT).cloned();
        let mut cps_char = chars
            .iter()
            .find(|c| c.uuid == CYCLING_POWER_MEASUREMENT)
            .cloned();

        if bike_data.is_none() && cps_char.is_none() {
            self.hub.record_debug_line(format!(
                "BLE SERVICES RETRY trainer={name:?} first_count={}",
                chars.len()
            ));
            tokio::time::sleep(Duration::from_millis(350)).await;
            if let Ok(Ok(())) =
                tokio::time::timeout(BLE_DISCOVER_TIMEOUT, peripheral.discover_services()).await
            {
                chars = peripheral.characteristics();
                bike_data = chars.iter().find(|c| c.uuid == INDOOR_BIKE_DATA).cloned();
                control_point = chars.iter().find(|c| c.uuid == FTMS_CONTROL_POINT).cloned();
                cps_char = chars
                    .iter()
                    .find(|c| c.uuid == CYCLING_POWER_MEASUREMENT)
                    .cloned();
            }
        }

        let mut found_chars = Vec::new();
        if bike_data.is_some() {
            found_chars.push("2AD2");
        }
        if control_point.is_some() {
            found_chars.push("2AD9");
        }
        if cps_char.is_some() {
            found_chars.push("2A63");
        }
        self.hub.record_debug_line(format!(
            "BLE SERVICES trainer={name:?} total={} chars=[{}]",
            chars.len(),
            found_chars.join(",")
        ));

        if bike_data.is_none() && cps_char.is_none() {
            let all_uuids: Vec<String> = chars
                .iter()
                .take(24)
                .map(|c| format_short_uuid(c.uuid))
                .collect();
            self.hub.record_debug_line(format!(
                "BLE SERVICES MISSING trainer={name:?} all_uuids=[{}]",
                all_uuids.join(",")
            ));
            let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
            return Err(format!("Aucun service FTMS ou CPS détecté sur {name}"));
        }

        let mut subscribed_any = false;
        let mut sub_err: Option<String> = None;

        if let Some(ref data_char) = bike_data {
            match tokio::time::timeout(BLE_SUBSCRIBE_TIMEOUT, peripheral.subscribe(data_char)).await
            {
                Ok(Ok(())) => subscribed_any = true,
                Ok(Err(e)) => {
                    self.hub
                        .record_debug_line(format!("BLE SUBSCRIBE ERROR 2AD2: {e}"));
                    sub_err = Some(format!("Abonnement Indoor Bike Data échoué : {e}"));
                }
                Err(_) => {
                    self.hub
                        .record_debug_line("BLE SUBSCRIBE TIMEOUT 2AD2".to_string());
                    sub_err = Some("Abonnement Indoor Bike Data expiré (timeout 8 s)".to_string());
                }
            }
        }

        if let Some(ref cps) = cps_char {
            match tokio::time::timeout(BLE_SUBSCRIBE_TIMEOUT, peripheral.subscribe(cps)).await {
                Ok(Ok(())) => subscribed_any = true,
                Ok(Err(e)) => {
                    self.hub
                        .record_debug_line(format!("BLE SUBSCRIBE ERROR 2A63: {e}"));
                    if sub_err.is_none() {
                        sub_err = Some(format!("Abonnement Cycling Power échoué : {e}"));
                    }
                }
                Err(_) => {
                    self.hub
                        .record_debug_line("BLE SUBSCRIBE TIMEOUT 2A63".to_string());
                    if sub_err.is_none() {
                        sub_err = Some("Abonnement Cycling Power expiré (timeout 8 s)".to_string());
                    }
                }
            }
        }

        if !subscribed_any {
            let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
            return Err(sub_err.unwrap_or_else(|| {
                "Impossible de s'abonner aux données du home trainer".to_string()
            }));
        }

        let has_bike_data = bike_data.is_some();
        let stream_alive = Arc::new(AtomicBool::new(false));
        let reacquire_control = Arc::new(AtomicBool::new(false));
        let notif_task = match tokio::time::timeout(
            BLE_SUBSCRIBE_TIMEOUT,
            peripheral.notifications(),
        )
        .await
        {
            Ok(Ok(mut stream)) => {
                stream_alive.store(true, Ordering::Release);
                let hub = self.hub.clone();
                let alive_flag = stream_alive.clone();
                let reacquire_flag = reacquire_control.clone();
                tokio::spawn(async move {
                    let mut last_ftms_power_at: Option<Instant> = None;
                    let mut last_rx_log_at: Option<Instant> = None;
                    while let Some(notif) = stream.next().await {
                        if notif.uuid == INDOOR_BIKE_DATA {
                            if let Ok(sample) = parse_indoor_bike_data(&notif.value) {
                                let hr_connected = hub.state().hr_connected;
                                let now = Instant::now();
                                if sample.instantaneous_power_w.is_some() {
                                    last_ftms_power_at = Some(now);
                                }
                                let (sanitized_power, spike_clamped) = sanitize_indoor_bike_power(
                                    sample.instantaneous_cadence_rpm,
                                    sample.instantaneous_power_w,
                                );
                                hub.update_live_reading(|live| {
                                    live.last_trainer_at = Some(now);
                                    if let Some(p) = sanitized_power {
                                        live.reading.power_w = p;
                                        live.last_power_at = Some(now);
                                    }
                                    if let Some(c) = sample.instantaneous_cadence_rpm {
                                        live.reading.cadence_rpm = c.max(0.0);
                                        live.last_cadence_at = Some(now);
                                    }
                                    if let Some(s) = sample.instantaneous_speed_kmh {
                                        live.reading.trainer_speed_kmh = s.max(0.0);
                                    }
                                    if !hr_connected {
                                        if let Some(hr) = sample.heart_rate_bpm {
                                            if hr > 0 {
                                                live.reading.heart_rate_bpm = Some(u16::from(hr));
                                                live.last_hr_at = Some(now);
                                            }
                                        }
                                    }
                                });
                                if spike_clamped
                                    || last_rx_log_at.is_none_or(|ts| {
                                        now.saturating_duration_since(ts) >= BLE_RX_LOG_INTERVAL
                                    })
                                {
                                    last_rx_log_at = Some(now);
                                    let flags = if notif.value.len() >= 2 {
                                        u16::from_le_bytes([notif.value[0], notif.value[1]])
                                    } else {
                                        0
                                    };
                                    let spd = sample
                                        .instantaneous_speed_kmh
                                        .map(|v| format!("{v:.1}"))
                                        .unwrap_or_else(|| "-".to_string());
                                    let cad = sample
                                        .instantaneous_cadence_rpm
                                        .map(|v| format!("{v:.1}"))
                                        .unwrap_or_else(|| "-".to_string());
                                    let pwr = sample
                                        .instantaneous_power_w
                                        .map(|v| v.to_string())
                                        .unwrap_or_else(|| "-".to_string());
                                    let res = sample
                                        .resistance_level
                                        .map(|v| v.to_string())
                                        .unwrap_or_else(|| "-".to_string());
                                    let suffix = if spike_clamped { " spike_clamped" } else { "" };
                                    hub.record_debug_line(format!(
                                        "BLE RX 2AD2 hex={} flags=0x{flags:04x} spd={spd} cad={cad} pwr={pwr} res={res}{suffix}",
                                        format_hex(&notif.value)
                                    ));
                                }
                            }
                        } else if notif.uuid == CYCLING_POWER_MEASUREMENT {
                            if let Ok(watts) = parse_cycling_power_measurement(&notif.value) {
                                let now = Instant::now();
                                let used =
                                    should_use_cps_power(has_bike_data, last_ftms_power_at, now);
                                hub.update_live_reading(|live| {
                                    if used
                                        || live.last_trainer_at.is_none_or(|ts| {
                                            now.saturating_duration_since(ts)
                                                > TRAINER_STALE_TIMEOUT
                                        })
                                    {
                                        live.last_trainer_at = Some(now);
                                    }
                                    if used {
                                        live.reading.power_w = f64::from(watts.max(0));
                                        live.last_power_at = Some(now);
                                    }
                                });
                                if last_rx_log_at.is_none_or(|ts| {
                                    now.saturating_duration_since(ts) >= BLE_RX_LOG_INTERVAL
                                }) {
                                    last_rx_log_at = Some(now);
                                    hub.record_debug_line(format!(
                                        "BLE RX 2A63 hex={} pwr={watts} (used={used})",
                                        format_hex(&notif.value)
                                    ));
                                }
                            }
                        } else if notif.uuid == FTMS_CONTROL_POINT {
                            hub.record_debug_line(format!(
                                "FTMS RX 2AD9 hex={}",
                                format_hex(&notif.value)
                            ));
                            if let Some(resp) = parse_ftms_control_response(&notif.value) {
                                if resp.is_control_not_permitted() && resp.request_opcode != 0x00 {
                                    reacquire_flag.store(true, Ordering::Release);
                                    hub.inner.reacquire_notify.notify_one();
                                    hub.record_debug_line(
                                        "FTMS RX Control Not Permitted — re-requesting control"
                                            .to_string(),
                                    );
                                }
                            }
                        }
                    }
                    alive_flag.store(false, Ordering::Release);
                    hub.record_debug_line("BLE STREAM ENDED trainer".to_string());
                    hub.inner.scan_notify.notify_one();
                })
            }
            Ok(Err(e)) => {
                let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
                return Err(format!("Notifications trainer échouées : {e}"));
            }
            Err(_) => {
                let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
                return Err("Notifications trainer expirées (timeout 8 s)".to_string());
            }
        };

        if let Some(ref ctrl) = control_point {
            match tokio::time::timeout(Duration::from_secs(5), peripheral.subscribe(ctrl)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    self.hub
                        .record_debug_line(format!("BLE SUBSCRIBE WARN 2AD9: {e}"));
                }
                Err(_) => {
                    self.hub
                        .record_debug_line("BLE SUBSCRIBE WARN 2AD9 timeout".to_string());
                }
            }
            let req = encode_request_control();
            if !self
                .write_ftms(
                    peripheral,
                    ctrl,
                    &req,
                    WriteType::WithResponse,
                    "InitRequestControl",
                )
                .await
            {
                let _ = self
                    .write_ftms(
                        peripheral,
                        ctrl,
                        &req,
                        WriteType::WithoutResponse,
                        "InitRequestControl(no-resp)",
                    )
                    .await;
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
            let start = encode_start_resume();
            let _ = self
                .write_ftms(
                    peripheral,
                    ctrl,
                    &start,
                    WriteType::WithResponse,
                    "InitStartResume",
                )
                .await;
            tokio::time::sleep(Duration::from_millis(120)).await;
        }

        self.hub.record_debug_line(format!(
            "BLE CONNECT trainer={name:?} chars=[{}]",
            found_chars.join(",")
        ));

        self.hub.update_state(|s| {
            s.trainer_connected = true;
            s.trainer_name = Some(name.to_string());
            s.last_error = None;
        });

        Ok(ConnectedTrainer {
            peripheral: peripheral.clone(),
            control_point,
            connected_at: Instant::now(),
            stream_alive,
            reacquire_control,
            last_reacquire_at: None,
            consecutive_write_failures: 0,
            notif_task: Some(notif_task),
        })
    }

    async fn connect_hr(
        &self,
        peripheral: &Peripheral,
        name: &str,
    ) -> std::result::Result<ConnectedHr, String> {
        let mut last_err: Option<String> = None;
        let mut connected_ok = false;
        for attempt in 1..=HR_CONNECT_ATTEMPTS {
            match tokio::time::timeout(BLE_CONNECT_TIMEOUT, peripheral.connect()).await {
                Ok(Ok(())) => {
                    connected_ok = true;
                    break;
                }
                Ok(Err(e)) => {
                    let msg = format!("Connexion ceinture FC échouée : {e}");
                    if attempt < HR_CONNECT_ATTEMPTS {
                        tokio::time::sleep(BLE_CONNECT_RETRY_DELAY).await;
                    }
                    last_err = Some(msg);
                }
                Err(_) => {
                    let msg = "Connexion ceinture FC expirée (timeout 10 s)".to_string();
                    if attempt < HR_CONNECT_ATTEMPTS {
                        tokio::time::sleep(BLE_CONNECT_RETRY_DELAY).await;
                    }
                    last_err = Some(msg);
                }
            }
        }
        if !connected_ok {
            let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
            return Err(last_err.unwrap_or_else(|| "Connexion ceinture FC échouée".to_string()));
        }
        match tokio::time::timeout(BLE_DISCOVER_TIMEOUT, peripheral.discover_services()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
                return Err(format!("Découverte services FC échouée : {e}"));
            }
            Err(_) => {
                let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
                return Err("Découverte services FC expirée (timeout 10 s)".to_string());
            }
        }

        let chars = peripheral.characteristics();
        let Some(hr_char) = chars
            .iter()
            .find(|c| c.uuid == HEART_RATE_MEASUREMENT)
            .cloned()
        else {
            let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
            return Err("Caractéristique Heart Rate Measurement introuvable".to_string());
        };

        match tokio::time::timeout(BLE_SUBSCRIBE_TIMEOUT, peripheral.subscribe(&hr_char)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
                return Err(format!("Abonnement FC échoué : {e}"));
            }
            Err(_) => {
                let _ = tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
                return Err("Abonnement FC expiré (timeout 8 s)".to_string());
            }
        }

        self.hub
            .record_debug_line(format!("BLE CONNECT hr={name:?} chars=[2A37]"));

        let stream_alive = Arc::new(AtomicBool::new(false));
        let notif_task =
            match tokio::time::timeout(BLE_SUBSCRIBE_TIMEOUT, peripheral.notifications()).await {
                Ok(Ok(mut stream)) => {
                    stream_alive.store(true, Ordering::Release);
                    let hub = self.hub.clone();
                    let alive_flag = stream_alive.clone();
                    tokio::spawn(async move {
                        let mut last_hr_log_at: Option<Instant> = None;
                        while let Some(notif) = stream.next().await {
                            if notif.uuid == HEART_RATE_MEASUREMENT {
                                if let Ok(bpm) = parse_heart_rate_measurement(&notif.value) {
                                    let now = Instant::now();
                                    hub.update_live_reading(|live| {
                                        live.reading.heart_rate_bpm = Some(bpm);
                                        live.last_hr_at = Some(now);
                                    });
                                    if last_hr_log_at.is_none_or(|ts| {
                                        now.saturating_duration_since(ts) >= BLE_HR_RX_LOG_INTERVAL
                                    }) {
                                        last_hr_log_at = Some(now);
                                        hub.record_debug_line(format!("BLE RX 2A37 bpm={bpm}"));
                                    }
                                }
                            }
                        }
                        alive_flag.store(false, Ordering::Release);
                        hub.record_debug_line("BLE STREAM ENDED hr".to_string());
                        hub.inner.scan_notify.notify_one();
                    })
                }
                Ok(Err(e)) => {
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
                    return Err(format!("Notifications FC échouées : {e}"));
                }
                Err(_) => {
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), peripheral.disconnect()).await;
                    return Err("Notifications FC expirées (timeout 8 s)".to_string());
                }
            };

        self.hub.update_state(|s| {
            s.hr_connected = true;
            s.hr_name = Some(name.to_string());
            if s.trainer_connected {
                s.last_error = None;
            }
        });

        Ok(ConnectedHr {
            peripheral: peripheral.clone(),
            connected_at: Instant::now(),
            stream_alive,
            notif_task: Some(notif_task),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulator_mode_updates_readings_and_state() {
        let hub = SensorHub::new(true);
        let state = hub.state();
        assert!(state.simulator_active);
        assert!(state.trainer_connected);

        hub.set_simulator_input(SimulatorInput {
            power_w: 235.0,
            cadence_rpm: 89.0,
            heart_rate_bpm: Some(154),
        });

        let reading = hub.reading();
        assert_eq!(reading.power_w, 235.0);
        assert_eq!(reading.cadence_rpm, 89.0);
        assert_eq!(reading.heart_rate_bpm, Some(154));

        hub.set_use_simulator(false);
        assert!(!hub.state().simulator_active);
        assert!(!hub.state().trainer_connected);
    }

    #[test]
    fn stale_ble_readings_zero_out_and_trainer_commands_dispatch() {
        let hub = SensorHub::new(false);
        let fresh = Instant::now();
        hub.update_live_reading(|live| {
            live.reading = SensorReading {
                power_w: 220.0,
                cadence_rpm: 88.0,
                heart_rate_bpm: Some(150),
                trainer_speed_kmh: 32.0,
            };
            live.last_trainer_at = Some(fresh);
            live.last_power_at = Some(fresh);
            live.last_cadence_at = Some(fresh);
            live.last_hr_at = Some(fresh);
        });

        let current = hub.reading();
        assert_eq!(current.power_w, 220.0);
        assert_eq!(current.cadence_rpm, 88.0);
        assert_eq!(current.heart_rate_bpm, Some(150));

        if let Some(still_fresh) = fresh.checked_sub(Duration::from_millis(1600)) {
            hub.update_live_reading(|live| {
                live.last_power_at = Some(still_fresh);
            });
            let after_1600ms = hub.reading();
            assert_eq!(after_1600ms.power_w, 220.0);
        }

        if let Some(stale_power) = fresh.checked_sub(Duration::from_millis(2600)) {
            hub.update_live_reading(|live| {
                live.last_power_at = Some(stale_power);
            });
            let after_power_stale = hub.reading();
            assert_eq!(after_power_stale.power_w, 0.0);
            assert_eq!(after_power_stale.cadence_rpm, 88.0);
            assert_eq!(after_power_stale.trainer_speed_kmh, 32.0);
        }

        if let Some(stale_cadence) = fresh.checked_sub(Duration::from_millis(2600)) {
            hub.update_live_reading(|live| {
                live.last_power_at = Some(fresh);
                live.last_cadence_at = Some(stale_cadence);
            });
            let after_cadence_stale = hub.reading();
            assert_eq!(after_cadence_stale.power_w, 220.0);
            assert_eq!(after_cadence_stale.cadence_rpm, 0.0);
            assert_eq!(after_cadence_stale.trainer_speed_kmh, 32.0);
        }

        if let Some(stale_trainer) = fresh.checked_sub(Duration::from_secs(3)) {
            hub.update_live_reading(|live| {
                live.last_trainer_at = Some(stale_trainer);
            });
            let after_trainer_stale = hub.reading();
            assert_eq!(after_trainer_stale.power_w, 0.0);
            assert_eq!(after_trainer_stale.cadence_rpm, 0.0);
            assert_eq!(after_trainer_stale.trainer_speed_kmh, 0.0);
            assert_eq!(after_trainer_stale.heart_rate_bpm, Some(150));
        }

        if let Some(stale_hr) = fresh.checked_sub(Duration::from_secs(10)) {
            hub.update_live_reading(|live| {
                live.last_hr_at = Some(stale_hr);
            });
            let after_hr_stale = hub.reading();
            assert_eq!(after_hr_stale.heart_rate_bpm, None);
        }

        let rx = hub.inner.trainer_cmd_tx.subscribe();
        hub.send_simulation_grade(5.5);
        assert_eq!(*rx.borrow(), Some(TrainerCommand::SimGrade(5.5)));
        assert_eq!(
            hub.state().last_trainer_command.as_deref(),
            Some("Sim +5.5 %")
        );
        hub.send_target_power(245);
        assert_eq!(*rx.borrow(), Some(TrainerCommand::ErgWatts(245)));
        assert_eq!(
            hub.state().last_trainer_command.as_deref(),
            Some("ERG 245 W")
        );
    }

    #[test]
    fn state_carries_live_simulator_readings_and_resistance_test() {
        let hub = SensorHub::new(true);
        hub.set_simulator_input(SimulatorInput {
            power_w: 215.0,
            cadence_rpm: 87.0,
            heart_rate_bpm: Some(146),
        });

        let snapshot = hub.state();
        assert_eq!(snapshot.live_power_w, 215.0);
        assert_eq!(snapshot.live_cadence_rpm, 87.0);
        assert_eq!(snapshot.live_hr_bpm, Some(146));
        assert_eq!(snapshot.last_trainer_command, None);

        let tested = hub.trigger_resistance_test();
        assert_eq!(tested.last_trainer_command.as_deref(), Some("Sim +6.0 %"));
        assert_eq!(tested.live_power_w, 215.0);
        assert_eq!(tested.live_cadence_rpm, 87.0);
        assert_eq!(tested.live_hr_bpm, Some(146));

        hub.send_target_power(260);
        assert_eq!(
            hub.state().last_trainer_command.as_deref(),
            Some("ERG 260 W")
        );
    }

    #[test]
    fn trainer_and_hr_candidate_detection_covers_names_and_uuids() {
        assert!(is_trainer_candidate("TACX FLUX 2 12345", &[]));
        assert!(is_trainer_candidate("Wahoo KICKR CORE", &[]));
        assert!(is_trainer_candidate("Van Rysel D500", &[]));
        assert!(is_trainer_candidate("Unknown Device", &[FTMS_SERVICE]));
        assert!(is_trainer_candidate("Unknown Device", &[CPS_SERVICE]));
        assert!(is_trainer_candidate("Unknown Device", &[TACX_FEC_SERVICE]));
        assert!(!is_trainer_candidate("Sony WH-1000XM5", &[]));
        assert!(!is_trainer_candidate("Polar H10 9A8B7C", &[HRS_SERVICE]));

        assert!(is_hr_candidate("Polar H10 9A8B7C", &[]));
        assert!(is_hr_candidate("Garmin HRM-Pro", &[]));
        assert!(is_hr_candidate("Unknown Strap", &[HRS_SERVICE]));
        assert!(!is_hr_candidate("Sony WH-1000XM5", &[]));
        assert!(!is_hr_candidate("TACX FLUX 2 12345", &[FTMS_SERVICE]));
    }

    #[test]
    fn format_discovered_device_appends_detected_service_tags() {
        assert_eq!(
            format_discovered_device("TACX FLUX 2 12345", &[FTMS_SERVICE, CPS_SERVICE]),
            "TACX FLUX 2 12345 (FTMS, CPS)"
        );
        assert_eq!(
            format_discovered_device("Polar H10 9A8B7C", &[HRS_SERVICE]),
            "Polar H10 9A8B7C (HRS)"
        );
        assert_eq!(
            format_discovered_device("Tacx Neo", &[TACX_FEC_SERVICE]),
            "Tacx Neo (FE-C)"
        );
        assert_eq!(
            format_discovered_device("Sony WH-1000XM5", &[]),
            "Sony WH-1000XM5"
        );
        assert_eq!(
            format_discovered_device("   ", &[FTMS_SERVICE]),
            "Capteur Bluetooth (FTMS)"
        );
    }

    #[test]
    fn manufacturer_id_matchers_detect_garmin_tacx_and_polar() {
        assert!(is_trainer_manufacturer(&[0x0087]));
        assert!(is_trainer_device("Capteur Bluetooth", &[], &[0x0087]));
        assert!(!is_trainer_manufacturer(&[0x006B]));
        assert!(!is_trainer_device("Capteur Bluetooth", &[], &[0x004C]));

        assert!(is_hr_manufacturer(&[0x006B]));
        assert!(is_hr_device("Capteur Bluetooth", &[], &[0x006B]));
        assert!(!is_hr_manufacturer(&[0x0087]));
        assert!(!is_hr_device("Capteur Bluetooth", &[], &[0x004C]));
    }

    #[test]
    fn spike_clamp_watchdog_and_debug_log_ring_buffer_work() {
        assert_eq!(
            sanitize_indoor_bike_power(Some(0.0), Some(1200)),
            (Some(0.0), true)
        );
        assert_eq!(
            sanitize_indoor_bike_power(Some(4.5), Some(501)),
            (Some(0.0), true)
        );
        assert_eq!(
            sanitize_indoor_bike_power(Some(0.0), Some(350)),
            (Some(350.0), false)
        );
        assert_eq!(
            sanitize_indoor_bike_power(Some(4.5), Some(500)),
            (Some(500.0), false)
        );
        assert_eq!(
            sanitize_indoor_bike_power(Some(85.0), Some(600)),
            (Some(600.0), false)
        );
        assert_eq!(format_hex(&[0x11, 0x00, 0x0a, 0xff]), "11000aff");

        let now = Instant::now();
        if let Some(conn_old) = now.checked_sub(Duration::from_secs(25)) {
            assert!(is_silent_watchdog_triggered(
                conn_old,
                None,
                now,
                TRAINER_SILENT_WATCHDOG
            ));
            assert!(!is_silent_watchdog_triggered(
                conn_old,
                Some(now),
                now,
                TRAINER_SILENT_WATCHDOG
            ));
            if let Some(notif_old) = now.checked_sub(Duration::from_secs(21)) {
                assert!(is_silent_watchdog_triggered(
                    conn_old,
                    Some(notif_old),
                    now,
                    TRAINER_SILENT_WATCHDOG
                ));
            }
            assert!(!is_silent_watchdog_triggered(
                conn_old,
                None,
                now,
                HR_SILENT_WATCHDOG
            ));
        }

        assert!(should_reacquire_ftms_control(None, now));
        if let Some(recent) = now.checked_sub(Duration::from_secs(5)) {
            assert!(!should_reacquire_ftms_control(Some(recent), now));
        }
        if let Some(old) = now.checked_sub(Duration::from_secs(16)) {
            assert!(should_reacquire_ftms_control(Some(old), now));
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let log_file = dir.path().join("debug-telemetry.log");
        let hub = SensorHub::new(true);
        hub.set_debug_log_file(log_file.clone());
        assert_eq!(
            hub.debug_log_path().as_deref(),
            Some(log_file.to_string_lossy().as_ref())
        );
        let total = MAX_DEBUG_LOG_LINES + 20;
        for i in 0..total {
            hub.record_debug_line(format!("LINE {i}"));
        }
        let text = hub.debug_log_text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), MAX_DEBUG_LOG_LINES);
        let last_expected = format!("LINE {}", total - 1);
        assert!(lines.last().is_some_and(|l| l.contains(&last_expected)));
        let on_disk = fs::read_to_string(&log_file).expect("read log file");
        assert!(on_disk.contains("Veloway v"));
        assert!(on_disk.contains(&last_expected));
    }

    #[test]
    fn debug_log_rotates_on_session_start_and_size_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let log_file = dir.path().join("debug-telemetry.log");
        let backup_file = dir.path().join("debug-telemetry.log.1");

        let hub = SensorHub::new(true);
        hub.set_debug_log_file(log_file.clone());
        hub.record_debug_line("SESSION 1 LINE".to_string());
        assert!(!backup_file.exists());

        hub.set_debug_log_file(log_file.clone());
        assert!(backup_file.exists());
        let backup_text = fs::read_to_string(&backup_file).expect("read rotated backup");
        assert!(backup_text.contains("SESSION 1 LINE"));

        let oversized = vec![b'x'; (MAX_DEBUG_LOG_FILE_BYTES as usize) + 16];
        fs::write(&log_file, oversized).expect("write oversized log");
        hub.record_debug_line("POST ROTATION LINE".to_string());

        let current_text = fs::read_to_string(&log_file).expect("read current log");
        assert!(current_text.contains("POST ROTATION LINE"));
        assert!(fs::metadata(&backup_file).expect("backup meta").len() >= MAX_DEBUG_LOG_FILE_BYTES);
    }

    #[test]
    fn remote_debug_url_policy_allows_https_and_loopback_http_only() {
        assert!(is_allowed_remote_debug_url(
            "https://debug.veloway.app/v1/telemetry"
        ));
        assert!(is_allowed_remote_debug_url(
            "http://127.0.0.1:8080/v1/telemetry"
        ));
        assert!(is_allowed_remote_debug_url(
            "http://localhost:3000/v1/telemetry"
        ));
        assert!(is_allowed_remote_debug_url(
            "http://[::1]:8080/v1/telemetry"
        ));

        assert!(!is_allowed_remote_debug_url(
            "http://debug.veloway.app/v1/telemetry"
        ));
        assert!(!is_allowed_remote_debug_url(
            "http://localhost.evil.com/v1/telemetry"
        ));
        assert!(!is_allowed_remote_debug_url(
            "http://127.0.0.1.evil.com/v1/telemetry"
        ));
        assert!(!is_allowed_remote_debug_url(
            "http://localhost@evil.com/v1/telemetry"
        ));
        assert!(!is_allowed_remote_debug_url("ftp://debug.veloway.app/log"));
        assert!(!is_allowed_remote_debug_url(""));
        assert!(!is_allowed_remote_debug_url("https://"));
    }

    #[test]
    fn ftms_control_response_parser_and_hr_backoff_work() {
        let ok = parse_ftms_control_response(&[0x80, 0x11, 0x01]).expect("parse ok");
        assert_eq!(ok.request_opcode, 0x11);
        assert_eq!(ok.result_code, 0x01);
        assert!(ok.is_success());
        assert!(!ok.is_control_not_permitted());

        let denied = parse_ftms_control_response(&[0x80, 0x11, 0x05]).expect("parse denied");
        assert_eq!(denied.request_opcode, 0x11);
        assert_eq!(denied.result_code, 0x05);
        assert!(!denied.is_success());
        assert!(denied.is_control_not_permitted());

        assert_eq!(parse_ftms_control_response(&[]), None);
        assert_eq!(parse_ftms_control_response(&[0x80, 0x11]), None);
        assert_eq!(parse_ftms_control_response(&[0x00, 0x11, 0x01]), None);

        assert_eq!(next_hr_missing_backoff_secs(4), 15);
        assert_eq!(next_hr_missing_backoff_secs(15), 30);
        assert_eq!(next_hr_missing_backoff_secs(30), 30);
    }

    #[tokio::test]
    async fn remote_debug_loop_posts_json_batch_with_bearer_token() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local listener");
        let addr = listener.local_addr().expect("local addr");
        let url = format!("http://{addr}/v1/telemetry");

        let server_task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept connection");
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut expected_total: Option<usize> = None;
            loop {
                let n = socket.read(&mut chunk).await.expect("read request");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if expected_total.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header_end = pos + 4;
                        let headers_str = String::from_utf8_lossy(&buf[..header_end]);
                        let content_len = headers_str
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                if k.eq_ignore_ascii_case("content-length") {
                                    v.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                        expected_total = Some(header_end + content_len);
                    }
                }
                if expected_total.is_some_and(|total| buf.len() >= total) {
                    break;
                }
            }
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
            String::from_utf8_lossy(&buf).into_owned()
        });

        let hub = SensorHub::new(true);
        hub.configure_remote_debug(true, url, "secret".to_string());
        hub.record_debug_line("FTMS TX SimGrade +4.2% hex=110000a4012833".to_string());
        hub.record_debug_line("BLE RX 2AD2 cad=86.0 pwr=210".to_string());

        let shipper = hub.spawn_remote_debug_loop();
        let raw_req = tokio::time::timeout(Duration::from_secs(5), server_task)
            .await
            .expect("ingest request timeout")
            .expect("server join");
        shipper.abort();

        let (head, body) = raw_req.split_once("\r\n\r\n").expect("split http");
        assert!(head.starts_with("POST /v1/telemetry HTTP/1.1"));
        assert!(head
            .lines()
            .any(|l| l.eq_ignore_ascii_case("authorization: bearer secret")));
        let json: serde_json::Value = serde_json::from_str(body).expect("parse body json");
        assert_eq!(
            json.get("appVersion").and_then(|v| v.as_str()),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(
            json.get("source").and_then(|v| v.as_str()),
            Some(std::env::consts::OS)
        );
        let lines = json
            .get("lines")
            .and_then(|v| v.as_array())
            .expect("lines array");
        assert_eq!(lines.len(), 3);
        assert!(lines[0]
            .as_str()
            .is_some_and(|s| s.contains("REMOTE DEBUG ENABLED")));
        assert!(lines[1]
            .as_str()
            .is_some_and(|s| s.contains("FTMS TX SimGrade +4.2%")));
        assert!(lines[2]
            .as_str()
            .is_some_and(|s| s.contains("BLE RX 2AD2 cad=86.0 pwr=210")));
    }

    #[tokio::test]
    async fn remote_debug_loop_logs_http_failure_locally_without_requeueing() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local listener");
        let addr = listener.local_addr().expect("local addr");
        let url = format!("http://{addr}/v1/telemetry");

        let server_task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept connection");
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let _ = socket
                .write_all(
                    b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        });

        let hub = SensorHub::new(true);
        hub.configure_remote_debug(true, url, "secret".to_string());
        let shipper = hub.spawn_remote_debug_loop();

        tokio::time::timeout(Duration::from_secs(5), server_task)
            .await
            .expect("server timeout")
            .expect("server join");

        let mut saw_error = false;
        for _ in 0..40 {
            if hub
                .debug_log_text()
                .contains("REMOTE DEBUG ERROR status=500")
            {
                saw_error = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        shipper.abort();

        assert!(saw_error);
        let remaining_queue_len = hub
            .inner
            .remote_debug_queue
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        assert_eq!(remaining_queue_len, 0);
    }

    #[test]
    fn visible_ble_error_preserves_trainer_error_when_hr_connected() {
        assert_eq!(
            select_visible_ble_error(
                false,
                true,
                Some("Connexion trainer échouée".to_string()),
                None
            ),
            Some("Connexion trainer échouée".to_string())
        );
        assert_eq!(
            select_visible_ble_error(true, false, None, Some("Connexion FC échouée".to_string())),
            Some("Connexion FC échouée".to_string())
        );
        assert_eq!(
            select_visible_ble_error(
                true,
                true,
                Some("Ancienne erreur".to_string()),
                Some("Ancienne erreur FC".to_string())
            ),
            None
        );
    }

    #[test]
    fn adapter_refresh_triggers_after_consecutive_trainer_failures() {
        assert!(!should_refresh_adapters_after_trainer_failure(0));
        assert!(!should_refresh_adapters_after_trainer_failure(3));
        assert!(should_refresh_adapters_after_trainer_failure(4));
        assert!(should_refresh_adapters_after_trainer_failure(6));
    }

    #[test]
    fn set_use_simulator_noop_preserves_connected_ble_state() {
        let hub = SensorHub::new(false);
        hub.update_state(|state| {
            state.trainer_connected = true;
            state.trainer_name = Some("TACX FLUX 2 12345".to_string());
            state.hr_connected = true;
            state.hr_name = Some("Polar H10".to_string());
        });

        hub.set_use_simulator(false);

        let state = hub.state();
        assert!(!state.simulator_active);
        assert!(state.trainer_connected);
        assert_eq!(state.trainer_name.as_deref(), Some("TACX FLUX 2 12345"));
        assert!(state.hr_connected);
        assert_eq!(state.hr_name.as_deref(), Some("Polar H10"));
    }

    #[test]
    fn resistance_test_resets_to_zero_without_tokio_runtime() {
        assert!(tokio::runtime::Handle::try_current().is_err());
        let hub = SensorHub::new(false);
        let rx = hub.inner.trainer_cmd_tx.subscribe();

        let tested = hub.trigger_resistance_test_with_delay(Duration::from_millis(60));
        assert_eq!(tested.last_trainer_command.as_deref(), Some("Sim +6.0 %"));
        assert_eq!(*rx.borrow(), Some(TrainerCommand::SimGrade(6.0)));

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if hub.state().last_trainer_command.as_deref() == Some("Sim +0.0 %") {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        assert_eq!(
            hub.state().last_trainer_command.as_deref(),
            Some("Sim +0.0 %")
        );
        assert_eq!(*rx.borrow(), Some(TrainerCommand::SimGrade(0.0)));
    }

    #[test]
    fn garmin_hr_strap_is_not_matched_as_trainer_and_candidates_sort_by_priority() {
        assert!(!is_trainer_device(
            "Garmin HRM-Pro",
            &[HRS_SERVICE],
            &[MANUFACTURER_ID_GARMIN_TACX]
        ));
        assert!(!is_trainer_device(
            "Garmin HRM-Dual",
            &[],
            &[MANUFACTURER_ID_GARMIN_TACX]
        ));
        assert!(!is_trainer_device(
            "Capteur Bluetooth",
            &[HRS_SERVICE],
            &[MANUFACTURER_ID_GARMIN_TACX]
        ));
        assert!(is_trainer_device(
            "Capteur Bluetooth",
            &[],
            &[MANUFACTURER_ID_GARMIN_TACX]
        ));
        assert!(is_trainer_device(
            "TACX FLUX 2",
            &[FTMS_SERVICE, HRS_SERVICE],
            &[MANUFACTURER_ID_GARMIN_TACX]
        ));

        let mut candidates = vec![
            (
                trainer_candidate_priority("Capteur", &[], &[MANUFACTURER_ID_GARMIN_TACX]),
                "garmin-mfr",
            ),
            (
                trainer_candidate_priority("Tacx Flux 2", &[], &[]),
                "name-kw",
            ),
            (
                trainer_candidate_priority("Capteur", &[TACX_FEC_SERVICE], &[]),
                "fec",
            ),
            (
                trainer_candidate_priority("Capteur", &[CPS_SERVICE], &[]),
                "cps",
            ),
            (
                trainer_candidate_priority("Capteur", &[FTMS_SERVICE], &[]),
                "ftms",
            ),
        ];
        candidates.sort_by_key(|(prio, _)| *prio);
        let ordered: Vec<&str> = candidates.into_iter().map(|(_, tag)| tag).collect();
        assert_eq!(ordered, vec!["ftms", "cps", "fec", "name-kw", "garmin-mfr"]);
    }

    #[test]
    fn auto_scan_skips_missing_hr_during_active_ride_unless_manual() {
        assert!(should_auto_scan_ble(false, false, true, false, false));
        assert!(!should_auto_scan_ble(true, false, true, false, true));
        assert!(should_auto_scan_ble(true, false, true, true, false));
        assert!(should_auto_scan_ble(true, false, false, false, true));
        assert!(!should_auto_scan_ble(true, false, false, false, false));
        assert!(!should_auto_scan_ble(true, true, false, true, true));
    }

    #[test]
    fn cps_power_fallback_activates_when_ftms_power_stalls() {
        let now = Instant::now();
        assert!(should_use_cps_power(false, Some(now), now));
        assert!(should_use_cps_power(true, None, now));
        assert!(!should_use_cps_power(true, Some(now), now));
        if let Some(fresh_ts) = now.checked_sub(Duration::from_millis(1500)) {
            assert!(!should_use_cps_power(true, Some(fresh_ts), now));
        }
        if let Some(stale_ts) = now.checked_sub(Duration::from_millis(2600)) {
            assert!(should_use_cps_power(true, Some(stale_ts), now));
        }
    }

    #[test]
    fn ftms_write_failure_thresholds_trigger_reacquire_and_disconnect() {
        assert_eq!(
            classify_ftms_write_failures(0),
            FtmsWriteFailureAction::None
        );
        assert_eq!(
            classify_ftms_write_failures(2),
            FtmsWriteFailureAction::None
        );
        assert_eq!(
            classify_ftms_write_failures(3),
            FtmsWriteFailureAction::Reacquire
        );
        assert_eq!(
            classify_ftms_write_failures(5),
            FtmsWriteFailureAction::Reacquire
        );
        assert_eq!(
            classify_ftms_write_failures(6),
            FtmsWriteFailureAction::ForceDisconnect
        );
        assert!(should_force_disconnect_on_write_failures(6, false));
        assert!(!should_force_disconnect_on_write_failures(6, true));
        assert!(!should_force_disconnect_on_write_failures(5, false));
    }

    #[tokio::test]
    async fn wait_for_ble_shutdown_completes_even_when_shutdown_finishes_before_wait() {
        let hub = SensorHub::new(true);
        let loop_handle = hub.spawn_background_loop();
        tokio::time::sleep(Duration::from_millis(20)).await;
        hub.shutdown_ble();
        tokio::time::timeout(Duration::from_secs(2), loop_handle)
            .await
            .expect("background loop finishes promptly")
            .expect("background loop join");

        let wait_res = tokio::time::timeout(
            Duration::from_millis(200),
            hub.wait_for_ble_shutdown(Duration::from_secs(5)),
        )
        .await;
        assert!(wait_res.is_ok());
    }
}
