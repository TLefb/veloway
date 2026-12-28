use std::fs;
use std::path::PathBuf;
use std::process::Command;

use crate::elevation::{
    assign_slope_weighted_video_times, compute_grades_and_gain, resample_track,
    smooth_elevation_savgol, RawTrackPoint,
};
use crate::route::{RouteLibrary, RouteManifest};
use crate::types::VisualMode;
use crate::{Result, VelowayError};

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
    let mut points = resample_track(&raw, 20.0);
    let alts: Vec<f64> = points.iter().map(|p| p.alt_m).collect();
    let smoothed = smooth_elevation_savgol(&alts);
    for (p, alt) in points.iter_mut().zip(smoothed.into_iter()) {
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
        thumbnail_file: Some("thumb.svg".to_string()),
        points,
    }
}

pub fn build_alpe_dhuez_manifest() -> RouteManifest {
    let waypoints: [(f64, f64, f64); 25] = [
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
    build_manifest_from_waypoints(
        "alpe-dhuez-21-virages",
        "L'Alpe d'Huez — 21 Virages",
        "Isère · Alpes",
        "France",
        &waypoints,
    )
}

pub fn build_corniche_dor_manifest() -> RouteManifest {
    let waypoints: [(f64, f64, f64); 19] = [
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
    build_manifest_from_waypoints(
        "corniche-dor-esterel",
        "Corniche d'Or — Massif de l'Estérel",
        "Var · Côte d'Azur",
        "France",
        &waypoints,
    )
}

pub fn build_galibier_manifest() -> RouteManifest {
    let waypoints: [(f64, f64, f64); 15] = [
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
    build_manifest_from_waypoints(
        "col-du-galibier-lautaret",
        "Col du Galibier par le Lautaret",
        "Hautes-Alpes · Savoie",
        "France",
        &waypoints,
    )
}

pub fn build_ventoux_manifest() -> RouteManifest {
    let waypoints: [(f64, f64, f64); 18] = [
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
    build_manifest_from_waypoints(
        "mont-ventoux-bedoin",
        "Mont Ventoux par Bédoin",
        "Vaucluse · Provence",
        "France",
        &waypoints,
    )
}

pub fn build_gorges_verdon_manifest() -> RouteManifest {
    let waypoints: [(f64, f64, f64); 14] = [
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
    build_manifest_from_waypoints(
        "gorges-du-verdon-cretes",
        "Route des Crêtes — Gorges du Verdon",
        "Alpes-de-Haute-Provence",
        "France",
        &waypoints,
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
        return Ok(existing);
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

pub fn ensure_demo_video_if_ffmpeg(
    library: &RouteLibrary,
    route_id: &str,
) -> Result<Option<PathBuf>> {
    let ffmpeg_check = Command::new("ffmpeg").arg("-version").output();
    if ffmpeg_check.is_err() {
        return Ok(None);
    }

    let mut manifest = library.load_manifest(route_id)?;
    let dir = library.route_dir(route_id);
    let video_path = dir.join("video.mp4");
    if video_path.exists() {
        return Ok(Some(video_path));
    }

    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=30:duration=30",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "ultrafast",
            "-movflags",
            "+faststart",
        ])
        .arg(&video_path)
        .output()
        .map_err(VelowayError::Io)?;

    if !status.status.success() {
        return Ok(None);
    }

    manifest.visual_mode = VisualMode::Video;
    manifest.video_file = Some("video.mp4".to_string());
    assign_slope_weighted_video_times(&mut manifest.points, 30.0);
    library.save_manifest(&manifest)?;

    Ok(Some(video_path))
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
}
