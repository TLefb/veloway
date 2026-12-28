use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};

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
