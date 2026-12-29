use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::stream::{self, StreamExt};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};

use crate::demo::generate_route_thumbnail_svg;
use crate::elevation::{
    compute_grades_and_gain, haversine_distance_m, resample_track,
    smooth_elevation_savgol_with_distances, RawTrackPoint,
};
use crate::physics::CyclingPhysics;
use crate::storage::select_best_ride;
use crate::types::{
    Difficulty, ProfilePreviewPoint, RideRecord, RouteDetail, RoutePoint, RouteSummary, VisualMode,
};
use crate::{Result, VelowayError};

const RESAMPLE_STEP_M: f64 = 20.0;
const STREETVIEW_RESAMPLE_STEP_M: f64 = 10.0;
const REFERENCE_ESTIMATE_POWER_W: f64 = 180.0;
const CORRIDOR_LEN_M: f64 = 150.0;
const CORRIDOR_BBOX_PAD_DEG: f64 = 0.00045;
const CORRIDOR_COLLECTION_MAX_DIST_M: f64 = 60.0;
const CORRIDOR_PREFERRED_MAX_DIST_M: f64 = 85.0;
const CORRIDOR_ABSOLUTE_MAX_DIST_M: f64 = 120.0;
const ALIGNED_AZIMUTH_MAX_DEG: f64 = 75.0;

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
    #[serde(default, alias = "video_url")]
    pub video_url: Option<String>,
    #[serde(alias = "thumbnail_file")]
    pub thumbnail_file: Option<String>,
    #[serde(default, alias = "thumbnail_url")]
    pub thumbnail_url: Option<String>,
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

fn interpolate_video_sec_at(points: &[RoutePoint], dist_m: f64) -> Option<f64> {
    if points.is_empty() {
        return None;
    }
    if points.len() == 1 {
        return points[0].video_sec;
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
    match (p0.video_sec, p1.video_sec) {
        (Some(v0), Some(v1)) => Some(v0 + (v1 - v0) * t),
        (Some(v0), None) => Some(v0),
        (None, Some(v1)) => Some(v1),
        (None, None) => None,
    }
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

    let video_sec = match (p0.video_sec, p1.video_sec) {
        (Some(v0), Some(v1)) => Some(v0 + (v1 - v0) * t),
        (Some(v0), None) => Some(v0),
        (None, Some(v1)) => Some(v1),
        (None, None) => None,
    };

    let d_lo = (clamped_d - 60.0).max(min_d);
    let d_hi = (clamped_d + 60.0).min(max_d);

    let mut seg_speeds = Vec::new();
    let first_idx = points
        .partition_point(|p| p.dist_m < d_lo)
        .saturating_sub(1);
    let mut k = first_idx;
    while k + 1 < points.len() {
        let a = &points[k];
        let b = &points[k + 1];
        if a.dist_m >= d_hi {
            break;
        }
        if b.dist_m > d_lo {
            if let (Some(v0), Some(v1)) = (a.video_sec, b.video_sec) {
                let dd = b.dist_m - a.dist_m;
                let dv = v1 - v0;
                if dd > 1e-4 && dv > 0.01 {
                    let speed = dd / dv;
                    if (1.0..=25.0).contains(&speed) {
                        seg_speeds.push(speed);
                    }
                }
            }
        }
        k += 1;
    }

    let median_seg_speed = if !seg_speeds.is_empty() {
        seg_speeds.sort_by(|a, b| a.total_cmp(b));
        let mid = seg_speeds.len() / 2;
        if seg_speeds.len() % 2 == 1 {
            Some(seg_speeds[mid])
        } else {
            Some(0.5 * (seg_speeds[mid - 1] + seg_speeds[mid]))
        }
    } else {
        None
    };

    let window_span = d_hi - d_lo;
    let window_speed = median_seg_speed.or_else(|| {
        if window_span > 1e-3 {
            match (
                interpolate_video_sec_at(points, d_lo),
                interpolate_video_sec_at(points, d_hi),
            ) {
                (Some(v_lo), Some(v_hi)) => {
                    let dv = v_hi - v_lo;
                    if dv > 1e-3 {
                        Some((window_span / dv).clamp(0.8, 25.0))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            None
        }
    });

    let local_filmed_speed_mps = window_speed.or_else(|| match (p0.video_sec, p1.video_sec) {
        (Some(v0), Some(v1)) => {
            let dv = v1 - v0;
            if dv > 1e-4 && span > 1e-4 {
                Some((span / dv).clamp(0.8, 25.0))
            } else {
                None
            }
        }
        _ => None,
    });

    let mut best_near: Option<(f64, &str)> = None;
    let mut back_idx = i0;
    loop {
        let d = (clamped_d - points[back_idx].dist_m).abs();
        if d > 400.0 {
            break;
        }
        if let Some(ref url) = points[back_idx].pano_url {
            if best_near.is_none_or(|(best_d, _)| d < best_d) {
                best_near = Some((d, url.as_str()));
            }
            break;
        }
        if back_idx == 0 {
            break;
        }
        back_idx -= 1;
    }
    for p in &points[i1..] {
        let d = (p.dist_m - clamped_d).abs();
        if d > 400.0 {
            break;
        }
        if let Some(ref url) = p.pano_url {
            if best_near.is_none_or(|(best_d, _)| d < best_d) {
                best_near = Some((d, url.as_str()));
            }
            break;
        }
    }

    let current_pano_url = best_near
        .map(|(_, url)| url.to_string())
        .or_else(|| points[..=i0].iter().rev().find_map(|p| p.pano_url.clone()))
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
    parse_gpx_with_step(xml, RESAMPLE_STEP_M)
}

fn parse_gpx_with_step(xml: &str, step_m: f64) -> Result<Vec<RoutePoint>> {
    let mut reader = Reader::from_str(xml);
    let mut raw_parsed: Vec<(f64, f64, Option<f64>)> = Vec::new();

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
                        raw_parsed.push((lat, lon, None));
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if in_ele {
                    if let Ok(text) = e.unescape() {
                        if let Ok(val) = text.trim().parse::<f64>() {
                            if val.is_finite() {
                                current_ele = Some(val);
                            }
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
                        raw_parsed.push((lat, lon, current_ele));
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

    if raw_parsed.len() < 2 {
        return Err(VelowayError::InvalidRoute(
            "Le fichier GPX doit contenir au moins 2 points".to_string(),
        ));
    }

    let mut cum_dist = Vec::with_capacity(raw_parsed.len());
    cum_dist.push(0.0);
    for pair in raw_parsed.windows(2) {
        let seg = haversine_distance_m(pair[0].0, pair[0].1, pair[1].0, pair[1].1);
        let prev = cum_dist.last().copied().unwrap_or(0.0);
        cum_dist.push(prev + seg);
    }

    let valid_eles: Vec<(usize, f64, f64)> = raw_parsed
        .iter()
        .enumerate()
        .filter_map(|(idx, &(_, _, ele))| ele.map(|alt| (idx, cum_dist[idx], alt)))
        .collect();

    let mut raw_points = Vec::with_capacity(raw_parsed.len());
    for (idx, &(lat, lon, opt_ele)) in raw_parsed.iter().enumerate() {
        let alt_m = if let Some(alt) = opt_ele {
            alt
        } else if valid_eles.is_empty() {
            0.0
        } else {
            let pos = valid_eles.partition_point(|&(vi, _, _)| vi < idx);
            if pos == 0 {
                valid_eles[0].2
            } else if pos >= valid_eles.len() {
                valid_eles[valid_eles.len() - 1].2
            } else {
                let (_, d0, a0) = valid_eles[pos - 1];
                let (_, d1, a1) = valid_eles[pos];
                let span = d1 - d0;
                if span > 1e-6 {
                    a0 + (a1 - a0) * ((cum_dist[idx] - d0) / span)
                } else {
                    0.5 * (a0 + a1)
                }
            }
        };
        raw_points.push(RawTrackPoint { lat, lon, alt_m });
    }

    let mut resampled = resample_track(&raw_points, step_m);
    let dists: Vec<f64> = resampled.iter().map(|p| p.dist_m).collect();
    let altitudes: Vec<f64> = resampled.iter().map(|p| p.alt_m).collect();
    let smoothed = smooth_elevation_savgol_with_distances(&dists, &altitudes);
    for (pt, alt) in resampled.iter_mut().zip(smoothed) {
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
    collection: Option<String>,
    #[serde(default)]
    geometry: serde_json::Value,
    #[serde(default)]
    properties: serde_json::Value,
    #[serde(default)]
    assets: serde_json::Value,
    #[serde(default)]
    links: Vec<serde_json::Value>,
}

#[derive(Debug, Clone)]
struct ParsedPanoramaxPhoto {
    lat: f64,
    lon: f64,
    collection: Option<String>,
    azimuth_deg: Option<f64>,
    url: String,
}

#[derive(Debug, Clone, Copy)]
struct CorridorPoint {
    idx: usize,
    dist_m: f64,
    lat: f64,
    lon: f64,
    bearing_deg: f64,
    needs_pano: bool,
}

#[derive(Debug, Clone)]
struct CorridorBatch {
    points: Vec<CorridorPoint>,
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
}

fn angular_diff_deg(a: f64, b: f64) -> f64 {
    let mut diff = (a - b).rem_euclid(360.0);
    if diff > 180.0 {
        diff = 360.0 - diff;
    }
    diff
}

fn extract_feature_href(feature: &PanoramaxFeature) -> Option<&str> {
    feature
        .assets
        .get("sd")
        .and_then(|v| v.get("href"))
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("http"))
        .or_else(|| {
            feature
                .assets
                .get("hd")
                .and_then(|v| v.get("href"))
                .and_then(|v| v.as_str())
                .filter(|s| s.starts_with("http"))
        })
}

fn extract_feature_coords(feature: &PanoramaxFeature) -> Option<(f64, f64)> {
    let arr = feature.geometry.get("coordinates")?.as_array()?;
    if arr.len() < 2 {
        return None;
    }
    let lon = arr[0].as_f64()?;
    let lat = arr[1].as_f64()?;
    if lat.is_finite() && lon.is_finite() {
        Some((lat, lon))
    } else {
        None
    }
}

fn extract_feature_collection(feature: &PanoramaxFeature) -> Option<String> {
    if let Some(col) = feature
        .properties
        .get("collection")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(col.to_string());
    }
    if let Some(col) = feature
        .collection
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(col.to_string());
    }
    for link in &feature.links {
        if link.get("rel").and_then(|v| v.as_str()) == Some("collection") {
            if let Some(href) = link
                .get("href")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let id = href
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or(href);
                if !id.is_empty() {
                    return Some(id.to_string());
                }
            }
        }
    }
    None
}

fn parse_panoramax_feature(feature: &PanoramaxFeature) -> Option<ParsedPanoramaxPhoto> {
    let url = extract_feature_href(feature)?.to_string();
    let (lat, lon) = extract_feature_coords(feature)?;
    let collection = extract_feature_collection(feature);
    let azimuth_deg = feature
        .properties
        .get("view:azimuth")
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite());
    Some(ParsedPanoramaxPhoto {
        lat,
        lon,
        collection,
        azimuth_deg,
        url,
    })
}

fn select_dominant_collection(
    corridor_points: &[CorridorPoint],
    photos: &[ParsedPanoramaxPhoto],
) -> Option<String> {
    let mut by_collection: HashMap<&str, Vec<&ParsedPanoramaxPhoto>> = HashMap::new();
    for photo in photos {
        if let Some(ref col) = photo.collection {
            by_collection.entry(col.as_str()).or_default().push(photo);
        }
    }

    let mut best: Option<(f64, f64, &str)> = None;
    for (col_id, col_photos) in by_collection {
        let mut aligned_covered = 0usize;
        let mut untagged_covered = 0usize;
        let mut any_covered = 0usize;
        let mut dist_sum = 0.0_f64;

        for pt in corridor_points {
            let mut best_aligned_dist: Option<f64> = None;
            let mut best_untagged_dist: Option<f64> = None;
            let mut best_any_dist: Option<f64> = None;

            for photo in &col_photos {
                let d = haversine_distance_m(pt.lat, pt.lon, photo.lat, photo.lon);
                if d > CORRIDOR_COLLECTION_MAX_DIST_M {
                    continue;
                }
                if best_any_dist.is_none_or(|cur| d < cur) {
                    best_any_dist = Some(d);
                }
                match photo.azimuth_deg {
                    Some(az) if angular_diff_deg(az, pt.bearing_deg) <= ALIGNED_AZIMUTH_MAX_DEG => {
                        if best_aligned_dist.is_none_or(|cur| d < cur) {
                            best_aligned_dist = Some(d);
                        }
                    }
                    None => {
                        if best_untagged_dist.is_none_or(|cur| d < cur) {
                            best_untagged_dist = Some(d);
                        }
                    }
                    Some(_) => {}
                }
            }

            if let Some(d) = best_aligned_dist {
                aligned_covered += 1;
                any_covered += 1;
                dist_sum += d;
            } else if let Some(d) = best_untagged_dist {
                untagged_covered += 1;
                any_covered += 1;
                dist_sum += d;
            } else if let Some(d) = best_any_dist {
                any_covered += 1;
                dist_sum += d;
            }
        }

        if any_covered == 0 {
            continue;
        }

        let score = (aligned_covered as f64) * 10.0
            + (untagged_covered as f64) * 2.0
            + (any_covered as f64);
        let avg_dist = dist_sum / (any_covered as f64);

        let is_better = match best {
            None => true,
            Some((best_score, best_avg_dist, best_id)) => {
                if (score - best_score).abs() > 1e-6 {
                    score > best_score
                } else if (avg_dist - best_avg_dist).abs() > 1e-6 {
                    avg_dist < best_avg_dist
                } else {
                    col_id < best_id
                }
            }
        };

        if is_better {
            best = Some((score, avg_dist, col_id));
        }
    }

    best.map(|(_, _, col_id)| col_id.to_string())
}

fn score_corridor_photo(
    pt: &CorridorPoint,
    photo: &ParsedPanoramaxPhoto,
    dist_m: f64,
    dominant_collection: Option<&str>,
) -> f64 {
    let collection_penalty = match (dominant_collection, photo.collection.as_deref()) {
        (Some(dom), Some(col)) if dom == col => 0.0,
        (Some(_), _) => 10.0,
        (None, _) => 0.0,
    };

    let heading_penalty = match photo.azimuth_deg {
        Some(az) => {
            let diff = angular_diff_deg(az, pt.bearing_deg);
            if diff <= ALIGNED_AZIMUTH_MAX_DEG {
                diff * 0.25
            } else {
                80.0 + diff * 0.25
            }
        }
        None => 35.0,
    };

    dist_m + collection_penalty + heading_penalty
}

fn pick_best_corridor_photo<'a>(
    pt: &CorridorPoint,
    photos: &'a [ParsedPanoramaxPhoto],
    dominant_collection: Option<&str>,
    max_dist_m: f64,
) -> Option<&'a str> {
    let mut best: Option<(f64, &'a str)> = None;
    for photo in photos {
        let dist_m = haversine_distance_m(pt.lat, pt.lon, photo.lat, photo.lon);
        if dist_m > max_dist_m {
            continue;
        }
        let cost = score_corridor_photo(pt, photo, dist_m, dominant_collection);
        if best.is_none_or(|(best_cost, _)| cost < best_cost) {
            best = Some((cost, photo.url.as_str()));
        }
    }
    best.map(|(_, url)| url)
}

fn match_corridor_panoramas(
    corridor_points: &[CorridorPoint],
    photos: &[ParsedPanoramaxPhoto],
) -> Vec<(usize, String)> {
    if corridor_points.is_empty() || photos.is_empty() {
        return Vec::new();
    }

    let dominant_collection = select_dominant_collection(corridor_points, photos);
    let dom_ref = dominant_collection.as_deref();
    let mut matches = Vec::new();

    for pt in corridor_points {
        if !pt.needs_pano {
            continue;
        }
        let picked = pick_best_corridor_photo(pt, photos, dom_ref, CORRIDOR_PREFERRED_MAX_DIST_M)
            .or_else(|| {
                pick_best_corridor_photo(pt, photos, dom_ref, CORRIDOR_ABSOLUTE_MAX_DIST_M)
            });
        if let Some(url) = picked {
            matches.push((pt.idx, url.to_string()));
        }
    }

    matches
}

fn build_corridor_batches(
    points: &[RoutePoint],
    start_dist_m: f64,
    end_dist_m: f64,
    step_m: f64,
) -> Vec<CorridorBatch> {
    let span = (end_dist_m - start_dist_m).max(0.0);
    let max_bucket = ((span - 1e-6) / CORRIDOR_LEN_M).floor().max(0.0) as usize;
    let dense_mode = step_m <= 15.0;
    let sparse_spacing = step_m.max(20.0);

    let mut buckets: BTreeMap<usize, (Vec<CorridorPoint>, bool)> = BTreeMap::new();
    let mut last_covered_dist: Option<f64> = None;

    for (idx, p) in points.iter().enumerate() {
        if p.dist_m < start_dist_m || p.dist_m > end_dist_m {
            continue;
        }
        let rel = (p.dist_m - start_dist_m).max(0.0);
        let bucket = ((rel / CORRIDOR_LEN_M).floor() as usize).min(max_bucket);
        let entry = buckets.entry(bucket).or_insert_with(|| (Vec::new(), false));

        let needs_pano = p.pano_url.is_none();
        if p.pano_url.is_some() {
            last_covered_dist = Some(p.dist_m);
        } else if dense_mode || last_covered_dist.is_none_or(|d| p.dist_m - d >= sparse_spacing) {
            entry.1 = true;
            last_covered_dist = Some(p.dist_m);
        }

        entry.0.push(CorridorPoint {
            idx,
            dist_m: p.dist_m,
            lat: p.lat,
            lon: p.lon,
            bearing_deg: p.bearing_deg,
            needs_pano,
        });
    }

    let mut corridors = Vec::new();
    for (_bucket_idx, (pts, needs_fetch)) in buckets {
        if !needs_fetch || pts.is_empty() {
            continue;
        }
        let mut min_lat = f64::INFINITY;
        let mut max_lat = f64::NEG_INFINITY;
        let mut min_lon = f64::INFINITY;
        let mut max_lon = f64::NEG_INFINITY;
        for p in &pts {
            min_lat = min_lat.min(p.lat);
            max_lat = max_lat.max(p.lat);
            min_lon = min_lon.min(p.lon);
            max_lon = max_lon.max(p.lon);
        }
        let mid_lat = 0.5 * (min_lat + max_lat);
        let pad_lat = CORRIDOR_BBOX_PAD_DEG;
        let pad_lon = CORRIDOR_BBOX_PAD_DEG / mid_lat.to_radians().cos().abs().max(0.2);
        corridors.push(CorridorBatch {
            points: pts,
            min_lat: min_lat - pad_lat,
            max_lat: max_lat + pad_lat,
            min_lon: min_lon - pad_lon,
            max_lon: max_lon + pad_lon,
        });
    }

    corridors
}

fn extract_feature_distance_m(feature: &PanoramaxFeature, lat: f64, lon: f64) -> f64 {
    if let Some((feat_lat, feat_lon)) = extract_feature_coords(feature) {
        return haversine_distance_m(lat, lon, feat_lat, feat_lon);
    }
    150.0
}

fn select_best_panoramax_feature(
    features: &[PanoramaxFeature],
    lat: f64,
    lon: f64,
    bearing_deg: f64,
) -> Option<String> {
    let mut best: Option<(f64, String)> = None;
    for feature in features {
        let Some(href) = extract_feature_href(feature) else {
            continue;
        };

        let dist_m = extract_feature_distance_m(feature, lat, lon);
        let azimuth = feature
            .properties
            .get("view:azimuth")
            .and_then(|v| v.as_f64());

        let score = match azimuth {
            Some(az) => {
                let diff = angular_diff_deg(az, bearing_deg);
                if diff <= 75.0 {
                    dist_m + diff * 0.5
                } else {
                    500.0 + dist_m + diff * 0.5
                }
            }
            None => 400.0 + dist_m,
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

    async fn query_bbox(
        &self,
        lat: f64,
        lon: f64,
        bearing_deg: f64,
        radius_deg: f64,
    ) -> Option<String> {
        let delta_lat = radius_deg;
        let delta_lon = radius_deg / lat.to_radians().cos().abs().max(0.2);
        let bbox = format!(
            "{:.6},{:.6},{:.6},{:.6}",
            lon - delta_lon,
            lat - delta_lat,
            lon + delta_lon,
            lat + delta_lat
        );
        let url = format!("{}?bbox={bbox}&limit=20", self.base_url);
        let resp = self.client.get(&url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let parsed: PanoramaxSearchResponse = resp.json().await.ok()?;
        if parsed.features.is_empty() {
            return None;
        }
        select_best_panoramax_feature(&parsed.features, lat, lon, bearing_deg)
    }

    pub async fn fetch_nearest_panorama(
        &self,
        lat: f64,
        lon: f64,
        bearing_deg: f64,
    ) -> Option<String> {
        if let Some(url) = self.query_bbox(lat, lon, bearing_deg, 0.0008).await {
            return Some(url);
        }
        self.query_bbox(lat, lon, bearing_deg, 0.0025).await
    }

    pub async fn find_panorama(&self, lat: f64, lon: f64, bearing_deg: f64) -> Option<String> {
        self.fetch_nearest_panorama(lat, lon, bearing_deg).await
    }

    async fn fetch_corridor_photos(
        &self,
        min_lon: f64,
        min_lat: f64,
        max_lon: f64,
        max_lat: f64,
    ) -> Vec<ParsedPanoramaxPhoto> {
        let url = format!(
            "{}?bbox={min_lon:.6},{min_lat:.6},{max_lon:.6},{max_lat:.6}&limit=250",
            self.base_url
        );
        let Ok(resp) = self.client.get(&url).send().await else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(parsed) = resp.json::<PanoramaxSearchResponse>().await else {
            return Vec::new();
        };
        parsed
            .features
            .iter()
            .filter_map(parse_panoramax_feature)
            .collect()
    }

    pub async fn populate_window(
        &self,
        points: &mut [RoutePoint],
        start_dist_m: f64,
        end_dist_m: f64,
        step_m: f64,
    ) -> Vec<(usize, String)> {
        if points.is_empty() || end_dist_m < start_dist_m {
            return Vec::new();
        }

        let corridors = build_corridor_batches(points, start_dist_m, end_dist_m, step_m);
        if corridors.is_empty() {
            return Vec::new();
        }

        let fallback_spacing = step_m.max(100.0);
        let fetched_batches: Vec<Vec<(usize, String)>> = stream::iter(corridors)
            .map(|corridor| async move {
                let photos = self
                    .fetch_corridor_photos(
                        corridor.min_lon,
                        corridor.min_lat,
                        corridor.max_lon,
                        corridor.max_lat,
                    )
                    .await;

                if !photos.is_empty() {
                    return match_corridor_panoramas(&corridor.points, &photos);
                }

                let mut sampled = Vec::new();
                let mut last_dist: Option<f64> = None;
                for pt in &corridor.points {
                    if !pt.needs_pano {
                        continue;
                    }
                    if last_dist.is_none_or(|d| pt.dist_m - d >= fallback_spacing) {
                        sampled.push(*pt);
                        last_dist = Some(pt.dist_m);
                    }
                }

                let mut fallback_matches = Vec::new();
                for pt in sampled {
                    if let Some(url) = self
                        .fetch_nearest_panorama(pt.lat, pt.lon, pt.bearing_deg)
                        .await
                    {
                        fallback_matches.push((pt.idx, url));
                    }
                }
                fallback_matches
            })
            .buffer_unordered(5)
            .collect()
            .await;

        let mut updates: Vec<(usize, String)> = Vec::new();
        for batch in fetched_batches {
            for (idx, url) in batch {
                if let Some(point) = points.get_mut(idx) {
                    if point.pano_url.is_none() {
                        point.pano_url = Some(url.clone());
                        updates.push((idx, url));
                    }
                }
            }
        }

        updates.sort_by_key(|(idx, _)| *idx);
        updates
    }

    pub async fn populate_route_panoramas(
        &self,
        points: &mut [RoutePoint],
        min_spacing_m: f64,
    ) -> usize {
        if points.is_empty() {
            return 0;
        }
        let spacing = min_spacing_m.max(10.0);
        let max_dist = points
            .last()
            .map(|p| p.dist_m)
            .unwrap_or(0.0)
            .min((spacing * 60.0).max(2000.0));
        let updates = self.populate_window(points, 0.0, max_dist, spacing).await;
        updates.len()
    }
}

#[derive(Debug, Deserialize)]
struct OsrmRouteResponse {
    #[serde(default)]
    routes: Vec<OsrmRouteItem>,
}

#[derive(Debug, Deserialize)]
struct OsrmRouteItem {
    geometry: OsrmGeometry,
}

#[derive(Debug, Deserialize)]
struct OsrmGeometry {
    #[serde(default)]
    coordinates: Vec<[f64; 2]>,
}

fn select_osrm_waypoints(anchors: &[(f64, f64, f64)]) -> Vec<(f64, f64, f64)> {
    let n = anchors.len();
    if n <= 4 {
        return anchors.to_vec();
    }
    let mut anchor_total = 0.0;
    for pair in anchors.windows(2) {
        anchor_total += haversine_distance_m(pair[0].0, pair[0].1, pair[1].0, pair[1].1);
    }
    let direct_end = haversine_distance_m(
        anchors[0].0,
        anchors[0].1,
        anchors[n - 1].0,
        anchors[n - 1].1,
    );
    if anchor_total > 100.0 && direct_end < anchor_total * 0.35 {
        vec![anchors[0], anchors[n / 2], anchors[n - 1]]
    } else {
        vec![anchors[0], anchors[n - 1]]
    }
}

fn project_osrm_coordinates_onto_anchors(
    coords: &[[f64; 2]],
    anchors: &[(f64, f64, f64)],
) -> Option<Vec<RawTrackPoint>> {
    if coords.len() < 2 || anchors.len() < 2 {
        return None;
    }

    let mut anchor_cum = Vec::with_capacity(anchors.len());
    anchor_cum.push(0.0);
    for pair in anchors.windows(2) {
        let seg = haversine_distance_m(pair[0].0, pair[0].1, pair[1].0, pair[1].1);
        let prev = anchor_cum.last().copied().unwrap_or(0.0);
        anchor_cum.push(prev + seg);
    }
    let anchor_total = anchor_cum.last().copied().unwrap_or(0.0);

    let mut osrm_cum = Vec::with_capacity(coords.len());
    osrm_cum.push(0.0);
    for pair in coords.windows(2) {
        let seg = haversine_distance_m(pair[0][1], pair[0][0], pair[1][1], pair[1][0]);
        let prev = osrm_cum.last().copied().unwrap_or(0.0);
        osrm_cum.push(prev + seg);
    }
    let osrm_total = osrm_cum.last().copied().unwrap_or(0.0);
    if osrm_total < 50.0 {
        return None;
    }
    if anchor_total > 500.0 && osrm_total > anchor_total * 3.0 && osrm_total > 50_000.0 {
        return None;
    }

    let anchor_profile: Vec<(f64, f64)> = anchor_cum
        .into_iter()
        .zip(anchors.iter().map(|a| a.2))
        .collect();

    let mut raw = Vec::with_capacity(coords.len());
    for (coord, dist) in coords.iter().zip(osrm_cum) {
        let frac = (dist / osrm_total).clamp(0.0, 1.0);
        let target_anchor_dist = frac * anchor_total;
        let alt_m = interpolate_table(&anchor_profile, target_anchor_dist).unwrap_or(anchors[0].2);
        raw.push(RawTrackPoint {
            lat: coord[1],
            lon: coord[0],
            alt_m,
        });
    }

    Some(raw)
}

pub async fn fetch_osrm_road_track(anchors: &[(f64, f64, f64)]) -> Option<Vec<RawTrackPoint>> {
    if anchors.len() < 2 {
        return None;
    }
    let waypoints = select_osrm_waypoints(anchors);
    let coords_param = waypoints
        .iter()
        .map(|&(lat, lon, _)| format!("{lon:.6},{lat:.6}"))
        .collect::<Vec<_>>()
        .join(";");
    let url = format!(
        "https://router.project-osrm.org/route/v1/driving/{coords_param}?overview=full&geometries=geojson"
    );

    let client = reqwest::Client::builder()
        .user_agent("Veloway/0.1 (indoor cycling simulator)")
        .timeout(Duration::from_secs(6))
        .build()
        .ok()?;
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let parsed: OsrmRouteResponse = resp.json().await.ok()?;
    let route = parsed.routes.first()?;
    project_osrm_coordinates_onto_anchors(&route.geometry.coordinates, anchors)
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

    fn format_local_media_url(route_id: &str, file: &str, media_base_url: Option<&str>) -> String {
        if let Some(base) = media_base_url {
            format!("{}/{}/{file}", base.trim_end_matches('/'), route_id)
        } else {
            file.to_string()
        }
    }

    fn is_raster_image(filename: &str) -> bool {
        let lower = filename.to_ascii_lowercase();
        lower.ends_with(".jpg")
            || lower.ends_with(".jpeg")
            || lower.ends_with(".png")
            || lower.ends_with(".webp")
    }

    fn resolve_thumbnail_url(
        &self,
        manifest: &RouteManifest,
        media_base_url: Option<&str>,
    ) -> Option<String> {
        let local_file = manifest
            .thumbnail_file
            .as_deref()
            .filter(|file| self.route_dir(&manifest.id).join(file).is_file());
        let remote_url = manifest
            .thumbnail_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty());

        match local_file {
            Some(file) if Self::is_raster_image(file) || remote_url.is_none() => Some(
                Self::format_local_media_url(&manifest.id, file, media_base_url),
            ),
            _ => remote_url.map(ToString::to_string),
        }
    }

    fn resolve_video_url(
        &self,
        manifest: &RouteManifest,
        media_base_url: Option<&str>,
    ) -> Option<String> {
        let local_file = manifest
            .video_file
            .as_deref()
            .filter(|file| self.route_dir(&manifest.id).join(file).is_file());
        if let Some(file) = local_file {
            return Some(Self::format_local_media_url(
                &manifest.id,
                file,
                media_base_url,
            ));
        }
        let remote = manifest
            .video_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())?;
        if remote.starts_with("zipstream://") {
            if let Some(base) = media_base_url {
                return Some(format!(
                    "{}/zip-stream/{}",
                    base.trim_end_matches('/'),
                    manifest.id
                ));
            }
        }
        if remote.starts_with("youtube://") {
            return Some(remote.to_string());
        }
        if remote.starts_with("http://") || remote.starts_with("https://") {
            if let Some(base) = media_base_url {
                return Some(format!(
                    "{}/remote-stream/{}",
                    base.trim_end_matches('/'),
                    manifest.id
                ));
            }
        }
        Some(remote.to_string())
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
        let thumbnail_url = self.resolve_thumbnail_url(manifest, media_base_url);
        let route_dir = self.route_dir(&manifest.id);
        let video_cached_local = manifest
            .video_file
            .as_deref()
            .is_some_and(|file| route_dir.join(file).is_file());
        let video_optimized_60fps =
            video_cached_local && manifest.video_file.as_deref() == Some("video_60fps.mp4");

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
            resume_distance_m: None,
            video_cached_local,
            video_optimized_60fps,
        }
    }

    pub fn apply_checkpoint(summary: &mut RouteSummary, checkpoints: &HashMap<String, f64>) {
        summary.resume_distance_m = checkpoints
            .get(&summary.id)
            .copied()
            .filter(|&d| d > 0.0 && d < summary.distance_m);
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
        let video_url = self.resolve_video_url(manifest, media_base_url);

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
        let mut points = parse_gpx_with_step(gpx_xml, STREETVIEW_RESAMPLE_STEP_M)?;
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
            video_url: None,
            thumbnail_file: Some("thumb.svg".to_string()),
            thumbnail_url: None,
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

    #[test]
    fn summary_and_detail_prefer_remote_thumbnail_over_svg_and_local_raster_over_remote() {
        let dir = tempfile::tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let route_dir = library.route_dir("test-route");
        fs::create_dir_all(&route_dir).expect("mkdir");
        fs::write(route_dir.join("thumb.svg"), "<svg/>").expect("write svg");

        let mut manifest = RouteManifest {
            id: "test-route".to_string(),
            name: "Test".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 1000.0,
            elevation_gain_m: 100.0,
            max_grade_pct: 8.0,
            avg_grade_pct: 5.0,
            difficulty: Difficulty::Vallonne,
            video_file: None,
            video_url: Some("https://videos.incyclist-cdn.com/FR_Landes.mp4".to_string()),
            thumbnail_file: Some("thumb.svg".to_string()),
            thumbnail_url: Some("https://videos.incyclist.com/FR_Landes_preview.png".to_string()),
            points: Vec::new(),
        };

        let favs = HashSet::new();
        let detail = library.build_detail(&manifest, &favs, &[], Some("/media"));
        assert_eq!(
            detail.summary.thumbnail_url.as_deref(),
            Some("https://videos.incyclist.com/FR_Landes_preview.png")
        );
        assert_eq!(
            detail.video_url.as_deref(),
            Some("/media/remote-stream/test-route")
        );
        assert!(!detail.summary.video_cached_local);
        assert!(!detail.summary.video_optimized_60fps);

        fs::write(route_dir.join("thumb.jpg"), b"jpg").expect("write jpg");
        fs::write(route_dir.join("video.mp4"), b"mp4").expect("write mp4");
        manifest.thumbnail_file = Some("thumb.jpg".to_string());
        manifest.video_file = Some("video.mp4".to_string());

        let detail_local = library.build_detail(&manifest, &favs, &[], Some("/media"));
        assert_eq!(
            detail_local.summary.thumbnail_url.as_deref(),
            Some("/media/test-route/thumb.jpg")
        );
        assert_eq!(
            detail_local.video_url.as_deref(),
            Some("/media/test-route/video.mp4")
        );
        assert!(detail_local.summary.video_cached_local);
        assert!(!detail_local.summary.video_optimized_60fps);

        fs::write(route_dir.join("video_60fps.mp4"), b"mp4").expect("write 60fps mp4");
        manifest.video_file = Some("video_60fps.mp4".to_string());
        let detail_60fps = library.build_detail(&manifest, &favs, &[], Some("/media"));
        assert!(detail_60fps.summary.video_cached_local);
        assert!(detail_60fps.summary.video_optimized_60fps);
        assert_eq!(
            detail_60fps.video_url.as_deref(),
            Some("/media/test-route/video_60fps.mp4")
        );

        manifest.video_file = Some("video.mp4".to_string());
        let detail_no_base = library.build_detail(&manifest, &favs, &[], None);
        assert_eq!(
            detail_no_base.summary.thumbnail_url.as_deref(),
            Some("thumb.jpg")
        );
        assert_eq!(detail_no_base.video_url.as_deref(), Some("video.mp4"));
    }

    #[test]
    fn detail_resolves_zipstream_and_preserves_youtube_urls() {
        let dir = tempfile::tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let favs = HashSet::new();

        let zip_manifest = RouteManifest {
            id: "zipstream-fr-col-de-pennes".to_string(),
            name: "Col de Pennes".to_string(),
            region: "Drôme · Vercors".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 46_200.0,
            elevation_gain_m: 1_177.0,
            max_grade_pct: 9.0,
            avg_grade_pct: 5.0,
            difficulty: Difficulty::Montagne,
            video_file: None,
            video_url: Some("zipstream://local".to_string()),
            thumbnail_file: None,
            thumbnail_url: Some(
                "https://cycling.vangestel.online/img/col_de_pennes_tn.jpg".to_string(),
            ),
            points: Vec::new(),
        };
        let zip_detail = library.build_detail(&zip_manifest, &favs, &[], Some("/media"));
        assert_eq!(
            zip_detail.video_url.as_deref(),
            Some("/media/zip-stream/zipstream-fr-col-de-pennes")
        );
        let zip_tauri = library.build_detail(
            &zip_manifest,
            &favs,
            &[],
            Some("http://127.0.0.1:42000/media/"),
        );
        assert_eq!(
            zip_tauri.video_url.as_deref(),
            Some("http://127.0.0.1:42000/media/zip-stream/zipstream-fr-col-de-pennes")
        );

        let yt_manifest = RouteManifest {
            id: "yt-alpe-dhuez".to_string(),
            name: "Alpe d'Huez".to_string(),
            region: "Isère · Oisans".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 15_100.0,
            elevation_gain_m: 1_071.0,
            max_grade_pct: 12.0,
            avg_grade_pct: 8.1,
            difficulty: Difficulty::Montagne,
            video_file: None,
            video_url: Some("youtube://X9pjATWhGas?start=24".to_string()),
            thumbnail_file: None,
            thumbnail_url: Some("https://i.ytimg.com/vi/X9pjATWhGas/hqdefault.jpg".to_string()),
            points: Vec::new(),
        };
        let yt_detail = library.build_detail(&yt_manifest, &favs, &[], Some("/media"));
        assert_eq!(
            yt_detail.video_url.as_deref(),
            Some("youtube://X9pjATWhGas?start=24")
        );
    }

    #[test]
    fn panoramax_scoring_prefers_aligned_and_keeps_unaligned_fallback() {
        let unaligned_close: PanoramaxFeature = serde_json::from_value(serde_json::json!({
            "geometry": { "type": "Point", "coordinates": [6.0308, 45.0558] },
            "properties": { "view:azimuth": 180.0 },
            "assets": { "sd": { "href": "https://panoramax.ign.fr/unaligned.jpg" } }
        }))
        .expect("feature 1");
        let aligned_near: PanoramaxFeature = serde_json::from_value(serde_json::json!({
            "geometry": { "type": "Point", "coordinates": [6.0310, 45.0560] },
            "properties": { "view:azimuth": 35.0 },
            "assets": { "sd": { "href": "https://panoramax.ign.fr/aligned.jpg" } }
        }))
        .expect("feature 2");

        let picked =
            select_best_panoramax_feature(&[unaligned_close, aligned_near], 45.0558, 6.0308, 40.0);
        assert_eq!(
            picked.as_deref(),
            Some("https://panoramax.ign.fr/aligned.jpg")
        );

        let only_unaligned: PanoramaxFeature = serde_json::from_value(serde_json::json!({
            "geometry": { "type": "Point", "coordinates": [6.0309, 45.0559] },
            "properties": { "view:azimuth": 220.0 },
            "assets": { "hd": { "href": "https://panoramax.ign.fr/fallback.jpg" } }
        }))
        .expect("feature 3");
        let fallback = select_best_panoramax_feature(&[only_unaligned], 45.0558, 6.0308, 40.0);
        assert_eq!(
            fallback.as_deref(),
            Some("https://panoramax.ign.fr/fallback.jpg")
        );
    }

    #[test]
    fn sample_at_distance_picks_closest_panorama_within_400m() {
        let mut pts = Vec::new();
        for i in 0..30 {
            pts.push(RoutePoint {
                dist_m: (i as f64) * 20.0,
                lat: 45.0,
                lon: 6.0,
                alt_m: 500.0,
                grade_pct: 5.0,
                bearing_deg: 90.0,
                video_sec: None,
                pano_url: None,
            });
        }
        pts[0].pano_url = Some("https://panoramax.ign.fr/p0.jpg".to_string());
        pts[15].pano_url = Some("https://panoramax.ign.fr/p300.jpg".to_string());

        let sampled = sample_at_distance(&pts, 260.0).expect("sample");
        assert_eq!(
            sampled.current_pano_url.as_deref(),
            Some("https://panoramax.ign.fr/p300.jpg")
        );
    }

    #[test]
    fn osrm_projection_maps_elevation_profile_cleanly() {
        let anchors = [(45.0, 6.0, 500.0), (45.01, 6.0, 700.0)];
        let coords = [[6.0, 45.0], [6.0, 45.005], [6.0, 45.01]];
        let projected =
            project_osrm_coordinates_onto_anchors(&coords, &anchors).expect("projected");
        assert_eq!(projected.len(), 3);
        assert!((projected[0].alt_m - 500.0).abs() < 1e-6);
        assert!((projected[1].alt_m - 600.0).abs() < 1.0);
        assert!((projected[2].alt_m - 700.0).abs() < 1e-6);
    }

    #[test]
    fn corridor_matcher_prefers_dominant_aligned_collection_and_orders_consecutive_photos() {
        let corridor_points: Vec<CorridorPoint> = (0..10)
            .map(|i| CorridorPoint {
                idx: i,
                dist_m: (i as f64) * 10.0,
                lat: 45.0000 + (i as f64) * 0.00009,
                lon: 6.0000,
                bearing_deg: 0.0,
                needs_pano: true,
            })
            .collect();

        let mut features: Vec<PanoramaxFeature> = Vec::new();
        for i in 0..10 {
            let lat = 45.0000 + (i as f64) * 0.00009;
            let dom_value = if i % 2 == 0 {
                serde_json::json!({
                    "geometry": { "type": "Point", "coordinates": [6.00007, lat] },
                    "properties": { "collection": "seq-dominant", "view:azimuth": 5.0 },
                    "assets": { "sd": { "href": format!("https://panoramax.ign.fr/dom-{i}.jpg") } }
                })
            } else {
                serde_json::json!({
                    "geometry": { "type": "Point", "coordinates": [6.00007, lat] },
                    "properties": { "view:azimuth": 5.0 },
                    "links": [{ "rel": "collection", "href": "https://api.panoramax.xyz/api/collections/seq-dominant" }],
                    "assets": { "hd": { "href": format!("https://panoramax.ign.fr/dom-{i}.jpg") } }
                })
            };
            features.push(serde_json::from_value(dom_value).expect("dominant feature"));

            let opp_value = serde_json::json!({
                "geometry": { "type": "Point", "coordinates": [6.0000, lat] },
                "properties": { "collection": "seq-opposite", "view:azimuth": 185.0 },
                "assets": { "sd": { "href": format!("https://panoramax.ign.fr/opp-{i}.jpg") } }
            });
            features.push(serde_json::from_value(opp_value).expect("opposite feature"));
        }

        for i in 0..3 {
            let lat = 45.0000 + (i as f64) * 0.00009;
            let other_value = serde_json::json!({
                "geometry": { "type": "Point", "coordinates": [6.00001, lat] },
                "properties": { "collection": "seq-other-aligned", "view:azimuth": 2.0 },
                "assets": { "sd": { "href": format!("https://panoramax.ign.fr/other-{i}.jpg") } }
            });
            features.push(serde_json::from_value(other_value).expect("other feature"));
        }

        let photos: Vec<ParsedPanoramaxPhoto> = features
            .iter()
            .filter_map(parse_panoramax_feature)
            .collect();
        let matched = match_corridor_panoramas(&corridor_points, &photos);

        assert_eq!(matched.len(), 10);
        let mut distinct = HashSet::new();
        for (i, (idx, url)) in matched.iter().enumerate() {
            assert_eq!(*idx, i);
            assert_eq!(url, &format!("https://panoramax.ign.fr/dom-{i}.jpg"));
            distinct.insert(url.as_str());
        }
        assert_eq!(distinct.len(), 10);
    }

    #[test]
    fn corridor_matcher_respects_120m_max_distance_and_85m_fallback() {
        let corridor_points = vec![
            CorridorPoint {
                idx: 0,
                dist_m: 0.0,
                lat: 45.0000,
                lon: 6.0000,
                bearing_deg: 0.0,
                needs_pano: true,
            },
            CorridorPoint {
                idx: 1,
                dist_m: 300.0,
                lat: 45.0027,
                lon: 6.0000,
                bearing_deg: 0.0,
                needs_pano: true,
            },
        ];

        let photos = vec![ParsedPanoramaxPhoto {
            lat: 45.0009,
            lon: 6.0000,
            collection: Some("seq-1".to_string()),
            azimuth_deg: Some(0.0),
            url: "https://panoramax.ign.fr/mid.jpg".to_string(),
        }];

        let matched = match_corridor_panoramas(&corridor_points, &photos);
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].0, 0);
        assert_eq!(matched[0].1, "https://panoramax.ign.fr/mid.jpg");
    }

    #[test]
    fn import_gpx_streetview_resamples_at_10m_spacing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let gpx = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1">
  <trk><name>Dense Climb</name><trkseg>
    <trkpt lat="45.0000" lon="6.0000"><ele>500.0</ele></trkpt>
    <trkpt lat="45.0010" lon="6.0000"><ele>508.0</ele></trkpt>
    <trkpt lat="45.0020" lon="6.0000"><ele>516.0</ele></trkpt>
    <trkpt lat="45.0030" lon="6.0000"><ele>524.0</ele></trkpt>
    <trkpt lat="45.0040" lon="6.0000"><ele>532.0</ele></trkpt>
  </trkseg></trk>
</gpx>"#;

        let manifest = library
            .import_gpx_streetview("Dense Climb", "Alpes", "France", gpx)
            .expect("import gpx");
        assert!(manifest.points.len() >= 40);
        assert!((manifest.points[1].dist_m - 10.0).abs() < 1e-6);
    }

    #[test]
    fn sample_at_distance_120m_window_resists_single_point_timestamp_jitter() {
        let mut points = Vec::new();
        for i in 0..=40 {
            let dist_m = (i as f64) * 10.0;
            let mut video_sec = dist_m / 8.0;
            if i == 20 {
                video_sec += 0.9;
            }
            points.push(RoutePoint {
                dist_m,
                lat: 45.0,
                lon: 6.0,
                alt_m: 500.0,
                grade_pct: 4.0,
                bearing_deg: 0.0,
                video_sec: Some(video_sec),
                pano_url: None,
            });
        }

        let sampled_at_jitter = sample_at_distance(&points, 200.0).expect("sample at 200m");
        let speed = sampled_at_jitter
            .local_filmed_speed_mps
            .expect("filmed speed");
        assert!(
            (speed - 8.0).abs() < 0.05,
            "expected smoothed speed near 8.0 m/s, got {speed}"
        );

        let sampled_neighbor = sample_at_distance(&points, 205.0).expect("sample at 205m");
        let speed_neighbor = sampled_neighbor
            .local_filmed_speed_mps
            .expect("filmed speed neighbor");
        assert!(
            (speed_neighbor - 8.0).abs() < 0.05,
            "expected smoothed neighbor speed near 8.0 m/s, got {speed_neighbor}"
        );
    }

    #[test]
    fn sample_at_distance_median_speed_ignores_43s_filmer_stop() {
        let mut points = Vec::new();
        let mut dist_m = 0.0;
        let mut video_sec = 0.0;
        for i in 0..=30 {
            points.push(RoutePoint {
                dist_m,
                lat: 45.0,
                lon: 6.0,
                alt_m: 500.0,
                grade_pct: 2.0,
                bearing_deg: 0.0,
                video_sec: Some(video_sec),
                pano_url: None,
            });
            if i == 15 {
                dist_m += 1.0;
                video_sec += 43.0;
            } else {
                dist_m += 20.0;
                video_sec += 2.5;
            }
        }

        let sampled = sample_at_distance(&points, 300.5).expect("sample around filmer stop");
        let speed = sampled.local_filmed_speed_mps.expect("filmed speed");
        assert!(
            (speed - 8.0).abs() < 0.2,
            "filmer stop must not drag local speed down, expected ~8.0 m/s, got {speed}"
        );
    }

    #[test]
    fn parse_gpx_interpolates_missing_ele_tags_without_zero_drop() {
        let gpx = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1">
  <trk><name>Missing Ele</name><trkseg>
    <trkpt lat="45.0000" lon="6.0000"/>
    <trkpt lat="45.0010" lon="6.0000"><ele>500.0</ele></trkpt>
    <trkpt lat="45.0020" lon="6.0000"/>
    <trkpt lat="45.0030" lon="6.0000"><ele>520.0</ele></trkpt>
    <trkpt lat="45.0040" lon="6.0000"/>
  </trkseg></trk>
</gpx>"#;

        let points = parse_gpx(gpx).expect("parse gpx with missing ele");
        assert!(
            points.iter().all(|p| p.alt_m >= 495.0 && p.alt_m <= 525.0),
            "missing <ele> must be interpolated instead of defaulting to 0m"
        );
        assert!(
            points.iter().all(|p| p.grade_pct.abs() < 15.0),
            "missing <ele> must not cause extreme grade spikes"
        );
    }
}
