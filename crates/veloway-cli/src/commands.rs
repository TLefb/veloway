use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use veloway_core::catalog::{curated_catalog_entries, fetch_catalog, install_catalog_entry};
use veloway_core::{
    assign_slope_weighted_video_times, cache_and_optimize_route_video, compute_grades_and_gain,
    ensure_demo_routes, ensure_starter_routes, french_youtube_catalog_entries,
    generate_route_thumbnail_svg, parse_epm_or_rlv_xml, parse_gpx, slugify, PanoramaxClient,
    RouteLibrary, RouteManifest, Storage, VisualMode,
};

use crate::video::{
    download_youtube_h264, extract_thumbnail_jpg, probe_video_codec, probe_video_duration_sec,
    transcode_to_h264,
};

pub fn cmd_list(data_dir: &Path) -> Result<()> {
    let storage = Storage::new(data_dir.to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());
    let manifests = library.list_manifests()?;

    if manifests.is_empty() {
        println!(
            "Aucun parcours installé dans {}. Lancez `veloway-cli seed-demo` pour installer les parcours de démonstration.",
            library.routes_dir().display()
        );
        return Ok(());
    }

    println!(
        "{:<28} {:<34} {:>8} {:>8} {:>9} {:<11}",
        "ID", "NOM", "KM", "D+", "PENTE MAX", "MODE"
    );
    println!("{}", "-".repeat(103));
    for m in manifests {
        let mode = match m.visual_mode {
            VisualMode::Video => "video",
            VisualMode::StreetView => "streetview",
        };
        println!(
            "{:<28} {:<34} {:>7.1} {:>7.0}m {:>8.1}% {:<11}",
            m.id,
            m.name,
            m.distance_m / 1000.0,
            m.elevation_gain_m,
            m.max_grade_pct,
            mode
        );
    }
    Ok(())
}

pub async fn cmd_seed_demo(data_dir: &Path, offline: bool) -> Result<()> {
    let storage = Storage::new(data_dir.to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());
    let routes = if offline {
        ensure_demo_routes(&library)?
    } else {
        ensure_starter_routes(&library).await?
    };
    println!(
        "{} parcours disponibles dans {}",
        routes.len(),
        library.routes_dir().display()
    );
    Ok(())
}

pub async fn cmd_import_gpx(
    data_dir: &Path,
    gpx_path: &Path,
    name: &str,
    region: &str,
    country: &str,
    panoramax: bool,
) -> Result<RouteManifest> {
    let storage = Storage::new(data_dir.to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());

    let xml = fs::read_to_string(gpx_path)
        .with_context(|| format!("Impossible de lire le fichier GPX : {}", gpx_path.display()))?;
    let mut points = parse_gpx(&xml)?;
    let stats = compute_grades_and_gain(&mut points);
    let distance_m = points.last().map(|p| p.dist_m).unwrap_or(0.0);

    if panoramax {
        let client = PanoramaxClient::new();
        let resolved = client.populate_route_panoramas(&mut points, 120.0).await;
        println!("{resolved} panoramas Panoramax résolus.");
    }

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

    let dir = library.route_dir(&id);
    fs::create_dir_all(&dir)?;
    let svg = generate_route_thumbnail_svg(&manifest);
    fs::write(dir.join("thumb.svg"), svg)?;
    library.save_manifest(&manifest)?;

    println!(
        "Parcours GPX importé : {} ({:.1} km, D+ {:.0} m, pente max {:.1} %)",
        manifest.id,
        manifest.distance_m / 1000.0,
        manifest.elevation_gain_m,
        manifest.max_grade_pct
    );

    Ok(manifest)
}

fn find_rlv_files(dir: &Path) -> Result<(PathBuf, PathBuf)> {
    let mut mp4: Option<PathBuf> = None;
    let mut other_video: Option<PathBuf> = None;
    let mut epm: Option<PathBuf> = None;
    let mut xml: Option<PathBuf> = None;
    let mut gpx: Option<PathBuf> = None;

    for entry in fs::read_dir(dir)
        .with_context(|| format!("Impossible de lire le dossier RLV : {}", dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        match ext.as_deref() {
            Some("mp4") if mp4.is_none() => mp4 = Some(path),
            Some("mkv") | Some("webm") | Some("mov") if other_video.is_none() => {
                other_video = Some(path);
            }
            Some("epm") if epm.is_none() => epm = Some(path),
            Some("xml") if xml.is_none() => xml = Some(path),
            Some("gpx") if gpx.is_none() => gpx = Some(path),
            _ => {}
        }
    }

    let video_file = mp4.or(other_video).ok_or_else(|| {
        anyhow::anyhow!(
            "Aucun fichier vidéo (.mp4/.mkv/.webm) trouvé dans {}",
            dir.display()
        )
    })?;
    let sync_file = epm.or(xml).or(gpx).ok_or_else(|| {
        anyhow::anyhow!(
            "Aucun fichier .epm, .xml ou .gpx trouvé dans {}",
            dir.display()
        )
    })?;

    Ok((video_file, sync_file))
}

pub fn cmd_import_rlv(
    data_dir: &Path,
    dir: &Path,
    name: &str,
    region: &str,
    country: &str,
    transcode_h264: bool,
) -> Result<RouteManifest> {
    let storage = Storage::new(data_dir.to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());

    let (source_video, sync_file) = find_rlv_files(dir)?;
    let sync_text = fs::read_to_string(&sync_file)
        .with_context(|| format!("Impossible de lire {}", sync_file.display()))?;

    let sync_ext = sync_file
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let mut points = match sync_ext.as_deref() {
        Some("gpx") => parse_gpx(&sync_text)?,
        _ => parse_epm_or_rlv_xml(&sync_text)?,
    };

    let id = slugify(name);
    let route_dir = library.route_dir(&id);
    fs::create_dir_all(&route_dir)?;
    let dest_video = route_dir.join("video.mp4");

    let needs_transcode = if transcode_h264 {
        let codec = probe_video_codec(&source_video).unwrap_or_default();
        let is_mp4 = source_video
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
        codec != "h264" || !is_mp4
    } else {
        false
    };

    if needs_transcode {
        println!("Transcodage de la vidéo en H.264…");
        transcode_to_h264(&source_video, &dest_video)?;
    } else {
        fs::copy(&source_video, &dest_video).with_context(|| {
            format!(
                "Impossible de copier {} vers {}",
                source_video.display(),
                dest_video.display()
            )
        })?;
    }

    let has_video_times = points.iter().any(|p| p.video_sec.is_some());
    if !has_video_times {
        let duration_sec = probe_video_duration_sec(&dest_video)?;
        assign_slope_weighted_video_times(&mut points, duration_sec);
    }

    let stats = compute_grades_and_gain(&mut points);
    let distance_m = points.last().map(|p| p.dist_m).unwrap_or(0.0);

    let thumb_jpg_path = route_dir.join("thumb.jpg");
    let duration_for_thumb = probe_video_duration_sec(&dest_video).unwrap_or(10.0);
    let thumbnail_file =
        if extract_thumbnail_jpg(&dest_video, &thumb_jpg_path, duration_for_thumb * 0.15).is_ok() {
            Some("thumb.jpg".to_string())
        } else {
            Some("thumb.svg".to_string())
        };

    let manifest = RouteManifest {
        id: id.clone(),
        name: name.to_string(),
        region: region.to_string(),
        country: country.to_string(),
        visual_mode: VisualMode::Video,
        distance_m,
        elevation_gain_m: stats.total_gain_m,
        max_grade_pct: stats.max_grade_pct,
        avg_grade_pct: stats.avg_grade_pct,
        difficulty: stats.difficulty,
        video_file: Some("video.mp4".to_string()),
        video_url: None,
        thumbnail_file: thumbnail_file.clone(),
        thumbnail_url: None,
        points,
    };

    if thumbnail_file.as_deref() == Some("thumb.svg") {
        let svg = generate_route_thumbnail_svg(&manifest);
        fs::write(route_dir.join("thumb.svg"), svg)?;
    }
    library.save_manifest(&manifest)?;

    println!(
        "Parcours RLV importé : {} ({:.1} km, D+ {:.0} m, vidéo synchronisée)",
        manifest.id,
        manifest.distance_m / 1000.0,
        manifest.elevation_gain_m
    );

    Ok(manifest)
}

pub fn cmd_from_youtube(
    data_dir: &Path,
    url: &str,
    gpx_path: &Path,
    name: &str,
    region: &str,
    country: &str,
) -> Result<RouteManifest> {
    let storage = Storage::new(data_dir.to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());

    let xml = fs::read_to_string(gpx_path)
        .with_context(|| format!("Impossible de lire le fichier GPX : {}", gpx_path.display()))?;
    let mut points = parse_gpx(&xml)?;
    let stats = compute_grades_and_gain(&mut points);
    let distance_m = points.last().map(|p| p.dist_m).unwrap_or(0.0);

    let id = slugify(name);
    let route_dir = library.route_dir(&id);
    fs::create_dir_all(&route_dir)?;
    let video_path = route_dir.join("video.mp4");

    println!("Téléchargement de la vidéo YouTube H.264 1080p…");
    download_youtube_h264(url, &video_path)?;

    let duration_sec = probe_video_duration_sec(&video_path)?;
    assign_slope_weighted_video_times(&mut points, duration_sec);

    let thumb_jpg = route_dir.join("thumb.jpg");
    let thumbnail_file =
        if extract_thumbnail_jpg(&video_path, &thumb_jpg, duration_sec * 0.15).is_ok() {
            Some("thumb.jpg".to_string())
        } else {
            Some("thumb.svg".to_string())
        };

    let manifest = RouteManifest {
        id: id.clone(),
        name: name.to_string(),
        region: region.to_string(),
        country: country.to_string(),
        visual_mode: VisualMode::Video,
        distance_m,
        elevation_gain_m: stats.total_gain_m,
        max_grade_pct: stats.max_grade_pct,
        avg_grade_pct: stats.avg_grade_pct,
        difficulty: stats.difficulty,
        video_file: Some("video.mp4".to_string()),
        video_url: None,
        thumbnail_file: thumbnail_file.clone(),
        thumbnail_url: None,
        points,
    };

    if thumbnail_file.as_deref() == Some("thumb.svg") {
        let svg = generate_route_thumbnail_svg(&manifest);
        fs::write(route_dir.join("thumb.svg"), svg)?;
    }
    library.save_manifest(&manifest)?;

    println!(
        "Parcours YouTube créé : {} ({:.1} km, D+ {:.0} m, durée {:.0} s)",
        manifest.id,
        manifest.distance_m / 1000.0,
        manifest.elevation_gain_m,
        duration_sec
    );

    Ok(manifest)
}

pub async fn cmd_catalog_list(data_dir: &Path) -> Result<()> {
    let storage = Storage::new(data_dir.to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());
    let entries = fetch_catalog(&library, None).await;

    println!(
        "{:<26} {:<36} {:>7} {:>7} {:<16} {:<10}",
        "ID", "NOM", "KM", "D+", "CODEC", "STATUT"
    );
    println!("{}", "-".repeat(107));
    for e in entries {
        let status = if e.installed {
            "installé"
        } else {
            "disponible"
        };
        println!(
            "{:<26} {:<36} {:>6.1} {:>6.0}m {:<16} {:<10}",
            e.id,
            e.name,
            e.distance_m / 1000.0,
            e.elevation_gain_m,
            e.codec,
            status
        );
    }
    Ok(())
}

pub async fn cmd_catalog_download(data_dir: &Path, catalog_id: &str) -> Result<RouteManifest> {
    let storage = Storage::new(data_dir.to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());

    let entry = if let Some(preset) = curated_catalog_entries()
        .into_iter()
        .chain(french_youtube_catalog_entries())
        .find(|e| e.id == catalog_id)
    {
        preset
    } else {
        let catalog = fetch_catalog(&library, None).await;
        match catalog.into_iter().find(|e| e.id == catalog_id) {
            Some(found) => found,
            None => bail!("Entrée de catalogue introuvable : {catalog_id}"),
        }
    };

    let manifest = install_catalog_entry(&entry, &library, |progress| {
        println!("[{:>3.0}%] {}", progress.progress_pct, progress.message);
    })
    .await?;

    println!(
        "Parcours installé : {} ({:.1} km, D+ {:.0} m)",
        manifest.id,
        manifest.distance_m / 1000.0,
        manifest.elevation_gain_m
    );
    Ok(manifest)
}

pub async fn cmd_optimize_video(
    data_dir: &Path,
    route_id: &str,
    smooth_60fps: bool,
) -> Result<RouteManifest> {
    let storage = Storage::new(data_dir.to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());

    let manifest = cache_and_optimize_route_video(&library, route_id, smooth_60fps, |progress| {
        println!("[{:>3.0}%] {}", progress.progress_pct, progress.message);
    })
    .await?;

    println!(
        "Vidéo locale optimisée pour {} : {}",
        manifest.id,
        manifest.video_file.as_deref().unwrap_or("video.mp4")
    );
    Ok(manifest)
}
