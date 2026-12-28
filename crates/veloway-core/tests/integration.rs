use std::sync::{Arc, Mutex};

use tempfile::tempdir;
use veloway_core::{
    curated_catalog_entries, ensure_demo_routes, install_catalog_entry, parse_epm_or_rlv_xml,
    parse_gpx, sample_at_distance, DownloadStatus, GhostConfig, RideEngine, RideState,
    RouteLibrary, SensorHub, SensorReading, SimulatorInput, Storage, StreetViewProvider,
};

#[test]
fn gpx_import_google_street_view_and_engine_flow() {
    let dir = tempdir().expect("tempdir");
    let storage = Storage::new(dir.path().to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());

    let mut profile = storage.load_profile().expect("load profile");
    profile.street_view_provider = StreetViewProvider::Google;
    profile.google_street_view_api_key = "DEMO_API_KEY".to_string();
    profile.slope_intensity_pct = 50.0;
    storage.save_profile(&profile).expect("save profile");

    let gpx = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1">
  <trk><name>Montée Test</name><trkseg>
    <trkpt lat="45.0500" lon="6.0300"><ele>700.0</ele></trkpt>
    <trkpt lat="45.0520" lon="6.0310"><ele>718.0</ele></trkpt>
    <trkpt lat="45.0540" lon="6.0320"><ele>736.0</ele></trkpt>
    <trkpt lat="45.0560" lon="6.0330"><ele>754.0</ele></trkpt>
    <trkpt lat="45.0580" lon="6.0340"><ele>772.0</ele></trkpt>
  </trkseg></trk>
</gpx>"#;

    let manifest = library
        .import_gpx_streetview("Montée Test", "Isère", "France", gpx)
        .expect("import gpx");
    assert!(manifest.distance_m > 800.0);
    assert!(manifest.elevation_gain_m > 60.0);

    let mut engine = RideEngine::new(storage.clone(), library.clone()).expect("engine");
    let start_tel = engine
        .start_ride(&manifest.id, GhostConfig::None)
        .expect("start");
    assert_eq!(start_tel.state, RideState::Running);
    assert!(start_tel
        .current_pano_url
        .as_deref()
        .is_some_and(|u| u.contains("maps.googleapis.com") && u.contains("DEMO_API_KEY")));
    assert_eq!(start_tel.next_pano_urls.len(), 3);

    let hub = SensorHub::new(true);
    hub.set_simulator_input(SimulatorInput {
        power_w: 240.0,
        cadence_rpm: 84.0,
        heart_rate_bpm: Some(155),
    });

    for _ in 0..100 {
        let reading = hub.reading();
        let _ = engine.tick(0.1, &reading);
    }

    let tel = engine.telemetry();
    assert!(tel.sent_grade_pct <= tel.grade_pct * 0.55 + 0.5);
    assert!(tel.distance_m > 20.0);

    let record = engine.finish_ride().expect("finish");
    assert!(record.is_personal_best);
    assert_eq!(record.route_id, manifest.id);
}

#[test]
fn epm_video_sync_and_stopped_playback_rate() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ergoplanet framerate="25">
  <positions>
    <position distance="0" frame="0" />
    <position distance="100" frame="250" />
    <position distance="200" frame="500" />
    <position distance="300" frame="750" />
  </positions>
  <altitudes>
    <altitude distance="0" altitude="100" />
    <altitude distance="100" altitude="102" />
    <altitude distance="200" altitude="104" />
    <altitude distance="300" altitude="106" />
  </altitudes>
</ergoplanet>"#;

    let points = parse_epm_or_rlv_xml(xml).expect("parse epm");
    let mid = sample_at_distance(&points, 150.0).expect("sample");
    assert!((mid.video_sec.expect("video_sec") - 15.0).abs() < 1e-6);
    assert!((mid.local_filmed_speed_mps.expect("speed") - 10.0).abs() < 1e-6);

    let dir = tempdir().expect("tempdir");
    let storage = Storage::new(dir.path().to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());
    let demos = ensure_demo_routes(&library).expect("demos");
    assert_eq!(demos.len(), 3);

    let mut engine = RideEngine::new(storage, library).expect("engine");
    let _ = engine
        .start_ride("corniche-dor-esterel", GhostConfig::None)
        .expect("start");
    let stopped = SensorReading {
        power_w: 0.0,
        cadence_rpm: 0.0,
        heart_rate_bpm: None,
        trainer_speed_kmh: 0.0,
    };
    let (tel, _) = engine.tick(0.1, &stopped);
    assert_eq!(tel.video_playback_rate, 0.0);
}

#[tokio::test]
async fn catalog_preset_install_emits_progress_and_writes_manifest() {
    let dir = tempdir().expect("tempdir");
    let library = RouteLibrary::new(dir.path().join("routes"));
    let ventoux = curated_catalog_entries()
        .into_iter()
        .find(|e| e.id == "preset-mont-ventoux")
        .expect("ventoux preset");

    let statuses: Arc<Mutex<Vec<DownloadStatus>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = statuses.clone();
    let manifest = install_catalog_entry(&ventoux, &library, move |progress| {
        captured
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(progress.status);
    })
    .await
    .expect("install ventoux");

    assert_eq!(manifest.id, "mont-ventoux-bedoin");
    assert!(manifest.elevation_gain_m > 1500.0);
    assert!(library.manifest_path(&manifest.id).exists());
    assert!(library.route_dir(&manifest.id).join("thumb.svg").exists());

    let recorded = statuses.lock().unwrap_or_else(|e| e.into_inner());
    assert!(recorded.contains(&DownloadStatus::Downloading));
    assert!(recorded.contains(&DownloadStatus::Extracting));
    assert_eq!(recorded.last(), Some(&DownloadStatus::Ready));
}

#[test]
fn parse_gpx_rejects_too_short_tracks() {
    let gpx = r#"<?xml version="1.0"?><gpx><trk><trkseg><trkpt lat="45.0" lon="6.0"><ele>100</ele></trkpt></trkseg></trk></gpx>"#;
    assert!(parse_gpx(gpx).is_err());
}
