use std::fs;
use std::net::SocketAddr;
use std::time::Duration;

use futures::StreamExt;
use reqwest::header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE};
use reqwest::StatusCode;
use serde_json::{json, Value};
use tempfile::tempdir;
use tokio::net::TcpListener;
use tokio::time::timeout;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use veloway_cli::commands::{cmd_import_gpx, cmd_import_rlv, cmd_list, cmd_seed_demo};
use veloway_cli::server::{build_server, ServerConfig, ServerRuntime};
use veloway_core::{
    DebugLogSnapshot, Difficulty, ExportedRideFile, GhostConfig, RideRecord, RideState,
    RideTelemetry, RouteDetail, RouteLibrary, RouteManifest, RoutePoint, RouteSummary, SensorState,
    SimulatorInput, Storage, SystemCapabilities, UpdateCheckResult, UserProfile, VisualMode,
    WorkoutPreset,
};

struct TestServer {
    addr: SocketAddr,
    runtime: Option<ServerRuntime>,
    server_task: tokio::task::JoinHandle<()>,
}

impl TestServer {
    async fn start(config: ServerConfig) -> Self {
        let runtime = build_server(&config).await.expect("build server");
        let router = runtime.router.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Self {
            addr,
            runtime: Some(runtime),
            server_task,
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn ws_url(&self) -> String {
        format!("ws://{}/ws", self.addr)
    }

    fn shutdown(mut self) {
        self.server_task.abort();
        if let Some(rt) = self.runtime.take() {
            rt.shutdown();
        }
    }
}

const SAMPLE_GPX: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1">
  <trk><name>Cote Test</name><trkseg>
    <trkpt lat="45.0000" lon="6.0000"><ele>500.0</ele></trkpt>
    <trkpt lat="45.0010" lon="6.0000"><ele>507.0</ele></trkpt>
    <trkpt lat="45.0020" lon="6.0000"><ele>515.0</ele></trkpt>
    <trkpt lat="45.0030" lon="6.0000"><ele>524.0</ele></trkpt>
    <trkpt lat="45.0040" lon="6.0000"><ele>534.0</ele></trkpt>
    <trkpt lat="45.0050" lon="6.0000"><ele>545.0</ele></trkpt>
  </trkseg></trk>
</gpx>"#;

#[tokio::test]
async fn http_api_end_to_end_profile_routes_and_ride_lifecycle() {
    let dir = tempdir().expect("tempdir");
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let profile: UserProfile = client
        .get(format!("{base}/api/profile"))
        .send()
        .await
        .expect("get profile")
        .error_for_status()
        .expect("profile ok")
        .json()
        .await
        .expect("profile json");
    assert!(profile.use_simulator);
    assert_eq!(profile.weight_kg, 75.0);

    let mut updated_profile = profile.clone();
    updated_profile.rider_name = "Thibault".to_string();
    updated_profile.weight_kg = 71.5;
    let saved: UserProfile = client
        .put(format!("{base}/api/profile"))
        .json(&updated_profile)
        .send()
        .await
        .expect("put profile")
        .error_for_status()
        .expect("put ok")
        .json()
        .await
        .expect("saved json");
    assert_eq!(saved.rider_name, "Thibault");
    assert_eq!(saved.weight_kg, 71.5);

    let sensors: SensorState = client
        .get(format!("{base}/api/sensors"))
        .send()
        .await
        .expect("get sensors")
        .json()
        .await
        .expect("sensors json");
    assert!(sensors.simulator_active);
    assert!(sensors.trainer_connected);

    let scanned: SensorState = client
        .post(format!("{base}/api/sensors/scan"))
        .send()
        .await
        .expect("scan sensors")
        .json()
        .await
        .expect("scan json");
    assert!(scanned.simulator_active);

    let routes: Vec<RouteSummary> = client
        .get(format!("{base}/api/routes"))
        .send()
        .await
        .expect("list routes")
        .json()
        .await
        .expect("routes json");
    assert_eq!(routes.len(), 3);
    let alpe = routes
        .iter()
        .find(|r| r.id == "alpe-dhuez-21-virages")
        .expect("alpe route present");
    assert_eq!(
        alpe.thumbnail_url.as_deref(),
        Some("/media/alpe-dhuez-21-virages/thumb.svg")
    );
    assert!(!alpe.favorite);

    let fav_on: RouteSummary = client
        .post(format!("{base}/api/routes/alpe-dhuez-21-virages/favorite"))
        .send()
        .await
        .expect("fav on")
        .json()
        .await
        .expect("fav on json");
    assert!(fav_on.favorite);

    let fav_off: RouteSummary = client
        .post(format!("{base}/api/routes/alpe-dhuez-21-virages/favorite"))
        .send()
        .await
        .expect("fav off")
        .json()
        .await
        .expect("fav off json");
    assert!(!fav_off.favorite);

    let missing_resp = client
        .get(format!("{base}/api/routes/inexistant"))
        .send()
        .await
        .expect("missing route");
    assert_eq!(missing_resp.status(), StatusCode::NOT_FOUND);

    let imported: RouteSummary = client
        .post(format!("{base}/api/routes/import-gpx"))
        .json(&json!({
            "name": "Cote de Test",
            "region": "Isère",
            "gpxContent": SAMPLE_GPX
        }))
        .send()
        .await
        .expect("import gpx")
        .error_for_status()
        .expect("import ok")
        .json()
        .await
        .expect("imported json");
    assert_eq!(imported.id, "cote-de-test");
    assert_eq!(imported.visual_mode, VisualMode::StreetView);
    assert_eq!(
        imported.thumbnail_url.as_deref(),
        Some("/media/cote-de-test/thumb.svg")
    );

    let sim_resp = client
        .post(format!("{base}/api/simulator/input"))
        .json(&SimulatorInput {
            power_w: 280.0,
            cadence_rpm: 90.0,
            heart_rate_bpm: Some(156),
        })
        .send()
        .await
        .expect("sim input");
    assert_eq!(sim_resp.status(), StatusCode::NO_CONTENT);

    let slope_resp = client
        .post(format!("{base}/api/ride/slope-intensity"))
        .json(&json!({ "pct": 85.0 }))
        .send()
        .await
        .expect("slope intensity");
    assert_eq!(slope_resp.status(), StatusCode::NO_CONTENT);

    let started: RideTelemetry = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": "alpe-dhuez-21-virages",
            "ghost": GhostConfig::Pacer { target_watts: 210.0 }
        }))
        .send()
        .await
        .expect("start ride")
        .error_for_status()
        .expect("start ok")
        .json()
        .await
        .expect("start json");
    assert_eq!(started.state, RideState::Running);
    assert_eq!(started.route_id.as_deref(), Some("alpe-dhuez-21-virages"));

    tokio::time::sleep(Duration::from_millis(950)).await;

    let mid_tel: RideTelemetry = client
        .get(format!("{base}/api/ride/telemetry"))
        .send()
        .await
        .expect("get tel")
        .json()
        .await
        .expect("tel json");
    assert_eq!(mid_tel.state, RideState::Running);
    assert!(mid_tel.distance_m > 0.5);
    assert!(mid_tel.speed_kmh > 2.0);
    assert_eq!(mid_tel.power_w, 280.0);
    assert_eq!(mid_tel.heart_rate_bpm, Some(156));
    assert!(mid_tel.ghost_distance_m.is_some());

    let paused: RideTelemetry = client
        .post(format!("{base}/api/ride/pause"))
        .send()
        .await
        .expect("pause")
        .error_for_status()
        .expect("pause ok")
        .json()
        .await
        .expect("pause json");
    assert_eq!(paused.state, RideState::Paused);
    let dist_at_pause = paused.distance_m;

    tokio::time::sleep(Duration::from_millis(350)).await;
    let still_paused: RideTelemetry = client
        .get(format!("{base}/api/ride/telemetry"))
        .send()
        .await
        .expect("tel while paused")
        .json()
        .await
        .expect("paused json");
    assert!((still_paused.distance_m - dist_at_pause).abs() < 1e-6);
    assert!(still_paused.current_pause_sec > 0.0);

    let resumed: RideTelemetry = client
        .post(format!("{base}/api/ride/resume"))
        .send()
        .await
        .expect("resume")
        .error_for_status()
        .expect("resume ok")
        .json()
        .await
        .expect("resume json");
    assert_eq!(resumed.state, RideState::Running);

    tokio::time::sleep(Duration::from_millis(750)).await;

    let record: RideRecord = client
        .post(format!("{base}/api/ride/finish"))
        .send()
        .await
        .expect("finish")
        .error_for_status()
        .expect("finish ok")
        .json()
        .await
        .expect("finish json");
    assert_eq!(record.route_id, "alpe-dhuez-21-virages");
    assert!(!record.is_personal_best);
    assert!(record.previous_best_sec.is_none());
    assert!(record.distance_m > dist_at_pause);
    assert!(record.avg_power_w > 200.0);
    assert_eq!(record.pause_count, 1);
    assert!(record.paused_sec > 0.0);

    let history: Vec<RideRecord> = client
        .get(format!("{base}/api/history"))
        .send()
        .await
        .expect("history")
        .json()
        .await
        .expect("history json");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, record.id);

    let detail: RouteDetail = client
        .get(format!("{base}/api/routes/alpe-dhuez-21-virages"))
        .send()
        .await
        .expect("detail")
        .json()
        .await
        .expect("detail json");
    assert_eq!(detail.summary.ride_count, 1);
    assert!(detail.last_ride_best.is_none());
    assert!(!detail.points.is_empty());

    let _ = client
        .post(format!("{base}/api/simulator/input"))
        .json(&SimulatorInput {
            power_w: 360.0,
            cadence_rpm: 95.0,
            heart_rate_bpm: Some(168),
        })
        .send()
        .await
        .expect("sim input 2");
    let _ = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": "alpe-dhuez-21-virages",
            "ghost": GhostConfig::PersonalBest
        }))
        .send()
        .await
        .expect("start ride 2")
        .error_for_status()
        .expect("start 2 ok");
    tokio::time::sleep(Duration::from_millis(1900)).await;
    let second_record: RideRecord = client
        .post(format!("{base}/api/ride/finish"))
        .send()
        .await
        .expect("finish 2")
        .error_for_status()
        .expect("finish 2 ok")
        .json()
        .await
        .expect("finish 2 json");
    assert!(second_record.previous_best_sec.is_none());
    assert!(second_record.distance_m > record.distance_m);
    assert!(!second_record.is_personal_best);

    let del_resp = client
        .delete(format!("{base}/api/routes/cote-de-test"))
        .send()
        .await
        .expect("delete route");
    assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);

    let gone = client
        .get(format!("{base}/api/routes/cote-de-test"))
        .send()
        .await
        .expect("check deleted");
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);

    server.shutdown();
}

#[tokio::test]
async fn media_range_206_streaming_and_path_traversal_protection() {
    let dir = tempdir().expect("tempdir");
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let payload: Vec<u8> = (0u8..=255).cycle().take(4096).collect();
    let video_path = dir
        .path()
        .join("routes")
        .join("alpe-dhuez-21-virages")
        .join("video.mp4");
    fs::write(&video_path, &payload).expect("write dummy mp4");

    let svg_resp = client
        .get(format!("{base}/media/alpe-dhuez-21-virages/thumb.svg"))
        .send()
        .await
        .expect("get svg");
    assert_eq!(svg_resp.status(), StatusCode::OK);
    assert_eq!(
        svg_resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/svg+xml")
    );
    assert_eq!(
        svg_resp
            .headers()
            .get(ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );

    let range_resp = client
        .get(format!("{base}/media/alpe-dhuez-21-virages/video.mp4"))
        .header(RANGE, "bytes=100-299")
        .send()
        .await
        .expect("range request");
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("video/mp4")
    );
    assert_eq!(
        range_resp
            .headers()
            .get(ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    assert_eq!(
        range_resp
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok()),
        Some("bytes 100-299/4096")
    );
    assert_eq!(
        range_resp
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()),
        Some("200")
    );
    let chunk = range_resp.bytes().await.expect("range bytes");
    assert_eq!(chunk.as_ref(), &payload[100..=299]);

    let suffix_resp = client
        .get(format!("{base}/media/alpe-dhuez-21-virages/video.mp4"))
        .header(RANGE, "bytes=-64")
        .send()
        .await
        .expect("suffix range");
    assert_eq!(suffix_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        suffix_resp
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok()),
        Some("bytes 4032-4095/4096")
    );
    let suffix_bytes = suffix_resp.bytes().await.expect("suffix bytes");
    assert_eq!(suffix_bytes.as_ref(), &payload[4032..4096]);

    let bad_range = client
        .get(format!("{base}/media/alpe-dhuez-21-virages/video.mp4"))
        .header(RANGE, "bytes=99999-100000")
        .send()
        .await
        .expect("bad range");
    assert_eq!(bad_range.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    fs::write(dir.path().join("secret.txt"), "top-secret").expect("secret file");
    let traversal_encoded = client
        .get(format!("{base}/media/..%2F/secret.txt"))
        .send()
        .await
        .expect("traversal encoded");
    assert!(
        traversal_encoded.status() == StatusCode::BAD_REQUEST
            || traversal_encoded.status() == StatusCode::NOT_FOUND
    );

    let dotfile = client
        .get(format!("{base}/media/alpe-dhuez-21-virages/.hidden"))
        .send()
        .await
        .expect("dotfile");
    assert_eq!(dotfile.status(), StatusCode::BAD_REQUEST);

    server.shutdown();
}

#[tokio::test]
async fn websocket_streams_sensors_telemetry_and_routes_changed() {
    let dir = tempdir().expect("tempdir");
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let (mut ws_stream, _) = connect_async(server.ws_url()).await.expect("ws connect");

    let mut saw_sensors = false;
    let mut saw_initial_telemetry = false;
    for _ in 0..4 {
        if saw_sensors && saw_initial_telemetry {
            break;
        }
        let msg = timeout(Duration::from_secs(2), ws_stream.next())
            .await
            .expect("ws initial timeout")
            .expect("ws item")
            .expect("ws ok");
        if let WsMessage::Text(text) = msg {
            let val: Value = serde_json::from_str(&text).expect("json event");
            match val.get("type").and_then(|v| v.as_str()) {
                Some("sensors") => saw_sensors = true,
                Some("telemetry") => saw_initial_telemetry = true,
                _ => {}
            }
        }
    }
    assert!(saw_sensors);
    assert!(saw_initial_telemetry);

    let _ = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": "alpe-dhuez-21-virages",
            "ghost": { "mode": "none" }
        }))
        .send()
        .await
        .expect("start ride")
        .error_for_status()
        .expect("start ok");

    let mut saw_moving_telemetry = false;
    for _ in 0..20 {
        let msg = timeout(Duration::from_secs(2), ws_stream.next())
            .await
            .expect("ws running timeout")
            .expect("ws item")
            .expect("ws ok");
        if let WsMessage::Text(text) = msg {
            let val: Value = serde_json::from_str(&text).expect("json event");
            if val.get("type").and_then(|v| v.as_str()) == Some("telemetry") {
                let dist = val
                    .pointer("/data/distanceM")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let power = val
                    .pointer("/data/powerW")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                if dist > 0.2 && power > 100.0 {
                    saw_moving_telemetry = true;
                    break;
                }
            }
        }
    }
    assert!(saw_moving_telemetry);

    let _ = client
        .post(format!("{base}/api/routes/import-gpx"))
        .json(&json!({
            "name": "Route WS",
            "region": "Alpes",
            "gpxContent": SAMPLE_GPX
        }))
        .send()
        .await
        .expect("import gpx for ws");

    let mut saw_routes_changed = false;
    for _ in 0..25 {
        let msg = timeout(Duration::from_secs(2), ws_stream.next())
            .await
            .expect("ws routesChanged timeout")
            .expect("ws item")
            .expect("ws ok");
        if let WsMessage::Text(text) = msg {
            let val: Value = serde_json::from_str(&text).expect("json event");
            if val.get("type").and_then(|v| v.as_str()) == Some("routesChanged") {
                saw_routes_changed = true;
                break;
            }
        }
    }
    assert!(saw_routes_changed);

    server.shutdown();
}

#[tokio::test]
async fn static_dir_spa_fallback_and_cli_commands_work() {
    let dir = tempdir().expect("tempdir");
    let static_dir = dir.path().join("dist");
    fs::create_dir_all(&static_dir).expect("create dist");
    fs::write(
        static_dir.join("index.html"),
        "<!doctype html><html><body>Veloway SPA</body></html>",
    )
    .expect("write index");

    let data_dir = dir.path().join("data");
    cmd_seed_demo(&data_dir, true).await.expect("seed demo");
    cmd_list(&data_dir).expect("list routes");

    let gpx_file = dir.path().join("sample.gpx");
    fs::write(&gpx_file, SAMPLE_GPX).expect("write gpx");
    let gpx_manifest = cmd_import_gpx(&data_dir, &gpx_file, "Col CLI", "Savoie", "FR", false)
        .await
        .expect("import gpx cli");
    assert_eq!(gpx_manifest.id, "col-cli");

    let rlv_dir = dir.path().join("rlv_source");
    fs::create_dir_all(&rlv_dir).expect("rlv dir");
    fs::write(rlv_dir.join("ride.mp4"), b"fake-mp4-bytes").expect("fake mp4");
    fs::write(
        rlv_dir.join("ride.epm"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<ergoplanet>
  <positions>
    <position distance="0" time="0.0" />
    <position distance="500" time="50.0" />
    <position distance="1000" time="115.0" />
  </positions>
  <altitudes>
    <altitude distance="0" altitude="300.0" />
    <altitude distance="500" altitude="330.0" />
    <altitude distance="1000" altitude="370.0" />
  </altitudes>
</ergoplanet>"#,
    )
    .expect("write epm");
    let rlv_manifest =
        cmd_import_rlv(&data_dir, &rlv_dir, "Test RLV", "Alpes", "FR", false).expect("import rlv");
    assert_eq!(rlv_manifest.visual_mode, VisualMode::Video);
    assert_eq!(rlv_manifest.video_file.as_deref(), Some("video.mp4"));
    assert_eq!(rlv_manifest.points[1].video_sec, Some(50.0));

    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: data_dir.clone(),
        simulator: true,
        static_dir: Some(static_dir),
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let spa_html = client
        .get(format!("{base}/ride/alpe-dhuez-21-virages"))
        .send()
        .await
        .expect("spa fallback")
        .error_for_status()
        .expect("spa ok")
        .text()
        .await
        .expect("spa text");
    assert!(spa_html.contains("Veloway SPA"));

    let detail: RouteDetail = client
        .get(format!("{base}/api/routes/test-rlv"))
        .send()
        .await
        .expect("rlv detail")
        .json()
        .await
        .expect("rlv json");
    assert_eq!(
        detail.video_url.as_deref(),
        Some("/media/test-rlv/video.mp4")
    );

    server.shutdown();
}

#[tokio::test]
async fn remote_video_and_thumbnail_urls_are_preserved_in_api_responses() {
    let dir = tempdir().expect("tempdir");
    let storage = Storage::new(dir.path().to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());
    let route_dir = library.route_dir("streaming-col-test");
    fs::create_dir_all(&route_dir).expect("mkdir route");
    fs::write(route_dir.join("thumb.svg"), "<svg/>").expect("write fallback svg");

    let remote_video = "https://videos.incyclist-cdn.com/FR_Landes.mp4";
    let remote_thumb = "https://videos.incyclist.com/FR_Landes_preview.png";
    let manifest = RouteManifest {
        id: "streaming-col-test".to_string(),
        name: "Streaming Col Test".to_string(),
        region: "Landes".to_string(),
        country: "France".to_string(),
        visual_mode: VisualMode::Video,
        distance_m: 1000.0,
        elevation_gain_m: 45.0,
        max_grade_pct: 5.0,
        avg_grade_pct: 2.5,
        difficulty: Difficulty::Plat,
        video_file: None,
        video_url: Some(remote_video.to_string()),
        thumbnail_file: Some("thumb.svg".to_string()),
        thumbnail_url: Some(remote_thumb.to_string()),
        points: vec![
            RoutePoint {
                dist_m: 0.0,
                lat: 44.0,
                lon: -0.9,
                alt_m: 50.0,
                grade_pct: 2.0,
                bearing_deg: 90.0,
                video_sec: Some(0.0),
                pano_url: None,
            },
            RoutePoint {
                dist_m: 1000.0,
                lat: 44.009,
                lon: -0.9,
                alt_m: 75.0,
                grade_pct: 2.5,
                bearing_deg: 90.0,
                video_sec: Some(120.0),
                pano_url: None,
            },
        ],
    };
    library
        .save_manifest(&manifest)
        .expect("save remote manifest");

    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let routes: Vec<RouteSummary> = client
        .get(format!("{base}/api/routes"))
        .send()
        .await
        .expect("list routes")
        .error_for_status()
        .expect("routes ok")
        .json()
        .await
        .expect("routes json");
    let summary = routes
        .iter()
        .find(|r| r.id == "streaming-col-test")
        .expect("remote route in list");
    assert_eq!(summary.thumbnail_url.as_deref(), Some(remote_thumb));
    assert_eq!(summary.visual_mode, VisualMode::Video);

    let detail: RouteDetail = client
        .get(format!("{base}/api/routes/streaming-col-test"))
        .send()
        .await
        .expect("get detail")
        .error_for_status()
        .expect("detail ok")
        .json()
        .await
        .expect("detail json");
    assert_eq!(detail.summary.thumbnail_url.as_deref(), Some(remote_thumb));
    assert_eq!(detail.video_url, None);
    assert!(!detail.summary.video_cached_local);
    assert!(!detail.summary.video_optimized_60fps);

    let stream_resp = client
        .get(format!("{base}/media/remote-stream/streaming-col-test"))
        .send()
        .await
        .expect("removed remote-stream endpoint");
    assert_eq!(stream_resp.status(), StatusCode::NOT_FOUND);

    let start_without_local = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": "streaming-col-test",
            "ghost": { "mode": "none" }
        }))
        .send()
        .await
        .expect("start ride without local video");
    assert_eq!(start_without_local.status(), StatusCode::BAD_REQUEST);
    let err_body = start_without_local.text().await.expect("error text");
    assert!(err_body.contains("La vidéo locale de ce parcours n'est pas encore prête."));

    server.shutdown();
}

#[tokio::test]
async fn streaming_proxy_endpoints_return_404_and_cancel_endpoint_returns_204() {
    use veloway_core::{save_zip_stream_config, ZipStreamConfig};

    let dir = tempdir().expect("tempdir");
    let storage = Storage::new(dir.path().to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());
    let route_id = "zipstream-fr-col-de-pennes";
    let route_dir = library.route_dir(route_id);
    save_zip_stream_config(
        &route_dir,
        &ZipStreamConfig {
            zip_url: "http://127.0.0.1:9/FR_Col_de_Pennes.zip".to_string(),
            offset: 64,
            length: 1024,
        },
    )
    .expect("save zip cfg");

    let manifest = RouteManifest {
        id: route_id.to_string(),
        name: "Col de Pennes — Double ascension".to_string(),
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
        thumbnail_url: None,
        points: vec![],
    };
    library.save_manifest(&manifest).expect("save manifest");

    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let detail: RouteDetail = client
        .get(format!("{base}/api/routes/{route_id}"))
        .send()
        .await
        .expect("detail")
        .json()
        .await
        .expect("json");
    assert_eq!(detail.video_url, None);

    let head_zip = client
        .head(format!("{base}/media/zip-stream/{route_id}"))
        .send()
        .await
        .expect("head zip-stream");
    assert_eq!(head_zip.status(), StatusCode::NOT_FOUND);

    let get_zip = client
        .get(format!("{base}/media/zip-stream/{route_id}"))
        .header(RANGE, "bytes=4-15")
        .send()
        .await
        .expect("get zip-stream");
    assert_eq!(get_zip.status(), StatusCode::NOT_FOUND);

    let start_resp = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": route_id,
            "ghost": { "mode": "none" }
        }))
        .send()
        .await
        .expect("start ride on uncached zipstream");
    assert_eq!(start_resp.status(), StatusCode::BAD_REQUEST);

    let cancel_resp = client
        .post(format!("{base}/api/routes/{route_id}/cancel-video"))
        .send()
        .await
        .expect("cancel video");
    assert_eq!(cancel_resp.status(), StatusCode::NO_CONTENT);

    server.shutdown();
}

#[tokio::test]
async fn workouts_start_distance_checkpoints_and_gpx_tcx_export_api() {
    let dir = tempdir().expect("tempdir");
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let workouts: Vec<WorkoutPreset> = client
        .get(format!("{base}/api/workouts"))
        .send()
        .await
        .expect("list workouts")
        .error_for_status()
        .expect("workouts ok")
        .json()
        .await
        .expect("workouts json");
    assert_eq!(workouts.len(), 6);
    assert!(workouts.iter().any(|w| w.id == "seuil-3x8"));

    let started: RideTelemetry = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": "alpe-dhuez-21-virages",
            "ghost": { "mode": "none" },
            "startDistanceM": 2000.0,
            "workoutId": "endurance-30"
        }))
        .send()
        .await
        .expect("start workout ride")
        .error_for_status()
        .expect("start ok")
        .json()
        .await
        .expect("start json");
    assert!((started.distance_m - 2000.0).abs() < 1e-6);
    assert_eq!(
        started.workout.as_ref().map(|w| w.workout_id.as_str()),
        Some("endurance-30")
    );

    let biased: RideTelemetry = client
        .post(format!("{base}/api/ride/workout-bias"))
        .json(&json!({ "biasPct": 110.0 }))
        .send()
        .await
        .expect("workout bias")
        .error_for_status()
        .expect("bias ok")
        .json()
        .await
        .expect("bias json");
    assert_eq!(biased.workout.as_ref().map(|w| w.bias_pct), Some(110.0));

    let skipped: RideTelemetry = client
        .post(format!("{base}/api/ride/workout-skip"))
        .send()
        .await
        .expect("workout skip")
        .error_for_status()
        .expect("skip ok")
        .json()
        .await
        .expect("skip json");
    assert_eq!(skipped.workout.as_ref().map(|w| w.block_index), Some(1));

    tokio::time::sleep(Duration::from_millis(1200)).await;

    let record: RideRecord = client
        .post(format!("{base}/api/ride/finish"))
        .send()
        .await
        .expect("finish")
        .error_for_status()
        .expect("finish ok")
        .json()
        .await
        .expect("finish json");
    assert_eq!(record.workout_name.as_deref(), Some("Endurance douce"));
    assert!(!record.is_personal_best);

    let detail: RouteDetail = client
        .get(format!("{base}/api/routes/alpe-dhuez-21-virages"))
        .send()
        .await
        .expect("detail")
        .error_for_status()
        .expect("detail ok")
        .json()
        .await
        .expect("detail json");
    assert!(detail
        .summary
        .resume_distance_m
        .is_some_and(|d| d >= 2000.0));

    let gpx: ExportedRideFile = client
        .get(format!(
            "{base}/api/history/{}/export?format=gpx",
            record.id
        ))
        .send()
        .await
        .expect("export gpx")
        .error_for_status()
        .expect("gpx ok")
        .json()
        .await
        .expect("gpx json");
    assert!(gpx.filename.ends_with(".gpx"));
    assert!(gpx.content.contains("<gpx"));

    let tcx: ExportedRideFile = client
        .get(format!(
            "{base}/api/history/{}/export?format=tcx",
            record.id
        ))
        .send()
        .await
        .expect("export tcx")
        .error_for_status()
        .expect("tcx ok")
        .json()
        .await
        .expect("tcx json");
    assert!(tcx.filename.ends_with(".tcx"));
    assert!(tcx.content.contains("<TrainingCenterDatabase"));

    server.shutdown();
}

#[tokio::test]
async fn import_zwo_workout_persists_lists_and_runs_in_erg_mode() {
    let dir = tempdir().expect("tempdir");
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let zwo_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<workout_file>
  <name>Sweet Spot Custom</name>
  <description>Import Zwift test</description>
  <workout>
    <Warmup Duration="180" PowerLow="0.50" PowerHigh="0.70"/>
    <SteadyState Duration="300" Power="0.88" Cadence="90"/>
    <Cooldown Duration="180" PowerLow="0.65" PowerHigh="0.45"/>
  </workout>
</workout_file>"#;

    let imported: WorkoutPreset = client
        .post(format!("{base}/api/workouts/import-zwo"))
        .json(&json!({
            "filename": "Sweet Spot Custom.zwo",
            "zwoContent": zwo_xml
        }))
        .send()
        .await
        .expect("import zwo")
        .error_for_status()
        .expect("import zwo ok")
        .json()
        .await
        .expect("imported zwo json");
    assert_eq!(imported.id, "zwo-sweet-spot-custom");
    assert_eq!(imported.name, "Sweet Spot Custom");
    assert_eq!(imported.category, "Personnalisé");
    assert_eq!(imported.total_duration_sec, 660);
    assert_eq!(imported.blocks.len(), 7);

    let workouts: Vec<WorkoutPreset> = client
        .get(format!("{base}/api/workouts"))
        .send()
        .await
        .expect("list workouts")
        .error_for_status()
        .expect("list workouts ok")
        .json()
        .await
        .expect("workouts json");
    assert_eq!(workouts.len(), 7);
    assert_eq!(workouts[0].id, "zwo-sweet-spot-custom");

    let started: RideTelemetry = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": "alpe-dhuez-21-virages",
            "ghost": { "mode": "none" },
            "workoutId": "zwo-sweet-spot-custom"
        }))
        .send()
        .await
        .expect("start custom zwo ride")
        .error_for_status()
        .expect("start custom zwo ok")
        .json()
        .await
        .expect("start custom zwo json");
    assert_eq!(
        started.workout.as_ref().map(|w| w.workout_id.as_str()),
        Some("zwo-sweet-spot-custom")
    );
    assert_eq!(
        started.workout.as_ref().map(|w| w.workout_name.as_str()),
        Some("Sweet Spot Custom")
    );

    let invalid_resp = client
        .post(format!("{base}/api/workouts/import-zwo"))
        .json(&json!({
            "filename": "empty.zwo",
            "zwoContent": "<workout_file><workout></workout></workout_file>"
        }))
        .send()
        .await
        .expect("invalid zwo");
    assert_eq!(invalid_resp.status(), StatusCode::BAD_REQUEST);

    server.shutdown();
}

#[tokio::test]
async fn resistance_test_weekly_goal_clamping_and_history_deletion_api() {
    let dir = tempdir().expect("tempdir");
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let mut profile: UserProfile = client
        .get(format!("{base}/api/profile"))
        .send()
        .await
        .expect("get profile")
        .error_for_status()
        .expect("profile ok")
        .json()
        .await
        .expect("profile json");
    assert_eq!(profile.weekly_goal_km, 80.0);

    profile.weekly_goal_km = 999.0;
    let clamped_high: UserProfile = client
        .put(format!("{base}/api/profile"))
        .json(&profile)
        .send()
        .await
        .expect("put high goal")
        .error_for_status()
        .expect("put high ok")
        .json()
        .await
        .expect("high json");
    assert_eq!(clamped_high.weekly_goal_km, 500.0);

    profile.weekly_goal_km = 2.0;
    let clamped_low: UserProfile = client
        .put(format!("{base}/api/profile"))
        .json(&profile)
        .send()
        .await
        .expect("put low goal")
        .error_for_status()
        .expect("put low ok")
        .json()
        .await
        .expect("low json");
    assert_eq!(clamped_low.weekly_goal_km, 10.0);

    let tested: SensorState = client
        .post(format!("{base}/api/sensors/test-resistance"))
        .send()
        .await
        .expect("test resistance")
        .error_for_status()
        .expect("test resistance ok")
        .json()
        .await
        .expect("test resistance json");
    assert_eq!(tested.last_trainer_command.as_deref(), Some("Sim +6.0 %"));
    assert!(tested.live_power_w > 0.0);
    assert!(tested.live_cadence_rpm > 0.0);
    assert!(tested.live_hr_bpm.is_some());

    let _ = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": "alpe-dhuez-21-virages",
            "ghost": { "mode": "none" }
        }))
        .send()
        .await
        .expect("start ride")
        .error_for_status()
        .expect("start ok");
    tokio::time::sleep(Duration::from_millis(600)).await;
    let record: RideRecord = client
        .post(format!("{base}/api/ride/finish"))
        .send()
        .await
        .expect("finish ride")
        .error_for_status()
        .expect("finish ok")
        .json()
        .await
        .expect("finish json");

    let before_delete: Vec<RideRecord> = client
        .get(format!("{base}/api/history"))
        .send()
        .await
        .expect("history before")
        .json()
        .await
        .expect("history before json");
    assert_eq!(before_delete.len(), 1);
    assert_eq!(before_delete[0].id, record.id);

    let after_delete: Vec<RideRecord> = client
        .delete(format!("{base}/api/history/{}", record.id))
        .send()
        .await
        .expect("delete history")
        .error_for_status()
        .expect("delete history ok")
        .json()
        .await
        .expect("delete history json");
    assert!(after_delete.is_empty());

    let persisted: Vec<RideRecord> = client
        .get(format!("{base}/api/history"))
        .send()
        .await
        .expect("history after")
        .json()
        .await
        .expect("history after json");
    assert!(persisted.is_empty());

    server.shutdown();
}

#[tokio::test]
async fn system_capabilities_remote_stream_and_cache_video_api_work() {
    use std::process::Command as StdCommand;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = tempdir().expect("tempdir");
    let has_ffmpeg = veloway_core::is_ffmpeg_available();
    let mp4_body: Vec<u8> = if has_ffmpeg {
        let sample_mp4 = dir.path().join("upstream_sample.mp4");
        let status = StdCommand::new("ffmpeg")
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
        fs::read(&sample_mp4).expect("read generated mp4")
    } else {
        (0..12_288usize).map(|i| ((i * 17) % 251) as u8).collect()
    };
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let upstream_addr = upstream_listener.local_addr().expect("addr");
    let upstream_bytes = mp4_body.clone();
    let upstream_task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = upstream_listener.accept().await else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let is_head = req.starts_with("HEAD ");
            let range = req
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()));

            if is_head {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    upstream_bytes.len()
                );
                let _ = stream.write_all(header.as_bytes()).await;
            } else if let Some(r) = range {
                if let Some((s, e)) = r.strip_prefix("bytes=").and_then(|x| x.split_once('-')) {
                    let start: usize = s.parse().unwrap_or(0);
                    let end: usize = e
                        .parse()
                        .unwrap_or(upstream_bytes.len() - 1)
                        .min(upstream_bytes.len() - 1);
                    let slice = &upstream_bytes[start..=end];
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        upstream_bytes.len(),
                        slice.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(slice).await;
                }
            } else {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    upstream_bytes.len()
                );
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream.write_all(&upstream_bytes).await;
            }
        }
    });

    let storage = Storage::new(dir.path().to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());
    let route_id = "remote-cache-route";
    let manifest = RouteManifest {
        id: route_id.to_string(),
        name: "Remote Cache Test".to_string(),
        region: "Alpes".to_string(),
        country: "France".to_string(),
        visual_mode: VisualMode::Video,
        distance_m: 1000.0,
        elevation_gain_m: 50.0,
        max_grade_pct: 5.0,
        avg_grade_pct: 3.0,
        difficulty: Difficulty::Plat,
        video_file: None,
        video_url: Some(format!("http://{upstream_addr}/remote.mp4")),
        thumbnail_file: None,
        thumbnail_url: None,
        points: vec![
            RoutePoint {
                dist_m: 0.0,
                lat: 45.0,
                lon: 6.0,
                alt_m: 500.0,
                grade_pct: 3.0,
                bearing_deg: 0.0,
                video_sec: Some(0.0),
                pano_url: None,
            },
            RoutePoint {
                dist_m: 1000.0,
                lat: 45.009,
                lon: 6.0,
                alt_m: 550.0,
                grade_pct: 3.0,
                bearing_deg: 0.0,
                video_sec: Some(120.0),
                pano_url: None,
            },
        ],
    };
    library.save_manifest(&manifest).expect("save manifest");

    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let caps: SystemCapabilities = client
        .get(format!("{base}/api/system/capabilities"))
        .send()
        .await
        .expect("capabilities")
        .error_for_status()
        .expect("capabilities ok")
        .json()
        .await
        .expect("capabilities json");
    assert_eq!(caps.ffmpeg_available, has_ffmpeg);
    assert_eq!(caps.app_version, env!("CARGO_PKG_VERSION"));
    assert!(!caps.updater_supported);

    let update_check: UpdateCheckResult = client
        .get(format!("{base}/api/system/update-check"))
        .send()
        .await
        .expect("update check")
        .error_for_status()
        .expect("update check ok")
        .json()
        .await
        .expect("update check json");
    assert!(!update_check.supported);
    assert!(!update_check.available);
    assert_eq!(update_check.current_version, env!("CARGO_PKG_VERSION"));
    assert!(update_check.latest_version.is_none());
    assert!(update_check.notes.is_none());
    assert!(update_check.pub_date.is_none());

    let detail_before: RouteDetail = client
        .get(format!("{base}/api/routes/{route_id}"))
        .send()
        .await
        .expect("detail before cache")
        .json()
        .await
        .expect("detail before json");
    assert_eq!(detail_before.video_url, None);

    let head_resp = client
        .head(format!("{base}/media/remote-stream/{route_id}"))
        .send()
        .await
        .expect("remote head");
    assert_eq!(head_resp.status(), StatusCode::NOT_FOUND);

    let part_resp = client
        .get(format!("{base}/media/remote-stream/{route_id}"))
        .header(RANGE, "bytes=100-599")
        .send()
        .await
        .expect("remote get range");
    assert_eq!(part_resp.status(), StatusCode::NOT_FOUND);

    let zip_resp = client
        .get(format!("{base}/media/zip-stream/{route_id}"))
        .send()
        .await
        .expect("zip get");
    assert_eq!(zip_resp.status(), StatusCode::NOT_FOUND);

    let start_before = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": route_id,
            "ghost": { "mode": "none" }
        }))
        .send()
        .await
        .expect("start before cache");
    assert_eq!(start_before.status(), StatusCode::BAD_REQUEST);

    let cached: RouteSummary = client
        .post(format!("{base}/api/routes/{route_id}/cache-video"))
        .send()
        .await
        .expect("cache video")
        .error_for_status()
        .expect("cache ok")
        .json()
        .await
        .expect("cache json");
    assert!(cached.video_cached_local);
    assert_eq!(cached.video_optimized_60fps, has_ffmpeg);

    let cached_empty_obj: RouteSummary = client
        .post(format!("{base}/api/routes/{route_id}/cache-video"))
        .json(&json!({}))
        .send()
        .await
        .expect("cache video empty json")
        .error_for_status()
        .expect("cache empty json ok")
        .json()
        .await
        .expect("cache empty json parse");
    assert!(cached_empty_obj.video_cached_local);
    assert_eq!(cached_empty_obj.video_optimized_60fps, has_ffmpeg);

    let detail: RouteDetail = client
        .get(format!("{base}/api/routes/{route_id}"))
        .send()
        .await
        .expect("detail after cache")
        .json()
        .await
        .expect("detail json");
    let expected_url = if has_ffmpeg {
        "/media/remote-cache-route/video_60fps.mp4"
    } else {
        "/media/remote-cache-route/video.mp4"
    };
    assert_eq!(detail.video_url.as_deref(), Some(expected_url));

    let start_after = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": route_id,
            "ghost": { "mode": "none" }
        }))
        .send()
        .await
        .expect("start after cache");
    assert_eq!(start_after.status(), StatusCode::OK);

    upstream_task.abort();
    server.shutdown();
}

#[tokio::test]
async fn system_debug_log_endpoint_returns_log_and_file_path() {
    let dir = tempdir().expect("tempdir");
    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: false,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let resp = client
        .get(format!("{base}/api/system/debug-log"))
        .send()
        .await
        .expect("debug log request");
    assert_eq!(resp.status(), StatusCode::OK);
    let snapshot: DebugLogSnapshot = resp.json().await.expect("debug log json");
    assert!(snapshot.log.contains("Veloway v"));
    assert!(snapshot
        .file_path
        .as_deref()
        .is_some_and(|p| p.ends_with("debug-telemetry.log")));

    let _ = client
        .post(format!("{base}/api/ride/start"))
        .json(&json!({
            "routeId": "alpe-dhuez-21-virages",
            "ghost": { "mode": "none" }
        }))
        .send()
        .await
        .expect("start ride")
        .error_for_status()
        .expect("start ride ok");

    tokio::time::sleep(Duration::from_millis(350)).await;

    let after: DebugLogSnapshot = client
        .get(format!("{base}/api/system/debug-log"))
        .send()
        .await
        .expect("debug log after ride")
        .error_for_status()
        .expect("debug log after ride ok")
        .json()
        .await
        .expect("debug log after ride json");
    assert!(after.log.contains("RIDE state=Running"));

    server.shutdown();
}

#[tokio::test]
async fn startup_preloader_prepares_all_present_videos_and_emits_ws_events() {
    use std::process::Command as StdCommand;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = tempdir().expect("tempdir");
    let has_ffmpeg = veloway_core::is_ffmpeg_available();
    let mp4_body: Vec<u8> = if has_ffmpeg {
        let sample_mp4 = dir.path().join("preload_sample.mp4");
        let status = StdCommand::new("ffmpeg")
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
        fs::read(&sample_mp4).expect("read generated mp4")
    } else {
        (0..12_288usize).map(|i| ((i * 29) % 251) as u8).collect()
    };

    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let upstream_addr = upstream_listener.local_addr().expect("addr");
    let upstream_bytes = mp4_body.clone();
    let upstream_task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = upstream_listener.accept().await else {
                break;
            };
            let bytes = upstream_bytes.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await;
                tokio::time::sleep(Duration::from_millis(120)).await;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream.write_all(&bytes).await;
            });
        }
    });

    let storage = Storage::new(dir.path().to_path_buf());
    let library = RouteLibrary::new(storage.routes_dir());
    for (route_id, name, distance_m) in [
        ("preload-route-alpha", "Preload Alpha", 800.0),
        ("preload-route-beta", "Preload Beta", 1500.0),
    ] {
        let manifest = RouteManifest {
            id: route_id.to_string(),
            name: name.to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m,
            elevation_gain_m: 40.0,
            max_grade_pct: 5.0,
            avg_grade_pct: 3.0,
            difficulty: Difficulty::Plat,
            video_file: None,
            video_url: Some(format!("http://{upstream_addr}/{route_id}.mp4")),
            thumbnail_file: None,
            thumbnail_url: None,
            points: vec![
                RoutePoint {
                    dist_m: 0.0,
                    lat: 45.0,
                    lon: 6.0,
                    alt_m: 500.0,
                    grade_pct: 3.0,
                    bearing_deg: 0.0,
                    video_sec: Some(0.0),
                    pano_url: None,
                },
                RoutePoint {
                    dist_m: distance_m,
                    lat: 45.008,
                    lon: 6.0,
                    alt_m: 540.0,
                    grade_pct: 3.0,
                    bearing_deg: 0.0,
                    video_sec: Some(60.0),
                    pano_url: None,
                },
            ],
        };
        library.save_manifest(&manifest).expect("save manifest");
    }

    let config = ServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        simulator: true,
        static_dir: None,
        offline_seed: true,
        preload_videos: true,
    };
    let server = TestServer::start(config).await;
    let client = reqwest::Client::new();
    let base = server.base_url();

    let (mut ws_stream, _) = connect_async(server.ws_url()).await.expect("ws connect");
    let ws_task = tokio::spawn(async move {
        let mut saw_progress = false;
        let mut saw_routes_changed = false;
        for _ in 0..80 {
            if saw_progress && saw_routes_changed {
                break;
            }
            let Ok(Some(Ok(msg))) = timeout(Duration::from_secs(5), ws_stream.next()).await else {
                break;
            };
            if let WsMessage::Text(text) = msg {
                if let Ok(val) = serde_json::from_str::<Value>(&text) {
                    match val.get("type").and_then(|v| v.as_str()) {
                        Some("downloadProgress") => saw_progress = true,
                        Some("routesChanged") => saw_routes_changed = true,
                        _ => {}
                    }
                }
            }
        }
        (saw_progress, saw_routes_changed)
    });

    timeout(Duration::from_secs(15), async {
        loop {
            let routes: Vec<RouteSummary> = client
                .get(format!("{base}/api/routes"))
                .send()
                .await
                .expect("list routes")
                .error_for_status()
                .expect("routes ok")
                .json()
                .await
                .expect("routes json");
            let alpha = routes.iter().find(|r| r.id == "preload-route-alpha");
            let beta = routes.iter().find(|r| r.id == "preload-route-beta");
            if let (Some(a), Some(b)) = (alpha, beta) {
                if a.video_cached_local
                    && b.video_cached_local
                    && a.video_optimized_60fps == has_ffmpeg
                    && b.video_optimized_60fps == has_ffmpeg
                {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    })
    .await
    .expect("both video routes must be prepared automatically at startup");

    let (saw_progress, saw_routes_changed) = timeout(Duration::from_secs(3), ws_task)
        .await
        .expect("ws task finish")
        .expect("join ws task");
    assert!(saw_progress);
    assert!(saw_routes_changed);

    for route_id in ["preload-route-alpha", "preload-route-beta"] {
        let start_resp = client
            .post(format!("{base}/api/ride/start"))
            .json(&json!({
                "routeId": route_id,
                "ghost": { "mode": "none" }
            }))
            .send()
            .await
            .expect("start preloaded route");
        assert_eq!(start_resp.status(), StatusCode::OK);
        let finish_resp = client
            .post(format!("{base}/api/ride/finish"))
            .send()
            .await
            .expect("finish preloaded route");
        assert_eq!(finish_resp.status(), StatusCode::OK);
    }

    upstream_task.abort();
    server.shutdown();
}
