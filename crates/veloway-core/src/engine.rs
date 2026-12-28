use chrono::Utc;
use uuid::Uuid;

use crate::ble::SensorReading;
use crate::elevation::SlopeRateLimiter;
use crate::ghost::GhostTracker;
use crate::physics::{heart_rate_zone, CyclingPhysics};
use crate::route::{google_street_view_url, sample_at_distance, RouteLibrary, RouteManifest};
use crate::storage::Storage;
use crate::types::{
    GhostConfig, RideRecord, RideSample, RideState, RideTelemetry, RoutePoint, StreetViewProvider,
    UserProfile, VisualMode,
};
use crate::{Result, VelowayError};

const STOPPED_SPEED_KMH: f64 = 0.5;
const MIN_VIDEO_RATE: f64 = 0.25;
const MAX_VIDEO_RATE: f64 = 2.5;
const PLAYBACK_RATE_EMA_ALPHA: f64 = 0.25;
const FTMS_INTERVAL_SEC: f64 = 1.0;
const SAMPLE_INTERVAL_SEC: f64 = 1.0;
const LIVE_GAIN_HYSTERESIS_M: f64 = 1.5;

pub struct RideEngine {
    storage: Storage,
    library: RouteLibrary,
    profile: UserProfile,
    physics: CyclingPhysics,
    slope_limiter: SlopeRateLimiter,
    state: RideState,
    active_route: Option<RouteManifest>,
    ghost: GhostTracker,
    previous_best: Option<RideRecord>,
    started_at_iso: String,
    elapsed_sec: f64,
    distance_m: f64,
    speed_mps: f64,
    elevation_gain_so_far_m: f64,
    last_gain_ref_alt_m: Option<f64>,
    video_playback_rate: f64,
    ftms_accum_sec: f64,
    ftms_initialized: bool,
    sent_grade_pct: f64,
    sample_accum_sec: f64,
    samples: Vec<RideSample>,
    power_sum_w_s: f64,
    speed_sum_mps_s: f64,
    hr_sum_bpm_s: f64,
    hr_duration_s: f64,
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
            ghost: GhostTracker::default(),
            previous_best: None,
            started_at_iso: String::new(),
            elapsed_sec: 0.0,
            distance_m: 0.0,
            speed_mps: 0.0,
            elevation_gain_so_far_m: 0.0,
            last_gain_ref_alt_m: None,
            video_playback_rate: 0.0,
            ftms_accum_sec: 0.0,
            ftms_initialized: false,
            sent_grade_pct: 0.0,
            sample_accum_sec: 0.0,
            samples: Vec::new(),
            power_sum_w_s: 0.0,
            speed_sum_mps_s: 0.0,
            hr_sum_bpm_s: 0.0,
            hr_duration_s: 0.0,
            max_power_w: 0.0,
            max_hr_bpm: None,
            last_telemetry: RideTelemetry::default(),
        })
    }

    pub fn reload_profile(&mut self, profile: UserProfile) {
        self.physics = CyclingPhysics::from_profile(&profile);
        self.slope_limiter
            .set_intensity_pct(profile.slope_intensity_pct);
        self.profile = profile;
    }

    pub fn state(&self) -> RideState {
        self.state
    }

    pub fn telemetry(&self) -> RideTelemetry {
        self.last_telemetry.clone()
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
        let route = self.library.load_manifest(route_id)?;
        let previous_best = self
            .storage
            .best_ride_for_route(route_id, route.distance_m)?;
        let ghost = GhostTracker::new(ghost_config, previous_best.as_ref());

        let start_sample = sample_at_distance(&route.points, 0.0);
        let initial_alt = start_sample.as_ref().map(|s| s.alt_m).unwrap_or(0.0);
        let initial_grade = start_sample.as_ref().map(|s| s.grade_pct).unwrap_or(0.0);
        let initial_lat = start_sample.as_ref().map(|s| s.lat).unwrap_or(0.0);
        let initial_lon = start_sample.as_ref().map(|s| s.lon).unwrap_or(0.0);
        let initial_bearing = start_sample.as_ref().map(|s| s.bearing_deg).unwrap_or(0.0);
        let initial_video = start_sample.as_ref().and_then(|s| s.video_sec);
        let (initial_pano, initial_next_panos) =
            self.resolve_panoramas(&route, 0.0, start_sample.as_ref());

        self.slope_limiter.reset();
        self.state = RideState::Running;
        self.previous_best = previous_best;
        self.ghost = ghost;
        self.started_at_iso = Utc::now().to_rfc3339();
        self.elapsed_sec = 0.0;
        self.distance_m = 0.0;
        self.speed_mps = 0.0;
        self.elevation_gain_so_far_m = 0.0;
        self.last_gain_ref_alt_m = Some(initial_alt);
        self.video_playback_rate = 0.0;
        self.ftms_accum_sec = 0.0;
        self.ftms_initialized = false;
        self.sent_grade_pct = 0.0;
        self.sample_accum_sec = 0.0;
        self.samples.clear();
        self.power_sum_w_s = 0.0;
        self.speed_sum_mps_s = 0.0;
        self.hr_sum_bpm_s = 0.0;
        self.hr_duration_s = 0.0;
        self.max_power_w = 0.0;
        self.max_hr_bpm = None;

        let telemetry = RideTelemetry {
            state: RideState::Running,
            route_id: Some(route.id.clone()),
            elapsed_sec: 0.0,
            distance_m: 0.0,
            remaining_m: route.distance_m,
            progress_pct: 0.0,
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
        };

        self.active_route = Some(route);
        self.last_telemetry = telemetry.clone();
        Ok(telemetry)
    }

    pub fn pause_ride(&mut self) -> Result<RideTelemetry> {
        if self.state != RideState::Running {
            return Err(VelowayError::InvalidState(
                "Impossible de mettre en pause : aucune sortie en cours".to_string(),
            ));
        }
        self.state = RideState::Paused;
        self.video_playback_rate = 0.0;
        self.last_telemetry.state = RideState::Paused;
        self.last_telemetry.video_playback_rate = 0.0;
        Ok(self.last_telemetry.clone())
    }

    pub fn resume_ride(&mut self) -> Result<RideTelemetry> {
        if self.state != RideState::Paused {
            return Err(VelowayError::InvalidState(
                "Impossible de reprendre : la sortie n'est pas en pause".to_string(),
            ));
        }
        self.state = RideState::Running;
        self.last_telemetry.state = RideState::Running;
        Ok(self.last_telemetry.clone())
    }

    pub fn tick(&mut self, dt_sec: f64, reading: &SensorReading) -> (RideTelemetry, Option<f64>) {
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

        let before = sample_at_distance(&route.points, self.distance_m);
        let grade_before = before.as_ref().map(|s| s.grade_pct).unwrap_or(0.0);

        self.speed_mps =
            self.physics
                .step_speed_mps(self.speed_mps, reading.power_w, grade_before, dt_sec);
        self.elapsed_sec += dt_sec;
        self.distance_m = (self.distance_m + self.speed_mps * dt_sec).min(route.distance_m);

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
        let ftms_grade_to_send = if !self.ftms_initialized {
            self.ftms_initialized = true;
            self.ftms_accum_sec = 0.0;
            self.sent_grade_pct = self.slope_limiter.update(grade_pct, 1.0);
            Some(self.sent_grade_pct)
        } else if self.ftms_accum_sec >= FTMS_INTERVAL_SEC {
            let step_dt = self.ftms_accum_sec;
            self.ftms_accum_sec = 0.0;
            self.sent_grade_pct = self.slope_limiter.update(grade_pct, step_dt);
            Some(self.sent_grade_pct)
        } else {
            None
        };

        let power_w = reading.power_w.max(0.0);
        let cadence_rpm = reading.cadence_rpm.max(0.0);
        self.power_sum_w_s += power_w * dt_sec;
        self.speed_sum_mps_s += self.speed_mps * dt_sec;
        if power_w > self.max_power_w {
            self.max_power_w = power_w;
        }

        let hr_zone = reading.heart_rate_bpm.map(|bpm| {
            self.hr_sum_bpm_s += f64::from(bpm) * dt_sec;
            self.hr_duration_s += dt_sec;
            self.max_hr_bpm = Some(self.max_hr_bpm.map_or(bpm, |prev| prev.max(bpm)));
            heart_rate_zone(bpm, self.profile.max_hr, self.profile.resting_hr)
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
        let progress_pct = if route.distance_m > 0.0 {
            ((self.distance_m / route.distance_m) * 100.0).clamp(0.0, 100.0)
        } else {
            100.0
        };

        if route.distance_m > 0.0 && self.distance_m >= route.distance_m {
            self.state = RideState::Finished;
            self.video_playback_rate = 0.0;
        }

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
        let avg_hr_bpm = if self.hr_duration_s > 0.0 {
            Some(self.hr_sum_bpm_s / self.hr_duration_s)
        } else {
            None
        };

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
        };

        self.last_telemetry = telemetry.clone();
        (telemetry, ftms_grade_to_send)
    }

    pub fn finish_ride(&mut self) -> Result<RideRecord> {
        let route = self.active_route.take().ok_or_else(|| {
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
        let avg_hr_bpm = if self.hr_duration_s > 0.0 {
            Some(self.hr_sum_bpm_s / self.hr_duration_s)
        } else {
            None
        };

        let completion_threshold = (route.distance_m * 0.98).max(1.0);
        let current_completed = self.distance_m >= completion_threshold;
        let previous_best_sec = self.previous_best.as_ref().map(|b| b.duration_sec);

        let is_personal_best = if self.elapsed_sec <= 0.0 {
            false
        } else if let Some(ref prev) = self.previous_best {
            let prev_completed = prev.distance_m >= completion_threshold;
            if current_completed && !prev_completed {
                true
            } else if current_completed && prev_completed {
                self.elapsed_sec < prev.duration_sec
            } else if !current_completed && !prev_completed {
                self.distance_m > prev.distance_m
                    || ((self.distance_m - prev.distance_m).abs() < 1.0
                        && self.elapsed_sec < prev.duration_sec)
            } else {
                false
            }
        } else {
            true
        };

        if self.samples.is_empty() && self.elapsed_sec > 0.0 {
            self.samples.push(RideSample {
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

        let record = RideRecord {
            id: Uuid::new_v4().to_string(),
            route_id: route.id,
            route_name: route.name,
            started_at_iso: self.started_at_iso.clone(),
            duration_sec: self.elapsed_sec,
            distance_m: self.distance_m,
            elevation_gain_m: self.elevation_gain_so_far_m,
            avg_speed_kmh,
            avg_power_w,
            max_power_w: self.max_power_w,
            avg_hr_bpm,
            max_hr_bpm: self.max_hr_bpm,
            is_personal_best,
            previous_best_sec,
            samples: std::mem::take(&mut self.samples),
        };

        self.storage.append_ride(record.clone())?;
        self.state = RideState::Idle;
        self.video_playback_rate = 0.0;
        self.last_telemetry.state = RideState::Finished;
        self.last_telemetry.video_playback_rate = 0.0;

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
        assert!(record.is_personal_best);
        assert!(record.previous_best_sec.is_none());
        assert!(record.samples.len() >= 9);
        assert!(record.avg_power_w > 250.0);

        let history = storage.load_history().expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, record.id);

        let _ = engine
            .start_ride("alpe-dhuez-21-virages", GhostConfig::PersonalBest)
            .expect("second ride");
        let stronger = SensorReading {
            power_w: 320.0,
            cadence_rpm: 92.0,
            heart_rate_bpm: Some(168),
            trainer_speed_kmh: 0.0,
        };
        for _ in 0..100 {
            let _ = engine.tick(0.1, &stronger);
        }
        let second = engine.finish_ride().expect("finish second");
        assert!(second.is_personal_best);
        assert!(second.previous_best_sec.is_some());
        assert!(second.distance_m > record.distance_m);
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
}
