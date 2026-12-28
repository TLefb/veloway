use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use veloway_core::{assign_slope_weighted_video_times, RouteLibrary, VisualMode};

const DEMO_VIDEO_DURATION_SEC: f64 = 30.0;

pub fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|out| out.status.success())
}

pub fn ffprobe_available() -> bool {
    Command::new("ffprobe")
        .arg("-version")
        .output()
        .is_ok_and(|out| out.status.success())
}

pub fn generate_alpine_demo_video(
    library: &RouteLibrary,
    route_id: &str,
) -> Result<Option<PathBuf>> {
    if !ffmpeg_available() {
        return Ok(None);
    }

    let mut manifest = library.load_manifest(route_id)?;
    let dir = library.route_dir(route_id);
    std::fs::create_dir_all(&dir)?;
    let video_path = dir.join("video.mp4");

    if !video_path.exists() {
        let horizon = "86-16*abs(sin(X*0.028+0.4))-8*abs(cos(X*0.065))";
        let road_center = "160+14*sin(T*0.45)*pow(max(0,(180-Y)/94),1.8)";
        let road_half_w = "(Y-84)*1.42";
        let depth = "620/max(2,Y-84)+T*18";
        let dash_mask =
            format!("lt(abs(X-({road_center})),max(1.4,(Y-84)*0.045))*gt(mod({depth},6),3)");
        let edge_mask = format!("gt(abs(X-({road_center})),{road_half_w}*0.91)");
        let in_road = format!("lt(abs(X-({road_center})),{road_half_w})");
        let stripe = format!("mod(floor({depth}),2)");

        let r_expr = format!(
            "if(lt(Y,{horizon}),52+Y*1.15,if(lt(Y,86),168+(86-Y)*2.2,if({in_road},if({dash_mask},232,if({edge_mask},238,54+{stripe}*7)),44+{stripe}*14)))"
        );
        let g_expr = format!(
            "if(lt(Y,{horizon}),118+Y*0.95,if(lt(Y,86),176+(86-Y)*1.9,if({in_road},if({dash_mask},185,if({edge_mask},238,58+{stripe}*7)),94+{stripe}*22)))"
        );
        let b_expr = format!(
            "if(lt(Y,{horizon}),192+Y*0.55,if(lt(Y,86),194+(86-Y)*1.5,if({in_road},if({dash_mask},35,if({edge_mask},238,64+{stripe}*7)),48+{stripe}*12)))"
        );

        let filter = format!(
            "nullsrc=s=320x180:r=30:d=30,format=rgb24,geq=r='{r_expr}':g='{g_expr}':b='{b_expr}',scale=1280:720:flags=bilinear"
        );

        let output = Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                &filter,
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-preset",
                "ultrafast",
                "-crf",
                "24",
                "-movflags",
                "+faststart",
            ])
            .arg(&video_path)
            .output()
            .context("Échec du lancement de ffmpeg")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("ffmpeg a échoué lors de la génération de la vidéo de démonstration : {stderr}");
        }
    }

    let duration_sec = probe_video_duration_sec(&video_path).unwrap_or(DEMO_VIDEO_DURATION_SEC);
    manifest.visual_mode = VisualMode::Video;
    manifest.video_file = Some("video.mp4".to_string());
    assign_slope_weighted_video_times(&mut manifest.points, duration_sec);
    library.save_manifest(&manifest)?;

    Ok(Some(video_path))
}

pub fn probe_video_duration_sec(video_path: &Path) -> Result<f64> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(video_path)
        .output()
        .context("Impossible d'exécuter ffprobe")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe a échoué : {stderr}");
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let duration = stdout.trim().parse::<f64>().with_context(|| {
        format!(
            "Durée vidéo invalide renvoyée par ffprobe : '{}'",
            stdout.trim()
        )
    })?;

    if !duration.is_finite() || duration <= 0.0 {
        bail!("Durée vidéo non positive : {duration}");
    }

    Ok(duration)
}

pub fn probe_video_codec(video_path: &Path) -> Result<String> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(video_path)
        .output()
        .context("Impossible d'exécuter ffprobe")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe a échoué lors de la détection du codec : {stderr}");
    }

    Ok(String::from_utf8_lossy(&output.stdout)
        .trim()
        .to_ascii_lowercase())
}

pub fn transcode_to_h264(input: &Path, output: &Path) -> Result<()> {
    let out = Command::new("ffmpeg")
        .args(["-y", "-i"])
        .arg(input)
        .args([
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "fast",
            "-crf",
            "21",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
        ])
        .arg(output)
        .output()
        .context("Impossible d'exécuter ffmpeg pour le transcodage H.264")?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("Échec du transcodage H.264 : {stderr}");
    }
    Ok(())
}

pub fn extract_thumbnail_jpg(video_path: &Path, thumb_path: &Path, at_sec: f64) -> Result<()> {
    let ts = format!("{:.2}", at_sec.max(0.0));
    let out = Command::new("ffmpeg")
        .args(["-y", "-ss", &ts, "-i"])
        .arg(video_path)
        .args(["-frames:v", "1", "-q:v", "3"])
        .arg(thumb_path)
        .output()
        .context("Impossible d'exécuter ffmpeg pour extraire la miniature")?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("Échec de l'extraction de la miniature : {stderr}");
    }
    Ok(())
}

pub fn download_youtube_h264(url: &str, output_path: &Path) -> Result<()> {
    let format_selector = "bestvideo[vcodec^=avc1][height<=1080]+bestaudio[ext=m4a]/best[vcodec^=avc1][height<=1080]/best[ext=mp4]/best";
    let out = Command::new("yt-dlp")
        .args([
            "-f",
            format_selector,
            "--merge-output-format",
            "mp4",
            "--no-playlist",
            "-o",
        ])
        .arg(output_path)
        .arg(url)
        .output()
        .context("Impossible d'exécuter yt-dlp (vérifiez qu'il est installé dans le PATH)")?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("yt-dlp a échoué : {stderr}");
    }
    Ok(())
}
