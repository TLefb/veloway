use std::io::Write;
use std::sync::{Arc, Mutex};

use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use veloway_core::{
    curated_catalog_entries, ensure_demo_routes, install_catalog_entry, parse_epm_or_rlv_xml,
    parse_gpx, sample_at_distance, CatalogEntry, Difficulty, DownloadStatus, GhostConfig,
    RideEngine, RideState, RouteLibrary, SensorHub, SensorReading, SimulatorInput, Storage,
    StreetViewProvider, VisualMode,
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
    assert!(!record.is_personal_best);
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
async fn catalog_vangestel_zip_install_saves_video_and_thumbnail_and_emits_progress() {
    let dir = tempdir().expect("tempdir");
    let has_ffmpeg = veloway_core::is_ffmpeg_available();
    let video_bytes: Vec<u8> = if has_ffmpeg {
        let sample_mp4 = dir.path().join("zip_sample.mp4");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1:size=320x180:rate=25",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&sample_mp4)
            .status()
            .expect("generate sample mp4");
        assert!(status.success());
        std::fs::read(&sample_mp4).expect("read generated mp4")
    } else {
        b"fake-h264-mp4-data".to_vec()
    };

    let mut zip_buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut zip_buf);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("ride.mp4", options).expect("start mp4");
        writer.write_all(&video_bytes).expect("write mp4");
        writer.start_file("ride.epm", options).expect("start epm");
        writer
            .write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
<ergoplanet framerate="25">
  <positions>
    <position distance="0" frame="0" />
    <position distance="500" frame="1250" />
    <position distance="1000" frame="2500" />
  </positions>
  <altitudes>
    <altitude distance="0" altitude="400" />
    <altitude distance="500" altitude="430" />
    <altitude distance="1000" altitude="475" />
  </altitudes>
</ergoplanet>"#,
            )
            .expect("write epm");
        writer.finish().expect("finish zip");
    }
    let zip_bytes = zip_buf.into_inner();
    let thumb_bytes = b"\xff\xd8\xff\xe0fake-jpeg-thumb".to_vec();

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server_task = tokio::spawn(async move {
        for _ in 0..3 {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut req_buf = [0u8; 2048];
            let n = stream.read(&mut req_buf).await.unwrap_or(0);
            let req_text = String::from_utf8_lossy(&req_buf[..n]);
            let path = req_text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let (content_type, body): (&str, Vec<u8>) = if path.ends_with(".zip") {
                ("application/zip", zip_bytes.clone())
            } else if path.ends_with("_tn.jpg") {
                ("image/jpeg", thumb_bytes.clone())
            } else {
                (
                    "text/html",
                    format!(
                        r#"<html><body>
                          <img src="http://{addr}/img/col_de_rousset_tn.jpg" />
                          <a href="http://{addr}/rlv/col_de_rousset.zip">Download</a>
                        </body></html>"#
                    )
                    .into_bytes(),
                )
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes()).await;
            let _ = stream.write_all(&body).await;
        }
    });

    let curated = curated_catalog_entries();
    assert_eq!(curated.len(), 17);
    assert!(curated.iter().all(|e| e.codec == "H.264 Streaming"));

    let entry = CatalogEntry {
        id: "vg-col-de-rousset".to_string(),
        name: "Rousset - 4 - Col de Rousset, Die".to_string(),
        region: "Drôme · Vercors".to_string(),
        country: "France".to_string(),
        distance_m: 49_100.0,
        elevation_gain_m: 889.0,
        difficulty: Difficulty::Montagne,
        codec: "AV1".to_string(),
        size_label: "3.80 GB".to_string(),
        source_name: "Van Gestel RLV".to_string(),
        page_url: format!("http://{addr}/indoor/videos/france/col-de-rousset/"),
        download_url: None,
        installed: false,
    };

    let library = RouteLibrary::new(dir.path().join("routes"));
    let statuses: Arc<Mutex<Vec<DownloadStatus>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = statuses.clone();

    let manifest = install_catalog_entry(&entry, &library, move |progress| {
        captured
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(progress.status);
    })
    .await
    .expect("install vangestel zip");

    server_task.abort();

    let expected_video = if has_ffmpeg {
        "video_60fps.mp4"
    } else {
        "video.mp4"
    };
    assert_eq!(manifest.id, "vg-col-de-rousset");
    assert_eq!(manifest.visual_mode, VisualMode::Video);
    assert_eq!(manifest.video_file.as_deref(), Some(expected_video));
    assert_eq!(manifest.thumbnail_file.as_deref(), Some("thumb.jpg"));
    assert_eq!(
        manifest.thumbnail_url.as_deref(),
        Some(format!("http://{addr}/img/col_de_rousset_tn.jpg").as_str())
    );
    assert!(library
        .route_dir(&manifest.id)
        .join(expected_video)
        .exists());
    if has_ffmpeg {
        assert!(!library.route_dir(&manifest.id).join("video.mp4").exists());
    }
    assert!(library.route_dir(&manifest.id).join("thumb.jpg").exists());
    assert!(manifest.points.iter().any(|p| p.video_sec.is_some()));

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
