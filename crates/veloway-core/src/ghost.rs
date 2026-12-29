use crate::physics::CyclingPhysics;
use crate::route::sample_at_distance;
use crate::types::{GhostConfig, RideRecord, RideSample, RoutePoint};

pub const FULL_RIDE_PB_START_LIMIT_M: f64 = 100.0;

fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 || v.abs() < 1e-9 {
        0.0
    } else {
        v
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GhostStatus {
    pub ghost_distance_m: Option<f64>,
    pub ghost_delta_sec: Option<f64>,
}

#[derive(Debug, Clone)]
enum GhostModeState {
    Disabled,
    PersonalBest {
        samples: Vec<RideSample>,
    },
    Pacer {
        target_watts: f64,
        distance_m: f64,
        speed_mps: f64,
        timeline: Vec<(f64, f64)>,
    },
}

#[derive(Debug, Clone)]
pub struct GhostTracker {
    mode: GhostModeState,
}

impl Default for GhostTracker {
    fn default() -> Self {
        Self {
            mode: GhostModeState::Disabled,
        }
    }
}

impl GhostTracker {
    pub fn new(config: GhostConfig, personal_best: Option<&RideRecord>) -> Self {
        Self::new_with_start_distance(config, personal_best, 0.0)
    }

    pub fn new_with_start_distance(
        config: GhostConfig,
        personal_best: Option<&RideRecord>,
        start_distance_m: f64,
    ) -> Self {
        let start_dist = if start_distance_m.is_finite() {
            start_distance_m.max(0.0)
        } else {
            0.0
        };
        match config {
            GhostConfig::None => Self {
                mode: GhostModeState::Disabled,
            },
            GhostConfig::PersonalBest => {
                if start_dist >= FULL_RIDE_PB_START_LIMIT_M {
                    Self {
                        mode: GhostModeState::Disabled,
                    }
                } else {
                    match personal_best {
                        Some(record) if !record.samples.is_empty() => Self {
                            mode: GhostModeState::PersonalBest {
                                samples: record.samples.clone(),
                            },
                        },
                        _ => Self {
                            mode: GhostModeState::Disabled,
                        },
                    }
                }
            }
            GhostConfig::Pacer { target_watts } => Self {
                mode: GhostModeState::Pacer {
                    target_watts: target_watts.clamp(50.0, 600.0),
                    distance_m: start_dist,
                    speed_mps: 0.0,
                    timeline: vec![(0.0, start_dist)],
                },
            },
        }
    }

    pub fn step(
        &mut self,
        dt_sec: f64,
        rider_elapsed_sec: f64,
        rider_distance_m: f64,
        points: &[RoutePoint],
        physics: &CyclingPhysics,
    ) -> GhostStatus {
        let route_total_m = points.last().map(|p| p.dist_m).unwrap_or(0.0);

        match &mut self.mode {
            GhostModeState::Disabled => GhostStatus::default(),
            GhostModeState::PersonalBest { samples } => {
                let last_sample_elapsed = samples.last().map(|s| s.elapsed_sec).unwrap_or(0.0);
                let ghost_dist = interpolate_distance_at_time(samples, rider_elapsed_sec);
                let delta = if rider_elapsed_sec > last_sample_elapsed {
                    None
                } else {
                    interpolate_time_at_distance(samples, rider_distance_m)
                        .map(|gt| normalize_zero(rider_elapsed_sec - gt))
                };
                GhostStatus {
                    ghost_distance_m: Some(ghost_dist.min(route_total_m)),
                    ghost_delta_sec: delta,
                }
            }
            GhostModeState::Pacer {
                target_watts,
                distance_m,
                speed_mps,
                timeline,
            } => {
                let grade = sample_at_distance(points, *distance_m)
                    .map(|s| s.grade_pct)
                    .unwrap_or(0.0);
                *speed_mps = physics.step_speed_mps(*speed_mps, *target_watts, grade, dt_sec);
                *distance_m = (*distance_m + *speed_mps * dt_sec).min(route_total_m);

                let should_push = timeline
                    .last()
                    .is_none_or(|(last_t, _)| (rider_elapsed_sec - *last_t) >= 0.5);
                if should_push {
                    timeline.push((rider_elapsed_sec, *distance_m));
                }

                let delta = if rider_distance_m <= *distance_m {
                    interpolate_pair_time_at_distance(timeline, rider_distance_m)
                        .map(|pacer_t| normalize_zero(rider_elapsed_sec - pacer_t))
                } else {
                    let ref_speed = speed_mps.max(1.5);
                    Some(normalize_zero((*distance_m - rider_distance_m) / ref_speed))
                };

                GhostStatus {
                    ghost_distance_m: Some(*distance_m),
                    ghost_delta_sec: delta,
                }
            }
        }
    }
}

fn interpolate_distance_at_time(samples: &[RideSample], elapsed_sec: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    if elapsed_sec <= samples[0].elapsed_sec {
        return samples[0].distance_m;
    }
    let last = &samples[samples.len() - 1];
    if elapsed_sec >= last.elapsed_sec {
        return last.distance_m;
    }
    let idx = samples
        .partition_point(|s| s.elapsed_sec <= elapsed_sec)
        .clamp(1, samples.len() - 1);
    let s0 = &samples[idx - 1];
    let s1 = &samples[idx];
    let dt = s1.elapsed_sec - s0.elapsed_sec;
    if dt <= 1e-6 {
        s0.distance_m
    } else {
        let t = (elapsed_sec - s0.elapsed_sec) / dt;
        s0.distance_m + (s1.distance_m - s0.distance_m) * t
    }
}

fn interpolate_time_at_distance(samples: &[RideSample], dist_m: f64) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    if dist_m <= samples[0].distance_m {
        return Some(samples[0].elapsed_sec);
    }
    let last = &samples[samples.len() - 1];
    if dist_m >= last.distance_m {
        return Some(last.elapsed_sec);
    }
    let idx = samples
        .partition_point(|s| s.distance_m <= dist_m)
        .clamp(1, samples.len() - 1);
    let s0 = &samples[idx - 1];
    let s1 = &samples[idx];
    let dd = s1.distance_m - s0.distance_m;
    if dd <= 1e-6 {
        Some(s0.elapsed_sec)
    } else {
        let t = (dist_m - s0.distance_m) / dd;
        Some(s0.elapsed_sec + (s1.elapsed_sec - s0.elapsed_sec) * t)
    }
}

fn interpolate_pair_time_at_distance(timeline: &[(f64, f64)], dist_m: f64) -> Option<f64> {
    if timeline.is_empty() {
        return None;
    }
    if dist_m <= timeline[0].1 {
        return Some(timeline[0].0);
    }
    let last = timeline[timeline.len() - 1];
    if dist_m >= last.1 {
        return Some(last.0);
    }
    let idx = timeline
        .partition_point(|&(_, d)| d <= dist_m)
        .clamp(1, timeline.len() - 1);
    let (t0, d0) = timeline[idx - 1];
    let (t1, d1) = timeline[idx];
    let dd = d1 - d0;
    if dd <= 1e-6 {
        Some(t0)
    } else {
        let frac = (dist_m - d0) / dd;
        Some(t0 + (t1 - t0) * frac)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_route(len_m: f64) -> Vec<RoutePoint> {
        vec![
            RoutePoint {
                dist_m: 0.0,
                lat: 45.0,
                lon: 6.0,
                alt_m: 100.0,
                grade_pct: 0.0,
                bearing_deg: 0.0,
                video_sec: None,
                pano_url: None,
            },
            RoutePoint {
                dist_m: len_m,
                lat: 45.01,
                lon: 6.0,
                alt_m: 100.0,
                grade_pct: 0.0,
                bearing_deg: 0.0,
                video_sec: None,
                pano_url: None,
            },
        ]
    }

    #[test]
    fn personal_best_ghost_computes_negative_delta_when_ahead() {
        let pb = RideRecord {
            id: "r1".to_string(),
            route_id: "test".to_string(),
            route_name: "Test".to_string(),
            started_at_iso: "2026-01-01T00:00:00Z".to_string(),
            duration_sec: 100.0,
            distance_m: 1000.0,
            elevation_gain_m: 0.0,
            avg_speed_kmh: 36.0,
            avg_power_w: 200.0,
            max_power_w: 220.0,
            avg_hr_bpm: None,
            max_hr_bpm: None,
            is_personal_best: true,
            previous_best_sec: None,
            samples: (0..=100)
                .map(|s| RideSample {
                    elapsed_sec: s as f64,
                    distance_m: (s as f64) * 10.0,
                    speed_kmh: 36.0,
                    power_w: 200.0,
                    cadence_rpm: 85.0,
                    heart_rate_bpm: None,
                    grade_pct: 0.0,
                    altitude_m: 100.0,
                })
                .collect(),
            normalized_power_w: 200.0,
            kilojoules: 20.0,
            avg_cadence_rpm: 85.0,
            hr_zone_sec: [0.0; 5],
            workout_name: None,
            paused_sec: 0.0,
            pause_count: 0,
        };

        let route = flat_route(1000.0);
        let physics = CyclingPhysics::default();
        let mut tracker = GhostTracker::new(GhostConfig::PersonalBest, Some(&pb));

        let status = tracker.step(0.1, 40.0, 450.0, &route, &physics);
        assert_eq!(status.ghost_distance_m, Some(400.0));
        assert!((status.ghost_delta_sec.expect("delta") - (-5.0)).abs() < 1e-6);
    }

    #[test]
    fn pacer_ghost_advances_with_cycling_physics() {
        let route = flat_route(5000.0);
        let physics = CyclingPhysics::default();
        let mut tracker = GhostTracker::new(
            GhostConfig::Pacer {
                target_watts: 220.0,
            },
            None,
        );

        let mut last = GhostStatus::default();
        for step in 1..=300 {
            let t = (step as f64) * 0.1;
            last = tracker.step(0.1, t, t * 6.0, &route, &physics);
        }

        let ghost_dist = last.ghost_distance_m.expect("pacer dist");
        assert!(ghost_dist > 190.0);
        assert!(last.ghost_delta_sec.expect("delta") > 0.0);
    }

    #[test]
    fn personal_best_returns_none_after_last_sample_and_disables_on_checkpoint() {
        let pb = RideRecord {
            id: "r1".to_string(),
            route_id: "test".to_string(),
            route_name: "Test".to_string(),
            started_at_iso: "2026-01-01T00:00:00Z".to_string(),
            duration_sec: 100.0,
            distance_m: 1000.0,
            elevation_gain_m: 0.0,
            avg_speed_kmh: 36.0,
            avg_power_w: 200.0,
            max_power_w: 220.0,
            avg_hr_bpm: None,
            max_hr_bpm: None,
            is_personal_best: true,
            previous_best_sec: None,
            samples: (0..=100)
                .map(|s| RideSample {
                    elapsed_sec: s as f64,
                    distance_m: (s as f64) * 10.0,
                    speed_kmh: 36.0,
                    power_w: 200.0,
                    cadence_rpm: 85.0,
                    heart_rate_bpm: None,
                    grade_pct: 0.0,
                    altitude_m: 100.0,
                })
                .collect(),
            normalized_power_w: 200.0,
            kilojoules: 20.0,
            avg_cadence_rpm: 85.0,
            hr_zone_sec: [0.0; 5],
            workout_name: None,
            paused_sec: 0.0,
            pause_count: 0,
        };

        let route = flat_route(20_000.0);
        let physics = CyclingPhysics::default();
        let mut tracker = GhostTracker::new(GhostConfig::PersonalBest, Some(&pb));

        let tied = tracker.step(0.1, 40.0, 400.0, &route, &physics);
        let tied_delta = tied.ghost_delta_sec.expect("tied delta");
        assert_eq!(tied_delta, 0.0);
        assert!(tied_delta.is_sign_positive());

        let past_end = tracker.step(0.1, 125.0, 900.0, &route, &physics);
        assert_eq!(past_end.ghost_delta_sec, None);

        let mut checkpoint_pb =
            GhostTracker::new_with_start_distance(GhostConfig::PersonalBest, Some(&pb), 10_000.0);
        let disabled = checkpoint_pb.step(0.1, 10.0, 10_100.0, &route, &physics);
        assert_eq!(disabled, GhostStatus::default());

        let mut checkpoint_pacer = GhostTracker::new_with_start_distance(
            GhostConfig::Pacer {
                target_watts: 220.0,
            },
            None,
            10_000.0,
        );
        let pacer_status = checkpoint_pacer.step(1.0, 1.0, 10_005.0, &route, &physics);
        assert!(
            pacer_status.ghost_distance_m.expect("pacer dist") >= 10_000.0,
            "checkpoint pacer must start at 10_000m"
        );
    }
}
