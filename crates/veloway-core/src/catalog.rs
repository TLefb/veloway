use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Write};
use std::time::Duration;

use futures::StreamExt;
use serde::Deserialize;

use crate::demo::{
    build_alpe_dhuez_manifest, build_corniche_dor_manifest, build_galibier_manifest,
    build_gorges_verdon_manifest, build_ventoux_manifest, generate_route_thumbnail_svg,
};
use crate::elevation::compute_grades_and_gain;
use crate::route::{
    parse_epm_or_rlv_xml, parse_gpx, slugify, PanoramaxClient, RouteLibrary, RouteManifest,
};
use crate::types::{CatalogEntry, Difficulty, DownloadProgress, DownloadStatus, VisualMode};
use crate::{Result, VelowayError};

pub const VANGESTEL_CATALOG_URL: &str = "https://cycling.vangestel.online/indoor/videos/";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteRouteDescription {
    id: Option<String>,
    name: String,
    region: Option<String>,
    country: Option<String>,
    distance_m: Option<f64>,
    distance_km: Option<f64>,
    elevation_gain_m: Option<f64>,
    codec: Option<String>,
    size_label: Option<String>,
    source_name: Option<String>,
    page_url: Option<String>,
    download_url: Option<String>,
}

pub fn curated_catalog_entries() -> Vec<CatalogEntry> {
    vec![
        CatalogEntry {
            id: "preset-mont-ventoux".to_string(),
            name: "Mont Ventoux par Bédoin".to_string(),
            region: "Vaucluse · Provence".to_string(),
            country: "France".to_string(),
            distance_m: 21_400.0,
            elevation_gain_m: 1_610.0,
            difficulty: Difficulty::Montagne,
            codec: "Panoramax Vue rue".to_string(),
            size_label: "< 1 Mo".to_string(),
            source_name: "Veloway · Panoramax IGN".to_string(),
            page_url: "https://panoramax.fr/".to_string(),
            download_url: None,
            installed: false,
        },
        CatalogEntry {
            id: "preset-gorges-du-verdon".to_string(),
            name: "Route des Crêtes — Gorges du Verdon".to_string(),
            region: "Alpes-de-Haute-Provence".to_string(),
            country: "France".to_string(),
            distance_m: 23_000.0,
            elevation_gain_m: 640.0,
            difficulty: Difficulty::Montagne,
            codec: "Panoramax Vue rue".to_string(),
            size_label: "< 1 Mo".to_string(),
            source_name: "Veloway · Panoramax IGN".to_string(),
            page_url: "https://panoramax.fr/".to_string(),
            download_url: None,
            installed: false,
        },
        CatalogEntry {
            id: "preset-alpe-dhuez".to_string(),
            name: "L'Alpe d'Huez — 21 Virages".to_string(),
            region: "Isère · Alpes".to_string(),
            country: "France".to_string(),
            distance_m: 13_800.0,
            elevation_gain_m: 1_120.0,
            difficulty: Difficulty::Montagne,
            codec: "Panoramax Vue rue".to_string(),
            size_label: "< 1 Mo".to_string(),
            source_name: "Veloway · Panoramax IGN".to_string(),
            page_url: "https://panoramax.fr/".to_string(),
            download_url: None,
            installed: false,
        },
        CatalogEntry {
            id: "preset-col-du-galibier".to_string(),
            name: "Col du Galibier par le Lautaret".to_string(),
            region: "Hautes-Alpes · Savoie".to_string(),
            country: "France".to_string(),
            distance_m: 8_500.0,
            elevation_gain_m: 585.0,
            difficulty: Difficulty::Montagne,
            codec: "Panoramax Vue rue".to_string(),
            size_label: "< 1 Mo".to_string(),
            source_name: "Veloway · Panoramax IGN".to_string(),
            page_url: "https://panoramax.fr/".to_string(),
            download_url: None,
            installed: false,
        },
        CatalogEntry {
            id: "preset-corniche-dor".to_string(),
            name: "Corniche d'Or — Massif de l'Estérel".to_string(),
            region: "Var · Côte d'Azur".to_string(),
            country: "France".to_string(),
            distance_m: 18_400.0,
            elevation_gain_m: 215.0,
            difficulty: Difficulty::Vallonne,
            codec: "Panoramax Vue rue".to_string(),
            size_label: "< 1 Mo".to_string(),
            source_name: "Veloway · Panoramax IGN".to_string(),
            page_url: "https://panoramax.fr/".to_string(),
            download_url: None,
            installed: false,
        },
        CatalogEntry {
            id: "vg-col-de-la-bonette".to_string(),
            name: "Col de la Bonette (RLV Communauté)".to_string(),
            region: "Alpes-Maritimes".to_string(),
            country: "France".to_string(),
            distance_m: 24_000.0,
            elevation_gain_m: 1_589.0,
            difficulty: Difficulty::Montagne,
            codec: "H.264 MP4".to_string(),
            size_label: "2,4 Go".to_string(),
            source_name: "Van Gestel RLV".to_string(),
            page_url: VANGESTEL_CATALOG_URL.to_string(),
            download_url: None,
            installed: false,
        },
        CatalogEntry {
            id: "vg-col-du-tourmalet".to_string(),
            name: "Col du Tourmalet par Luz-Saint-Sauveur".to_string(),
            region: "Hautes-Pyrénées".to_string(),
            country: "France".to_string(),
            distance_m: 18_600.0,
            elevation_gain_m: 1_404.0,
            difficulty: Difficulty::Montagne,
            codec: "H.264 MP4".to_string(),
            size_label: "1,9 Go".to_string(),
            source_name: "Van Gestel RLV".to_string(),
            page_url: VANGESTEL_CATALOG_URL.to_string(),
            download_url: None,
            installed: false,
        },
    ]
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_html_entities(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_html_entities(input: &str) -> String {
    let replacements = [
        ("&amp;", "&"),
        ("&nbsp;", " "),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&apos;", "'"),
        ("&rsquo;", "’"),
        ("&lsquo;", "‘"),
        ("&ndash;", "–"),
        ("&mdash;", "—"),
        ("&eacute;", "é"),
        ("&Eacute;", "É"),
        ("&egrave;", "è"),
        ("&Egrave;", "È"),
        ("&ecirc;", "ê"),
        ("&Ecirc;", "Ê"),
        ("&euml;", "ë"),
        ("&agrave;", "à"),
        ("&Agrave;", "À"),
        ("&acirc;", "â"),
        ("&auml;", "ä"),
        ("&ocirc;", "ô"),
        ("&Ocirc;", "Ô"),
        ("&ouml;", "ö"),
        ("&Ouml;", "Ö"),
        ("&ucirc;", "û"),
        ("&ugrave;", "ù"),
        ("&uuml;", "ü"),
        ("&Uuml;", "Ü"),
        ("&icirc;", "î"),
        ("&iuml;", "ï"),
        ("&ccedil;", "ç"),
        ("&Ccedil;", "Ç"),
        ("&szlig;", "ß"),
        ("&oelig;", "œ"),
    ];
    let mut text = input.to_string();
    for (entity, glyph) in replacements {
        if text.contains(entity) {
            text = text.replace(entity, glyph);
        }
    }
    text
}

fn extract_first_href(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let idx = lower.find("href=")?;
    let rest = &html[idx + 5..];
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let after = &rest[1..];
        let end = after.find(quote)?;
        Some(after[..end].to_string())
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

fn extract_tag_segments<'a>(html: &'a str, tag: &str) -> Vec<&'a str> {
    let lower = html.to_ascii_lowercase();
    let open_prefix = format!("<{tag}");
    let close_tag = format!("</{tag}>");
    let mut results = Vec::new();
    let mut cursor = 0usize;

    while let Some(rel_start) = lower[cursor..].find(&open_prefix) {
        let abs_start = cursor + rel_start;
        let Some(rel_gt) = lower[abs_start..].find('>') else {
            break;
        };
        let content_start = abs_start + rel_gt + 1;
        let Some(rel_end) = lower[content_start..].find(&close_tag) else {
            break;
        };
        let content_end = content_start + rel_end;
        results.push(&html[content_start..content_end]);
        cursor = content_end + close_tag.len();
    }

    results
}

fn parse_first_number(text: &str) -> Option<f64> {
    let mut num = String::new();
    let mut started = false;
    for ch in text.chars() {
        if ch.is_ascii_digit() || (started && (ch == '.' || ch == ',')) {
            started = true;
            num.push(if ch == ',' { '.' } else { ch });
        } else if started {
            break;
        }
    }
    num.parse::<f64>().ok()
}

fn resolve_url(base: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else if href.starts_with('/') {
        let base_origin = base
            .split("://")
            .nth(1)
            .and_then(|s| s.split('/').next())
            .unwrap_or("cycling.vangestel.online");
        format!("https://{base_origin}{href}")
    } else {
        format!("{}/{href}", base.trim_end_matches('/'))
    }
}

pub fn parse_vangestel_html(html: &str) -> Vec<CatalogEntry> {
    let mut entries = Vec::new();
    for row in extract_tag_segments(html, "tr") {
        let cells = extract_tag_segments(row, "td");
        if cells.len() < 3 {
            continue;
        }

        let name = strip_html_tags(cells[0]);
        if name.len() < 3 {
            continue;
        }

        let href = cells.iter().find_map(|c| extract_first_href(c));
        let download_url = href
            .as_deref()
            .filter(|h| h.ends_with(".zip") || h.ends_with(".rlv") || h.ends_with(".mp4"))
            .map(|h| resolve_url(VANGESTEL_CATALOG_URL, h));
        let page_url = href
            .as_deref()
            .map(|h| resolve_url(VANGESTEL_CATALOG_URL, h))
            .unwrap_or_else(|| VANGESTEL_CATALOG_URL.to_string());

        let mut distance_m = 0.0;
        let mut elevation_gain_m = 0.0;
        let mut size_label = "RLV".to_string();
        let mut codec = "H.264 MP4".to_string();
        let mut country = "Europe".to_string();

        for cell in &cells[1..] {
            let text = strip_html_tags(cell);
            let low = text.to_ascii_lowercase();
            if low.contains("km") && distance_m == 0.0 {
                if let Some(km) = parse_first_number(&text) {
                    distance_m = km * 1000.0;
                }
            } else if (low.contains("hm") || low.ends_with(" m") || low.contains("d+"))
                && elevation_gain_m == 0.0
            {
                if let Some(m) = parse_first_number(&text) {
                    elevation_gain_m = m;
                }
            } else if low.contains("gb") || low.contains("mb") || low.contains("go") {
                size_label = text.clone();
            } else if low == "av1" || low.contains("av1") {
                codec = "AV1".to_string();
            } else if low.contains("hevc") || low.contains("h265") || low.contains("h.265") {
                codec = "H.265 HEVC".to_string();
            } else if low.contains("h264") || low.contains("h.264") || low.contains("avc") {
                codec = "H.264 MP4".to_string();
            } else if low.contains("france") || low == "fr" {
                country = "France".to_string();
            } else if low.contains("germany") || low.contains("deutsch") {
                country = "Allemagne".to_string();
            } else if low.contains("belg")
                || low.contains("neder")
                || low.contains("spain")
                || low.contains("ital")
                || low.contains("swiss")
                || low.contains("austria")
            {
                country = text.clone();
            }
        }

        if distance_m <= 0.0 {
            distance_m = 15_000.0;
        }
        let difficulty = if elevation_gain_m >= 500.0 {
            Difficulty::Montagne
        } else if elevation_gain_m >= 150.0 {
            Difficulty::Vallonne
        } else {
            Difficulty::Plat
        };

        entries.push(CatalogEntry {
            id: format!("vg-{}", slugify(&name)),
            name,
            region: country.clone(),
            country,
            distance_m,
            elevation_gain_m,
            difficulty,
            codec,
            size_label,
            source_name: "Van Gestel RLV".to_string(),
            page_url,
            download_url,
            installed: false,
        });
    }

    entries
}

pub async fn fetch_catalog(
    library: &RouteLibrary,
    custom_index_url: Option<&str>,
) -> Vec<CatalogEntry> {
    let client = reqwest::Client::builder()
        .user_agent("Veloway/0.1 (indoor cycling simulator)")
        .timeout(Duration::from_secs(8))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let mut entries = Vec::new();
    let mut seen = HashSet::new();

    if let Some(index_url) = custom_index_url {
        if let Ok(resp) = client.get(index_url).send().await {
            if resp.status().is_success() {
                if let Ok(items) = resp.json::<Vec<RemoteRouteDescription>>().await {
                    for item in items {
                        let distance_m = item
                            .distance_m
                            .or_else(|| item.distance_km.map(|km| km * 1000.0))
                            .unwrap_or(15_000.0);
                        let elevation_gain_m = item.elevation_gain_m.unwrap_or(0.0);
                        let difficulty = if elevation_gain_m >= 500.0 {
                            Difficulty::Montagne
                        } else if elevation_gain_m >= 150.0 {
                            Difficulty::Vallonne
                        } else {
                            Difficulty::Plat
                        };
                        let id = item.id.unwrap_or_else(|| slugify(&item.name));
                        if seen.insert(id.clone()) {
                            entries.push(CatalogEntry {
                                id,
                                name: item.name,
                                region: item.region.unwrap_or_else(|| "France".to_string()),
                                country: item.country.unwrap_or_else(|| "France".to_string()),
                                distance_m,
                                elevation_gain_m,
                                difficulty,
                                codec: item.codec.unwrap_or_else(|| "H.264 MP4".to_string()),
                                size_label: item.size_label.unwrap_or_else(|| "RLV".to_string()),
                                source_name: item
                                    .source_name
                                    .unwrap_or_else(|| "Catalogue personnalisé".to_string()),
                                page_url: item.page_url.unwrap_or_else(|| index_url.to_string()),
                                download_url: item.download_url,
                                installed: false,
                            });
                        }
                    }
                }
            }
        }
    }

    if let Ok(resp) = client.get(VANGESTEL_CATALOG_URL).send().await {
        if resp.status().is_success() {
            if let Ok(html) = resp.text().await {
                for entry in parse_vangestel_html(&html) {
                    if seen.insert(entry.id.clone()) {
                        entries.push(entry);
                    }
                }
            }
        }
    }

    for entry in curated_catalog_entries() {
        if seen.insert(entry.id.clone()) {
            entries.push(entry);
        }
    }

    let installed_ids: HashSet<String> = library
        .list_manifests()
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.id)
        .collect();

    for entry in &mut entries {
        let mapped_id = preset_route_id(&entry.id);
        entry.installed = installed_ids.contains(&entry.id) || installed_ids.contains(mapped_id);
    }

    entries
}

fn preset_route_id(catalog_id: &str) -> &str {
    match catalog_id {
        "preset-alpe-dhuez" => "alpe-dhuez-21-virages",
        "preset-corniche-dor" => "corniche-dor-esterel",
        "preset-col-du-galibier" => "col-du-galibier-lautaret",
        "preset-mont-ventoux" => "mont-ventoux-bedoin",
        "preset-gorges-du-verdon" => "gorges-du-verdon-cretes",
        other => other,
    }
}

fn build_preset_manifest(entry: &CatalogEntry) -> RouteManifest {
    match entry.id.as_str() {
        "preset-alpe-dhuez" => build_alpe_dhuez_manifest(),
        "preset-corniche-dor" => build_corniche_dor_manifest(),
        "preset-col-du-galibier" => build_galibier_manifest(),
        "preset-mont-ventoux" => build_ventoux_manifest(),
        "preset-gorges-du-verdon" => build_gorges_verdon_manifest(),
        _ => {
            let mut m = build_galibier_manifest();
            m.id = slugify(&entry.id);
            m.name = entry.name.clone();
            m.region = entry.region.clone();
            m.country = entry.country.clone();
            m
        }
    }
}

pub async fn install_catalog_entry<F>(
    entry: &CatalogEntry,
    library: &RouteLibrary,
    on_progress: F,
) -> Result<RouteManifest>
where
    F: Fn(DownloadProgress) + Send + Sync,
{
    if let Some(ref download_url) = entry.download_url {
        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Downloading,
            progress_pct: 5.0,
            message: format!("Téléchargement de {}…", entry.name),
        });

        let client = reqwest::Client::builder()
            .user_agent("Veloway/0.1 (indoor cycling simulator)")
            .timeout(Duration::from_secs(600))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let resp = client.get(download_url).send().await?;
        if !resp.status().is_success() {
            let msg = format!("Échec du téléchargement (HTTP {})", resp.status());
            on_progress(DownloadProgress {
                catalog_id: entry.id.clone(),
                status: DownloadStatus::Error,
                progress_pct: 0.0,
                message: msg.clone(),
            });
            return Err(VelowayError::InvalidRoute(msg));
        }

        let total_bytes = resp.content_length().unwrap_or(0);
        let mut received = 0u64;
        let mut bytes = Vec::new();
        let mut stream = resp.bytes_stream();

        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            received += chunk.len() as u64;
            bytes.extend_from_slice(&chunk);
            if total_bytes > 0 {
                let pct = ((received as f64 / total_bytes as f64) * 80.0).min(80.0);
                on_progress(DownloadProgress {
                    catalog_id: entry.id.clone(),
                    status: DownloadStatus::Downloading,
                    progress_pct: pct,
                    message: format!("Téléchargement ({:.0} %)…", pct),
                });
            }
        }

        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Extracting,
            progress_pct: 85.0,
            message: "Extraction de l'archive…".to_string(),
        });

        let route_id = slugify(&entry.id);
        let dir = library.route_dir(&route_id);
        fs::create_dir_all(&dir)?;

        let mut video_file: Option<String> = None;
        let mut parsed_points = None;

        let cursor = Cursor::new(bytes);
        let mut archive = zip::ZipArchive::new(cursor)?;
        for idx in 0..archive.len() {
            let mut file = archive.by_index(idx)?;
            if file.is_dir() {
                continue;
            }
            let raw_name = file.name().to_string();
            let lower = raw_name.to_ascii_lowercase();
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut file, &mut buf)?;

            if lower.ends_with(".mp4") || lower.ends_with(".mkv") || lower.ends_with(".webm") {
                let target = dir.join("video.mp4");
                let mut out = fs::File::create(&target)?;
                out.write_all(&buf)?;
                video_file = Some("video.mp4".to_string());
            } else if lower.ends_with(".epm") || lower.ends_with(".xml") {
                if let Ok(text) = String::from_utf8(buf) {
                    if let Ok(pts) = parse_epm_or_rlv_xml(&text) {
                        parsed_points = Some(pts);
                    }
                }
            } else if lower.ends_with(".gpx") && parsed_points.is_none() {
                if let Ok(text) = String::from_utf8(buf) {
                    if let Ok(pts) = parse_gpx(&text) {
                        parsed_points = Some(pts);
                    }
                }
            }
        }

        let mut points = parsed_points.ok_or_else(|| {
            VelowayError::InvalidRoute(
                "Archive ZIP sans fichier EPM, XML ou GPX valide".to_string(),
            )
        })?;
        let stats = compute_grades_and_gain(&mut points);
        let distance_m = points.last().map(|p| p.dist_m).unwrap_or(entry.distance_m);

        let manifest = RouteManifest {
            id: route_id.clone(),
            name: entry.name.clone(),
            region: entry.region.clone(),
            country: entry.country.clone(),
            visual_mode: if video_file.is_some() {
                VisualMode::Video
            } else {
                VisualMode::StreetView
            },
            distance_m,
            elevation_gain_m: stats.total_gain_m,
            max_grade_pct: stats.max_grade_pct,
            avg_grade_pct: stats.avg_grade_pct,
            difficulty: stats.difficulty,
            video_file,
            thumbnail_file: Some("thumb.svg".to_string()),
            points,
        };

        let svg = generate_route_thumbnail_svg(&manifest);
        fs::write(dir.join("thumb.svg"), svg)?;
        library.save_manifest(&manifest)?;

        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Ready,
            progress_pct: 100.0,
            message: "Parcours installé".to_string(),
        });
        return Ok(manifest);
    }

    on_progress(DownloadProgress {
        catalog_id: entry.id.clone(),
        status: DownloadStatus::Downloading,
        progress_pct: 25.0,
        message: format!("Préparation de {}…", entry.name),
    });

    let mut manifest = build_preset_manifest(entry);
    let dir = library.route_dir(&manifest.id);
    fs::create_dir_all(&dir)?;

    on_progress(DownloadProgress {
        catalog_id: entry.id.clone(),
        status: DownloadStatus::Extracting,
        progress_pct: 65.0,
        message: "Résolution des panoramas Panoramax…".to_string(),
    });

    let panoramax = PanoramaxClient::new();
    let _ = tokio::time::timeout(
        Duration::from_secs(4),
        panoramax.populate_route_panoramas(&mut manifest.points, 250.0),
    )
    .await;

    let svg = generate_route_thumbnail_svg(&manifest);
    fs::write(dir.join("thumb.svg"), svg)?;
    library.save_manifest(&manifest)?;

    on_progress(DownloadProgress {
        catalog_id: entry.id.clone(),
        status: DownloadStatus::Ready,
        progress_pct: 100.0,
        message: "Parcours installé".to_string(),
    });

    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vangestel_style_html_table() {
        let html = r#"
        <table>
          <tr><th>Route</th><th>Country</th><th>Distance</th><th>Elevation</th><th>Size</th></tr>
          <tr>
            <td><a href="downloads/col-des-aravis.zip">Col des Aravis</a></td>
            <td>France</td>
            <td>19.2 km</td>
            <td>880 hm</td>
            <td>1.8 GB H.264</td>
          </tr>
        </table>
        "#;

        let parsed = parse_vangestel_html(html);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "Col des Aravis");
        assert_eq!(parsed[0].country, "France");
        assert!((parsed[0].distance_m - 19_200.0).abs() < 1e-3);
        assert!((parsed[0].elevation_gain_m - 880.0).abs() < 1e-3);
        assert_eq!(parsed[0].difficulty, Difficulty::Montagne);
        assert!(parsed[0]
            .download_url
            .as_deref()
            .is_some_and(|u| u.ends_with("col-des-aravis.zip")));
    }

    #[test]
    fn curated_catalog_has_french_presets() {
        let entries = curated_catalog_entries();
        assert!(entries.iter().any(|e| e.id == "preset-mont-ventoux"));
        assert!(entries.iter().any(|e| e.id == "preset-alpe-dhuez"));
    }
}
