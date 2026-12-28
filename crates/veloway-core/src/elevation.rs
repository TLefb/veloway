use crate::physics::CyclingPhysics;
use crate::types::{Difficulty, RoutePoint};

const EARTH_RADIUS_M: f64 = 6_371_000.0;
const MIN_GRADE_CLAMP_PCT: f64 = -25.0;
const MAX_GRADE_CLAMP_PCT: f64 = 25.0;
const GAIN_HYSTERESIS_M: f64 = 1.5;
const SPIKE_DEVIATION_M: f64 = 4.0;
const REFERENCE_FILMING_POWER_W: f64 = 220.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawTrackPoint {
    pub lat: f64,
    pub lon: f64,
    pub alt_m: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElevationStats {
    pub total_gain_m: f64,
    pub total_loss_m: f64,
    pub max_grade_pct: f64,
    pub avg_grade_pct: f64,
    pub difficulty: Difficulty,
}

pub fn haversine_distance_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let lat1_rad = lat1.to_radians();
    let lat2_rad = lat2.to_radians();
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();

    let a =
        (dlat * 0.5).sin().powi(2) + lat1_rad.cos() * lat2_rad.cos() * (dlon * 0.5).sin().powi(2);
    let c = 2.0 * a.sqrt().clamp(0.0, 1.0).asin();
    EARTH_RADIUS_M * c
}

pub fn bearing_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let lat1_rad = lat1.to_radians();
    let lat2_rad = lat2.to_radians();
    let dlon = (lon2 - lon1).to_radians();

    let y = dlon.sin() * lat2_rad.cos();
    let x = lat1_rad.cos() * lat2_rad.sin() - lat1_rad.sin() * lat2_rad.cos() * dlon.cos();
    let deg = y.atan2(x).to_degrees();
    deg.rem_euclid(360.0)
}

pub fn resample_track(points: &[RawTrackPoint], step_m: f64) -> Vec<RoutePoint> {
    if points.is_empty() {
        return Vec::new();
    }
    if points.len() == 1 {
        let p = points[0];
        return vec![RoutePoint {
            dist_m: 0.0,
            lat: p.lat,
            lon: p.lon,
            alt_m: p.alt_m,
            grade_pct: 0.0,
            bearing_deg: 0.0,
            video_sec: None,
            pano_url: None,
        }];
    }

    let step = step_m.max(1.0);
    let mut cum_dist = Vec::with_capacity(points.len());
    cum_dist.push(0.0);
    for pair in points.windows(2) {
        let seg = haversine_distance_m(pair[0].lat, pair[0].lon, pair[1].lat, pair[1].lon);
        let prev = cum_dist.last().copied().unwrap_or(0.0);
        cum_dist.push(prev + seg);
    }

    let total_dist = cum_dist.last().copied().unwrap_or(0.0);
    if total_dist < 1e-3 {
        let p = points[0];
        return vec![RoutePoint {
            dist_m: 0.0,
            lat: p.lat,
            lon: p.lon,
            alt_m: p.alt_m,
            grade_pct: 0.0,
            bearing_deg: 0.0,
            video_sec: None,
            pano_url: None,
        }];
    }

    let mut targets = Vec::new();
    let mut d = 0.0;
    while d < total_dist {
        targets.push(d);
        d += step;
    }
    if targets.last().is_none_or(|last| (total_dist - *last) > 0.5) {
        targets.push(total_dist);
    }

    let mut resampled = Vec::with_capacity(targets.len());
    let mut seg_idx = 0usize;

    for target_d in targets {
        while seg_idx + 1 < cum_dist.len() - 1 && cum_dist[seg_idx + 1] < target_d {
            seg_idx += 1;
        }
        let d0 = cum_dist[seg_idx];
        let d1 = cum_dist[seg_idx + 1];
        let t = if (d1 - d0) > 1e-6 {
            ((target_d - d0) / (d1 - d0)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let p0 = points[seg_idx];
        let p1 = points[seg_idx + 1];
        resampled.push(RoutePoint {
            dist_m: target_d,
            lat: p0.lat + (p1.lat - p0.lat) * t,
            lon: p0.lon + (p1.lon - p0.lon) * t,
            alt_m: p0.alt_m + (p1.alt_m - p0.alt_m) * t,
            grade_pct: 0.0,
            bearing_deg: 0.0,
            video_sec: None,
            pano_url: None,
        });
    }

    for i in 0..resampled.len() {
        if i + 1 < resampled.len() {
            resampled[i].bearing_deg = bearing_deg(
                resampled[i].lat,
                resampled[i].lon,
                resampled[i + 1].lat,
                resampled[i + 1].lon,
            );
        } else if i > 0 {
            resampled[i].bearing_deg = resampled[i - 1].bearing_deg;
        }
    }

    resampled
}

pub fn smooth_elevation_savgol(altitudes: &[f64]) -> Vec<f64> {
    let n = altitudes.len();
    if n < 5 {
        return altitudes.to_vec();
    }

    let mut cleaned = altitudes.to_vec();
    for i in 1..(n - 1) {
        let prev = altitudes[i - 1];
        let curr = altitudes[i];
        let next = altitudes[i + 1];
        let midpoint = 0.5 * (prev + next);
        let d_prev = curr - prev;
        let d_next = curr - next;
        let reverses = d_prev * d_next > 0.0;
        if reverses
            && d_prev.abs() > SPIKE_DEVIATION_M
            && d_next.abs() > SPIKE_DEVIATION_M
            && (curr - midpoint).abs() > SPIKE_DEVIATION_M
        {
            cleaned[i] = midpoint;
        }
    }

    let sample_at = |idx: isize| -> f64 {
        if idx < 0 {
            let k = (-idx) as usize;
            let k_clamped = k.min(n - 1);
            2.0 * cleaned[0] - cleaned[k_clamped]
        } else if (idx as usize) >= n {
            let k = (idx as usize) - (n - 1);
            let k_clamped = k.min(n - 1);
            2.0 * cleaned[n - 1] - cleaned[n - 1 - k_clamped]
        } else {
            cleaned[idx as usize]
        }
    };

    let mut out = Vec::with_capacity(n);
    if n >= 7 {
        let coeffs: [f64; 7] = [-2.0, 3.0, 6.0, 7.0, 6.0, 3.0, -2.0];
        let denom = 21.0;
        for i in 0..n {
            let mut sum = 0.0;
            for (k, c) in coeffs.iter().enumerate() {
                let offset = (k as isize) - 3;
                sum += c * sample_at((i as isize) + offset);
            }
            out.push(sum / denom);
        }
    } else {
        let coeffs: [f64; 5] = [-3.0, 12.0, 17.0, 12.0, -3.0];
        let denom = 35.0;
        for i in 0..n {
            let mut sum = 0.0;
            for (k, c) in coeffs.iter().enumerate() {
                let offset = (k as isize) - 2;
                sum += c * sample_at((i as isize) + offset);
            }
            out.push(sum / denom);
        }
    }

    out
}

pub fn compute_grades_and_gain(points: &mut [RoutePoint]) -> ElevationStats {
    let n = points.len();
    if n < 2 {
        return ElevationStats {
            total_gain_m: 0.0,
            total_loss_m: 0.0,
            max_grade_pct: 0.0,
            avg_grade_pct: 0.0,
            difficulty: Difficulty::Plat,
        };
    }

    let mut max_grade_pct = 0.0_f64;
    for i in 0..n {
        let (da, dd) = if i == 0 {
            (
                points[1].alt_m - points[0].alt_m,
                points[1].dist_m - points[0].dist_m,
            )
        } else if i == n - 1 {
            (
                points[n - 1].alt_m - points[n - 2].alt_m,
                points[n - 1].dist_m - points[n - 2].dist_m,
            )
        } else {
            (
                points[i + 1].alt_m - points[i - 1].alt_m,
                points[i + 1].dist_m - points[i - 1].dist_m,
            )
        };

        let grade = if dd > 1e-3 {
            ((da / dd) * 100.0).clamp(MIN_GRADE_CLAMP_PCT, MAX_GRADE_CLAMP_PCT)
        } else {
            0.0
        };
        points[i].grade_pct = grade;
        if grade > max_grade_pct {
            max_grade_pct = grade;
        }
    }

    let mut total_gain_m = 0.0;
    let mut total_loss_m = 0.0;
    let mut ref_alt = points[0].alt_m;

    for p in &points[1..] {
        if p.alt_m >= ref_alt + GAIN_HYSTERESIS_M {
            total_gain_m += p.alt_m - ref_alt;
            ref_alt = p.alt_m;
        } else if p.alt_m <= ref_alt - GAIN_HYSTERESIS_M {
            total_loss_m += ref_alt - p.alt_m;
            ref_alt = p.alt_m;
        }
    }

    let total_dist = (points[n - 1].dist_m - points[0].dist_m).max(1.0);
    let avg_grade_pct = (total_gain_m / total_dist) * 100.0;
    let gain_per_km = total_gain_m / (total_dist / 1000.0);

    let difficulty = if total_gain_m >= 500.0 || max_grade_pct >= 9.0 || gain_per_km >= 30.0 {
        Difficulty::Montagne
    } else if total_gain_m >= 150.0 || max_grade_pct >= 5.0 || gain_per_km >= 10.0 {
        Difficulty::Vallonne
    } else {
        Difficulty::Plat
    };

    ElevationStats {
        total_gain_m,
        total_loss_m,
        max_grade_pct,
        avg_grade_pct,
        difficulty,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SlopeRateLimiter {
    min_grade_pct: f64,
    max_grade_pct: f64,
    max_rate_pct_per_sec: f64,
    slope_intensity_pct: f64,
    current_grade_pct: f64,
}

impl Default for SlopeRateLimiter {
    fn default() -> Self {
        Self::new(100.0)
    }
}

impl SlopeRateLimiter {
    pub fn new(slope_intensity_pct: f64) -> Self {
        Self {
            min_grade_pct: -5.0,
            max_grade_pct: 16.0,
            max_rate_pct_per_sec: 1.5,
            slope_intensity_pct: slope_intensity_pct.clamp(0.0, 150.0),
            current_grade_pct: 0.0,
        }
    }

    pub fn set_intensity_pct(&mut self, pct: f64) {
        self.slope_intensity_pct = pct.clamp(0.0, 150.0);
    }

    pub fn intensity_pct(&self) -> f64 {
        self.slope_intensity_pct
    }

    pub fn current_grade_pct(&self) -> f64 {
        self.current_grade_pct
    }

    pub fn reset(&mut self) {
        self.current_grade_pct = 0.0;
    }

    pub fn update(&mut self, raw_grade_pct: f64, dt_sec: f64) -> f64 {
        let scaled = raw_grade_pct * (self.slope_intensity_pct / 100.0);
        let target = scaled.clamp(self.min_grade_pct, self.max_grade_pct);
        let max_delta = self.max_rate_pct_per_sec * dt_sec.max(0.0);
        let delta = (target - self.current_grade_pct).clamp(-max_delta, max_delta);
        self.current_grade_pct += delta;
        self.current_grade_pct
    }
}

pub fn assign_slope_weighted_video_times(points: &mut [RoutePoint], total_video_sec: f64) {
    if points.is_empty() || total_video_sec <= 0.0 {
        return;
    }
    if points.len() == 1 {
        points[0].video_sec = Some(0.0);
        return;
    }

    let physics = CyclingPhysics::default();
    let mut modeled = Vec::with_capacity(points.len());
    modeled.push(0.0);

    for i in 1..points.len() {
        let seg_dist = (points[i].dist_m - points[i - 1].dist_m).max(0.0);
        let seg_grade = 0.5 * (points[i - 1].grade_pct + points[i].grade_pct);
        let filming_speed = physics
            .equilibrium_speed_mps(REFERENCE_FILMING_POWER_W, seg_grade)
            .max(2.0);
        let prev = modeled.last().copied().unwrap_or(0.0);
        modeled.push(prev + seg_dist / filming_speed);
    }

    let total_modeled = modeled.last().copied().unwrap_or(1.0).max(1e-6);
    let scale = total_video_sec / total_modeled;

    for (pt, t) in points.iter_mut().zip(modeled.into_iter()) {
        pt.video_sec = Some(t * scale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haversine_and_bearing_are_accurate() {
        let dist = haversine_distance_m(45.0, 6.0, 45.008993, 6.0);
        assert!((dist - 1000.0).abs() < 5.0, "expected ~1000m, got {dist}");

        let b_north = bearing_deg(45.0, 6.0, 46.0, 6.0);
        assert!(!(0.5..=359.5).contains(&b_north));

        let b_east = bearing_deg(45.0, 6.0, 45.0, 7.0);
        assert!((b_east - 89.6).abs() < 1.0);
    }

    #[test]
    fn savgol_eliminates_spike_and_preserves_climb() {
        let mut raw = Vec::new();
        for i in 0..100 {
            raw.push(500.0 + (i as f64) * 1.6);
        }
        raw[50] += 18.0;

        let smoothed = smooth_elevation_savgol(&raw);
        let expected_at_50 = 500.0 + 50.0 * 1.6;
        assert!(
            (smoothed[50] - expected_at_50).abs() < 0.5,
            "spike should be removed, got {} vs {expected_at_50}",
            smoothed[50]
        );

        let mut pts: Vec<RoutePoint> = smoothed
            .into_iter()
            .enumerate()
            .map(|(i, alt_m)| RoutePoint {
                dist_m: (i as f64) * 20.0,
                lat: 45.0,
                lon: 6.0,
                alt_m,
                grade_pct: 0.0,
                bearing_deg: 0.0,
                video_sec: None,
                pano_url: None,
            })
            .collect();

        let stats = compute_grades_and_gain(&mut pts);
        let true_gain = 99.0 * 1.6;
        assert!(
            (stats.total_gain_m - true_gain).abs() < 3.0,
            "gain should be preserved (~{true_gain}), got {}",
            stats.total_gain_m
        );
        assert!((stats.max_grade_pct - 8.0).abs() < 0.5);
        assert_eq!(stats.difficulty, Difficulty::Montagne);
    }

    #[test]
    fn slope_rate_limiter_clamps_scales_and_limits_rate() {
        let mut limiter = SlopeRateLimiter::new(50.0);
        let g1 = limiter.update(20.0, 1.0);
        assert!((g1 - 1.5).abs() < 1e-6);

        let mut g = g1;
        for _ in 0..20 {
            g = limiter.update(20.0, 1.0);
        }
        assert!((g - 10.0).abs() < 1e-6);

        limiter.set_intensity_pct(100.0);
        for _ in 0..30 {
            g = limiter.update(22.0, 1.0);
        }
        assert!((g - 16.0).abs() < 1e-6);

        for _ in 0..30 {
            g = limiter.update(-12.0, 1.0);
        }
        assert!((g - (-5.0)).abs() < 1e-6);
    }

    #[test]
    fn slope_weighted_video_time_allocates_more_time_to_climbs() {
        let mut pts = vec![
            RoutePoint {
                dist_m: 0.0,
                lat: 45.0,
                lon: 6.0,
                alt_m: 100.0,
                grade_pct: 8.0,
                bearing_deg: 0.0,
                video_sec: None,
                pano_url: None,
            },
            RoutePoint {
                dist_m: 500.0,
                lat: 45.0,
                lon: 6.0,
                alt_m: 140.0,
                grade_pct: 8.0,
                bearing_deg: 0.0,
                video_sec: None,
                pano_url: None,
            },
            RoutePoint {
                dist_m: 1000.0,
                lat: 45.0,
                lon: 6.0,
                alt_m: 100.0,
                grade_pct: -8.0,
                bearing_deg: 0.0,
                video_sec: None,
                pano_url: None,
            },
        ];

        assign_slope_weighted_video_times(&mut pts, 200.0);
        let t_mid = pts[1].video_sec.expect("mid time");
        let t_end = pts[2].video_sec.expect("end time");
        assert!((t_end - 200.0).abs() < 1e-6);
        assert!(
            t_mid > 140.0,
            "climb half should receive far more video seconds than descent half, got {t_mid}"
        );
    }
}
