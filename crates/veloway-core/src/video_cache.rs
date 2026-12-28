use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::time::Duration;

use futures::StreamExt;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::route::{RouteLibrary, RouteManifest};
use crate::types::{DownloadProgress, DownloadStatus};
use crate::zip_stream::load_zip_stream_config;
use crate::{Result, VelowayError};

const VIDEO_60FPS_FILENAME: &str = "video_60fps.mp4";
const VIDEO_LOCAL_FILENAME: &str = "video.mp4";
const VIDEO_RAW_FILENAME: &str = "video_raw.mp4";
const VIDEO_RAW_TMP_FILENAME: &str = "video_raw.mp4.tmp";
const VIDEO_60FPS_TMP_FILENAME: &str = "video_60fps.tmp.mp4";

fn resolve_ffmpeg_bin() -> PathBuf {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            for candidate in ["ffmpeg.exe", "ffmpeg"] {
                let path = exe_dir.join(candidate);
                if path.is_file() {
                    return path;
                }
            }
        }
    }
    PathBuf::from("ffmpeg")
}

pub fn is_ffmpeg_available() -> bool {
    StdCommand::new(resolve_ffmpeg_bin())
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn build_download_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("Veloway/0.1 (indoor cycling simulator)")
        .connect_timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

async fn download_stream_to_file<F>(
    url: &str,
    range: Option<(u64, u64)>,
    expected_total: Option<u64>,
    dest_path: &Path,
    route_id: &str,
    max_progress_pct: f64,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadProgress),
{
    let client = build_download_client();
    let mut req = client.get(url);
    if let Some((start, end)) = range {
        req = req.header(reqwest::header::RANGE, format!("bytes={start}-{end}"));
    }

    let resp = req.send().await?;
    let status = resp.status();
    if range.is_some() {
        if status != reqwest::StatusCode::PARTIAL_CONTENT && !status.is_success() {
            return Err(VelowayError::InvalidRoute(format!(
                "Échec du téléchargement vidéo (HTTP {status})"
            )));
        }
    } else if !status.is_success() {
        return Err(VelowayError::InvalidRoute(format!(
            "Échec du téléchargement vidéo (HTTP {status})"
        )));
    }

    let total_bytes = expected_total
        .or_else(|| resp.content_length())
        .filter(|&n| n > 0);

    let mut file = File::create(dest_path).await?;
    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_reported_pct: f64 = -1.0;

    on_progress(DownloadProgress {
        catalog_id: route_id.to_string(),
        status: DownloadStatus::Downloading,
        progress_pct: 0.0,
        message: "Téléchargement de la vidéo locale…".to_string(),
    });

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res?;
        file.write_all(&chunk).await?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);

        if let Some(total) = total_bytes {
            let ratio = ((downloaded as f64) / (total as f64)).clamp(0.0, 1.0);
            let pct = ratio * max_progress_pct;
            if pct - last_reported_pct >= 1.0 || downloaded >= total {
                last_reported_pct = pct;
                on_progress(DownloadProgress {
                    catalog_id: route_id.to_string(),
                    status: DownloadStatus::Downloading,
                    progress_pct: pct,
                    message: format!(
                        "Téléchargement local : {:.0} / {:.0} Mo",
                        (downloaded as f64) / (1024.0 * 1024.0),
                        (total as f64) / (1024.0 * 1024.0)
                    ),
                });
            }
        }
    }

    file.flush().await?;
    drop(file);

    if downloaded == 0 {
        return Err(VelowayError::InvalidRoute(
            "Le fichier vidéo téléchargé est vide".to_string(),
        ));
    }

    Ok(())
}

const VIDEO_OPTIMIZE_VF: &str = "scale='if(lt(ih,1080),trunc(oh*a/2)*2,iw)':'if(lt(ih,1080),1080,ih)':flags=lanczos,unsharp=3:3:0.25:3:3:0.0,framerate=fps=60:interp_start=0:interp_end=255:scene=100";
const VIDEO_OPTIMIZE_MSG: &str = "Upscale 1080p & fluidification 60 fps…";

async fn optimize_video_1080p60<F>(
    src_path: &Path,
    tmp_out_path: &Path,
    estimated_duration_sec: f64,
    route_id: &str,
    progress_start_pct: f64,
    progress_end_pct: f64,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadProgress),
{
    let start_pct = progress_start_pct.clamp(0.0, 99.0);
    let span_pct = (progress_end_pct.clamp(start_pct, 99.5) - start_pct).max(0.0);

    on_progress(DownloadProgress {
        catalog_id: route_id.to_string(),
        status: DownloadStatus::Extracting,
        progress_pct: start_pct,
        message: VIDEO_OPTIMIZE_MSG.to_string(),
    });

    let mut child = Command::new(resolve_ffmpeg_bin())
        .args(["-y", "-v", "error", "-progress", "pipe:1", "-i"])
        .arg(src_path)
        .args([
            "-vf",
            VIDEO_OPTIMIZE_VF,
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "21",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "60",
            "-keyint_min",
            "60",
            "-movflags",
            "+faststart",
            "-an",
        ])
        .arg(tmp_out_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stderr_task = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        let mut last_pct = start_pct;
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(raw_us) = line.strip_prefix("out_time_us=") {
                if let Ok(micros) = raw_us.trim().parse::<f64>() {
                    if micros.is_finite() && micros >= 0.0 {
                        let elapsed_sec = micros / 1_000_000.0;
                        let ratio = (elapsed_sec / estimated_duration_sec.max(1.0)).clamp(0.0, 1.0);
                        let pct = start_pct + ratio * span_pct;
                        if pct - last_pct >= 0.5 {
                            last_pct = pct;
                            on_progress(DownloadProgress {
                                catalog_id: route_id.to_string(),
                                status: DownloadStatus::Extracting,
                                progress_pct: pct,
                                message: VIDEO_OPTIMIZE_MSG.to_string(),
                            });
                        }
                    }
                }
            }
        }
    }

    let status = child.wait().await?;
    let stderr_text = match stderr_task {
        Some(handle) => handle.await.unwrap_or_default(),
        None => String::new(),
    };

    if !status.success() {
        return Err(VelowayError::InvalidRoute(format!(
            "Échec de l'optimisation 1080p 60 fps : {}",
            stderr_text.trim()
        )));
    }

    Ok(())
}

pub async fn optimize_local_video_file<F>(
    src_path: &Path,
    route_dir: &Path,
    estimated_duration_sec: f64,
    route_id: &str,
    progress_start_pct: f64,
    progress_end_pct: f64,
    on_progress: &mut F,
) -> Result<String>
where
    F: FnMut(DownloadProgress),
{
    let tmp_60fps = route_dir.join(VIDEO_60FPS_TMP_FILENAME);
    let final_60fps = route_dir.join(VIDEO_60FPS_FILENAME);

    let transcode_res = optimize_video_1080p60(
        src_path,
        &tmp_60fps,
        estimated_duration_sec,
        route_id,
        progress_start_pct,
        progress_end_pct,
        on_progress,
    )
    .await;

    if let Err(err) = transcode_res {
        let _ = tokio::fs::remove_file(&tmp_60fps).await;
        return Err(err);
    }

    if let Err(err) = tokio::fs::rename(&tmp_60fps, &final_60fps).await {
        let _ = tokio::fs::remove_file(&tmp_60fps).await;
        return Err(err.into());
    }

    Ok(VIDEO_60FPS_FILENAME.to_string())
}

pub async fn cache_and_optimize_route_video<F>(
    library: &RouteLibrary,
    route_id: &str,
    mut on_progress: F,
) -> Result<RouteManifest>
where
    F: FnMut(DownloadProgress),
{
    let mut manifest = library.load_manifest(route_id)?;

    if manifest
        .video_url
        .as_deref()
        .is_some_and(|u| u.trim().starts_with("youtube://"))
    {
        return Err(VelowayError::InvalidRoute(
            "Les vidéos YouTube HD se lisent en streaming direct".to_string(),
        ));
    }

    let route_dir = library.route_dir(&manifest.id);
    std::fs::create_dir_all(&route_dir)?;

    let will_optimize = is_ffmpeg_available();
    let existing_local: Option<PathBuf> = manifest
        .video_file
        .as_deref()
        .map(|f| route_dir.join(f))
        .filter(|p| p.is_file());

    if existing_local.is_some()
        && (!will_optimize || manifest.video_file.as_deref() == Some(VIDEO_60FPS_FILENAME))
    {
        on_progress(DownloadProgress {
            catalog_id: manifest.id.clone(),
            status: DownloadStatus::Ready,
            progress_pct: 100.0,
            message: "Vidéo locale prête".to_string(),
        });
        return Ok(manifest);
    }

    let video_raw = route_dir.join(VIDEO_RAW_FILENAME);
    let video_raw_tmp = route_dir.join(VIDEO_RAW_TMP_FILENAME);
    let mut downloaded_temp = false;

    let source_path = if let Some(existing) = existing_local {
        existing
    } else {
        let max_dl_pct = if will_optimize { 55.0 } else { 98.0 };
        let dl_result = if let Some(cfg) = load_zip_stream_config(&route_dir) {
            if cfg.length == 0 {
                Err(VelowayError::InvalidRoute(
                    "Configuration de flux ZIP invalide".to_string(),
                ))
            } else {
                let abs_start = cfg.offset;
                let abs_end = cfg.offset.saturating_add(cfg.length - 1);
                download_stream_to_file(
                    &cfg.zip_url,
                    Some((abs_start, abs_end)),
                    Some(cfg.length),
                    &video_raw_tmp,
                    &manifest.id,
                    max_dl_pct,
                    &mut on_progress,
                )
                .await
            }
        } else if let Some(remote_url) = manifest
            .video_url
            .as_deref()
            .map(str::trim)
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        {
            download_stream_to_file(
                remote_url,
                None,
                None,
                &video_raw_tmp,
                &manifest.id,
                max_dl_pct,
                &mut on_progress,
            )
            .await
        } else {
            Err(VelowayError::InvalidRoute(
                "Ce parcours ne possède pas de source vidéo téléchargeable".to_string(),
            ))
        };

        if let Err(err) = dl_result {
            let _ = tokio::fs::remove_file(&video_raw_tmp).await;
            let _ = tokio::fs::remove_file(&video_raw).await;
            return Err(err);
        }

        tokio::fs::rename(&video_raw_tmp, &video_raw).await?;
        downloaded_temp = true;
        video_raw.clone()
    };

    if will_optimize {
        let estimated_duration_sec = manifest
            .points
            .iter()
            .rev()
            .find_map(|p| p.video_sec)
            .filter(|&d| d.is_finite() && d > 1.0)
            .unwrap_or(1800.0);
        let progress_start = if downloaded_temp { 55.0 } else { 5.0 };

        let optimized_res = optimize_local_video_file(
            &source_path,
            &route_dir,
            estimated_duration_sec,
            &manifest.id,
            progress_start,
            98.0,
            &mut on_progress,
        )
        .await;

        let optimized_filename = match optimized_res {
            Ok(filename) => filename,
            Err(err) => {
                if downloaded_temp {
                    let _ = tokio::fs::remove_file(&video_raw).await;
                }
                return Err(err);
            }
        };

        if downloaded_temp {
            let _ = tokio::fs::remove_file(&video_raw).await;
        }
        manifest.video_file = Some(optimized_filename);
        library.save_manifest(&manifest)?;
        on_progress(DownloadProgress {
            catalog_id: manifest.id.clone(),
            status: DownloadStatus::Ready,
            progress_pct: 100.0,
            message: "Vidéo locale 1080p 60 fps prête".to_string(),
        });
        return Ok(manifest);
    }

    if downloaded_temp {
        let final_local = route_dir.join(VIDEO_LOCAL_FILENAME);
        tokio::fs::rename(&video_raw, &final_local).await?;
        manifest.video_file = Some(VIDEO_LOCAL_FILENAME.to_string());
        library.save_manifest(&manifest)?;
    }

    on_progress(DownloadProgress {
        catalog_id: manifest.id.clone(),
        status: DownloadStatus::Ready,
        progress_pct: 100.0,
        message: "Vidéo locale prête".to_string(),
    });
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use tempfile::tempdir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::types::{Difficulty, RoutePoint, VisualMode};

    fn sample_manifest(id: &str, video_url: String) -> RouteManifest {
        RouteManifest {
            id: id.to_string(),
            name: "Parcours Cache Test".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 1000.0,
            elevation_gain_m: 50.0,
            max_grade_pct: 6.0,
            avg_grade_pct: 4.0,
            difficulty: Difficulty::Vallonne,
            video_file: None,
            video_url: Some(video_url),
            thumbnail_file: None,
            thumbnail_url: None,
            points: vec![
                RoutePoint {
                    dist_m: 0.0,
                    lat: 45.0,
                    lon: 6.0,
                    alt_m: 500.0,
                    grade_pct: 4.0,
                    bearing_deg: 0.0,
                    video_sec: Some(0.0),
                    pano_url: None,
                },
                RoutePoint {
                    dist_m: 1000.0,
                    lat: 45.009,
                    lon: 6.0,
                    alt_m: 550.0,
                    grade_pct: 4.0,
                    bearing_deg: 0.0,
                    video_sec: Some(2.0),
                    pano_url: None,
                },
            ],
        }
    }

    #[tokio::test]
    async fn cache_route_video_rejects_youtube_routes() {
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let manifest = sample_manifest("yt-route", "youtube://X9pjATWhGas?start=10".to_string());
        library.save_manifest(&manifest).expect("save manifest");

        let err = cache_and_optimize_route_video(&library, "yt-route", |_| {})
            .await
            .expect_err("youtube must be rejected");
        assert!(err.to_string().contains("YouTube HD"));
    }

    #[tokio::test]
    async fn cache_route_video_returns_ready_immediately_when_already_optimized() {
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let mut manifest =
            sample_manifest("already-opt", "https://example.com/ride.mp4".to_string());
        let route_dir = library.route_dir("already-opt");
        std::fs::create_dir_all(&route_dir).expect("mkdir route");
        std::fs::write(route_dir.join(VIDEO_60FPS_FILENAME), b"already-optimized").expect("write");
        manifest.video_file = Some(VIDEO_60FPS_FILENAME.to_string());
        library.save_manifest(&manifest).expect("save manifest");

        let mut statuses = Vec::new();
        let updated = cache_and_optimize_route_video(&library, "already-opt", |p| {
            statuses.push(p.status);
        })
        .await
        .expect("cache already optimized");

        assert_eq!(updated.video_file.as_deref(), Some("video_60fps.mp4"));
        assert_eq!(statuses, vec![DownloadStatus::Ready]);
    }

    #[tokio::test]
    async fn cache_route_video_upscales_to_1080p_and_smooths_to_60fps_automatically() {
        if !is_ffmpeg_available() {
            return;
        }
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let sample_mp4 = dir.path().join("sample_src_25fps.mp4");

        let gen = StdCommand::new("ffmpeg")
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
        if !gen.success() {
            return;
        }

        let payload = std::fs::read(&sample_mp4).expect("read generated mp4");
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server_bytes = payload.clone();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    server_bytes.len()
                );
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream.write_all(&server_bytes).await;
            }
        });

        let manifest = sample_manifest("mock-1080p60", format!("http://{addr}/ride.mp4"));
        library.save_manifest(&manifest).expect("save manifest");

        let mut progress_events = Vec::new();
        let updated = cache_and_optimize_route_video(&library, "mock-1080p60", |p| {
            progress_events.push(p);
        })
        .await
        .expect("transcode 1080p 60fps");
        server_task.abort();

        let output_path = library.route_dir("mock-1080p60").join("video_60fps.mp4");
        assert_eq!(updated.video_file.as_deref(), Some("video_60fps.mp4"));
        assert!(output_path.is_file());
        assert!(!library
            .route_dir("mock-1080p60")
            .join("video_raw.mp4")
            .exists());
        assert!(!library
            .route_dir("mock-1080p60")
            .join(VIDEO_60FPS_TMP_FILENAME)
            .exists());
        assert!(progress_events
            .iter()
            .any(|p| p.status == DownloadStatus::Extracting
                && p.message == "Upscale 1080p & fluidification 60 fps…"));
        assert_eq!(
            progress_events.last().map(|p| p.status),
            Some(DownloadStatus::Ready)
        );

        let favs = HashSet::new();
        let summary = library.build_summary(&updated, &favs, &[], Some("/media"));
        assert!(summary.video_cached_local);
        assert!(summary.video_optimized_60fps);

        if let Ok(probe) = StdCommand::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=height,r_frame_rate",
                "-of",
                "csv=p=0",
            ])
            .arg(&output_path)
            .output()
        {
            if probe.status.success() {
                let text = String::from_utf8_lossy(&probe.stdout);
                let parts: Vec<&str> = text.trim().split(',').collect();
                assert_eq!(parts.len(), 2, "unexpected ffprobe output: {text}");
                let height: u32 = parts[0].trim().parse().expect("parse height");
                assert!(height >= 1080, "expected height >= 1080, got {height}");
                assert_eq!(parts[1].trim(), "60/1");
            }
        }
    }

    #[tokio::test]
    async fn optimize_local_video_file_cleans_up_tmp_on_failure() {
        if !is_ffmpeg_available() {
            return;
        }
        let dir = tempdir().expect("tempdir");
        let bad_src = dir.path().join("corrupt.mp4");
        std::fs::write(&bad_src, b"not-a-valid-mp4").expect("write bad mp4");

        let mut forward = |_p: DownloadProgress| {};
        let res = optimize_local_video_file(
            &bad_src,
            dir.path(),
            10.0,
            "corrupt-route",
            85.0,
            99.0,
            &mut forward,
        )
        .await;
        assert!(res.is_err());
        assert!(!dir.path().join(VIDEO_60FPS_TMP_FILENAME).exists());
        assert!(!dir.path().join(VIDEO_60FPS_FILENAME).exists());
    }
}
