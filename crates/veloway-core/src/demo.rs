use std::collections::HashSet;
use std::fs;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tracing::warn;

use crate::catalog::{
    fetch_playable_streaming_targets, infer_region_for_title,
    install_incyclist_api_route_with_client, known_preview_url_for_id, map_country_code,
    normalize_incyclist_title, StreamingRouteTarget,
};
use crate::elevation::{
    bearing_deg, compute_grades_and_gain, resample_track, smooth_elevation_savgol,
    smooth_elevation_savgol_with_distances, RawTrackPoint,
};
use crate::french_catalog::{
    french_youtube_starter_specs, install_youtube_hd_route_with_client, FrenchYouTubeSpec,
};
use crate::route::{RouteLibrary, RouteManifest};
use crate::types::{RoutePoint, VisualMode};
use crate::zip_stream::{
    install_remote_zip_stream_route_with_client, ZipStreamSpec, BUILTIN_ZIP_STREAM_SPECS,
};
use crate::Result;

const MIN_REAL_VIDEO_BYTES: u64 = 15_000_000;
const STREETVIEW_RESAMPLE_STEP_M: f64 = 10.0;
const MIN_LEGACY_VG_DISTINCT_PANOS: usize = 10;
const STARTER_INSTALL_CONCURRENCY: usize = 4;
const LEGACY_PHOTO_STARTER_IDS: [&str; 3] = [
    "alpe-dhuez-21-virages",
    "col-du-galibier-lautaret",
    "corniche-dor-esterel",
];

const ALPE_WAYPOINTS: [(f64, f64, f64); 25] = [
    (45.0558, 6.0308, 720.0),
    (45.0598, 6.0345, 775.0),
    (45.0630, 6.0398, 835.0),
    (45.0652, 6.0365, 888.0),
    (45.0680, 6.0422, 945.0),
    (45.0702, 6.0385, 995.0),
    (45.0728, 6.0450, 1052.0),
    (45.0748, 6.0410, 1105.0),
    (45.0772, 6.0472, 1160.0),
    (45.0790, 6.0432, 1210.0),
    (45.0815, 6.0498, 1265.0),
    (45.0832, 6.0458, 1315.0),
    (45.0852, 6.0522, 1365.0),
    (45.0868, 6.0485, 1412.0),
    (45.0882, 6.0552, 1460.0),
    (45.0855, 6.0590, 1502.0),
    (45.0888, 6.0620, 1545.0),
    (45.0858, 6.0652, 1590.0),
    (45.0890, 6.0682, 1638.0),
    (45.0862, 6.0715, 1685.0),
    (45.0895, 6.0742, 1730.0),
    (45.0915, 6.0712, 1770.0),
    (45.0938, 6.0750, 1805.0),
    (45.0920, 6.0702, 1825.0),
    (45.0910, 6.0680, 1840.0),
];

const CORNICHE_WAYPOINTS: [(f64, f64, f64); 19] = [
    (43.4180, 6.8070, 12.0),
    (43.4152, 6.8195, 28.0),
    (43.4138, 6.8325, 42.0),
    (43.4165, 6.8450, 18.0),
    (43.4220, 6.8548, 8.0),
    (43.4288, 6.8625, 36.0),
    (43.4310, 6.8745, 58.0),
    (43.4342, 6.8855, 24.0),
    (43.4395, 6.8935, 14.0),
    (43.4455, 6.9012, 48.0),
    (43.4502, 6.9085, 64.0),
    (43.4555, 6.9150, 32.0),
    (43.4612, 6.9195, 22.0),
    (43.4660, 6.9245, 52.0),
    (43.4708, 6.9290, 74.0),
    (43.4755, 6.9328, 40.0),
    (43.4805, 6.9372, 26.0),
    (43.4860, 6.9425, 56.0),
    (43.4925, 6.9485, 35.0),
];

const GALIBIER_WAYPOINTS: [(f64, f64, f64); 15] = [
    (45.0353, 6.4050, 2057.0),
    (45.0398, 6.4095, 2095.0),
    (45.0438, 6.4148, 2138.0),
    (45.0472, 6.4105, 2180.0),
    (45.0508, 6.4162, 2228.0),
    (45.0532, 6.4112, 2274.0),
    (45.0562, 6.4175, 2325.0),
    (45.0585, 6.4125, 2372.0),
    (45.0608, 6.4182, 2420.0),
    (45.0628, 6.4132, 2468.0),
    (45.0642, 6.4178, 2515.0),
    (45.0655, 6.4128, 2558.0),
    (45.0645, 6.4098, 2595.0),
    (45.0658, 6.4062, 2622.0),
    (45.0641, 6.4077, 2642.0),
];

const VENTOUX_WAYPOINTS: [(f64, f64, f64); 18] = [
    (44.1225, 5.1795, 300.0),
    (44.1295, 5.1950, 390.0),
    (44.1368, 5.2110, 485.0),
    (44.1425, 5.2260, 590.0),
    (44.1490, 5.2410, 710.0),
    (44.1552, 5.2555, 835.0),
    (44.1610, 5.2685, 960.0),
    (44.1655, 5.2800, 1085.0),
    (44.1695, 5.2910, 1210.0),
    (44.1720, 5.3005, 1320.0),
    (44.1748, 5.3095, 1418.0),
    (44.1765, 5.3010, 1495.0),
    (44.1782, 5.2925, 1575.0),
    (44.1760, 5.2845, 1650.0),
    (44.1745, 5.2785, 1725.0),
    (44.1732, 5.2740, 1795.0),
    (44.1740, 5.2768, 1858.0),
    (44.1736, 5.2786, 1910.0),
];

const VERDON_WAYPOINTS: [(f64, f64, f64); 14] = [
    (43.8465, 6.3220, 910.0),
    (43.8380, 6.3340, 955.0),
    (43.8295, 6.3455, 1020.0),
    (43.8215, 6.3560, 1110.0),
    (43.8130, 6.3645, 1185.0),
    (43.8065, 6.3735, 1260.0),
    (43.8010, 6.3820, 1310.0),
    (43.7965, 6.3710, 1245.0),
    (43.7930, 6.3590, 1160.0),
    (43.7955, 6.3465, 1090.0),
    (43.8020, 6.3350, 1030.0),
    (43.8125, 6.3250, 985.0),
    (43.8255, 6.3190, 945.0),
    (43.8385, 6.3195, 920.0),
];

fn build_manifest_from_raw(
    id: &str,
    name: &str,
    region: &str,
    country: &str,
    raw: &[RawTrackPoint],
) -> RouteManifest {
    let mut points = resample_track(raw, STREETVIEW_RESAMPLE_STEP_M);
    let alts: Vec<f64> = points.iter().map(|p| p.alt_m).collect();
    let smoothed = smooth_elevation_savgol(&alts);
    for (p, alt) in points.iter_mut().zip(smoothed) {
        p.alt_m = alt;
    }
    let stats = compute_grades_and_gain(&mut points);
    let distance_m = points.last().map(|p| p.dist_m).unwrap_or(0.0);

    RouteManifest {
        id: id.to_string(),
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
    }
}

fn build_manifest_from_waypoints(
    id: &str,
    name: &str,
    region: &str,
    country: &str,
    waypoints: &[(f64, f64, f64)],
) -> RouteManifest {
    let raw: Vec<RawTrackPoint> = waypoints
        .iter()
        .map(|&(lat, lon, alt_m)| RawTrackPoint { lat, lon, alt_m })
        .collect();
    build_manifest_from_raw(id, name, region, country, &raw)
}

pub fn build_alpe_dhuez_manifest() -> RouteManifest {
    build_manifest_from_waypoints(
        "alpe-dhuez-21-virages",
        "L'Alpe d'Huez — 21 Virages",
        "Isère · Alpes",
        "France",
        &ALPE_WAYPOINTS,
    )
}

pub fn build_corniche_dor_manifest() -> RouteManifest {
    build_manifest_from_waypoints(
        "corniche-dor-esterel",
        "Corniche d'Or — Massif de l'Estérel",
        "Var · Côte d'Azur",
        "France",
        &CORNICHE_WAYPOINTS,
    )
}

pub fn build_galibier_manifest() -> RouteManifest {
    build_manifest_from_waypoints(
        "col-du-galibier-lautaret",
        "Col du Galibier par le Lautaret",
        "Hautes-Alpes · Savoie",
        "France",
        &GALIBIER_WAYPOINTS,
    )
}

pub fn build_ventoux_manifest() -> RouteManifest {
    build_manifest_from_waypoints(
        "mont-ventoux-bedoin",
        "Mont Ventoux par Bédoin",
        "Vaucluse · Provence",
        "France",
        &VENTOUX_WAYPOINTS,
    )
}

pub fn build_gorges_verdon_manifest() -> RouteManifest {
    build_manifest_from_waypoints(
        "gorges-du-verdon-cretes",
        "Route des Crêtes — Gorges du Verdon",
        "Alpes-de-Haute-Provence",
        "France",
        &VERDON_WAYPOINTS,
    )
}

pub fn generate_route_thumbnail_svg(manifest: &RouteManifest) -> String {
    let (sky_top, sky_mid, ridge_far, ridge_mid, ridge_near, sun_x, sun_y) =
        match manifest.difficulty {
            crate::types::Difficulty::Montagne => (
                "#1B232E", "#242D38", "#2B3642", "#222A33", "#181E24", 495, 92,
            ),
            crate::types::Difficulty::Vallonne => (
                "#1C2730", "#26333B", "#2A3940", "#212D33", "#182026", 510, 108,
            ),
            crate::types::Difficulty::Plat => (
                "#1A252C", "#233238", "#27383E", "#1F2C31", "#172025", 470, 118,
            ),
        };

    let seed = manifest.id.bytes().fold(0u64, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(u64::from(b))
    });
    let p1 = 92 + (seed % 34) as i32;
    let p2 = 68 + ((seed / 7) % 38) as i32;
    let p3 = 112 + ((seed / 19) % 36) as i32;

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360" width="640" height="360">
  <defs>
    <linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="{sky_top}"/>
      <stop offset="65%" stop-color="{sky_mid}"/>
      <stop offset="100%" stop-color="#14171A"/>
    </linearGradient>
    <radialGradient id="glow" cx="50%" cy="50%" r="50%">
      <stop offset="0%" stop-color="#E8B923" stop-opacity="0.28"/>
      <stop offset="55%" stop-color="#E8B923" stop-opacity="0.06"/>
      <stop offset="100%" stop-color="#E8B923" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="640" height="360" fill="url(#sky)"/>
  <circle cx="{sun_x}" cy="{sun_y}" r="140" fill="url(#glow)"/>
  <path d="M 0 230 L 95 {p1} L 205 178 L 325 {p2} L 455 162 L 560 {p3} L 640 185 L 640 360 L 0 360 Z" fill="{ridge_far}"/>
  <path d="M 0 265 L 130 190 L 255 232 L 385 168 L 515 218 L 640 175 L 640 360 L 0 360 Z" fill="{ridge_mid}"/>
  <path d="M 0 300 L 170 242 L 320 278 L 490 226 L 640 268 L 640 360 L 0 360 Z" fill="{ridge_near}"/>
</svg>"##
    )
}

pub fn ensure_demo_routes(library: &RouteLibrary) -> Result<Vec<RouteManifest>> {
    let existing = library.list_manifests()?;
    if !existing.is_empty() {
        let _ = sanitize_installed_routes(library);
        return library.list_manifests();
    }

    let demos = vec![
        build_alpe_dhuez_manifest(),
        build_corniche_dor_manifest(),
        build_galibier_manifest(),
    ];

    for manifest in &demos {
        let dir = library.route_dir(&manifest.id);
        fs::create_dir_all(&dir)?;
        let svg = generate_route_thumbnail_svg(manifest);
        fs::write(dir.join("thumb.svg"), svg)?;
        library.save_manifest(manifest)?;
    }

    Ok(demos)
}

fn migrate_synthetic_alpe_video(library: &RouteLibrary) -> Result<()> {
    let Ok(mut manifest) = library.load_manifest("alpe-dhuez-21-virages") else {
        return Ok(());
    };
    let video_path = library.route_dir(&manifest.id).join("video.mp4");
    let has_synthetic_local_video = video_path
        .metadata()
        .is_ok_and(|meta| meta.len() < MIN_REAL_VIDEO_BYTES);
    let has_broken_local_video = manifest.video_file.is_some() && !video_path.is_file();

    if has_synthetic_local_video {
        let _ = fs::remove_file(&video_path);
    }

    if has_synthetic_local_video || has_broken_local_video {
        manifest.video_file = None;
        if manifest.video_url.is_none() {
            manifest.visual_mode = VisualMode::StreetView;
            for pt in &mut manifest.points {
                pt.video_sec = None;
            }
        }
        library.save_manifest(&manifest)?;
    }

    Ok(())
}

fn count_distinct_panos(points: &[RoutePoint], max_dist_m: Option<f64>) -> usize {
    let mut urls = HashSet::new();
    for p in points {
        if let Some(limit) = max_dist_m {
            if p.dist_m > limit {
                continue;
            }
        }
        if let Some(ref url) = p.pano_url {
            urls.insert(url.as_str());
        }
    }
    urls.len()
}

fn cleanup_legacy_photo_starter_routes(library: &RouteLibrary) -> Result<()> {
    for route_id in LEGACY_PHOTO_STARTER_IDS {
        let Ok(manifest) = library.load_manifest(route_id) else {
            continue;
        };
        if manifest.visual_mode == VisualMode::StreetView {
            let _ = library.delete_route(route_id);
        }
    }
    Ok(())
}

fn cleanup_broken_legacy_vg_routes(library: &RouteLibrary) -> Result<()> {
    let routes_dir = library.routes_dir();
    if !routes_dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(routes_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(dir_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !dir_name.starts_with("vg-") {
            continue;
        }
        let manifest_path = path.join("route.json");
        let Ok(content) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<RouteManifest>(&content) else {
            continue;
        };
        let is_broken_legacy = manifest.visual_mode == VisualMode::StreetView
            && manifest.video_file.is_none()
            && manifest.video_url.is_none()
            && count_distinct_panos(&manifest.points, None) < MIN_LEGACY_VG_DISTINCT_PANOS;
        if is_broken_legacy {
            let _ = fs::remove_dir_all(&path);
        }
    }
    Ok(())
}

fn refresh_starter_manifest_titles(library: &RouteLibrary) -> Result<()> {
    let manifests = library.list_manifests()?;
    for mut manifest in manifests {
        if !manifest.id.starts_with("incyclist-") && !manifest.id.starts_with("meisterlampe-") {
            continue;
        }
        let normalized_name = normalize_incyclist_title(&manifest.name);
        let normalized_country = map_country_code(Some(&manifest.country), &manifest.name);
        let normalized_region = infer_region_for_title(&normalized_name, &normalized_country);
        let mut changed = false;

        if manifest.name != normalized_name {
            manifest.name = normalized_name;
            changed = true;
        }
        if manifest.country != normalized_country {
            manifest.country = normalized_country;
            changed = true;
        }
        if manifest.region != normalized_region {
            manifest.region = normalized_region;
            changed = true;
        }
        if manifest.thumbnail_url.is_none() {
            if let Some(preview) = known_preview_url_for_id(&manifest.id) {
                manifest.thumbnail_url = Some(preview.to_string());
                changed = true;
            }
        }
        if changed {
            library.save_manifest(&manifest)?;
        }
    }
    Ok(())
}

enum StarterJob {
    Incyclist(StreamingRouteTarget),
    ZipStream(&'static ZipStreamSpec),
    YouTube(&'static FrenchYouTubeSpec),
}

fn resample_manifest_points_preserving_media(
    points: &[RoutePoint],
    step_m: f64,
) -> Vec<RoutePoint> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let total_dist = points.last().map(|p| p.dist_m).unwrap_or(0.0);
    if total_dist < 1.0 {
        return points.to_vec();
    }

    let step = step_m.max(1.0);
    let mut targets = Vec::new();
    let mut d = 0.0;
    while d < total_dist {
        targets.push(d);
        d += step;
    }
    if targets.last().is_none_or(|last| (total_dist - *last) > 0.5) {
        targets.push(total_dist);
    }

    let mut out = Vec::with_capacity(targets.len());
    let mut seg_idx = 0usize;
    for target_d in targets {
        while seg_idx + 1 < points.len() - 1 && points[seg_idx + 1].dist_m < target_d {
            seg_idx += 1;
        }
        let p0 = &points[seg_idx];
        let p1 = &points[seg_idx + 1];
        let span = p1.dist_m - p0.dist_m;
        let t = if span > 1e-6 {
            ((target_d - p0.dist_m) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let video_sec = match (p0.video_sec, p1.video_sec) {
            (Some(v0), Some(v1)) => Some(v0 + (v1 - v0) * t),
            (Some(v0), None) => Some(v0),
            (None, Some(v1)) => Some(v1),
            (None, None) => None,
        };
        let pano_url = if t < 0.5 {
            p0.pano_url.clone().or_else(|| p1.pano_url.clone())
        } else {
            p1.pano_url.clone().or_else(|| p0.pano_url.clone())
        };
        out.push(RoutePoint {
            dist_m: target_d,
            lat: p0.lat + (p1.lat - p0.lat) * t,
            lon: p0.lon + (p1.lon - p0.lon) * t,
            alt_m: p0.alt_m + (p1.alt_m - p0.alt_m) * t,
            grade_pct: 0.0,
            bearing_deg: p0.bearing_deg,
            video_sec,
            pano_url,
        });
    }

    for i in 0..out.len() {
        if i + 1 < out.len() {
            if (out[i + 1].lat - out[i].lat).abs() > 1e-9
                || (out[i + 1].lon - out[i].lon).abs() > 1e-9
            {
                out[i].bearing_deg =
                    bearing_deg(out[i].lat, out[i].lon, out[i + 1].lat, out[i + 1].lon);
            }
        } else if i > 0 {
            out[i].bearing_deg = out[i - 1].bearing_deg;
        }
    }

    out
}

pub fn sanitize_installed_routes(library: &RouteLibrary) -> Result<usize> {
    let manifests = library.list_manifests()?;
    let mut sanitized_count = 0usize;

    for mut manifest in manifests {
        if manifest.points.len() < 2 {
            continue;
        }
        let is_streaming_api =
            manifest.id.starts_with("meisterlampe-") || manifest.id.starts_with("incyclist-");
        if !is_streaming_api {
            continue;
        }
        let start_spike = manifest
            .points
            .first()
            .is_some_and(|p| p.grade_pct.abs() >= 20.0);
        let end_spike = manifest
            .points
            .last()
            .is_some_and(|p| p.grade_pct.abs() >= 20.0);
        let max_spike = manifest.max_grade_pct.abs() >= 24.5
            || manifest.points.iter().any(|p| p.grade_pct.abs() >= 24.5);

        if !start_spike && !end_spike && !max_spike {
            continue;
        }

        let old_max = manifest.max_grade_pct;
        let old_first = manifest.points.first().map(|p| p.grade_pct).unwrap_or(0.0);
        let old_last = manifest.points.last().map(|p| p.grade_pct).unwrap_or(0.0);

        let mut points = resample_manifest_points_preserving_media(&manifest.points, 20.0);

        let dists: Vec<f64> = points.iter().map(|p| p.dist_m).collect();
        let alts: Vec<f64> = points.iter().map(|p| p.alt_m).collect();
        let smoothed = smooth_elevation_savgol_with_distances(&dists, &alts);
        for (pt, alt) in points.iter_mut().zip(smoothed) {
            pt.alt_m = alt;
        }
        let stats = compute_grades_and_gain(&mut points);
        let new_first = points.first().map(|p| p.grade_pct).unwrap_or(0.0);
        let new_last = points.last().map(|p| p.grade_pct).unwrap_or(0.0);

        let grade_decreased = (max_spike && (old_max - stats.max_grade_pct) >= 0.5)
            || (start_spike && (old_first.abs() - new_first.abs()) >= 0.5)
            || (end_spike && (old_last.abs() - new_last.abs()) >= 0.5);
        if !grade_decreased {
            continue;
        }

        manifest.distance_m = points
            .last()
            .map(|p| p.dist_m)
            .unwrap_or(manifest.distance_m);
        manifest.elevation_gain_m = stats.total_gain_m;
        manifest.max_grade_pct = stats.max_grade_pct;
        manifest.avg_grade_pct = stats.avg_grade_pct;
        manifest.difficulty = stats.difficulty;
        manifest.points = points;
        library.save_manifest(&manifest)?;
        sanitized_count += 1;
    }

    Ok(sanitized_count)
}

pub async fn ensure_starter_routes(library: &RouteLibrary) -> Result<Vec<RouteManifest>> {
    migrate_synthetic_alpe_video(library)?;
    cleanup_legacy_photo_starter_routes(library)?;
    cleanup_broken_legacy_vg_routes(library)?;
    refresh_starter_manifest_titles(library)?;
    sanitize_installed_routes(library)?;

    let existing_video_ids: HashSet<String> = library
        .list_manifests()?
        .into_iter()
        .filter(|m| {
            m.visual_mode == VisualMode::Video && (m.video_url.is_some() || m.video_file.is_some())
        })
        .map(|m| m.id)
        .collect();

    let client = reqwest::Client::builder()
        .user_agent("Veloway/0.1 (indoor cycling simulator)")
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let mut jobs = Vec::new();

    for spec in &BUILTIN_ZIP_STREAM_SPECS {
        if !existing_video_ids.contains(spec.id) {
            jobs.push(StarterJob::ZipStream(spec));
        }
    }

    for spec in french_youtube_starter_specs() {
        if !existing_video_ids.contains(spec.id) {
            jobs.push(StarterJob::YouTube(spec));
        }
    }

    let targets = fetch_playable_streaming_targets(&client).await;
    for target in targets {
        if !existing_video_ids.contains(&target.id) {
            jobs.push(StarterJob::Incyclist(target));
        }
    }

    let results: Vec<(String, Result<RouteManifest>)> = stream::iter(jobs)
        .map(|job| {
            let client = client.clone();
            let library = library.clone();
            async move {
                match job {
                    StarterJob::Incyclist(target) => {
                        let title = target.title.clone();
                        let res = install_incyclist_api_route_with_client(
                            &client,
                            &target.detail_url,
                            &target.id,
                            &target.title,
                            &target.country,
                            target.video_url.as_deref(),
                            target.preview_url.as_deref(),
                            &library,
                        )
                        .await;
                        (title, res)
                    }
                    StarterJob::ZipStream(spec) => {
                        let title = spec.name.to_string();
                        let res =
                            install_remote_zip_stream_route_with_client(&client, spec, &library)
                                .await;
                        (title, res)
                    }
                    StarterJob::YouTube(spec) => {
                        let title = spec.name.to_string();
                        let res =
                            install_youtube_hd_route_with_client(&client, spec, &library).await;
                        (title, res)
                    }
                }
            }
        })
        .buffer_unordered(STARTER_INSTALL_CONCURRENCY)
        .collect()
        .await;

    for (title, res) in results {
        if let Err(err) = res {
            warn!("Impossible d'installer {title} au démarrage : {err}");
        }
    }

    library.list_manifests()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Difficulty;
    use tempfile::tempdir;

    #[test]
    fn demo_routes_seed_cleanly_with_svg_covers() {
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));

        let created = ensure_demo_routes(&library).expect("seed demos");
        assert_eq!(created.len(), 3);

        let alpe = library
            .load_manifest("alpe-dhuez-21-virages")
            .expect("load alpe");
        assert_eq!(alpe.difficulty, Difficulty::Montagne);
        assert!(alpe.elevation_gain_m > 1000.0);
        assert!(library.route_dir(&alpe.id).join("thumb.svg").exists());

        let corniche = library
            .load_manifest("corniche-dor-esterel")
            .expect("load corniche");
        assert_eq!(corniche.difficulty, Difficulty::Vallonne);

        let galibier = library
            .load_manifest("col-du-galibier-lautaret")
            .expect("load galibier");
        assert_eq!(galibier.difficulty, Difficulty::Montagne);
        assert!(galibier.elevation_gain_m > 500.0);

        let second_call = ensure_demo_routes(&library).expect("idempotent");
        assert_eq!(second_call.len(), 3);
    }

    #[test]
    fn migrates_small_synthetic_alpe_video_back_to_streetview() {
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        ensure_demo_routes(&library).expect("seed demos");

        let mut alpe = library
            .load_manifest("alpe-dhuez-21-virages")
            .expect("load alpe");
        alpe.visual_mode = VisualMode::Video;
        alpe.video_file = Some("video.mp4".to_string());
        alpe.points[0].video_sec = Some(0.0);
        library.save_manifest(&alpe).expect("save fake video");
        let fake_mp4 = library.route_dir(&alpe.id).join("video.mp4");
        fs::write(&fake_mp4, vec![0u8; 1024]).expect("write tiny fake mp4");

        migrate_synthetic_alpe_video(&library).expect("migrate");

        assert!(!fake_mp4.exists());
        let migrated = library
            .load_manifest("alpe-dhuez-21-virages")
            .expect("reload alpe");
        assert_eq!(migrated.visual_mode, VisualMode::StreetView);
        assert!(migrated.video_file.is_none());
        assert!(migrated.points[0].video_sec.is_none());
    }

    #[test]
    fn cleans_broken_legacy_vg_routes_and_preserves_valid_ones() {
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));

        let mut broken = build_galibier_manifest();
        broken.id = "vg-broken-legacy".to_string();
        broken.visual_mode = VisualMode::StreetView;
        broken.video_file = None;
        broken.video_url = None;
        broken.points[0].pano_url = Some("https://panoramax.ign.fr/p0.jpg".to_string());
        library.save_manifest(&broken).expect("save broken");

        let mut valid_video = build_galibier_manifest();
        valid_video.id = "vg-valid-video".to_string();
        valid_video.visual_mode = VisualMode::Video;
        valid_video.video_file = Some("video.mp4".to_string());
        library
            .save_manifest(&valid_video)
            .expect("save valid video");

        let mut valid_panos = build_galibier_manifest();
        valid_panos.id = "vg-valid-panos".to_string();
        valid_panos.visual_mode = VisualMode::StreetView;
        valid_panos.video_file = None;
        valid_panos.video_url = None;
        for (i, point) in valid_panos.points.iter_mut().enumerate().take(12) {
            point.pano_url = Some(format!("https://panoramax.ign.fr/p{i}.jpg"));
        }
        library
            .save_manifest(&valid_panos)
            .expect("save valid panos");

        cleanup_broken_legacy_vg_routes(&library).expect("cleanup");

        assert!(!library.route_dir("vg-broken-legacy").exists());
        assert!(library.route_dir("vg-valid-video").exists());
        assert!(library.route_dir("vg-valid-panos").exists());
    }

    #[test]
    fn removes_legacy_photo_starter_routes_and_keeps_custom_and_video_routes() {
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        ensure_demo_routes(&library).expect("seed demos");

        let mut custom = build_ventoux_manifest();
        custom.id = "custom-user-route".to_string();
        custom.visual_mode = VisualMode::StreetView;
        library.save_manifest(&custom).expect("save custom");

        let mut alpe_video = library
            .load_manifest("alpe-dhuez-21-virages")
            .expect("load alpe");
        alpe_video.visual_mode = VisualMode::Video;
        alpe_video.video_url = Some("https://example.com/alpe.mp4".to_string());
        library.save_manifest(&alpe_video).expect("save alpe video");

        cleanup_legacy_photo_starter_routes(&library).expect("cleanup photo starters");

        assert!(library.route_dir("alpe-dhuez-21-virages").exists());
        assert!(!library.route_dir("col-du-galibier-lautaret").exists());
        assert!(!library.route_dir("corniche-dor-esterel").exists());
        assert!(library.route_dir("custom-user-route").exists());
    }

    #[test]
    fn refreshes_existing_starter_manifest_titles_regions_and_previews() {
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));

        let mut arnbach = build_galibier_manifest();
        arnbach.id = "incyclist-20ef79b5-6ce0-4140-9d3e-3aa9ad728f36".to_string();
        arnbach.name = "DE_Arnbach".to_string();
        arnbach.country = "Europe".to_string();
        arnbach.region = "Europe".to_string();
        arnbach.visual_mode = VisualMode::Video;
        arnbach.video_url = Some("https://videos.incyclist-cdn.com/DE_Arnbach.mp4".to_string());
        arnbach.thumbnail_url = None;
        library.save_manifest(&arnbach).expect("save arnbach");

        let mut benther = build_galibier_manifest();
        benther.id = "meisterlampe-8c4fcb54-2196-4a5a-9f6b-2a2da5be6c3e".to_string();
        benther.name = "RLV Gravel: Benther Berg".to_string();
        benther.country = "Allemagne".to_string();
        benther.region = "Allemagne".to_string();
        benther.visual_mode = VisualMode::Video;
        benther.video_url = Some("https://example.com/benther.mp4".to_string());
        benther.thumbnail_url = None;
        library.save_manifest(&benther).expect("save benther");

        let mut menglonnais = build_galibier_manifest();
        menglonnais.id = "incyclist-e28066cd-5c00-462f-97a5-07ce2e8e1aae".to_string();
        menglonnais.name = "Menglonnais — Drôme / Vercors".to_string();
        menglonnais.country = "France".to_string();
        menglonnais.region = "France".to_string();
        menglonnais.visual_mode = VisualMode::Video;
        menglonnais.video_url = Some("https://example.com/menglonnais.mp4".to_string());
        library
            .save_manifest(&menglonnais)
            .expect("save menglonnais");

        refresh_starter_manifest_titles(&library).expect("refresh");

        let updated_arnbach = library.load_manifest(&arnbach.id).expect("reload arnbach");
        assert_eq!(updated_arnbach.name, "Arnbach — Bavière");
        assert_eq!(updated_arnbach.country, "Allemagne");
        assert_eq!(updated_arnbach.region, "Bavière");
        assert!(updated_arnbach.thumbnail_url.is_some());

        let updated_benther = library.load_manifest(&benther.id).expect("reload benther");
        assert_eq!(updated_benther.name, "Colline du Benther Berg");
        assert_eq!(updated_benther.region, "Basse-Saxe · Deister");
        assert!(updated_benther.thumbnail_url.is_some());

        let updated_meng = library
            .load_manifest(&menglonnais.id)
            .expect("reload menglonnais");
        assert_eq!(updated_meng.name, "Le Petit Menglonnais — Vercors");
        assert_eq!(updated_meng.region, "Drôme · Vercors");
    }

    #[test]
    fn sanitize_installed_routes_fixes_spiked_manifest_and_preserves_media() {
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));

        let mut points = Vec::new();
        for i in 0..20 {
            let dist_m = (i as f64) * 20.0;
            let alt_m = if i == 0 {
                120.0
            } else {
                100.0 + (i as f64) * 0.4
            };
            points.push(RoutePoint {
                dist_m,
                lat: 52.3 + (i as f64) * 0.00018,
                lon: 9.7,
                alt_m,
                grade_pct: if i == 0 { -25.0 } else { 2.0 },
                bearing_deg: 0.0,
                video_sec: Some(dist_m / 8.0),
                pano_url: None,
            });
        }

        let spiked = RouteManifest {
            id: "meisterlampe-spiked-test".to_string(),
            name: "Spiked Test".to_string(),
            region: "Deister".to_string(),
            country: "Allemagne".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 380.0,
            elevation_gain_m: 7.6,
            max_grade_pct: 25.0,
            avg_grade_pct: 2.0,
            difficulty: Difficulty::Montagne,
            video_file: Some("video_60fps.mp4".to_string()),
            video_url: Some("https://example.com/spiked.mp4".to_string()),
            thumbnail_file: Some("thumb.jpg".to_string()),
            thumbnail_url: Some("https://example.com/thumb.jpg".to_string()),
            points,
        };
        library.save_manifest(&spiked).expect("save spiked");

        let count = sanitize_installed_routes(&library).expect("sanitize");
        assert_eq!(count, 1);

        let cleaned = library
            .load_manifest("meisterlampe-spiked-test")
            .expect("reload cleaned");
        assert!(cleaned.points[0].grade_pct.abs() < 5.0);
        assert!(cleaned.max_grade_pct < 5.0);
        assert_eq!(cleaned.difficulty, Difficulty::Vallonne);
        assert_eq!(cleaned.video_file.as_deref(), Some("video_60fps.mp4"));
        assert_eq!(
            cleaned.video_url.as_deref(),
            Some("https://example.com/spiked.mp4")
        );
        assert_eq!(cleaned.thumbnail_file.as_deref(), Some("thumb.jpg"));
        assert_eq!(
            cleaned.thumbnail_url.as_deref(),
            Some("https://example.com/thumb.jpg")
        );
        assert!(cleaned.points[5].video_sec.is_some());

        let second_pass = sanitize_installed_routes(&library).expect("idempotent sanitize");
        assert_eq!(second_pass, 0);
    }

    #[test]
    fn sanitize_installed_routes_skips_user_gpx_and_does_not_drift_on_steady_steep_grade() {
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));

        let mut user_points = Vec::new();
        for i in 0..20 {
            let dist_m = (i as f64) * 20.0;
            let alt_m = if i == 0 {
                120.0
            } else {
                100.0 + (i as f64) * 0.4
            };
            user_points.push(RoutePoint {
                dist_m,
                lat: 45.0 + (i as f64) * 0.00018,
                lon: 6.0,
                alt_m,
                grade_pct: if i == 0 { -25.0 } else { 2.0 },
                bearing_deg: 0.0,
                video_sec: None,
                pano_url: None,
            });
        }
        let user_route = RouteManifest {
            id: "custom-user-gpx".to_string(),
            name: "User Steep GPX".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::StreetView,
            distance_m: 380.0,
            elevation_gain_m: 7.6,
            max_grade_pct: 25.0,
            avg_grade_pct: 2.0,
            difficulty: Difficulty::Montagne,
            video_file: None,
            video_url: None,
            thumbnail_file: None,
            thumbnail_url: None,
            points: user_points,
        };
        library.save_manifest(&user_route).expect("save user route");

        let mut steep_points = Vec::new();
        for i in 0..20 {
            let dist_m = (i as f64) * 20.0;
            steep_points.push(RoutePoint {
                dist_m,
                lat: 45.0 + (i as f64) * 0.00018,
                lon: 6.1,
                alt_m: 500.0 + dist_m * 0.25,
                grade_pct: 25.0,
                bearing_deg: 0.0,
                video_sec: Some(dist_m / 4.0),
                pano_url: None,
            });
        }
        let steady_steep = RouteManifest {
            id: "incyclist-steady-wall".to_string(),
            name: "Steady Wall".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 380.0,
            elevation_gain_m: 95.0,
            max_grade_pct: 25.0,
            avg_grade_pct: 25.0,
            difficulty: Difficulty::Montagne,
            video_file: None,
            video_url: Some("https://example.com/wall.mp4".to_string()),
            thumbnail_file: None,
            thumbnail_url: None,
            points: steep_points,
        };
        library
            .save_manifest(&steady_steep)
            .expect("save steady steep");

        let first_pass = sanitize_installed_routes(&library).expect("first sanitize");
        assert_eq!(first_pass, 1);

        let reloaded_user = library
            .load_manifest("custom-user-gpx")
            .expect("reload user");
        assert_eq!(reloaded_user.points[0].grade_pct, -25.0);
        assert_eq!(reloaded_user.max_grade_pct, 25.0);

        let wall_after_first = library
            .load_manifest("incyclist-steady-wall")
            .expect("reload wall after first");
        assert!(wall_after_first.max_grade_pct >= 24.5);

        let second_pass = sanitize_installed_routes(&library).expect("second sanitize");
        assert_eq!(second_pass, 0);

        let wall_after_second = library
            .load_manifest("incyclist-steady-wall")
            .expect("reload wall after second");
        assert_eq!(wall_after_second.points, wall_after_first.points);
    }
}
