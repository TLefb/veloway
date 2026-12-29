use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures::StreamExt;
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use crate::demo::generate_route_thumbnail_svg;
use crate::elevation::{
    assign_slope_weighted_video_times, bearing_deg, compute_grades_and_gain, haversine_distance_m,
    smooth_elevation_savgol_with_distances, ElevationStats,
};
use crate::french_catalog::{
    find_french_youtube_spec, french_youtube_catalog_entries, install_youtube_hd_route,
};
use crate::route::{parse_epm_or_rlv_xml, parse_gpx, slugify, RouteLibrary, RouteManifest};
use crate::types::{
    CatalogEntry, Difficulty, DownloadProgress, DownloadStatus, RoutePoint, VisualMode,
};
use crate::zip_stream::{
    find_zip_stream_spec, install_remote_zip_stream_route, zip_stream_catalog_entries,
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

#[derive(Debug, Clone)]
pub(crate) struct StreamingRouteTarget {
    pub id: String,
    pub detail_url: String,
    pub title: String,
    pub country: String,
    pub video_url: Option<String>,
    pub preview_url: Option<String>,
}

struct BuiltinStreamingSpec {
    id_prefix: &'static str,
    remote_id: &'static str,
    base_api_url: &'static str,
    source_name: &'static str,
    page_url: &'static str,
    name: &'static str,
    region: &'static str,
    country: &'static str,
    distance_m: f64,
    elevation_gain_m: f64,
    difficulty: Difficulty,
    video_url: &'static str,
    preview_url: &'static str,
}

const BUILTIN_STREAMING_SPECS: [BuiltinStreamingSpec; 16] = [
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "e28066cd-5c00-462f-97a5-07ce2e8e1aae",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://cycling.vangestel.online/img/le_petit_menglonnais_preview.png",
        name: "Le Petit Menglonnais — Vercors",
        region: "Drôme · Vercors",
        country: "France",
        distance_m: 11_992.0,
        elevation_gain_m: 154.0,
        difficulty: Difficulty::Vallonne,
        video_url: "https://cycling.vangestel.online/incyclist/FR_Le_petit_Menglonnais.mp4",
        preview_url: "https://cycling.vangestel.online/img/le_petit_menglonnais_preview.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "a07c62c0-61a0-4f81-b55f-e743b9245006",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://cycling.vangestel.online/indoor/videos/france/valdrome-1/",
        name: "Valdrôme 1 — Col de Prémol",
        region: "Drôme · Vercors",
        country: "France",
        distance_m: 22_646.0,
        elevation_gain_m: 518.0,
        difficulty: Difficulty::Montagne,
        video_url: "https://cycling.vangestel.online/incyclist/FR_Valdrome_Part_1.mp4",
        preview_url: "https://cycling.vangestel.online/img/valdrome_1_preview.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "63389bb8-0aee-4da3-8fca-4f55657c3c53",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://cycling.vangestel.online/indoor/videos/france/valdrome-2/",
        name: "Valdrôme 2 — Col du Fays & Col de Rossas",
        region: "Drôme · Vercors",
        country: "France",
        distance_m: 17_117.0,
        elevation_gain_m: 409.0,
        difficulty: Difficulty::Vallonne,
        video_url: "https://cycling.vangestel.online/incyclist/FR_Valdrome_Part_2.mp4",
        preview_url: "https://cycling.vangestel.online/img/valdrome_2_preview.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "8dbfa4c8-be36-4068-9ca1-cc9dcbfd42d7",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://cycling.vangestel.online/indoor/videos/france/valdrome-3/",
        name: "Valdrôme 3 — Claps de Luc",
        region: "Drôme · Vercors",
        country: "France",
        distance_m: 27_205.0,
        elevation_gain_m: 136.0,
        difficulty: Difficulty::Plat,
        video_url: "https://cycling.vangestel.online/incyclist/FR_Valdrome_Part_3.mp4",
        preview_url: "https://cycling.vangestel.online/img/valdrome_3_preview.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "5c33bda2-ba11-4687-a903-a4c0b2050a30",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://videos.incyclist.com/FR_Landes_preview.png",
        name: "Landes de Gascogne",
        region: "Landes · Nouvelle-Aquitaine",
        country: "France",
        distance_m: 51_928.0,
        elevation_gain_m: 121.0,
        difficulty: Difficulty::Plat,
        video_url: "https://videos.incyclist-cdn.com/FR_Landes.mp4",
        preview_url: "https://videos.incyclist.com/FR_Landes_preview.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "8e9678a733c344d7856b5d9b5c4f4511",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://www.reallifevideo.de/index.php",
        name: "Laon – Paris",
        region: "Aisne · Île-de-France",
        country: "France",
        distance_m: 99_111.0,
        elevation_gain_m: 885.0,
        difficulty: Difficulty::Montagne,
        video_url: "https://videos.incyclist-cdn.com/FR_LaonParis1k.mp4",
        preview_url: "https://videos.incyclist.com/FR_LaonParis_preview.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "79f144ccfb4f9cc26d619cb7672e7e2d",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://videos.incyclist.com/previews/CH_Sambuco_high_preview.png",
        name: "Lago del Sambuco — Alpes Suisses",
        region: "Tessin · Alpes",
        country: "Suisse",
        distance_m: 22_690.0,
        elevation_gain_m: 1_083.0,
        difficulty: Difficulty::Montagne,
        video_url: "https://videos.incyclist-cdn.com/CH_Sambuco_high.mp4",
        preview_url: "https://videos.incyclist.com/previews/CH_Sambuco_high_preview.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "effd6fd1-2661-42ad-ae12-75145ca59be2",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://videos.incyclist.com/previews/GR_Polygyros_preview.png",
        name: "Polygyros — Chalcidique",
        region: "Chalcidique",
        country: "Grèce",
        distance_m: 40_166.0,
        elevation_gain_m: 723.0,
        difficulty: Difficulty::Montagne,
        video_url: "https://videos.incyclist.com/GR_Polygyros.mp4",
        preview_url: "https://videos.incyclist.com/previews/GR_Polygyros_preview.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "meisterlampe",
        remote_id: "ff2a7a20-3b9b-4a55-be62-303b7e0b96ee",
        base_api_url: MEISTERLAMPE_API,
        source_name: "Meisterlampe RLV",
        page_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/",
        name: "Nienstedter Pass — Deister",
        region: "Basse-Saxe · Deister",
        country: "Allemagne",
        distance_m: 59_941.0,
        elevation_gain_m: 669.0,
        difficulty: Difficulty::Montagne,
        video_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/media/harkenbleck-deister-messenkamp/harkenbleck-deister-messenkamp.mp4",
        preview_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/media/harkenbleck-deister-messenkamp/harkenbleck-deister-messenkamp.webp",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "110a7b34e64e4a3981c0cdf5919362db",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://www.reallifevideo.de/index.php",
        name: "Aublain – Harcig — Ardennes",
        region: "Ardennes",
        country: "Belgique",
        distance_m: 49_591.0,
        elevation_gain_m: 476.0,
        difficulty: Difficulty::Vallonne,
        video_url: "https://videos.incyclist-cdn.com/BE_AublainHarcig.mp4",
        preview_url: "https://videos.incyclist.com/previews/aublain_mittel.jpg",
    },
    BuiltinStreamingSpec {
        id_prefix: "meisterlampe",
        remote_id: "f0415c43-db79-47e7-9583-a94e8aec9ada",
        base_api_url: MEISTERLAMPE_API,
        source_name: "Meisterlampe RLV",
        page_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/",
        name: "Boucle de Wilkenburg – Bennigsen",
        region: "Basse-Saxe · Deister",
        country: "Allemagne",
        distance_m: 32_847.0,
        elevation_gain_m: 370.0,
        difficulty: Difficulty::Vallonne,
        video_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/media/wilkenburg-bennigsen/wilkenburg-bennigsen.mp4",
        preview_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/media/wilkenburg-bennigsen/wilkenburg-bennigsen.jpg",
    },
    BuiltinStreamingSpec {
        id_prefix: "meisterlampe",
        remote_id: "8c4fcb54-2196-4a5a-9f6b-2a2da5be6c3e",
        base_api_url: MEISTERLAMPE_API,
        source_name: "Meisterlampe RLV",
        page_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/",
        name: "Colline du Benther Berg",
        region: "Basse-Saxe · Deister",
        country: "Allemagne",
        distance_m: 25_590.0,
        elevation_gain_m: 279.0,
        difficulty: Difficulty::Vallonne,
        video_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/media/benther-berg-gravel-hd/benther-berg-gravel-hd.mp4",
        preview_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/media/benther-berg-gravel-hd/benther-berg-gravel-hd.jpg",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "4585f3699b554424842f743d3177317f",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://videos.incyclist.com/DE_DeMeinweg1k.png",
        name: "Parc national De Meinweg",
        region: "Rhénanie",
        country: "Allemagne",
        distance_m: 61_368.0,
        elevation_gain_m: 237.0,
        difficulty: Difficulty::Vallonne,
        video_url: "https://videos.incyclist-cdn.com/DE_DeMeinweg1k.mp4",
        preview_url: "https://videos.incyclist.com/DE_DeMeinweg1k.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "20ef79b5-6ce0-4140-9d3e-3aa9ad728f36",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://www.reallifevideo.de/index.php",
        name: "Arnbach — Bavière",
        region: "Bavière",
        country: "Allemagne",
        distance_m: 11_722.0,
        elevation_gain_m: 202.0,
        difficulty: Difficulty::Vallonne,
        video_url: "https://videos.incyclist-cdn.com/DE_Arnbach.mp4",
        preview_url: "https://videos.incyclist.com/previews/DE_Arnbach_preview.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "incyclist",
        remote_id: "b5d1a383cc7244f0b862e432a45f49ef",
        base_api_url: INCYCLIST_PUBLIC_API,
        source_name: "Incyclist RLV",
        page_url: "https://www.reallifevideo.de/index.php",
        name: "Alblasserwaard — Pays-Bas",
        region: "Hollande-Méridionale",
        country: "Pays-Bas",
        distance_m: 47_502.0,
        elevation_gain_m: 128.0,
        difficulty: Difficulty::Plat,
        video_url: "https://videos.incyclist-cdn.com/NL_Alblasserward1k.mp4",
        preview_url: "https://videos.incyclist.com/NL_Alblasserward1k_preview.png",
    },
    BuiltinStreamingSpec {
        id_prefix: "meisterlampe",
        remote_id: "39be725e-d810-4b6f-af0f-93ff10ad939e",
        base_api_url: MEISTERLAMPE_API,
        source_name: "Meisterlampe RLV",
        page_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/",
        name: "Forêts de Hemmingen",
        region: "Basse-Saxe · Deister",
        country: "Allemagne",
        distance_m: 20_412.0,
        elevation_gain_m: 66.0,
        difficulty: Difficulty::Plat,
        video_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/media/rlv-gravel-hemmingen-buergerholz/rlv-gravel-hemmingen-buergerholz.mp4",
        preview_url: "https://meisterlampe0082.ebeling-hoppe.de/rlv/media/rlv-gravel-hemmingen-buergerholz/rlv-gravel-hemmingen-buergerholz.png",
    },
];

fn find_builtin_spec(catalog_id: &str) -> Option<&'static BuiltinStreamingSpec> {
    BUILTIN_STREAMING_SPECS.iter().find(|spec| {
        let id = format!("{}-{}", spec.id_prefix, spec.remote_id);
        id == catalog_id || slugify(&id) == catalog_id
    })
}

pub(crate) fn known_preview_url_for_id(route_id: &str) -> Option<&'static str> {
    find_builtin_spec(route_id).map(|spec| spec.preview_url)
}

pub(crate) fn known_video_url_for_id(route_id: &str) -> Option<&'static str> {
    find_builtin_spec(route_id).map(|spec| spec.video_url)
}

pub fn curated_catalog_entries() -> Vec<CatalogEntry> {
    let mut entries: Vec<CatalogEntry> = BUILTIN_STREAMING_SPECS
        .iter()
        .map(|spec| CatalogEntry {
            id: format!("{}-{}", spec.id_prefix, spec.remote_id),
            name: spec.name.to_string(),
            region: spec.region.to_string(),
            country: spec.country.to_string(),
            distance_m: spec.distance_m,
            elevation_gain_m: spec.elevation_gain_m,
            difficulty: spec.difficulty,
            codec: "H.264 1080p".to_string(),
            size_label: "Vidéo locale 1080p".to_string(),
            source_name: spec.source_name.to_string(),
            page_url: spec.page_url.to_string(),
            download_url: Some(format!("{}/{}", spec.base_api_url, spec.remote_id)),
            installed: false,
        })
        .collect();
    entries.extend(zip_stream_catalog_entries());
    sort_streaming_entries(&mut entries);
    entries
}

pub(crate) fn map_country_code(code: Option<&str>, title: &str) -> String {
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
        "" | "europe" => {
            let upper = title.to_ascii_uppercase();
            let lower = title.to_ascii_lowercase();
            if upper.starts_with("FR_")
                || upper.starts_with("FR ")
                || lower.contains("menglonnais")
                || lower.contains("valdrôme")
                || lower.contains("valdrome")
                || lower.contains("prémol")
                || lower.contains("premol")
                || lower.contains("claps de luc")
                || lower.contains("pennes")
                || lower.contains("landes")
                || (lower.contains("laon") && lower.contains("paris"))
            {
                "France".to_string()
            } else if upper.starts_with("DE_")
                || upper.starts_with("DE ")
                || lower.contains("arnbach")
                || lower.contains("bavière")
                || lower.contains("meinweg")
                || lower.contains("nienstedter")
                || lower.contains("deister")
                || lower.contains("hemmingen")
                || lower.contains("benther")
                || lower.contains("wilkenburg")
            {
                "Allemagne".to_string()
            } else if upper.starts_with("BE_")
                || upper.starts_with("BE ")
                || lower.contains("aublain")
                || lower.contains("harcig")
            {
                "Belgique".to_string()
            } else if upper.starts_with("IT_") || upper.starts_with("IT ") {
                "Italie".to_string()
            } else if upper.starts_with("GR_")
                || upper.starts_with("GR ")
                || lower.contains("polygyros")
            {
                "Grèce".to_string()
            } else if upper.starts_with("CH_")
                || upper.starts_with("CH ")
                || lower.contains("sambuco")
            {
                "Suisse".to_string()
            } else if upper.starts_with("NL_")
                || upper.starts_with("NL ")
                || lower.contains("alblasser")
            {
                "Pays-Bas".to_string()
            } else {
                "Europe".to_string()
            }
        }
        other => other.to_uppercase(),
    }
}

pub(crate) fn normalize_incyclist_title(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_lowercase();
    if lower.contains("menglonnais") {
        return "Le Petit Menglonnais — Vercors".to_string();
    }
    if lower.contains("valdrôme 1")
        || lower.contains("valdrome 1")
        || lower.contains("prémol")
        || lower.contains("premol")
    {
        return "Valdrôme 1 — Col de Prémol".to_string();
    }
    if lower.contains("valdrôme 2")
        || lower.contains("valdrome 2")
        || lower.contains("col du fays")
        || lower.contains("rossas")
    {
        return "Valdrôme 2 — Col du Fays & Col de Rossas".to_string();
    }
    if lower.contains("valdrôme 3")
        || lower.contains("valdrome 3")
        || lower.contains("claps de luc")
    {
        return "Valdrôme 3 — Claps de Luc".to_string();
    }
    if lower.contains("landes de gascogne") || lower == "fr_landes" {
        return "Landes de Gascogne".to_string();
    }
    if lower.contains("laonparis") || (lower.contains("laon") && lower.contains("paris")) {
        return "Laon – Paris".to_string();
    }
    if lower.contains("lago del sambuco") || lower.contains("sambuco") {
        return "Lago del Sambuco — Alpes Suisses".to_string();
    }
    if lower.contains("arnbach") {
        return "Arnbach — Bavière".to_string();
    }
    if lower.contains("polygyros") {
        return "Polygyros — Chalcidique".to_string();
    }
    if lower.contains("demeinweg") || lower.contains("de meinweg") {
        return "Parc national De Meinweg".to_string();
    }
    if lower.contains("aublainharcig") || (lower.contains("aublain") && lower.contains("harcig")) {
        return "Aublain – Harcig — Ardennes".to_string();
    }
    if lower.contains("alblasserward") || lower.contains("alblasserwaard") {
        return "Alblasserwaard — Pays-Bas".to_string();
    }
    if lower.contains("nienstedter pass") {
        return "Nienstedter Pass — Deister".to_string();
    }
    if lower.contains("hemmingen") && (lower.contains("bürgerholz") || lower.contains("burgerholz"))
    {
        return "Forêts de Hemmingen".to_string();
    }
    if lower.contains("benther berg") {
        return "Colline du Benther Berg".to_string();
    }
    if lower.contains("wilkenburg") {
        return "Boucle de Wilkenburg – Bennigsen".to_string();
    }
    if let Some(after_colon) = trimmed
        .strip_prefix("RLV ")
        .and_then(|rest| rest.split_once(':'))
        .map(|(_, right)| right.trim())
        .filter(|s| !s.is_empty())
    {
        return after_colon.to_string();
    }
    if trimmed.len() > 3
        && trimmed.as_bytes()[2] == b'_'
        && trimmed.as_bytes()[0].is_ascii_uppercase()
        && trimmed.as_bytes()[1].is_ascii_uppercase()
    {
        return trimmed[3..].replace('_', " ").trim().to_string();
    }
    trimmed.to_string()
}

pub(crate) fn infer_region_for_title(title: &str, country: &str) -> String {
    let lower = title.to_lowercase();
    if lower.contains("menglonnais")
        || lower.contains("rousset")
        || lower.contains("menée")
        || lower.contains("menee")
        || lower.contains("grimone")
        || lower.contains("pennes")
        || lower.contains("valdrôme")
        || lower.contains("valdrome")
        || lower.contains("drôme")
        || lower.contains("drome")
        || lower.contains("barnave")
        || lower.contains("roanne")
        || lower.contains("chamaloc")
        || lower.contains("combeau")
    {
        "Drôme · Vercors".to_string()
    } else if lower.contains("landes") {
        "Landes · Nouvelle-Aquitaine".to_string()
    } else if lower.contains("laon") && lower.contains("paris") {
        "Aisne · Île-de-France".to_string()
    } else if lower.contains("sambuco") {
        "Tessin · Alpes".to_string()
    } else if lower.contains("arnbach") {
        "Bavière".to_string()
    } else if lower.contains("polygyros") {
        "Chalcidique".to_string()
    } else if lower.contains("meinweg") {
        "Rhénanie".to_string()
    } else if lower.contains("aublain") || lower.contains("harcig") {
        "Ardennes".to_string()
    } else if lower.contains("alblasser") {
        "Hollande-Méridionale".to_string()
    } else if lower.contains("nienstedter")
        || lower.contains("deister")
        || lower.contains("hemmingen")
        || lower.contains("benther")
        || lower.contains("wilkenburg")
        || lower.contains("bennigsen")
    {
        "Basse-Saxe · Deister".to_string()
    } else if lower.contains("marburg")
        || lower.contains("lahntal")
        || lower.contains("rimberg")
        || lower.contains("wetterhöhe")
        || lower.contains("wetterhohe")
        || lower.contains("katzenbach")
    {
        "Hesse".to_string()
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
        let catalog_id = format!("{id_prefix}-{}", item.id);
        let has_playable_mp4 = item
            .video
            .as_ref()
            .and_then(|v| v.url.as_deref())
            .filter(|u| is_playable_mp4_url(u))
            .or_else(|| known_video_url_for_id(&catalog_id).filter(|u| is_playable_mp4_url(u)))
            .is_some();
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
        let country = map_country_code(item.country.as_deref(), &item.title);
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
            .or_else(|| find_builtin_spec(&catalog_id).map(|s| s.page_url.to_string()))
            .or_else(|| item.preview_url.clone().filter(|u| u.starts_with("http")))
            .unwrap_or_else(|| default_page_url.to_string());

        entries.push(CatalogEntry {
            id: catalog_id,
            name,
            region,
            country,
            distance_m,
            elevation_gain_m,
            difficulty,
            codec: "H.264 1080p".to_string(),
            size_label: "Vidéo locale 1080p".to_string(),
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

    sort_streaming_entries(&mut entries);

    entries
}

fn sort_streaming_entries(entries: &mut [CatalogEntry]) {
    entries.sort_by(|a, b| {
        let rank_of = |entry: &CatalogEntry| -> (u8, u8) {
            let lower = entry.name.to_lowercase();
            if entry.country == "France" {
                let fr_sub = if lower.contains("pennes") {
                    0u8
                } else if lower.contains("menglonnais") {
                    1u8
                } else if lower.contains("valdrôme 1") || lower.contains("valdrome 1") {
                    2u8
                } else if lower.contains("valdrôme 2") || lower.contains("valdrome 2") {
                    3u8
                } else if lower.contains("valdrôme 3") || lower.contains("valdrome 3") {
                    4u8
                } else if lower.contains("landes") {
                    5u8
                } else if lower.contains("laon") {
                    6u8
                } else {
                    7u8
                };
                (0u8, fr_sub)
            } else {
                (1u8, 0u8)
            }
        };
        let (a_tier, a_sub) = rank_of(a);
        let (b_tier, b_sub) = rank_of(b);
        a_tier
            .cmp(&b_tier)
            .then_with(|| a_sub.cmp(&b_sub))
            .then_with(|| b.elevation_gain_m.total_cmp(&a.elevation_gain_m))
            .then_with(|| a.name.cmp(&b.name))
    });
}

fn sort_vangestel_entries(entries: &mut [CatalogEntry]) {
    entries.sort_by(|a, b| {
        let country_rank = |country: &str| -> u8 {
            match country {
                "France" => 0,
                "Allemagne" => 1,
                _ => 2,
            }
        };
        country_rank(&a.country)
            .cmp(&country_rank(&b.country))
            .then_with(|| b.elevation_gain_m.total_cmp(&a.elevation_gain_m))
            .then_with(|| a.name.cmp(&b.name))
    });
}

fn interpolate_video_mapping(table: &[(f64, f64)], dist_m: f64) -> Option<f64> {
    if table.is_empty() {
        return None;
    }
    if table.len() == 1 {
        return Some(table[0].1);
    }
    if dist_m <= table[0].0 {
        if table[0].0 > 0.0 && dist_m < table[0].0 {
            for pair in table.windows(2) {
                let dd = pair[1].0 - pair[0].0;
                let dt = pair[1].1 - pair[0].1;
                if dd > 1e-3 && dt > 1e-3 {
                    let speed = dd / dt;
                    return Some((table[0].1 - (table[0].0 - dist_m) / speed).max(0.0));
                }
            }
        }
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

fn resample_incyclist_points(points: &[RoutePoint], step_m: f64) -> Vec<RoutePoint> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let total_dist = points.last().map(|p| p.dist_m).unwrap_or(0.0);
    if total_dist < 1.0 {
        return points.to_vec();
    }

    let step = step_m.max(1.0);
    let mut targets = Vec::new();
    let mut d = 0.0;
    while d < total_dist {
        targets.push(d);
        d += step;
    }
    if targets.last().is_none_or(|last| (total_dist - *last) > 0.5) {
        targets.push(total_dist);
    }

    let mut out = Vec::with_capacity(targets.len());
    let mut seg_idx = 0usize;
    for target_d in targets {
        while seg_idx + 1 < points.len() - 1 && points[seg_idx + 1].dist_m < target_d {
            seg_idx += 1;
        }
        let p0 = &points[seg_idx];
        let p1 = &points[seg_idx + 1];
        let span = p1.dist_m - p0.dist_m;
        let t = if span > 1e-6 {
            ((target_d - p0.dist_m) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let video_sec = match (p0.video_sec, p1.video_sec) {
            (Some(v0), Some(v1)) => Some(v0 + (v1 - v0) * t),
            (Some(v0), None) => Some(v0),
            (None, Some(v1)) => Some(v1),
            (None, None) => None,
        };
        let pano_url = if t < 0.5 {
            p0.pano_url.clone().or_else(|| p1.pano_url.clone())
        } else {
            p1.pano_url.clone().or_else(|| p0.pano_url.clone())
        };
        out.push(RoutePoint {
            dist_m: target_d,
            lat: p0.lat + (p1.lat - p0.lat) * t,
            lon: p0.lon + (p1.lon - p0.lon) * t,
            alt_m: p0.alt_m + (p1.alt_m - p0.alt_m) * t,
            grade_pct: 0.0,
            bearing_deg: p0.bearing_deg,
            video_sec,
            pano_url,
        });
    }

    for i in 0..out.len() {
        if i + 1 < out.len() {
            if (out[i + 1].lat - out[i].lat).abs() > 1e-9
                || (out[i + 1].lon - out[i].lon).abs() > 1e-9
            {
                out[i].bearing_deg =
                    bearing_deg(out[i].lat, out[i].lon, out[i + 1].lat, out[i + 1].lon);
            }
        } else if i > 0 {
            out[i].bearing_deg = out[i - 1].bearing_deg;
        }
    }

    out
}

struct ParsedIncyclistPoint {
    dist_m: f64,
    lat: f64,
    lon: f64,
    alt_opt: Option<f64>,
    slope_opt: Option<f64>,
    heading: f64,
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
            VelowayError::InvalidRoute("Aucune URL vidéo MP4 valide pour ce parcours".to_string())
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

    let mut raw_parsed: Vec<ParsedIncyclistPoint> = Vec::with_capacity(raw_points.len());
    let mut cum_dist = 0.0_f64;
    let mut prev_coords: Option<(f64, f64)> = None;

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

        let alt_opt = raw.elevation.filter(|e| e.is_finite());
        let slope_opt = raw
            .slope
            .filter(|s| s.is_finite())
            .map(|s| s.clamp(-25.0, 25.0));
        let heading = raw
            .heading
            .filter(|h| h.is_finite())
            .map(|h| h.rem_euclid(360.0))
            .unwrap_or(f64::NAN);

        raw_parsed.push(ParsedIncyclistPoint {
            dist_m,
            lat,
            lon,
            alt_opt,
            slope_opt,
            heading,
        });
    }

    let total_dist = raw_parsed.last().map(|p| p.dist_m).unwrap_or(0.0);
    if !total_dist.is_finite() || total_dist > 1_000_000.0 {
        return Err(VelowayError::InvalidRoute(format!(
            "Distance totale du parcours API invalide ({total_dist:.0} m)"
        )));
    }

    let valid_eles: Vec<(usize, f64, f64)> = raw_parsed
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| p.alt_opt.map(|a| (idx, p.dist_m, a)))
        .collect();
    let has_any_elevation = !valid_eles.is_empty();

    let mut initial_points = Vec::with_capacity(raw_parsed.len());
    let mut integrated_alt = 0.0_f64;
    for (idx, p) in raw_parsed.iter().enumerate() {
        let alt_m = if let Some(alt) = p.alt_opt {
            alt
        } else if has_any_elevation {
            let pos = valid_eles.partition_point(|&(vi, _, _)| vi < idx);
            if pos == 0 {
                valid_eles[0].2
            } else if pos >= valid_eles.len() {
                valid_eles[valid_eles.len() - 1].2
            } else {
                let (_, d0, a0) = valid_eles[pos - 1];
                let (_, d1, a1) = valid_eles[pos];
                let span = d1 - d0;
                if span > 1e-6 {
                    a0 + (a1 - a0) * ((p.dist_m - d0) / span)
                } else {
                    0.5 * (a0 + a1)
                }
            }
        } else {
            if idx > 0 {
                let seg_d = (p.dist_m - raw_parsed[idx - 1].dist_m).max(0.0);
                let prev_g = raw_parsed[idx - 1].slope_opt.unwrap_or(0.0);
                let curr_g = p.slope_opt.unwrap_or(prev_g);
                integrated_alt += seg_d * (0.5 * (prev_g + curr_g) / 100.0);
            }
            integrated_alt
        };

        initial_points.push(RoutePoint {
            dist_m: p.dist_m,
            lat: p.lat,
            lon: p.lon,
            alt_m,
            grade_pct: 0.0,
            bearing_deg: p.heading,
            video_sec: None,
            pano_url: None,
        });
    }

    for i in 0..initial_points.len() {
        if !initial_points[i].bearing_deg.is_finite() {
            if i + 1 < initial_points.len() {
                initial_points[i].bearing_deg = bearing_deg(
                    initial_points[i].lat,
                    initial_points[i].lon,
                    initial_points[i + 1].lat,
                    initial_points[i + 1].lon,
                );
            } else if i > 0 {
                initial_points[i].bearing_deg = initial_points[i - 1].bearing_deg;
            } else {
                initial_points[i].bearing_deg = 0.0;
            }
        }
    }

    let mut points = resample_incyclist_points(&initial_points, 20.0);
    let dists: Vec<f64> = points.iter().map(|p| p.dist_m).collect();
    let alts: Vec<f64> = points.iter().map(|p| p.alt_m).collect();
    let smoothed = smooth_elevation_savgol_with_distances(&dists, &alts);
    for (pt, alt) in points.iter_mut().zip(smoothed) {
        pt.alt_m = alt;
    }

    let stats = compute_grades_and_gain(&mut points);
    let elevation_gain_m = if stats.total_gain_m > 1.0 || has_any_elevation {
        stats.total_gain_m
    } else {
        detail.elevation.unwrap_or(0.0).max(0.0)
    };
    let max_grade_pct = stats.max_grade_pct;
    let avg_grade_pct = stats.avg_grade_pct;
    let difficulty = stats.difficulty;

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

    let mapped_country = map_country_code(detail.country.as_deref(), raw_title);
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

    install_incyclist_api_route_with_client(
        &client,
        detail_url,
        id_slug,
        fallback_title,
        fallback_country,
        fallback_video_url,
        fallback_preview_url,
        library,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn install_incyclist_api_route_with_client(
    client: &reqwest::Client,
    detail_url: &str,
    id_slug: &str,
    fallback_title: &str,
    fallback_country: &str,
    fallback_video_url: Option<&str>,
    fallback_preview_url: Option<&str>,
    library: &RouteLibrary,
) -> Result<RouteManifest> {
    let resp = client.get(detail_url).send().await?;
    if !resp.status().is_success() {
        return Err(VelowayError::InvalidRoute(format!(
            "Échec de lecture du parcours API (HTTP {})",
            resp.status()
        )));
    }
    let detail: IncyclistDetailRoute = resp.json().await?;
    let spec_fallback_video =
        fallback_video_url.or_else(|| find_builtin_spec(id_slug).map(|s| s.video_url));
    let spec_fallback_preview =
        fallback_preview_url.or_else(|| find_builtin_spec(id_slug).map(|s| s.preview_url));
    let manifest = build_manifest_from_incyclist_detail(
        detail,
        id_slug,
        fallback_title,
        fallback_country,
        spec_fallback_video,
        spec_fallback_preview,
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

fn parse_elevation_meters(text: &str) -> Option<f64> {
    let mut token = String::new();
    let mut started = false;
    for ch in text.chars() {
        if ch.is_ascii_digit() || (started && (ch == '.' || ch == ',')) {
            started = true;
            token.push(ch);
        } else if started {
            break;
        }
    }
    if token.is_empty() {
        return None;
    }
    if let Some((left, right)) = token.split_once('.') {
        if !left.is_empty()
            && right.len() == 3
            && left.chars().all(|c| c.is_ascii_digit())
            && right.chars().all(|c| c.is_ascii_digit())
        {
            return format!("{left}{right}").parse::<f64>().ok();
        }
    }
    token.replace(',', ".").parse::<f64>().ok()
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
        let href_lower = href.as_deref().unwrap_or("").to_ascii_lowercase();
        if href_lower.contains("/indoor/tours/") {
            continue;
        }
        let has_tour_video_count = cells.iter().any(|c| {
            let t = strip_html_tags(c).to_ascii_lowercase();
            t.ends_with(" videos") || t.ends_with(" video")
        });
        if has_tour_video_count {
            continue;
        }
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
                if let Some(m) = parse_elevation_meters(&text) {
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

        let region = infer_region_for_title(&name, &country);
        entries.push(CatalogEntry {
            id: format!("vg-{}", slugify(&name)),
            name,
            region,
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

    sort_vangestel_entries(&mut entries);

    entries
}

fn parse_incyclist_streaming_targets(
    items: Vec<IncyclistListRoute>,
    base_api_url: &str,
    id_prefix: &str,
) -> Vec<StreamingRouteTarget> {
    let mut targets = Vec::new();
    for item in items {
        let id = format!("{id_prefix}-{}", item.id);
        let video_url = item
            .video
            .as_ref()
            .and_then(|v| v.url.as_deref())
            .filter(|u| is_playable_mp4_url(u))
            .or_else(|| known_video_url_for_id(&id).filter(|u| is_playable_mp4_url(u)))
            .map(ToString::to_string);
        if video_url.is_none() {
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
        let title = normalize_incyclist_title(&item.title);
        let country = map_country_code(item.country.as_deref(), &item.title);
        let preview_url = item
            .preview_url
            .filter(|u| u.starts_with("http"))
            .or_else(|| known_preview_url_for_id(&id).map(ToString::to_string));

        targets.push(StreamingRouteTarget {
            id,
            detail_url: format!("{}/{}", base_api_url.trim_end_matches('/'), item.id),
            title,
            country,
            video_url,
            preview_url,
        });
    }
    targets
}

async fn fetch_incyclist_targets_for_source(
    client: &reqwest::Client,
    base_api_url: &str,
    id_prefix: &str,
) -> Vec<StreamingRouteTarget> {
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
    parse_incyclist_streaming_targets(items, base_api_url, id_prefix)
}

fn builtin_targets_for_prefix(id_prefix: &str) -> Vec<StreamingRouteTarget> {
    BUILTIN_STREAMING_SPECS
        .iter()
        .filter(|spec| spec.id_prefix == id_prefix)
        .map(|spec| StreamingRouteTarget {
            id: format!("{}-{}", spec.id_prefix, spec.remote_id),
            detail_url: format!("{}/{}", spec.base_api_url, spec.remote_id),
            title: spec.name.to_string(),
            country: spec.country.to_string(),
            video_url: Some(spec.video_url.to_string()),
            preview_url: Some(spec.preview_url.to_string()),
        })
        .collect()
}

pub(crate) async fn fetch_playable_streaming_targets(
    client: &reqwest::Client,
) -> Vec<StreamingRouteTarget> {
    let (mut incyclist, mut meisterlampe) = tokio::join!(
        fetch_incyclist_targets_for_source(client, INCYCLIST_PUBLIC_API, "incyclist"),
        fetch_incyclist_targets_for_source(client, MEISTERLAMPE_API, "meisterlampe"),
    );

    if incyclist.is_empty() {
        incyclist = builtin_targets_for_prefix("incyclist");
    }
    if meisterlampe.is_empty() {
        meisterlampe = builtin_targets_for_prefix("meisterlampe");
    }

    let mut seen = HashSet::new();
    let mut combined = Vec::with_capacity(incyclist.len() + meisterlampe.len());
    for target in incyclist.into_iter().chain(meisterlampe) {
        if seen.insert(target.id.clone()) {
            combined.push(target);
        }
    }
    combined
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

    let mut streaming_entries = Vec::new();
    let incyclist_empty = incyclist_entries.is_empty();
    let meisterlampe_empty = meisterlampe_entries.is_empty();

    for entry in incyclist_entries {
        if seen.insert(entry.id.clone()) {
            streaming_entries.push(entry);
        }
    }

    for entry in meisterlampe_entries {
        if seen.insert(entry.id.clone()) {
            streaming_entries.push(entry);
        }
    }

    if incyclist_empty || meisterlampe_empty {
        for entry in curated_catalog_entries() {
            let matches_missing = (incyclist_empty && entry.id.starts_with("incyclist-"))
                || (meisterlampe_empty && entry.id.starts_with("meisterlampe-"));
            if matches_missing && seen.insert(entry.id.clone()) {
                streaming_entries.push(entry);
            }
        }
    }

    for entry in zip_stream_catalog_entries() {
        if seen.insert(entry.id.clone()) {
            streaming_entries.push(entry);
        }
    }

    sort_streaming_entries(&mut streaming_entries);
    entries.extend(streaming_entries);

    for entry in french_youtube_catalog_entries() {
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
        let slug_id = slugify(&entry.id);
        entry.installed = installed_ids.contains(&entry.id) || installed_ids.contains(&slug_id);
    }

    entries
}

async fn download_thumbnail_image(
    client: &reqwest::Client,
    thumb_url: &str,
    dir: &std::path::Path,
) -> Option<String> {
    let resp = client.get(thumb_url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    if bytes.is_empty() {
        return None;
    }
    let path_lower = thumb_url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = if path_lower.ends_with(".png") {
        "png"
    } else if path_lower.ends_with(".webp") {
        "webp"
    } else {
        "jpg"
    };
    let filename = format!("thumb.{ext}");
    fs::write(dir.join(&filename), &bytes).ok()?;
    Some(filename)
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct ExtractedZipRoute {
    video_file: Option<String>,
    thumbnail_file: Option<String>,
    parsed_points: Option<Vec<RoutePoint>>,
    from_epm_or_rlv: bool,
    xml_duration_sec: Option<f64>,
}

fn parse_vangestel_xml_duration(xml: &str) -> Option<f64> {
    let mut reader = Reader::from_str(xml);
    let mut current_tag = String::new();
    let mut framerate: Option<f64> = None;
    let mut start_frame: Option<f64> = None;
    let mut end_frame: Option<f64> = None;
    let mut explicit_duration: Option<f64> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let name = e.local_name();
                current_tag = String::from_utf8_lossy(name.as_ref()).to_ascii_lowercase();
                for attr in e.attributes().flatten() {
                    let key = attr.key.local_name();
                    if let Ok(val) = attr.unescape_value() {
                        if let Ok(num) = val.trim().replace(',', ".").parse::<f64>() {
                            if num.is_finite() {
                                if key.as_ref().eq_ignore_ascii_case(b"framerate")
                                    || key.as_ref().eq_ignore_ascii_case(b"fps")
                                {
                                    framerate = Some(num);
                                } else if key.as_ref().eq_ignore_ascii_case(b"duration")
                                    && num > 10.0
                                {
                                    explicit_duration = Some(num);
                                }
                            }
                        }
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if let Ok(text) = e.unescape() {
                    let parsed = text.trim().replace(',', ".").parse::<f64>().ok();
                    if let Some(val) = parsed.filter(|v| v.is_finite()) {
                        match current_tag.as_str() {
                            "framerate" => framerate = Some(val),
                            "start-frame" => start_frame = Some(val),
                            "end-frame" => end_frame = Some(val),
                            "duration" if val > 10.0 => explicit_duration = Some(val),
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

    if let (Some(fps), Some(end)) = (
        framerate.filter(|&f| f > 1.0),
        end_frame.filter(|&f| f > 0.0),
    ) {
        let start = start_frame.unwrap_or(0.0).max(0.0);
        let frames = (end - start).max(1.0);
        let duration = frames / fps;
        if duration.is_finite() && duration > 10.0 {
            return Some(duration);
        }
    }

    explicit_duration.filter(|&d| d.is_finite() && d > 10.0)
}

fn stats_from_explicit_grades(points: &mut [RoutePoint]) -> ElevationStats {
    let n = points.len();
    if n < 2 {
        return ElevationStats {
            total_gain_m: 0.0,
            total_loss_m: 0.0,
            max_grade_pct: 0.0,
            avg_grade_pct: 0.0,
            difficulty: Difficulty::Plat,
        };
    }

    let mut min_alt = f64::INFINITY;
    let mut max_alt = f64::NEG_INFINITY;
    for pt in points.iter() {
        min_alt = min_alt.min(pt.alt_m);
        max_alt = max_alt.max(pt.alt_m);
    }
    if (max_alt - min_alt) < 1e-3 {
        for i in 1..n {
            let seg_d = (points[i].dist_m - points[i - 1].dist_m).max(0.0);
            let seg_g = 0.5 * (points[i - 1].grade_pct + points[i].grade_pct);
            points[i].alt_m = points[i - 1].alt_m + seg_d * (seg_g / 100.0);
        }
    }

    let mut max_grade_pct = 0.0_f64;
    for pt in points.iter() {
        if pt.grade_pct > max_grade_pct {
            max_grade_pct = pt.grade_pct;
        }
    }

    let mut total_gain_m = 0.0;
    let mut total_loss_m = 0.0;
    let mut ref_alt = points[0].alt_m;
    for pt in &points[1..] {
        if pt.alt_m >= ref_alt + 1.5 {
            total_gain_m += pt.alt_m - ref_alt;
            ref_alt = pt.alt_m;
        } else if pt.alt_m <= ref_alt - 1.5 {
            total_loss_m += ref_alt - pt.alt_m;
            ref_alt = pt.alt_m;
        }
    }

    let total_dist = (points[n - 1].dist_m - points[0].dist_m).max(1.0);
    let avg_grade_pct = (total_gain_m / total_dist) * 100.0;
    let gain_per_km = total_gain_m / (total_dist / 1000.0);
    let difficulty = if total_gain_m >= 500.0 || max_grade_pct >= 9.0 || gain_per_km >= 30.0 {
        Difficulty::Montagne
    } else if total_gain_m >= 150.0 || max_grade_pct >= 5.0 || gain_per_km >= 10.0 {
        Difficulty::Vallonne
    } else {
        Difficulty::Plat
    };

    ElevationStats {
        total_gain_m,
        total_loss_m,
        max_grade_pct,
        avg_grade_pct,
        difficulty,
    }
}

struct RouteInstallRollbackGuard {
    library: RouteLibrary,
    route_id: String,
    armed: bool,
}

impl RouteInstallRollbackGuard {
    fn new(library: &RouteLibrary, route_id: String, armed: bool) -> Self {
        Self {
            library: library.clone(),
            route_id,
            armed,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RouteInstallRollbackGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.library.delete_route(&self.route_id);
        }
    }
}

fn resolve_catalog_route_id(entry: &CatalogEntry) -> String {
    if entry.id.starts_with("yt-") {
        find_french_youtube_spec(&entry.id)
            .map(|spec| spec.id.to_string())
            .unwrap_or_else(|| slugify(&entry.id))
    } else if entry.id.starts_with("zipstream-") {
        find_zip_stream_spec(&entry.id)
            .map(|spec| slugify(spec.id))
            .unwrap_or_else(|| slugify(&entry.id))
    } else {
        slugify(&entry.id)
    }
}

fn copy_zip_entry_cancellable<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    cancel: &crate::video_cache::RouteCancelToken,
) -> Result<()> {
    let mut buf = [0u8; 64 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(crate::video_cache::route_cancel_error());
        }
        let read_bytes = reader.read(&mut buf)?;
        if read_bytes == 0 {
            break;
        }
        writer.write_all(&buf[..read_bytes])?;
    }
    Ok(())
}

fn extract_zip_route_from_file(
    archive_path: &Path,
    dir: &Path,
    cancel: &crate::video_cache::RouteCancelToken,
) -> Result<ExtractedZipRoute> {
    if cancel.is_cancelled() {
        return Err(crate::video_cache::route_cancel_error());
    }
    let archive_file = fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(archive_file)?;
    let mut video_file: Option<String> = None;
    let mut thumbnail_file: Option<String> = None;
    let mut parsed_points = None;
    let mut from_epm_or_rlv = false;
    let mut xml_duration_sec: Option<f64> = None;

    for idx in 0..archive.len() {
        if cancel.is_cancelled() {
            return Err(crate::video_cache::route_cancel_error());
        }
        let mut file = archive.by_index(idx)?;
        if file.is_dir() {
            continue;
        }
        let lower = file.name().to_ascii_lowercase();

        if lower.ends_with(".mp4") || lower.ends_with(".mkv") || lower.ends_with(".webm") {
            let target = dir.join("video.mp4");
            let mut out = fs::File::create(&target)?;
            copy_zip_entry_cancellable(&mut file, &mut out, cancel)?;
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
            copy_zip_entry_cancellable(&mut file, &mut out, cancel)?;
            thumbnail_file = Some(fname);
        } else if lower.ends_with(".epm") || lower.ends_with(".xml") {
            let mut text = String::new();
            if file.read_to_string(&mut text).is_ok() {
                if xml_duration_sec.is_none() {
                    xml_duration_sec = parse_vangestel_xml_duration(&text);
                }
                if let Ok(pts) = parse_epm_or_rlv_xml(&text) {
                    parsed_points = Some(pts);
                    from_epm_or_rlv = true;
                }
            }
        } else if lower.ends_with(".gpx") && parsed_points.is_none() {
            let mut text = String::new();
            if file.read_to_string(&mut text).is_ok() {
                if let Ok(pts) = parse_gpx(&text) {
                    parsed_points = Some(pts);
                    from_epm_or_rlv = false;
                }
            }
        }
    }

    Ok(ExtractedZipRoute {
        video_file,
        thumbnail_file,
        parsed_points,
        from_epm_or_rlv,
        xml_duration_sec,
    })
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

async fn finalize_catalog_local_video<F>(
    entry_id: &str,
    entry_name: &str,
    manifest_id: &str,
    library: &RouteLibrary,
    cancel: &crate::video_cache::RouteCancelToken,
    on_progress: &F,
) -> Result<RouteManifest>
where
    F: Fn(DownloadProgress) + Send + Sync,
{
    if cancel.is_cancelled() {
        return Err(crate::video_cache::route_cancel_error());
    }

    on_progress(DownloadProgress {
        catalog_id: entry_id.to_string(),
        status: DownloadStatus::Downloading,
        progress_pct: 10.0,
        message: format!("Téléchargement de la vidéo locale de {entry_name}…"),
    });

    let catalog_id_owned = entry_id.to_string();
    let updated = crate::video_cache::cache_and_optimize_route_video_locked(
        library,
        manifest_id,
        cancel,
        move |mut progress| {
            if matches!(
                progress.status,
                DownloadStatus::Error | DownloadStatus::Ready
            ) {
                return;
            }
            progress.catalog_id = catalog_id_owned.clone();
            progress.progress_pct = 10.0 + (progress.progress_pct.clamp(0.0, 100.0) * 0.9);
            on_progress(progress);
        },
    )
    .await?;

    if cancel.is_cancelled() {
        return Err(crate::video_cache::route_cancel_error());
    }

    on_progress(DownloadProgress {
        catalog_id: entry_id.to_string(),
        status: DownloadStatus::Ready,
        progress_pct: 100.0,
        message: "Parcours local prêt".to_string(),
    });
    Ok(updated)
}

pub async fn install_catalog_entry<F>(
    entry: &CatalogEntry,
    library: &RouteLibrary,
    on_progress: F,
) -> Result<RouteManifest>
where
    F: Fn(DownloadProgress) + Send + Sync,
{
    let cancel_guard = crate::video_cache::begin_route_operation(&entry.id);
    let cancel = cancel_guard.token();
    install_catalog_entry_with_cancel(entry, library, &cancel, on_progress).await
}

pub async fn install_catalog_entry_with_cancel<F>(
    entry: &CatalogEntry,
    library: &RouteLibrary,
    cancel: &crate::video_cache::RouteCancelToken,
    on_progress: F,
) -> Result<RouteManifest>
where
    F: Fn(DownloadProgress) + Send + Sync,
{
    let error_emitted = AtomicBool::new(false);
    let tracked_progress = |progress: DownloadProgress| {
        if progress.status == DownloadStatus::Error {
            error_emitted.store(true, Ordering::Release);
        }
        on_progress(progress);
    };

    let result = install_catalog_entry_inner(entry, library, cancel, &tracked_progress).await;
    if let Err(ref err) = result {
        if !error_emitted.swap(true, Ordering::AcqRel) {
            on_progress(DownloadProgress {
                catalog_id: entry.id.clone(),
                status: DownloadStatus::Error,
                progress_pct: 0.0,
                message: err.to_string(),
            });
        }
    }
    result
}

async fn install_catalog_entry_inner<F>(
    entry: &CatalogEntry,
    library: &RouteLibrary,
    cancel: &crate::video_cache::RouteCancelToken,
    on_progress: &F,
) -> Result<RouteManifest>
where
    F: Fn(DownloadProgress) + Send + Sync,
{
    if cancel.is_cancelled() {
        return Err(crate::video_cache::route_cancel_error());
    }

    let route_id = resolve_catalog_route_id(entry);
    let op_lock = crate::video_cache::route_operation_lock(&route_id);
    let _op_guard = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(crate::video_cache::route_cancel_error()),
        guard = op_lock.lock() => guard,
    };
    if cancel.is_cancelled() {
        return Err(crate::video_cache::route_cancel_error());
    }

    let existed_before = library.manifest_path(&route_id).exists();
    let mut rollback_guard =
        RouteInstallRollbackGuard::new(library, route_id.clone(), !existed_before);

    if existed_before {
        if let Ok(existing) = library.load_manifest(&route_id) {
            let existing_dir = library.route_dir(&existing.id);
            let has_local_video = existing
                .video_file
                .as_deref()
                .is_some_and(|file| existing_dir.join(file).is_file());
            if has_local_video {
                let updated = finalize_catalog_local_video(
                    &entry.id,
                    &entry.name,
                    &existing.id,
                    library,
                    cancel,
                    on_progress,
                )
                .await?;
                rollback_guard.disarm();
                return Ok(updated);
            }
        }
    }

    if entry.id.starts_with("zipstream-") {
        let spec = find_zip_stream_spec(&entry.id)
            .ok_or_else(|| VelowayError::CatalogNotFound(entry.id.clone()))?;
        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Downloading,
            progress_pct: 5.0,
            message: format!("Préparation du parcours {}…", entry.name),
        });
        let manifest = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(crate::video_cache::route_cancel_error()),
            res = install_remote_zip_stream_route(spec, library) => res,
        }?;
        let updated = finalize_catalog_local_video(
            &entry.id,
            &entry.name,
            &manifest.id,
            library,
            cancel,
            on_progress,
        )
        .await?;
        rollback_guard.disarm();
        return Ok(updated);
    }

    if entry.id.starts_with("yt-") {
        let spec = find_french_youtube_spec(&entry.id)
            .ok_or_else(|| VelowayError::CatalogNotFound(entry.id.clone()))?;
        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Downloading,
            progress_pct: 5.0,
            message: format!("Téléchargement du tracé et relief de {}…", entry.name),
        });
        let manifest = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(crate::video_cache::route_cancel_error()),
            res = install_youtube_hd_route(spec, library) => res,
        }?;
        let updated = finalize_catalog_local_video(
            &entry.id,
            &entry.name,
            &manifest.id,
            library,
            cancel,
            on_progress,
        )
        .await?;
        rollback_guard.disarm();
        return Ok(updated);
    }

    if entry.id.starts_with("incyclist-") || entry.id.starts_with("meisterlampe-") {
        let detail_url = entry.download_url.as_deref().ok_or_else(|| {
            VelowayError::InvalidRoute("URL de détail API manquante pour ce parcours".to_string())
        })?;
        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Downloading,
            progress_pct: 5.0,
            message: format!("Récupération du profil de {}…", entry.name),
        });
        let manifest = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(crate::video_cache::route_cancel_error()),
            res = install_incyclist_api_route(
                detail_url,
                &entry.id,
                &entry.name,
                &entry.country,
                known_video_url_for_id(&entry.id),
                known_preview_url_for_id(&entry.id),
                library,
            ) => res,
        }?;
        let updated = finalize_catalog_local_video(
            &entry.id,
            &entry.name,
            &manifest.id,
            library,
            cancel,
            on_progress,
        )
        .await?;
        rollback_guard.disarm();
        return Ok(updated);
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
        let (zip_url, thumb_url) = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(crate::video_cache::route_cancel_error()),
            res = resolve_vangestel_zip_and_thumb(&scrape_client, &entry.page_url) => res,
        }?;
        resolved_zip_url = Some(zip_url);
        scraped_thumb_url = thumb_url;
    }

    if let Some(ref download_url) = resolved_zip_url {
        if cancel.is_cancelled() {
            return Err(crate::video_cache::route_cancel_error());
        }

        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Downloading,
            progress_pct: 5.0,
            message: format!("Téléchargement de {}…", entry.name),
        });

        let client = reqwest::Client::builder()
            .user_agent("Veloway/0.1 (indoor cycling simulator)")
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(crate::video_cache::route_cancel_error()),
            res = client.get(download_url).send() => res.map_err(VelowayError::from),
        }?;
        if !resp.status().is_success() {
            return Err(VelowayError::InvalidRoute(format!(
                "Échec du téléchargement (HTTP {})",
                resp.status()
            )));
        }

        let dir = library.route_dir(&route_id);
        fs::create_dir_all(&dir)?;
        let archive_tmp_path = dir.join("archive.zip.tmp");
        let _archive_guard = TempFileGuard(archive_tmp_path.clone());

        let total_bytes = resp.content_length().unwrap_or(0);
        let mut received = 0u64;
        let mut stream = resp.bytes_stream();
        {
            let mut tmp_file = tokio::fs::File::create(&archive_tmp_path).await?;
            loop {
                if cancel.is_cancelled() {
                    return Err(crate::video_cache::route_cancel_error());
                }
                let next_chunk = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        return Err(crate::video_cache::route_cancel_error());
                    }
                    item = stream.next() => item,
                };
                let Some(chunk_res) = next_chunk else {
                    break;
                };
                let chunk = chunk_res?;
                received += chunk.len() as u64;
                tmp_file.write_all(&chunk).await?;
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
            tmp_file.flush().await?;
        }

        if cancel.is_cancelled() {
            return Err(crate::video_cache::route_cancel_error());
        }

        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Extracting,
            progress_pct: 85.0,
            message: "Extraction de l'archive…".to_string(),
        });

        let archive_for_extract = archive_tmp_path.clone();
        let dir_for_extract = dir.clone();
        let cancel_for_extract = cancel.clone();
        let extract_handle = tokio::task::spawn_blocking(move || {
            extract_zip_route_from_file(&archive_for_extract, &dir_for_extract, &cancel_for_extract)
        });
        let extract_join = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(crate::video_cache::route_cancel_error()),
            res = extract_handle => res,
        };
        let extracted = match extract_join {
            Ok(Ok(data)) => data,
            Ok(Err(err)) => return Err(err),
            Err(join_err) => {
                return Err(VelowayError::InvalidRoute(format!(
                    "Échec d'extraction ZIP : {join_err}"
                )));
            }
        };

        let _ = fs::remove_file(&archive_tmp_path);

        if cancel.is_cancelled() {
            return Err(crate::video_cache::route_cancel_error());
        }

        let mut video_file = extracted.video_file;
        let mut thumbnail_file = extracted.thumbnail_file;
        let mut points = extracted.parsed_points.ok_or_else(|| {
            VelowayError::InvalidRoute(
                "Archive ZIP sans fichier EPM, XML ou GPX valide".to_string(),
            )
        })?;

        let has_explicit_epm_grades =
            extracted.from_epm_or_rlv && points.iter().any(|p| p.grade_pct.abs() > 1e-6);
        let stats = if has_explicit_epm_grades {
            stats_from_explicit_grades(&mut points)
        } else {
            compute_grades_and_gain(&mut points)
        };
        let distance_m = points.last().map(|p| p.dist_m).unwrap_or(entry.distance_m);

        let ffmpeg_available = if video_file.is_some() {
            let tools_dir = crate::video_cache::tools_dir_for_routes(library.routes_dir());
            let mut provision_progress = |mut p: DownloadProgress| {
                p.catalog_id = entry.id.clone();
                p.progress_pct = 85.0 + (p.progress_pct.clamp(0.0, 10.0) * 0.2);
                on_progress(p);
            };
            let (ffmpeg_bin, _) = crate::video_cache::resolve_or_provision_ffmpeg(
                &tools_dir,
                &entry.id,
                cancel,
                &mut provision_progress,
            )
            .await;
            if cancel.is_cancelled() {
                return Err(crate::video_cache::route_cancel_error());
            }
            ffmpeg_bin.is_some()
        } else {
            false
        };

        if let Some(raw_video_name) = video_file.as_deref() {
            if !points.iter().any(|p| p.video_sec.is_some()) {
                let raw_video_path = dir.join(raw_video_name);
                let actual_duration = match extracted.xml_duration_sec {
                    Some(d) => Some(d),
                    None => {
                        crate::video_cache::probe_video_duration_secs_with_cancel(
                            library.routes_dir(),
                            &raw_video_path,
                            &route_id,
                            cancel,
                        )
                        .await
                    }
                };
                if cancel.is_cancelled() {
                    return Err(crate::video_cache::route_cancel_error());
                }
                let duration_sec = actual_duration.unwrap_or_else(|| (distance_m / 6.5).max(60.0));
                assign_slope_weighted_video_times(&mut points, duration_sec);
            }
        }

        if let Some(raw_video_name) = video_file.as_deref() {
            if ffmpeg_available {
                let raw_video_path = dir.join(raw_video_name);
                let estimated_duration_sec = points
                    .iter()
                    .rev()
                    .find_map(|p| p.video_sec)
                    .filter(|&d| d.is_finite() && d > 1.0)
                    .unwrap_or(1800.0);
                let mut forward_progress = |p: DownloadProgress| on_progress(p);
                let optimized_res = crate::video_cache::optimize_local_video_file_with_cancel(
                    &raw_video_path,
                    &dir,
                    estimated_duration_sec,
                    &entry.id,
                    87.0,
                    99.0,
                    cancel,
                    &mut forward_progress,
                )
                .await;
                match optimized_res {
                    Ok(optimized_name) => {
                        if optimized_name != raw_video_name {
                            let _ = fs::remove_file(&raw_video_path);
                        }
                        video_file = Some(optimized_name);
                    }
                    Err(err) => {
                        if cancel.is_cancelled() {
                            return Err(crate::video_cache::route_cancel_error());
                        }
                        tracing::warn!(
                            route_id = %route_id,
                            error = %err,
                            "video optimization failed after ZIP extraction, keeping raw local MP4"
                        );
                    }
                }
            }
        }

        if cancel.is_cancelled() {
            return Err(crate::video_cache::route_cancel_error());
        }

        if thumbnail_file.is_none() {
            if let Some(ref thumb_url) = scraped_thumb_url {
                let thumb_client = reqwest::Client::builder()
                    .user_agent("Veloway/0.1 (indoor cycling simulator)")
                    .timeout(Duration::from_secs(10))
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new());
                thumbnail_file = download_thumbnail_image(&thumb_client, thumb_url, &dir).await;
            }
        }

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
        rollback_guard.disarm();

        on_progress(DownloadProgress {
            catalog_id: entry.id.clone(),
            status: DownloadStatus::Ready,
            progress_pct: 100.0,
            message: "Parcours local prêt".to_string(),
        });
        return Ok(manifest);
    }

    Err(VelowayError::InvalidRoute(format!(
        "Aucune source vidéo téléchargeable disponible pour {}",
        entry.name
    )))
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
        assert_eq!(entries[0].codec, "H.264 1080p");
        assert_eq!(entries[0].size_label, "Vidéo locale 1080p");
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
        assert_eq!(manifest.points.len(), 11);
        assert!((manifest.points[5].video_sec.expect("video_sec") - 10.0).abs() < 1e-6);
        assert!((manifest.points[5].grade_pct - 5.0).abs() < 0.2);
    }

    #[test]
    fn incyclist_detail_resamples_smooths_spikes_and_extrapolates_video_start() {
        let mut decoded = Vec::new();
        for i in 0..=20 {
            let dist = (i as f64) * 20.0;
            let ele = if i == 0 {
                120.0
            } else {
                100.0 + (i as f64) * 0.4
            };
            let raw_slope = if i == 0 { -25.0 } else { 2.0 };
            decoded.push(serde_json::json!({
                "lat": 52.3 + (i as f64) * 0.00018,
                "lng": 9.7,
                "elevation": ele,
                "routeDistance": dist,
                "slope": raw_slope
            }));
        }
        let payload = serde_json::json!({
            "title": "RLV Gravel: Benther Berg",
            "distance": 400.0,
            "elevation": 8.0,
            "country": "DE",
            "decoded": decoded,
            "video": {
                "url": "https://example.com/benther.mp4",
                "mappings": [
                    { "time": 12.0, "distance": 100.0 },
                    { "time": 24.0, "distance": 200.0 },
                    { "time": 48.0, "distance": 400.0 }
                ]
            }
        });
        let detail: IncyclistDetailRoute = serde_json::from_value(payload).expect("detail");
        let manifest = build_manifest_from_incyclist_detail(
            detail,
            "meisterlampe-benther",
            "Benther Berg",
            "Allemagne",
            None,
            None,
        )
        .expect("manifest");

        assert!(
            manifest.points.iter().all(|p| p.grade_pct.abs() < 5.0),
            "raw -25% API slope spike must be smoothed away"
        );
        assert_eq!(manifest.difficulty, Difficulty::Vallonne);
        assert!(
            manifest.points[0].video_sec.expect("t0") < 0.5,
            "video mapping must extrapolate backward toward 0s instead of flat-clamping to 12s"
        );
        assert!((manifest.points[2].video_sec.expect("t40") - 4.8).abs() < 0.2);
    }

    #[tokio::test]
    async fn streaming_zip_install_preserves_explicit_epm_grades_uses_xml_duration_and_cleans_tmp()
    {
        use std::io::Write as _;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::net::TcpListener;

        let dir = tempfile::tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));

        let mut zip_buf = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut zip_buf);
            let opts = zip::write::SimpleFileOptions::default();
            writer.start_file("route.epm", opts).expect("start epm");
            writer
                .write_all(
                    br#"<?xml version="1.0" encoding="UTF-8"?>
<ergoplanet>
  <positions>
    <position distance="0" grade="6.0" />
    <position distance="500" grade="7.5" />
    <position distance="1000" grade="8.0" />
  </positions>
</ergoplanet>"#,
                )
                .expect("write epm");
            writer.start_file("meta.xml", opts).expect("start xml");
            writer
                .write_all(
                    br#"<rlv><framerate>25</framerate><start-frame>0</start-frame><end-frame>15000</end-frame></rlv>"#,
                )
                .expect("write xml");
            writer.finish().expect("finish zip");
        }
        let zip_bytes = zip_buf.into_inner();

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut req = [0u8; 1024];
                let n = stream.read(&mut req).await.unwrap_or(0);
                let req_text = String::from_utf8_lossy(&req[..n]);
                let body = if req_text.contains("corrupt.zip") {
                    b"not a zip file".to_vec()
                } else {
                    zip_bytes.clone()
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            }
        });

        let entry = CatalogEntry {
            id: "vg-grade-only".to_string(),
            name: "Grade Only Climb".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            distance_m: 1000.0,
            elevation_gain_m: 70.0,
            difficulty: Difficulty::Vallonne,
            codec: "H.264 MP4".to_string(),
            size_label: "10 MB".to_string(),
            source_name: "Van Gestel RLV".to_string(),
            page_url: format!("http://{addr}/grade-only"),
            download_url: Some(format!("http://{addr}/grade-only.zip")),
            installed: false,
        };

        let manifest = install_catalog_entry(&entry, &library, |_| {})
            .await
            .expect("install grade-only zip");
        assert!(!library
            .route_dir(&manifest.id)
            .join("archive.zip.tmp")
            .exists());
        assert!((manifest.points[0].grade_pct - 6.0).abs() < 1e-6);
        assert!((manifest.points[2].grade_pct - 8.0).abs() < 1e-6);
        assert!(manifest.elevation_gain_m > 65.0);

        let dur = parse_vangestel_xml_duration(
            r#"<rlv><framerate>25</framerate><start-frame>0</start-frame><end-frame>15000</end-frame></rlv>"#,
        );
        assert_eq!(dur, Some(600.0));

        let bad_entry = CatalogEntry {
            id: "vg-corrupt-zip".to_string(),
            download_url: Some(format!("http://{addr}/corrupt.zip")),
            ..entry
        };
        assert!(install_catalog_entry(&bad_entry, &library, |_| {})
            .await
            .is_err());
        assert!(!library
            .route_dir("vg-corrupt-zip")
            .join("archive.zip.tmp")
            .exists());

        server.abort();
    }

    #[test]
    fn normalizes_all_streaming_titles_and_regions() {
        let cases = [
            (
                "Menglonnais",
                "France",
                "Le Petit Menglonnais — Vercors",
                "Drôme · Vercors",
            ),
            (
                "Landes de Gascogne",
                "France",
                "Landes de Gascogne",
                "Landes · Nouvelle-Aquitaine",
            ),
            (
                "LaonParis",
                "France",
                "Laon – Paris",
                "Aisne · Île-de-France",
            ),
            (
                "Lago del Sambuco",
                "Suisse",
                "Lago del Sambuco — Alpes Suisses",
                "Tessin · Alpes",
            ),
            ("DE_Arnbach", "Allemagne", "Arnbach — Bavière", "Bavière"),
            (
                "GR_Polygyros",
                "Grèce",
                "Polygyros — Chalcidique",
                "Chalcidique",
            ),
            (
                "DeMeinweg",
                "Allemagne",
                "Parc national De Meinweg",
                "Rhénanie",
            ),
            (
                "AublainHarcig",
                "Belgique",
                "Aublain – Harcig — Ardennes",
                "Ardennes",
            ),
            (
                "Alblasserward",
                "Pays-Bas",
                "Alblasserwaard — Pays-Bas",
                "Hollande-Méridionale",
            ),
            (
                "RLV Road Bike Tour: Hannover–Deister | Nienstedter Pass Autumn Ride",
                "Allemagne",
                "Nienstedter Pass — Deister",
                "Basse-Saxe · Deister",
            ),
            (
                "RLV Gravel: Hemmingen Bürgerholz, Ronnenberger Holz",
                "Allemagne",
                "Forêts de Hemmingen",
                "Basse-Saxe · Deister",
            ),
            (
                "RLV Gravel: Benther Berg",
                "Allemagne",
                "Colline du Benther Berg",
                "Basse-Saxe · Deister",
            ),
            (
                "RLV Indoor Cycling: Wilkenburg → Hiddestorf/Ohlendorf → Lüdersen → Bennigsen → Retour",
                "Allemagne",
                "Boucle de Wilkenburg – Bennigsen",
                "Basse-Saxe · Deister",
            ),
        ];

        for (raw, country, expected_title, expected_region) in cases {
            let title = normalize_incyclist_title(raw);
            assert_eq!(title, expected_title);
            let region = infer_region_for_title(&title, country);
            assert_eq!(region, expected_region);
        }
    }

    #[test]
    fn vangestel_parser_skips_tour_rows_and_parses_thousands_elevation_with_france_first() {
        let html = r#"
        <table>
          <tr>
            <td><a href="/indoor/videos/germany/wetterhoehe-katzenbach/">Wetterh&ouml;he - Katzenbach</a></td>
            <td></td><td>34.3 km</td><td>580 m</td><td>Germany</td><td>3.97 GB</td><td>AV1</td>
          </tr>
          <tr>
            <td><a href="/indoor/videos/france/col-de-pennes/">Col de Pennes - Climb it twice!</a></td>
            <td></td><td>46.2 km</td><td>1.177 m</td><td>France</td><td>11.21 GB</td><td>H264</td>
          </tr>
          <tr>
            <td><a href="/indoor/tours/source-de-la-drome/">Source de la Dr&ocirc;me</a></td>
            <td>3 videos</td><td>70.3 km</td><td>1.553 m</td><td>France</td>
          </tr>
        </table>
        "#;

        let parsed = parse_vangestel_html(html);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].country, "France");
        assert_eq!(parsed[0].region, "Drôme · Vercors");
        assert!((parsed[0].elevation_gain_m - 1_177.0).abs() < 1e-3);
        assert_eq!(parsed[1].country, "Allemagne");
        assert_eq!(parsed[1].region, "Hesse");
    }

    #[test]
    fn curated_catalog_lists_only_real_streaming_video_routes() {
        let entries = curated_catalog_entries();
        assert_eq!(entries.len(), 17);
        assert!(entries.iter().all(|e| !e.id.starts_with("preset-")));
        assert!(entries.iter().all(|e| e.codec == "H.264 1080p"));
        assert!(entries.iter().all(|e| e.size_label == "Vidéo locale 1080p"));
        assert!(entries.iter().all(|e| e.download_url.is_some()));
        assert_eq!(entries[0].name, "Col de Pennes — Double ascension");
        assert_eq!(entries[1].name, "Le Petit Menglonnais — Vercors");
        assert_eq!(entries[2].name, "Valdrôme 1 — Col de Prémol");
        assert_eq!(entries[3].name, "Valdrôme 2 — Col du Fays & Col de Rossas");
        assert_eq!(entries[4].name, "Valdrôme 3 — Claps de Luc");
        assert_eq!(entries[5].name, "Landes de Gascogne");
        assert_eq!(entries[6].name, "Laon – Paris");
    }

    #[test]
    fn unlocks_valdrome_routes_when_incyclist_video_url_is_null() {
        let json = r#"[
            {
                "id": "a07c62c0-61a0-4f81-b55f-e743b9245006",
                "title": "Valdrôme 1 - Col de Prémol",
                "distance": 22645.5,
                "elevation": 517.6,
                "country": "FR",
                "previewUrl": "https://cycling.vangestel.online/img/valdrome_1_preview.png",
                "video": { "format": "mp4" }
            },
            {
                "id": "63389bb8-0aee-4da3-8fca-4f55657c3c53",
                "title": "Valdrôme 2 - Col du Fays, Col de Rossas ",
                "distance": 17116.5,
                "elevation": 408.6,
                "country": "FR",
                "video": { "format": "mp4" }
            },
            {
                "id": "8dbfa4c8-be36-4068-9ca1-cc9dcbfd42d7",
                "title": "Valdrôme 3 - Les Claps de Luc",
                "distance": 27205.0,
                "elevation": 136.0,
                "country": "FR",
                "video": { "format": "mp4" }
            },
            {
                "id": "unknown-null-video",
                "title": "Unknown Route",
                "distance": 15000.0,
                "elevation": 200.0,
                "country": "FR",
                "video": { "format": "mp4" }
            }
        ]"#;

        let items: Vec<IncyclistListRoute> = serde_json::from_str(json).expect("list");
        let entries = parse_incyclist_api_list(
            items,
            INCYCLIST_PUBLIC_API,
            "incyclist",
            "Incyclist RLV",
            "https://incyclist.com/",
        );
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "Valdrôme 1 — Col de Prémol");
        assert_eq!(entries[0].region, "Drôme · Vercors");
        assert_eq!(entries[1].name, "Valdrôme 2 — Col du Fays & Col de Rossas");
        assert_eq!(entries[2].name, "Valdrôme 3 — Claps de Luc");

        let items_for_targets: Vec<IncyclistListRoute> = serde_json::from_str(json).expect("list");
        let targets =
            parse_incyclist_streaming_targets(items_for_targets, INCYCLIST_PUBLIC_API, "incyclist");
        assert_eq!(targets.len(), 3);
        assert_eq!(
            targets[0].video_url.as_deref(),
            Some("https://cycling.vangestel.online/incyclist/FR_Valdrome_Part_1.mp4")
        );
        assert_eq!(
            targets[1].video_url.as_deref(),
            Some("https://cycling.vangestel.online/incyclist/FR_Valdrome_Part_2.mp4")
        );
        assert_eq!(
            targets[2].video_url.as_deref(),
            Some("https://cycling.vangestel.online/incyclist/FR_Valdrome_Part_3.mp4")
        );
    }

    #[test]
    fn build_manifest_rejects_incyclist_route_over_1000km() {
        let json = r#"{
            "title": "Absurd Route",
            "distance": 1500000,
            "elevation": 1000,
            "country": "FR",
            "decoded": [
                { "lat": 44.0, "lng": 5.0, "elevation": 500.0, "routeDistance": 0.0 },
                { "lat": 45.0, "lng": 6.0, "elevation": 600.0, "routeDistance": 1500000.0 }
            ],
            "video": { "url": "https://example.com/huge.mp4" }
        }"#;
        let detail: IncyclistDetailRoute = serde_json::from_str(json).expect("detail");
        let res = build_manifest_from_incyclist_detail(
            detail,
            "incyclist-absurd",
            "Absurd",
            "France",
            None,
            None,
        );
        assert!(matches!(res, Err(VelowayError::InvalidRoute(_))));
    }

    #[tokio::test]
    async fn install_catalog_entry_incyclist_downloads_video_locally_and_rolls_back_on_error() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::net::TcpListener;

        let dir = tempfile::tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let has_ffmpeg = crate::video_cache::is_ffmpeg_available();
        let mp4_bytes: Vec<u8> = if has_ffmpeg {
            let sample = dir.path().join("incyclist_sample.mp4");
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
                .arg(&sample)
                .status()
                .expect("generate sample mp4");
            assert!(status.success());
            std::fs::read(&sample).expect("read sample mp4")
        } else {
            b"fake-incyclist-mp4-data".to_vec()
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let mp4_for_server = mp4_bytes.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut req = [0u8; 2048];
                let n = stream.read(&mut req).await.unwrap_or(0);
                let req_text = String::from_utf8_lossy(&req[..n]);
                let path = req_text
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if path == "/routes/ok" {
                    let body = format!(
                        r#"{{
                            "title": "Test Local Climb",
                            "distance": 400,
                            "elevation": 20,
                            "country": "FR",
                            "decoded": [
                                {{ "lat": 44.660, "lng": 5.420, "elevation": 500.0, "routeDistance": 0.0 }},
                                {{ "lat": 44.662, "lng": 5.422, "elevation": 520.0, "routeDistance": 400.0 }}
                            ],
                            "video": {{
                                "url": "http://{addr}/media/ok.mp4",
                                "mappings": [
                                    {{ "time": 0.0, "distance": 0.0 }},
                                    {{ "time": 1.0, "distance": 400.0 }}
                                ]
                            }}
                        }}"#
                    );
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(body.as_bytes()).await;
                } else if path == "/media/ok.mp4" {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        mp4_for_server.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(&mp4_for_server).await;
                } else if path == "/routes/broken" {
                    let body = format!(
                        r#"{{
                            "title": "Test Broken Video",
                            "distance": 400,
                            "elevation": 20,
                            "country": "FR",
                            "decoded": [
                                {{ "lat": 44.660, "lng": 5.420, "elevation": 500.0, "routeDistance": 0.0 }},
                                {{ "lat": 44.662, "lng": 5.422, "elevation": 520.0, "routeDistance": 400.0 }}
                            ],
                            "video": {{
                                "url": "http://{addr}/media/missing.mp4",
                                "mappings": [
                                    {{ "time": 0.0, "distance": 0.0 }},
                                    {{ "time": 1.0, "distance": 400.0 }}
                                ]
                            }}
                        }}"#
                    );
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(body.as_bytes()).await;
                } else {
                    let _ = stream
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                }
            }
        });

        let ok_entry = CatalogEntry {
            id: "incyclist-ok-local".to_string(),
            name: "Test Local Climb".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            distance_m: 400.0,
            elevation_gain_m: 20.0,
            difficulty: Difficulty::Plat,
            codec: "H.264 1080p".to_string(),
            size_label: "Vidéo locale 1080p".to_string(),
            source_name: "Incyclist RLV".to_string(),
            page_url: format!("http://{addr}/routes/ok"),
            download_url: Some(format!("http://{addr}/routes/ok")),
            installed: false,
        };

        let events: Arc<Mutex<Vec<DownloadProgress>>> = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);
        let manifest = install_catalog_entry(&ok_entry, &library, move |p| {
            events_cb.lock().unwrap_or_else(|e| e.into_inner()).push(p);
        })
        .await
        .expect("install local incyclist route");

        let expected_file = if has_ffmpeg {
            "video_60fps.mp4"
        } else {
            "video.mp4"
        };
        assert_eq!(manifest.video_file.as_deref(), Some(expected_file));
        assert!(library
            .route_dir(&manifest.id)
            .join(expected_file)
            .is_file());
        {
            let recorded = events.lock().unwrap_or_else(|e| e.into_inner());
            assert!(recorded
                .iter()
                .all(|p| p.catalog_id == "incyclist-ok-local"));
            assert!(recorded
                .iter()
                .any(|p| p.progress_pct >= 10.0 && p.progress_pct < 100.0));
            assert_eq!(
                recorded.last().map(|p| p.status),
                Some(DownloadStatus::Ready)
            );
        }

        let broken_entry = CatalogEntry {
            id: "incyclist-broken-local".to_string(),
            download_url: Some(format!("http://{addr}/routes/broken")),
            ..ok_entry
        };
        let err_events: Arc<Mutex<Vec<DownloadProgress>>> = Arc::new(Mutex::new(Vec::new()));
        let err_events_cb = Arc::clone(&err_events);
        let err = install_catalog_entry(&broken_entry, &library, move |p| {
            err_events_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(p);
        })
        .await
        .expect_err("broken video download must fail");
        assert!(err.to_string().contains("404"));
        assert!(!library.route_dir("incyclist-broken-local").exists());
        {
            let recorded = err_events.lock().unwrap_or_else(|e| e.into_inner());
            assert_eq!(
                recorded.last().map(|p| p.status),
                Some(DownloadStatus::Error)
            );
        }

        server.abort();
    }

    #[tokio::test]
    async fn early_cancel_on_begin_route_operation_aborts_install_cleanly() {
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let entry = CatalogEntry {
            id: "incyclist-early-cancel".to_string(),
            name: "Early Cancel Route".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            distance_m: 1000.0,
            elevation_gain_m: 50.0,
            difficulty: Difficulty::Plat,
            codec: "H.264 1080p".to_string(),
            size_label: "Vidéo locale 1080p".to_string(),
            source_name: "Incyclist RLV".to_string(),
            page_url: "http://127.0.0.1:9/unused".to_string(),
            download_url: Some("http://127.0.0.1:9/unused".to_string()),
            installed: false,
        };

        let cancel_guard = crate::video_cache::begin_route_operation(&entry.id);
        crate::video_cache::cancel_route_video_download(&entry.id);
        assert!(cancel_guard.is_cancelled());

        let events: Arc<Mutex<Vec<DownloadProgress>>> = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);
        let cancel_token = cancel_guard.token();
        let err = install_catalog_entry_with_cancel(&entry, &library, &cancel_token, move |p| {
            events_cb.lock().unwrap_or_else(|e| e.into_inner()).push(p);
        })
        .await
        .expect_err("early cancelled install must fail");

        assert!(err.to_string().contains("Téléchargement annulé."));
        assert!(!library.route_dir("incyclist-early-cancel").exists());
        let recorded = events.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(
            recorded.last().map(|p| p.status),
            Some(DownloadStatus::Error)
        );
    }

    #[tokio::test]
    async fn reinstalling_existing_route_with_local_video_never_wipes_video_on_cancel_or_ready() {
        let dir = tempfile::tempdir().expect("tempdir");
        let library = RouteLibrary::new(dir.path().join("routes"));
        let route_id = "incyclist-existing-safe";
        let route_dir = library.route_dir(route_id);
        std::fs::create_dir_all(&route_dir).expect("mkdir route");
        std::fs::write(route_dir.join("video_60fps.mp4"), b"existing-60fps-bytes")
            .expect("write existing 60fps");

        let existing_manifest = RouteManifest {
            id: route_id.to_string(),
            name: "Existing Local Route".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::Video,
            distance_m: 1000.0,
            elevation_gain_m: 50.0,
            max_grade_pct: 5.0,
            avg_grade_pct: 2.5,
            difficulty: Difficulty::Plat,
            video_file: Some("video_60fps.mp4".to_string()),
            video_url: Some("http://127.0.0.1:9/unreachable.mp4".to_string()),
            thumbnail_file: None,
            thumbnail_url: None,
            points: vec![
                RoutePoint {
                    dist_m: 0.0,
                    lat: 45.0,
                    lon: 6.0,
                    alt_m: 500.0,
                    grade_pct: 2.5,
                    bearing_deg: 0.0,
                    video_sec: Some(0.0),
                    pano_url: None,
                },
                RoutePoint {
                    dist_m: 1000.0,
                    lat: 45.01,
                    lon: 6.0,
                    alt_m: 525.0,
                    grade_pct: 2.5,
                    bearing_deg: 0.0,
                    video_sec: Some(60.0),
                    pano_url: None,
                },
            ],
        };
        library
            .save_manifest(&existing_manifest)
            .expect("save existing manifest");

        let entry = CatalogEntry {
            id: route_id.to_string(),
            name: "Existing Local Route".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            distance_m: 1000.0,
            elevation_gain_m: 50.0,
            difficulty: Difficulty::Plat,
            codec: "H.264 1080p".to_string(),
            size_label: "Vidéo locale 1080p".to_string(),
            source_name: "Incyclist RLV".to_string(),
            page_url: "http://127.0.0.1:9/unreachable".to_string(),
            download_url: Some("http://127.0.0.1:9/unreachable".to_string()),
            installed: true,
        };

        let cancel_guard = crate::video_cache::begin_route_operation(route_id);
        crate::video_cache::cancel_route_video_download(route_id);
        let cancel_token = cancel_guard.token();
        let cancel_err = install_catalog_entry_with_cancel(&entry, &library, &cancel_token, |_| {})
            .await
            .expect_err("cancelled reinstall must return Err");
        assert!(cancel_err.to_string().contains("Téléchargement annulé."));
        assert!(library.manifest_path(route_id).is_file());
        assert_eq!(
            std::fs::read(route_dir.join("video_60fps.mp4")).expect("existing video intact"),
            b"existing-60fps-bytes"
        );
        drop(cancel_guard);

        let updated = install_catalog_entry(&entry, &library, |_| {})
            .await
            .expect("reinstall of already-optimized route must return Ready without network");
        assert_eq!(updated.video_file.as_deref(), Some("video_60fps.mp4"));
        assert_eq!(
            std::fs::read(route_dir.join("video_60fps.mp4")).expect("existing video still intact"),
            b"existing-60fps-bytes"
        );
    }
}
