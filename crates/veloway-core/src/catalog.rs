use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Write};
use std::time::Duration;

use futures::StreamExt;
use serde::Deserialize;

use crate::demo::{
    build_alpe_dhuez_manifest, build_corniche_dor_manifest, build_galibier_manifest,
    build_gorges_verdon_manifest, build_snapped_manifest, build_ventoux_manifest,
    generate_route_thumbnail_svg, preset_waypoints,
};
use crate::elevation::{
    assign_slope_weighted_video_times, bearing_deg, compute_grades_and_gain, haversine_distance_m,
};
use crate::route::{
    parse_epm_or_rlv_xml, parse_gpx, slugify, PanoramaxClient, RouteLibrary, RouteManifest,
};
use crate::types::{
    CatalogEntry, Difficulty, DownloadProgress, DownloadStatus, RoutePoint, VisualMode,
};
use crate::{Result, VelowayError};

pub const INCYCLIST_PUBLIC_API: &str = "https://dlws.incyclist.com/api/v1/routes";
pub const MEISTERLAMPE_API: &str = "https://meisterlampe0082.ebeling-hoppe.de/rlv/api/v1/routes";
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncyclistListRoute {
    id: String,
    title: String,
    #[serde(default)]
    distance: Option<f64>,
    #[serde(default)]
    elevation: Option<f64>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    preview_url: Option<String>,
    #[serde(default)]
    provider: Option<IncyclistProvider>,
    #[serde(default)]
    video: Option<IncyclistVideoInfo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncyclistProvider {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncyclistVideoInfo {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    format: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncyclistDetailRoute {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    distance: Option<f64>,
    #[serde(default)]
    elevation: Option<f64>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    preview_url: Option<String>,
    #[serde(default)]
    points: Option<Vec<IncyclistPoint>>,
    #[serde(default)]
    decoded: Option<Vec<IncyclistPoint>>,
    #[serde(default)]
    video: Option<IncyclistDetailVideo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncyclistPoint {
    #[serde(default)]
    lat: Option<f64>,
    #[serde(default, alias = "lon")]
    lng: Option<f64>,
    #[serde(default)]
    elevation: Option<f64>,
    #[serde(default)]
    route_distance: Option<f64>,
    #[serde(default)]
    distance: Option<f64>,
    #[serde(default)]
    slope: Option<f64>,
    #[serde(default)]
    heading: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncyclistDetailVideo {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    mappings: Vec<IncyclistVideoMapping>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IncyclistVideoMapping {
    #[serde(default)]
    time: Option<f64>,
    #[serde(default)]
    distance: Option<f64>,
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
    ]
}

fn map_country_code(code: Option<&str>, title: &str) -> String {
    let normalized = code.unwrap_or("").trim().to_ascii_lowercase();
    match normalized.as_str() {
        "fr" | "france" => "France".to_string(),
        "de" | "germany" | "deutschland" | "allemagne" => "Allemagne".to_string(),
        "be" | "belgium" | "belgique" => "Belgique".to_string(),
        "it" | "italy" | "italie" => "Italie".to_string(),
        "gr" | "greece" | "grece" | "grèce" => "Grèce".to_string(),
        "es" | "spain" | "espagne" => "Espagne".to_string(),
        "ch" | "switzerland" | "suisse" => "Suisse".to_string(),
        "at" | "austria" | "autriche" => "Autriche".to_string(),
        "nl" | "netherlands" | "pays-bas" => "Pays-Bas".to_string(),
        "" => {
            let upper = title.to_ascii_uppercase();
            if upper.starts_with("FR_") || upper.starts_with("FR ") {
                "France".to_string()
            } else if upper.starts_with("DE_") || upper.starts_with("DE ") {
                "Allemagne".to_string()
            } else if upper.starts_with("BE_") || upper.starts_with("BE ") {
                "Belgique".to_string()
            } else if upper.starts_with("IT_") || upper.starts_with("IT ") {
                "Italie".to_string()
            } else if upper.starts_with("GR_") || upper.starts_with("GR ") {
                "Grèce".to_string()
            } else {
                "Europe".to_string()
            }
        }
        other => other.to_uppercase(),
    }
}

fn normalize_incyclist_title(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("LaonParis") {
        "Laon – Paris".to_string()
    } else {
        trimmed.to_string()
    }
}

fn infer_region_for_title(title: &str, country: &str) -> String {
    let lower = title.to_ascii_lowercase();
    if lower.contains("menglonnais") {
        "Drôme · Vercors".to_string()
    } else if lower.contains("landes") {
        "Landes · Nouvelle-Aquitaine".to_string()
    } else if lower.contains("laon") && lower.contains("paris") {
        "Aisne · Île-de-France".to_string()
    } else if lower.contains("nienstedter") || lower.contains("deister") {
        "Basse-Saxe · Deister".to_string()
    } else if lower.contains("polygyros") {
        "Chalcidique".to_string()
    } else if lower.contains("arnbach") {
        "Bavière".to_string()
    } else {
        country.to_string()
    }
}

fn is_playable_mp4_url(url: &str) -> bool {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    let path_part = lower.split(['?', '#']).next().unwrap_or("");
    (lower.starts_with("https://") || lower.starts_with("http://")) && path_part.ends_with(".mp4")
}

fn parse_incyclist_api_list(
    items: Vec<IncyclistListRoute>,
    base_api_url: &str,
    id_prefix: &str,
    source_name: &str,
    default_page_url: &str,
) -> Vec<CatalogEntry> {
    let mut entries = Vec::new();
    for item in items {
        let has_playable_mp4 = item
            .video
            .as_ref()
            .and_then(|v| v.url.as_deref())
            .is_some_and(is_playable_mp4_url);
        if !has_playable_mp4 {
            continue;
        }
        if item
            .video
            .as_ref()
            .and_then(|v| v.format.as_deref())
            .is_some_and(|fmt| fmt.eq_ignore_ascii_case("mov"))
        {
            continue;
        }

        let name = normalize_incyclist_title(&item.title);
        let country = map_country_code(item.country.as_deref(), &name);
        let region = infer_region_for_title(&name, &country);
        let distance_m = item.distance.unwrap_or(15_000.0).max(100.0);
        let elevation_gain_m = item.elevation.unwrap_or(0.0).max(0.0);
        let difficulty = if elevation_gain_m >= 500.0 {
            Difficulty::Montagne
        } else if elevation_gain_m >= 150.0 {
            Difficulty::Vallonne
        } else {
            Difficulty::Plat
        };
        let page_url = item
            .provider
            .as_ref()
            .and_then(|p| p.url.clone())
            .filter(|u| u.starts_with("http"))
            .or_else(|| item.preview_url.clone().filter(|u| u.starts_with("http")))
            .unwrap_or_else(|| default_page_url.to_string());

        entries.push(CatalogEntry {
            id: format!("{id_prefix}-{}", item.id),
            name,
            region,
            country,
            distance_m,
            elevation_gain_m,
            difficulty,
            codec: "H.264 Streaming".to_string(),
            size_label: "Streaming HD".to_string(),
            source_name: source_name.to_string(),
            page_url,
            download_url: Some(format!(
                "{}/{}",
                base_api_url.trim_end_matches('/'),
                item.id
            )),
            installed: false,
        });
    }

    if id_prefix == "incyclist" {
        entries.sort_by_key(|entry| {
            let lower = entry.name.to_ascii_lowercase();
            let fr_rank = if lower.contains("menglonnais") {
                0u8
            } else if lower.contains("landes") {
                1u8
            } else if lower.contains("laon") {
                2u8
            } else if entry.country == "France" {
                3u8
            } else {
                4u8
            };
            (fr_rank, entry.name.clone())
        });
    }

    entries
}

fn interpolate_video_mapping(table: &[(f64, f64)], dist_m: f64) -> Option<f64> {
    if table.is_empty() {
        return None;
    }
    if table.len() == 1 || dist_m <= table[0].0 {
        return Some(table[0].1);
    }
    let last = table[table.len() - 1];
    if dist_m >= last.0 {
        return Some(last.1);
    }
    let idx = table
        .partition_point(|&(d, _)| d <= dist_m)
        .clamp(1, table.len() - 1);
    let (d0, t0) = table[idx - 1];
    let (d1, t1) = table[idx];
    if (d1 - d0).abs() < 1e-6 {
        Some(t0)
    } else {
        let frac = (dist_m - d0) / (d1 - d0);
        Some(t0 + (t1 - t0) * frac)
    }
}

fn build_manifest_from_incyclist_detail(
    detail: IncyclistDetailRoute,
    id_slug: &str,
    fallback_title: &str,
    fallback_country: &str,
    fallback_video_url: Option<&str>,
    fallback_preview_url: Option<&str>,
) -> Result<RouteManifest> {
    let video_url = detail
        .video
        .as_ref()
        .and_then(|v| v.url.as_deref())
        .filter(|u| is_playable_mp4_url(u))
        .or_else(|| fallback_video_url.filter(|u| is_playable_mp4_url(u)))
        .map(ToString::to_string)
        .ok_or_else(|| {
            VelowayError::InvalidRoute(
                "Aucune URL vidéo MP4 valide pour ce parcours streaming".to_string(),
            )
        })?;

    let preview_url = detail
        .preview_url
        .as_deref()
        .filter(|u| u.starts_with("http"))
        .or_else(|| fallback_preview_url.filter(|u| u.starts_with("http")))
        .map(ToString::to_string);

    let raw_points = detail.points.or(detail.decoded).unwrap_or_default();
    if raw_points.len() < 2 {
        return Err(VelowayError::InvalidRoute(
            "Le parcours API ne contient pas assez de points GPS".to_string(),
        ));
    }

    let mut points = Vec::with_capacity(raw_points.len());
    let mut cum_dist = 0.0_f64;
    let mut prev_coords: Option<(f64, f64)> = None;
    let mut has_explicit_slopes = false;

    for raw in &raw_points {
        let lat = raw.lat.unwrap_or(0.0);
        let lon = raw.lng.unwrap_or(0.0);
        let dist_m = if let Some(rd) = raw.route_distance.filter(|d| d.is_finite() && *d >= 0.0) {
            cum_dist = cum_dist.max(rd);
            cum_dist
        } else if let Some(step) = raw.distance.filter(|d| d.is_finite() && *d >= 0.0) {
            cum_dist += step;
            cum_dist
        } else if let Some((plat, plon)) = prev_coords {
            cum_dist += haversine_distance_m(plat, plon, lat, lon);
            cum_dist
        } else {
            0.0
        };
        prev_coords = Some((lat, lon));

        let slope = raw
            .slope
            .filter(|s| s.is_finite())
            .map(|s| s.clamp(-25.0, 25.0));
        if slope.is_some_and(|s| s.abs() > 1e-4) {
            has_explicit_slopes = true;
        }

        let alt_m = raw.elevation.filter(|e| e.is_finite()).unwrap_or(0.0);
        let heading = raw
            .heading
            .filter(|h| h.is_finite())
            .map(|h| h.rem_euclid(360.0))
            .unwrap_or(f64::NAN);

        points.push(RoutePoint {
            dist_m,
            lat,
            lon,
            alt_m,
            grade_pct: slope.unwrap_or(0.0),
            bearing_deg: heading,
            video_sec: None,
            pano_url: None,
        });
    }

    for i in 0..points.len() {
        if !points[i].bearing_deg.is_finite() {
            if i + 1 < points.len() {
                points[i].bearing_deg = bearing_deg(
                    points[i].lat,
                    points[i].lon,
                    points[i + 1].lat,
                    points[i + 1].lon,
                );
            } else if i > 0 {
                points[i].bearing_deg = points[i - 1].bearing_deg;
            } else {
                points[i].bearing_deg = 0.0;
            }
        }
    }

    let (elevation_gain_m, max_grade_pct, avg_grade_pct, difficulty) = if has_explicit_slopes {
        let mut max_g = 0.0_f64;
        for pt in &points {
            if pt.grade_pct > max_g {
                max_g = pt.grade_pct;
            }
        }
        let mut gain = 0.0_f64;
        let mut ref_alt = points[0].alt_m;
        for pt in &points[1..] {
            if pt.alt_m >= ref_alt + 1.5 {
                gain += pt.alt_m - ref_alt;
                ref_alt = pt.alt_m;
            } else if pt.alt_m <= ref_alt - 1.5 {
                ref_alt = pt.alt_m;
            }
        }
        let total_gain = if gain > 1.0 {
            gain
        } else {
            detail.elevation.unwrap_or(0.0).max(0.0)
        };
        let total_dist = points
            .last()
            .map(|p| p.dist_m)
            .unwrap_or(detail.distance.unwrap_or(1.0))
            .max(1.0);
        let avg_g = (total_gain / total_dist) * 100.0;
        let gain_per_km = total_gain / (total_dist / 1000.0);
        let diff = if total_gain >= 500.0 || max_g >= 9.0 || gain_per_km >= 30.0 {
            Difficulty::Montagne
        } else if total_gain >= 150.0 || max_g >= 5.0 || gain_per_km >= 10.0 {
            Difficulty::Vallonne
        } else {
            Difficulty::Plat
        };
        (total_gain, max_g, avg_g, diff)
    } else {
        let stats = compute_grades_and_gain(&mut points);
        (
            stats.total_gain_m,
            stats.max_grade_pct,
            stats.avg_grade_pct,
            stats.difficulty,
        )
    };

    let mut mapping_table: Vec<(f64, f64)> = detail
        .video
        .as_ref()
        .map(|v| {
            let mut pairs = Vec::with_capacity(v.mappings.len());
            for m in &v.mappings {
                if let (Some(d), Some(t)) = (m.distance, m.time) {
                    if d.is_finite() && t.is_finite() && d >= 0.0 && t >= 0.0 {
                        pairs.push((d, t));
                    }
                }
            }
            pairs
        })
        .unwrap_or_default();
    mapping_table.sort_by(|a, b| a.0.total_cmp(&b.0));

    let distance_m = points
        .last()
        .map(|p| p.dist_m)
        .filter(|&d| d > 0.0)
        .or(detail.distance)
        .unwrap_or(0.0);

    if mapping_table.len() >= 2 {
        for pt in &mut points {
            pt.video_sec = interpolate_video_mapping(&mapping_table, pt.dist_m);
        }
    } else {
        let est_duration = (distance_m / 6.5).max(60.0);
        assign_slope_weighted_video_times(&mut points, est_duration);
    }

    let raw_title = detail
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(fallback_title);
    let name = normalize_incyclist_title(raw_title);

    let mapped_country = map_country_code(detail.country.as_deref(), &name);
    let country = if mapped_country == "Europe" && !fallback_country.trim().is_empty() {
        fallback_country.to_string()
    } else {
        mapped_country
    };
    let region = infer_region_for_title(&name, &country);

    Ok(RouteManifest {
        id: slugify(id_slug),
        name,
        region,
        country,
        visual_mode: VisualMode::Video,
        distance_m,
        elevation_gain_m,
        max_grade_pct,
        avg_grade_pct,
        difficulty,
        video_file: None,
        video_url: Some(video_url),
        thumbnail_file: Some("thumb.svg".to_string()),
        thumbnail_url: preview_url,
        points,
    })
}

pub async fn install_incyclist_api_route(
    detail_url: &str,
    id_slug: &str,
    fallback_title: &str,
    fallback_country: &str,
    fallback_video_url: Option<&str>,
    fallback_preview_url: Option<&str>,
    library: &RouteLibrary,
) -> Result<RouteManifest> {
    let client = reqwest::Client::builder()
        .user_agent("Veloway/0.1 (indoor cycling simulator)")
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let resp = client.get(detail_url).send().await?;
    if !resp.status().is_success() {
        return Err(VelowayError::InvalidRoute(format!(
            "Échec de lecture du parcours API (HTTP {})",
            resp.status()
        )));
    }
    let detail: IncyclistDetailRoute = resp.json().await?;
    let manifest = build_manifest_from_incyclist_detail(
        detail,
        id_slug,
        fallback_title,
        fallback_country,
        fallback_video_url,
        fallback_preview_url,
    )?;

    let dir = library.route_dir(&manifest.id);
    fs::create_dir_all(&dir)?;
    let svg = generate_route_thumbnail_svg(&manifest);
    fs::write(dir.join("thumb.svg"), svg)?;
    library.save_manifest(&manifest)?;

    Ok(manifest)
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

fn extract_attr_values(html: &str, attr_name: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let mut values = Vec::new();
    let mut cursor = 0usize;

    while let Some(rel) = lower[cursor..].find(&needle) {
        let start = cursor + rel + needle.len();
        if start >= html.len() {
            break;
        }
        let rest = &html[start..];
        let Some(first) = rest.chars().next() else {
            break;
        };
        if first == '"' || first == '\'' {
            let after = &rest[1..];
            if let Some(end) = after.find(first) {
                values.push(after[..end].to_string());
                cursor = start + 1 + end + 1;
            } else {
                break;
            }
        } else {
            let end = rest
                .find(|c: char| c.is_whitespace() || c == '>')
                .unwrap_or(rest.len());
            values.push(rest[..end].to_string());
            cursor = start + end;
        }
    }

    values
}

fn extract_first_href(html: &str) -> Option<String> {
    extract_attr_values(html, "href").into_iter().next()
}

fn extract_first_zip_href(html: &str) -> Option<String> {
    extract_attr_values(html, "href").into_iter().find(|href| {
        let path = href
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        path.ends_with(".zip")
    })
}

fn extract_first_tn_image_src(html: &str) -> Option<String> {
    extract_attr_values(html, "src").into_iter().find(|src| {
        let lower = src.to_ascii_lowercase();
        lower.contains("_tn.jpg")
            || lower.contains("_tn.jpeg")
            || lower.contains("_tn.png")
            || lower.contains("_tn.webp")
    })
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
    if let Ok(base_url) = reqwest::Url::parse(base) {
        if let Ok(joined) = base_url.join(href) {
            return joined.to_string();
        }
    }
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
        let mut size_label = "Archive ZIP".to_string();
        let mut codec = "H.264 MP4".to_string();
        let mut country = if page_url.to_ascii_lowercase().contains("/france/") {
            "France".to_string()
        } else if page_url.to_ascii_lowercase().contains("/germany/") {
            "Allemagne".to_string()
        } else if page_url.to_ascii_lowercase().contains("/belgium/") {
            "Belgique".to_string()
        } else if page_url.to_ascii_lowercase().contains("/italy/") {
            "Italie".to_string()
        } else {
            "Europe".to_string()
        };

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

async fn fetch_incyclist_entries(
    client: &reqwest::Client,
    base_api_url: &str,
    id_prefix: &str,
    source_name: &str,
    default_page_url: &str,
) -> Vec<CatalogEntry> {
    let url = format!("{base_api_url}?type=video");
    let Ok(resp) = client.get(&url).send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(items) = resp.json::<Vec<IncyclistListRoute>>().await else {
        return Vec::new();
    };
    parse_incyclist_api_list(
        items,
        base_api_url,
        id_prefix,
        source_name,
        default_page_url,
    )
}

async fn fetch_vangestel_entries(client: &reqwest::Client) -> Vec<CatalogEntry> {
    let Ok(resp) = client.get(VANGESTEL_CATALOG_URL).send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(html) = resp.text().await else {
        return Vec::new();
    };
    parse_vangestel_html(&html)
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

    let (incyclist_entries, meisterlampe_entries, vangestel_entries) = tokio::join!(
        fetch_incyclist_entries(
            &client,
            INCYCLIST_PUBLIC_API,
            "incyclist",
            "Incyclist RLV",
            "https://incyclist.com/",
        ),
        fetch_incyclist_entries(
            &client,
            MEISTERLAMPE_API,
            "meisterlampe",
            "Meisterlampe RLV",
            "https://meisterlampe0082.ebeling-hoppe.de/rlv/",
        ),
        fetch_vangestel_entries(&client),
    );

    for entry in incyclist_entries {
        if seen.insert(entry.id.clone()) {
            entries.push(entry);
        }
    }

    for entry in meisterlampe_entries {
        if seen.insert(entry.id.clone()) {
            entries.push(entry);
        }
    }

    for entry in curated_catalog_entries() {
        if seen.insert(entry.id.clone()) {
            entries.push(entry);
        }
    }

    for entry in vangestel_entries {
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
        let slug_id = slugify(&entry.id);
        entry.installed = installed_ids.contains(&entry.id)
            || installed_ids.contains(mapped_id)
            || installed_ids.contains(&slug_id);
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

async fn resolve_vangestel_zip_and_thumb(
    client: &reqwest::Client,
    page_url: &str,
) -> Result<(String, Option<String>)> {
    let resp = client.get(page_url).send().await?;
    if !resp.status().is_success() {
        return Err(VelowayError::InvalidRoute(format!(
            "Page Van Gestel inaccessible (HTTP {})",
            resp.status()
        )));
    }
    let html = resp.text().await?;
    let zip_href = extract_first_zip_href(&html).ok_or_else(|| {
        VelowayError::InvalidRoute(
            "Aucun lien d'archive ZIP trouvé sur la page Van Gestel".to_string(),
        )
    })?;
    let zip_url = resolve_url(page_url, &zip_href);
    let thumb_url = extract_first_tn_image_src(&html).map(|src| resolve_url(page_url, &src));
    Ok((zip_url, thumb_url))
}

pub async fn install_catalog_entry<F>(
    entry: &CatalogEntry,
    library: &RouteLibrary,
    on_progress: F,
) -> Result<RouteManifest>
where
    F: Fn(DownloadProgress) + Send + Sync,
{
    if entry.id.starts_with("incyclist-") || entry.id.starts_with("meisterlampe-") {
        let detail_url = entry.download_url.as_deref().ok_or_else(|| {
            VelowayError::InvalidRoute("URL de détail API manquante pour ce parcours".to_string())
        })?;
        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Downloading,
            progress_pct: 25.0,
            message: format!("Récupération du profil et du flux HD de {}…", entry.name),
        });
        let manifest = match install_incyclist_api_route(
            detail_url,
            &entry.id,
            &entry.name,
            &entry.country,
            None,
            None,
            library,
        )
        .await
        {
            Ok(m) => m,
            Err(err) => {
                on_progress(DownloadProgress {
                    catalog_id: entry.id.clone(),
                    status: DownloadStatus::Error,
                    progress_pct: 0.0,
                    message: err.to_string(),
                });
                return Err(err);
            }
        };
        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Ready,
            progress_pct: 100.0,
            message: "Parcours streaming HD prêt".to_string(),
        });
        return Ok(manifest);
    }

    let mut resolved_zip_url = entry.download_url.clone();
    let mut scraped_thumb_url: Option<String> = None;

    if entry.id.starts_with("vg-") && resolved_zip_url.is_none() {
        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Downloading,
            progress_pct: 3.0,
            message: format!("Recherche de l'archive ZIP pour {}…", entry.name),
        });
        let scrape_client = reqwest::Client::builder()
            .user_agent("Veloway/0.1 (indoor cycling simulator)")
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        match resolve_vangestel_zip_and_thumb(&scrape_client, &entry.page_url).await {
            Ok((zip_url, thumb_url)) => {
                resolved_zip_url = Some(zip_url);
                scraped_thumb_url = thumb_url;
            }
            Err(err) => {
                on_progress(DownloadProgress {
                    catalog_id: entry.id.clone(),
                    status: DownloadStatus::Error,
                    progress_pct: 0.0,
                    message: err.to_string(),
                });
                return Err(err);
            }
        }
    }

    if let Some(ref download_url) = resolved_zip_url {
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
        let mut thumbnail_file: Option<String> = None;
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
            } else if thumbnail_file.is_none()
                && (lower.ends_with(".jpg")
                    || lower.ends_with(".jpeg")
                    || lower.ends_with(".png")
                    || lower.ends_with(".webp"))
            {
                let ext = if lower.ends_with(".png") {
                    "png"
                } else if lower.ends_with(".webp") {
                    "webp"
                } else {
                    "jpg"
                };
                let fname = format!("thumb.{ext}");
                let mut out = fs::File::create(dir.join(&fname))?;
                out.write_all(&buf)?;
                thumbnail_file = Some(fname);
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

        let final_thumb_file = thumbnail_file.unwrap_or_else(|| "thumb.svg".to_string());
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
            video_url: None,
            thumbnail_file: Some(final_thumb_file.clone()),
            thumbnail_url: scraped_thumb_url,
            points,
        };

        if final_thumb_file == "thumb.svg" {
            let svg = generate_route_thumbnail_svg(&manifest);
            fs::write(dir.join("thumb.svg"), svg)?;
        }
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
        message: format!("Préparation de la route réelle pour {}…", entry.name),
    });

    let base_manifest = build_preset_manifest(entry);
    let mut manifest = if let Some(waypoints) = preset_waypoints(&base_manifest.id) {
        build_snapped_manifest(
            &base_manifest.id,
            &base_manifest.name,
            &base_manifest.region,
            &base_manifest.country,
            waypoints,
        )
        .await
    } else {
        base_manifest
    };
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
        Duration::from_secs(8),
        panoramax.populate_window(&mut manifest.points, 0.0, 2000.0, 60.0),
    )
    .await;
    manifest.thumbnail_url = manifest.points.iter().find_map(|p| p.pano_url.clone());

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
    fn extracts_zip_and_thumbnail_from_vangestel_detail_page() {
        let html = r#"
        <html><body>
          <img src="../../../../img/source_drome_3_track.png" />
          <img src="../../../../img/source_drome_3_tn.jpg" />
          <a href="https://cycling.vangestel.online/rlv/FR_Source_Drome_Part_3.zip">Download ZIP</a>
        </body></html>
        "#;
        let base = "https://cycling.vangestel.online/indoor/videos/france/source-3/";
        let zip = extract_first_zip_href(html).expect("zip");
        assert_eq!(
            resolve_url(base, &zip),
            "https://cycling.vangestel.online/rlv/FR_Source_Drome_Part_3.zip"
        );
        let tn = extract_first_tn_image_src(html).expect("tn");
        assert_eq!(
            resolve_url(base, &tn),
            "https://cycling.vangestel.online/img/source_drome_3_tn.jpg"
        );
    }

    #[test]
    fn parses_incyclist_list_filters_mov_and_prioritizes_french_routes() {
        let json = r#"[
            {
                "id": "aaa",
                "title": "Hannover Mov",
                "distance": 25000,
                "elevation": 120,
                "country": "de",
                "video": { "url": "https://example.com/h.mov", "format": "mov" }
            },
            {
                "id": "bbb",
                "title": "GR_Polygyros",
                "distance": 40166,
                "elevation": 723,
                "country": "GR",
                "video": { "url": "https://videos.incyclist.com/GR_Polygyros.mp4", "format": "mp4" }
            },
            {
                "id": "ccc",
                "title": "No Video",
                "distance": 13000,
                "elevation": 770,
                "country": "IT",
                "video": { "format": "mp4" }
            },
            {
                "id": "ddd",
                "title": "Menglonnais",
                "distance": 11992,
                "elevation": 154,
                "country": "FR",
                "previewUrl": "https://cycling.vangestel.online/img/le_petit_menglonnais_preview.png",
                "video": { "url": "https://cycling.vangestel.online/incyclist/FR_Le_petit_Menglonnais.mp4", "format": "mp4" }
            }
        ]"#;

        let items: Vec<IncyclistListRoute> = serde_json::from_str(json).expect("parse list");
        let entries = parse_incyclist_api_list(
            items,
            INCYCLIST_PUBLIC_API,
            "incyclist",
            "Incyclist RLV",
            "https://incyclist.com/",
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "incyclist-ddd");
        assert_eq!(entries[0].country, "France");
        assert_eq!(entries[0].codec, "H.264 Streaming");
        assert_eq!(entries[0].size_label, "Streaming HD");
        assert_eq!(
            entries[0].download_url.as_deref(),
            Some("https://dlws.incyclist.com/api/v1/routes/ddd")
        );
        assert_eq!(entries[1].id, "incyclist-bbb");
        assert_eq!(entries[1].country, "Grèce");
    }

    #[test]
    fn builds_incyclist_detail_manifest_with_interpolated_video_mappings() {
        let json = r#"{
            "title": "Menglonnais",
            "distance": 200,
            "elevation": 20,
            "country": "FR",
            "previewUrl": "https://example.com/preview.png",
            "decoded": [
                { "lat": 44.660, "lng": 5.420, "elevation": 500.0, "routeDistance": 0.0, "slope": 2.0, "heading": 45.0 },
                { "lat": 44.661, "lng": 5.421, "elevation": 505.0, "routeDistance": 100.0, "slope": 5.0, "heading": 46.0 },
                { "lat": 44.662, "lng": 5.422, "elevation": 510.0, "routeDistance": 200.0, "slope": 5.0, "heading": 47.0 }
            ],
            "video": {
                "url": "https://example.com/ride.mp4",
                "mappings": [
                    { "time": 0.0, "distance": 0.0, "videoSpeed": 18.0 },
                    { "time": 20.0, "distance": 200.0, "videoSpeed": 18.0 }
                ]
            }
        }"#;
        let detail: IncyclistDetailRoute = serde_json::from_str(json).expect("detail");
        let manifest = build_manifest_from_incyclist_detail(
            detail,
            "incyclist-menglonnais",
            "Menglonnais",
            "France",
            None,
            None,
        )
        .expect("manifest");

        assert_eq!(manifest.visual_mode, VisualMode::Video);
        assert!(manifest.video_file.is_none());
        assert_eq!(
            manifest.video_url.as_deref(),
            Some("https://example.com/ride.mp4")
        );
        assert_eq!(
            manifest.thumbnail_url.as_deref(),
            Some("https://example.com/preview.png")
        );
        assert_eq!(manifest.points.len(), 3);
        assert!((manifest.points[1].video_sec.expect("video_sec") - 10.0).abs() < 1e-6);
        assert!((manifest.points[1].grade_pct - 5.0).abs() < 1e-6);
    }

    #[test]
    fn curated_catalog_has_french_presets() {
        let entries = curated_catalog_entries();
        assert!(entries.iter().any(|e| e.id == "preset-mont-ventoux"));
        assert!(entries.iter().any(|e| e.id == "preset-alpe-dhuez"));
    }
}
