use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use futures::StreamExt;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::route::{slugify, RouteLibrary, RouteManifest};
use crate::types::{DownloadProgress, DownloadStatus, VisualMode};
use crate::zip_stream::load_zip_stream_config;
use crate::{Result, VelowayError};

const VIDEO_60FPS_FILENAME: &str = "video_60fps.mp4";
const VIDEO_LOCAL_FILENAME: &str = "video.mp4";
const VIDEO_RAW_FILENAME: &str = "video_raw.mp4";
const VIDEO_RAW_TMP_FILENAME: &str = "video_raw.mp4.tmp";
const VIDEO_60FPS_TMP_FILENAME: &str = "video_60fps.tmp.mp4";

const ENV_YTDLP_BIN: &str = "VELOWAY_YTDLP_BIN";
const ENV_FFMPEG_BIN: &str = "VELOWAY_FFMPEG_BIN";
const ENV_FFPROBE_BIN: &str = "VELOWAY_FFPROBE_BIN";

const YTDLP_FORMAT_SELECTOR: &str = "bestvideo[height<=1080][vcodec^=avc1][fps>=48][ext=mp4]/bestvideo[height<=1080][vcodec^=avc1][ext=mp4]/bestvideo[height<=1080][ext=mp4]/best[height<=1080][ext=mp4]/bestvideo[height<=1080]";
const VIDEO_TRANSCODE_VF: &str = "scale=-2:'trunc(min(ih,1080)/2)*2':flags=bilinear";
const VIDEO_OPTIMIZE_MSG: &str = "Conversion vidéo locale H.264…";
const VIDEO_FAST_REMUX_MSG: &str = "Finalisation MP4 local…";
const DOWNLOAD_CANCELLED_MSG: &str = "Téléchargement annulé.";

const ENCODER_PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const TRANSCODE_STALL_TIMEOUT: Duration = Duration::from_secs(60);

const BACKOFF_SCHEDULE_SECS: [u64; 3] = [60, 300, 1800];
const CANCEL_BACKOFF_SECS: u64 = 120;
const DEFAULT_RESUME_GRACE: Duration = Duration::from_secs(2);
const DELETE_LOCK_TIMEOUT: Duration = Duration::from_secs(5);

static YTDLP_FORCE_UPDATED: AtomicBool = AtomicBool::new(false);

const MIN_TOOL_BINARY_BYTES: u64 = 100 * 1024;

#[cfg(target_os = "windows")]
const YTDLP_DOWNLOAD_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
#[cfg(target_os = "windows")]
const YTDLP_BINARY_NAME: &str = "yt-dlp.exe";

#[cfg(target_os = "macos")]
const YTDLP_DOWNLOAD_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos";
#[cfg(target_os = "macos")]
const YTDLP_BINARY_NAME: &str = "yt-dlp";

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
const YTDLP_DOWNLOAD_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux";
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
const YTDLP_BINARY_NAME: &str = "yt-dlp";

#[cfg(windows)]
const WINDOWS_FFMPEG_ZIP_URL: &str =
    "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone)]
pub struct RouteCancelToken {
    flag: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
}

impl RouteCancelToken {
    fn new() -> Self {
        Self {
            flag: Arc::new(AtomicBool::new(false)),
            notify: Arc::new(tokio::sync::Notify::new()),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.is_cancelled() {
            return;
        }
        notified.await;
    }
}

fn cancel_registry() -> &'static StdMutex<HashMap<String, Arc<RouteCancelToken>>> {
    static REGISTRY: OnceLock<StdMutex<HashMap<String, Arc<RouteCancelToken>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| StdMutex::new(HashMap::new()))
}

pub struct RouteCancelGuard {
    keys: Vec<String>,
    token: Arc<RouteCancelToken>,
}

impl RouteCancelGuard {
    pub(crate) fn begin(route_id: &str) -> Self {
        let token = Arc::new(RouteCancelToken::new());
        let slug = slugify(route_id);
        let mut keys = vec![route_id.to_string()];
        if slug != route_id {
            keys.push(slug);
        }
        {
            let mut guard = cancel_registry().lock().unwrap_or_else(|e| e.into_inner());
            for key in &keys {
                guard.insert(key.clone(), Arc::clone(&token));
            }
        }
        Self { keys, token }
    }

    pub fn token(&self) -> RouteCancelToken {
        (*self.token).clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    pub async fn cancelled(&self) {
        self.token.cancelled().await;
    }
}

impl Drop for RouteCancelGuard {
    fn drop(&mut self) {
        let mut guard = cancel_registry().lock().unwrap_or_else(|e| e.into_inner());
        for key in &self.keys {
            if guard
                .get(key)
                .is_some_and(|existing| Arc::ptr_eq(existing, &self.token))
            {
                guard.remove(key);
            }
        }
    }
}

pub fn begin_route_operation(route_id: &str) -> RouteCancelGuard {
    RouteCancelGuard::begin(route_id)
}

pub fn route_cancel_error() -> VelowayError {
    VelowayError::InvalidRoute(DOWNLOAD_CANCELLED_MSG.to_string())
}

fn route_operation_locks() -> &'static StdMutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>> {
    static LOCKS: OnceLock<StdMutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>> =
        OnceLock::new();
    LOCKS.get_or_init(|| StdMutex::new(HashMap::new()))
}

pub(crate) fn route_operation_lock(route_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let key = slugify(route_id);
    let mut guard = route_operation_locks()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = guard.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    guard.insert(key, Arc::downgrade(&lock));
    lock
}

fn active_child_pids() -> &'static StdMutex<HashMap<u32, Option<String>>> {
    static ACTIVE_PIDS: OnceLock<StdMutex<HashMap<u32, Option<String>>>> = OnceLock::new();
    ACTIVE_PIDS.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn tool_provision_lock() -> &'static tokio::sync::Mutex<()> {
    static TOOL_PROVISION_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    TOOL_PROVISION_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn terminate_pid(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = StdCommand::new("taskkill");
        configure_std_command(&mut cmd);
        let _ = cmd
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        let pgid_arg = format!("-{pid}");
        let pg_ok = StdCommand::new("kill")
            .args(["-TERM", "--", &pgid_arg])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !pg_ok {
            let _ = StdCommand::new("kill")
                .args(["-TERM", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

async fn kill_child_process_tree(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        let _ = tokio::task::spawn_blocking(move || terminate_pid(pid)).await;
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
}

struct ActiveChildPidGuard(Option<u32>);

impl ActiveChildPidGuard {
    fn register(
        route_id: Option<&str>,
        pid: Option<u32>,
        cancel: Option<&RouteCancelToken>,
    ) -> Self {
        if let Some(id) = pid {
            active_child_pids()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id, route_id.map(ToString::to_string));
            if cancel.is_some_and(RouteCancelToken::is_cancelled) {
                active_child_pids()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                terminate_pid(id);
            }
        }
        Self(pid)
    }
}

impl Drop for ActiveChildPidGuard {
    fn drop(&mut self) {
        if let Some(id) = self.0 {
            active_child_pids()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
        }
    }
}

fn take_matching_active_pids(route_id: &str, slug: &str) -> Vec<u32> {
    let mut guard = active_child_pids()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let matching: Vec<u32> = guard
        .iter()
        .filter_map(|(&pid, owner)| {
            owner
                .as_deref()
                .filter(|o| *o == route_id || *o == slug)
                .map(|_| pid)
        })
        .collect();
    for pid in &matching {
        guard.remove(pid);
    }
    matching
}

pub fn cancel_route_video_download(route_id: &str) {
    let slug = slugify(route_id);
    for pid in take_matching_active_pids(route_id, &slug) {
        terminate_pid(pid);
    }
    {
        let guard = cancel_registry().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(token) = guard.get(route_id) {
            token.cancel();
        }
        if slug != route_id {
            if let Some(token) = guard.get(&slug) {
                token.cancel();
            }
        }
    }
    for pid in take_matching_active_pids(route_id, &slug) {
        terminate_pid(pid);
    }
}

pub fn cancel_route_video_download_with_token(route_id: &str, token: &RouteCancelToken) {
    let slug = slugify(route_id);
    for pid in take_matching_active_pids(route_id, &slug) {
        terminate_pid(pid);
    }
    token.cancel();
    for pid in take_matching_active_pids(route_id, &slug) {
        terminate_pid(pid);
    }
}

async fn cancel_route_video_download_with_token_async(
    route_id: String,
    token: Arc<RouteCancelToken>,
) {
    let _ = tokio::task::spawn_blocking(move || {
        cancel_route_video_download_with_token(&route_id, &token);
    })
    .await;
}

pub fn terminate_active_video_processes() {
    let initial_pids: Vec<u32> = {
        let mut guard = active_child_pids()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.drain().map(|(pid, _)| pid).collect()
    };
    for pid in initial_pids {
        terminate_pid(pid);
    }
    {
        let guard = cancel_registry().lock().unwrap_or_else(|e| e.into_inner());
        for token in guard.values() {
            token.cancel();
        }
    }
    let trailing_pids: Vec<u32> = {
        let mut guard = active_child_pids()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.drain().map(|(pid, _)| pid).collect()
    };
    for pid in trailing_pids {
        terminate_pid(pid);
    }
}

pub fn cleanup_stale_temp_files(routes_dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(routes_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if let Ok(files) = std::fs::read_dir(&path) {
                for file_entry in files.flatten() {
                    let file_path = file_entry.path();
                    if !file_path.is_file() {
                        continue;
                    }
                    let Some(name) = file_path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if name.starts_with(VIDEO_RAW_TMP_FILENAME)
                        || name == VIDEO_RAW_FILENAME
                        || name == VIDEO_60FPS_TMP_FILENAME
                        || name == "archive.zip.tmp"
                    {
                        let _ = std::fs::remove_file(&file_path);
                    }
                }
            }
        }
    }

    let tools_dir = tools_dir_for_routes(routes_dir);
    if let Ok(entries) = std::fs::read_dir(&tools_dir) {
        for entry in entries.flatten() {
            let file_path = entry.path();
            if !file_path.is_file() {
                continue;
            }
            let Some(name) = file_path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.ends_with(".tmp") {
                let _ = std::fs::remove_file(&file_path);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VideoStreamProbe {
    pub codec_name: String,
    pub width: Option<u32>,
    pub height: u32,
    pub fps: f64,
    pub pix_fmt: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoEncoderKind {
    Qsv,
    Nvenc,
    Amf,
    MediaFoundation,
    VideoToolbox,
    Libx264,
}

impl VideoEncoderKind {
    fn ffmpeg_args(self) -> &'static [&'static str] {
        match self {
            Self::Qsv => &[
                "-c:v",
                "h264_qsv",
                "-preset",
                "veryfast",
                "-global_quality",
                "23",
                "-g",
                "120",
                "-pix_fmt",
                "nv12",
            ],
            Self::Nvenc => &[
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p3",
                "-rc",
                "vbr",
                "-cq",
                "23",
                "-b:v",
                "0",
                "-g",
                "120",
                "-pix_fmt",
                "yuv420p",
            ],
            Self::Amf => &[
                "-c:v", "h264_amf", "-quality", "speed", "-rc", "cqp", "-qp_i", "23", "-qp_p",
                "23", "-g", "120", "-pix_fmt", "nv12",
            ],
            Self::MediaFoundation => &[
                "-c:v",
                "h264_mf",
                "-hw_encoding",
                "1",
                "-rate_control",
                "quality",
                "-quality",
                "75",
                "-g",
                "120",
                "-pix_fmt",
                "nv12",
            ],
            Self::VideoToolbox => &[
                "-c:v",
                "h264_videotoolbox",
                "-q:v",
                "65",
                "-g",
                "120",
                "-pix_fmt",
                "yuv420p",
            ],
            Self::Libx264 => &[
                "-c:v",
                "libx264",
                "-preset",
                "superfast",
                "-crf",
                "22",
                "-g",
                "120",
                "-pix_fmt",
                "yuv420p",
            ],
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Qsv => "h264_qsv",
            Self::Nvenc => "h264_nvenc",
            Self::Amf => "h264_amf",
            Self::MediaFoundation => "h264_mf",
            Self::VideoToolbox => "h264_videotoolbox",
            Self::Libx264 => "libx264",
        }
    }
}

fn encoder_probe_cache() -> &'static StdMutex<HashMap<PathBuf, VideoEncoderKind>> {
    static CACHE: OnceLock<StdMutex<HashMap<PathBuf, VideoEncoderKind>>> = OnceLock::new();
    CACHE.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn platform_h264_encoder_candidates() -> &'static [VideoEncoderKind] {
    #[cfg(target_os = "windows")]
    {
        &[
            VideoEncoderKind::Qsv,
            VideoEncoderKind::Nvenc,
            VideoEncoderKind::Amf,
            VideoEncoderKind::MediaFoundation,
            VideoEncoderKind::Libx264,
        ]
    }
    #[cfg(target_os = "macos")]
    {
        &[VideoEncoderKind::VideoToolbox, VideoEncoderKind::Libx264]
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        &[VideoEncoderKind::Libx264]
    }
}

#[derive(Debug, Default, Clone)]
struct ToolOverrides {
    ytdlp: Option<PathBuf>,
    ffmpeg: Option<PathBuf>,
    ffprobe: Option<PathBuf>,
}

struct VideoToolPaths {
    ffmpeg: PathBuf,
    ffprobe: Option<PathBuf>,
}

struct OptimizeSpec<'a> {
    route_id: &'a str,
    estimated_duration_sec: f64,
    progress_start_pct: f64,
    progress_end_pct: f64,
}

struct BinaryDownloadSpec<'a> {
    url: &'a str,
    dest_path: &'a Path,
    min_bytes: u64,
    route_id: &'a str,
    label: &'a str,
    progress_start_pct: f64,
    progress_end_pct: f64,
}

fn configure_std_command(cmd: &mut StdCommand) -> &mut StdCommand {
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn configure_tokio_command(cmd: &mut Command) -> &mut Command {
    cmd.stdin(Stdio::null());
    cmd.kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    cmd
}

fn command_succeeds(bin: &Path, version_arg: &str) -> bool {
    let mut cmd = StdCommand::new(bin);
    configure_std_command(&mut cmd);
    cmd.arg(version_arg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn tools_dir_for_routes(routes_dir: &Path) -> PathBuf {
    routes_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("tools"))
        .unwrap_or_else(|| routes_dir.join("_tools"))
}

fn resolve_tool_bin_with_env<F>(
    env_var: &str,
    candidate_names: &[&str],
    tools_dir: Option<&Path>,
    path_cmd: &str,
    version_arg: &str,
    get_env: F,
) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(raw) = get_env(env_var) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.is_file() || command_succeeds(&path, version_arg) {
                return Some(path);
            }
        }
    }
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            for candidate in candidate_names {
                let path = exe_dir.join(candidate);
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    if let Some(dir) = tools_dir {
        for candidate in candidate_names {
            let path = dir.join(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let fallback = PathBuf::from(path_cmd);
    if command_succeeds(&fallback, version_arg) {
        Some(fallback)
    } else {
        None
    }
}

fn resolve_ytdlp_bin(tools_dir: Option<&Path>) -> Option<PathBuf> {
    resolve_tool_bin_with_env(
        ENV_YTDLP_BIN,
        &["yt-dlp.exe", "yt-dlp"],
        tools_dir,
        "yt-dlp",
        "--version",
        |k| std::env::var(k).ok(),
    )
}

fn resolve_ffmpeg_bin(tools_dir: Option<&Path>) -> Option<PathBuf> {
    resolve_tool_bin_with_env(
        ENV_FFMPEG_BIN,
        &["ffmpeg.exe", "ffmpeg"],
        tools_dir,
        "ffmpeg",
        "-version",
        |k| std::env::var(k).ok(),
    )
}

fn resolve_ffprobe_bin(tools_dir: Option<&Path>) -> Option<PathBuf> {
    resolve_tool_bin_with_env(
        ENV_FFPROBE_BIN,
        &["ffprobe.exe", "ffprobe"],
        tools_dir,
        "ffprobe",
        "-version",
        |k| std::env::var(k).ok(),
    )
}

pub fn is_ffmpeg_available() -> bool {
    resolve_ffmpeg_bin(None).is_some()
}

pub fn is_ffmpeg_available_in(tools_dir: &Path) -> bool {
    resolve_ffmpeg_bin(Some(tools_dir)).is_some()
}

pub fn resolve_ffprobe_bin_for_routes(routes_dir: &Path) -> PathBuf {
    let tools_dir = tools_dir_for_routes(routes_dir);
    resolve_ffprobe_bin(Some(&tools_dir)).unwrap_or_else(|| PathBuf::from("ffprobe"))
}

async fn probe_video_duration_secs_inner(
    routes_dir: &Path,
    video_path: &Path,
    route_id: Option<&str>,
    cancel: Option<&RouteCancelToken>,
) -> Option<f64> {
    if cancel.is_some_and(RouteCancelToken::is_cancelled) {
        return None;
    }
    let ffprobe_bin = resolve_ffprobe_bin_for_routes(routes_dir);
    let mut cmd = Command::new(&ffprobe_bin);
    configure_tokio_command(&mut cmd);
    let mut child = cmd
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(video_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let _pid_guard = ActiveChildPidGuard::register(route_id, child.id(), cancel);
    let stdout_task = child.stdout.take().map(|mut stdout| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let status = if let Some(token) = cancel {
        tokio::select! {
            biased;
            _ = token.cancelled() => {
                kill_child_process_tree(&mut child).await;
                return None;
            }
            res = child.wait() => res.ok()?,
        }
    } else {
        child.wait().await.ok()?
    };
    if !status.success() || cancel.is_some_and(RouteCancelToken::is_cancelled) {
        return None;
    }
    let text = match stdout_task {
        Some(handle) => handle.await.unwrap_or_default(),
        None => String::new(),
    };
    let duration = text.trim().parse::<f64>().ok()?;
    if duration.is_finite() && duration > 1.0 {
        Some(duration)
    } else {
        None
    }
}

pub async fn probe_video_duration_secs(routes_dir: &Path, video_path: &Path) -> Option<f64> {
    probe_video_duration_secs_inner(routes_dir, video_path, None, None).await
}

pub(crate) async fn probe_video_duration_secs_with_cancel(
    routes_dir: &Path,
    video_path: &Path,
    route_id: &str,
    cancel: &RouteCancelToken,
) -> Option<f64> {
    probe_video_duration_secs_inner(routes_dir, video_path, Some(route_id), Some(cancel)).await
}

pub fn parse_youtube_video_id(video_url: &str) -> Option<String> {
    let rest = video_url.trim().strip_prefix("youtube://")?;
    let id = rest.split('?').next()?.trim();
    let len = id.len();
    if (6..=32).contains(&len)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Some(id.to_string())
    } else {
        None
    }
}

fn parse_ytdlp_progress_pct(line: &str) -> Option<f64> {
    let trimmed = line.trim();
    let after_tag = trimmed.strip_prefix("[download]")?.trim_start();
    let pct_token = after_tag.split_whitespace().next()?;
    let number_str = pct_token.strip_suffix('%')?;
    let pct = number_str.parse::<f64>().ok()?;
    if pct.is_finite() && (0.0..=100.0).contains(&pct) {
        Some(pct)
    } else {
        None
    }
}

fn parse_frame_rate(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let fps = if let Some((num_s, den_s)) = trimmed.split_once('/') {
        let num: f64 = num_s.trim().parse().ok()?;
        let den: f64 = den_s.trim().parse().ok()?;
        if den <= 0.0 || !num.is_finite() || !den.is_finite() {
            return None;
        }
        num / den
    } else {
        trimmed.parse::<f64>().ok()?
    };
    if fps.is_finite() && fps > 0.0 && fps <= 240.0 {
        Some(fps)
    } else {
        None
    }
}

pub fn parse_ffprobe_output(output: &str) -> Option<VideoStreamProbe> {
    let mut codec_name: Option<String> = None;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut r_frame_rate: Option<f64> = None;
    let mut avg_frame_rate: Option<f64> = None;
    let mut pix_fmt: Option<String> = None;

    for line in output.lines() {
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "codec_name" if !val.is_empty() => {
                codec_name = Some(val.to_ascii_lowercase());
            }
            "width" => {
                if let Ok(w) = val.parse::<u32>() {
                    width = Some(w);
                }
            }
            "height" => {
                if let Ok(h) = val.parse::<u32>() {
                    if h > 0 {
                        height = Some(h);
                    }
                }
            }
            "r_frame_rate" => {
                if let Some(fps) = parse_frame_rate(val) {
                    r_frame_rate = Some(fps);
                }
            }
            "avg_frame_rate" => {
                if let Some(fps) = parse_frame_rate(val) {
                    avg_frame_rate = Some(fps);
                }
            }
            "pix_fmt"
                if !val.is_empty()
                    && !val.eq_ignore_ascii_case("unknown")
                    && !val.eq_ignore_ascii_case("n/a") =>
            {
                pix_fmt = Some(val.to_ascii_lowercase());
            }
            _ => {}
        }
    }

    Some(VideoStreamProbe {
        codec_name: codec_name?,
        width,
        height: height?,
        fps: avg_frame_rate.or(r_frame_rate)?,
        pix_fmt,
    })
}

pub fn needs_video_transcode(probe: Option<&VideoStreamProbe>) -> bool {
    match probe {
        Some(info) => {
            let width_ok = info.width.is_none_or(|w| w > 0 && w <= 1920);
            let pix_fmt_ok = info.pix_fmt.as_deref().is_none_or(|fmt| {
                fmt.eq_ignore_ascii_case("yuv420p") || fmt.eq_ignore_ascii_case("yuvj420p")
            });
            !(info.codec_name.eq_ignore_ascii_case("h264")
                && width_ok
                && info.height > 0
                && info.height <= 1080
                && info.fps.is_finite()
                && info.fps > 0.0
                && info.fps <= 65.0
                && pix_fmt_ok)
        }
        None => true,
    }
}

fn build_download_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("Veloway/0.1 (indoor cycling simulator)")
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

async fn download_binary_to_file<F>(
    spec: &BinaryDownloadSpec<'_>,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }

    let start_pct = spec.progress_start_pct.clamp(0.0, 99.0);
    let span_pct = (spec.progress_end_pct.clamp(start_pct, 99.5) - start_pct).max(0.0);

    on_progress(DownloadProgress {
        catalog_id: spec.route_id.to_string(),
        status: DownloadStatus::Downloading,
        progress_pct: start_pct,
        message: spec.label.to_string(),
    });

    let client = build_download_client();
    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(route_cancel_error()),
        res = client.get(spec.url).send() => res?,
    };
    let status = resp.status();
    if !status.is_success() {
        return Err(VelowayError::InvalidRoute(format!(
            "Échec du téléchargement de l'outil (HTTP {status})"
        )));
    }

    let total_bytes = resp.content_length().filter(|&n| n > 0);
    let mut file = File::create(spec.dest_path).await?;
    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_reported_pct = start_pct;

    loop {
        if cancel.is_cancelled() {
            drop(file);
            let _ = tokio::fs::remove_file(spec.dest_path).await;
            return Err(route_cancel_error());
        }
        let next_chunk = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                drop(file);
                let _ = tokio::fs::remove_file(spec.dest_path).await;
                return Err(route_cancel_error());
            }
            item = stream.next() => item,
        };
        let Some(chunk_res) = next_chunk else {
            break;
        };
        let chunk = chunk_res?;
        file.write_all(&chunk).await?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);

        if let Some(total) = total_bytes {
            let ratio = ((downloaded as f64) / (total as f64)).clamp(0.0, 1.0);
            let pct = start_pct + ratio * span_pct;
            if pct - last_reported_pct >= 1.0 || downloaded >= total {
                last_reported_pct = pct;
                on_progress(DownloadProgress {
                    catalog_id: spec.route_id.to_string(),
                    status: DownloadStatus::Downloading,
                    progress_pct: pct,
                    message: spec.label.to_string(),
                });
            }
        }
    }

    if cancel.is_cancelled() {
        drop(file);
        let _ = tokio::fs::remove_file(spec.dest_path).await;
        return Err(route_cancel_error());
    }

    file.flush().await?;
    drop(file);

    if downloaded <= spec.min_bytes {
        return Err(VelowayError::InvalidRoute(format!(
            "Fichier outil téléchargé incomplet ({downloaded} octets)"
        )));
    }

    Ok(())
}

async fn download_ytdlp_bin_locked<F>(
    tools_dir: &Path,
    route_id: &str,
    label: &str,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<PathBuf>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }

    tokio::fs::create_dir_all(tools_dir).await?;
    let final_path = tools_dir.join(YTDLP_BINARY_NAME);
    let tmp_path = tools_dir.join(format!("{YTDLP_BINARY_NAME}.tmp"));

    let dl_res = download_binary_to_file(
        &BinaryDownloadSpec {
            url: YTDLP_DOWNLOAD_URL,
            dest_path: &tmp_path,
            min_bytes: MIN_TOOL_BINARY_BYTES,
            route_id,
            label,
            progress_start_pct: 1.0,
            progress_end_pct: 6.0,
        },
        cancel,
        on_progress,
    )
    .await;

    if let Err(err) = dl_res {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o755);
        if let Err(err) = tokio::fs::set_permissions(&tmp_path, perms).await {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(err.into());
        }
    }

    #[cfg(windows)]
    {
        let _ = tokio::fs::remove_file(&final_path).await;
    }

    if let Err(err) = tokio::fs::rename(&tmp_path, &final_path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err.into());
    }

    Ok(final_path)
}

async fn ensure_ytdlp_bin<F>(
    tools_dir: &Path,
    route_id: &str,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<PathBuf>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }
    let _guard = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(route_cancel_error()),
        guard = tool_provision_lock().lock() => guard,
    };
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }
    if let Some(existing) = resolve_ytdlp_bin(Some(tools_dir)) {
        return Ok(existing);
    }

    download_ytdlp_bin_locked(
        tools_dir,
        route_id,
        "Installation automatique de yt-dlp…",
        cancel,
        on_progress,
    )
    .await
}

async fn force_redownload_ytdlp_bin<F>(
    tools_dir: &Path,
    route_id: &str,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<PathBuf>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }
    let _guard = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(route_cancel_error()),
        guard = tool_provision_lock().lock() => guard,
    };
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }
    download_ytdlp_bin_locked(
        tools_dir,
        route_id,
        "Mise à jour automatique de yt-dlp…",
        cancel,
        on_progress,
    )
    .await
}

fn is_managed_ytdlp_bin(ytdlp_bin: &Path, tools_dir: &Path) -> bool {
    if std::env::var(ENV_YTDLP_BIN)
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        return false;
    }
    ytdlp_bin.parent().is_some_and(|p| p == tools_dir)
}

#[cfg(any(windows, test))]
fn extract_ffmpeg_executables_from_zip(
    zip_path: &Path,
    tools_dir: &Path,
) -> Result<(PathBuf, Option<PathBuf>)> {
    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    std::fs::create_dir_all(tools_dir)?;

    let mut ffmpeg_out: Option<PathBuf> = None;
    let mut ffprobe_out: Option<PathBuf> = None;

    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx)?;
        if entry.is_dir() {
            continue;
        }
        let target_name = entry
            .name()
            .split(['/', '\\'])
            .next_back()
            .unwrap_or_default();
        let dest_filename = if target_name.eq_ignore_ascii_case("ffmpeg.exe") {
            Some("ffmpeg.exe")
        } else if target_name.eq_ignore_ascii_case("ffprobe.exe") {
            Some("ffprobe.exe")
        } else {
            None
        };
        let Some(filename) = dest_filename else {
            continue;
        };

        let tmp_dest = tools_dir.join(format!("{filename}.tmp"));
        let final_dest = tools_dir.join(filename);
        let copy_res = (|| -> std::io::Result<u64> {
            let mut out = std::fs::File::create(&tmp_dest)?;
            std::io::copy(&mut entry, &mut out)
        })();

        let written = match copy_res {
            Ok(n) => n,
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_dest);
                return Err(err.into());
            }
        };

        if written == 0 {
            let _ = std::fs::remove_file(&tmp_dest);
            return Err(VelowayError::InvalidRoute(format!(
                "{filename} extrait vide depuis l'archive"
            )));
        }

        let _ = std::fs::remove_file(&final_dest);
        if let Err(err) = std::fs::rename(&tmp_dest, &final_dest) {
            let _ = std::fs::remove_file(&tmp_dest);
            return Err(err.into());
        }

        if filename == "ffmpeg.exe" {
            ffmpeg_out = Some(final_dest);
        } else {
            ffprobe_out = Some(final_dest);
        }

        if ffmpeg_out.is_some() && ffprobe_out.is_some() {
            break;
        }
    }

    let Some(ffmpeg_path) = ffmpeg_out else {
        return Err(VelowayError::InvalidRoute(
            "ffmpeg.exe introuvable dans l'archive téléchargée".to_string(),
        ));
    };

    Ok((ffmpeg_path, ffprobe_out))
}

#[cfg(windows)]
async fn ensure_windows_ffmpeg_in_tools_dir<F>(
    tools_dir: &Path,
    route_id: &str,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<(PathBuf, Option<PathBuf>)>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }
    tokio::fs::create_dir_all(tools_dir).await?;
    let zip_tmp = tools_dir.join("ffmpeg.zip.tmp");

    let dl_res = download_binary_to_file(
        &BinaryDownloadSpec {
            url: WINDOWS_FFMPEG_ZIP_URL,
            dest_path: &zip_tmp,
            min_bytes: MIN_TOOL_BINARY_BYTES,
            route_id,
            label: "Installation automatique de ffmpeg…",
            progress_start_pct: 1.0,
            progress_end_pct: 8.0,
        },
        cancel,
        on_progress,
    )
    .await;

    if let Err(err) = dl_res {
        let _ = tokio::fs::remove_file(&zip_tmp).await;
        return Err(err);
    }

    if cancel.is_cancelled() {
        let _ = tokio::fs::remove_file(&zip_tmp).await;
        return Err(route_cancel_error());
    }

    on_progress(DownloadProgress {
        catalog_id: route_id.to_string(),
        status: DownloadStatus::Downloading,
        progress_pct: 8.0,
        message: "Extraction de ffmpeg…".to_string(),
    });

    let zip_path_owned = zip_tmp.clone();
    let tools_dir_owned = tools_dir.to_path_buf();
    let extract_handle = tokio::task::spawn_blocking(move || {
        extract_ffmpeg_executables_from_zip(&zip_path_owned, &tools_dir_owned)
    });
    let extract_res = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let _ = tokio::fs::remove_file(&zip_tmp).await;
            return Err(route_cancel_error());
        }
        res = extract_handle => res,
    };

    let _ = tokio::fs::remove_file(&zip_tmp).await;

    match extract_res {
        Ok(Ok(paths)) => Ok(paths),
        Ok(Err(err)) => Err(err),
        Err(join_err) => Err(VelowayError::InvalidRoute(format!(
            "Échec de l'extraction de ffmpeg : {join_err}"
        ))),
    }
}

pub(crate) async fn resolve_or_provision_ffmpeg<F>(
    tools_dir: &Path,
    route_id: &str,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> (Option<PathBuf>, Option<PathBuf>)
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return (None, None);
    }
    let _guard = tokio::select! {
        biased;
        _ = cancel.cancelled() => return (None, None),
        guard = tool_provision_lock().lock() => guard,
    };
    let ffmpeg = resolve_ffmpeg_bin(Some(tools_dir));
    let ffprobe = resolve_ffprobe_bin(Some(tools_dir));
    if ffmpeg.is_some() || cancel.is_cancelled() {
        return (ffmpeg, ffprobe);
    }

    #[cfg(windows)]
    {
        match ensure_windows_ffmpeg_in_tools_dir(tools_dir, route_id, cancel, on_progress).await {
            Ok((ff, fp)) => return (Some(ff), fp.or(ffprobe)),
            Err(err) => {
                tracing::warn!(
                    route_id,
                    error = %err,
                    "windows ffmpeg auto-provisioning failed, falling back to local raw MP4"
                );
            }
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (route_id, cancel, on_progress);
    }

    (None, ffprobe)
}

fn append_os_suffix(base: &Path, suffix: &str) -> PathBuf {
    let mut os = OsString::from(base.as_os_str());
    os.push(suffix);
    PathBuf::from(os)
}

fn is_non_empty_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn locate_ytdlp_output_file(dest_tmp_path: &Path) -> Option<PathBuf> {
    if is_non_empty_file(dest_tmp_path) {
        return Some(dest_tmp_path.to_path_buf());
    }
    for ext in [".mp4", ".mkv", ".webm", ".m4v", ".mov"] {
        let candidate = append_os_suffix(dest_tmp_path, ext);
        if is_non_empty_file(&candidate) {
            return Some(candidate);
        }
    }
    let parent = dest_tmp_path.parent()?;
    let base_name = dest_tmp_path.file_name()?.to_str()?;
    let prefix = format!("{base_name}.");
    let entries = std::fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with(&prefix) || name.ends_with(".part") || name.ends_with(".ytdl") {
            continue;
        }
        if is_non_empty_file(&path) {
            return Some(path);
        }
    }
    None
}

async fn cleanup_temp_variants(dest_tmp_path: &Path) {
    let _ = tokio::fs::remove_file(dest_tmp_path).await;
    let Some(parent) = dest_tmp_path.parent() else {
        return;
    };
    let Some(base_name) = dest_tmp_path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let prefix = format!("{base_name}.");
    let Ok(mut entries) = tokio::fs::read_dir(parent).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.starts_with(&prefix))
        {
            let _ = tokio::fs::remove_file(&path).await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_youtube_to_file<F>(
    ytdlp_bin: &Path,
    ffmpeg_bin: Option<&Path>,
    video_id: &str,
    dest_tmp_path: &Path,
    route_id: &str,
    max_progress_pct: f64,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<PathBuf>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }

    cleanup_temp_variants(dest_tmp_path).await;

    on_progress(DownloadProgress {
        catalog_id: route_id.to_string(),
        status: DownloadStatus::Downloading,
        progress_pct: 0.0,
        message: "Téléchargement de la vidéo locale 1080p…".to_string(),
    });

    let mut cmd = Command::new(ytdlp_bin);
    configure_tokio_command(&mut cmd);
    cmd.args([
        "--no-playlist",
        "--newline",
        "--progress",
        "--no-part",
        "--encoding",
        "utf-8",
        "-f",
        YTDLP_FORMAT_SELECTOR,
        "--merge-output-format",
        "mp4",
        "-o",
    ])
    .arg(dest_tmp_path);

    if let Some(ffmpeg) = ffmpeg_bin {
        if let Some(ffmpeg_dir) = ffmpeg.parent().filter(|p| !p.as_os_str().is_empty()) {
            cmd.arg("--ffmpeg-location").arg(ffmpeg_dir);
        }
    }

    cmd.arg(format!("https://www.youtube.com/watch?v={video_id}"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let _pid_guard = ActiveChildPidGuard::register(Some(route_id), child.id(), Some(cancel));

    let stderr_task = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        let mut last_reported_pct: f64 = -1.0;
        loop {
            if cancel.is_cancelled() {
                kill_child_process_tree(&mut child).await;
                cleanup_temp_variants(dest_tmp_path).await;
                return Err(route_cancel_error());
            }
            buf.clear();
            let read_res = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    kill_child_process_tree(&mut child).await;
                    cleanup_temp_variants(dest_tmp_path).await;
                    return Err(route_cancel_error());
                }
                res = reader.read_until(b'\n', &mut buf) => res,
            };
            match read_res {
                Ok(0) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf);
                    if let Some(raw_pct) = parse_ytdlp_progress_pct(&line) {
                        let pct = (raw_pct / 100.0).clamp(0.0, 1.0) * max_progress_pct;
                        if pct - last_reported_pct >= 1.0
                            || (raw_pct >= 100.0 && pct > last_reported_pct)
                        {
                            last_reported_pct = pct;
                            on_progress(DownloadProgress {
                                catalog_id: route_id.to_string(),
                                status: DownloadStatus::Downloading,
                                progress_pct: pct,
                                message: format!("Téléchargement local : {raw_pct:.0} %"),
                            });
                        }
                    }
                }
                Err(_) => break,
            }
        }
    }

    let status = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            kill_child_process_tree(&mut child).await;
            cleanup_temp_variants(dest_tmp_path).await;
            return Err(route_cancel_error());
        }
        res = child.wait() => res?,
    };
    let stderr_text = match stderr_task {
        Some(handle) => handle.await.unwrap_or_default(),
        None => String::new(),
    };

    if cancel.is_cancelled() {
        cleanup_temp_variants(dest_tmp_path).await;
        return Err(route_cancel_error());
    }

    if !status.success() {
        cleanup_temp_variants(dest_tmp_path).await;
        return Err(VelowayError::InvalidRoute(format!(
            "Échec du téléchargement vidéo : {}",
            stderr_text.trim()
        )));
    }

    match locate_ytdlp_output_file(dest_tmp_path) {
        Some(path) => Ok(path),
        None => {
            cleanup_temp_variants(dest_tmp_path).await;
            Err(VelowayError::InvalidRoute(
                "yt-dlp n'a produit aucun fichier vidéo exploitable".to_string(),
            ))
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_stream_to_file<F>(
    url: &str,
    range: Option<(u64, u64)>,
    expected_total: Option<u64>,
    dest_path: &Path,
    route_id: &str,
    max_progress_pct: f64,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }

    let client = build_download_client();
    let mut req = client.get(url);
    if let Some((start, end)) = range {
        req = req.header(reqwest::header::RANGE, format!("bytes={start}-{end}"));
    }

    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(route_cancel_error()),
        res = req.send() => res?,
    };
    let status = resp.status();
    if range.is_some() {
        if status != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(VelowayError::InvalidRoute(format!(
                "Le serveur vidéo distant ne supporte pas HTTP Range (HTTP {status})"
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

    loop {
        if cancel.is_cancelled() {
            drop(file);
            let _ = tokio::fs::remove_file(dest_path).await;
            return Err(route_cancel_error());
        }
        let next_chunk = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                drop(file);
                let _ = tokio::fs::remove_file(dest_path).await;
                return Err(route_cancel_error());
            }
            item = stream.next() => item,
        };
        let Some(chunk_res) = next_chunk else {
            break;
        };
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

    if cancel.is_cancelled() {
        drop(file);
        let _ = tokio::fs::remove_file(dest_path).await;
        return Err(route_cancel_error());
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

async fn probe_video_stream(
    ffprobe_bin: &Path,
    src_path: &Path,
    route_id: &str,
    cancel: &RouteCancelToken,
) -> Option<VideoStreamProbe> {
    if cancel.is_cancelled() {
        return None;
    }
    let mut cmd = Command::new(ffprobe_bin);
    configure_tokio_command(&mut cmd);
    let mut child = cmd
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height,r_frame_rate,avg_frame_rate,pix_fmt",
            "-of",
            "default=noprint_wrappers=1:nokey=0",
        ])
        .arg(src_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let _pid_guard = ActiveChildPidGuard::register(Some(route_id), child.id(), Some(cancel));
    let stdout_task = child.stdout.take().map(|mut stdout| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let status = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            kill_child_process_tree(&mut child).await;
            return None;
        }
        res = child.wait() => res.ok()?,
    };
    if !status.success() || cancel.is_cancelled() {
        return None;
    }

    let stdout = match stdout_task {
        Some(handle) => handle.await.unwrap_or_default(),
        None => String::new(),
    };
    parse_ffprobe_output(&stdout)
}

async fn fast_remux_video_mp4<F>(
    ffmpeg_bin: &Path,
    src_path: &Path,
    tmp_out_path: &Path,
    spec: &OptimizeSpec<'_>,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }

    let start_pct = spec.progress_start_pct.clamp(0.0, 99.0);
    let end_pct = spec.progress_end_pct.clamp(start_pct, 99.5);

    on_progress(DownloadProgress {
        catalog_id: spec.route_id.to_string(),
        status: DownloadStatus::Extracting,
        progress_pct: start_pct,
        message: VIDEO_FAST_REMUX_MSG.to_string(),
    });

    let mut cmd = Command::new(ffmpeg_bin);
    configure_tokio_command(&mut cmd);
    let mut child = cmd
        .args(["-y", "-v", "error", "-i"])
        .arg(src_path)
        .args(["-c:v", "copy", "-an", "-movflags", "+faststart"])
        .arg(tmp_out_path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let _pid_guard = ActiveChildPidGuard::register(Some(spec.route_id), child.id(), Some(cancel));

    let stderr_task = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    let status = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            kill_child_process_tree(&mut child).await;
            return Err(route_cancel_error());
        }
        res = child.wait() => res?,
    };
    let stderr_text = match stderr_task {
        Some(handle) => handle.await.unwrap_or_default(),
        None => String::new(),
    };

    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }

    if !status.success() {
        return Err(VelowayError::InvalidRoute(format!(
            "Échec de la finalisation MP4 locale : {}",
            stderr_text.trim()
        )));
    }

    on_progress(DownloadProgress {
        catalog_id: spec.route_id.to_string(),
        status: DownloadStatus::Extracting,
        progress_pct: end_pct,
        message: VIDEO_FAST_REMUX_MSG.to_string(),
    });

    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeOutcome {
    Supported,
    Failed,
    TimedOut,
    Cancelled,
}

struct EncoderProbeResult {
    encoder: VideoEncoderKind,
    any_timed_out: bool,
}

async fn probe_h264_encoder_candidate_with_timeout(
    ffmpeg_bin: &Path,
    encoder: VideoEncoderKind,
    timeout: Duration,
    route_id: Option<&str>,
    cancel: Option<&RouteCancelToken>,
) -> ProbeOutcome {
    if encoder == VideoEncoderKind::Libx264 {
        return ProbeOutcome::Supported;
    }
    if cancel.is_some_and(RouteCancelToken::is_cancelled) {
        return ProbeOutcome::Cancelled;
    }
    let mut cmd = Command::new(ffmpeg_bin);
    configure_tokio_command(&mut cmd);
    let Ok(mut child) = cmd
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x144:r=30:d=0.1",
            "-frames:v",
            "2",
        ])
        .args(encoder.ffmpeg_args())
        .args(["-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    else {
        tracing::debug!(
            encoder = encoder.name(),
            "failed to spawn ffmpeg for H.264 encoder probe"
        );
        return ProbeOutcome::Failed;
    };
    let _pid_guard = ActiveChildPidGuard::register(route_id, child.id(), cancel);
    let stderr_task = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let wait_res = if let Some(token) = cancel {
        tokio::select! {
            biased;
            _ = token.cancelled() => {
                kill_child_process_tree(&mut child).await;
                return ProbeOutcome::Cancelled;
            }
            res = tokio::time::timeout(timeout, child.wait()) => res,
        }
    } else {
        tokio::time::timeout(timeout, child.wait()).await
    };
    match wait_res {
        Ok(Ok(status)) => {
            let stderr_text = match stderr_task {
                Some(handle) => handle.await.unwrap_or_default(),
                None => String::new(),
            };
            if cancel.is_some_and(RouteCancelToken::is_cancelled) {
                return ProbeOutcome::Cancelled;
            }
            if status.success() {
                ProbeOutcome::Supported
            } else {
                tracing::debug!(
                    encoder = encoder.name(),
                    stderr = stderr_text.trim(),
                    "hardware H.264 encoder probe failed"
                );
                ProbeOutcome::Failed
            }
        }
        Ok(Err(err)) => {
            tracing::debug!(
                encoder = encoder.name(),
                error = %err,
                "hardware H.264 encoder probe wait failed"
            );
            ProbeOutcome::Failed
        }
        Err(_) => {
            kill_child_process_tree(&mut child).await;
            let stderr_text = match stderr_task {
                Some(handle) => tokio::time::timeout(Duration::from_millis(200), handle)
                    .await
                    .ok()
                    .and_then(|res| res.ok())
                    .unwrap_or_default(),
                None => String::new(),
            };
            tracing::warn!(
                encoder = encoder.name(),
                reason = "timeout",
                timeout_secs = timeout.as_secs(),
                stderr = stderr_text.trim(),
                "hardware H.264 encoder probe timed out"
            );
            ProbeOutcome::TimedOut
        }
    }
}

async fn probe_h264_encoder_candidates_with_timeout(
    ffmpeg_bin: &Path,
    candidates: &[VideoEncoderKind],
    timeout: Duration,
    route_id: Option<&str>,
    cancel: Option<&RouteCancelToken>,
) -> EncoderProbeResult {
    let mut any_timed_out = false;
    for &candidate in candidates {
        if cancel.is_some_and(RouteCancelToken::is_cancelled) {
            return EncoderProbeResult {
                encoder: VideoEncoderKind::Libx264,
                any_timed_out,
            };
        }
        if candidate == VideoEncoderKind::Libx264 {
            return EncoderProbeResult {
                encoder: VideoEncoderKind::Libx264,
                any_timed_out,
            };
        }
        match probe_h264_encoder_candidate_with_timeout(
            ffmpeg_bin, candidate, timeout, route_id, cancel,
        )
        .await
        {
            ProbeOutcome::Supported => {
                tracing::info!(
                    encoder = candidate.name(),
                    "selected hardware H.264 encoder for local video conversion"
                );
                return EncoderProbeResult {
                    encoder: candidate,
                    any_timed_out,
                };
            }
            ProbeOutcome::Failed => {}
            ProbeOutcome::TimedOut => {
                any_timed_out = true;
            }
            ProbeOutcome::Cancelled => {
                return EncoderProbeResult {
                    encoder: VideoEncoderKind::Libx264,
                    any_timed_out,
                };
            }
        }
    }
    EncoderProbeResult {
        encoder: VideoEncoderKind::Libx264,
        any_timed_out,
    }
}

async fn probe_best_h264_encoder_with_config(
    ffmpeg_bin: &Path,
    candidates: &[VideoEncoderKind],
    timeout: Duration,
    route_id: &str,
    cancel: &RouteCancelToken,
) -> VideoEncoderKind {
    if let Some(cached) = encoder_probe_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(ffmpeg_bin)
        .copied()
    {
        return cached;
    }

    let result = probe_h264_encoder_candidates_with_timeout(
        ffmpeg_bin,
        candidates,
        timeout,
        Some(route_id),
        Some(cancel),
    )
    .await;

    if !cancel.is_cancelled() && !result.any_timed_out {
        encoder_probe_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(ffmpeg_bin.to_path_buf(), result.encoder);
    }

    result.encoder
}

async fn probe_best_h264_encoder(
    ffmpeg_bin: &Path,
    route_id: &str,
    cancel: &RouteCancelToken,
) -> VideoEncoderKind {
    probe_best_h264_encoder_with_config(
        ffmpeg_bin,
        platform_h264_encoder_candidates(),
        ENCODER_PROBE_TIMEOUT,
        route_id,
        cancel,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn transcode_video_h264_with_timeout<F>(
    ffmpeg_bin: &Path,
    src_path: &Path,
    tmp_out_path: &Path,
    encoder: VideoEncoderKind,
    stall_timeout: Duration,
    spec: &OptimizeSpec<'_>,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }

    let start_pct = spec.progress_start_pct.clamp(0.0, 99.0);
    let span_pct = (spec.progress_end_pct.clamp(start_pct, 99.5) - start_pct).max(0.0);

    on_progress(DownloadProgress {
        catalog_id: spec.route_id.to_string(),
        status: DownloadStatus::Extracting,
        progress_pct: start_pct,
        message: VIDEO_OPTIMIZE_MSG.to_string(),
    });

    let mut cmd = Command::new(ffmpeg_bin);
    configure_tokio_command(&mut cmd);
    let mut child = cmd
        .args(["-y", "-v", "error", "-progress", "pipe:1", "-i"])
        .arg(src_path)
        .args(["-vf", VIDEO_TRANSCODE_VF])
        .args(encoder.ffmpeg_args())
        .args(["-movflags", "+faststart", "-an"])
        .arg(tmp_out_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let _pid_guard = ActiveChildPidGuard::register(Some(spec.route_id), child.id(), Some(cancel));

    let stderr_task = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        let mut last_pct = start_pct;
        loop {
            if cancel.is_cancelled() {
                kill_child_process_tree(&mut child).await;
                return Err(route_cancel_error());
            }
            buf.clear();
            let read_res = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    kill_child_process_tree(&mut child).await;
                    return Err(route_cancel_error());
                }
                res = tokio::time::timeout(stall_timeout, reader.read_until(b'\n', &mut buf)) => res,
            };
            match read_res {
                Ok(Ok(0)) => break,
                Ok(Ok(_)) => {
                    let line = String::from_utf8_lossy(&buf);
                    if let Some(raw_us) = line.strip_prefix("out_time_us=") {
                        if let Ok(micros) = raw_us.trim().parse::<f64>() {
                            if micros.is_finite() && micros >= 0.0 {
                                let elapsed_sec = micros / 1_000_000.0;
                                let ratio = (elapsed_sec / spec.estimated_duration_sec.max(1.0))
                                    .clamp(0.0, 1.0);
                                let pct = start_pct + ratio * span_pct;
                                if pct - last_pct >= 0.1 {
                                    last_pct = pct;
                                    let transcode_pct = (ratio * 100.0).clamp(0.0, 100.0);
                                    on_progress(DownloadProgress {
                                        catalog_id: spec.route_id.to_string(),
                                        status: DownloadStatus::Extracting,
                                        progress_pct: pct,
                                        message: format!(
                                            "Conversion vidéo locale H.264 : {transcode_pct:.0} %"
                                        ),
                                    });
                                }
                            }
                        }
                    }
                }
                Ok(Err(_)) => break,
                Err(_) => {
                    kill_child_process_tree(&mut child).await;
                    return Err(VelowayError::InvalidRoute(
                        "Conversion vidéo bloquée (délai dépassé)".to_string(),
                    ));
                }
            }
        }
    }

    let status = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            kill_child_process_tree(&mut child).await;
            return Err(route_cancel_error());
        }
        res = child.wait() => res?,
    };
    let stderr_text = match stderr_task {
        Some(handle) => handle.await.unwrap_or_default(),
        None => String::new(),
    };

    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }

    if !status.success() {
        return Err(VelowayError::InvalidRoute(format!(
            "Échec de la conversion vidéo H.264 : {}",
            stderr_text.trim()
        )));
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn transcode_video_h264_with_fallback_and_timeout<F>(
    ffmpeg_bin: &Path,
    src_path: &Path,
    tmp_out_path: &Path,
    preferred_encoder: VideoEncoderKind,
    stall_timeout: Duration,
    spec: &OptimizeSpec<'_>,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadProgress),
{
    let first_res = transcode_video_h264_with_timeout(
        ffmpeg_bin,
        src_path,
        tmp_out_path,
        preferred_encoder,
        stall_timeout,
        spec,
        cancel,
        on_progress,
    )
    .await;

    match first_res {
        Ok(()) => Ok(()),
        Err(first_err)
            if !cancel.is_cancelled() && preferred_encoder != VideoEncoderKind::Libx264 =>
        {
            let _ = tokio::fs::remove_file(tmp_out_path).await;
            encoder_probe_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(ffmpeg_bin.to_path_buf(), VideoEncoderKind::Libx264);
            tracing::warn!(
                route_id = spec.route_id,
                encoder = preferred_encoder.name(),
                error = %first_err,
                "hardware H.264 encoder failed, retrying once with libx264"
            );
            transcode_video_h264_with_timeout(
                ffmpeg_bin,
                src_path,
                tmp_out_path,
                VideoEncoderKind::Libx264,
                stall_timeout,
                spec,
                cancel,
                on_progress,
            )
            .await
        }
        Err(err) => Err(err),
    }
}

async fn transcode_video_h264_with_fallback<F>(
    ffmpeg_bin: &Path,
    src_path: &Path,
    tmp_out_path: &Path,
    preferred_encoder: VideoEncoderKind,
    spec: &OptimizeSpec<'_>,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadProgress),
{
    transcode_video_h264_with_fallback_and_timeout(
        ffmpeg_bin,
        src_path,
        tmp_out_path,
        preferred_encoder,
        TRANSCODE_STALL_TIMEOUT,
        spec,
        cancel,
        on_progress,
    )
    .await
}

async fn optimize_local_video_file_with_tools<F>(
    src_path: &Path,
    route_dir: &Path,
    spec: &OptimizeSpec<'_>,
    tools: &VideoToolPaths,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<String>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }

    let tmp_60fps = route_dir.join(VIDEO_60FPS_TMP_FILENAME);
    let final_60fps = route_dir.join(VIDEO_60FPS_FILENAME);

    let probe = match tools.ffprobe.as_deref() {
        Some(bin) => probe_video_stream(bin, src_path, spec.route_id, cancel).await,
        None => None,
    };

    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }

    let process_res = if needs_video_transcode(probe.as_ref()) {
        let encoder = probe_best_h264_encoder(&tools.ffmpeg, spec.route_id, cancel).await;
        if cancel.is_cancelled() {
            let _ = tokio::fs::remove_file(&tmp_60fps).await;
            return Err(route_cancel_error());
        }
        transcode_video_h264_with_fallback(
            &tools.ffmpeg,
            src_path,
            &tmp_60fps,
            encoder,
            spec,
            cancel,
            on_progress,
        )
        .await
    } else {
        match fast_remux_video_mp4(
            &tools.ffmpeg,
            src_path,
            &tmp_60fps,
            spec,
            cancel,
            on_progress,
        )
        .await
        {
            Ok(()) => Ok(()),
            Err(remux_err) if !cancel.is_cancelled() => {
                let _ = tokio::fs::remove_file(&tmp_60fps).await;
                tracing::warn!(
                    route_id = spec.route_id,
                    error = %remux_err,
                    "fast MP4 remux failed, falling back to H.264 transcode"
                );
                let encoder = probe_best_h264_encoder(&tools.ffmpeg, spec.route_id, cancel).await;
                if cancel.is_cancelled() {
                    let _ = tokio::fs::remove_file(&tmp_60fps).await;
                    return Err(route_cancel_error());
                }
                transcode_video_h264_with_fallback(
                    &tools.ffmpeg,
                    src_path,
                    &tmp_60fps,
                    encoder,
                    spec,
                    cancel,
                    on_progress,
                )
                .await
            }
            Err(err) => Err(err),
        }
    };

    if let Err(err) = process_res {
        let _ = tokio::fs::remove_file(&tmp_60fps).await;
        return Err(err);
    }

    if cancel.is_cancelled() {
        let _ = tokio::fs::remove_file(&tmp_60fps).await;
        return Err(route_cancel_error());
    }

    #[cfg(windows)]
    {
        let _ = tokio::fs::remove_file(&final_60fps).await;
    }

    if let Err(err) = tokio::fs::rename(&tmp_60fps, &final_60fps).await {
        let _ = tokio::fs::remove_file(&tmp_60fps).await;
        return Err(err.into());
    }

    Ok(VIDEO_60FPS_FILENAME.to_string())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn optimize_local_video_file_with_cancel<F>(
    src_path: &Path,
    route_dir: &Path,
    estimated_duration_sec: f64,
    route_id: &str,
    progress_start_pct: f64,
    progress_end_pct: f64,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<String>
where
    F: FnMut(DownloadProgress),
{
    let tools_dir = route_dir.parent().map(tools_dir_for_routes);
    let tools = VideoToolPaths {
        ffmpeg: resolve_ffmpeg_bin(tools_dir.as_deref()).unwrap_or_else(|| PathBuf::from("ffmpeg")),
        ffprobe: resolve_ffprobe_bin(tools_dir.as_deref()),
    };
    let spec = OptimizeSpec {
        route_id,
        estimated_duration_sec,
        progress_start_pct,
        progress_end_pct,
    };
    optimize_local_video_file_with_tools(src_path, route_dir, &spec, &tools, cancel, on_progress)
        .await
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
    let cancel_guard = RouteCancelGuard::begin(route_id);
    let cancel = cancel_guard.token();
    optimize_local_video_file_with_cancel(
        src_path,
        route_dir,
        estimated_duration_sec,
        route_id,
        progress_start_pct,
        progress_end_pct,
        &cancel,
        on_progress,
    )
    .await
}

async fn cache_and_optimize_route_video_with_tools_locked<F>(
    library: &RouteLibrary,
    route_id: &str,
    overrides: ToolOverrides,
    cancel: &RouteCancelToken,
    mut on_progress: F,
) -> Result<RouteManifest>
where
    F: FnMut(DownloadProgress),
{
    let result = cache_and_optimize_route_video_inner(
        library,
        route_id,
        overrides,
        cancel,
        &mut on_progress,
    )
    .await;
    if let Err(ref err) = result {
        on_progress(DownloadProgress {
            catalog_id: route_id.to_string(),
            status: DownloadStatus::Error,
            progress_pct: 0.0,
            message: err.to_string(),
        });
    }
    result
}

async fn cache_and_optimize_route_video_with_tools_and_cancel<F>(
    library: &RouteLibrary,
    route_id: &str,
    overrides: ToolOverrides,
    cancel: &RouteCancelToken,
    mut on_progress: F,
) -> Result<RouteManifest>
where
    F: FnMut(DownloadProgress),
{
    let op_lock = route_operation_lock(route_id);
    let _op_guard = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let err = route_cancel_error();
            on_progress(DownloadProgress {
                catalog_id: route_id.to_string(),
                status: DownloadStatus::Error,
                progress_pct: 0.0,
                message: err.to_string(),
            });
            return Err(err);
        }
        guard = op_lock.lock() => guard,
    };
    if cancel.is_cancelled() {
        let err = route_cancel_error();
        on_progress(DownloadProgress {
            catalog_id: route_id.to_string(),
            status: DownloadStatus::Error,
            progress_pct: 0.0,
            message: err.to_string(),
        });
        return Err(err);
    }
    cache_and_optimize_route_video_with_tools_locked(
        library,
        route_id,
        overrides,
        cancel,
        on_progress,
    )
    .await
}

#[cfg(test)]
async fn cache_and_optimize_route_video_with_tools<F>(
    library: &RouteLibrary,
    route_id: &str,
    overrides: ToolOverrides,
    on_progress: F,
) -> Result<RouteManifest>
where
    F: FnMut(DownloadProgress),
{
    let cancel_guard = RouteCancelGuard::begin(route_id);
    let cancel = cancel_guard.token();
    cache_and_optimize_route_video_with_tools_and_cancel(
        library,
        route_id,
        overrides,
        &cancel,
        on_progress,
    )
    .await
}

pub(crate) async fn cache_and_optimize_route_video_locked<F>(
    library: &RouteLibrary,
    route_id: &str,
    cancel: &RouteCancelToken,
    on_progress: F,
) -> Result<RouteManifest>
where
    F: FnMut(DownloadProgress),
{
    cache_and_optimize_route_video_with_tools_locked(
        library,
        route_id,
        ToolOverrides::default(),
        cancel,
        on_progress,
    )
    .await
}

async fn cache_and_optimize_route_video_inner<F>(
    library: &RouteLibrary,
    route_id: &str,
    overrides: ToolOverrides,
    cancel: &RouteCancelToken,
    on_progress: &mut F,
) -> Result<RouteManifest>
where
    F: FnMut(DownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }
    let mut manifest = library.load_manifest(route_id)?;
    let route_dir = library.route_dir(&manifest.id);
    std::fs::create_dir_all(&route_dir)?;

    let existing_local: Option<PathBuf> = manifest
        .video_file
        .as_deref()
        .map(|f| route_dir.join(f))
        .filter(|p| p.is_file());

    if existing_local.is_some() && manifest.video_file.as_deref() == Some(VIDEO_60FPS_FILENAME) {
        on_progress(DownloadProgress {
            catalog_id: manifest.id.clone(),
            status: DownloadStatus::Ready,
            progress_pct: 100.0,
            message: "Vidéo locale prête".to_string(),
        });
        return Ok(manifest);
    }

    let tools_dir = tools_dir_for_routes(library.routes_dir());
    let (ffmpeg_bin, ffprobe_bin) = if overrides.ffmpeg.is_some() || overrides.ffprobe.is_some() {
        (
            overrides
                .ffmpeg
                .or_else(|| resolve_ffmpeg_bin(Some(&tools_dir))),
            overrides
                .ffprobe
                .or_else(|| resolve_ffprobe_bin(Some(&tools_dir))),
        )
    } else {
        resolve_or_provision_ffmpeg(&tools_dir, &manifest.id, cancel, on_progress).await
    };
    if cancel.is_cancelled() {
        return Err(route_cancel_error());
    }
    let will_optimize = ffmpeg_bin.is_some();

    if existing_local.is_some() && !will_optimize {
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
        let max_dl_pct = if will_optimize { 90.0 } else { 98.0 };
        let dl_result: Result<PathBuf> = if let Some(cfg) = load_zip_stream_config(&route_dir) {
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
                    cancel,
                    on_progress,
                )
                .await
                .map(|()| video_raw_tmp.clone())
            }
        } else if let Some(yt_url) = manifest
            .video_url
            .as_deref()
            .map(str::trim)
            .filter(|u| u.starts_with("youtube://"))
        {
            match parse_youtube_video_id(yt_url) {
                Some(video_id) => {
                    let is_override = overrides.ytdlp.is_some();
                    let ytdlp_bin = match overrides.ytdlp {
                        Some(bin) => bin,
                        None => {
                            ensure_ytdlp_bin(&tools_dir, &manifest.id, cancel, on_progress).await?
                        }
                    };
                    let first_attempt = download_youtube_to_file(
                        &ytdlp_bin,
                        ffmpeg_bin.as_deref(),
                        &video_id,
                        &video_raw_tmp,
                        &manifest.id,
                        max_dl_pct,
                        cancel,
                        on_progress,
                    )
                    .await;
                    match first_attempt {
                        Ok(path) => Ok(path),
                        Err(first_err)
                            if !cancel.is_cancelled()
                                && !is_override
                                && is_managed_ytdlp_bin(&ytdlp_bin, &tools_dir)
                                && !YTDLP_FORCE_UPDATED.swap(true, Ordering::AcqRel) =>
                        {
                            tracing::warn!(
                                route_id = %manifest.id,
                                error = %first_err,
                                "managed yt-dlp failed, forcing update and retrying once"
                            );
                            match force_redownload_ytdlp_bin(
                                &tools_dir,
                                &manifest.id,
                                cancel,
                                on_progress,
                            )
                            .await
                            {
                                Ok(updated_bin) if !cancel.is_cancelled() => {
                                    download_youtube_to_file(
                                        &updated_bin,
                                        ffmpeg_bin.as_deref(),
                                        &video_id,
                                        &video_raw_tmp,
                                        &manifest.id,
                                        max_dl_pct,
                                        cancel,
                                        on_progress,
                                    )
                                    .await
                                }
                                Ok(_) => Err(route_cancel_error()),
                                Err(update_err) if cancel.is_cancelled() => Err(update_err),
                                Err(_) => Err(first_err),
                            }
                        }
                        Err(err) => Err(err),
                    }
                }
                None => Err(VelowayError::InvalidRoute(
                    "URL YouTube invalide".to_string(),
                )),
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
                cancel,
                on_progress,
            )
            .await
            .map(|()| video_raw_tmp.clone())
        } else {
            Err(VelowayError::InvalidRoute(
                "Ce parcours ne possède pas de source vidéo téléchargeable".to_string(),
            ))
        };

        let produced_path = match dl_result {
            Ok(path) => path,
            Err(err) => {
                cleanup_temp_variants(&video_raw_tmp).await;
                let _ = tokio::fs::remove_file(&video_raw).await;
                return Err(err);
            }
        };

        if cancel.is_cancelled() {
            cleanup_temp_variants(&video_raw_tmp).await;
            let _ = tokio::fs::remove_file(&produced_path).await;
            let _ = tokio::fs::remove_file(&video_raw).await;
            return Err(route_cancel_error());
        }

        #[cfg(windows)]
        {
            let _ = tokio::fs::remove_file(&video_raw).await;
        }
        tokio::fs::rename(&produced_path, &video_raw).await?;
        cleanup_temp_variants(&video_raw_tmp).await;
        downloaded_temp = true;
        video_raw.clone()
    };

    if cancel.is_cancelled() {
        if downloaded_temp {
            let _ = tokio::fs::remove_file(&video_raw).await;
        }
        return Err(route_cancel_error());
    }

    if let Some(ffmpeg_path) = ffmpeg_bin {
        let estimated_duration_sec = manifest
            .points
            .iter()
            .rev()
            .find_map(|p| p.video_sec)
            .filter(|&d| d.is_finite() && d > 1.0)
            .unwrap_or(1800.0);
        let progress_start = if downloaded_temp { 90.0 } else { 5.0 };

        let optimized_res = optimize_local_video_file_with_tools(
            &source_path,
            &route_dir,
            &OptimizeSpec {
                route_id: &manifest.id,
                estimated_duration_sec,
                progress_start_pct: progress_start,
                progress_end_pct: 99.0,
            },
            &VideoToolPaths {
                ffmpeg: ffmpeg_path,
                ffprobe: ffprobe_bin,
            },
            cancel,
            on_progress,
        )
        .await;

        match optimized_res {
            Ok(optimized_filename) => {
                if downloaded_temp {
                    let _ = tokio::fs::remove_file(&video_raw).await;
                }
                if cancel.is_cancelled() {
                    let _ = tokio::fs::remove_file(route_dir.join(&optimized_filename)).await;
                    return Err(route_cancel_error());
                }
                let previous_video_file = manifest.video_file.clone();
                manifest.video_file = Some(optimized_filename.clone());
                library.save_manifest(&manifest)?;
                if optimized_filename != VIDEO_LOCAL_FILENAME {
                    let leftover_local = route_dir.join(VIDEO_LOCAL_FILENAME);
                    if leftover_local.is_file() {
                        let _ = tokio::fs::remove_file(&leftover_local).await;
                    }
                }
                if let Some(prev) = previous_video_file {
                    if prev != optimized_filename && prev != VIDEO_LOCAL_FILENAME {
                        let prev_path = route_dir.join(&prev);
                        if prev_path.is_file() {
                            let _ = tokio::fs::remove_file(&prev_path).await;
                        }
                    }
                }
                on_progress(DownloadProgress {
                    catalog_id: manifest.id.clone(),
                    status: DownloadStatus::Ready,
                    progress_pct: 100.0,
                    message: "Vidéo locale prête".to_string(),
                });
                return Ok(manifest);
            }
            Err(err) => {
                if cancel.is_cancelled() {
                    if downloaded_temp {
                        let _ = tokio::fs::remove_file(&video_raw).await;
                    }
                    return Err(route_cancel_error());
                }
                tracing::warn!(
                    route_id = %manifest.id,
                    error = %err,
                    "video optimization failed, falling back to raw local MP4"
                );
            }
        }
    }

    if cancel.is_cancelled() {
        if downloaded_temp {
            let _ = tokio::fs::remove_file(&video_raw).await;
        }
        return Err(route_cancel_error());
    }

    if downloaded_temp {
        let final_local = route_dir.join(VIDEO_LOCAL_FILENAME);
        #[cfg(windows)]
        {
            let _ = tokio::fs::remove_file(&final_local).await;
        }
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

pub async fn cache_and_optimize_route_video_with_cancel<F>(
    library: &RouteLibrary,
    route_id: &str,
    cancel: &RouteCancelToken,
    on_progress: F,
) -> Result<RouteManifest>
where
    F: FnMut(DownloadProgress),
{
    cache_and_optimize_route_video_with_tools_and_cancel(
        library,
        route_id,
        ToolOverrides::default(),
        cancel,
        on_progress,
    )
    .await
}

pub async fn cache_and_optimize_route_video<F>(
    library: &RouteLibrary,
    route_id: &str,
    on_progress: F,
) -> Result<RouteManifest>
where
    F: FnMut(DownloadProgress),
{
    let cancel_guard = RouteCancelGuard::begin(route_id);
    let cancel = cancel_guard.token();
    cache_and_optimize_route_video_with_cancel(library, route_id, &cancel, on_progress).await
}

fn is_france_country(country: &str) -> bool {
    let trimmed = country.trim();
    trimmed.eq_ignore_ascii_case("france") || trimmed.eq_ignore_ascii_case("fr")
}

pub fn route_needs_local_preparation(library: &RouteLibrary, manifest: &RouteManifest) -> bool {
    if manifest.visual_mode != VisualMode::Video {
        return false;
    }
    let route_dir = library.route_dir(&manifest.id);
    if manifest.video_file.as_deref() == Some(VIDEO_60FPS_FILENAME)
        && route_dir.join(VIDEO_60FPS_FILENAME).is_file()
    {
        return false;
    }
    let has_remote_url = manifest
        .video_url
        .as_deref()
        .map(str::trim)
        .is_some_and(|u| {
            u.starts_with("http://") || u.starts_with("https://") || u.starts_with("youtube://")
        });
    let has_zip_stream = load_zip_stream_config(&route_dir).is_some();
    let has_existing_local = manifest
        .video_file
        .as_deref()
        .is_some_and(|file| route_dir.join(file).is_file());
    has_remote_url || has_zip_stream || has_existing_local
}

pub fn sort_pending_preload_routes(manifests: &mut [RouteManifest], favorites: &HashSet<String>) {
    manifests.sort_by(|a, b| {
        let a_fav = favorites.contains(&a.id);
        let b_fav = favorites.contains(&b.id);
        b_fav
            .cmp(&a_fav)
            .then_with(|| is_france_country(&b.country).cmp(&is_france_country(&a.country)))
            .then_with(|| a.distance_m.total_cmp(&b.distance_m))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn is_ignored_route_watch_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".tmp")
        || lower.ends_with(".mp4")
        || lower.ends_with(".part")
        || lower.ends_with(".mkv")
        || lower.ends_with(".webm")
        || lower.ends_with(".ytdl")
        || lower.contains(".tmp.")
}

pub fn is_relevant_route_watch_event(is_mutation_kind: bool, paths: &[PathBuf]) -> bool {
    if !is_mutation_kind {
        return false;
    }
    paths.is_empty() || paths.iter().any(|path| !is_ignored_route_watch_path(path))
}

pub fn is_storage_full_error(err: &VelowayError) -> bool {
    let VelowayError::Io(io_err) = err else {
        return false;
    };
    if io_err.kind() == std::io::ErrorKind::StorageFull {
        return true;
    }
    matches!(io_err.raw_os_error(), Some(28 | 39 | 112))
}

fn is_permanent_preload_error(err: &VelowayError) -> bool {
    match err {
        VelowayError::RouteNotFound(_) | VelowayError::CatalogNotFound(_) => true,
        VelowayError::InvalidRoute(msg) => {
            msg.contains("URL YouTube invalide")
                || msg.contains("ne possède pas de source vidéo téléchargeable")
                || msg.contains("Configuration de flux ZIP invalide")
        }
        _ => false,
    }
}

fn next_backoff_duration(attempts: u32, schedule: [Duration; 3]) -> Duration {
    let idx = (attempts.saturating_sub(1) as usize).min(schedule.len() - 1);
    schedule[idx]
}

#[derive(Debug, Clone, Copy)]
struct BackoffEntry {
    attempts: u32,
    retry_at: Option<Instant>,
}

struct ActiveBackgroundPreload {
    route_id: String,
    route_key: String,
    token: Arc<RouteCancelToken>,
    preempted: bool,
    explicitly_cancelled: bool,
}

#[derive(Default)]
struct PreloaderState {
    active_bg: Option<ActiveBackgroundPreload>,
    foreground_routes: HashMap<String, usize>,
    backoff_by_route: HashMap<String, BackoffEntry>,
    last_foreground_ended: Option<Instant>,
}

enum PickOutcome {
    Ready(String),
    RetryAt(Option<Instant>),
    PausedByForeground,
}

fn pick_next_pending_route(
    state: &PreloaderState,
    pending: Vec<RouteManifest>,
    now: Instant,
) -> PickOutcome {
    if !state.foreground_routes.is_empty() {
        return PickOutcome::PausedByForeground;
    }
    let mut earliest_retry: Option<Instant> = None;
    for manifest in pending {
        let key = slugify(&manifest.id);
        match state.backoff_by_route.get(&key) {
            None => return PickOutcome::Ready(manifest.id),
            Some(entry) => match entry.retry_at {
                Some(retry_at) if retry_at <= now => return PickOutcome::Ready(manifest.id),
                Some(retry_at) => {
                    earliest_retry = Some(match earliest_retry {
                        Some(current) => current.min(retry_at),
                        None => retry_at,
                    });
                }
                None => {}
            },
        }
    }
    PickOutcome::RetryAt(earliest_retry)
}

struct VideoPreloaderInner {
    shutdown: AtomicBool,
    ride_active: AtomicBool,
    disk_full_paused: AtomicBool,
    resume_grace: Duration,
    backoff_schedule: [Duration; 3],
    delete_lock_timeout: Duration,
    state: StdMutex<PreloaderState>,
    wakeup: tokio::sync::Notify,
}

pub struct ForegroundPreloadGuard {
    inner: Arc<VideoPreloaderInner>,
    route_key: String,
}

impl Drop for ForegroundPreloadGuard {
    fn drop(&mut self) {
        let should_wake = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            let was_non_empty = !state.foreground_routes.is_empty();
            if let Some(count) = state.foreground_routes.get_mut(&self.route_key) {
                if *count <= 1 {
                    state.foreground_routes.remove(&self.route_key);
                } else {
                    *count -= 1;
                }
            }
            let now_empty = state.foreground_routes.is_empty();
            if was_non_empty && now_empty {
                state.last_foreground_ended = Some(Instant::now());
            }
            now_empty
        };
        if should_wake {
            self.inner.wakeup.notify_one();
        }
    }
}

#[derive(Clone)]
pub struct VideoPreloader {
    inner: Arc<VideoPreloaderInner>,
}

impl Default for VideoPreloader {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoPreloader {
    pub fn new() -> Self {
        Self::with_config(
            DEFAULT_RESUME_GRACE,
            [
                Duration::from_secs(BACKOFF_SCHEDULE_SECS[0]),
                Duration::from_secs(BACKOFF_SCHEDULE_SECS[1]),
                Duration::from_secs(BACKOFF_SCHEDULE_SECS[2]),
            ],
            DELETE_LOCK_TIMEOUT,
        )
    }

    fn with_config(
        resume_grace: Duration,
        backoff_schedule: [Duration; 3],
        delete_lock_timeout: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(VideoPreloaderInner {
                shutdown: AtomicBool::new(false),
                ride_active: AtomicBool::new(false),
                disk_full_paused: AtomicBool::new(false),
                resume_grace,
                backoff_schedule,
                delete_lock_timeout,
                state: StdMutex::new(PreloaderState::default()),
                wakeup: tokio::sync::Notify::new(),
            }),
        }
    }

    pub fn with_resume_grace(self, resume_grace: Duration) -> Self {
        Self::with_config(
            resume_grace,
            self.inner.backoff_schedule,
            self.inner.delete_lock_timeout,
        )
    }

    #[cfg(test)]
    fn with_backoff_schedule(self, backoff_schedule: [Duration; 3]) -> Self {
        Self::with_config(
            self.inner.resume_grace,
            backoff_schedule,
            self.inner.delete_lock_timeout,
        )
    }

    #[cfg(test)]
    fn with_delete_lock_timeout(self, delete_lock_timeout: Duration) -> Self {
        Self::with_config(
            self.inner.resume_grace,
            self.inner.backoff_schedule,
            delete_lock_timeout,
        )
    }

    pub fn trigger_scan(&self) {
        self.inner.wakeup.notify_one();
    }

    pub fn reset_disk_full(&self) {
        if self.inner.disk_full_paused.swap(false, Ordering::SeqCst) {
            self.inner.wakeup.notify_one();
        }
    }

    pub fn mark_ride_active_sync(&self) {
        if self.inner.ride_active.load(Ordering::Acquire) {
            return;
        }
        let to_preempt = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            self.inner.ride_active.store(true, Ordering::SeqCst);
            state.active_bg.as_mut().map(|bg| {
                bg.preempted = true;
                (bg.route_id.clone(), Arc::clone(&bg.token))
            })
        };
        if let Some((bg_route_id, token)) = to_preempt {
            token.cancel();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    cancel_route_video_download_with_token(&bg_route_id, &token);
                });
            } else {
                std::thread::spawn(move || {
                    cancel_route_video_download_with_token(&bg_route_id, &token);
                });
            }
        }
    }

    pub async fn set_ride_active(&self, active: bool) {
        if active {
            let to_preempt = {
                let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                self.inner.ride_active.store(true, Ordering::SeqCst);
                state.active_bg.as_mut().map(|bg| {
                    bg.preempted = true;
                    (bg.route_id.clone(), Arc::clone(&bg.token))
                })
            };
            if let Some((bg_route_id, token)) = to_preempt {
                cancel_route_video_download_with_token_async(bg_route_id, token).await;
            }
        } else {
            self.set_ride_inactive();
        }
    }

    pub fn set_ride_inactive(&self) {
        if self.inner.ride_active.load(Ordering::Acquire)
            && self.inner.ride_active.swap(false, Ordering::SeqCst)
        {
            self.inner.wakeup.notify_one();
        }
    }

    pub async fn begin_foreground(&self, route_id: &str) -> ForegroundPreloadGuard {
        let route_key = slugify(route_id);
        let to_preempt = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            *state
                .foreground_routes
                .entry(route_key.clone())
                .or_insert(0) += 1;
            state.last_foreground_ended = None;
            state.backoff_by_route.remove(&route_key);
            match state.active_bg.as_mut() {
                Some(bg) if bg.route_key != route_key => {
                    bg.preempted = true;
                    Some((bg.route_id.clone(), Arc::clone(&bg.token)))
                }
                _ => None,
            }
        };
        let guard = ForegroundPreloadGuard {
            inner: Arc::clone(&self.inner),
            route_key,
        };
        if let Some((bg_route_id, token)) = to_preempt {
            cancel_route_video_download_with_token_async(bg_route_id, token).await;
        }
        guard
    }

    pub async fn cancel_route(&self, route_id: &str) {
        let route_key = slugify(route_id);
        let bg_to_cancel = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.backoff_by_route.insert(
                route_key.clone(),
                BackoffEntry {
                    attempts: 0,
                    retry_at: Some(Instant::now() + Duration::from_secs(CANCEL_BACKOFF_SECS)),
                },
            );
            match state.active_bg.as_mut() {
                Some(bg) if bg.route_key == route_key => {
                    bg.preempted = false;
                    bg.explicitly_cancelled = true;
                    Some((bg.route_id.clone(), Arc::clone(&bg.token)))
                }
                _ => None,
            }
        };
        let route_id_owned = route_id.to_string();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some((bg_route_id, token)) = bg_to_cancel {
                cancel_route_video_download_with_token(&bg_route_id, &token);
            }
            cancel_route_video_download(&route_id_owned);
        })
        .await;
    }

    pub async fn notify_route_deleted(&self, route_id: &str) -> Result<()> {
        let route_key = slugify(route_id);
        let bg_to_cancel = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.backoff_by_route.insert(
                route_key.clone(),
                BackoffEntry {
                    attempts: 0,
                    retry_at: None,
                },
            );
            match state.active_bg.as_mut() {
                Some(bg) if bg.route_key == route_key => {
                    bg.preempted = false;
                    bg.explicitly_cancelled = true;
                    Some((bg.route_id.clone(), Arc::clone(&bg.token)))
                }
                _ => None,
            }
        };
        let route_id_owned = route_id.to_string();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some((bg_route_id, token)) = bg_to_cancel {
                cancel_route_video_download_with_token(&bg_route_id, &token);
            }
            cancel_route_video_download(&route_id_owned);
        })
        .await;
        let op_lock = route_operation_lock(route_id);
        let _op_guard = tokio::time::timeout(self.inner.delete_lock_timeout, op_lock.lock())
            .await
            .map_err(|_| {
                VelowayError::InvalidRoute(
                    "Préparation en cours pour ce parcours, réessayez dans un instant.".to_string(),
                )
            })?;
        self.reset_disk_full();
        Ok(())
    }

    pub fn shutdown(&self) {
        let to_cancel = {
            let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            self.inner.shutdown.store(true, Ordering::SeqCst);
            state
                .active_bg
                .as_ref()
                .map(|bg| (bg.route_id.clone(), Arc::clone(&bg.token)))
        };
        if let Some((bg_route_id, token)) = to_cancel {
            cancel_route_video_download_with_token(&bg_route_id, &token);
        }
        self.inner.wakeup.notify_waiters();
    }

    pub fn spawn_loop<L, F, P, R>(
        &self,
        get_library: L,
        get_favorites: F,
        on_progress: P,
        on_route_ready: R,
    ) -> tokio::task::JoinHandle<()>
    where
        L: Fn() -> RouteLibrary + Send + Sync + 'static,
        F: Fn() -> HashSet<String> + Send + Sync + 'static,
        P: Fn(DownloadProgress) + Send + Sync + 'static,
        R: Fn(String) + Send + 'static,
    {
        self.spawn_loop_with_tools(
            get_library,
            get_favorites,
            on_progress,
            on_route_ready,
            ToolOverrides::default(),
        )
    }

    fn spawn_loop_with_tools<L, F, P, R>(
        &self,
        get_library: L,
        get_favorites: F,
        on_progress: P,
        on_route_ready: R,
        overrides: ToolOverrides,
    ) -> tokio::task::JoinHandle<()>
    where
        L: Fn() -> RouteLibrary + Send + Sync + 'static,
        F: Fn() -> HashSet<String> + Send + Sync + 'static,
        P: Fn(DownloadProgress) + Send + Sync + 'static,
        R: Fn(String) + Send + 'static,
    {
        let preloader = self.clone();
        let get_library = Arc::new(get_library);
        let get_favorites = Arc::new(get_favorites);
        tokio::spawn(async move {
            loop {
                let (library, route_id) = loop {
                    if preloader.inner.shutdown.load(Ordering::Acquire) {
                        return;
                    }
                    let notified = preloader.inner.wakeup.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();

                    if preloader.inner.shutdown.load(Ordering::Acquire) {
                        return;
                    }
                    if preloader.inner.ride_active.load(Ordering::Acquire)
                        || preloader.inner.disk_full_paused.load(Ordering::Acquire)
                    {
                        notified.await;
                        continue;
                    }
                    let (has_fg, grace_deadline) = {
                        let state = preloader
                            .inner
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if !state.foreground_routes.is_empty() {
                            (true, None)
                        } else if preloader.inner.resume_grace.is_zero() {
                            (false, None)
                        } else {
                            let deadline = state.last_foreground_ended.and_then(|ended| {
                                let target = ended + preloader.inner.resume_grace;
                                (target > Instant::now()).then_some(target)
                            });
                            (false, deadline)
                        }
                    };
                    if has_fg {
                        notified.await;
                        continue;
                    }
                    if let Some(deadline) = grace_deadline {
                        tokio::select! {
                            _ = &mut notified => {}
                            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
                        }
                        continue;
                    }

                    let get_lib_blocking = Arc::clone(&get_library);
                    let get_fav_blocking = Arc::clone(&get_favorites);
                    let Ok((library, pending)) = tokio::task::spawn_blocking(move || {
                        let library = get_lib_blocking();
                        let favorites = get_fav_blocking();
                        let manifests = library.list_manifests().unwrap_or_default();
                        let mut pending: Vec<RouteManifest> = manifests
                            .into_iter()
                            .filter(|m| route_needs_local_preparation(&library, m))
                            .collect();
                        sort_pending_preload_routes(&mut pending, &favorites);
                        (library, pending)
                    })
                    .await
                    else {
                        return;
                    };

                    if preloader.inner.shutdown.load(Ordering::Acquire) {
                        return;
                    }
                    if preloader.inner.ride_active.load(Ordering::Acquire)
                        || preloader.inner.disk_full_paused.load(Ordering::Acquire)
                    {
                        notified.await;
                        continue;
                    }

                    let pick = {
                        let state = preloader
                            .inner
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        pick_next_pending_route(&state, pending, Instant::now())
                    };

                    match pick {
                        PickOutcome::Ready(route_id) => break (library, route_id),
                        PickOutcome::PausedByForeground | PickOutcome::RetryAt(None) => {
                            notified.await;
                        }
                        PickOutcome::RetryAt(Some(deadline)) => {
                            tokio::select! {
                                _ = &mut notified => {}
                                _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
                            }
                        }
                    }
                };

                let route_key = slugify(&route_id);
                let bg_cancel_guard = {
                    let mut state = preloader
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let now = Instant::now();
                    let is_backed_off =
                        state.backoff_by_route.get(&route_key).is_some_and(|entry| {
                            match entry.retry_at {
                                Some(retry_at) => retry_at > now,
                                None => true,
                            }
                        });
                    if preloader.inner.shutdown.load(Ordering::Acquire)
                        || preloader.inner.ride_active.load(Ordering::Acquire)
                        || preloader.inner.disk_full_paused.load(Ordering::Acquire)
                        || !state.foreground_routes.is_empty()
                        || is_backed_off
                    {
                        None
                    } else {
                        let guard = RouteCancelGuard::begin(&route_id);
                        state.active_bg = Some(ActiveBackgroundPreload {
                            route_id: route_id.clone(),
                            route_key: route_key.clone(),
                            token: Arc::clone(&guard.token),
                            preempted: false,
                            explicitly_cancelled: false,
                        });
                        Some(guard)
                    }
                };
                let Some(bg_cancel_guard) = bg_cancel_guard else {
                    continue;
                };
                let bg_token = bg_cancel_guard.token();

                tracing::info!(route_id = %route_id, "background video preload started");
                let result = cache_and_optimize_route_video_with_tools_and_cancel(
                    &library,
                    &route_id,
                    overrides.clone(),
                    &bg_token,
                    |progress| {
                        if progress.status != DownloadStatus::Error {
                            on_progress(progress);
                        }
                    },
                )
                .await;

                drop(bg_cancel_guard);

                let optimized = match &result {
                    Ok(updated) if updated.video_file.as_deref() == Some(VIDEO_60FPS_FILENAME) => {
                        let path = library.route_dir(&updated.id).join(VIDEO_60FPS_FILENAME);
                        tokio::fs::try_exists(path).await.unwrap_or(false)
                    }
                    _ => false,
                };

                let (preempted, is_foreground, storage_full) = {
                    let mut state = preloader
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let (preempted, explicitly_cancelled) = state
                        .active_bg
                        .take()
                        .map_or((false, false), |bg| (bg.preempted, bg.explicitly_cancelled));
                    let is_fg = state.foreground_routes.contains_key(&route_key);
                    let mut storage_full = false;
                    match &result {
                        Ok(_) => {
                            if optimized {
                                state.backoff_by_route.remove(&route_key);
                            } else {
                                state.backoff_by_route.insert(
                                    route_key.clone(),
                                    BackoffEntry {
                                        attempts: 0,
                                        retry_at: None,
                                    },
                                );
                            }
                        }
                        Err(err) => {
                            if is_storage_full_error(err) {
                                storage_full = true;
                                preloader
                                    .inner
                                    .disk_full_paused
                                    .store(true, Ordering::SeqCst);
                            } else if !preempted && !is_fg && !explicitly_cancelled {
                                if is_permanent_preload_error(err) {
                                    state.backoff_by_route.insert(
                                        route_key.clone(),
                                        BackoffEntry {
                                            attempts: 0,
                                            retry_at: None,
                                        },
                                    );
                                } else {
                                    let next_attempts = state
                                        .backoff_by_route
                                        .get(&route_key)
                                        .map_or(1, |entry| entry.attempts.saturating_add(1));
                                    let delay = next_backoff_duration(
                                        next_attempts,
                                        preloader.inner.backoff_schedule,
                                    );
                                    state.backoff_by_route.insert(
                                        route_key.clone(),
                                        BackoffEntry {
                                            attempts: next_attempts,
                                            retry_at: Some(Instant::now() + delay),
                                        },
                                    );
                                }
                            }
                        }
                    }
                    (preempted, is_fg, storage_full)
                };

                match result {
                    Ok(updated) => {
                        tracing::info!(
                            route_id = %updated.id,
                            video_file = ?updated.video_file,
                            "background video preload completed"
                        );
                        on_route_ready(updated.id);
                    }
                    Err(err) => {
                        if storage_full {
                            tracing::warn!(
                                "Disque plein : mise en pause de la préparation vidéo en arrière-plan"
                            );
                        } else if preempted {
                            tracing::info!(
                                route_id = %route_id,
                                "background video preload preempted"
                            );
                        } else {
                            tracing::warn!(
                                route_id = %route_id,
                                error = %err,
                                "background video preload failed or cancelled"
                            );
                        }
                        if !is_foreground {
                            on_progress(DownloadProgress {
                                catalog_id: route_id,
                                status: DownloadStatus::Cancelled,
                                progress_pct: 0.0,
                                message: String::new(),
                            });
                        }
                    }
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::types::{Difficulty, RoutePoint};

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

    #[cfg(unix)]
    fn write_mock_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).expect("write mock script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod mock script");
        path
    }

    #[test]
    fn parse_youtube_video_id_validates_format() {
        assert_eq!(
            parse_youtube_video_id("youtube://X9pjATWhGas?start=24"),
            Some("X9pjATWhGas".to_string())
        );
        assert_eq!(
            parse_youtube_video_id("  youtube://-fCSeOHLhz4  "),
            Some("-fCSeOHLhz4".to_string())
        );
        assert_eq!(
            parse_youtube_video_id("youtube://abc_12"),
            Some("abc_12".to_string())
        );
        assert_eq!(parse_youtube_video_id("youtube://short"), None);
        assert_eq!(
            parse_youtube_video_id("youtube://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            None
        );
        assert_eq!(parse_youtube_video_id("youtube://bad/path"), None);
        assert_eq!(parse_youtube_video_id("youtube://bad;cmd"), None);
        assert_eq!(
            parse_youtube_video_id("https://www.youtube.com/watch?v=X9pjATWhGas"),
            None
        );
    }

    #[test]
    fn parse_ytdlp_progress_pct_parses_download_lines() {
        assert_eq!(
            parse_ytdlp_progress_pct("[download]  42.7% of 120.50MiB at 10.20MiB/s ETA 00:08"),
            Some(42.7)
        );
        assert_eq!(
            parse_ytdlp_progress_pct("[download] 100% of 120.50MiB in 00:12"),
            Some(100.0)
        );
        assert_eq!(
            parse_ytdlp_progress_pct("  [download]   0.0% of ~ 50.00MiB at Unknown speed"),
            Some(0.0)
        );
        assert_eq!(
            parse_ytdlp_progress_pct("[download] Destination: video_50%.mp4"),
            None
        );
        assert_eq!(
            parse_ytdlp_progress_pct("[Merger] Merging formats into \"video.mp4\""),
            None
        );
        assert_eq!(parse_ytdlp_progress_pct("[download] 105.0% of 10MiB"), None);
        assert_eq!(parse_ytdlp_progress_pct("[download] -1.0% of 10MiB"), None);
    }

    #[test]
    fn parse_ffprobe_output_handles_fractions_and_fallbacks() {
        let probe = parse_ffprobe_output(
            "codec_name=h264\nwidth=1920\nheight=1080\nr_frame_rate=60/1\navg_frame_rate=60/1\npix_fmt=yuv420p\n",
        )
        .expect("parse 60fps");
        assert_eq!(probe.codec_name, "h264");
        assert_eq!(probe.width, Some(1920));
        assert_eq!(probe.height, 1080);
        assert!((probe.fps - 60.0).abs() < 1e-6);
        assert_eq!(probe.pix_fmt.as_deref(), Some("yuv420p"));

        let ntsc = parse_ffprobe_output(
            "codec_name=H264\nwidth=3840\nheight=2160\nr_frame_rate=60000/1001\navg_frame_rate=0/0\npix_fmt=YUV420P10LE\n",
        )
        .expect("parse ntsc fallback");
        assert_eq!(ntsc.codec_name, "h264");
        assert_eq!(ntsc.width, Some(3840));
        assert_eq!(ntsc.height, 2160);
        assert!((ntsc.fps - 59.94005994).abs() < 1e-4);
        assert_eq!(ntsc.pix_fmt.as_deref(), Some("yuv420p10le"));

        let no_pix_fmt = parse_ffprobe_output(
            "codec_name=h264\nheight=1080\nr_frame_rate=30/1\navg_frame_rate=30/1\npix_fmt=unknown\n",
        )
        .expect("parse without pix_fmt");
        assert_eq!(no_pix_fmt.width, None);
        assert_eq!(no_pix_fmt.pix_fmt, None);

        let zero_width = parse_ffprobe_output(
            "codec_name=h264\nwidth=0\nheight=1080\nr_frame_rate=30/1\navg_frame_rate=30/1\n",
        )
        .expect("parse zero width");
        assert_eq!(zero_width.width, Some(0));

        assert!(parse_ffprobe_output("codec_name=h264\nheight=0\nr_frame_rate=60/1\n").is_none());
        assert!(parse_ffprobe_output("codec_name=h264\nheight=1080\nr_frame_rate=0/0\n").is_none());
        assert!(parse_ffprobe_output("").is_none());
    }

    #[test]
    fn encoder_ffmpeg_args_include_expected_flags_and_gop() {
        let has_pair = |args: &[&str], flag: &str, val: &str| {
            args.windows(2).any(|w| w[0] == flag && w[1] == val)
        };

        let mf = VideoEncoderKind::MediaFoundation.ffmpeg_args();
        assert!(has_pair(mf, "-hw_encoding", "1"));

        let nvenc = VideoEncoderKind::Nvenc.ffmpeg_args();
        assert!(has_pair(nvenc, "-rc", "vbr"));
        assert!(has_pair(nvenc, "-cq", "23"));
        assert!(has_pair(nvenc, "-b:v", "0"));

        for encoder in [
            VideoEncoderKind::Qsv,
            VideoEncoderKind::Nvenc,
            VideoEncoderKind::Amf,
            VideoEncoderKind::MediaFoundation,
            VideoEncoderKind::VideoToolbox,
            VideoEncoderKind::Libx264,
        ] {
            let args = encoder.ffmpeg_args();
            assert!(
                has_pair(args, "-g", "120"),
                "encoder {} must set -g 120",
                encoder.name()
            );
        }
    }

    #[test]
    fn needs_video_transcode_decides_fast_remux_vs_transcode() {
        let h264_1080_60 = VideoStreamProbe {
            codec_name: "h264".to_string(),
            width: Some(1920),
            height: 1080,
            fps: 60.0,
            pix_fmt: Some("yuv420p".to_string()),
        };
        assert!(!needs_video_transcode(Some(&h264_1080_60)));

        let h264_1080_50_no_pix_fmt = VideoStreamProbe {
            codec_name: "h264".to_string(),
            width: None,
            height: 1080,
            fps: 50.0,
            pix_fmt: None,
        };
        assert!(!needs_video_transcode(Some(&h264_1080_50_no_pix_fmt)));

        let h264_1080_30 = VideoStreamProbe {
            codec_name: "h264".to_string(),
            width: Some(1920),
            height: 1080,
            fps: 30.0,
            pix_fmt: Some("yuv420p".to_string()),
        };
        assert!(!needs_video_transcode(Some(&h264_1080_30)));

        let h264_1080_30_yuvj = VideoStreamProbe {
            codec_name: "H264".to_string(),
            width: Some(1920),
            height: 1080,
            fps: 30.0,
            pix_fmt: Some("YUVJ420P".to_string()),
        };
        assert!(!needs_video_transcode(Some(&h264_1080_30_yuvj)));

        let h264_720_25 = VideoStreamProbe {
            codec_name: "h264".to_string(),
            width: Some(1280),
            height: 720,
            fps: 25.0,
            pix_fmt: Some("yuv420p".to_string()),
        };
        assert!(!needs_video_transcode(Some(&h264_720_25)));

        let h264_ultrawide = VideoStreamProbe {
            codec_name: "h264".to_string(),
            width: Some(3840),
            height: 1080,
            fps: 60.0,
            pix_fmt: Some("yuv420p".to_string()),
        };
        assert!(needs_video_transcode(Some(&h264_ultrawide)));

        let h264_zero_width = VideoStreamProbe {
            codec_name: "h264".to_string(),
            width: Some(0),
            height: 1080,
            fps: 60.0,
            pix_fmt: Some("yuv420p".to_string()),
        };
        assert!(needs_video_transcode(Some(&h264_zero_width)));

        let h264_1080_30_10bit = VideoStreamProbe {
            codec_name: "h264".to_string(),
            width: Some(1920),
            height: 1080,
            fps: 30.0,
            pix_fmt: Some("yuv420p10le".to_string()),
        };
        assert!(needs_video_transcode(Some(&h264_1080_30_10bit)));

        let h264_1080_30_444 = VideoStreamProbe {
            codec_name: "h264".to_string(),
            width: Some(1920),
            height: 1080,
            fps: 30.0,
            pix_fmt: Some("yuv444p".to_string()),
        };
        assert!(needs_video_transcode(Some(&h264_1080_30_444)));

        let h264_2160_30 = VideoStreamProbe {
            codec_name: "H264".to_string(),
            width: Some(3840),
            height: 2160,
            fps: 30.0,
            pix_fmt: Some("yuv420p".to_string()),
        };
        assert!(needs_video_transcode(Some(&h264_2160_30)));

        let h264_1080_120 = VideoStreamProbe {
            codec_name: "h264".to_string(),
            width: Some(1920),
            height: 1080,
            fps: 120.0,
            pix_fmt: Some("yuv420p".to_string()),
        };
        assert!(needs_video_transcode(Some(&h264_1080_120)));

        for codec in ["av1", "vp9", "hevc"] {
            let probe = VideoStreamProbe {
                codec_name: codec.to_string(),
                width: Some(1920),
                height: 1080,
                fps: 60.0,
                pix_fmt: Some("yuv420p".to_string()),
            };
            assert!(
                needs_video_transcode(Some(&probe)),
                "codec {codec} must require transcode"
            );
        }

        assert!(needs_video_transcode(None));
    }

    #[test]
    fn tools_dir_for_routes_uses_sibling_tools_or_fallback() {
        let dir = tempdir().expect("tempdir");
        let routes = dir.path().join("routes");
        assert_eq!(tools_dir_for_routes(&routes), dir.path().join("tools"));
        assert_eq!(
            tools_dir_for_routes(Path::new("routes")),
            PathBuf::from("routes").join("_tools")
        );
    }

    #[test]
    fn resolve_tool_bin_prefers_env_then_tools_dir() {
        let dir = tempdir().expect("tempdir");
        let env_bin = dir.path().join("custom-ytdlp");
        let tools_dir = dir.path().join("tools");
        std::fs::create_dir_all(&tools_dir).expect("mkdir tools");
        let tools_bin = tools_dir.join("yt-dlp");
        std::fs::write(&env_bin, b"env").expect("write env bin");
        std::fs::write(&tools_bin, b"tools").expect("write tools bin");

        let env_str = env_bin.to_string_lossy().into_owned();
        let resolved_env = resolve_tool_bin_with_env(
            ENV_YTDLP_BIN,
            &["yt-dlp.exe", "yt-dlp"],
            Some(&tools_dir),
            "nonexistent-veloway-tool-xyz",
            "--version",
            |k| (k == ENV_YTDLP_BIN).then(|| env_str.clone()),
        );
        assert_eq!(resolved_env, Some(env_bin));

        let resolved_tools = resolve_tool_bin_with_env(
            ENV_YTDLP_BIN,
            &["yt-dlp.exe", "yt-dlp"],
            Some(&tools_dir),
            "nonexistent-veloway-tool-xyz",
            "--version",
            |_| None,
        );
        assert_eq!(resolved_tools, Some(tools_bin));
    }

    #[test]
    fn extract_ffmpeg_executables_from_zip_extracts_only_ffmpeg_and_ffprobe() {
        use std::io::Write;
        let dir = tempdir().expect("tempdir");
        let zip_path = dir.path().join("ffmpeg.zip");
        let tools_dir = dir.path().join("tools");

        {
            let file = std::fs::File::create(&zip_path).expect("create zip");
            let mut writer = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            writer
                .start_file("ffmpeg-7.0-essentials_build/bin/FFMPEG.EXE", opts)
                .expect("start ffmpeg");
            writer.write_all(b"fake-ffmpeg-binary").expect("write");
            writer
                .start_file("ffmpeg-7.0-essentials_build/bin/ffprobe.exe", opts)
                .expect("start ffprobe");
            writer.write_all(b"fake-ffprobe-binary").expect("write");
            writer
                .start_file("ffmpeg-7.0-essentials_build/bin/ffplay.exe", opts)
                .expect("start ffplay");
            writer.write_all(b"ignored-ffplay").expect("write");
            writer
                .start_file("ffmpeg-7.0-essentials_build/README.txt", opts)
                .expect("start readme");
            writer.write_all(b"ignored-readme").expect("write");
            writer.finish().expect("finish zip");
        }

        let (ffmpeg_path, ffprobe_path) =
            extract_ffmpeg_executables_from_zip(&zip_path, &tools_dir).expect("extract zip");

        assert_eq!(ffmpeg_path, tools_dir.join("ffmpeg.exe"));
        assert_eq!(ffprobe_path, Some(tools_dir.join("ffprobe.exe")));
        assert_eq!(
            std::fs::read(&ffmpeg_path).expect("read ffmpeg"),
            b"fake-ffmpeg-binary"
        );
        assert_eq!(
            std::fs::read(tools_dir.join("ffprobe.exe")).expect("read ffprobe"),
            b"fake-ffprobe-binary"
        );
        assert!(!tools_dir.join("ffplay.exe").exists());
        assert!(!tools_dir.join("README.txt").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cache_route_video_downloads_youtube_and_fast_remuxes_1080p60() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let ytdlp_args_log = dir.path().join("ytdlp_args.log");
        let ffmpeg_args_log = dir.path().join("ffmpeg_args.log");

        let mock_ytdlp = write_mock_script(
            &mock_bin_dir,
            "yt-dlp",
            &format!(
                "#!/bin/sh\nset -e\nprintf '%s\\n' \"$@\" > \"{}\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-o\" ]; then\n    out=\"$2\"\n    shift 2\n    continue\n  fi\n  shift\ndone\necho \"[download]  25.0% of 100.00MiB at 10.00MiB/s ETA 00:08\"\necho \"[download] 100.0% of 100.00MiB in 00:10\"\nprintf 'mock-youtube-1080p60-mp4' > \"${{out}}.mp4\"\n",
                ytdlp_args_log.display()
            ),
        );

        let mock_ffprobe = write_mock_script(
            &mock_bin_dir,
            "ffprobe",
            "#!/bin/sh\necho \"codec_name=h264\"\necho \"height=1080\"\necho \"r_frame_rate=60/1\"\necho \"avg_frame_rate=60/1\"\n",
        );

        let mock_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg",
            &format!(
                "#!/bin/sh\nset -e\nif [ \"$1\" = \"-version\" ]; then\n  echo \"ffmpeg version mock\"\n  exit 0\nfi\nprintf '%s\\n' \"$@\" > \"{}\"\nsrc=\"\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-i\" ]; then\n    src=\"$2\"\n    shift 2\n    continue\n  fi\n  out=\"$1\"\n  shift\ndone\ncp \"$src\" \"$out\"\n",
                ffmpeg_args_log.display()
            ),
        );

        let library = RouteLibrary::new(dir.path().join("routes"));
        let manifest = sample_manifest("yt-route", "youtube://X9pjATWhGas?start=24".to_string());
        library.save_manifest(&manifest).expect("save manifest");

        let mut progress_events = Vec::new();
        let updated = cache_and_optimize_route_video_with_tools(
            &library,
            "yt-route",
            ToolOverrides {
                ytdlp: Some(mock_ytdlp),
                ffmpeg: Some(mock_ffmpeg),
                ffprobe: Some(mock_ffprobe),
            },
            |p| progress_events.push(p),
        )
        .await
        .expect("cache youtube route");

        let route_dir = library.route_dir("yt-route");
        let output_path = route_dir.join(VIDEO_60FPS_FILENAME);
        assert_eq!(updated.video_file.as_deref(), Some(VIDEO_60FPS_FILENAME));
        assert!(output_path.is_file());
        assert_eq!(
            std::fs::read(&output_path).expect("read cached mp4"),
            b"mock-youtube-1080p60-mp4"
        );
        assert!(!route_dir.join(VIDEO_RAW_FILENAME).exists());
        assert!(!route_dir.join(VIDEO_RAW_TMP_FILENAME).exists());
        assert!(!route_dir.join(VIDEO_60FPS_TMP_FILENAME).exists());

        let ytdlp_args = std::fs::read_to_string(&ytdlp_args_log).expect("read ytdlp args");
        assert!(ytdlp_args.contains("--no-playlist"));
        assert!(ytdlp_args.contains("--newline"));
        assert!(ytdlp_args.contains("--progress"));
        assert!(ytdlp_args.contains("--no-part"));
        assert!(ytdlp_args.contains("--encoding\nutf-8"));
        assert!(ytdlp_args.contains("--merge-output-format"));
        assert!(ytdlp_args.contains("--ffmpeg-location"));
        assert!(ytdlp_args.contains("https://www.youtube.com/watch?v=X9pjATWhGas"));

        let ffmpeg_args = std::fs::read_to_string(&ffmpeg_args_log).expect("read ffmpeg args");
        assert!(ffmpeg_args.contains("-c:v\ncopy"));
        assert!(ffmpeg_args.contains("-movflags\n+faststart"));
        assert!(ffmpeg_args.contains("-an"));
        assert!(!ffmpeg_args.contains("libx264"));

        assert!(progress_events
            .iter()
            .any(|p| p.status == DownloadStatus::Downloading && p.progress_pct > 0.0));
        assert!(progress_events
            .iter()
            .any(|p| p.status == DownloadStatus::Extracting && p.message == VIDEO_FAST_REMUX_MSG));
        assert_eq!(
            progress_events.last().map(|p| p.status),
            Some(DownloadStatus::Ready)
        );

        let favs = HashSet::new();
        let detail = library.build_detail(&updated, &favs, &[], Some("/media"));
        assert_eq!(
            detail.video_url.as_deref(),
            Some("/media/yt-route/video_60fps.mp4")
        );
        assert!(detail.summary.video_cached_local);
        assert!(detail.summary.video_optimized_60fps);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cache_route_video_transcodes_youtube_when_not_h264_1080p60() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let ffmpeg_args_log = dir.path().join("ffmpeg_transcode_args.log");

        let mock_ytdlp = write_mock_script(
            &mock_bin_dir,
            "yt-dlp",
            "#!/bin/sh\nset -e\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-o\" ]; then\n    out=\"$2\"\n    shift 2\n    continue\n  fi\n  shift\ndone\nprintf 'mock-vp9-video' > \"$out\"\n",
        );

        let mock_ffprobe = write_mock_script(
            &mock_bin_dir,
            "ffprobe",
            "#!/bin/sh\necho \"codec_name=vp9\"\necho \"height=1080\"\necho \"r_frame_rate=60/1\"\necho \"avg_frame_rate=60/1\"\n",
        );

        let mock_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg",
            &format!(
                "#!/bin/sh\nset -e\nprintf '%s\\n' \"$@\" > \"{}\"\nsrc=\"\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-i\" ]; then\n    src=\"$2\"\n    shift 2\n    continue\n  fi\n  out=\"$1\"\n  shift\ndone\necho \"out_time_us=1000000\"\ncp \"$src\" \"$out\"\n",
                ffmpeg_args_log.display()
            ),
        );

        let library = RouteLibrary::new(dir.path().join("routes"));
        let manifest = sample_manifest("yt-vp9", "youtube://-fCSeOHLhz4".to_string());
        library.save_manifest(&manifest).expect("save manifest");

        let mut progress_events = Vec::new();
        let updated = cache_and_optimize_route_video_with_tools(
            &library,
            "yt-vp9",
            ToolOverrides {
                ytdlp: Some(mock_ytdlp),
                ffmpeg: Some(mock_ffmpeg),
                ffprobe: Some(mock_ffprobe),
            },
            |p| progress_events.push(p),
        )
        .await
        .expect("transcode youtube vp9");

        assert_eq!(updated.video_file.as_deref(), Some(VIDEO_60FPS_FILENAME));
        let ffmpeg_args = std::fs::read_to_string(&ffmpeg_args_log).expect("read ffmpeg args");
        assert!(ffmpeg_args.contains("-c:v\nlibx264"));
        assert!(ffmpeg_args.contains("-preset\nsuperfast"));
        assert!(ffmpeg_args.contains("-crf\n22"));
        assert!(ffmpeg_args.contains("-g\n120"));
        assert!(ffmpeg_args.contains("-pix_fmt\nyuv420p"));
        assert!(ffmpeg_args.contains("-movflags\n+faststart"));
        assert!(ffmpeg_args.contains("-an"));
        assert!(ffmpeg_args.contains(&format!("-vf\n{VIDEO_TRANSCODE_VF}")));
        assert!(!ffmpeg_args.contains("unsharp"));
        assert!(!ffmpeg_args.contains("framerate"));
        assert!(progress_events
            .iter()
            .any(|p| p.status == DownloadStatus::Extracting && p.message == VIDEO_OPTIMIZE_MSG));
        assert!(progress_events.iter().any(|p| {
            p.status == DownloadStatus::Extracting
                && p.message == "Conversion vidéo locale H.264 : 50 %"
        }));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cache_route_video_always_applies_safe_non_upscaling_filter() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let ffmpeg_args_log = dir.path().join("ffmpeg_4k_args.log");

        let mock_ytdlp = write_mock_script(
            &mock_bin_dir,
            "yt-dlp",
            "#!/bin/sh\nset -e\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-o\" ]; then\n    out=\"$2\"\n    shift 2\n    continue\n  fi\n  shift\ndone\nprintf 'mock-4k-video' > \"$out\"\n",
        );

        let mock_ffprobe = write_mock_script(
            &mock_bin_dir,
            "ffprobe",
            "#!/bin/sh\necho \"codec_name=h264\"\necho \"width=3840\"\necho \"height=2160\"\necho \"r_frame_rate=30/1\"\necho \"avg_frame_rate=30/1\"\necho \"pix_fmt=yuv420p\"\n",
        );

        let mock_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg",
            &format!(
                "#!/bin/sh\nset -e\nprintf '%s\\n' \"$@\" > \"{}\"\nsrc=\"\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-i\" ]; then\n    src=\"$2\"\n    shift 2\n    continue\n  fi\n  out=\"$1\"\n  shift\ndone\necho \"out_time_us=1000000\"\ncp \"$src\" \"$out\"\n",
                ffmpeg_args_log.display()
            ),
        );

        let library = RouteLibrary::new(dir.path().join("routes"));
        let manifest = sample_manifest("yt-4k", "youtube://-fCSeOHLhz4".to_string());
        library.save_manifest(&manifest).expect("save manifest");

        let updated = cache_and_optimize_route_video_with_tools(
            &library,
            "yt-4k",
            ToolOverrides {
                ytdlp: Some(mock_ytdlp),
                ffmpeg: Some(mock_ffmpeg),
                ffprobe: Some(mock_ffprobe),
            },
            |_| {},
        )
        .await
        .expect("transcode 4k video");

        assert_eq!(updated.video_file.as_deref(), Some(VIDEO_60FPS_FILENAME));
        let ffmpeg_args = std::fs::read_to_string(&ffmpeg_args_log).expect("read ffmpeg args");
        assert!(ffmpeg_args.contains(&format!("-vf\n{VIDEO_TRANSCODE_VF}")));
        assert!(!ffmpeg_args.contains("unsharp"));
        assert!(!ffmpeg_args.contains("framerate"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn hardware_encoder_probe_selects_first_working_and_transcode_falls_back_to_libx264() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let probe_log = dir.path().join("probe_calls.log");
        let probe_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg-probe",
            &format!(
                "#!/bin/sh\nenc=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-c:v\" ]; then\n    enc=\"$2\"\n    shift 2\n    continue\n  fi\n  shift\ndone\nprintf '%s\\n' \"$enc\" >> \"{}\"\nif [ \"$enc\" = \"h264_nvenc\" ]; then\n  exit 0\nfi\nexit 1\n",
                probe_log.display()
            ),
        );

        let selected = probe_h264_encoder_candidates_with_timeout(
            &probe_ffmpeg,
            &[
                VideoEncoderKind::Qsv,
                VideoEncoderKind::Nvenc,
                VideoEncoderKind::Amf,
                VideoEncoderKind::Libx264,
            ],
            ENCODER_PROBE_TIMEOUT,
            None,
            None,
        )
        .await;
        assert_eq!(selected.encoder, VideoEncoderKind::Nvenc);
        assert!(!selected.any_timed_out);
        let probed = std::fs::read_to_string(&probe_log).expect("read probe log");
        assert_eq!(probed, "h264_qsv\nh264_nvenc\n");

        let fallback_log = dir.path().join("fallback_calls.log");
        let fallback_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg-fallback",
            &format!(
                "#!/bin/sh\nset -e\nenc=\"\"\nsrc=\"\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-c:v\" ]; then\n    enc=\"$2\"\n    shift 2\n    continue\n  fi\n  if [ \"$1\" = \"-i\" ]; then\n    src=\"$2\"\n    shift 2\n    continue\n  fi\n  out=\"$1\"\n  shift\ndone\nprintf '%s\\n' \"$enc\" >> \"{}\"\nif [ \"$enc\" = \"h264_qsv\" ]; then\n  printf 'partial-corrupt' > \"$out\"\n  echo \"qsv driver failure\" >&2\n  exit 1\nfi\necho \"out_time_us=1000000\"\ncp \"$src\" \"$out\"\n",
                fallback_log.display()
            ),
        );

        encoder_probe_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(fallback_ffmpeg.clone(), VideoEncoderKind::Qsv);

        let src_path = dir.path().join("input.mp4");
        let tmp_out = dir.path().join("output.tmp.mp4");
        std::fs::write(&src_path, b"mock-av1-payload").expect("write input");

        let cancel = RouteCancelToken::new();
        let spec = OptimizeSpec {
            route_id: "hw-fallback-route",
            estimated_duration_sec: 10.0,
            progress_start_pct: 90.0,
            progress_end_pct: 99.0,
        };
        let mut progress_events = Vec::new();

        transcode_video_h264_with_fallback(
            &fallback_ffmpeg,
            &src_path,
            &tmp_out,
            VideoEncoderKind::Qsv,
            &spec,
            &cancel,
            &mut |p| progress_events.push(p),
        )
        .await
        .expect("fallback to libx264 must succeed");

        assert_eq!(
            std::fs::read(&tmp_out).expect("read transcoded output"),
            b"mock-av1-payload"
        );
        let calls = std::fs::read_to_string(&fallback_log).expect("read fallback log");
        assert_eq!(calls, "h264_qsv\nlibx264\n");
        let cached_after = encoder_probe_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&fallback_ffmpeg);
        assert_eq!(cached_after, Some(VideoEncoderKind::Libx264));
        assert!(progress_events
            .iter()
            .any(|p| p.status == DownloadStatus::Extracting && p.message == VIDEO_OPTIMIZE_MSG));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn encoder_probe_timeout_does_not_cache_fallback_encoder() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let slow_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg-probe-timeout",
            "#!/bin/sh\necho \"cold start driver delay\" >&2\nsleep 5\nexit 0\n",
        );

        let cancel = RouteCancelToken::new();
        let selected = probe_best_h264_encoder_with_config(
            &slow_ffmpeg,
            &[VideoEncoderKind::Qsv, VideoEncoderKind::Libx264],
            Duration::from_millis(150),
            "probe-timeout-route",
            &cancel,
        )
        .await;
        assert_eq!(selected, VideoEncoderKind::Libx264);
        assert!(
            !encoder_probe_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&slow_ffmpeg),
            "timeout must not poison session encoder cache"
        );

        let fail_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg-probe-fail",
            "#!/bin/sh\necho \"no qsv hardware\" >&2\nexit 1\n",
        );
        let selected_fail = probe_best_h264_encoder_with_config(
            &fail_ffmpeg,
            &[VideoEncoderKind::Qsv, VideoEncoderKind::Libx264],
            Duration::from_secs(2),
            "probe-fail-route",
            &cancel,
        )
        .await;
        assert_eq!(selected_fail, VideoEncoderKind::Libx264);
        let cached = encoder_probe_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&fail_ffmpeg);
        assert_eq!(cached, Some(VideoEncoderKind::Libx264));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn remux_failure_falls_back_to_transcode_before_raw_fallback() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let ffmpeg_calls_log = dir.path().join("remux_fallback_calls.log");
        let mock_ffprobe = write_mock_script(
            &mock_bin_dir,
            "ffprobe",
            "#!/bin/sh\necho \"codec_name=h264\"\necho \"width=1920\"\necho \"height=1080\"\necho \"r_frame_rate=60/1\"\necho \"avg_frame_rate=60/1\"\necho \"pix_fmt=yuv420p\"\n",
        );
        let mock_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg",
            &format!(
                "#!/bin/sh\nset -e\ncodec=\"\"\nsrc=\"\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-c:v\" ]; then\n    codec=\"$2\"\n    shift 2\n    continue\n  fi\n  if [ \"$1\" = \"-i\" ]; then\n    src=\"$2\"\n    shift 2\n    continue\n  fi\n  out=\"$1\"\n  shift\ndone\nprintf '%s\\n' \"$codec\" >> \"{}\"\nif [ \"$codec\" = \"copy\" ]; then\n  printf 'broken-remux' > \"$out\"\n  echo \"non-monotonous dts\" >&2\n  exit 1\nfi\necho \"out_time_us=1000000\"\ncp \"$src\" \"$out\"\n",
                ffmpeg_calls_log.display()
            ),
        );

        let route_dir = dir.path().join("route");
        std::fs::create_dir_all(&route_dir).expect("mkdir route");
        let src_path = route_dir.join(VIDEO_RAW_FILENAME);
        std::fs::write(&src_path, b"mock-h264-bad-dts").expect("write src");

        let cancel = RouteCancelToken::new();
        let spec = OptimizeSpec {
            route_id: "remux-fallback-route",
            estimated_duration_sec: 2.0,
            progress_start_pct: 90.0,
            progress_end_pct: 99.0,
        };
        let tools = VideoToolPaths {
            ffmpeg: mock_ffmpeg,
            ffprobe: Some(mock_ffprobe),
        };
        let mut progress_events = Vec::new();

        let out_name = optimize_local_video_file_with_tools(
            &src_path,
            &route_dir,
            &spec,
            &tools,
            &cancel,
            &mut |p| progress_events.push(p),
        )
        .await
        .expect("remux failure must fall back to transcode");

        assert_eq!(out_name, VIDEO_60FPS_FILENAME);
        assert_eq!(
            std::fs::read(route_dir.join(VIDEO_60FPS_FILENAME)).expect("read output"),
            b"mock-h264-bad-dts"
        );
        let calls = std::fs::read_to_string(&ffmpeg_calls_log).expect("read calls");
        let lines: Vec<&str> = calls.lines().collect();
        assert_eq!(lines.first().copied(), Some("copy"));
        assert!(lines.len() >= 2);
        assert_ne!(lines.last().copied(), Some("copy"));
        assert!(progress_events
            .iter()
            .any(|p| p.status == DownloadStatus::Extracting && p.message == VIDEO_FAST_REMUX_MSG));
        assert!(progress_events
            .iter()
            .any(|p| p.status == DownloadStatus::Extracting && p.message == VIDEO_OPTIMIZE_MSG));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn transcode_stall_watchdog_triggers_fallback_to_libx264() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let calls_log = dir.path().join("stall_calls.log");
        let stall_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg-stall",
            &format!(
                "#!/bin/sh\nenc=\"\"\nsrc=\"\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-c:v\" ]; then\n    enc=\"$2\"\n    shift 2\n    continue\n  fi\n  if [ \"$1\" = \"-i\" ]; then\n    src=\"$2\"\n    shift 2\n    continue\n  fi\n  out=\"$1\"\n  shift\ndone\nprintf '%s\\n' \"$enc\" >> \"{}\"\nif [ \"$enc\" = \"h264_qsv\" ]; then\n  sleep 10\n  exit 0\nfi\necho \"out_time_us=250000\"\necho \"out_time_us=1000000\"\ncp \"$src\" \"$out\"\n",
                calls_log.display()
            ),
        );

        let src_path = dir.path().join("input.mp4");
        let tmp_out = dir.path().join("output.tmp.mp4");
        std::fs::write(&src_path, b"mock-stalled-video").expect("write input");

        let cancel = RouteCancelToken::new();
        let spec = OptimizeSpec {
            route_id: "stall-fallback-route",
            estimated_duration_sec: 2.0,
            progress_start_pct: 90.0,
            progress_end_pct: 99.0,
        };
        let mut progress_events = Vec::new();

        transcode_video_h264_with_fallback_and_timeout(
            &stall_ffmpeg,
            &src_path,
            &tmp_out,
            VideoEncoderKind::Qsv,
            Duration::from_millis(200),
            &spec,
            &cancel,
            &mut |p| progress_events.push(p),
        )
        .await
        .expect("stalled hardware encoder must fall back to libx264");

        assert_eq!(
            std::fs::read(&tmp_out).expect("read fallback output"),
            b"mock-stalled-video"
        );
        let calls = std::fs::read_to_string(&calls_log).expect("read stall calls");
        assert_eq!(calls, "h264_qsv\nlibx264\n");
        let cached = encoder_probe_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&stall_ffmpeg);
        assert_eq!(cached, Some(VideoEncoderKind::Libx264));
        assert!(progress_events.iter().any(|p| {
            p.status == DownloadStatus::Extracting
                && p.message == "Conversion vidéo locale H.264 : 12 %"
                || p.message == "Conversion vidéo locale H.264 : 13 %"
        }));
        assert!(progress_events.iter().any(|p| {
            p.status == DownloadStatus::Extracting
                && p.message == "Conversion vidéo locale H.264 : 50 %"
        }));

        let always_stall_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg-always-stall",
            "#!/bin/sh\nsleep 10\nexit 0\n",
        );
        let err = transcode_video_h264_with_timeout(
            &always_stall_ffmpeg,
            &src_path,
            &tmp_out,
            VideoEncoderKind::Libx264,
            Duration::from_millis(150),
            &spec,
            &cancel,
            &mut |_| {},
        )
        .await
        .expect_err("stalled libx264 must return timeout error");
        assert!(err
            .to_string()
            .contains("Conversion vidéo bloquée (délai dépassé)"));
    }

    #[tokio::test]
    async fn cache_route_video_rejects_invalid_youtube_url() {
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let manifest = sample_manifest("yt-bad", "youtube://bad;id".to_string());
        library.save_manifest(&manifest).expect("save manifest");

        let mut progress_events = Vec::new();
        let err = cache_and_optimize_route_video(&library, "yt-bad", |p| {
            progress_events.push(p);
        })
        .await
        .expect_err("invalid youtube id must fail");
        assert!(err.to_string().contains("URL YouTube invalide"));
        let last = progress_events.last().expect("error progress event");
        assert_eq!(last.catalog_id, "yt-bad");
        assert_eq!(last.status, DownloadStatus::Error);
        assert!(last.message.contains("URL YouTube invalide"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cache_route_video_handles_non_utf8_ytdlp_stdout_and_deletes_legacy_video_mp4() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let mock_ytdlp = write_mock_script(
            &mock_bin_dir,
            "yt-dlp",
            "#!/bin/sh\nset -e\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-o\" ]; then\n    out=\"$2\"\n    shift 2\n    continue\n  fi\n  shift\ndone\nprintf '[download] Destination: C:\\\\Users\\\\\\311ric\\\\video.mp4\\n'\nprintf '[download]  50.0%% of 10.00MiB at 5.00MiB/s\\n'\nprintf '[download] 100.0%% of 10.00MiB in 00:02\\n'\nprintf 'mock-utf8-tolerant-video' > \"$out\"\n",
        );

        let mock_ffprobe = write_mock_script(
            &mock_bin_dir,
            "ffprobe",
            "#!/bin/sh\necho \"codec_name=h264\"\necho \"height=1080\"\necho \"r_frame_rate=60/1\"\necho \"avg_frame_rate=60/1\"\n",
        );

        let mock_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg",
            "#!/bin/sh\nset -e\nsrc=\"\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-i\" ]; then\n    src=\"$2\"\n    shift 2\n    continue\n  fi\n  out=\"$1\"\n  shift\ndone\ncp \"$src\" \"$out\"\n",
        );

        let library = RouteLibrary::new(dir.path().join("routes"));
        let manifest = sample_manifest("yt-non-utf8", "youtube://X9pjATWhGas".to_string());
        library.save_manifest(&manifest).expect("save manifest");

        let mut progress_events = Vec::new();
        let updated = cache_and_optimize_route_video_with_tools(
            &library,
            "yt-non-utf8",
            ToolOverrides {
                ytdlp: Some(mock_ytdlp),
                ffmpeg: Some(mock_ffmpeg.clone()),
                ffprobe: Some(mock_ffprobe.clone()),
            },
            |p| progress_events.push(p),
        )
        .await
        .expect("non-utf8 stdout must not fail");
        assert_eq!(updated.video_file.as_deref(), Some(VIDEO_60FPS_FILENAME));
        assert!(progress_events
            .iter()
            .any(|p| p.status == DownloadStatus::Downloading && p.progress_pct > 20.0));

        let mut legacy_manifest =
            sample_manifest("legacy-cleanup", "https://example.com/ride.mp4".to_string());
        let legacy_dir = library.route_dir("legacy-cleanup");
        std::fs::create_dir_all(&legacy_dir).expect("mkdir legacy");
        std::fs::write(legacy_dir.join(VIDEO_LOCAL_FILENAME), b"old-video-mp4")
            .expect("write legacy video.mp4");
        legacy_manifest.video_file = Some(VIDEO_LOCAL_FILENAME.to_string());
        library
            .save_manifest(&legacy_manifest)
            .expect("save legacy manifest");

        let upgraded = cache_and_optimize_route_video_with_tools(
            &library,
            "legacy-cleanup",
            ToolOverrides {
                ytdlp: None,
                ffmpeg: Some(mock_ffmpeg),
                ffprobe: Some(mock_ffprobe),
            },
            |_| {},
        )
        .await
        .expect("upgrade legacy video.mp4");
        assert_eq!(upgraded.video_file.as_deref(), Some(VIDEO_60FPS_FILENAME));
        assert!(legacy_dir.join(VIDEO_60FPS_FILENAME).is_file());
        assert!(!legacy_dir.join(VIDEO_LOCAL_FILENAME).exists());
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
    async fn cache_route_video_fast_remuxes_compatible_h264_automatically() {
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

        let manifest = sample_manifest("mock-h264-remux", format!("http://{addr}/ride.mp4"));
        library.save_manifest(&manifest).expect("save manifest");

        let mut progress_events = Vec::new();
        let updated = cache_and_optimize_route_video(&library, "mock-h264-remux", |p| {
            progress_events.push(p);
        })
        .await
        .expect("fast remux h264");
        server_task.abort();

        let output_path = library.route_dir("mock-h264-remux").join("video_60fps.mp4");
        assert_eq!(updated.video_file.as_deref(), Some("video_60fps.mp4"));
        assert!(output_path.is_file());
        assert!(!library
            .route_dir("mock-h264-remux")
            .join("video_raw.mp4")
            .exists());
        assert!(!library
            .route_dir("mock-h264-remux")
            .join(VIDEO_60FPS_TMP_FILENAME)
            .exists());
        assert!(progress_events
            .iter()
            .any(|p| p.status == DownloadStatus::Extracting && p.message == VIDEO_FAST_REMUX_MSG));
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
                "stream=codec_name,width,height,r_frame_rate,avg_frame_rate,pix_fmt",
                "-of",
                "default=noprint_wrappers=1:nokey=0",
            ])
            .arg(&output_path)
            .output()
        {
            if probe.status.success() {
                let text = String::from_utf8_lossy(&probe.stdout);
                let parsed = parse_ffprobe_output(&text).expect("parse ffprobe output");
                assert_eq!(parsed.codec_name, "h264");
                assert_eq!(parsed.width, Some(320));
                assert_eq!(parsed.height, 180);
                assert!((parsed.fps - 25.0).abs() < 0.1);
                assert_eq!(parsed.pix_fmt.as_deref(), Some("yuv420p"));
            }
        }
    }

    #[tokio::test]
    async fn cache_route_video_transcodes_non_h264_to_h264_automatically() {
        if !is_ffmpeg_available() {
            return;
        }
        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let sample_mp4 = dir.path().join("sample_src_mpeg4.mp4");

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
                "mpeg4",
            ])
            .arg(&sample_mp4)
            .status()
            .expect("generate mpeg4 sample");
        if !gen.success() {
            return;
        }

        let payload = std::fs::read(&sample_mp4).expect("read generated mpeg4");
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

        let manifest = sample_manifest("mock-mpeg4-transcode", format!("http://{addr}/ride.mp4"));
        library.save_manifest(&manifest).expect("save manifest");

        let mut progress_events = Vec::new();
        let updated = cache_and_optimize_route_video(&library, "mock-mpeg4-transcode", |p| {
            progress_events.push(p);
        })
        .await
        .expect("transcode mpeg4 to h264");
        server_task.abort();

        let output_path = library
            .route_dir("mock-mpeg4-transcode")
            .join("video_60fps.mp4");
        assert_eq!(updated.video_file.as_deref(), Some("video_60fps.mp4"));
        assert!(output_path.is_file());
        assert!(progress_events
            .iter()
            .any(|p| p.status == DownloadStatus::Extracting && p.message == VIDEO_OPTIMIZE_MSG));

        if let Ok(probe) = StdCommand::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name,width,height,r_frame_rate,avg_frame_rate,pix_fmt",
                "-of",
                "default=noprint_wrappers=1:nokey=0",
            ])
            .arg(&output_path)
            .output()
        {
            if probe.status.success() {
                let text = String::from_utf8_lossy(&probe.stdout);
                let parsed = parse_ffprobe_output(&text).expect("parse ffprobe output");
                assert_eq!(parsed.codec_name, "h264");
                assert_eq!(parsed.width, Some(320));
                assert_eq!(parsed.height, 180);
                assert_eq!(parsed.pix_fmt.as_deref(), Some("yuv420p"));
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

    #[tokio::test]
    async fn download_stream_to_file_rejects_200_ok_when_range_requested() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server_task = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let body = b"PK\x03\x04full-zip-archive-body";
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream.write_all(body).await;
            }
        });

        let dir = tempdir().expect("tempdir");
        let dest = dir.path().join("video_raw.mp4.tmp");
        let url = format!("http://{addr}/archive.zip");
        let mut progress = |_p: DownloadProgress| {};
        let cancel = RouteCancelToken::new();
        let res = download_stream_to_file(
            &url,
            Some((10, 20)),
            Some(11),
            &dest,
            "zip-range-test",
            55.0,
            &cancel,
            &mut progress,
        )
        .await;
        server_task.abort();

        assert!(matches!(res, Err(VelowayError::InvalidRoute(_))));
        assert!(!dest.exists());
    }

    #[test]
    fn cleanup_stale_temp_files_removes_only_temp_artifacts() {
        let dir = tempdir().expect("tempdir");
        let routes_dir = dir.path().join("routes");
        let route_dir = routes_dir.join("sample-route");
        let tools_dir = tools_dir_for_routes(&routes_dir);
        std::fs::create_dir_all(&route_dir).expect("mkdir route");
        std::fs::create_dir_all(&tools_dir).expect("mkdir tools");

        let stale_files = [
            route_dir.join("video_raw.mp4"),
            route_dir.join("video_raw.mp4.tmp"),
            route_dir.join("video_raw.mp4.tmp.part"),
            route_dir.join("video_60fps.tmp.mp4"),
            route_dir.join("archive.zip.tmp"),
            tools_dir.join("yt-dlp.tmp"),
            tools_dir.join("ffmpeg.zip.tmp"),
        ];
        for path in &stale_files {
            std::fs::write(path, b"stale").expect("write stale");
        }
        let keep_files = [
            route_dir.join("route.json"),
            route_dir.join("video.mp4"),
            route_dir.join("video_60fps.mp4"),
            tools_dir.join("yt-dlp"),
        ];
        for path in &keep_files {
            std::fs::write(path, b"keep").expect("write keep");
        }

        cleanup_stale_temp_files(&routes_dir);

        for path in &stale_files {
            assert!(!path.exists());
        }
        for path in &keep_files {
            assert!(path.exists());
        }
    }

    #[tokio::test]
    async fn cancel_route_video_download_aborts_active_stream_and_cleans_temp_files() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server_task = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let total_len = 1024 * 1024;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {total_len}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(header.as_bytes()).await;
                let chunk = vec![0x42u8; 4096];
                for _ in 0..256 {
                    if stream.write_all(&chunk).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
        });

        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let route_id = "cancel-stream-route";
        let manifest = sample_manifest(route_id, format!("http://{addr}/slow.mp4"));
        library.save_manifest(&manifest).expect("save manifest");

        let lib_for_task = library.clone();
        let dl_handle = tokio::spawn(async move {
            cache_and_optimize_route_video(&lib_for_task, route_id, |_| {}).await
        });

        tokio::time::sleep(Duration::from_millis(80)).await;
        cancel_route_video_download(route_id);

        let res = dl_handle.await.expect("join download task");
        server_task.abort();

        let err = res.expect_err("cancelled download must return Err");
        assert!(err.to_string().contains("Téléchargement annulé."));

        let route_dir = library.route_dir(route_id);
        assert!(!route_dir.join(VIDEO_RAW_TMP_FILENAME).exists());
        assert!(!route_dir.join(VIDEO_RAW_FILENAME).exists());
        assert!(!route_dir.join(VIDEO_60FPS_TMP_FILENAME).exists());
        assert!(!route_dir.join(VIDEO_60FPS_FILENAME).exists());
        assert!(!route_dir.join(VIDEO_LOCAL_FILENAME).exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_route_video_download_terminates_active_child_and_cleans_temp_files() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let mock_ytdlp = write_mock_script(
            &mock_bin_dir,
            "yt-dlp",
            "#!/bin/sh\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-o\" ]; then\n    out=\"$2\"\n    shift 2\n    continue\n  fi\n  shift\ndone\nprintf 'partial' > \"${out}.part\"\necho \"[download]  10.0% of 100.00MiB at 1.00MiB/s\"\nsleep 15\n",
        );

        let library = RouteLibrary::new(dir.path().join("routes"));
        let route_id = "cancel-child-route";
        let manifest = sample_manifest(route_id, "youtube://X9pjATWhGas".to_string());
        library.save_manifest(&manifest).expect("save manifest");

        let lib_for_task = library.clone();
        let dl_handle = tokio::spawn(async move {
            cache_and_optimize_route_video_with_tools(
                &lib_for_task,
                route_id,
                ToolOverrides {
                    ytdlp: Some(mock_ytdlp),
                    ffmpeg: None,
                    ffprobe: None,
                },
                |_| {},
            )
            .await
        });

        tokio::time::sleep(Duration::from_millis(120)).await;
        cancel_route_video_download(route_id);

        let res = tokio::time::timeout(Duration::from_secs(3), dl_handle)
            .await
            .expect("cancel must finish promptly")
            .expect("join child task");

        let err = res.expect_err("cancelled child download must return Err");
        assert!(err.to_string().contains("Téléchargement annulé."));

        let route_dir = library.route_dir(route_id);
        assert!(!route_dir.join(VIDEO_RAW_TMP_FILENAME).exists());
        assert!(!route_dir
            .join(format!("{VIDEO_RAW_TMP_FILENAME}.part"))
            .exists());
        assert!(!route_dir.join(VIDEO_RAW_FILENAME).exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_route_video_download_kills_unix_process_group_descendants() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");
        let child_pid_file = dir.path().join("grandchild.pid");

        let mock_ytdlp = write_mock_script(
            &mock_bin_dir,
            "yt-dlp",
            &format!(
                "#!/bin/sh\nsleep 30 &\necho $! > \"{}\"\necho \"[download]  10.0% of 100.00MiB at 1.00MiB/s\"\nwait\n",
                child_pid_file.display()
            ),
        );

        let library = RouteLibrary::new(dir.path().join("routes"));
        let route_id = "cancel-pgroup-route";
        let manifest = sample_manifest(route_id, "youtube://X9pjATWhGas".to_string());
        library.save_manifest(&manifest).expect("save manifest");

        let lib_for_task = library.clone();
        let dl_handle = tokio::spawn(async move {
            cache_and_optimize_route_video_with_tools(
                &lib_for_task,
                route_id,
                ToolOverrides {
                    ytdlp: Some(mock_ytdlp),
                    ffmpeg: None,
                    ffprobe: None,
                },
                |_| {},
            )
            .await
        });

        let mut grandchild_pid: Option<String> = None;
        for _ in 0..40 {
            if let Ok(content) = std::fs::read_to_string(&child_pid_file) {
                let trimmed = content.trim().to_string();
                if !trimmed.is_empty() {
                    grandchild_pid = Some(trimmed);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let grandchild_pid = grandchild_pid.expect("grandchild pid written");

        cancel_route_video_download(route_id);

        let res = tokio::time::timeout(Duration::from_secs(3), dl_handle)
            .await
            .expect("cancel must finish promptly")
            .expect("join task");
        assert!(res.is_err());

        let mut alive = true;
        for _ in 0..20 {
            let status = StdCommand::new("kill")
                .args(["-0", &grandchild_pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("probe grandchild");
            if !status.success() {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!alive, "grandchild process {grandchild_pid} must be killed");
    }

    #[tokio::test]
    async fn cancel_then_immediate_retry_gets_fresh_token_and_succeeds() {
        let route_id = "retry-fresh-token-route";
        let guard_one = begin_route_operation(route_id);
        cancel_route_video_download(route_id);
        assert!(guard_one.is_cancelled());

        let guard_two = begin_route_operation(route_id);
        assert!(!guard_two.is_cancelled());
        drop(guard_one);
        assert!(!guard_two.is_cancelled());

        cancel_route_video_download(route_id);
        assert!(guard_two.is_cancelled());
        drop(guard_two);

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let request_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let request_count_srv = Arc::clone(&request_count);
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let idx = request_count_srv.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf).await;
                    if idx == 0 {
                        let header = "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(header.as_bytes()).await;
                        let chunk = vec![0x11u8; 4096];
                        for _ in 0..256 {
                            if stream.write_all(&chunk).await.is_err() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(25)).await;
                        }
                    } else {
                        let body = b"retry-downloaded-mp4-payload";
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                    }
                });
            }
        });

        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let manifest = sample_manifest(route_id, format!("http://{addr}/video.mp4"));
        library.save_manifest(&manifest).expect("save manifest");

        let lib_one = library.clone();
        let first_handle = tokio::spawn(async move {
            cache_and_optimize_route_video_with_tools(
                &lib_one,
                route_id,
                ToolOverrides {
                    ytdlp: None,
                    ffmpeg: Some(PathBuf::from("/nonexistent-veloway-ffmpeg")),
                    ffprobe: None,
                },
                |_| {},
            )
            .await
        });

        tokio::time::sleep(Duration::from_millis(80)).await;
        cancel_route_video_download(route_id);

        let lib_two = library.clone();
        let retry_handle = tokio::spawn(async move {
            cache_and_optimize_route_video_with_tools(
                &lib_two,
                route_id,
                ToolOverrides {
                    ytdlp: None,
                    ffmpeg: Some(PathBuf::from("/nonexistent-veloway-ffmpeg")),
                    ffprobe: None,
                },
                |_| {},
            )
            .await
        });

        let first_res = first_handle.await.expect("join first");
        let retry_res = retry_handle.await.expect("join retry");
        server_task.abort();

        assert!(first_res.is_err());
        let updated = retry_res.expect("retry must succeed with fresh token");
        assert_eq!(updated.video_file.as_deref(), Some(VIDEO_LOCAL_FILENAME));
        assert_eq!(
            std::fs::read(library.route_dir(route_id).join(VIDEO_LOCAL_FILENAME))
                .expect("read local video"),
            b"retry-downloaded-mp4-payload"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn transcode_failure_preserves_downloaded_video_as_local_mp4() {
        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let mock_ytdlp = write_mock_script(
            &mock_bin_dir,
            "yt-dlp",
            "#!/bin/sh\nset -e\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-o\" ]; then\n    out=\"$2\"\n    shift 2\n    continue\n  fi\n  shift\ndone\nprintf 'raw-downloaded-video-bytes' > \"$out\"\n",
        );

        let mock_ffmpeg_fail = write_mock_script(
            &mock_bin_dir,
            "ffmpeg",
            "#!/bin/sh\nif [ \"$1\" = \"-version\" ]; then\n  echo \"ffmpeg version mock\"\n  exit 0\nfi\necho \"simulated encoder failure\" >&2\nexit 1\n",
        );

        let library = RouteLibrary::new(dir.path().join("routes"));
        let route_id = "transcode-fallback-route";
        let manifest = sample_manifest(route_id, "youtube://X9pjATWhGas".to_string());
        library.save_manifest(&manifest).expect("save manifest");

        let mut progress_events = Vec::new();
        let updated = cache_and_optimize_route_video_with_tools(
            &library,
            route_id,
            ToolOverrides {
                ytdlp: Some(mock_ytdlp),
                ffmpeg: Some(mock_ffmpeg_fail.clone()),
                ffprobe: None,
            },
            |p| progress_events.push(p),
        )
        .await
        .expect("transcode failure must fall back to video.mp4");

        let route_dir = library.route_dir(route_id);
        assert_eq!(updated.video_file.as_deref(), Some(VIDEO_LOCAL_FILENAME));
        assert_eq!(
            std::fs::read(route_dir.join(VIDEO_LOCAL_FILENAME)).expect("read fallback video.mp4"),
            b"raw-downloaded-video-bytes"
        );
        assert!(!route_dir.join(VIDEO_RAW_FILENAME).exists());
        assert!(!route_dir.join(VIDEO_60FPS_TMP_FILENAME).exists());
        assert!(!route_dir.join(VIDEO_60FPS_FILENAME).exists());
        assert_eq!(
            progress_events.last().map(|p| p.status),
            Some(DownloadStatus::Ready)
        );
        assert_eq!(
            progress_events.last().map(|p| p.message.as_str()),
            Some("Vidéo locale prête")
        );

        let kept = cache_and_optimize_route_video_with_tools(
            &library,
            route_id,
            ToolOverrides {
                ytdlp: None,
                ffmpeg: Some(mock_ffmpeg_fail),
                ffprobe: None,
            },
            |_| {},
        )
        .await
        .expect("re-optimizing existing video.mp4 must preserve it on ffmpeg failure");
        assert_eq!(kept.video_file.as_deref(), Some(VIDEO_LOCAL_FILENAME));
        assert_eq!(
            std::fs::read(route_dir.join(VIDEO_LOCAL_FILENAME)).expect("read kept video.mp4"),
            b"raw-downloaded-video-bytes"
        );
    }

    #[test]
    fn route_needs_local_preparation_and_priority_ordering_work() {
        use crate::zip_stream::{save_zip_stream_config, ZipStreamConfig};

        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));

        let mut sv = sample_manifest("sv-route", "https://example.com/a.mp4".to_string());
        sv.visual_mode = VisualMode::StreetView;
        assert!(!route_needs_local_preparation(&library, &sv));

        let mut ready = sample_manifest("ready-route", "https://example.com/a.mp4".to_string());
        let ready_dir = library.route_dir("ready-route");
        std::fs::create_dir_all(&ready_dir).expect("mkdir ready");
        std::fs::write(ready_dir.join(VIDEO_60FPS_FILENAME), b"ok").expect("write ready");
        ready.video_file = Some(VIDEO_60FPS_FILENAME.to_string());
        assert!(!route_needs_local_preparation(&library, &ready));

        let mut missing_60fps =
            sample_manifest("missing-60fps", "https://example.com/a.mp4".to_string());
        missing_60fps.video_file = Some(VIDEO_60FPS_FILENAME.to_string());
        assert!(route_needs_local_preparation(&library, &missing_60fps));

        let remote_http = sample_manifest("http-route", "http://127.0.0.1/a.mp4".to_string());
        assert!(route_needs_local_preparation(&library, &remote_http));

        let remote_yt = sample_manifest("yt-route", "youtube://X9pjATWhGas".to_string());
        assert!(route_needs_local_preparation(&library, &remote_yt));

        let mut zip_route = sample_manifest("zip-route", "zipstream://local".to_string());
        assert!(!route_needs_local_preparation(&library, &zip_route));
        save_zip_stream_config(
            &library.route_dir("zip-route"),
            &ZipStreamConfig {
                zip_url: "https://example.com/archive.zip".to_string(),
                offset: 0,
                length: 100,
            },
        )
        .expect("save zip cfg");
        assert!(route_needs_local_preparation(&library, &zip_route));
        zip_route.video_url = None;
        assert!(route_needs_local_preparation(&library, &zip_route));

        let mut local_unopt = sample_manifest("local-unopt", String::new());
        local_unopt.video_url = None;
        let unopt_dir = library.route_dir("local-unopt");
        std::fs::create_dir_all(&unopt_dir).expect("mkdir unopt");
        std::fs::write(unopt_dir.join(VIDEO_LOCAL_FILENAME), b"raw").expect("write raw");
        local_unopt.video_file = Some(VIDEO_LOCAL_FILENAME.to_string());
        assert!(route_needs_local_preparation(&library, &local_unopt));

        let mut no_source = sample_manifest("no-source", String::new());
        no_source.video_url = None;
        assert!(!route_needs_local_preparation(&library, &no_source));

        let make = |id: &str, country: &str, distance_m: f64| {
            let mut m = sample_manifest(id, "https://example.com/v.mp4".to_string());
            m.country = country.to_string();
            m.distance_m = distance_m;
            m
        };
        let mut list = vec![
            make("it-short", "Italy", 500.0),
            make("fr-b", "France", 1200.0),
            make("fr-a", "FR", 1200.0),
            make("fr-short", "france", 600.0),
            make("fav-it-long", "Italy", 9000.0),
            make("fav-fr-long", "fr", 8000.0),
            make("es-long", "Spain", 3000.0),
        ];
        let mut favorites = HashSet::new();
        favorites.insert("fav-it-long".to_string());
        favorites.insert("fav-fr-long".to_string());

        sort_pending_preload_routes(&mut list, &favorites);
        let ordered_ids: Vec<&str> = list.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ordered_ids,
            vec![
                "fav-fr-long",
                "fav-it-long",
                "fr-short",
                "fr-a",
                "fr-b",
                "it-short",
                "es-long",
            ]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn video_preloader_prepares_routes_sequentially_skips_ready_and_failed() {
        use std::sync::atomic::AtomicUsize;

        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let mock_ffprobe = write_mock_script(
            &mock_bin_dir,
            "ffprobe",
            "#!/bin/sh\necho \"codec_name=h264\"\necho \"width=1920\"\necho \"height=1080\"\necho \"r_frame_rate=60/1\"\necho \"avg_frame_rate=60/1\"\necho \"pix_fmt=yuv420p\"\n",
        );
        let mock_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg",
            "#!/bin/sh\nset -e\nif [ \"$1\" = \"-version\" ]; then\n  echo \"ffmpeg version mock\"\n  exit 0\nfi\nsrc=\"\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-i\" ]; then\n    src=\"$2\"\n    shift 2\n    continue\n  fi\n  out=\"$1\"\n  shift\ndone\ncp \"$src\" \"$out\"\n",
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let fail_hits = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let fail_hits_srv = Arc::clone(&fail_hits);
        let in_flight_srv = Arc::clone(&in_flight);
        let max_in_flight_srv = Arc::clone(&max_in_flight);

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let fail_hits_req = Arc::clone(&fail_hits_srv);
                let in_flight_req = Arc::clone(&in_flight_srv);
                let max_in_flight_req = Arc::clone(&max_in_flight_srv);
                tokio::spawn(async move {
                    let current = in_flight_req.fetch_add(1, Ordering::SeqCst) + 1;
                    max_in_flight_req.fetch_max(current, Ordering::SeqCst);
                    let mut buf = [0u8; 1024];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    if req.contains("/404.mp4") {
                        fail_hits_req.fetch_add(1, Ordering::SeqCst);
                        let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes()).await;
                    } else {
                        let body = b"mock-preloaded-mp4-data";
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                    }
                    in_flight_req.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });

        let library = RouteLibrary::new(dir.path().join("routes"));

        let mut already_ready = sample_manifest("already-ready", format!("http://{addr}/ok.mp4"));
        let already_dir = library.route_dir("already-ready");
        std::fs::create_dir_all(&already_dir).expect("mkdir already");
        std::fs::write(already_dir.join(VIDEO_60FPS_FILENAME), b"pre-existing")
            .expect("write pre-existing");
        already_ready.video_file = Some(VIDEO_60FPS_FILENAME.to_string());
        library
            .save_manifest(&already_ready)
            .expect("save already-ready");

        let mut streetview = sample_manifest("streetview-only", format!("http://{addr}/ok.mp4"));
        streetview.visual_mode = VisualMode::StreetView;
        library.save_manifest(&streetview).expect("save streetview");

        let make = |id: &str, country: &str, distance_m: f64, path: &str| {
            let mut m = sample_manifest(id, format!("http://{addr}/{path}"));
            m.country = country.to_string();
            m.distance_m = distance_m;
            m
        };
        library
            .save_manifest(&make("fail-route", "France", 100.0, "404.mp4"))
            .expect("save fail");
        library
            .save_manifest(&make("fav-italy-long", "Italy", 5000.0, "ok1.mp4"))
            .expect("save fav");
        library
            .save_manifest(&make("fr-short", "France", 800.0, "ok2.mp4"))
            .expect("save fr-short");
        library
            .save_manifest(&make("fr-long", "France", 2500.0, "ok3.mp4"))
            .expect("save fr-long");
        library
            .save_manifest(&make("es-short", "Spain", 300.0, "ok4.mp4"))
            .expect("save es-short");

        let favorites: HashSet<String> = ["fav-italy-long".to_string()].into_iter().collect();
        let progress_events = Arc::new(StdMutex::new(Vec::<DownloadProgress>::new()));
        let ready_routes = Arc::new(StdMutex::new(Vec::<String>::new()));

        let preloader = VideoPreloader::new();
        let lib_cb = library.clone();
        let fav_cb = favorites.clone();
        let progress_cb = Arc::clone(&progress_events);
        let ready_cb = Arc::clone(&ready_routes);
        let loop_handle = preloader.spawn_loop_with_tools(
            move || lib_cb.clone(),
            move || fav_cb.clone(),
            move |p| {
                progress_cb
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(p);
            },
            move |id| {
                ready_cb.lock().unwrap_or_else(|e| e.into_inner()).push(id);
            },
            ToolOverrides {
                ytdlp: None,
                ffmpeg: Some(mock_ffmpeg),
                ffprobe: Some(mock_ffprobe),
            },
        );

        let done = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let count = ready_routes.lock().unwrap_or_else(|e| e.into_inner()).len();
                if count >= 4 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(done.is_ok(), "all 4 valid routes must finish preloading");

        tokio::time::sleep(Duration::from_millis(100)).await;
        preloader.shutdown();
        tokio::time::timeout(Duration::from_secs(2), loop_handle)
            .await
            .expect("preloader loop must exit on shutdown")
            .expect("join preloader");
        server_task.abort();

        let ready = ready_routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        assert_eq!(
            ready,
            vec!["fav-italy-long", "fr-short", "fr-long", "es-short"]
        );
        assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);
        assert_eq!(fail_hits.load(Ordering::SeqCst), 1);

        for id in &ready {
            let loaded = library.load_manifest(id).expect("load prepared manifest");
            assert_eq!(loaded.video_file.as_deref(), Some(VIDEO_60FPS_FILENAME));
            assert!(library.route_dir(id).join(VIDEO_60FPS_FILENAME).is_file());
        }

        let events = progress_events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        assert!(!events.iter().any(|e| e.status == DownloadStatus::Error));
        assert!(events
            .iter()
            .any(|e| e.catalog_id == "fail-route" && e.status == DownloadStatus::Cancelled));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn video_preloader_preempts_for_foreground_and_ride_then_resumes() {
        use std::sync::atomic::AtomicUsize;

        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let mock_ffprobe = write_mock_script(
            &mock_bin_dir,
            "ffprobe",
            "#!/bin/sh\necho \"codec_name=h264\"\necho \"width=1920\"\necho \"height=1080\"\necho \"r_frame_rate=60/1\"\necho \"avg_frame_rate=60/1\"\necho \"pix_fmt=yuv420p\"\n",
        );
        let mock_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg",
            "#!/bin/sh\nset -e\nif [ \"$1\" = \"-version\" ]; then\n  echo \"ffmpeg version mock\"\n  exit 0\nfi\nsrc=\"\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-i\" ]; then\n    src=\"$2\"\n    shift 2\n    continue\n  fi\n  out=\"$1\"\n  shift\ndone\ncp \"$src\" \"$out\"\n",
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let bg_hits = Arc::new(AtomicUsize::new(0));
        let ride_hits = Arc::new(AtomicUsize::new(0));
        let bg_hits_srv = Arc::clone(&bg_hits);
        let ride_hits_srv = Arc::clone(&ride_hits);

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let bg_hits_req = Arc::clone(&bg_hits_srv);
                let ride_hits_req = Arc::clone(&ride_hits_srv);
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let slow = if req.contains("/bg-slow.mp4") {
                        bg_hits_req.fetch_add(1, Ordering::SeqCst) == 0
                    } else if req.contains("/ride-slow.mp4") {
                        ride_hits_req.fetch_add(1, Ordering::SeqCst) == 0
                    } else {
                        false
                    };
                    if slow {
                        let header = "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(header.as_bytes()).await;
                        let chunk = vec![0x33u8; 4096];
                        for _ in 0..256 {
                            if stream.write_all(&chunk).await.is_err() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                    } else {
                        let body = b"fast-mp4-bytes";
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                    }
                });
            }
        });

        let library = RouteLibrary::new(dir.path().join("routes"));
        let mut bg_manifest = sample_manifest("bg-slow", format!("http://{addr}/bg-slow.mp4"));
        bg_manifest.distance_m = 500.0;
        library.save_manifest(&bg_manifest).expect("save bg");

        let mut fg_manifest = sample_manifest("fg-fast", format!("http://{addr}/fg-fast.mp4"));
        fg_manifest.country = "Italy".to_string();
        fg_manifest.distance_m = 5000.0;
        library.save_manifest(&fg_manifest).expect("save fg");

        let progress_events = Arc::new(StdMutex::new(Vec::<DownloadProgress>::new()));
        let ready_routes = Arc::new(StdMutex::new(Vec::<String>::new()));

        let overrides = ToolOverrides {
            ytdlp: None,
            ffmpeg: Some(mock_ffmpeg),
            ffprobe: Some(mock_ffprobe),
        };
        let preloader = VideoPreloader::new().with_resume_grace(Duration::from_millis(20));
        let lib_cb = library.clone();
        let progress_cb = Arc::clone(&progress_events);
        let ready_cb = Arc::clone(&ready_routes);
        let loop_handle = preloader.spawn_loop_with_tools(
            move || lib_cb.clone(),
            HashSet::new,
            move |p| {
                progress_cb
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(p);
            },
            move |id| {
                ready_cb.lock().unwrap_or_else(|e| e.into_inner()).push(id);
            },
            overrides.clone(),
        );

        tokio::time::timeout(Duration::from_secs(3), async {
            while bg_hits.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("bg-slow must start");

        let fg_guard = preloader.begin_foreground("fg-fast").await;
        let fg_cancel = begin_route_operation("fg-fast");
        let fg_token = fg_cancel.token();
        let fg_updated = cache_and_optimize_route_video_with_tools_and_cancel(
            &library,
            "fg-fast",
            overrides,
            &fg_token,
            |_| {},
        )
        .await
        .expect("foreground route must succeed");
        assert_eq!(fg_updated.video_file.as_deref(), Some(VIDEO_60FPS_FILENAME));
        drop(fg_cancel);

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let cancelled = progress_events
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .any(|p| p.catalog_id == "bg-slow" && p.status == DownloadStatus::Cancelled);
                if cancelled {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("bg-slow must emit cancelled on preemption");

        drop(fg_guard);

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let ready = ready_routes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .any(|id| id == "bg-slow");
                if ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("bg-slow must resume and complete after foreground");
        assert_eq!(bg_hits.load(Ordering::SeqCst), 2);
        assert!(library
            .route_dir("bg-slow")
            .join(VIDEO_60FPS_FILENAME)
            .is_file());

        let ride_manifest = sample_manifest("ride-slow", format!("http://{addr}/ride-slow.mp4"));
        library.save_manifest(&ride_manifest).expect("save ride");
        preloader.trigger_scan();

        tokio::time::timeout(Duration::from_secs(3), async {
            while ride_hits.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("ride-slow must start");

        preloader.set_ride_active(true).await;

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let cancelled = progress_events
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .any(|p| p.catalog_id == "ride-slow" && p.status == DownloadStatus::Cancelled);
                if cancelled {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("ride-slow must be preempted when ride starts");
        assert!(!library
            .route_dir("ride-slow")
            .join(VIDEO_60FPS_FILENAME)
            .is_file());

        preloader.set_ride_active(false).await;

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let ready = ready_routes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .any(|id| id == "ride-slow");
                if ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("ride-slow must resume and complete after ride ends");
        assert_eq!(ride_hits.load(Ordering::SeqCst), 2);

        preloader.shutdown();
        tokio::time::timeout(Duration::from_secs(2), loop_handle)
            .await
            .expect("preloader shutdown")
            .expect("join preloader");
        server_task.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn video_preloader_keeps_same_route_foreground_and_cancels_on_delete() {
        use std::sync::atomic::AtomicUsize;

        let dir = tempdir().expect("tempdir");
        let mock_bin_dir = dir.path().join("mock-bin");
        std::fs::create_dir_all(&mock_bin_dir).expect("mkdir mock bin");

        let mock_ffprobe = write_mock_script(
            &mock_bin_dir,
            "ffprobe",
            "#!/bin/sh\necho \"codec_name=h264\"\necho \"width=1920\"\necho \"height=1080\"\necho \"r_frame_rate=60/1\"\necho \"avg_frame_rate=60/1\"\necho \"pix_fmt=yuv420p\"\n",
        );
        let mock_ffmpeg = write_mock_script(
            &mock_bin_dir,
            "ffmpeg",
            "#!/bin/sh\nset -e\nif [ \"$1\" = \"-version\" ]; then\n  echo \"ffmpeg version mock\"\n  exit 0\nfi\nsrc=\"\"\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = \"-i\" ]; then\n    src=\"$2\"\n    shift 2\n    continue\n  fi\n  out=\"$1\"\n  shift\ndone\ncp \"$src\" \"$out\"\n",
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let same_hits = Arc::new(AtomicUsize::new(0));
        let del_hits = Arc::new(AtomicUsize::new(0));
        let same_hits_srv = Arc::clone(&same_hits);
        let del_hits_srv = Arc::clone(&del_hits);

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let same_hits_req = Arc::clone(&same_hits_srv);
                let del_hits_req = Arc::clone(&del_hits_srv);
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.contains("/same.mp4") {
                        same_hits_req.fetch_add(1, Ordering::SeqCst);
                        let body = b"same-route-mp4-data";
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        let _ = stream.write_all(body).await;
                    } else {
                        del_hits_req.fetch_add(1, Ordering::SeqCst);
                        let header = "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(header.as_bytes()).await;
                        let chunk = vec![0x55u8; 4096];
                        for _ in 0..256 {
                            if stream.write_all(&chunk).await.is_err() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                    }
                });
            }
        });

        let library = RouteLibrary::new(dir.path().join("routes"));
        let same_manifest = sample_manifest("same-route", format!("http://{addr}/same.mp4"));
        library.save_manifest(&same_manifest).expect("save same");

        let overrides = ToolOverrides {
            ytdlp: None,
            ffmpeg: Some(mock_ffmpeg),
            ffprobe: Some(mock_ffprobe),
        };
        let preloader = VideoPreloader::new().with_resume_grace(Duration::ZERO);
        let lib_cb = library.clone();
        let loop_handle = preloader.spawn_loop_with_tools(
            move || lib_cb.clone(),
            HashSet::new,
            |_| {},
            |_| {},
            overrides.clone(),
        );

        tokio::time::timeout(Duration::from_secs(3), async {
            while same_hits.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("same-route must start");

        let fg_guard = preloader.begin_foreground("same-route").await;
        let fg_cancel = begin_route_operation("same-route");
        let fg_token = fg_cancel.token();
        let fg_res = cache_and_optimize_route_video_with_tools_and_cancel(
            &library,
            "same-route",
            overrides,
            &fg_token,
            |_| {},
        )
        .await
        .expect("same-route foreground must reuse background completion");
        assert_eq!(fg_res.video_file.as_deref(), Some(VIDEO_60FPS_FILENAME));
        assert_eq!(same_hits.load(Ordering::SeqCst), 1);
        drop(fg_cancel);
        drop(fg_guard);

        let del_manifest = sample_manifest("del-route", format!("http://{addr}/del.mp4"));
        library.save_manifest(&del_manifest).expect("save del");
        preloader.trigger_scan();

        tokio::time::timeout(Duration::from_secs(3), async {
            while del_hits.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("del-route must start");

        preloader
            .notify_route_deleted("del-route")
            .await
            .expect("notify route deleted");
        library
            .delete_route("del-route")
            .expect("delete route after cancel");
        assert!(!library.route_dir("del-route").exists());

        preloader.shutdown();
        tokio::time::timeout(Duration::from_secs(2), loop_handle)
            .await
            .expect("preloader shutdown")
            .expect("join preloader");
        server_task.abort();
    }

    #[tokio::test]
    async fn video_preloader_cross_platform_http_preload_and_backoff_work() {
        use std::sync::atomic::AtomicUsize;

        assert!(is_storage_full_error(&VelowayError::Io(
            std::io::Error::from(std::io::ErrorKind::StorageFull),
        )));
        assert!(is_storage_full_error(&VelowayError::Io(
            std::io::Error::from_raw_os_error(28),
        )));
        assert!(is_storage_full_error(&VelowayError::Io(
            std::io::Error::from_raw_os_error(112),
        )));
        assert!(is_storage_full_error(&VelowayError::Io(
            std::io::Error::from_raw_os_error(39),
        )));
        assert!(!is_storage_full_error(&VelowayError::Io(
            std::io::Error::from(std::io::ErrorKind::NotFound),
        )));
        assert!(!is_storage_full_error(&VelowayError::InvalidRoute(
            "no space".to_string(),
        )));

        assert!(!is_relevant_route_watch_event(
            false,
            &[PathBuf::from("/routes/a/route.json")],
        ));
        assert!(!is_relevant_route_watch_event(
            true,
            &[PathBuf::from("/routes/a/video_raw.mp4.tmp")],
        ));
        assert!(!is_relevant_route_watch_event(
            true,
            &[PathBuf::from("/routes/a/video_60fps.tmp.mp4")],
        ));
        assert!(!is_relevant_route_watch_event(
            true,
            &[PathBuf::from("/routes/a/video.mp4")],
        ));
        assert!(!is_relevant_route_watch_event(
            true,
            &[PathBuf::from("/routes/a/video.MP4")],
        ));
        assert!(!is_relevant_route_watch_event(
            true,
            &[PathBuf::from("/routes/a/clip.part")],
        ));
        assert!(!is_relevant_route_watch_event(
            true,
            &[PathBuf::from("/routes/a/clip.mkv")],
        ));
        assert!(!is_relevant_route_watch_event(
            true,
            &[PathBuf::from("/routes/a/clip.webm")],
        ));
        assert!(!is_relevant_route_watch_event(
            true,
            &[PathBuf::from("/routes/a/clip.ytdl")],
        ));
        assert!(is_relevant_route_watch_event(
            true,
            &[PathBuf::from("/routes/a/route.json")],
        ));
        assert!(is_relevant_route_watch_event(
            true,
            &[
                PathBuf::from("/routes/a/video.mp4"),
                PathBuf::from("/routes/a/route.json"),
            ],
        ));
        assert!(is_relevant_route_watch_event(true, &[]));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let flaky_hits = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let flaky_hits_srv = Arc::clone(&flaky_hits);
        let in_flight_srv = Arc::clone(&in_flight);
        let max_in_flight_srv = Arc::clone(&max_in_flight);

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let flaky_hits_req = Arc::clone(&flaky_hits_srv);
                let in_flight_req = Arc::clone(&in_flight_srv);
                let max_in_flight_req = Arc::clone(&max_in_flight_srv);
                tokio::spawn(async move {
                    let current = in_flight_req.fetch_add(1, Ordering::SeqCst) + 1;
                    max_in_flight_req.fetch_max(current, Ordering::SeqCst);
                    let mut buf = [0u8; 1024];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    if req.contains("/flaky.mp4") {
                        let attempt = flaky_hits_req.fetch_add(1, Ordering::SeqCst);
                        if attempt == 0 {
                            let resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(resp.as_bytes()).await;
                        } else {
                            let body = b"flaky-recovered-mp4";
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(header.as_bytes()).await;
                            let _ = stream.write_all(body).await;
                        }
                    } else {
                        let body = b"cross-platform-ok-mp4";
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                    }
                    in_flight_req.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });

        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));

        let mut flaky_manifest = sample_manifest("flaky-route", format!("http://{addr}/flaky.mp4"));
        flaky_manifest.distance_m = 500.0;
        library.save_manifest(&flaky_manifest).expect("save flaky");

        let mut ok_manifest = sample_manifest("ok-route", format!("http://{addr}/ok.mp4"));
        ok_manifest.distance_m = 1000.0;
        library.save_manifest(&ok_manifest).expect("save ok");

        let ready_routes = Arc::new(StdMutex::new(Vec::<String>::new()));
        let ready_cb = Arc::clone(&ready_routes);

        let preloader = VideoPreloader::new()
            .with_resume_grace(Duration::ZERO)
            .with_backoff_schedule([
                Duration::from_millis(120),
                Duration::from_millis(240),
                Duration::from_millis(480),
            ]);
        let lib_cb = library.clone();
        let loop_handle = preloader.spawn_loop_with_tools(
            move || lib_cb.clone(),
            HashSet::new,
            |_| {},
            move |id| {
                ready_cb.lock().unwrap_or_else(|e| e.into_inner()).push(id);
            },
            ToolOverrides {
                ytdlp: None,
                ffmpeg: Some(PathBuf::from("/nonexistent-veloway-ffmpeg")),
                ffprobe: None,
            },
        );

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let done_ok = ready_routes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .any(|id| id == "ok-route");
                if done_ok && flaky_hits.load(Ordering::SeqCst) >= 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("ok-route must preload after transient flaky-route error");

        {
            let state = preloader
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let entry = state.backoff_by_route.get("flaky-route");
            assert!(
                entry.is_some_and(|e| e.attempts >= 1 && e.retry_at.is_some()),
                "transient error must schedule retry_at backoff rather than permanent skip"
            );
        }

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let done_flaky = ready_routes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .any(|id| id == "flaky-route");
                if done_flaky {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("flaky-route must retry after backoff and complete");

        assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);
        assert_eq!(flaky_hits.load(Ordering::SeqCst), 2);
        assert_eq!(
            std::fs::read(library.route_dir("ok-route").join(VIDEO_LOCAL_FILENAME))
                .expect("read ok video"),
            b"cross-platform-ok-mp4"
        );
        assert_eq!(
            std::fs::read(library.route_dir("flaky-route").join(VIDEO_LOCAL_FILENAME))
                .expect("read flaky video"),
            b"flaky-recovered-mp4"
        );

        preloader.cancel_route("cancel-backoff-route").await;
        {
            let state = preloader
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let entry = state
                .backoff_by_route
                .get("cancel-backoff-route")
                .expect("cancel backoff entry");
            assert!(entry.retry_at.is_some());
        }

        preloader.shutdown();
        tokio::time::timeout(Duration::from_secs(2), loop_handle)
            .await
            .expect("preloader shutdown")
            .expect("join preloader");
        server_task.abort();
    }

    #[tokio::test]
    async fn notify_route_deleted_returns_error_on_lock_timeout_and_resets_disk_full() {
        let preloader = VideoPreloader::new().with_delete_lock_timeout(Duration::from_millis(60));
        preloader
            .inner
            .disk_full_paused
            .store(true, Ordering::SeqCst);

        let locked_route = "locked-delete-route";
        let op_lock = route_operation_lock(locked_route);
        let op_guard = op_lock.lock().await;

        let err = preloader
            .notify_route_deleted(locked_route)
            .await
            .expect_err("must fail when operation lock is held");
        assert!(err
            .to_string()
            .contains("Préparation en cours pour ce parcours"));
        assert!(preloader.inner.disk_full_paused.load(Ordering::Acquire));

        drop(op_guard);
        preloader
            .notify_route_deleted(locked_route)
            .await
            .expect("must succeed once operation lock is released");
        assert!(!preloader.inner.disk_full_paused.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn mark_ride_active_sync_and_resume_grace_work() {
        let preloader = VideoPreloader::new().with_resume_grace(Duration::from_millis(120));
        let fg_guard = preloader.begin_foreground("grace-route").await;
        drop(fg_guard);
        {
            let state = preloader
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            assert!(state.last_foreground_ended.is_some());
        }

        let token = Arc::new(RouteCancelToken::new());
        {
            let mut state = preloader
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            state.active_bg = Some(ActiveBackgroundPreload {
                route_id: "bg-route".to_string(),
                route_key: "bg-route".to_string(),
                token: Arc::clone(&token),
                preempted: false,
                explicitly_cancelled: false,
            });
        }
        preloader.mark_ride_active_sync();
        assert!(preloader.inner.ride_active.load(Ordering::Acquire));
        assert!(token.is_cancelled());
        {
            let state = preloader
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            assert!(state.active_bg.as_ref().is_some_and(|bg| bg.preempted));
        }
        preloader.set_ride_inactive();
        assert!(!preloader.inner.ride_active.load(Ordering::Acquire));
    }
}
