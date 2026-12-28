use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};

use crate::demo::generate_route_thumbnail_svg;
use crate::elevation::{
    compute_grades_and_gain, resample_track, smooth_elevation_savgol, RawTrackPoint,
};
use crate::physics::CyclingPhysics;
use crate::storage::select_best_ride;
use crate::types::{
    Difficulty, ProfilePreviewPoint, RideRecord, RouteDetail, RoutePoint, RouteSummary, VisualMode,
};
use crate::{Result, VelowayError};

const RESAMPLE_STEP_M: f64 = 20.0;
const REFERENCE_ESTIMATE_POWER_W: f64 = 180.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteManifest {
    pub id: String,
    pub name: String,
    pub region: String,
    pub country: String,
    #[serde(alias = "visual_mode")]
    pub visual_mode: VisualMode,
    #[serde(alias = "distance_m")]
    pub distance_m: f64,
    #[serde(alias = "elevation_gain_m")]
    pub elevation_gain_m: f64,
    #[serde(alias = "max_grade_pct")]
    pub max_grade_pct: f64,
    #[serde(alias = "avg_grade_pct")]
    pub avg_grade_pct: f64,
    pub difficulty: Difficulty,
    #[serde(alias = "video_file")]
    pub video_file: Option<String>,
    #[serde(alias = "thumbnail_file")]
    pub thumbnail_file: Option<String>,
    pub points: Vec<RoutePoint>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SampledPoint {
    pub dist_m: f64,
    pub lat: f64,
    pub lon: f64,
    pub alt_m: f64,
    pub grade_pct: f64,
    pub bearing_deg: f64,
    pub video_sec: Option<f64>,
    pub local_filmed_speed_mps: Option<f64>,
    pub current_pano_url: Option<String>,
    pub next_pano_urls: Vec<String>,
}

fn interpolate_bearing(b0: f64, b1: f64, t: f64) -> f64 {
    let mut diff = (b1 - b0).rem_euclid(360.0);
    if diff > 180.0 {
        diff -= 360.0;
    }
    (b0 + diff * t).rem_euclid(360.0)
}

pub fn sample_at_distance(points: &[RoutePoint], dist_m: f64) -> Option<SampledPoint> {
    if points.is_empty() {
        return None;
    }
    if points.len() == 1 {
        let p = &points[0];
        return Some(SampledPoint {
            dist_m: p.dist_m,
            lat: p.lat,
            lon: p.lon,
            alt_m: p.alt_m,
            grade_pct: p.grade_pct,
            bearing_deg: p.bearing_deg,
            video_sec: p.video_sec,
            local_filmed_speed_mps: None,
            current_pano_url: p.pano_url.clone(),
            next_pano_urls: Vec::new(),
        });
    }

    let min_d = points[0].dist_m;
    let max_d = points[points.len() - 1].dist_m;
    let clamped_d = dist_m.clamp(min_d, max_d);

    let upper = points.partition_point(|p| p.dist_m <= clamped_d);
    let i1 = upper.clamp(1, points.len() - 1);
    let i0 = i1 - 1;

    let p0 = &points[i0];
    let p1 = &points[i1];
    let span = p1.dist_m - p0.dist_m;
    let t = if span > 1e-6 {
        ((clamped_d - p0.dist_m) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let (video_sec, local_filmed_speed_mps) = match (p0.video_sec, p1.video_sec) {
        (Some(v0), Some(v1)) => {
            let v = v0 + (v1 - v0) * t;
            let dv = v1 - v0;
            let speed = if dv > 1e-4 && span > 1e-4 {
                Some((span / dv).clamp(0.5, 30.0))
            } else {
                None
            };
            (Some(v), speed)
        }
        (Some(v0), None) => (Some(v0), None),
        (None, Some(v1)) => (Some(v1), None),
        (None, None) => (None, None),
    };

    let current_pano_url = points[..=i0]
        .iter()
        .rev()
        .find_map(|p| p.pano_url.clone())
        .or_else(|| points[i1..].iter().find_map(|p| p.pano_url.clone()));

    let mut next_pano_urls = Vec::with_capacity(3);
    for p in &points[i1..] {
        if let Some(ref url) = p.pano_url {
            if current_pano_url.as_deref() == Some(url.as_str()) {
                continue;
            }
            if !next_pano_urls.iter().any(|existing| existing == url) {
                next_pano_urls.push(url.clone());
                if next_pano_urls.len() >= 3 {
                    break;
                }
            }
        }
    }

    Some(SampledPoint {
        dist_m: clamped_d,
        lat: p0.lat + (p1.lat - p0.lat) * t,
        lon: p0.lon + (p1.lon - p0.lon) * t,
        alt_m: p0.alt_m + (p1.alt_m - p0.alt_m) * t,
        grade_pct: p0.grade_pct + (p1.grade_pct - p0.grade_pct) * t,
        bearing_deg: interpolate_bearing(p0.bearing_deg, p1.bearing_deg, t),
        video_sec,
        local_filmed_speed_mps,
        current_pano_url,
        next_pano_urls,
    })
}

pub fn parse_gpx(xml: &str) -> Result<Vec<RoutePoint>> {
    let mut reader = Reader::from_str(xml);
    let mut raw_points: Vec<RawTrackPoint> = Vec::new();

    let mut current_lat: Option<f64> = None;
    let mut current_lon: Option<f64> = None;
    let mut current_ele: Option<f64> = None;
    let mut in_point = false;
    let mut in_ele = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = e.local_name();
                let tag = name.as_ref();
                if tag.eq_ignore_ascii_case(b"trkpt") || tag.eq_ignore_ascii_case(b"rtept") {
                    in_point = true;
                    current_lat = None;
                    current_lon = None;
                    current_ele = None;
                    for attr in e.attributes().flatten() {
                        let key = attr.key.local_name();
                        if let Ok(val) = attr.unescape_value() {
                            if key.as_ref().eq_ignore_ascii_case(b"lat") {
                                current_lat = val.trim().parse::<f64>().ok();
                            } else if key.as_ref().eq_ignore_ascii_case(b"lon") {
                                current_lon = val.trim().parse::<f64>().ok();
                            }
                        }
                    }
                } else if in_point && tag.eq_ignore_ascii_case(b"ele") {
                    in_ele = true;
                }
            }
            Ok(Event::Empty(e)) => {
                let name = e.local_name();
                let tag = name.as_ref();
                if tag.eq_ignore_ascii_case(b"trkpt") || tag.eq_ignore_ascii_case(b"rtept") {
                    let mut lat = None;
                    let mut lon = None;
                    for attr in e.attributes().flatten() {
                        let key = attr.key.local_name();
                        if let Ok(val) = attr.unescape_value() {
                            if key.as_ref().eq_ignore_ascii_case(b"lat") {
                                lat = val.trim().parse::<f64>().ok();
                            } else if key.as_ref().eq_ignore_ascii_case(b"lon") {
                                lon = val.trim().parse::<f64>().ok();
                            }
                        }
                    }
                    if let (Some(lat), Some(lon)) = (lat, lon) {
                        raw_points.push(RawTrackPoint {
                            lat,
                            lon,
                            alt_m: 0.0,
                        });
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if in_ele {
                    if let Ok(text) = e.unescape() {
                        if let Ok(val) = text.trim().parse::<f64>() {
                            current_ele = Some(val);
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = e.local_name();
                let tag = name.as_ref();
                if tag.eq_ignore_ascii_case(b"ele") {
                    in_ele = false;
                } else if tag.eq_ignore_ascii_case(b"trkpt") || tag.eq_ignore_ascii_case(b"rtept") {
                    if let (Some(lat), Some(lon)) = (current_lat, current_lon) {
                        raw_points.push(RawTrackPoint {
                            lat,
                            lon,
                            alt_m: current_ele.unwrap_or(0.0),
                        });
                    }
                    in_point = false;
                    in_ele = false;
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(VelowayError::Xml(err.to_string())),
            _ => {}
        }
    }

    if raw_points.len() < 2 {
        return Err(VelowayError::InvalidRoute(
            "Le fichier GPX doit contenir au moins 2 points".to_string(),
        ));
    }

    let mut resampled = resample_track(&raw_points, RESAMPLE_STEP_M);
    let altitudes: Vec<f64> = resampled.iter().map(|p| p.alt_m).collect();
    let smoothed = smooth_elevation_savgol(&altitudes);
    for (pt, alt) in resampled.iter_mut().zip(smoothed.into_iter()) {
        pt.alt_m = alt;
    }
    compute_grades_and_gain(&mut resampled);

    Ok(resampled)
}

#[derive(Debug, Clone)]
struct RlvRawEntry {
    dist_m: f64,
    video_sec: Option<f64>,
    alt_m: Option<f64>,
    grade_pct: Option<f64>,
    lat: Option<f64>,
    lon: Option<f64>,
}

fn parse_attr_f64(attrs: &[(String, String)], keys: &[&str]) -> Option<f64> {
    for (k, v) in attrs {
        for target in keys {
            if k.eq_ignore_ascii_case(target) {
                if let Ok(num) = v.trim().replace(',', ".").parse::<f64>() {
                    return Some(num);
                }
            }
        }
    }
    None
}

fn interpolate_table(table: &[(f64, f64)], dist_m: f64) -> Option<f64> {
    if table.is_empty() {
        return None;
    }
    if table.len() == 1 || dist_m <= table[0].0 {
        return Some(table[0].1);
    }
    let last = table[table.len() - 1];
    if dist_m >= last.0 {
        return Some(last.1);
    }
    let idx = table
        .partition_point(|&(d, _)| d <= dist_m)
        .clamp(1, table.len() - 1);
    let (d0, v0) = table[idx - 1];
    let (d1, v1) = table[idx];
    if (d1 - d0).abs() < 1e-6 {
        Some(v0)
    } else {
        let t = (dist_m - d0) / (d1 - d0);
        Some(v0 + (v1 - v0) * t)
    }
}

pub fn parse_epm_or_rlv_xml(xml: &str) -> Result<Vec<RoutePoint>> {
    let mut reader = Reader::from_str(xml);
    let mut entries: Vec<RlvRawEntry> = Vec::new();
    let mut elevation_table: Vec<(f64, f64)> = Vec::new();
    let mut video_table: Vec<(f64, f64)> = Vec::new();
    let mut segment_cursor_m = 0.0_f64;
    let mut segment_alt_m = 0.0_f64;
    let mut frame_rate = 25.0_f64;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let tag_bytes = e.local_name();
                let tag = String::from_utf8_lossy(tag_bytes.as_ref()).to_ascii_lowercase();
                let mut attrs = Vec::new();
                for attr in e.attributes().flatten() {
                    let key_bytes = attr.key.local_name();
                    let key = String::from_utf8_lossy(key_bytes.as_ref()).into_owned();
                    if let Ok(val) = attr.unescape_value() {
                        attrs.push((key, val.into_owned()));
                    }
                }

                if let Some(fps) = parse_attr_f64(&attrs, &["framerate", "fps"]) {
                    if fps > 1.0 {
                        frame_rate = fps;
                    }
                }

                match tag.as_str() {
                    "position" | "entry" | "point" | "mapping" => {
                        let dist = parse_attr_f64(&attrs, &["distance", "dist", "d", "meters"]);
                        let mut time =
                            parse_attr_f64(&attrs, &["time", "video_sec", "t", "seconds"]);
                        if time.is_none() {
                            if let Some(frame) = parse_attr_f64(&attrs, &["frame", "framenumber"]) {
                                time = Some(frame / frame_rate);
                            }
                        }
                        let alt = parse_attr_f64(&attrs, &["altitude", "elevation", "ele", "alt"]);
                        let grade = parse_attr_f64(&attrs, &["grade", "slope", "incline"]);
                        let lat = parse_attr_f64(&attrs, &["lat", "latitude"]);
                        let lon = parse_attr_f64(&attrs, &["lon", "lng", "longitude"]);

                        if let Some(dist_m) = dist {
                            if let Some(t) = time {
                                video_table.push((dist_m, t));
                            }
                            if let Some(a) = alt {
                                elevation_table.push((dist_m, a));
                            }
                            entries.push(RlvRawEntry {
                                dist_m,
                                video_sec: time,
                                alt_m: alt,
                                grade_pct: grade,
                                lat,
                                lon,
                            });
                        }
                    }
                    "altitude" | "elevation" => {
                        if let (Some(dist_m), Some(alt_m)) = (
                            parse_attr_f64(&attrs, &["distance", "dist", "d"]),
                            parse_attr_f64(
                                &attrs,
                                &["altitude", "elevation", "ele", "alt", "value"],
                            ),
                        ) {
                            elevation_table.push((dist_m, alt_m));
                        }
                    }
                    "segment" | "slope" => {
                        let len = parse_attr_f64(&attrs, &["length", "distance", "duration"]);
                        let grade = parse_attr_f64(&attrs, &["grade", "slope", "incline"]);
                        if let (Some(seg_len), Some(g)) = (len, grade) {
                            if elevation_table.is_empty() {
                                elevation_table.push((segment_cursor_m, segment_alt_m));
                            }
                            segment_cursor_m += seg_len.max(0.0);
                            segment_alt_m += seg_len.max(0.0) * (g / 100.0);
                            elevation_table.push((segment_cursor_m, segment_alt_m));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(VelowayError::Xml(err.to_string())),
            _ => {}
        }
    }

    elevation_table.sort_by(|a, b| a.0.total_cmp(&b.0));
    video_table.sort_by(|a, b| a.0.total_cmp(&b.0));
    entries.sort_by(|a, b| a.dist_m.total_cmp(&b.dist_m));

    if entries.is_empty() && !elevation_table.is_empty() {
        for &(dist_m, alt_m) in &elevation_table {
            entries.push(RlvRawEntry {
                dist_m,
                video_sec: interpolate_table(&video_table, dist_m),
                alt_m: Some(alt_m),
                grade_pct: None,
                lat: None,
                lon: None,
            });
        }
    }

    if entries.len() < 2 {
        return Err(VelowayError::InvalidRoute(
            "Le fichier EPM/RLV ne contient pas assez de points".to_string(),
        ));
    }

    let mut points = Vec::with_capacity(entries.len());
    for entry in entries {
        let alt_m = entry
            .alt_m
            .or_else(|| interpolate_table(&elevation_table, entry.dist_m))
            .unwrap_or(0.0);
        let video_sec = entry
            .video_sec
            .or_else(|| interpolate_table(&video_table, entry.dist_m));
        points.push(RoutePoint {
            dist_m: entry.dist_m,
            lat: entry.lat.unwrap_or(0.0),
            lon: entry.lon.unwrap_or(0.0),
            alt_m,
            grade_pct: entry.grade_pct.unwrap_or(0.0).clamp(-25.0, 25.0),
            bearing_deg: 0.0,
            video_sec,
            pano_url: None,
        });
    }

    let has_explicit_grades = points.iter().any(|p| p.grade_pct.abs() > 1e-6);
    if !has_explicit_grades {
        compute_grades_and_gain(&mut points);
    }

    Ok(points)
}

pub fn google_street_view_url(lat: f64, lon: f64, heading_deg: f64, api_key: &str) -> String {
    format!(
        "https://maps.googleapis.com/maps/api/streetview?size=1280x720&location={lat:.6},{lon:.6}&heading={:.1}&pitch=0&fov=90&key={api_key}",
        heading_deg.rem_euclid(360.0)
    )
}

#[derive(Debug, Deserialize)]
struct PanoramaxSearchResponse {
    #[serde(default)]
    features: Vec<PanoramaxFeature>,
}

#[derive(Debug, Deserialize)]
struct PanoramaxFeature {
    #[serde(default)]
    properties: serde_json::Value,
    #[serde(default)]
    assets: serde_json::Value,
}

fn angular_diff_deg(a: f64, b: f64) -> f64 {
    let mut diff = (a - b).rem_euclid(360.0);
    if diff > 180.0 {
        diff = 360.0 - diff;
    }
    diff
}

#[derive(Debug, Clone)]
pub struct PanoramaxClient {
    client: reqwest::Client,
    base_url: String,
}

impl Default for PanoramaxClient {
    fn default() -> Self {
        Self::new()
    }
}

impl PanoramaxClient {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent("Veloway/0.1 (indoor cycling simulator)")
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            base_url: "https://api.panoramax.xyz/api/search".to_string(),
        }
    }

    pub async fn find_panorama(&self, lat: f64, lon: f64, bearing_deg: f64) -> Option<String> {
        let delta_lat = 0.00045;
        let delta_lon = 0.00045 / lat.to_radians().cos().abs().max(0.2);
        let bbox = format!(
            "{:.6},{:.6},{:.6},{:.6}",
            lon - delta_lon,
            lat - delta_lat,
            lon + delta_lon,
            lat + delta_lat
        );
        let url = format!("{}?bbox={bbox}&limit=10", self.base_url);
        let resp = self.client.get(&url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let parsed: PanoramaxSearchResponse = resp.json().await.ok()?;

        let mut best: Option<(f64, String)> = None;
        for feature in parsed.features {
            let href = feature
                .assets
                .get("sd")
                .and_then(|v| v.get("href"))
                .and_then(|v| v.as_str())
                .or_else(|| {
                    feature
                        .assets
                        .get("hd")
                        .and_then(|v| v.get("href"))
                        .and_then(|v| v.as_str())
                });
            let Some(href) = href else {
                continue;
            };

            let azimuth = feature
                .properties
                .get("view:azimuth")
                .and_then(|v| v.as_f64());

            let score = match azimuth {
                Some(az) => {
                    let diff = angular_diff_deg(az, bearing_deg);
                    if diff > 65.0 {
                        continue;
                    }
                    diff
                }
                None => 60.0,
            };

            if best
                .as_ref()
                .is_none_or(|(best_score, _)| score < *best_score)
            {
                best = Some((score, href.to_string()));
            }
        }

        best.map(|(_, url)| url)
    }

    pub async fn populate_route_panoramas(
        &self,
        points: &mut [RoutePoint],
        min_spacing_m: f64,
    ) -> usize {
        if points.is_empty() {
            return 0;
        }
        let spacing = min_spacing_m.max(40.0);
        let mut last_queried_dist = -spacing;
        let mut queried = 0usize;
        let mut populated = 0usize;

        for point in points.iter_mut() {
            if point.dist_m - last_queried_dist < spacing {
                continue;
            }
            if queried >= 60 {
                break;
            }
            last_queried_dist = point.dist_m;
            queried += 1;

            if let Some(url) = self
                .find_panorama(point.lat, point.lon, point.bearing_deg)
                .await
            {
                point.pano_url = Some(url);
                populated += 1;
            }
            tokio::time::sleep(Duration::from_millis(75)).await;
        }

        populated
    }
}

pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.chars() {
        let mapped = match ch {
            'à' | 'â' | 'ä' | 'À' | 'Â' | 'Ä' => Some('a'),
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => Some('e'),
            'î' | 'ï' | 'Î' | 'Ï' => Some('i'),
            'ô' | 'ö' | 'Ô' | 'Ö' => Some('o'),
            'ù' | 'û' | 'ü' | 'Ù' | 'Û' | 'Ü' => Some('u'),
            'ç' | 'Ç' => Some('c'),
            c if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
            _ => None,
        };
        if let Some(c) = mapped {
            slug.push(c);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "parcours".to_string()
    } else {
        trimmed
    }
}

pub fn build_profile_preview(points: &[RoutePoint], max_points: usize) -> Vec<ProfilePreviewPoint> {
    if points.is_empty() {
        return Vec::new();
    }
    let limit = max_points.max(2);
    if points.len() <= limit {
        return points
            .iter()
            .map(|p| ProfilePreviewPoint {
                dist_m: p.dist_m,
                alt_m: p.alt_m,
                grade_pct: p.grade_pct,
            })
            .collect();
    }

    let mut preview = Vec::with_capacity(limit);
    let last_idx = points.len() - 1;
    for i in 0..limit {
        let idx = (i * last_idx) / (limit - 1);
        let p = &points[idx];
        preview.push(ProfilePreviewPoint {
            dist_m: p.dist_m,
            alt_m: p.alt_m,
            grade_pct: p.grade_pct,
        });
    }
    preview
}

pub fn estimate_minutes(distance_m: f64, points: &[RoutePoint]) -> u32 {
    if distance_m <= 0.0 {
        return 1;
    }
    let physics = CyclingPhysics::default();
    if points.len() >= 2 {
        let mut total_sec = 0.0;
        for pair in points.windows(2) {
            let seg = (pair[1].dist_m - pair[0].dist_m).max(0.0);
            let grade = 0.5 * (pair[0].grade_pct + pair[1].grade_pct);
            let speed = physics
                .equilibrium_speed_mps(REFERENCE_ESTIMATE_POWER_W, grade)
                .max(1.5);
            total_sec += seg / speed;
        }
        return (total_sec / 60.0).round().max(1.0) as u32;
    }

    let flat_speed = physics
        .equilibrium_speed_mps(REFERENCE_ESTIMATE_POWER_W, 0.0)
        .max(1.5);
    ((distance_m / flat_speed) / 60.0).round().max(1.0) as u32
}

#[derive(Debug, Clone)]
pub struct RouteLibrary {
    routes_dir: PathBuf,
}

impl RouteLibrary {
    pub fn new(routes_dir: PathBuf) -> Self {
        Self { routes_dir }
    }

    pub fn routes_dir(&self) -> &Path {
        &self.routes_dir
    }

    pub fn route_dir(&self, route_id: &str) -> PathBuf {
        self.routes_dir.join(route_id)
    }

    pub fn manifest_path(&self, route_id: &str) -> PathBuf {
        self.route_dir(route_id).join("route.json")
    }

    pub fn list_manifests(&self) -> Result<Vec<RouteManifest>> {
        if !self.routes_dir.exists() {
            return Ok(Vec::new());
        }
        let mut manifests = Vec::new();
        for entry in fs::read_dir(&self.routes_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let manifest_file = path.join("route.json");
            if !manifest_file.exists() {
                continue;
            }
            if let Ok(content) = fs::read_to_string(&manifest_file) {
                if let Ok(manifest) = serde_json::from_str::<RouteManifest>(&content) {
                    manifests.push(manifest);
                }
            }
        }
        manifests.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(manifests)
    }

    pub fn load_manifest(&self, route_id: &str) -> Result<RouteManifest> {
        let path = self.manifest_path(route_id);
        if !path.exists() {
            return Err(VelowayError::RouteNotFound(route_id.to_string()));
        }
        let content = fs::read_to_string(path)?;
        let manifest = serde_json::from_str(&content)?;
        Ok(manifest)
    }

    pub fn save_manifest(&self, manifest: &RouteManifest) -> Result<PathBuf> {
        let dir = self.route_dir(&manifest.id);
        fs::create_dir_all(&dir)?;
        let path = dir.join("route.json");
        let bytes = serde_json::to_vec_pretty(manifest)?;
        fs::write(&path, bytes)?;
        Ok(path)
    }

    pub fn delete_route(&self, route_id: &str) -> Result<()> {
        let dir = self.route_dir(route_id);
        if !dir.exists() {
            return Err(VelowayError::RouteNotFound(route_id.to_string()));
        }
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    pub fn build_summary(
        &self,
        manifest: &RouteManifest,
        favorites: &HashSet<String>,
        history: &[RideRecord],
        media_base_url: Option<&str>,
    ) -> RouteSummary {
        let ride_count = history.iter().filter(|r| r.route_id == manifest.id).count() as u32;
        let best = select_best_ride(history, &manifest.id, manifest.distance_m);
        let thumbnail_url = manifest.thumbnail_file.as_ref().map(|file| {
            if let Some(base) = media_base_url {
                format!("{}/{}/{file}", base.trim_end_matches('/'), manifest.id)
            } else {
                format!("/media/{}/{file}", manifest.id)
            }
        });

        RouteSummary {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            region: manifest.region.clone(),
            country: manifest.country.clone(),
            visual_mode: manifest.visual_mode,
            distance_m: manifest.distance_m,
            elevation_gain_m: manifest.elevation_gain_m,
            max_grade_pct: manifest.max_grade_pct,
            avg_grade_pct: manifest.avg_grade_pct,
            difficulty: manifest.difficulty,
            estimated_minutes: estimate_minutes(manifest.distance_m, &manifest.points),
            favorite: favorites.contains(&manifest.id),
            thumbnail_url,
            best_time_sec: best.map(|b| b.duration_sec),
            ride_count,
            profile_preview: build_profile_preview(&manifest.points, 48),
        }
    }

    pub fn build_detail(
        &self,
        manifest: &RouteManifest,
        favorites: &HashSet<String>,
        history: &[RideRecord],
        media_base_url: Option<&str>,
    ) -> RouteDetail {
        let summary = self.build_summary(manifest, favorites, history, media_base_url);
        let last_ride_best = select_best_ride(history, &manifest.id, manifest.distance_m);
        let video_url = manifest.video_file.as_ref().map(|file| {
            if let Some(base) = media_base_url {
                format!("{}/{}/{file}", base.trim_end_matches('/'), manifest.id)
            } else {
                format!("/media/{}/{file}", manifest.id)
            }
        });

        RouteDetail {
            summary,
            video_url,
            points: manifest.points.clone(),
            last_ride_best,
        }
    }

    pub fn import_gpx_streetview(
        &self,
        name: &str,
        region: &str,
        country: &str,
        gpx_xml: &str,
    ) -> Result<RouteManifest> {
        let mut points = parse_gpx(gpx_xml)?;
        let stats = compute_grades_and_gain(&mut points);
        let distance_m = points.last().map(|p| p.dist_m).unwrap_or(0.0);
        let id = slugify(name);

        let manifest = RouteManifest {
            id: id.clone(),
            name: name.to_string(),
            region: region.to_string(),
            country: country.to_string(),
            visual_mode: VisualMode::StreetView,
            distance_m,
            elevation_gain_m: stats.total_gain_m,
            max_grade_pct: stats.max_grade_pct,
            avg_grade_pct: stats.avg_grade_pct,
            difficulty: stats.difficulty,
            video_file: None,
            thumbnail_file: Some("thumb.svg".to_string()),
            points,
        };

        let dir = self.route_dir(&id);
        fs::create_dir_all(&dir)?;
        let svg = generate_route_thumbnail_svg(&manifest);
        fs::write(dir.join("thumb.svg"), svg)?;
        self.save_manifest(&manifest)?;
        Ok(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_gpx_extracts_and_smooths_route() {
        let gpx = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1">
  <trk><name>Test Climb</name><trkseg>
    <trkpt lat="45.0000" lon="6.0000"><ele>500.0</ele></trkpt>
    <trkpt lat="45.0010" lon="6.0000"><ele>508.0</ele></trkpt>
    <trkpt lat="45.0020" lon="6.0000"><ele>516.0</ele></trkpt>
    <trkpt lat="45.0030" lon="6.0000"><ele>524.0</ele></trkpt>
    <trkpt lat="45.0040" lon="6.0000"><ele>532.0</ele></trkpt>
  </trkseg></trk>
</gpx>"#;

        let points = parse_gpx(gpx).expect("parse gpx");
        assert!(points.len() >= 20);
        let total = points.last().expect("last").dist_m;
        assert!((total - 445.0).abs() < 20.0);
        assert!(points[10].grade_pct > 5.0);
    }

    #[test]
    fn parse_epm_xml_maps_distance_time_and_elevation() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ergoplanet>
  <positions>
    <position distance="0" time="0.0" />
    <position distance="100" time="12.5" />
    <position distance="200" time="28.0" />
  </positions>
  <altitudes>
    <altitude distance="0" altitude="400.0" />
    <altitude distance="100" altitude="406.0" />
    <altitude distance="200" altitude="414.0" />
  </altitudes>
</ergoplanet>"#;

        let points = parse_epm_or_rlv_xml(xml).expect("parse epm");
        assert_eq!(points.len(), 3);
        assert_eq!(points[1].video_sec, Some(12.5));
        assert_eq!(points[2].alt_m, 414.0);

        let sampled = sample_at_distance(&points, 150.0).expect("sample");
        assert!((sampled.video_sec.expect("video_sec") - 20.25).abs() < 1e-6);
        assert!((sampled.alt_m - 410.0).abs() < 1e-6);
        assert!(sampled.local_filmed_speed_mps.expect("speed") > 5.0);
    }

    #[test]
    fn google_street_view_url_formats_cleanly() {
        let url = google_street_view_url(45.091, 6.068, 370.5, "TESTKEY");
        assert!(url.contains("location=45.091000,6.068000"));
        assert!(url.contains("heading=10.5"));
        assert!(url.contains("key=TESTKEY"));
    }
}
