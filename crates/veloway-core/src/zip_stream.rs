use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use flate2::read::DeflateDecoder;
use futures::stream::{Stream, TryStreamExt};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Mutex};

use crate::demo::generate_route_thumbnail_svg;
use crate::elevation::{assign_slope_weighted_video_times, compute_grades_and_gain};
use crate::route::{parse_gpx, slugify, RouteLibrary, RouteManifest};
use crate::types::{CatalogEntry, Difficulty, VisualMode};
use crate::{Result, VelowayError};

pub const ZIP_STREAM_CONFIG_FILE: &str = "zip_stream.json";
pub const MAX_OPEN_RANGE_CHUNK_BYTES: u64 = 8 * 1024 * 1024;
pub const CACHE_CHUNK_SIZE: u64 = 4 * 1024 * 1024;
pub const MAX_SERVED_SLICE: u64 = 4 * 1024 * 1024;
const MAX_CACHED_CHUNKS: usize = 6;
const MAX_NON_RANGE_FALLBACK_BYTES: u64 = 16 * 1024 * 1024;
const CHUNK_FETCH_MAX_RETRIES: usize = 2;
const CHUNK_FETCH_RETRY_BACKOFF: Duration = Duration::from_millis(250);
const EOCD_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const ZIP64_LOCATOR_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
const ZIP64_EOCD_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
const CD_HEADER_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const LOCAL_HEADER_SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];
const ZIP64_EXTRA_ID: u16 = 0x0001;
const EOCD_TAIL_WINDOW: u64 = 65_536;

pub type ByteStream = Pin<Box<dyn Stream<Item = std::io::Result<Vec<u8>>> + Send>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZipStreamConfig {
    pub zip_url: String,
    pub offset: u64,
    pub length: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipRangeResult {
    Partial { start: u64, end: u64, total: u64 },
    Unsatisfiable { total: u64 },
}

#[derive(Debug, Clone, Copy)]
pub struct ZipStreamSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub region: &'static str,
    pub country: &'static str,
    pub distance_m: f64,
    pub elevation_gain_m: f64,
    pub difficulty: Difficulty,
    pub zip_url: &'static str,
    pub page_url: &'static str,
    pub preview_url: &'static str,
    pub source_name: &'static str,
}

pub const BUILTIN_ZIP_STREAM_SPECS: [ZipStreamSpec; 1] = [ZipStreamSpec {
    id: "zipstream-fr-col-de-pennes",
    name: "Col de Pennes — Double ascension",
    region: "Drôme · Vercors",
    country: "France",
    distance_m: 46_200.0,
    elevation_gain_m: 1_177.0,
    difficulty: Difficulty::Montagne,
    zip_url: "https://cycling.vangestel.online/rlv/FR_Col_de_Pennes.zip",
    page_url: "https://cycling.vangestel.online/indoor/videos/france/col-de-pennes/",
    preview_url: "https://cycling.vangestel.online/img/col_de_pennes_tn.jpg",
    source_name: "Van Gestel RLV",
}];

pub fn find_zip_stream_spec(id: &str) -> Option<&'static ZipStreamSpec> {
    BUILTIN_ZIP_STREAM_SPECS
        .iter()
        .find(|spec| spec.id == id || slugify(spec.id) == id)
}

pub fn zip_stream_catalog_entries() -> Vec<CatalogEntry> {
    BUILTIN_ZIP_STREAM_SPECS
        .iter()
        .map(|spec| CatalogEntry {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            region: spec.region.to_string(),
            country: spec.country.to_string(),
            distance_m: spec.distance_m,
            elevation_gain_m: spec.elevation_gain_m,
            difficulty: spec.difficulty,
            codec: "H.264 Streaming".to_string(),
            size_label: "Streaming HD".to_string(),
            source_name: spec.source_name.to_string(),
            page_url: spec.page_url.to_string(),
            download_url: Some(spec.zip_url.to_string()),
            installed: false,
        })
        .collect()
}

pub fn load_zip_stream_config(route_dir: &Path) -> Option<ZipStreamConfig> {
    let path = route_dir.join(ZIP_STREAM_CONFIG_FILE);
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

pub fn save_zip_stream_config(route_dir: &Path, cfg: &ZipStreamConfig) -> Result<()> {
    fs::create_dir_all(route_dir)?;
    let path = route_dir.join(ZIP_STREAM_CONFIG_FILE);
    let bytes = serde_json::to_vec_pretty(cfg)?;
    fs::write(path, bytes)?;
    Ok(())
}

pub fn parse_zip_range_header(
    header_val: Option<&str>,
    total_len: u64,
    max_open_chunk: u64,
) -> ZipRangeResult {
    if total_len == 0 {
        return ZipRangeResult::Unsatisfiable { total: 0 };
    }
    let chunk_cap = max_open_chunk.max(1);
    let last_byte = total_len - 1;

    let Some(raw) = header_val else {
        let end = last_byte.min(chunk_cap.saturating_sub(1));
        return ZipRangeResult::Partial {
            start: 0,
            end,
            total: total_len,
        };
    };

    let trimmed = raw.trim();
    let Some(spec) = trimmed.strip_prefix("bytes=") else {
        return ZipRangeResult::Unsatisfiable { total: total_len };
    };
    let first_range = spec.split(',').next().unwrap_or("").trim();
    let Some((start_str, end_str)) = first_range.split_once('-') else {
        return ZipRangeResult::Unsatisfiable { total: total_len };
    };

    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        let Ok(suffix) = end_str.parse::<u64>() else {
            return ZipRangeResult::Unsatisfiable { total: total_len };
        };
        if suffix == 0 {
            return ZipRangeResult::Unsatisfiable { total: total_len };
        }
        let start = total_len.saturating_sub(suffix);
        let capped_end = start
            .saturating_add(chunk_cap.saturating_sub(1))
            .min(last_byte);
        return ZipRangeResult::Partial {
            start,
            end: capped_end,
            total: total_len,
        };
    }

    let Ok(start) = start_str.parse::<u64>() else {
        return ZipRangeResult::Unsatisfiable { total: total_len };
    };
    if start >= total_len {
        return ZipRangeResult::Unsatisfiable { total: total_len };
    }

    let end = if end_str.is_empty() {
        start
            .saturating_add(chunk_cap.saturating_sub(1))
            .min(last_byte)
    } else {
        let Ok(parsed_end) = end_str.parse::<u64>() else {
            return ZipRangeResult::Unsatisfiable { total: total_len };
        };
        if parsed_end < start {
            return ZipRangeResult::Unsatisfiable { total: total_len };
        }
        parsed_end
            .min(last_byte)
            .min(start.saturating_add(chunk_cap.saturating_sub(1)))
    };

    ZipRangeResult::Partial {
        start,
        end,
        total: total_len,
    }
}

fn shared_proxy_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent("Veloway/0.1 (indoor cycling simulator)")
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedRangeSlice {
    pub start: u64,
    pub end: u64,
    pub total: u64,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ChunkKey {
    url: String,
    base_offset: u64,
    chunk_idx: u64,
}

struct ChunkCacheInner {
    chunks: VecDeque<(ChunkKey, Arc<Vec<u8>>)>,
    in_flight: HashMap<ChunkKey, watch::Receiver<bool>>,
    content_lengths: HashMap<String, u64>,
}

pub struct RemoteChunkCache {
    inner: Mutex<ChunkCacheInner>,
    chunk_size: u64,
    max_chunks: usize,
}

impl Default for RemoteChunkCache {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteChunkCache {
    pub fn new() -> Self {
        Self::with_config(CACHE_CHUNK_SIZE, MAX_CACHED_CHUNKS)
    }

    pub fn with_config(chunk_size: u64, max_chunks: usize) -> Self {
        Self {
            inner: Mutex::new(ChunkCacheInner {
                chunks: VecDeque::new(),
                in_flight: HashMap::new(),
                content_lengths: HashMap::new(),
            }),
            chunk_size: chunk_size.max(1),
            max_chunks: max_chunks.max(1),
        }
    }

    pub async fn probe_content_length(&self, url: &str) -> Result<u64> {
        {
            let guard = self.inner.lock().await;
            if let Some(&len) = guard.content_lengths.get(url) {
                return Ok(len);
            }
        }
        let len = fetch_remote_zip_total_size(shared_proxy_client(), url).await?;
        let mut guard = self.inner.lock().await;
        guard.content_lengths.insert(url.to_string(), len);
        Ok(len)
    }

    async fn is_cached_or_in_flight(&self, key: &ChunkKey) -> bool {
        let guard = self.inner.lock().await;
        if guard.chunks.iter().any(|(k, _)| k == key) {
            return true;
        }
        guard
            .in_flight
            .get(key)
            .is_some_and(|rx| rx.has_changed().is_ok())
    }

    async fn get_or_fetch_chunk(
        self: &Arc<Self>,
        url: &str,
        base_offset: u64,
        total_len: u64,
        chunk_idx: u64,
    ) -> Result<Arc<Vec<u8>>> {
        let chunk_start = chunk_idx.saturating_mul(self.chunk_size);
        if chunk_start >= total_len {
            return Err(VelowayError::InvalidRoute(
                "Plage d'octets hors limites".to_string(),
            ));
        }
        let chunk_end = chunk_start
            .saturating_add(self.chunk_size.saturating_sub(1))
            .min(total_len - 1);
        let expected_chunk_len = chunk_end - chunk_start + 1;
        let key = ChunkKey {
            url: url.to_string(),
            base_offset,
            chunk_idx,
        };

        loop {
            let tx = {
                let mut guard = self.inner.lock().await;
                if let Some(pos) = guard.chunks.iter().position(|(k, _)| k == &key) {
                    if let Some((existing_key, data)) = guard.chunks.remove(pos) {
                        guard.chunks.push_back((existing_key, data.clone()));
                        return Ok(data);
                    }
                }
                if let Some(existing_rx) = guard.in_flight.get(&key) {
                    if existing_rx.has_changed().is_ok() {
                        let mut wait_rx = existing_rx.clone();
                        drop(guard);
                        let _ = wait_rx.wait_for(|&done| done).await;
                        continue;
                    }
                    guard.in_flight.remove(&key);
                }
                let (tx, rx) = watch::channel(false);
                guard.in_flight.insert(key.clone(), rx);
                tx
            };

            let abs_start = base_offset.saturating_add(chunk_start);
            let abs_end = base_offset.saturating_add(chunk_end);
            let fetched =
                fetch_remote_chunk_bytes(shared_proxy_client(), url, abs_start, abs_end).await;

            match fetched {
                Ok(bytes) => {
                    let is_complete = (bytes.len() as u64) >= expected_chunk_len;
                    let arc = Arc::new(bytes);
                    {
                        let mut guard = self.inner.lock().await;
                        guard.in_flight.remove(&key);
                        if is_complete {
                            if let Some(pos) = guard.chunks.iter().position(|(k, _)| k == &key) {
                                guard.chunks.remove(pos);
                            }
                            while guard.chunks.len() >= self.max_chunks {
                                guard.chunks.pop_front();
                            }
                            guard.chunks.push_back((key, arc.clone()));
                        }
                    }
                    let _ = tx.send(true);
                    return Ok(arc);
                }
                Err(err) => {
                    {
                        let mut guard = self.inner.lock().await;
                        guard.in_flight.remove(&key);
                    }
                    let _ = tx.send(true);
                    return Err(err);
                }
            }
        }
    }

    fn spawn_prefetch(self: &Arc<Self>, url: String, base_offset: u64, total_len: u64, idx: u64) {
        if idx.saturating_mul(self.chunk_size) >= total_len {
            return;
        }
        let cache = Arc::clone(self);
        tokio::spawn(async move {
            let key = ChunkKey {
                url: url.clone(),
                base_offset,
                chunk_idx: idx,
            };
            if cache.is_cached_or_in_flight(&key).await {
                return;
            }
            let _ = cache
                .get_or_fetch_chunk(&url, base_offset, total_len, idx)
                .await;
        });
    }

    pub async fn read_cached_slice(
        self: &Arc<Self>,
        url: &str,
        base_offset: u64,
        total_len: u64,
        start: u64,
        end: u64,
    ) -> Result<CachedRangeSlice> {
        if total_len == 0 || start > end || end >= total_len {
            return Err(VelowayError::InvalidRoute(
                "Plage d'octets invalide pour le cache vidéo".to_string(),
            ));
        }

        let capped_end = end
            .min(start.saturating_add(MAX_SERVED_SLICE.saturating_sub(1)))
            .min(total_len - 1);
        let first_chunk = start / self.chunk_size;
        let last_chunk = capped_end / self.chunk_size;
        let expected_len = (capped_end - start + 1) as usize;
        let mut out = Vec::with_capacity(expected_len);

        let mut truncated = false;
        for chunk_idx in first_chunk..=last_chunk {
            let chunk = self
                .get_or_fetch_chunk(url, base_offset, total_len, chunk_idx)
                .await?;
            let chunk_base = chunk_idx.saturating_mul(self.chunk_size);
            let expected_chunk_len = total_len.saturating_sub(chunk_base).min(self.chunk_size);
            let chunk_end_excl = chunk_base.saturating_add(chunk.len() as u64);
            let slice_start = start.saturating_sub(chunk_base) as usize;
            let slice_end_excl = (capped_end + 1)
                .min(chunk_end_excl)
                .saturating_sub(chunk_base) as usize;
            if slice_start < slice_end_excl && slice_end_excl <= chunk.len() {
                out.extend_from_slice(&chunk[slice_start..slice_end_excl]);
            }
            if (chunk.len() as u64) < expected_chunk_len {
                truncated = true;
                break;
            }
        }

        if out.is_empty() {
            return Err(VelowayError::InvalidRoute(
                "Flux vidéo distant vide pour la plage demandée".to_string(),
            ));
        }

        if !truncated {
            let next_chunk = last_chunk.saturating_add(1);
            self.spawn_prefetch(url.to_string(), base_offset, total_len, next_chunk);
        }

        let actual_end = start.saturating_add((out.len() as u64).saturating_sub(1));
        Ok(CachedRangeSlice {
            start,
            end: actual_end,
            total: total_len,
            data: out,
        })
    }
}

fn shared_chunk_cache() -> &'static Arc<RemoteChunkCache> {
    static CACHE: OnceLock<Arc<RemoteChunkCache>> = OnceLock::new();
    CACHE.get_or_init(|| Arc::new(RemoteChunkCache::new()))
}

pub async fn probe_remote_content_length(url: &str) -> Result<u64> {
    shared_chunk_cache().probe_content_length(url).await
}

pub async fn read_zip_or_remote_slice(
    url: &str,
    base_offset: u64,
    total_len: u64,
    range_header: Option<&str>,
) -> Result<CachedRangeSlice> {
    match parse_zip_range_header(range_header, total_len, MAX_SERVED_SLICE) {
        ZipRangeResult::Unsatisfiable { .. } => Err(VelowayError::InvalidRoute(
            "Plage d'octets hors limites".to_string(),
        )),
        ZipRangeResult::Partial { start, end, .. } => {
            shared_chunk_cache()
                .read_cached_slice(url, base_offset, total_len, start, end)
                .await
        }
    }
}

async fn fetch_remote_chunk_bytes(
    client: &reqwest::Client,
    url: &str,
    abs_start: u64,
    abs_end: u64,
) -> Result<Vec<u8>> {
    for attempt in 0..=CHUNK_FETCH_MAX_RETRIES {
        let send_res = client
            .get(url)
            .header(
                reqwest::header::RANGE,
                format!("bytes={abs_start}-{abs_end}"),
            )
            .send()
            .await;

        let resp = match send_res {
            Ok(resp) => resp,
            Err(err) => {
                if attempt < CHUNK_FETCH_MAX_RETRIES {
                    tokio::time::sleep(CHUNK_FETCH_RETRY_BACKOFF).await;
                    continue;
                }
                return Err(err.into());
            }
        };

        let status = resp.status();
        if status == reqwest::StatusCode::PARTIAL_CONTENT {
            match resp.bytes().await {
                Ok(bytes) => return Ok(bytes.to_vec()),
                Err(err) => {
                    if attempt < CHUNK_FETCH_MAX_RETRIES {
                        tokio::time::sleep(CHUNK_FETCH_RETRY_BACKOFF).await;
                        continue;
                    }
                    return Err(err.into());
                }
            }
        }

        if status == reqwest::StatusCode::OK {
            let Some(len) = resp
                .content_length()
                .filter(|&n| n <= MAX_NON_RANGE_FALLBACK_BYTES)
            else {
                return Err(VelowayError::InvalidRoute(
                    "Le serveur vidéo distant ignore HTTP Range (réponse 200 trop volumineuse)"
                        .to_string(),
                ));
            };
            let _ = len;
            let bytes = match resp.bytes().await {
                Ok(bytes) => bytes,
                Err(err) => {
                    if attempt < CHUNK_FETCH_MAX_RETRIES {
                        tokio::time::sleep(CHUNK_FETCH_RETRY_BACKOFF).await;
                        continue;
                    }
                    return Err(err.into());
                }
            };
            if (bytes.len() as u64) > MAX_NON_RANGE_FALLBACK_BYTES {
                return Err(VelowayError::InvalidRoute(
                    "Réponse vidéo complète trop volumineuse".to_string(),
                ));
            }
            let end_excl = abs_end.saturating_add(1) as usize;
            let start_idx = abs_start as usize;
            if start_idx < end_excl && end_excl <= bytes.len() {
                return Ok(bytes[start_idx..end_excl].to_vec());
            }
            return Err(VelowayError::InvalidRoute(format!(
                "Le serveur vidéo distant ne supporte pas HTTP Range (HTTP {status})"
            )));
        }

        let is_transient = status.is_server_error()
            || status == reqwest::StatusCode::TOO_MANY_REQUESTS
            || status == reqwest::StatusCode::REQUEST_TIMEOUT;
        if is_transient && attempt < CHUNK_FETCH_MAX_RETRIES {
            tokio::time::sleep(CHUNK_FETCH_RETRY_BACKOFF).await;
            continue;
        }

        return Err(VelowayError::InvalidRoute(format!(
            "Le serveur vidéo distant ne supporte pas HTTP Range (HTTP {status})"
        )));
    }

    Err(VelowayError::InvalidRoute(
        "Échec de lecture du flux vidéo distant après plusieurs tentatives".to_string(),
    ))
}

pub async fn open_zip_range_stream(
    cfg: &ZipStreamConfig,
    start: u64,
    end: u64,
) -> Result<ByteStream> {
    if cfg.length == 0 || start > end || end >= cfg.length {
        return Err(VelowayError::InvalidRoute(
            "Plage d'octets invalide pour le flux ZIP".to_string(),
        ));
    }
    let abs_start = cfg.offset.saturating_add(start);
    let abs_end = cfg.offset.saturating_add(end);
    let range_header = format!("bytes={abs_start}-{abs_end}");
    let resp = shared_proxy_client()
        .get(&cfg.zip_url)
        .header(reqwest::header::RANGE, range_header)
        .send()
        .await?;

    if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(VelowayError::InvalidRoute(format!(
            "Le serveur ZIP distant ne supporte pas HTTP Range (HTTP {})",
            resp.status()
        )));
    }

    let stream = resp
        .bytes_stream()
        .map_ok(|chunk| chunk.to_vec())
        .map_err(std::io::Error::other);
    Ok(Box::pin(stream))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CentralDirectoryEntry {
    name: String,
    compression_method: u16,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EocdLocation {
    Direct { cd_offset: u64, cd_size: u64 },
    NeedZip64Eocd { zip64_eocd_offset: u64 },
}

fn read_u16_le(buf: &[u8], offset: usize) -> Option<u16> {
    let bytes: [u8; 2] = buf.get(offset..offset + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_le(buf: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn read_u64_le(buf: &[u8], offset: usize) -> Option<u64> {
    let bytes: [u8; 8] = buf.get(offset..offset + 8)?.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

fn rfind_signature(buf: &[u8], sig: [u8; 4]) -> Option<usize> {
    if buf.len() < 4 {
        return None;
    }
    buf.windows(4).rposition(|w| w == sig)
}

fn parse_zip64_eocd_record(rec: &[u8]) -> Result<(u64, u64)> {
    if rec.len() < 56 || rec[0..4] != ZIP64_EOCD_SIGNATURE {
        return Err(VelowayError::InvalidRoute(
            "Enregistrement ZIP64 EOCD invalide".to_string(),
        ));
    }
    let cd_size = read_u64_le(rec, 40)
        .ok_or_else(|| VelowayError::InvalidRoute("Taille CD ZIP64 manquante".to_string()))?;
    let cd_offset = read_u64_le(rec, 48)
        .ok_or_else(|| VelowayError::InvalidRoute("Offset CD ZIP64 manquant".to_string()))?;
    Ok((cd_offset, cd_size))
}

fn parse_eocd_location(tail: &[u8], tail_start_offset: u64) -> Result<EocdLocation> {
    let eocd_pos = rfind_signature(tail, EOCD_SIGNATURE).ok_or_else(|| {
        VelowayError::InvalidRoute("Signature EOCD ZIP introuvable en fin d'archive".to_string())
    })?;
    if eocd_pos + 22 > tail.len() {
        return Err(VelowayError::InvalidRoute(
            "En-tête EOCD ZIP tronqué".to_string(),
        ));
    }

    let cd_size_32 = read_u32_le(tail, eocd_pos + 12).unwrap_or(0);
    let cd_offset_32 = read_u32_le(tail, eocd_pos + 16).unwrap_or(0);
    let needs_zip64 = cd_size_32 == u32::MAX || cd_offset_32 == u32::MAX;

    if needs_zip64 {
        let locator_pos =
            rfind_signature(&tail[..eocd_pos], ZIP64_LOCATOR_SIGNATURE).ok_or_else(|| {
                VelowayError::InvalidRoute("Localisateur ZIP64 EOCD introuvable".to_string())
            })?;
        let zip64_eocd_offset = read_u64_le(tail, locator_pos + 8)
            .ok_or_else(|| VelowayError::InvalidRoute("Offset ZIP64 EOCD manquant".to_string()))?;
        if zip64_eocd_offset >= tail_start_offset {
            let rel = (zip64_eocd_offset - tail_start_offset) as usize;
            if rel + 56 <= tail.len() {
                let (cd_offset, cd_size) = parse_zip64_eocd_record(&tail[rel..rel + 56])?;
                return Ok(EocdLocation::Direct { cd_offset, cd_size });
            }
        }
        return Ok(EocdLocation::NeedZip64Eocd { zip64_eocd_offset });
    }

    Ok(EocdLocation::Direct {
        cd_offset: u64::from(cd_offset_32),
        cd_size: u64::from(cd_size_32),
    })
}

fn parse_zip64_extra_field(
    extra: &[u8],
    uncomp_32: u32,
    comp_32: u32,
    lh_off_32: u32,
) -> (u64, u64, u64) {
    let mut uncomp = u64::from(uncomp_32);
    let mut comp = u64::from(comp_32);
    let mut lh_off = u64::from(lh_off_32);

    let mut pos = 0usize;
    while pos + 4 <= extra.len() {
        let header_id = read_u16_le(extra, pos).unwrap_or(0);
        let field_size = read_u16_le(extra, pos + 2).unwrap_or(0) as usize;
        pos += 4;
        if pos + field_size > extra.len() {
            break;
        }
        if header_id == ZIP64_EXTRA_ID {
            let block = &extra[pos..pos + field_size];
            let mut cursor = 0usize;
            if uncomp_32 == u32::MAX {
                if let Some(val) = read_u64_le(block, cursor) {
                    uncomp = val;
                    cursor += 8;
                }
            }
            if comp_32 == u32::MAX {
                if let Some(val) = read_u64_le(block, cursor) {
                    comp = val;
                    cursor += 8;
                }
            }
            if lh_off_32 == u32::MAX {
                if let Some(val) = read_u64_le(block, cursor) {
                    lh_off = val;
                }
            }
            break;
        }
        pos += field_size;
    }

    (uncomp, comp, lh_off)
}

fn parse_central_directory(cd: &[u8]) -> Result<Vec<CentralDirectoryEntry>> {
    let mut entries = Vec::new();
    let mut pos = 0usize;

    while pos + 46 <= cd.len() {
        if cd[pos..pos + 4] != CD_HEADER_SIGNATURE {
            break;
        }
        let compression_method = read_u16_le(cd, pos + 10).unwrap_or(0);
        let comp_32 = read_u32_le(cd, pos + 20).unwrap_or(0);
        let uncomp_32 = read_u32_le(cd, pos + 24).unwrap_or(0);
        let fn_len = read_u16_le(cd, pos + 28).unwrap_or(0) as usize;
        let extra_len = read_u16_le(cd, pos + 30).unwrap_or(0) as usize;
        let comment_len = read_u16_le(cd, pos + 32).unwrap_or(0) as usize;
        let lh_off_32 = read_u32_le(cd, pos + 42).unwrap_or(0);

        let name_start = pos + 46;
        let name_end = name_start + fn_len;
        let extra_end = name_end + extra_len;
        let next_pos = extra_end + comment_len;
        if next_pos > cd.len() {
            return Err(VelowayError::InvalidRoute(
                "Entrée du répertoire central ZIP tronquée".to_string(),
            ));
        }

        let name = String::from_utf8_lossy(&cd[name_start..name_end]).into_owned();
        let extra = &cd[name_end..extra_end];
        let (uncompressed_size, compressed_size, local_header_offset) =
            parse_zip64_extra_field(extra, uncomp_32, comp_32, lh_off_32);

        entries.push(CentralDirectoryEntry {
            name,
            compression_method,
            compressed_size,
            uncompressed_size,
            local_header_offset,
        });
        pos = next_pos;
    }

    Ok(entries)
}

fn parse_local_header_data_offset(lh_bytes: &[u8], local_header_offset: u64) -> Result<u64> {
    if lh_bytes.len() < 30 || lh_bytes[0..4] != LOCAL_HEADER_SIGNATURE {
        return Err(VelowayError::InvalidRoute(
            "En-tête local ZIP invalide".to_string(),
        ));
    }
    let fn_len = u64::from(read_u16_le(lh_bytes, 26).unwrap_or(0));
    let extra_len = u64::from(read_u16_le(lh_bytes, 28).unwrap_or(0));
    Ok(local_header_offset + 30 + fn_len + extra_len)
}

fn decompress_entry_bytes(method: u16, raw: &[u8]) -> Result<Vec<u8>> {
    match method {
        0 => Ok(raw.to_vec()),
        8 => {
            let mut decoder = DeflateDecoder::new(raw);
            let mut out = Vec::new();
            decoder.read_to_end(&mut out)?;
            Ok(out)
        }
        other => Err(VelowayError::InvalidRoute(format!(
            "Méthode de compression ZIP non prise en charge ({other})"
        ))),
    }
}

fn parse_vangestel_xml_duration(xml: &str) -> Option<f64> {
    let mut reader = Reader::from_str(xml);
    let mut current_tag = String::new();
    let mut framerate: Option<f64> = None;
    let mut start_frame: Option<f64> = None;
    let mut end_frame: Option<f64> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = e.local_name();
                current_tag = String::from_utf8_lossy(name.as_ref()).to_ascii_lowercase();
            }
            Ok(Event::Text(e)) => {
                if let Ok(text) = e.unescape() {
                    let parsed = text.trim().replace(',', ".").parse::<f64>().ok();
                    if let Some(val) = parsed.filter(|v| v.is_finite()) {
                        match current_tag.as_str() {
                            "framerate" => framerate = Some(val),
                            "start-frame" => start_frame = Some(val),
                            "end-frame" => end_frame = Some(val),
                            _ => {}
                        }
                    }
                }
            }
            Ok(Event::End(_)) => current_tag.clear(),
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    let fps = framerate.filter(|&f| f > 1.0)?;
    let end = end_frame.filter(|&f| f > 0.0)?;
    let start = start_frame.unwrap_or(0.0).max(0.0);
    let frames = (end - start).max(1.0);
    let duration = frames / fps;
    if duration.is_finite() && duration > 10.0 {
        Some(duration)
    } else {
        None
    }
}

async fn fetch_remote_range(
    client: &reqwest::Client,
    url: &str,
    start: u64,
    end: u64,
) -> Result<Vec<u8>> {
    let resp = client
        .get(url)
        .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
        .send()
        .await?;
    if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT && !resp.status().is_success() {
        return Err(VelowayError::InvalidRoute(format!(
            "Échec de lecture HTTP Range sur l'archive ZIP (HTTP {})",
            resp.status()
        )));
    }
    Ok(resp.bytes().await?.to_vec())
}

async fn fetch_remote_zip_total_size(client: &reqwest::Client, url: &str) -> Result<u64> {
    if let Ok(head) = client.head(url).send().await {
        if head.status().is_success() {
            if let Some(len) = head
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok())
                .filter(|&n| n > 0)
            {
                return Ok(len);
            }
        }
    }

    let resp = client
        .get(url)
        .header(reqwest::header::RANGE, "bytes=0-0")
        .send()
        .await?;
    let content_range = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if let Some(total) = content_range
        .rsplit('/')
        .next()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
    {
        return Ok(total);
    }
    if resp.status() == reqwest::StatusCode::OK {
        if let Some(len) = resp
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&n| n > 0)
        {
            return Ok(len);
        }
    }
    Err(VelowayError::InvalidRoute(
        "Impossible de déterminer la taille de l'archive ZIP distante".to_string(),
    ))
}

async fn fetch_and_extract_small_entry(
    client: &reqwest::Client,
    zip_url: &str,
    entry: &CentralDirectoryEntry,
) -> Result<Vec<u8>> {
    let lh_bytes = fetch_remote_range(
        client,
        zip_url,
        entry.local_header_offset,
        entry.local_header_offset + 29,
    )
    .await?;
    let data_offset = parse_local_header_data_offset(&lh_bytes, entry.local_header_offset)?;
    if entry.compressed_size == 0 {
        return Ok(Vec::new());
    }
    let raw = fetch_remote_range(
        client,
        zip_url,
        data_offset,
        data_offset + entry.compressed_size - 1,
    )
    .await?;
    decompress_entry_bytes(entry.compression_method, &raw)
}

pub async fn install_remote_zip_stream_route(
    spec: &ZipStreamSpec,
    library: &RouteLibrary,
) -> Result<RouteManifest> {
    let client = reqwest::Client::builder()
        .user_agent("Veloway/0.1 (indoor cycling simulator)")
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    install_remote_zip_stream_route_with_client(&client, spec, library).await
}

pub(crate) async fn install_remote_zip_stream_route_with_client(
    client: &reqwest::Client,
    spec: &ZipStreamSpec,
    library: &RouteLibrary,
) -> Result<RouteManifest> {
    let total_size = fetch_remote_zip_total_size(client, spec.zip_url).await?;
    let tail_len = EOCD_TAIL_WINDOW.min(total_size);
    let tail_start = total_size - tail_len;
    let tail = fetch_remote_range(client, spec.zip_url, tail_start, total_size - 1).await?;

    let (cd_offset, cd_size) = match parse_eocd_location(&tail, tail_start)? {
        EocdLocation::Direct { cd_offset, cd_size } => (cd_offset, cd_size),
        EocdLocation::NeedZip64Eocd { zip64_eocd_offset } => {
            let rec = fetch_remote_range(
                client,
                spec.zip_url,
                zip64_eocd_offset,
                zip64_eocd_offset + 55,
            )
            .await?;
            parse_zip64_eocd_record(&rec)?
        }
    };

    if cd_size == 0 || cd_size > 16 * 1024 * 1024 {
        return Err(VelowayError::InvalidRoute(
            "Répertoire central ZIP invalide ou trop volumineux".to_string(),
        ));
    }

    let cd_bytes = if cd_offset >= tail_start && cd_offset + cd_size <= total_size {
        let rel_start = (cd_offset - tail_start) as usize;
        let rel_end = rel_start + (cd_size as usize);
        tail[rel_start..rel_end].to_vec()
    } else {
        fetch_remote_range(client, spec.zip_url, cd_offset, cd_offset + cd_size - 1).await?
    };

    let entries = parse_central_directory(&cd_bytes)?;
    let mp4_entry = entries
        .iter()
        .find(|e| e.name.to_ascii_lowercase().ends_with(".mp4") && e.compression_method == 0)
        .ok_or_else(|| {
            VelowayError::InvalidRoute(
                "Aucune vidéo MP4 non compressée trouvée dans l'archive ZIP".to_string(),
            )
        })?;
    let gpx_entry = entries
        .iter()
        .find(|e| e.name.to_ascii_lowercase().ends_with(".gpx"))
        .ok_or_else(|| {
            VelowayError::InvalidRoute("Aucun fichier GPX trouvé dans l'archive ZIP".to_string())
        })?;
    let xml_entry = entries
        .iter()
        .find(|e| e.name.to_ascii_lowercase().ends_with(".xml"));

    let mp4_lh = fetch_remote_range(
        client,
        spec.zip_url,
        mp4_entry.local_header_offset,
        mp4_entry.local_header_offset + 29,
    )
    .await?;
    let mp4_data_offset = parse_local_header_data_offset(&mp4_lh, mp4_entry.local_header_offset)?;
    let mp4_length = mp4_entry.uncompressed_size;
    if mp4_length == 0 {
        return Err(VelowayError::InvalidRoute(
            "Vidéo MP4 vide dans l'archive ZIP".to_string(),
        ));
    }

    let gpx_bytes = fetch_and_extract_small_entry(client, spec.zip_url, gpx_entry).await?;
    let gpx_text = String::from_utf8_lossy(&gpx_bytes);
    let mut points = parse_gpx(&gpx_text)?;
    let stats = compute_grades_and_gain(&mut points);
    let distance_m = points.last().map(|p| p.dist_m).unwrap_or(spec.distance_m);

    let xml_duration_sec = if let Some(xml_e) = xml_entry {
        fetch_and_extract_small_entry(client, spec.zip_url, xml_e)
            .await
            .ok()
            .and_then(|bytes| parse_vangestel_xml_duration(&String::from_utf8_lossy(&bytes)))
    } else {
        None
    };

    let total_video_sec = xml_duration_sec.unwrap_or_else(|| (distance_m / 6.5).max(60.0));
    assign_slope_weighted_video_times(&mut points, total_video_sec);

    let route_id = slugify(spec.id);
    let manifest = RouteManifest {
        id: route_id.clone(),
        name: spec.name.to_string(),
        region: spec.region.to_string(),
        country: spec.country.to_string(),
        visual_mode: VisualMode::Video,
        distance_m,
        elevation_gain_m: stats.total_gain_m,
        max_grade_pct: stats.max_grade_pct,
        avg_grade_pct: stats.avg_grade_pct,
        difficulty: stats.difficulty,
        video_file: None,
        video_url: Some("zipstream://local".to_string()),
        thumbnail_file: Some("thumb.svg".to_string()),
        thumbnail_url: Some(spec.preview_url.to_string()),
        points,
    };

    let dir = library.route_dir(&route_id);
    fs::create_dir_all(&dir)?;
    let svg = generate_route_thumbnail_svg(&manifest);
    fs::write(dir.join("thumb.svg"), svg)?;
    save_zip_stream_config(
        &dir,
        &ZipStreamConfig {
            zip_url: spec.zip_url.to_string(),
            offset: mp4_data_offset,
            length: mp4_length,
        },
    )?;
    library.save_manifest(&manifest)?;

    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use tempfile::tempdir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn zip_stream_config_roundtrips_on_disk() {
        let dir = tempdir().expect("tempdir");
        let cfg = ZipStreamConfig {
            zip_url: "https://cycling.vangestel.online/rlv/FR_Col_de_Pennes.zip".to_string(),
            offset: 51_013,
            length: 11_213_871_761,
        };
        save_zip_stream_config(dir.path(), &cfg).expect("save");
        let loaded = load_zip_stream_config(dir.path()).expect("load");
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn parse_zip_range_header_handles_open_closed_suffix_and_invalid_ranges() {
        let total = 11_213_871_761_u64;
        let cap = MAX_OPEN_RANGE_CHUNK_BYTES;

        assert_eq!(
            parse_zip_range_header(None, total, cap),
            ZipRangeResult::Partial {
                start: 0,
                end: cap - 1,
                total,
            }
        );

        assert_eq!(
            parse_zip_range_header(Some("bytes=0-"), total, cap),
            ZipRangeResult::Partial {
                start: 0,
                end: cap - 1,
                total,
            }
        );

        assert_eq!(
            parse_zip_range_header(Some("bytes=1000-2000"), total, cap),
            ZipRangeResult::Partial {
                start: 1000,
                end: 2000,
                total,
            }
        );

        assert_eq!(
            parse_zip_range_header(Some("bytes=0-999999999"), total, cap),
            ZipRangeResult::Partial {
                start: 0,
                end: cap - 1,
                total,
            }
        );

        assert_eq!(
            parse_zip_range_header(Some("bytes=-65536"), total, cap),
            ZipRangeResult::Partial {
                start: total - 65536,
                end: total - 1,
                total,
            }
        );

        let near_end = total - 500;
        assert_eq!(
            parse_zip_range_header(Some(&format!("bytes={near_end}-")), total, cap),
            ZipRangeResult::Partial {
                start: near_end,
                end: total - 1,
                total,
            }
        );

        assert_eq!(
            parse_zip_range_header(Some(&format!("bytes={total}-")), total, cap),
            ZipRangeResult::Unsatisfiable { total }
        );
        assert_eq!(
            parse_zip_range_header(Some("bytes=500-200"), total, cap),
            ZipRangeResult::Unsatisfiable { total }
        );
        assert_eq!(
            parse_zip_range_header(Some("bytes=-0"), total, cap),
            ZipRangeResult::Unsatisfiable { total }
        );
        assert_eq!(
            parse_zip_range_header(Some("items=0-10"), total, cap),
            ZipRangeResult::Unsatisfiable { total }
        );
        assert_eq!(
            parse_zip_range_header(None, 0, cap),
            ZipRangeResult::Unsatisfiable { total: 0 }
        );
    }

    #[test]
    fn parses_vangestel_xml_framerate_and_end_frame() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<gpx-import>
    <framerate>30.0</framerate>
    <start-frame>1</start-frame>
    <end-frame>310636</end-frame>
</gpx-import>"#;
        let dur = parse_vangestel_xml_duration(xml).expect("duration");
        assert!((dur - 10_354.5).abs() < 1e-3);
    }

    #[test]
    fn parses_zip64_extra_field_for_large_uncompressed_mp4() {
        let mut extra = Vec::new();
        extra.extend_from_slice(&ZIP64_EXTRA_ID.to_le_bytes());
        extra.extend_from_slice(&16u16.to_le_bytes());
        extra.extend_from_slice(&11_213_871_761u64.to_le_bytes());
        extra.extend_from_slice(&11_213_871_761u64.to_le_bytes());

        let (uncomp, comp, lh_off) = parse_zip64_extra_field(&extra, u32::MAX, u32::MAX, 50_943);
        assert_eq!(uncomp, 11_213_871_761);
        assert_eq!(comp, 11_213_871_761);
        assert_eq!(lh_off, 50_943);
    }

    #[tokio::test]
    async fn remote_zip_stream_install_reads_only_small_entries_and_saves_exact_mp4_offset() {
        let mp4_payload = b"FAKE_MP4_FTYP_MOOV_STREAM_PAYLOAD_0123456789".to_vec();
        let gpx_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1">
  <trk><name>Col de Pennes Test</name><trkseg>
    <trkpt lat="44.6300" lon="5.3500"><ele>520.0</ele></trkpt>
    <trkpt lat="44.6350" lon="5.3550"><ele>560.0</ele></trkpt>
    <trkpt lat="44.6400" lon="5.3600"><ele>610.0</ele></trkpt>
    <trkpt lat="44.6450" lon="5.3650"><ele>670.0</ele></trkpt>
  </trkseg></trk>
</gpx>"#;
        let meta_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx-import>
  <framerate>30.0</framerate>
  <start-frame>1</start-frame>
  <end-frame>9001</end-frame>
</gpx-import>"#;

        let mut zip_buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut zip_buf);
            let deflated = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            let stored = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);

            writer
                .start_file("FR_Col_de_Pennes.xml", deflated)
                .expect("xml");
            writer.write_all(meta_xml.as_bytes()).expect("write xml");

            writer
                .start_file("FR_Col_de_Pennes.gpx", deflated)
                .expect("gpx");
            writer.write_all(gpx_xml.as_bytes()).expect("write gpx");

            writer
                .start_file("FR_Col_de_Pennes.mp4", stored)
                .expect("mp4");
            writer.write_all(&mp4_payload).expect("write mp4");

            writer.finish().expect("finish zip");
        }
        let zip_bytes = zip_buf.into_inner();
        let expected_offset = zip_bytes
            .windows(mp4_payload.len())
            .position(|w| w == mp4_payload.as_slice())
            .expect("find mp4 payload") as u64;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server_bytes = zip_bytes.clone();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).await.unwrap_or(0);
                let req_text = String::from_utf8_lossy(&req_buf[..n]);
                let is_head = req_text.starts_with("HEAD ");
                let range_line = req_text
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                    .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()));

                if is_head {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        server_bytes.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                } else if let Some(range) = range_line {
                    let parsed = parse_zip_range_header(
                        Some(&range),
                        server_bytes.len() as u64,
                        MAX_OPEN_RANGE_CHUNK_BYTES,
                    );
                    if let ZipRangeResult::Partial { start, end, total } = parsed {
                        let slice = &server_bytes[start as usize..=end as usize];
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(slice).await;
                    }
                }
            }
        });

        let dir = tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let zip_url_leaked: &'static str =
            Box::leak(format!("http://{addr}/FR_Col_de_Pennes.zip").into_boxed_str());
        let spec = ZipStreamSpec {
            id: "zipstream-fr-col-de-pennes",
            name: "Col de Pennes — Double ascension",
            region: "Drôme · Vercors",
            country: "France",
            distance_m: 46_200.0,
            elevation_gain_m: 1_177.0,
            difficulty: Difficulty::Montagne,
            zip_url: zip_url_leaked,
            page_url: "https://cycling.vangestel.online/indoor/videos/france/col-de-pennes/",
            preview_url: "https://cycling.vangestel.online/img/col_de_pennes_tn.jpg",
            source_name: "Van Gestel RLV",
        };

        let manifest = install_remote_zip_stream_route(&spec, &library)
            .await
            .expect("install zipstream");
        server_task.abort();

        assert_eq!(manifest.id, "zipstream-fr-col-de-pennes");
        assert_eq!(manifest.visual_mode, VisualMode::Video);
        assert_eq!(manifest.video_url.as_deref(), Some("zipstream://local"));
        assert!(manifest.video_file.is_none());
        let last_video_sec = manifest
            .points
            .last()
            .and_then(|p| p.video_sec)
            .expect("last video_sec");
        assert!((last_video_sec - 300.0).abs() < 1e-2);

        let saved_cfg =
            load_zip_stream_config(&library.route_dir(&manifest.id)).expect("saved cfg");
        assert_eq!(saved_cfg.offset, expected_offset);
        assert_eq!(saved_cfg.length, mp4_payload.len() as u64);
    }

    #[tokio::test]
    async fn remote_chunk_cache_slices_and_prefetches_next_chunk() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let payload: Vec<u8> = (0..160_000usize).map(|i| ((i * 31) % 251) as u8).collect();
        let request_count = Arc::new(AtomicUsize::new(0));
        let counter_for_server = Arc::clone(&request_count);
        let server_bytes = payload.clone();

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).await.unwrap_or(0);
                let req_text = String::from_utf8_lossy(&req_buf[..n]);
                let is_head = req_text.starts_with("HEAD ");
                let range_line = req_text
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                    .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()));

                if is_head {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        server_bytes.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                } else if let Some(range) = range_line {
                    counter_for_server.fetch_add(1, Ordering::SeqCst);
                    let parsed = parse_zip_range_header(
                        Some(&range),
                        server_bytes.len() as u64,
                        MAX_OPEN_RANGE_CHUNK_BYTES,
                    );
                    if let ZipRangeResult::Partial { start, end, total } = parsed {
                        let slice = &server_bytes[start as usize..=end as usize];
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(slice).await;
                    }
                }
            }
        });

        let url = format!("http://{addr}/video.mp4");
        let cache = Arc::new(RemoteChunkCache::with_config(65_536, 4));
        let total = cache.probe_content_length(&url).await.expect("probe len");
        assert_eq!(total, payload.len() as u64);

        let first = cache
            .read_cached_slice(&url, 0, total, 1_000, 11_000)
            .await
            .expect("first slice");
        assert_eq!(first.start, 1_000);
        assert_eq!(first.end, 11_000);
        assert_eq!(first.data, payload[1_000..=11_000]);

        tokio::time::sleep(Duration::from_millis(120)).await;
        let hits_after_prefetch = request_count.load(Ordering::SeqCst);
        assert_eq!(hits_after_prefetch, 2);

        let second = cache
            .read_cached_slice(&url, 0, total, 70_000, 90_000)
            .await
            .expect("second slice served from prefetched chunk");
        assert_eq!(second.data, payload[70_000..=90_000]);

        let cross_boundary = cache
            .read_cached_slice(&url, 0, total, 60_000, 72_000)
            .await
            .expect("cross boundary slice");
        assert_eq!(cross_boundary.data, payload[60_000..=72_000]);

        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(request_count.load(Ordering::SeqCst), 3);

        server_task.abort();
    }

    #[tokio::test]
    async fn fetch_remote_chunk_retries_transient_error_and_rejects_unbounded_200() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_server = Arc::clone(&attempts);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).await.unwrap_or(0);
                let req_text = String::from_utf8_lossy(&req_buf[..n]);
                if req_text.starts_with("GET /flaky ") {
                    let count = attempts_server.fetch_add(1, Ordering::SeqCst);
                    if count == 0 {
                        let _ = stream
                            .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    } else {
                        let body = b"0123456789";
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-9/10\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                    }
                } else if req_text.starts_with("GET /oversized ") {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        MAX_NON_RANGE_FALLBACK_BYTES + 1
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                } else if req_text.starts_with("GET /no-len ") {
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\n")
                        .await;
                }
            }
        });

        let client = shared_proxy_client();
        let retried = fetch_remote_chunk_bytes(client, &format!("http://{addr}/flaky"), 0, 9)
            .await
            .expect("retry succeeds on second attempt");
        assert_eq!(retried, b"0123456789");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);

        let oversized_err =
            fetch_remote_chunk_bytes(client, &format!("http://{addr}/oversized"), 0, 9).await;
        assert!(oversized_err.is_err());

        let no_len_err =
            fetch_remote_chunk_bytes(client, &format!("http://{addr}/no-len"), 0, 9).await;
        assert!(no_len_err.is_err());

        server_task.abort();
    }

    #[tokio::test]
    async fn remote_chunk_cache_breaks_on_short_upstream_chunk_without_gap() {
        let payload: Vec<u8> = (0..1000usize).map(|i| (i % 251) as u8).collect();
        let server_bytes = payload.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).await.unwrap_or(0);
                let req_text = String::from_utf8_lossy(&req_buf[..n]);
                let range_line = req_text
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                    .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()));
                if let Some(range) = range_line {
                    if let ZipRangeResult::Partial { start, end, total } =
                        parse_zip_range_header(Some(&range), server_bytes.len() as u64, 100)
                    {
                        let capped_end = end.min(start + 99);
                        let slice = &server_bytes[start as usize..=capped_end as usize];
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{capped_end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(slice).await;
                    }
                }
            }
        });

        let url = format!("http://{addr}/short.mp4");
        let cache = Arc::new(RemoteChunkCache::with_config(256, 4));
        let slice = cache
            .read_cached_slice(&url, 0, payload.len() as u64, 10, 400)
            .await
            .expect("short chunk slice");
        assert_eq!(slice.start, 10);
        assert_eq!(slice.end, 99);
        assert_eq!(slice.data, payload[10..=99]);

        server_task.abort();
    }

    #[tokio::test]
    async fn remote_chunk_cache_does_not_cache_truncated_chunk() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let payload: Vec<u8> = (0..512usize).map(|i| (i % 251) as u8).collect();
        let server_bytes = payload.clone();
        let request_count = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&request_count);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).await.unwrap_or(0);
                let req_text = String::from_utf8_lossy(&req_buf[..n]);
                let range_line = req_text
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                    .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()));
                if let Some(range) = range_line {
                    let hit = counter.fetch_add(1, Ordering::SeqCst);
                    if let ZipRangeResult::Partial { start, end, total } =
                        parse_zip_range_header(Some(&range), server_bytes.len() as u64, 256)
                    {
                        let capped_end = if hit == 0 { end.min(start + 99) } else { end };
                        let slice = &server_bytes[start as usize..=capped_end as usize];
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{capped_end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(slice).await;
                    }
                }
            }
        });

        let url = format!("http://{addr}/recovering.mp4");
        let cache = Arc::new(RemoteChunkCache::with_config(256, 4));

        let first = cache
            .read_cached_slice(&url, 0, payload.len() as u64, 0, 255)
            .await
            .expect("first truncated slice");
        assert_eq!(first.start, 0);
        assert_eq!(first.end, 99);
        assert_eq!(first.data, payload[0..=99]);

        let second = cache
            .read_cached_slice(&url, 0, payload.len() as u64, 0, 255)
            .await
            .expect("second full slice");
        assert_eq!(second.start, 0);
        assert_eq!(second.end, 255);
        assert_eq!(second.data, payload[0..=255]);
        assert!(request_count.load(Ordering::SeqCst) >= 2);

        server_task.abort();
    }
}
