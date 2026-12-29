use std::collections::VecDeque;

use chrono::Utc;
use uuid::Uuid;

use crate::ble::{SensorReading, TrainerCommand};
use crate::elevation::SlopeRateLimiter;
use crate::ghost::GhostTracker;
use crate::physics::{heart_rate_zone, CyclingPhysics};
use crate::route::{google_street_view_url, sample_at_distance, RouteLibrary, RouteManifest};
use crate::storage::Storage;
use crate::types::{
    GhostConfig, RideRecord, RideSample, RideState, RideTelemetry, RoutePoint, StreetViewProvider,
    UserProfile, VisualMode,
};
use crate::workout::{find_workout_with_storage, WorkoutRunner};
use crate::{Result, VelowayError};

const STOPPED_SPEED_KMH: f64 = 0.5;
const MIN_VIDEO_RATE: f64 = 0.25;
const MAX_VIDEO_RATE: f64 = 2.5;
const PLAYBACK_RATE_EMA_ALPHA: f64 = 0.12;
const FTMS_INTERVAL_SEC: f64 = 1.0;
const FTMS_KEEPALIVE_SEC: f64 = 8.0;
const FTMS_GRADE_EPSILON_PCT: f64 = 0.2;
const SAMPLE_INTERVAL_SEC: f64 = 1.0;
const LIVE_GAIN_HYSTERESIS_M: f64 = 1.5;
const DOWNHILL_COAST_GRADE_PCT: f64 = -1.0;
const DOWNHILL_COAST_GRACE_SEC: f64 = 4.0;
const FLAT_BRAKE_START_SEC: f64 = 2.0;
const VIRTUAL_BRAKE_DECEL_MPS2: f64 = 2.2;
const AUTO_PAUSE_STOP_SPEED_MPS: f64 = 0.28;
const POWER_WINDOW_SEC: f64 = 3.0;
const NP_WINDOW_SAMPLES: usize = 30;
const CHECKPOINT_MIN_DIST_M: f64 = 300.0;
const FULL_RIDE_PB_START_LIMIT_M: f64 = 100.0;
const VAM_EMA_ALPHA: f64 = 0.25;
const VAM_CLIMB_START_GRADE_PCT: f64 = 2.5;
const VAM_CLIMB_CLEAR_GRADE_PCT: f64 = 1.5;
const VAM_MIN_SPEED_MPS: f64 = 0.8;
const VAM_MAX_MPH: f64 = 3000.0;

fn compute_remaining_gain_by_point(points: &[RoutePoint]) -> Vec<f64> {
    if points.is_empty() {
        return Vec::new();
    }
    let mut cum_gain = Vec::with_capacity(points.len());
    cum_gain.push(0.0);
    let mut total_gain = 0.0;
    let mut ref_alt = points[0].alt_m;
    for p in &points[1..] {
        if p.alt_m >= ref_alt + LIVE_GAIN_HYSTERESIS_M {
            total_gain += p.alt_m - ref_alt;
            ref_alt = p.alt_m;
        } else if p.alt_m <= ref_alt - LIVE_GAIN_HYSTERESIS_M {
            ref_alt = p.alt_m;
        }
        cum_gain.push(total_gain);
    }
    cum_gain
        .into_iter()
        .map(|g| (total_gain - g).max(0.0))
        .collect()
}

fn remaining_gain_at_points(points: &[RoutePoint], suffix: &[f64], dist_m: f64) -> f64 {
    if points.is_empty() || suffix.len() != points.len() {
        return 0.0;
    }
    if points.len() == 1 {
        return suffix[0].max(0.0);
    }
    let min_d = points[0].dist_m;
    let max_d = points[points.len() - 1].dist_m;
    if dist_m >= max_d {
        return 0.0;
    }
    let clamped_d = dist_m.clamp(min_d, max_d);
    let upper = points.partition_point(|p| p.dist_m <= clamped_d);
    let i1 = upper.clamp(1, points.len() - 1);
    let i0 = i1 - 1;
    let d0 = points[i0].dist_m;
    let d1 = points[i1].dist_m;
    let span = d1 - d0;
    let t = if span > 1e-6 {
        ((clamped_d - d0) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let g0 = suffix[i0];
    let g1 = suffix[i1];
    (g0 + (g1 - g0) * t).max(0.0)
}

fn compute_upcoming_grade_pct(route: &RouteManifest, distance_m: f64) -> f64 {
    let near_d = (distance_m + 40.0).min(route.distance_m);
    let far_d = (distance_m + 340.0).min(route.distance_m);
    let span = far_d - near_d;
    if span < 5.0 {
        return sample_at_distance(&route.points, distance_m)
            .map(|s| s.grade_pct)
            .unwrap_or(0.0);
    }
    let alt_near = sample_at_distance(&route.points, near_d)
        .map(|s| s.alt_m)
        .unwrap_or(0.0);
    let alt_far = sample_at_distance(&route.points, far_d)
        .map(|s| s.alt_m)
        .unwrap_or(alt_near);
    (((alt_far - alt_near) / span) * 100.0).clamp(-25.0, 25.0)
}

pub struct RideEngine {
    storage: Storage,
    library: RouteLibrary,
    profile: UserProfile,
    physics: CyclingPhysics,
    slope_limiter: SlopeRateLimiter,
    state: RideState,
    active_route: Option<RouteManifest>,
    remaining_gain_by_point: Vec<f64>,
    smoothed_vam_mph: Option<f64>,
    ghost: GhostTracker,
    previous_best: Option<RideRecord>,
    workout: Option<WorkoutRunner>,
    workout_force_erg_send: bool,
    started_at_iso: String,
    elapsed_sec: f64,
    start_distance_m: f64,
    distance_m: f64,
    speed_mps: f64,
    elevation_gain_so_far_m: f64,
    last_gain_ref_alt_m: Option<f64>,
    video_playback_rate: f64,
    ftms_accum_sec: f64,
    ftms_since_last_tx_sec: f64,
    ftms_initialized: bool,
    sent_grade_pct: f64,
    last_tx_grade_pct: Option<f64>,
    last_tx_erg_watts: Option<u16>,
    sample_accum_sec: f64,
    samples: Vec<RideSample>,
    power_sum_w_s: f64,
    speed_sum_mps_s: f64,
    hr_sum_bpm_s: f64,
    hr_duration_s: f64,
    hr_zone_sec: [f64; 5],
    cadence_sum_rpm_s: f64,
    cadence_duration_s: f64,
    kilojoules: f64,
    power_window_3s: VecDeque<(f64, f64)>,
    np_window_30s: VecDeque<f64>,
    np_pow4_sum: f64,
    np_pow4_count: u64,
    idle_zero_sec: f64,
    braking_active: bool,
    has_pedaled: bool,
    auto_paused: bool,
    committed_paused_sec: f64,
    committed_pause_count: u32,
    pending_pause_sec: f64,
    max_power_w: f64,
    max_hr_bpm: Option<u16>,
    last_telemetry: RideTelemetry,
}

impl RideEngine {
    pub fn new(storage: Storage, library: RouteLibrary) -> Result<Self> {
        let profile = storage.load_profile()?;
        let physics = CyclingPhysics::from_profile(&profile);
        let slope_limiter = SlopeRateLimiter::new(profile.slope_intensity_pct);

        Ok(Self {
            storage,
            library,
            profile,
            physics,
            slope_limiter,
            state: RideState::Idle,
            active_route: None,
            remaining_gain_by_point: Vec::new(),
            smoothed_vam_mph: None,
            ghost: GhostTracker::default(),
            previous_best: None,
            workout: None,
            workout_force_erg_send: false,
            started_at_iso: String::new(),
            elapsed_sec: 0.0,
            start_distance_m: 0.0,
            distance_m: 0.0,
            speed_mps: 0.0,
            elevation_gain_so_far_m: 0.0,
            last_gain_ref_alt_m: None,
            video_playback_rate: 0.0,
            ftms_accum_sec: 0.0,
            ftms_since_last_tx_sec: 0.0,
            ftms_initialized: false,
            sent_grade_pct: 0.0,
            last_tx_grade_pct: None,
            last_tx_erg_watts: None,
            sample_accum_sec: 0.0,
            samples: Vec::new(),
            power_sum_w_s: 0.0,
            speed_sum_mps_s: 0.0,
            hr_sum_bpm_s: 0.0,
            hr_duration_s: 0.0,
            hr_zone_sec: [0.0; 5],
            cadence_sum_rpm_s: 0.0,
            cadence_duration_s: 0.0,
            kilojoules: 0.0,
            power_window_3s: VecDeque::new(),
            np_window_30s: VecDeque::new(),
            np_pow4_sum: 0.0,
            np_pow4_count: 0,
            idle_zero_sec: 0.0,
            braking_active: false,
            has_pedaled: false,
            auto_paused: false,
            committed_paused_sec: 0.0,
            committed_pause_count: 0,
            pending_pause_sec: 0.0,
            max_power_w: 0.0,
            max_hr_bpm: None,
            last_telemetry: RideTelemetry::default(),
        })
    }

    pub fn reload_profile(&mut self, profile: UserProfile) {
        let ftp_changed = self.profile.ftp_watts != profile.ftp_watts;
        self.physics = CyclingPhysics::from_profile(&profile);
        self.slope_limiter
            .set_intensity_pct(profile.slope_intensity_pct);
        self.profile = profile;
        if let Some(ref runner) = self.workout {
            self.last_telemetry.workout = Some(runner.snapshot(self.profile.ftp_watts));
            if ftp_changed && !runner.is_completed() {
                self.workout_force_erg_send = true;
            }
        }
    }

    pub fn set_library(&mut self, library: RouteLibrary) {
        self.library = library;
    }

    pub fn state(&self) -> RideState {
        self.state
    }

    pub fn telemetry(&self) -> RideTelemetry {
        self.last_telemetry.clone()
    }

    fn remaining_gain_at(&self, dist_m: f64) -> f64 {
        let Some(ref route) = self.active_route else {
            return 0.0;
        };
        remaining_gain_at_points(&route.points, &self.remaining_gain_by_point, dist_m)
    }

    pub fn active_route_context(&self) -> Option<(String, VisualMode, f64, Vec<RoutePoint>)> {
        if !matches!(self.state, RideState::Running | RideState::Paused) {
            return None;
        }
        let route = self.active_route.as_ref()?;
        Some((
            route.id.clone(),
            route.visual_mode,
            self.distance_m,
            route.points.clone(),
        ))
    }

    pub fn apply_panoramas(&mut self, route_id: &str, updates: &[(usize, String)]) {
        if updates.is_empty() {
            return;
        }
        let mut changed = false;
        if let Some(route) = self.active_route.as_mut() {
            if route.id != route_id {
                return;
            }
            for (idx, url) in updates {
                if let Some(point) = route.points.get_mut(*idx) {
                    point.pano_url = Some(url.clone());
                    changed = true;
                }
            }
        }
        if changed {
            if let Some(route) = self.active_route.as_ref() {
                let sampled = sample_at_distance(&route.points, self.distance_m);
                let (current_pano, next_panos) =
                    self.resolve_panoramas(route, self.distance_m, sampled.as_ref());
                self.last_telemetry.current_pano_url = current_pano;
                self.last_telemetry.next_pano_urls = next_panos;
            }
        }
    }

    pub fn set_slope_intensity(&mut self, pct: f64) {
        self.profile.slope_intensity_pct = pct.clamp(0.0, 150.0);
        self.slope_limiter
            .set_intensity_pct(self.profile.slope_intensity_pct);
    }

    pub fn start_ride(
        &mut self,
        route_id: &str,
        ghost_config: GhostConfig,
    ) -> Result<RideTelemetry> {
        self.start_ride_with_options(route_id, ghost_config, 0.0, None)
    }

    pub fn start_ride_with_options(
        &mut self,
        route_id: &str,
        ghost_config: GhostConfig,
        start_distance_m: f64,
        workout_id: Option<&str>,
    ) -> Result<RideTelemetry> {
        let route = self.library.load_manifest(route_id)?;
        let previous_best = self
            .storage
            .best_ride_for_route(route_id, route.distance_m)?;

        let max_start = (route.distance_m - 200.0).max(0.0);
        let start_dist = if start_distance_m.is_finite() {
            start_distance_m.clamp(0.0, max_start)
        } else {
            0.0
        };
        let ghost =
            GhostTracker::new_with_start_distance(ghost_config, previous_best.as_ref(), start_dist);

        let start_sample = sample_at_distance(&route.points, start_dist);
        let initial_alt = start_sample.as_ref().map(|s| s.alt_m).unwrap_or(0.0);
        let initial_grade = start_sample.as_ref().map(|s| s.grade_pct).unwrap_or(0.0);
        let initial_lat = start_sample.as_ref().map(|s| s.lat).unwrap_or(0.0);
        let initial_lon = start_sample.as_ref().map(|s| s.lon).unwrap_or(0.0);
        let initial_bearing = start_sample.as_ref().map(|s| s.bearing_deg).unwrap_or(0.0);
        let initial_video = start_sample.as_ref().and_then(|s| s.video_sec);
        let (initial_pano, initial_next_panos) =
            self.resolve_panoramas(&route, start_dist, start_sample.as_ref());
        let upcoming_grade_pct = compute_upcoming_grade_pct(&route, start_dist);

        let workout = workout_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .and_then(|wid| find_workout_with_storage(&self.storage, wid))
            .map(WorkoutRunner::new);
        let workout_snapshot = workout
            .as_ref()
            .map(|runner| runner.snapshot(self.profile.ftp_watts));

        self.slope_limiter.reset();
        self.state = RideState::Running;
        self.remaining_gain_by_point = compute_remaining_gain_by_point(&route.points);
        self.smoothed_vam_mph = None;
        self.previous_best = previous_best;
        self.ghost = ghost;
        self.workout_force_erg_send = workout.is_some();
        self.workout = workout;
        self.started_at_iso = Utc::now().to_rfc3339();
        self.elapsed_sec = 0.0;
        self.start_distance_m = start_dist;
        self.distance_m = start_dist;
        self.speed_mps = 0.0;
        self.elevation_gain_so_far_m = 0.0;
        self.last_gain_ref_alt_m = Some(initial_alt);
        self.video_playback_rate = 0.0;
        self.ftms_accum_sec = 0.0;
        self.ftms_since_last_tx_sec = 0.0;
        self.ftms_initialized = false;
        self.sent_grade_pct = 0.0;
        self.last_tx_grade_pct = None;
        self.last_tx_erg_watts = None;
        self.sample_accum_sec = 0.0;
        self.samples.clear();
        self.power_sum_w_s = 0.0;
        self.speed_sum_mps_s = 0.0;
        self.hr_sum_bpm_s = 0.0;
        self.hr_duration_s = 0.0;
        self.hr_zone_sec = [0.0; 5];
        self.cadence_sum_rpm_s = 0.0;
        self.cadence_duration_s = 0.0;
        self.kilojoules = 0.0;
        self.power_window_3s.clear();
        self.np_window_30s.clear();
        self.np_pow4_sum = 0.0;
        self.np_pow4_count = 0;
        self.idle_zero_sec = 0.0;
        self.braking_active = false;
        self.has_pedaled = false;
        self.auto_paused = false;
        self.committed_paused_sec = 0.0;
        self.committed_pause_count = 0;
        self.pending_pause_sec = 0.0;
        self.max_power_w = 0.0;
        self.max_hr_bpm = None;

        let remaining_m = (route.distance_m - start_dist).max(0.0);
        let remaining_elevation_gain_m =
            remaining_gain_at_points(&route.points, &self.remaining_gain_by_point, start_dist);
        let progress_pct = if route.distance_m > 0.0 {
            ((start_dist / route.distance_m) * 100.0).clamp(0.0, 100.0)
        } else {
            100.0
        };

        let telemetry = RideTelemetry {
            state: RideState::Running,
            route_id: Some(route.id.clone()),
            elapsed_sec: 0.0,
            distance_m: start_dist,
            remaining_m,
            progress_pct,
            speed_kmh: 0.0,
            power_w: 0.0,
            cadence_rpm: 0.0,
            heart_rate_bpm: None,
            hr_zone: None,
            grade_pct: initial_grade,
            sent_grade_pct: 0.0,
            altitude_m: initial_alt,
            elevation_gain_so_far_m: 0.0,
            lat: initial_lat,
            lon: initial_lon,
            bearing_deg: initial_bearing,
            video_target_sec: initial_video,
            video_playback_rate: 0.0,
            current_pano_url: initial_pano,
            next_pano_urls: initial_next_panos,
            ghost_distance_m: None,
            ghost_delta_sec: None,
            avg_speed_kmh: 0.0,
            avg_power_w: 0.0,
            avg_hr_bpm: None,
            max_hr_bpm: None,
            power_3s_w: 0.0,
            watts_per_kg: 0.0,
            upcoming_grade_pct,
            eta_sec: None,
            kilojoules: 0.0,
            auto_paused: false,
            workout: workout_snapshot,
            vam_mph: None,
            remaining_elevation_gain_m,
            paused_sec: 0.0,
            current_pause_sec: 0.0,
            pause_count: 0,
        };

        self.active_route = Some(route);
        self.last_telemetry = telemetry.clone();
        Ok(telemetry)
    }

    pub fn set_workout_bias(&mut self, pct: f64) -> Result<RideTelemetry> {
        let Some(ref mut runner) = self.workout else {
            return Err(VelowayError::InvalidState(
                "Aucun entraînement structuré actif".to_string(),
            ));
        };
        runner.set_bias_pct(pct);
        self.workout_force_erg_send = true;
        self.last_telemetry.workout = Some(runner.snapshot(self.profile.ftp_watts));
        Ok(self.last_telemetry.clone())
    }

    pub fn skip_workout_block(&mut self) -> Result<RideTelemetry> {
        let Some(ref mut runner) = self.workout else {
            return Err(VelowayError::InvalidState(
                "Aucun entraînement structuré actif".to_string(),
            ));
        };
        runner.skip_block();
        self.workout_force_erg_send = true;
        self.last_telemetry.workout = Some(runner.snapshot(self.profile.ftp_watts));
        Ok(self.last_telemetry.clone())
    }

    fn update_paused_telemetry(&mut self, reading: &SensorReading) {
        self.power_window_3s.clear();
        self.last_telemetry.speed_kmh = 0.0;
        self.last_telemetry.power_w = reading.power_w.max(0.0);
        self.last_telemetry.power_3s_w = 0.0;
        self.last_telemetry.watts_per_kg = 0.0;
        self.last_telemetry.cadence_rpm = reading.cadence_rpm.max(0.0);
        self.last_telemetry.heart_rate_bpm = reading.heart_rate_bpm;
        self.last_telemetry.hr_zone = reading
            .heart_rate_bpm
            .map(|bpm| heart_rate_zone(bpm, self.profile.max_hr, self.profile.resting_hr));
        self.last_telemetry.video_playback_rate = 0.0;
        self.last_telemetry.auto_paused = true;
        self.last_telemetry.eta_sec = None;
        self.last_telemetry.vam_mph = None;
        self.last_telemetry.current_pause_sec = self.pending_pause_sec;
        self.last_telemetry.paused_sec = self.committed_paused_sec;
        self.last_telemetry.pause_count = self.committed_pause_count;
    }

    fn commit_pending_pause(&mut self) {
        if self.pending_pause_sec > 0.0 {
            self.committed_paused_sec += self.pending_pause_sec;
            self.committed_pause_count += 1;
            self.pending_pause_sec = 0.0;
        }
    }

    pub fn pause_ride(&mut self) -> Result<RideTelemetry> {
        if self.state != RideState::Running {
            return Err(VelowayError::InvalidState(
                "Impossible de mettre en pause : aucune sortie en cours".to_string(),
            ));
        }
        if let Some(ref route) = self.active_route {
            if self.distance_m >= CHECKPOINT_MIN_DIST_M && self.distance_m < route.distance_m * 0.98
            {
                let _ = self.storage.set_checkpoint(&route.id, self.distance_m);
            }
        }
        self.state = RideState::Paused;
        self.auto_paused = false;
        self.idle_zero_sec = 0.0;
        self.braking_active = false;
        self.speed_mps = 0.0;
        self.slope_limiter.reset();
        self.sent_grade_pct = 0.0;
        self.last_tx_grade_pct = None;
        self.power_window_3s.clear();
        self.smoothed_vam_mph = None;
        self.video_playback_rate = 0.0;
        self.last_telemetry.state = RideState::Paused;
        self.last_telemetry.auto_paused = false;
        self.last_telemetry.speed_kmh = 0.0;
        self.last_telemetry.power_3s_w = 0.0;
        self.last_telemetry.watts_per_kg = 0.0;
        self.last_telemetry.sent_grade_pct = 0.0;
        self.last_telemetry.eta_sec = None;
        self.last_telemetry.video_playback_rate = 0.0;
        self.last_telemetry.vam_mph = None;
        self.last_telemetry.current_pause_sec = self.pending_pause_sec;
        self.last_telemetry.paused_sec = self.committed_paused_sec;
        self.last_telemetry.pause_count = self.committed_pause_count;
        Ok(self.last_telemetry.clone())
    }

    pub fn resume_ride(&mut self) -> Result<RideTelemetry> {
        if self.state != RideState::Paused {
            return Err(VelowayError::InvalidState(
                "Impossible de reprendre : la sortie n'est pas en pause".to_string(),
            ));
        }
        self.commit_pending_pause();
        self.state = RideState::Running;
        self.auto_paused = false;
        self.idle_zero_sec = 0.0;
        self.braking_active = false;
        self.ftms_initialized = false;
        self.ftms_since_last_tx_sec = 0.0;
        self.last_tx_grade_pct = None;
        self.last_tx_erg_watts = None;
        if self.workout.as_ref().is_some_and(|w| !w.is_completed()) {
            self.workout_force_erg_send = true;
        }
        self.last_telemetry.state = RideState::Running;
        self.last_telemetry.auto_paused = false;
        self.last_telemetry.paused_sec = self.committed_paused_sec;
        self.last_telemetry.pause_count = self.committed_pause_count;
        self.last_telemetry.current_pause_sec = 0.0;
        Ok(self.last_telemetry.clone())
    }

    pub fn tick(
        &mut self,
        dt_sec: f64,
        reading: &SensorReading,
    ) -> (RideTelemetry, Option<TrainerCommand>) {
        if self.state == RideState::Paused && dt_sec > 0.0 {
            if self.has_pedaled || self.elapsed_sec > 0.0 {
                self.pending_pause_sec += dt_sec;
            }
            self.power_window_3s.clear();
            self.last_telemetry.state = RideState::Paused;
            self.last_telemetry.speed_kmh = 0.0;
            self.last_telemetry.power_w = reading.power_w.max(0.0);
            self.last_telemetry.power_3s_w = 0.0;
            self.last_telemetry.watts_per_kg = 0.0;
            self.last_telemetry.cadence_rpm = reading.cadence_rpm.max(0.0);
            self.last_telemetry.heart_rate_bpm = reading.heart_rate_bpm;
            self.last_telemetry.hr_zone = reading
                .heart_rate_bpm
                .map(|bpm| heart_rate_zone(bpm, self.profile.max_hr, self.profile.resting_hr));
            self.last_telemetry.video_playback_rate = 0.0;
            self.last_telemetry.current_pause_sec = self.pending_pause_sec;
            self.last_telemetry.paused_sec = self.committed_paused_sec;
            self.last_telemetry.pause_count = self.committed_pause_count;
            return (self.last_telemetry.clone(), None);
        }

        if self.state != RideState::Running || dt_sec <= 0.0 {
            self.last_telemetry.state = self.state;
            if self.state != RideState::Running {
                self.last_telemetry.video_playback_rate = 0.0;
            }
            return (self.last_telemetry.clone(), None);
        }

        let Some(route) = self.active_route.clone() else {
            return (self.last_telemetry.clone(), None);
        };

        let is_pedaling = reading.power_w >= 5.0 || reading.cadence_rpm >= 5.0;
        if !self.has_pedaled {
            if !is_pedaling {
                self.speed_mps = 0.0;
                self.video_playback_rate = 0.0;
                self.last_telemetry.speed_kmh = 0.0;
                self.last_telemetry.power_w = reading.power_w.max(0.0);
                self.last_telemetry.cadence_rpm = reading.cadence_rpm.max(0.0);
                self.last_telemetry.heart_rate_bpm = reading.heart_rate_bpm;
                self.last_telemetry.hr_zone = reading
                    .heart_rate_bpm
                    .map(|bpm| heart_rate_zone(bpm, self.profile.max_hr, self.profile.resting_hr));
                self.last_telemetry.video_playback_rate = 0.0;
                self.last_telemetry.auto_paused = false;
                return (self.last_telemetry.clone(), None);
            }
            self.has_pedaled = true;
        }

        let before = sample_at_distance(&route.points, self.distance_m);
        let grade_before = before.as_ref().map(|s| s.grade_pct).unwrap_or(0.0);

        if self.profile.auto_pause {
            if is_pedaling {
                self.idle_zero_sec = 0.0;
                self.braking_active = false;
                if self.auto_paused {
                    self.commit_pending_pause();
                    self.auto_paused = false;
                    self.ftms_initialized = false;
                    self.ftms_since_last_tx_sec = 0.0;
                    self.last_tx_grade_pct = None;
                    self.last_tx_erg_watts = None;
                    if self.workout.as_ref().is_some_and(|w| !w.is_completed()) {
                        self.workout_force_erg_send = true;
                    }
                }
                self.speed_mps = self.physics.step_speed_mps(
                    self.speed_mps,
                    reading.power_w,
                    grade_before,
                    dt_sec,
                );
            } else if self.auto_paused {
                self.pending_pause_sec += dt_sec;
                self.speed_mps = 0.0;
                self.smoothed_vam_mph = None;
                self.video_playback_rate = 0.0;
                self.update_paused_telemetry(reading);
                return (self.last_telemetry.clone(), None);
            } else {
                self.idle_zero_sec += dt_sec;
                let brake_start_sec = if grade_before <= DOWNHILL_COAST_GRADE_PCT {
                    DOWNHILL_COAST_GRACE_SEC
                } else {
                    FLAT_BRAKE_START_SEC
                };
                if self.idle_zero_sec >= brake_start_sec {
                    self.braking_active = true;
                }
                if self.braking_active {
                    self.speed_mps = (self.speed_mps - VIRTUAL_BRAKE_DECEL_MPS2 * dt_sec).max(0.0);
                } else {
                    self.speed_mps = self.physics.step_speed_mps(
                        self.speed_mps,
                        reading.power_w,
                        grade_before,
                        dt_sec,
                    );
                }
                if self.braking_active && self.speed_mps <= AUTO_PAUSE_STOP_SPEED_MPS {
                    self.braking_active = false;
                    self.auto_paused = true;
                    self.pending_pause_sec += dt_sec;
                    self.speed_mps = 0.0;
                    self.slope_limiter.reset();
                    self.smoothed_vam_mph = None;
                    self.video_playback_rate = 0.0;
                    self.sent_grade_pct = 0.0;
                    self.last_tx_grade_pct = None;
                    self.last_telemetry.sent_grade_pct = 0.0;
                    self.update_paused_telemetry(reading);
                    return (
                        self.last_telemetry.clone(),
                        Some(TrainerCommand::SimGrade(0.0)),
                    );
                }
            }
        } else {
            if self.auto_paused {
                self.commit_pending_pause();
            }
            self.auto_paused = false;
            self.idle_zero_sec = 0.0;
            self.braking_active = false;
            self.speed_mps =
                self.physics
                    .step_speed_mps(self.speed_mps, reading.power_w, grade_before, dt_sec);
        }

        self.elapsed_sec += dt_sec;
        self.distance_m = (self.distance_m + self.speed_mps * dt_sec).min(route.distance_m);

        let mut workout_changed = false;
        if let Some(ref mut runner) = self.workout {
            if runner.tick(dt_sec) {
                workout_changed = true;
            }
        }

        let sampled = sample_at_distance(&route.points, self.distance_m);
        let grade_pct = sampled.as_ref().map(|s| s.grade_pct).unwrap_or(0.0);
        let altitude_m = sampled.as_ref().map(|s| s.alt_m).unwrap_or(0.0);
        let lat = sampled.as_ref().map(|s| s.lat).unwrap_or(0.0);
        let lon = sampled.as_ref().map(|s| s.lon).unwrap_or(0.0);
        let bearing_deg = sampled.as_ref().map(|s| s.bearing_deg).unwrap_or(0.0);
        let video_target_sec = sampled.as_ref().and_then(|s| s.video_sec);
        let local_filmed_speed = sampled
            .as_ref()
            .and_then(|s| s.local_filmed_speed_mps)
            .unwrap_or(8.0);
        let upcoming_grade_pct = compute_upcoming_grade_pct(&route, self.distance_m);

        if let Some(ref_alt) = self.last_gain_ref_alt_m {
            if altitude_m >= ref_alt + LIVE_GAIN_HYSTERESIS_M {
                self.elevation_gain_so_far_m += altitude_m - ref_alt;
                self.last_gain_ref_alt_m = Some(altitude_m);
            } else if altitude_m <= ref_alt - LIVE_GAIN_HYSTERESIS_M {
                self.last_gain_ref_alt_m = Some(altitude_m);
            }
        } else {
            self.last_gain_ref_alt_m = Some(altitude_m);
        }

        let speed_kmh = self.speed_mps * 3.6;
        if speed_kmh < STOPPED_SPEED_KMH {
            self.video_playback_rate = 0.0;
        } else {
            let raw_rate = (self.speed_mps / local_filmed_speed.max(0.5))
                .clamp(MIN_VIDEO_RATE, MAX_VIDEO_RATE);
            if self.video_playback_rate <= 0.0 {
                self.video_playback_rate = raw_rate;
            } else {
                self.video_playback_rate +=
                    PLAYBACK_RATE_EMA_ALPHA * (raw_rate - self.video_playback_rate);
            }
        }

        self.ftms_accum_sec += dt_sec;
        self.ftms_since_last_tx_sec += dt_sec;
        let active_erg_watts = self
            .workout
            .as_ref()
            .filter(|w| !w.is_completed())
            .map(|w| w.target_watts_for(self.profile.ftp_watts));

        let trainer_cmd = if let Some(watts) = active_erg_watts {
            if !self.ftms_initialized
                || self.workout_force_erg_send
                || workout_changed
                || (self.ftms_accum_sec >= FTMS_INTERVAL_SEC
                    && (self.last_tx_erg_watts != Some(watts)
                        || self.ftms_since_last_tx_sec >= FTMS_KEEPALIVE_SEC))
            {
                self.ftms_initialized = true;
                self.workout_force_erg_send = false;
                self.ftms_accum_sec = 0.0;
                self.ftms_since_last_tx_sec = 0.0;
                self.last_tx_erg_watts = Some(watts);
                self.last_tx_grade_pct = None;
                Some(TrainerCommand::ErgWatts(watts))
            } else {
                None
            }
        } else if !self.ftms_initialized {
            self.ftms_initialized = true;
            self.workout_force_erg_send = false;
            self.ftms_accum_sec = 0.0;
            self.ftms_since_last_tx_sec = 0.0;
            self.sent_grade_pct = self.slope_limiter.update(grade_pct, 1.0);
            self.last_tx_grade_pct = Some(self.sent_grade_pct);
            self.last_tx_erg_watts = None;
            Some(TrainerCommand::SimGrade(self.sent_grade_pct))
        } else if self.ftms_accum_sec >= FTMS_INTERVAL_SEC || workout_changed {
            let step_dt = self.ftms_accum_sec.max(0.1);
            self.ftms_accum_sec = 0.0;
            self.sent_grade_pct = self.slope_limiter.update(grade_pct, step_dt);
            let grade_changed = self
                .last_tx_grade_pct
                .is_none_or(|prev| (self.sent_grade_pct - prev).abs() >= FTMS_GRADE_EPSILON_PCT);
            if workout_changed || grade_changed || self.ftms_since_last_tx_sec >= FTMS_KEEPALIVE_SEC
            {
                self.ftms_since_last_tx_sec = 0.0;
                self.last_tx_grade_pct = Some(self.sent_grade_pct);
                self.last_tx_erg_watts = None;
                Some(TrainerCommand::SimGrade(self.sent_grade_pct))
            } else {
                None
            }
        } else {
            None
        };

        let power_w = reading.power_w.max(0.0);
        let cadence_rpm = reading.cadence_rpm.max(0.0);
        self.power_sum_w_s += power_w * dt_sec;
        self.speed_sum_mps_s += self.speed_mps * dt_sec;
        self.kilojoules += (power_w * dt_sec) / 1000.0;
        if power_w > self.max_power_w {
            self.max_power_w = power_w;
        }
        if cadence_rpm > 0.0 {
            self.cadence_sum_rpm_s += cadence_rpm * dt_sec;
            self.cadence_duration_s += dt_sec;
        }

        self.power_window_3s.push_back((self.elapsed_sec, power_w));
        while let Some(&(ts, _)) = self.power_window_3s.front() {
            if self.elapsed_sec - ts > POWER_WINDOW_SEC {
                self.power_window_3s.pop_front();
            } else {
                break;
            }
        }
        let power_3s_w = if self.power_window_3s.is_empty() {
            power_w
        } else {
            let sum: f64 = self.power_window_3s.iter().map(|&(_, p)| p).sum();
            sum / (self.power_window_3s.len() as f64)
        };
        let watts_per_kg = power_3s_w / self.profile.weight_kg.max(30.0);

        let hr_zone = reading.heart_rate_bpm.map(|bpm| {
            self.hr_sum_bpm_s += f64::from(bpm) * dt_sec;
            self.hr_duration_s += dt_sec;
            self.max_hr_bpm = Some(self.max_hr_bpm.map_or(bpm, |prev| prev.max(bpm)));
            let zone = heart_rate_zone(bpm, self.profile.max_hr, self.profile.resting_hr);
            let idx = usize::from(zone.saturating_sub(1)).min(4);
            self.hr_zone_sec[idx] += dt_sec;
            zone
        });

        self.sample_accum_sec += dt_sec;
        if self.sample_accum_sec >= SAMPLE_INTERVAL_SEC {
            self.sample_accum_sec -= SAMPLE_INTERVAL_SEC;
            self.samples.push(RideSample {
                elapsed_sec: self.elapsed_sec,
                distance_m: self.distance_m,
                speed_kmh,
                power_w,
                cadence_rpm,
                heart_rate_bpm: reading.heart_rate_bpm,
                grade_pct,
                altitude_m,
            });
            self.np_window_30s.push_back(power_w);
            if self.np_window_30s.len() > NP_WINDOW_SAMPLES {
                self.np_window_30s.pop_front();
            }
            if self.np_window_30s.len() == NP_WINDOW_SAMPLES {
                let avg_30s = self.np_window_30s.iter().sum::<f64>() / (NP_WINDOW_SAMPLES as f64);
                self.np_pow4_sum += avg_30s.powi(4);
                self.np_pow4_count += 1;
            }
        }

        let ghost_status = self.ghost.step(
            dt_sec,
            self.elapsed_sec,
            self.distance_m,
            &route.points,
            &self.physics,
        );

        let (current_pano_url, next_pano_urls) =
            self.resolve_panoramas(&route, self.distance_m, sampled.as_ref());

        let remaining_m = (route.distance_m - self.distance_m).max(0.0);
        let remaining_elevation_gain_m = self.remaining_gain_at(self.distance_m);
        if grade_pct >= VAM_CLIMB_START_GRADE_PCT && self.speed_mps >= VAM_MIN_SPEED_MPS {
            let instant_vam =
                (self.speed_mps * (grade_pct / 100.0) * 3600.0).clamp(0.0, VAM_MAX_MPH);
            let smoothed = match self.smoothed_vam_mph {
                Some(prev) => prev + VAM_EMA_ALPHA * (instant_vam - prev),
                None => instant_vam,
            };
            self.smoothed_vam_mph = Some(smoothed);
        } else if grade_pct < VAM_CLIMB_CLEAR_GRADE_PCT || self.speed_mps < VAM_MIN_SPEED_MPS {
            self.smoothed_vam_mph = None;
        } else if let Some(prev) = self.smoothed_vam_mph {
            let instant_vam =
                (self.speed_mps * (grade_pct / 100.0) * 3600.0).clamp(0.0, VAM_MAX_MPH);
            self.smoothed_vam_mph = Some(prev + VAM_EMA_ALPHA * (instant_vam - prev));
        }
        let vam_mph = self.smoothed_vam_mph.map(f64::round);
        let progress_pct = if route.distance_m > 0.0 {
            ((self.distance_m / route.distance_m) * 100.0).clamp(0.0, 100.0)
        } else {
            100.0
        };

        if route.distance_m > 0.0 && self.distance_m >= route.distance_m {
            self.state = RideState::Finished;
            self.video_playback_rate = 0.0;
        }

        let avg_speed_mps = if self.elapsed_sec > 0.0 {
            self.speed_sum_mps_s / self.elapsed_sec
        } else {
            0.0
        };
        let avg_speed_kmh = avg_speed_mps * 3.6;
        let avg_power_w = if self.elapsed_sec > 0.0 {
            self.power_sum_w_s / self.elapsed_sec
        } else {
            0.0
        };
        let avg_hr_bpm = if self.hr_duration_s > 0.0 {
            Some(self.hr_sum_bpm_s / self.hr_duration_s)
        } else {
            None
        };
        let eta_speed_mps = if self.speed_mps > 1.0 {
            self.speed_mps
        } else {
            avg_speed_mps
        };
        let eta_sec = if remaining_m <= 0.0 {
            Some(0.0)
        } else if eta_speed_mps > 1.0 {
            Some(remaining_m / eta_speed_mps)
        } else {
            None
        };
        let workout_snapshot = self
            .workout
            .as_ref()
            .map(|runner| runner.snapshot(self.profile.ftp_watts));

        let telemetry = RideTelemetry {
            state: self.state,
            route_id: Some(route.id),
            elapsed_sec: self.elapsed_sec,
            distance_m: self.distance_m,
            remaining_m,
            progress_pct,
            speed_kmh,
            power_w,
            cadence_rpm,
            heart_rate_bpm: reading.heart_rate_bpm,
            hr_zone,
            grade_pct,
            sent_grade_pct: self.sent_grade_pct,
            altitude_m,
            elevation_gain_so_far_m: self.elevation_gain_so_far_m,
            lat,
            lon,
            bearing_deg,
            video_target_sec,
            video_playback_rate: self.video_playback_rate,
            current_pano_url,
            next_pano_urls,
            ghost_distance_m: ghost_status.ghost_distance_m,
            ghost_delta_sec: ghost_status.ghost_delta_sec,
            avg_speed_kmh,
            avg_power_w,
            avg_hr_bpm,
            max_hr_bpm: self.max_hr_bpm,
            power_3s_w,
            watts_per_kg,
            upcoming_grade_pct,
            eta_sec,
            kilojoules: self.kilojoules,
            auto_paused: self.auto_paused,
            workout: workout_snapshot,
            vam_mph,
            remaining_elevation_gain_m,
            paused_sec: self.committed_paused_sec,
            current_pause_sec: 0.0,
            pause_count: self.committed_pause_count,
        };

        self.last_telemetry = telemetry.clone();
        (telemetry, trainer_cmd)
    }

    pub fn finish_ride(&mut self) -> Result<RideRecord> {
        let route = self.active_route.as_ref().ok_or_else(|| {
            VelowayError::InvalidState("Aucune sortie active à terminer".to_string())
        })?;

        let avg_speed_kmh = if self.elapsed_sec > 0.0 {
            (self.speed_sum_mps_s / self.elapsed_sec) * 3.6
        } else {
            0.0
        };
        let avg_power_w = if self.elapsed_sec > 0.0 {
            self.power_sum_w_s / self.elapsed_sec
        } else {
            0.0
        };
        let normalized_power_w = if self.np_pow4_count > 0 {
            (self.np_pow4_sum / (self.np_pow4_count as f64)).powf(0.25)
        } else {
            avg_power_w
        };
        let avg_cadence_rpm = if self.cadence_duration_s > 0.0 {
            self.cadence_sum_rpm_s / self.cadence_duration_s
        } else {
            0.0
        };
        let avg_hr_bpm = if self.hr_duration_s > 0.0 {
            Some(self.hr_sum_bpm_s / self.hr_duration_s)
        } else {
            None
        };

        let ridden_m = (self.distance_m - self.start_distance_m).max(0.0);
        let completion_threshold = (route.distance_m * 0.98).max(1.0);
        let full_ride_eligible = self.start_distance_m < FULL_RIDE_PB_START_LIMIT_M;
        let current_completed = full_ride_eligible && self.distance_m >= completion_threshold;
        let previous_best_sec = self.previous_best.as_ref().map(|b| b.duration_sec);

        let is_personal_best = if self.elapsed_sec <= 0.0 || !current_completed {
            false
        } else if let Some(ref prev) = self.previous_best {
            self.elapsed_sec < prev.duration_sec
        } else {
            true
        };

        let mut samples = self.samples.clone();
        if samples.is_empty() && self.elapsed_sec > 0.0 {
            samples.push(RideSample {
                elapsed_sec: self.elapsed_sec,
                distance_m: self.distance_m,
                speed_kmh: self.speed_mps * 3.6,
                power_w: self.last_telemetry.power_w,
                cadence_rpm: self.last_telemetry.cadence_rpm,
                heart_rate_bpm: self.last_telemetry.heart_rate_bpm,
                grade_pct: self.last_telemetry.grade_pct,
                altitude_m: self.last_telemetry.altitude_m,
            });
        }

        let workout_name = self.workout.as_ref().map(|w| w.workout_name().to_string());
        let route_id = route.id.clone();

        let record = RideRecord {
            id: Uuid::new_v4().to_string(),
            route_id: route_id.clone(),
            route_name: route.name.clone(),
            started_at_iso: self.started_at_iso.clone(),
            duration_sec: self.elapsed_sec,
            distance_m: ridden_m,
            elevation_gain_m: self.elevation_gain_so_far_m,
            avg_speed_kmh,
            avg_power_w,
            max_power_w: self.max_power_w,
            avg_hr_bpm,
            max_hr_bpm: self.max_hr_bpm,
            is_personal_best,
            previous_best_sec,
            samples,
            normalized_power_w,
            kilojoules: self.kilojoules,
            avg_cadence_rpm,
            hr_zone_sec: self.hr_zone_sec,
            workout_name,
            paused_sec: self.committed_paused_sec,
            pause_count: self.committed_pause_count,
        };

        self.storage.append_ride(record.clone())?;

        if self.distance_m >= completion_threshold {
            let _ = self.storage.clear_checkpoint(&route_id);
        } else if self.distance_m >= CHECKPOINT_MIN_DIST_M {
            let _ = self.storage.set_checkpoint(&route_id, self.distance_m);
        }

        self.active_route = None;
        self.workout = None;
        self.samples.clear();
        self.state = RideState::Idle;
        self.remaining_gain_by_point.clear();
        self.smoothed_vam_mph = None;
        self.auto_paused = false;
        self.idle_zero_sec = 0.0;
        self.braking_active = false;
        self.committed_paused_sec = 0.0;
        self.committed_pause_count = 0;
        self.pending_pause_sec = 0.0;
        self.video_playback_rate = 0.0;
        self.last_telemetry.state = RideState::Finished;
        self.last_telemetry.auto_paused = false;
        self.last_telemetry.video_playback_rate = 0.0;
        self.last_telemetry.workout = None;
        self.last_telemetry.vam_mph = None;
        self.last_telemetry.paused_sec = record.paused_sec;
        self.last_telemetry.current_pause_sec = 0.0;
        self.last_telemetry.pause_count = record.pause_count;

        Ok(record)
    }

    fn resolve_panoramas(
        &self,
        route: &RouteManifest,
        dist_m: f64,
        sampled: Option<&crate::route::SampledPoint>,
    ) -> (Option<String>, Vec<String>) {
        if route.visual_mode == VisualMode::StreetView
            && self.profile.street_view_provider == StreetViewProvider::Google
            && !self.profile.google_street_view_api_key.trim().is_empty()
        {
            let key = self.profile.google_street_view_api_key.trim();
            let current = sampled.map(|s| google_street_view_url(s.lat, s.lon, s.bearing_deg, key));
            let mut next = Vec::with_capacity(3);
            for step in 1..=3 {
                let ahead_dist = (dist_m + (step as f64) * 60.0).min(route.distance_m);
                if let Some(ahead) = sample_at_distance(&route.points, ahead_dist) {
                    next.push(google_street_view_url(
                        ahead.lat,
                        ahead.lon,
                        ahead.bearing_deg,
                        key,
                    ));
                }
            }
            return (current, next);
        }

        match sampled {
            Some(s) => (s.current_pano_url.clone(), s.next_pano_urls.clone()),
            None => (None, Vec::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::ensure_demo_routes;
    use crate::elevation::assign_slope_weighted_video_times;
    use tempfile::tempdir;

    #[test]
    fn full_simulated_ride_lifecycle_and_personal_best() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());
        ensure_demo_routes(&library).expect("seed demos");

        let mut alpe = library
            .load_manifest("alpe-dhuez-21-virages")
            .expect("load alpe");
        assign_slope_weighted_video_times(&mut alpe.points, 3600.0);
        library.save_manifest(&alpe).expect("save with video times");

        let mut engine = RideEngine::new(storage.clone(), library.clone()).expect("engine");
        let started = engine
            .start_ride(
                "alpe-dhuez-21-virages",
                GhostConfig::Pacer {
                    target_watts: 200.0,
                },
            )
            .expect("start ride");
        assert_eq!(started.state, RideState::Running);

        let reading = SensorReading {
            power_w: 260.0,
            cadence_rpm: 86.0,
            heart_rate_bpm: Some(158),
            trainer_speed_kmh: 0.0,
        };

        let mut ftms_updates = 0usize;
        for _ in 0..50 {
            let (_tel, ftms) = engine.tick(0.1, &reading);
            if ftms.is_some() {
                ftms_updates += 1;
            }
        }
        assert!(ftms_updates >= 5);

        let paused = engine.pause_ride().expect("pause");
        assert_eq!(paused.state, RideState::Paused);
        assert_eq!(paused.video_playback_rate, 0.0);
        let dist_at_pause = paused.distance_m;

        let (still_paused, ftms_none) = engine.tick(0.1, &reading);
        assert_eq!(still_paused.distance_m, dist_at_pause);
        assert!(ftms_none.is_none());

        let resumed = engine.resume_ride().expect("resume");
        assert_eq!(resumed.state, RideState::Running);

        for _ in 0..50 {
            let _ = engine.tick(0.1, &reading);
        }

        let tel = engine.telemetry();
        assert!(tel.distance_m > dist_at_pause);
        assert!(tel.speed_kmh > 8.0);
        assert!(tel.video_playback_rate >= 0.25 && tel.video_playback_rate <= 2.5);
        assert!(tel.ghost_distance_m.is_some());
        assert!(tel.hr_zone.is_some());

        let record = engine.finish_ride().expect("finish ride");
        assert!(!record.is_personal_best);
        assert!(record.previous_best_sec.is_none());
        assert!(record.samples.len() >= 9);
        assert!(record.avg_power_w > 250.0);

        let history = storage.load_history().expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, record.id);

        let short_points: Vec<RoutePoint> = (0..=4)
            .map(|i| RoutePoint {
                dist_m: f64::from(i) * 25.0,
                lat: 45.0 + f64::from(i) * 0.0002,
                lon: 6.0,
                alt_m: 100.0,
                grade_pct: 0.0,
                bearing_deg: 0.0,
                video_sec: Some(f64::from(i) * 3.0),
                pano_url: None,
            })
            .collect();
        let short_manifest = RouteManifest {
            id: "short-pb-route".to_string(),
            name: "Short PB Route".to_string(),
            region: "Loire".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 100.0,
            elevation_gain_m: 0.0,
            max_grade_pct: 0.0,
            avg_grade_pct: 0.0,
            difficulty: crate::types::Difficulty::Plat,
            video_file: None,
            video_url: None,
            thumbnail_file: None,
            thumbnail_url: None,
            points: short_points,
        };
        library.save_manifest(&short_manifest).expect("save short");

        let _ = engine
            .start_ride("short-pb-route", GhostConfig::PersonalBest)
            .expect("first completed ride");
        while engine.state() == RideState::Running {
            let _ = engine.tick(0.1, &reading);
        }
        let first_complete = engine.finish_ride().expect("finish first complete");
        assert!(first_complete.is_personal_best);
        assert!(first_complete.previous_best_sec.is_none());

        let _ = engine
            .start_ride("short-pb-route", GhostConfig::PersonalBest)
            .expect("second completed ride");
        let stronger = SensorReading {
            power_w: 360.0,
            cadence_rpm: 92.0,
            heart_rate_bpm: Some(168),
            trainer_speed_kmh: 0.0,
        };
        while engine.state() == RideState::Running {
            let _ = engine.tick(0.1, &stronger);
        }
        let second = engine.finish_ride().expect("finish second");
        assert!(second.is_personal_best);
        assert!(second.previous_best_sec.is_some());
        assert!(second.duration_sec < first_complete.duration_sec);
    }

    #[test]
    fn apply_panoramas_updates_active_ride_and_telemetry_live() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());
        ensure_demo_routes(&library).expect("seed demos");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        assert!(engine.active_route_context().is_none());

        let started = engine
            .start_ride("col-du-galibier-lautaret", GhostConfig::None)
            .expect("start");
        assert!(started.current_pano_url.is_none());

        let (route_id, mode, dist_m, pts) = engine.active_route_context().expect("active context");
        assert_eq!(route_id, "col-du-galibier-lautaret");
        assert_eq!(mode, VisualMode::StreetView);
        assert_eq!(dist_m, 0.0);
        assert!(pts.len() > 5);

        engine.apply_panoramas(
            &route_id,
            &[
                (0, "https://panoramax.ign.fr/p0.jpg".to_string()),
                (3, "https://panoramax.ign.fr/p3.jpg".to_string()),
            ],
        );

        let updated = engine.telemetry();
        assert_eq!(
            updated.current_pano_url.as_deref(),
            Some("https://panoramax.ign.fr/p0.jpg")
        );
        assert_eq!(
            updated.next_pano_urls,
            vec!["https://panoramax.ign.fr/p3.jpg".to_string()]
        );
    }

    #[test]
    fn workout_erg_mode_auto_pause_checkpoints_and_metrics() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());
        ensure_demo_routes(&library).expect("seed demos");

        let mut engine = RideEngine::new(storage.clone(), library).expect("engine");
        let started = engine
            .start_ride_with_options(
                "alpe-dhuez-21-virages",
                GhostConfig::None,
                1500.0,
                Some("endurance-30"),
            )
            .expect("start with options");
        assert!((started.distance_m - 1500.0).abs() < 1e-6);
        assert!(started.workout.is_some());
        assert_eq!(started.workout.as_ref().map(|w| w.target_watts), Some(110));

        let pedaling = SensorReading {
            power_w: 225.0,
            cadence_rpm: 85.0,
            heart_rate_bpm: Some(150),
            trainer_speed_kmh: 0.0,
        };
        let (first_tel, first_cmd) = engine.tick(0.5, &pedaling);
        assert_eq!(first_cmd, Some(TrainerCommand::ErgWatts(110)));
        assert!(first_tel.power_3s_w > 200.0);
        assert!(first_tel.watts_per_kg > 2.5);
        assert!(first_tel.kilojoules > 0.0);

        let biased = engine.set_workout_bias(110.0).expect("bias");
        assert_eq!(biased.workout.as_ref().map(|w| w.target_watts), Some(121));
        let (_tel_b, cmd_b) = engine.tick(0.5, &pedaling);
        assert_eq!(cmd_b, Some(TrainerCommand::ErgWatts(121)));

        let skipped = engine.skip_workout_block().expect("skip");
        assert_eq!(skipped.workout.as_ref().map(|w| w.block_index), Some(1));
        let (_tel_s, cmd_s) = engine.tick(0.5, &pedaling);
        assert_eq!(cmd_s, Some(TrainerCommand::ErgWatts(150)));

        for _ in 0..35 {
            let _ = engine.tick(1.0, &pedaling);
        }
        let elapsed_before_idle = engine.telemetry().elapsed_sec;
        let dist_before_idle = engine.telemetry().distance_m;

        let idle = SensorReading::default();
        let mut saw_zero_grade = false;
        for _ in 0..6 {
            let (_tel, cmd) = engine.tick(1.0, &idle);
            if cmd == Some(TrainerCommand::SimGrade(0.0)) {
                saw_zero_grade = true;
            }
        }
        assert!(saw_zero_grade);
        assert!(engine.telemetry().auto_paused);
        let elapsed_at_autopause = engine.telemetry().elapsed_sec;
        let dist_at_autopause = engine.telemetry().distance_m;
        assert!(elapsed_at_autopause >= elapsed_before_idle);
        assert!(dist_at_autopause >= dist_before_idle);

        let (still_idle, cmd_idle) = engine.tick(1.0, &idle);
        assert!(still_idle.auto_paused);
        assert!(cmd_idle.is_none());
        assert!((still_idle.elapsed_sec - elapsed_at_autopause).abs() < 1e-6);

        let (resumed_tel, resumed_cmd) = engine.tick(0.5, &pedaling);
        assert!(!resumed_tel.auto_paused);
        assert_eq!(resumed_cmd, Some(TrainerCommand::ErgWatts(150)));

        let record = engine.finish_ride().expect("finish");
        assert!(!record.is_personal_best);
        assert!(record.distance_m < dist_at_autopause);
        assert!(record.normalized_power_w > 200.0);
        assert!(record.kilojoules > 5.0);
        assert!((record.avg_cadence_rpm - 85.0).abs() < 1.0);
        assert_eq!(record.workout_name.as_deref(), Some("Endurance douce"));
        assert!(record.hr_zone_sec.iter().sum::<f64>() > 30.0);

        let checkpoints = storage.load_checkpoints().expect("checkpoints");
        assert!(checkpoints
            .get("alpe-dhuez-21-virages")
            .is_some_and(|&d| d > 1500.0));
    }

    #[test]
    fn steep_climb_populates_vam_and_remaining_gain_decreases_to_zero() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());

        let points: Vec<RoutePoint> = (0..=10)
            .map(|i| {
                let dist_m = f64::from(i) * 50.0;
                let alt_m = 500.0 + f64::from(i) * 4.0;
                RoutePoint {
                    dist_m,
                    lat: 45.0 + f64::from(i) * 0.0004,
                    lon: 6.0,
                    alt_m,
                    grade_pct: 8.0,
                    bearing_deg: 0.0,
                    video_sec: None,
                    pano_url: None,
                }
            })
            .collect();

        let manifest = RouteManifest {
            id: "steep-vam-climb".to_string(),
            name: "Steep VAM Climb".to_string(),
            region: "Isère".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::StreetView,
            distance_m: 500.0,
            elevation_gain_m: 40.0,
            max_grade_pct: 8.0,
            avg_grade_pct: 8.0,
            difficulty: crate::types::Difficulty::Montagne,
            video_file: None,
            video_url: None,
            thumbnail_file: None,
            thumbnail_url: None,
            points,
        };
        library.save_manifest(&manifest).expect("save climb");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let started = engine
            .start_ride("steep-vam-climb", GhostConfig::None)
            .expect("start climb");
        assert_eq!(started.vam_mph, None);
        assert!((started.remaining_elevation_gain_m - 40.0).abs() < 1e-6);

        let climbing = SensorReading {
            power_w: 320.0,
            cadence_rpm: 86.0,
            heart_rate_bpm: Some(162),
            trainer_speed_kmh: 0.0,
        };

        let mut prev_remaining = started.remaining_elevation_gain_m;
        let mut saw_vam = false;
        for _ in 0..300 {
            let (tel, _) = engine.tick(0.5, &climbing);
            assert!(tel.remaining_elevation_gain_m <= prev_remaining + 1e-6);
            prev_remaining = tel.remaining_elevation_gain_m;
            if let Some(vam) = tel.vam_mph {
                if vam > 400.0 {
                    saw_vam = true;
                }
            }
            if tel.state == RideState::Finished {
                break;
            }
        }

        let final_tel = engine.telemetry();
        assert!(saw_vam);
        assert_eq!(final_tel.state, RideState::Finished);
        assert!(final_tel.remaining_elevation_gain_m.abs() < 1e-6);
    }

    #[test]
    fn mid_ride_auto_pause_is_counted_when_pedaling_resumes() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());
        ensure_demo_routes(&library).expect("seed demos");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let _ = engine
            .start_ride("alpe-dhuez-21-virages", GhostConfig::None)
            .expect("start ride");

        let pedaling = SensorReading {
            power_w: 220.0,
            cadence_rpm: 85.0,
            heart_rate_bpm: Some(145),
            trainer_speed_kmh: 0.0,
        };
        let idle = SensorReading::default();

        for _ in 0..5 {
            let _ = engine.tick(1.0, &pedaling);
        }

        let (t1, _) = engine.tick(1.0, &idle);
        assert!(!t1.auto_paused);
        let (t2, cmd2) = engine.tick(1.0, &idle);
        assert!(t2.auto_paused);
        assert_eq!(cmd2, Some(TrainerCommand::SimGrade(0.0)));
        assert!((t2.current_pause_sec - 1.0).abs() < 1e-6);
        assert_eq!(t2.pause_count, 0);

        for _ in 0..4 {
            let (t_idle, _) = engine.tick(1.0, &idle);
            assert!(t_idle.auto_paused);
        }
        let paused_tel = engine.telemetry();
        assert!((paused_tel.current_pause_sec - 5.0).abs() < 1e-6);
        assert!((paused_tel.paused_sec - 0.0).abs() < 1e-6);
        assert_eq!(paused_tel.pause_count, 0);

        let (resumed, _) = engine.tick(1.0, &pedaling);
        assert!(!resumed.auto_paused);
        assert!((resumed.current_pause_sec - 0.0).abs() < 1e-6);
        assert!((resumed.paused_sec - 5.0).abs() < 1e-6);
        assert_eq!(resumed.pause_count, 1);

        for _ in 0..4 {
            let _ = engine.tick(1.0, &pedaling);
        }

        let record = engine.finish_ride().expect("finish ride");
        assert!((record.paused_sec - 5.0).abs() < 1e-6);
        assert_eq!(record.pause_count, 1);
    }

    #[test]
    fn trailing_auto_pause_before_finish_is_not_counted() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());
        ensure_demo_routes(&library).expect("seed demos");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let _ = engine
            .start_ride("alpe-dhuez-21-virages", GhostConfig::None)
            .expect("start ride");

        let pedaling = SensorReading {
            power_w: 230.0,
            cadence_rpm: 88.0,
            heart_rate_bpm: Some(150),
            trainer_speed_kmh: 0.0,
        };
        let idle = SensorReading::default();

        for _ in 0..8 {
            let _ = engine.tick(1.0, &pedaling);
        }
        for _ in 0..9 {
            let _ = engine.tick(1.0, &idle);
        }

        let tel = engine.telemetry();
        assert!(tel.auto_paused);
        assert!((tel.current_pause_sec - 8.0).abs() < 1e-6);
        assert!((tel.paused_sec - 0.0).abs() < 1e-6);
        assert_eq!(tel.pause_count, 0);

        let record = engine.finish_ride().expect("finish ride");
        assert!((record.paused_sec - 0.0).abs() < 1e-6);
        assert_eq!(record.pause_count, 0);
    }

    #[test]
    fn combined_mid_ride_pause_and_trailing_pause_counts_only_mid_ride_pause() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());
        ensure_demo_routes(&library).expect("seed demos");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let _ = engine
            .start_ride("alpe-dhuez-21-virages", GhostConfig::None)
            .expect("start ride");

        let pedaling = SensorReading {
            power_w: 240.0,
            cadence_rpm: 86.0,
            heart_rate_bpm: Some(152),
            trainer_speed_kmh: 0.0,
        };
        let idle = SensorReading::default();

        for _ in 0..6 {
            let _ = engine.tick(1.0, &pedaling);
        }

        for _ in 0..5 {
            let _ = engine.tick(1.0, &idle);
        }
        assert!(engine.telemetry().auto_paused);
        assert!((engine.telemetry().current_pause_sec - 4.0).abs() < 1e-6);

        let (resumed, _) = engine.tick(1.0, &pedaling);
        assert!(!resumed.auto_paused);
        assert!((resumed.paused_sec - 4.0).abs() < 1e-6);
        assert_eq!(resumed.pause_count, 1);

        for _ in 0..5 {
            let _ = engine.tick(1.0, &pedaling);
        }

        for _ in 0..4 {
            let _ = engine.tick(1.0, &idle);
        }
        assert!(engine.telemetry().auto_paused);
        assert!((engine.telemetry().current_pause_sec - 3.0).abs() < 1e-6);

        let paused = engine.pause_ride().expect("manual pause after auto-pause");
        assert_eq!(paused.state, RideState::Paused);
        assert!((paused.current_pause_sec - 3.0).abs() < 1e-6);

        for _ in 0..4 {
            let (p_tel, cmd) = engine.tick(1.0, &idle);
            assert_eq!(p_tel.state, RideState::Paused);
            assert!(cmd.is_none());
        }
        assert!((engine.telemetry().current_pause_sec - 7.0).abs() < 1e-6);

        let record = engine.finish_ride().expect("finish ride");
        assert!((record.paused_sec - 4.0).abs() < 1e-6);
        assert_eq!(record.pause_count, 1);
    }

    #[test]
    fn waiting_at_start_line_with_zero_power_never_advances_even_downhill() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());

        let points: Vec<RoutePoint> = (0..=10)
            .map(|i| {
                let dist_m = f64::from(i) * 50.0;
                let alt_m = 800.0 - f64::from(i) * 3.0;
                RoutePoint {
                    dist_m,
                    lat: 45.0 + f64::from(i) * 0.0004,
                    lon: 6.0,
                    alt_m,
                    grade_pct: -6.0,
                    bearing_deg: 0.0,
                    video_sec: Some(f64::from(i) * 6.0),
                    pano_url: None,
                }
            })
            .collect();

        let manifest = RouteManifest {
            id: "downhill-start".to_string(),
            name: "Downhill Start".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 500.0,
            elevation_gain_m: 0.0,
            max_grade_pct: -6.0,
            avg_grade_pct: -6.0,
            difficulty: crate::types::Difficulty::Plat,
            video_file: None,
            video_url: None,
            thumbnail_file: None,
            thumbnail_url: None,
            points,
        };
        library.save_manifest(&manifest).expect("save downhill");

        let mut profile = storage.load_profile().expect("load profile");
        profile.auto_pause = false;
        storage.save_profile(&profile).expect("save profile");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let _ = engine
            .start_ride("downhill-start", GhostConfig::None)
            .expect("start ride");

        let zero_reading = SensorReading {
            power_w: 0.0,
            cadence_rpm: 0.0,
            heart_rate_bpm: Some(74),
            trainer_speed_kmh: 0.0,
        };

        for _ in 0..50 {
            let (tel, cmd) = engine.tick(0.2, &zero_reading);
            assert_eq!(tel.distance_m, 0.0);
            assert_eq!(tel.elapsed_sec, 0.0);
            assert_eq!(tel.speed_kmh, 0.0);
            assert_eq!(tel.video_playback_rate, 0.0);
            assert_eq!(tel.heart_rate_bpm, Some(74));
            assert!(tel.hr_zone.is_some());
            assert!(cmd.is_none());
        }

        let pedaling = SensorReading {
            power_w: 150.0,
            cadence_rpm: 80.0,
            heart_rate_bpm: Some(125),
            trainer_speed_kmh: 0.0,
        };

        for _ in 0..20 {
            let _ = engine.tick(0.2, &pedaling);
        }

        let active_tel = engine.telemetry();
        assert!(active_tel.distance_m > 0.0);
        assert!(active_tel.elapsed_sec > 0.0);
        assert!(active_tel.speed_kmh > 0.0);
        assert!(active_tel.video_playback_rate > 0.0);
    }

    #[test]
    fn downhill_coasting_does_not_snap_to_pause_immediately_and_brakes_smoothly() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());

        let points: Vec<RoutePoint> = (0..=60)
            .map(|i| {
                let dist_m = f64::from(i) * 50.0;
                let alt_m = 1000.0 - dist_m * 0.05;
                RoutePoint {
                    dist_m,
                    lat: 45.0 + f64::from(i) * 0.0004,
                    lon: 6.0,
                    alt_m,
                    grade_pct: -5.0,
                    bearing_deg: 0.0,
                    video_sec: Some(f64::from(i) * 5.0),
                    pano_url: None,
                }
            })
            .collect();

        let manifest = RouteManifest {
            id: "downhill-coast-test".to_string(),
            name: "Downhill Coast Test".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 3000.0,
            elevation_gain_m: 0.0,
            max_grade_pct: -5.0,
            avg_grade_pct: -5.0,
            difficulty: crate::types::Difficulty::Plat,
            video_file: None,
            video_url: None,
            thumbnail_file: None,
            thumbnail_url: None,
            points,
        };
        library.save_manifest(&manifest).expect("save downhill");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let _ = engine
            .start_ride("downhill-coast-test", GhostConfig::None)
            .expect("start ride");

        let pedaling = SensorReading {
            power_w: 220.0,
            cadence_rpm: 86.0,
            heart_rate_bpm: Some(140),
            trainer_speed_kmh: 0.0,
        };
        for _ in 0..120 {
            let _ = engine.tick(0.1, &pedaling);
        }
        let mut prev_speed_kmh = engine.telemetry().speed_kmh;
        assert!(prev_speed_kmh > 25.0);

        let idle = SensorReading::default();
        for _ in 0..35 {
            let (tel, _) = engine.tick(0.1, &idle);
            assert!(!tel.auto_paused);
            assert!((tel.speed_kmh - prev_speed_kmh).abs() <= 5.0);
            prev_speed_kmh = tel.speed_kmh;
        }
        assert!(prev_speed_kmh > 20.0);

        let mut saw_zero_grade = false;
        let mut paused = false;
        for _ in 0..150 {
            let (tel, cmd) = engine.tick(0.1, &idle);
            assert!(
                (tel.speed_kmh - prev_speed_kmh).abs() <= 5.0,
                "abrupt speed jump from {prev_speed_kmh} to {}",
                tel.speed_kmh
            );
            prev_speed_kmh = tel.speed_kmh;
            if cmd == Some(TrainerCommand::SimGrade(0.0)) {
                saw_zero_grade = true;
            }
            if tel.auto_paused {
                paused = true;
                assert_eq!(tel.speed_kmh, 0.0);
                break;
            }
        }
        assert!(paused);
        assert!(saw_zero_grade);
        assert_eq!(engine.telemetry().speed_kmh, 0.0);
    }

    #[test]
    fn descent_to_flat_transition_after_coasting_brakes_smoothly_without_snap() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());

        let mut alt_m = 500.0;
        let points: Vec<RoutePoint> = (0..=80)
            .map(|i| {
                let dist_m = f64::from(i) * 50.0;
                let grade_pct = if dist_m < 1000.0 { -3.0 } else { 0.0 };
                if i > 0 {
                    let prev_grade = if f64::from(i - 1) * 50.0 < 1000.0 {
                        -3.0
                    } else {
                        0.0
                    };
                    alt_m += 50.0 * (prev_grade / 100.0);
                }
                RoutePoint {
                    dist_m,
                    lat: 45.0 + f64::from(i) * 0.0004,
                    lon: 6.0,
                    alt_m,
                    grade_pct,
                    bearing_deg: 0.0,
                    video_sec: Some(f64::from(i) * 5.0),
                    pano_url: None,
                }
            })
            .collect();

        let manifest = RouteManifest {
            id: "descent-to-flat-test".to_string(),
            name: "Descent To Flat Test".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 4000.0,
            elevation_gain_m: 0.0,
            max_grade_pct: 0.0,
            avg_grade_pct: -0.75,
            difficulty: crate::types::Difficulty::Plat,
            video_file: None,
            video_url: None,
            thumbnail_file: None,
            thumbnail_url: None,
            points,
        };
        library.save_manifest(&manifest).expect("save route");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let _ = engine
            .start_ride("descent-to-flat-test", GhostConfig::None)
            .expect("start ride");

        let pedaling = SensorReading {
            power_w: 320.0,
            cadence_rpm: 95.0,
            heart_rate_bpm: Some(150),
            trainer_speed_kmh: 0.0,
        };
        while engine.telemetry().distance_m < 930.0 {
            let _ = engine.tick(0.1, &pedaling);
        }
        let mut prev_speed_kmh = engine.telemetry().speed_kmh;
        assert!(prev_speed_kmh > 45.0);

        let idle = SensorReading::default();
        let mut downhill_coast_sec = 0.0;
        let mut crossed_to_flat = false;
        let mut saw_braking_after_flat = false;
        let mut saw_zero_grade = false;
        let mut paused = false;

        for tick_idx in 0..300 {
            let (tel, cmd) = engine.tick(0.1, &idle);
            let drop_kmh = prev_speed_kmh - tel.speed_kmh;
            assert!(
                drop_kmh <= 3.0,
                "tick {tick_idx}: abrupt speed drop from {prev_speed_kmh} to {} km/h",
                tel.speed_kmh
            );
            prev_speed_kmh = tel.speed_kmh;
            if !crossed_to_flat && tel.grade_pct > DOWNHILL_COAST_GRADE_PCT {
                crossed_to_flat = true;
                assert!(downhill_coast_sec >= 2.2);
                assert!(!tel.auto_paused);
                assert!(tel.speed_kmh > 30.0);
            } else if !crossed_to_flat {
                downhill_coast_sec += 0.1;
                assert!(!tel.auto_paused);
            } else if !tel.auto_paused && tel.speed_kmh > 5.0 {
                saw_braking_after_flat = true;
            }
            if cmd == Some(TrainerCommand::SimGrade(0.0)) {
                saw_zero_grade = true;
            }
            if tel.auto_paused {
                paused = true;
                assert_eq!(tel.speed_kmh, 0.0);
                break;
            }
        }

        assert!(crossed_to_flat);
        assert!(saw_braking_after_flat);
        assert!(paused);
        assert!(saw_zero_grade);
    }

    #[test]
    fn steep_downhill_high_speed_coasts_grace_then_brakes_smoothly_to_pause() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());

        let points: Vec<RoutePoint> = (0..=100)
            .map(|i| {
                let dist_m = f64::from(i) * 50.0;
                let alt_m = 2000.0 - dist_m * 0.12;
                RoutePoint {
                    dist_m,
                    lat: 45.0 + f64::from(i) * 0.0004,
                    lon: 6.0,
                    alt_m,
                    grade_pct: -12.0,
                    bearing_deg: 0.0,
                    video_sec: Some(f64::from(i) * 4.0),
                    pano_url: None,
                }
            })
            .collect();

        let manifest = RouteManifest {
            id: "steep-downhill-test".to_string(),
            name: "Steep Downhill Test".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 5000.0,
            elevation_gain_m: 0.0,
            max_grade_pct: -12.0,
            avg_grade_pct: -12.0,
            difficulty: crate::types::Difficulty::Montagne,
            video_file: None,
            video_url: None,
            thumbnail_file: None,
            thumbnail_url: None,
            points,
        };
        library
            .save_manifest(&manifest)
            .expect("save steep downhill");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let _ = engine
            .start_ride("steep-downhill-test", GhostConfig::None)
            .expect("start ride");

        let pedaling = SensorReading {
            power_w: 300.0,
            cadence_rpm: 95.0,
            heart_rate_bpm: Some(150),
            trainer_speed_kmh: 0.0,
        };
        for _ in 0..200 {
            let _ = engine.tick(0.1, &pedaling);
        }
        let mut prev_speed_kmh = engine.telemetry().speed_kmh;
        assert!(prev_speed_kmh >= 65.0);

        let idle = SensorReading::default();
        for _ in 0..35 {
            let (tel, _) = engine.tick(0.1, &idle);
            assert!(!tel.auto_paused);
            assert!(prev_speed_kmh - tel.speed_kmh <= 3.0);
            prev_speed_kmh = tel.speed_kmh;
        }
        assert!(prev_speed_kmh >= 60.0);

        let mut saw_zero_grade = false;
        let mut paused = false;
        for tick_idx in 0..200 {
            let (tel, cmd) = engine.tick(0.1, &idle);
            let drop_kmh = prev_speed_kmh - tel.speed_kmh;
            assert!(
                drop_kmh <= 3.0,
                "tick {tick_idx}: abrupt speed drop from {prev_speed_kmh} to {} km/h",
                tel.speed_kmh
            );
            prev_speed_kmh = tel.speed_kmh;
            if cmd == Some(TrainerCommand::SimGrade(0.0)) {
                saw_zero_grade = true;
            }
            if tel.auto_paused {
                paused = true;
                assert_eq!(tel.speed_kmh, 0.0);
                break;
            }
        }
        assert!(paused);
        assert!(saw_zero_grade);
        assert_eq!(engine.telemetry().speed_kmh, 0.0);
    }

    #[test]
    fn brief_flat_freewheel_coasts_naturally_without_virtual_braking() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());

        let points: Vec<RoutePoint> = (0..=40)
            .map(|i| {
                let dist_m = f64::from(i) * 50.0;
                RoutePoint {
                    dist_m,
                    lat: 45.0 + f64::from(i) * 0.0004,
                    lon: 6.0,
                    alt_m: 100.0,
                    grade_pct: 0.0,
                    bearing_deg: 0.0,
                    video_sec: None,
                    pano_url: None,
                }
            })
            .collect();

        let manifest = RouteManifest {
            id: "flat-freewheel-test".to_string(),
            name: "Flat Freewheel Test".to_string(),
            region: "Loire".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::StreetView,
            distance_m: 2000.0,
            elevation_gain_m: 0.0,
            max_grade_pct: 0.0,
            avg_grade_pct: 0.0,
            difficulty: crate::types::Difficulty::Plat,
            video_file: None,
            video_url: None,
            thumbnail_file: None,
            thumbnail_url: None,
            points,
        };
        library.save_manifest(&manifest).expect("save flat route");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let _ = engine
            .start_ride("flat-freewheel-test", GhostConfig::None)
            .expect("start ride");

        let pedaling = SensorReading {
            power_w: 260.0,
            cadence_rpm: 90.0,
            heart_rate_bpm: Some(140),
            trainer_speed_kmh: 0.0,
        };
        for _ in 0..300 {
            let _ = engine.tick(0.1, &pedaling);
        }
        let speed_before_coast = engine.telemetry().speed_kmh;
        assert!(speed_before_coast > 30.0);

        let idle = SensorReading::default();
        for _ in 0..15 {
            let (tel, _) = engine.tick(0.1, &idle);
            assert!(!tel.auto_paused);
        }
        let speed_after_brief_coast = engine.telemetry().speed_kmh;
        assert!(speed_before_coast - speed_after_brief_coast < 5.0);
    }

    #[test]
    fn ftms_sim_grade_deduplicates_steady_grade_until_change_or_keepalive() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());

        let points: Vec<RoutePoint> = (0..=40)
            .map(|i| {
                let dist_m = f64::from(i) * 50.0;
                RoutePoint {
                    dist_m,
                    lat: 45.0 + f64::from(i) * 0.0004,
                    lon: 6.0,
                    alt_m: 500.0 - dist_m * 0.05,
                    grade_pct: -5.0,
                    bearing_deg: 0.0,
                    video_sec: None,
                    pano_url: None,
                }
            })
            .collect();

        let manifest = RouteManifest {
            id: "steady-grade-dedup-test".to_string(),
            name: "Steady Grade Dedup Test".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 2000.0,
            elevation_gain_m: 0.0,
            max_grade_pct: -5.0,
            avg_grade_pct: -5.0,
            difficulty: crate::types::Difficulty::Plat,
            video_file: None,
            video_url: None,
            thumbnail_file: None,
            thumbnail_url: None,
            points,
        };
        library.save_manifest(&manifest).expect("save steady route");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let _ = engine
            .start_ride("steady-grade-dedup-test", GhostConfig::None)
            .expect("start ride");

        let pedaling = SensorReading {
            power_w: 150.0,
            cadence_rpm: 80.0,
            heart_rate_bpm: Some(130),
            trainer_speed_kmh: 0.0,
        };

        for _ in 0..60 {
            let _ = engine.tick(0.1, &pedaling);
        }

        let mut tx_count = 0;
        for _ in 0..200 {
            let (_, cmd) = engine.tick(0.1, &pedaling);
            if cmd.is_some() {
                tx_count += 1;
            }
        }
        assert!(
            (2..=4).contains(&tx_count),
            "expected keepalive-only FTMS TX (2..=4 over 20s), got {tx_count}"
        );
    }

    #[test]
    fn pause_and_auto_pause_reset_slope_limiter_clear_power_3s_and_stream_live_hr() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());
        ensure_demo_routes(&library).expect("seed demos");

        let mut engine = RideEngine::new(storage, library).expect("engine");
        let _ = engine
            .start_ride("alpe-dhuez-21-virages", GhostConfig::None)
            .expect("start");

        let pedaling = SensorReading {
            power_w: 250.0,
            cadence_rpm: 85.0,
            heart_rate_bpm: Some(155),
            trainer_speed_kmh: 0.0,
        };
        for _ in 0..60 {
            let _ = engine.tick(0.1, &pedaling);
        }
        assert!(engine.telemetry().sent_grade_pct > 2.0);
        assert!(engine.telemetry().power_3s_w > 200.0);

        let paused = engine.pause_ride().expect("pause");
        assert_eq!(paused.sent_grade_pct, 0.0);
        assert_eq!(paused.speed_kmh, 0.0);
        assert_eq!(paused.power_3s_w, 0.0);

        let paused_reading = SensorReading {
            power_w: 0.0,
            cadence_rpm: 0.0,
            heart_rate_bpm: Some(122),
            trainer_speed_kmh: 0.0,
        };
        let (p_tel, p_cmd) = engine.tick(1.0, &paused_reading);
        assert!(p_cmd.is_none());
        assert_eq!(p_tel.heart_rate_bpm, Some(122));
        assert!(p_tel.hr_zone.is_some());
        assert_eq!(p_tel.power_3s_w, 0.0);
        assert_eq!(p_tel.speed_kmh, 0.0);

        let _ = engine.resume_ride().expect("resume");
        let (first_resumed, cmd) = engine.tick(0.1, &pedaling);
        assert!(cmd.is_some());
        assert!(
            first_resumed.sent_grade_pct <= 1.6,
            "slope limiter must ramp up from 0% after pause, got {}",
            first_resumed.sent_grade_pct
        );
    }

    #[test]
    fn failed_finish_ride_preserves_active_ride_state_and_samples() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        let library = RouteLibrary::new(storage.routes_dir());
        ensure_demo_routes(&library).expect("seed demos");

        let mut engine = RideEngine::new(storage.clone(), library).expect("engine");
        let _ = engine
            .start_ride("alpe-dhuez-21-virages", GhostConfig::None)
            .expect("start");

        let pedaling = SensorReading {
            power_w: 240.0,
            cadence_rpm: 85.0,
            heart_rate_bpm: Some(150),
            trainer_speed_kmh: 0.0,
        };
        for _ in 0..35 {
            let _ = engine.tick(0.1, &pedaling);
        }
        let dist_before = engine.telemetry().distance_m;
        assert!(dist_before > 0.0);

        let history_path = dir.path().join("history.json");
        std::fs::create_dir(&history_path).expect("block history.json with dir");

        assert!(engine.finish_ride().is_err());
        assert_eq!(engine.state(), RideState::Running);
        assert!(engine.active_route_context().is_some());
        assert!((engine.telemetry().distance_m - dist_before).abs() < 1e-6);

        std::fs::remove_dir(&history_path).expect("remove blocking dir");
        let record = engine.finish_ride().expect("retry finish succeeds");
        assert!(record.samples.len() >= 3);
        assert!((record.distance_m - dist_before).abs() < 1e-6);
        assert_eq!(engine.state(), RideState::Idle);
    }

    #[test]
    fn remaining_gain_uses_hysteresis_matching_route_elevation_gain() {
        let mut points = Vec::new();
        for i in 0..=20 {
            let ripple = if i % 2 == 0 { 0.0 } else { 0.6 };
            points.push(RoutePoint {
                dist_m: (i as f64) * 20.0,
                lat: 45.0,
                lon: 6.0,
                alt_m: 500.0 + ripple,
                grade_pct: 0.0,
                bearing_deg: 0.0,
                video_sec: None,
                pano_url: None,
            });
        }
        let stats = crate::elevation::compute_grades_and_gain(&mut points);
        let remaining = compute_remaining_gain_by_point(&points);
        assert!((remaining[0] - stats.total_gain_m).abs() < 1e-6);
        assert_eq!(remaining[0], 0.0);
    }
}
