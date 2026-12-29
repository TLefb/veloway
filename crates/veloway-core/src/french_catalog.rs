use std::fs;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::demo::generate_route_thumbnail_svg;
use crate::elevation::{
    assign_slope_weighted_video_times, compute_grades_and_gain, despike_elevation_endpoints,
    haversine_distance_m, resample_track, smooth_elevation_savgol, RawTrackPoint,
};
use crate::route::{RouteLibrary, RouteManifest};
use crate::types::{CatalogEntry, Difficulty, VisualMode};
use crate::{Result, VelowayError};

const YOUTUBE_RESAMPLE_STEP_M: f64 = 20.0;
const MAX_SRTM_SAMPLE_POINTS: usize = 90;
const OPENTOPODATA_MIN_INTERVAL_MS: u64 = 1_050;
const YOUTUBE_OUTRO_MARGIN_SEC: f64 = 15.0;

#[derive(Debug, Clone, Copy)]
pub struct FrenchYouTubeSpec {
    pub id: &'static str,
    pub youtube_id: &'static str,
    pub video_duration_sec: f64,
    pub video_start_sec: f64,
    pub name: &'static str,
    pub region: &'static str,
    pub country: &'static str,
    pub distance_m: f64,
    pub elevation_gain_m: f64,
    pub difficulty: Difficulty,
    pub starter: bool,
    pub waypoints: &'static [(f64, f64)],
}

pub const FRENCH_YOUTUBE_HD_SPECS: [FrenchYouTubeSpec; 76] = [
    FrenchYouTubeSpec {
        id: "yt-alpe-dhuez",
        youtube_id: "X9pjATWhGas",
        video_duration_sec: 3_463.0,
        video_start_sec: 24.0,
        name: "Alpe d'Huez — 21 Virages",
        region: "Isère · Oisans",
        country: "France",
        distance_m: 15_100.0,
        elevation_gain_m: 1_071.0,
        difficulty: Difficulty::Montagne,
        starter: true,
        waypoints: &[(45.0558, 6.0289), (45.0915, 6.0695)],
    },
    FrenchYouTubeSpec {
        id: "yt-ventoux-bedoin",
        youtube_id: "-fCSeOHLhz4",
        video_duration_sec: 4_044.0,
        video_start_sec: 24.0,
        name: "Mont Ventoux par Bédoin",
        region: "Vaucluse · Provence",
        country: "France",
        distance_m: 21_500.0,
        elevation_gain_m: 1_610.0,
        difficulty: Difficulty::Montagne,
        starter: true,
        waypoints: &[(44.1228, 5.1802), (44.1736, 5.2787)],
    },
    FrenchYouTubeSpec {
        id: "yt-galibier-valloire",
        youtube_id: "LTgnIll7qNo",
        video_duration_sec: 4_373.0,
        video_start_sec: 24.0,
        name: "Col du Galibier par Valloire",
        region: "Savoie · Hautes-Alpes",
        country: "France",
        distance_m: 18_000.0,
        elevation_gain_m: 1_215.0,
        difficulty: Difficulty::Montagne,
        starter: true,
        waypoints: &[(45.1653, 6.4285), (45.0641, 6.4077)],
    },
    FrenchYouTubeSpec {
        id: "yt-tourmalet-campan",
        youtube_id: "w_ZDHOkCGx8",
        video_duration_sec: 4_320.0,
        video_start_sec: 24.0,
        name: "Col du Tourmalet par Sainte-Marie-de-Campan",
        region: "Hautes-Pyrénées",
        country: "France",
        distance_m: 16_900.0,
        elevation_gain_m: 1_268.0,
        difficulty: Difficulty::Montagne,
        starter: true,
        waypoints: &[(42.9840, 0.2269), (42.9086, 0.1453)],
    },
    FrenchYouTubeSpec {
        id: "yt-izoard-briancon",
        youtube_id: "_dOIKeFxdsY",
        video_duration_sec: 4_620.0,
        video_start_sec: 24.0,
        name: "Col d'Izoard par Briançon",
        region: "Hautes-Alpes · Briançonnais",
        country: "France",
        distance_m: 19_500.0,
        elevation_gain_m: 1_105.0,
        difficulty: Difficulty::Montagne,
        starter: true,
        waypoints: &[(44.8962, 6.6345), (44.8199, 6.7351)],
    },
    FrenchYouTubeSpec {
        id: "yt-verdon-cretes",
        youtube_id: "qfabpjsxbYs",
        video_duration_sec: 6_180.0,
        video_start_sec: 24.0,
        name: "Gorges du Verdon — Route des Crêtes",
        region: "Alpes-de-Haute-Provence · Var",
        country: "France",
        distance_m: 44_300.0,
        elevation_gain_m: 950.0,
        difficulty: Difficulty::Montagne,
        starter: true,
        waypoints: &[(43.7798, 6.3413), (43.7484, 6.3578), (43.7611, 6.4450)],
    },
    FrenchYouTubeSpec {
        id: "yt-alsace-vins",
        youtube_id: "kfG4pMbUPdw",
        video_duration_sec: 6_839.0,
        video_start_sec: 24.0,
        name: "Route des Vins d'Alsace — Rorschwihr → Mutzig",
        region: "Haut-Rhin · Bas-Rhin",
        country: "France",
        distance_m: 55_100.0,
        elevation_gain_m: 620.0,
        difficulty: Difficulty::Vallonne,
        starter: true,
        waypoints: &[(48.2175, 7.3627), (48.3596, 7.4201), (48.5387, 7.4547)],
    },
    FrenchYouTubeSpec {
        id: "yt-cap-corse-est",
        youtube_id: "DQd1KyFrmY4",
        video_duration_sec: 5_040.0,
        video_start_sec: 24.0,
        name: "Cap Corse — Côte Est",
        region: "Haute-Corse · Corse",
        country: "France",
        distance_m: 37_900.0,
        elevation_gain_m: 720.0,
        difficulty: Difficulty::Vallonne,
        starter: true,
        waypoints: &[(42.7028, 9.4505), (42.9660, 9.4557)],
    },
    FrenchYouTubeSpec {
        id: "yt-galibier-lautaret",
        youtube_id: "llPrVSOtkNs",
        video_duration_sec: 2_340.0,
        video_start_sec: 24.0,
        name: "Col du Galibier par le Lautaret",
        region: "Hautes-Alpes · Savoie",
        country: "France",
        distance_m: 8_700.0,
        elevation_gain_m: 585.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.0353, 6.4052), (45.0641, 6.4077)],
    },
    FrenchYouTubeSpec {
        id: "yt-telegraphe",
        youtube_id: "jDg4LeKdvIw",
        video_duration_sec: 2_940.0,
        video_start_sec: 24.0,
        name: "Col du Télégraphe — Saint-Michel-de-Maurienne",
        region: "Savoie · Maurienne",
        country: "France",
        distance_m: 12_500.0,
        elevation_gain_m: 856.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.2185, 6.4735), (45.2025, 6.4445)],
    },
    FrenchYouTubeSpec {
        id: "yt-izoard-guillestre",
        youtube_id: "6uUsMXwTQEk",
        video_duration_sec: 6_360.0,
        video_start_sec: 24.0,
        name: "Col d'Izoard par Guillestre — Casse Déserte",
        region: "Hautes-Alpes · Queyras",
        country: "France",
        distance_m: 33_400.0,
        elevation_gain_m: 1_450.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.6601, 6.6497), (44.7495, 6.7745), (44.8199, 6.7351)],
    },
    FrenchYouTubeSpec {
        id: "yt-croix-de-fer-glandon",
        youtube_id: "CYAhypWyYb0",
        video_duration_sec: 6_120.0,
        video_start_sec: 24.0,
        name: "Col de la Croix de Fer par le Glandon",
        region: "Isère · Savoie",
        country: "France",
        distance_m: 34_000.0,
        elevation_gain_m: 1_620.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.1566, 6.0680), (45.2397, 6.1755), (45.2275, 6.2032)],
    },
    FrenchYouTubeSpec {
        id: "yt-glandon-ouest",
        youtube_id: "1ag06Yrc6e0",
        video_duration_sec: 4_500.0,
        video_start_sec: 24.0,
        name: "Col du Glandon — Versant Ouest",
        region: "Isère · La Marmotte",
        country: "France",
        distance_m: 27_700.0,
        elevation_gain_m: 1_250.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.1566, 6.0680), (45.2397, 6.1755)],
    },
    FrenchYouTubeSpec {
        id: "yt-madeleine-la-chambre",
        youtube_id: "qaeAucl5BSM",
        video_duration_sec: 4_740.0,
        video_start_sec: 24.0,
        name: "Col de la Madeleine par La Chambre",
        region: "Savoie · Maurienne",
        country: "France",
        distance_m: 19_300.0,
        elevation_gain_m: 1_520.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.3596, 6.2997), (45.4351, 6.3756)],
    },
    FrenchYouTubeSpec {
        id: "yt-lac-oredon",
        youtube_id: "OhH9fZEzcKU",
        video_duration_sec: 4_332.0,
        video_start_sec: 24.0,
        name: "Lac d'Orédon par Saint-Lary-Soulan",
        region: "Hautes-Pyrénées · Néouvielle",
        country: "France",
        distance_m: 21_100.0,
        elevation_gain_m: 1_080.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(42.8157, 0.3228), (42.8266, 0.1726)],
    },
    FrenchYouTubeSpec {
        id: "yt-iseran-bonneval",
        youtube_id: "4Aa9rz5g5OI",
        video_duration_sec: 2_700.0,
        video_start_sec: 24.0,
        name: "Col de l'Iseran par Bonneval-sur-Arc",
        region: "Savoie · Haute-Maurienne",
        country: "France",
        distance_m: 13_600.0,
        elevation_gain_m: 977.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.3712, 7.0462), (45.4170, 7.0309)],
    },
    FrenchYouTubeSpec {
        id: "yt-iseran-val-disere",
        youtube_id: "ZCf91abewwg",
        video_duration_sec: 2_760.0,
        video_start_sec: 24.0,
        name: "Col de l'Iseran par Val-d'Isère",
        region: "Savoie · Tarentaise",
        country: "France",
        distance_m: 16_700.0,
        elevation_gain_m: 920.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.4480, 6.9797), (45.4170, 7.0309)],
    },
    FrenchYouTubeSpec {
        id: "yt-bonette-jausiers",
        youtube_id: "DuANqEyvX44",
        video_duration_sec: 5_700.0,
        video_start_sec: 24.0,
        name: "Cime de la Bonette par Jausiers",
        region: "Alpes-de-Haute-Provence · Ubaye",
        country: "France",
        distance_m: 24_100.0,
        elevation_gain_m: 1_589.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.4177, 6.7310), (44.3210, 6.8075)],
    },
    FrenchYouTubeSpec {
        id: "yt-bonette-tinee",
        youtube_id: "SH1SWL8FnZc",
        video_duration_sec: 5_160.0,
        video_start_sec: 24.0,
        name: "Col de la Bonette par Saint-Étienne-de-Tinée",
        region: "Alpes-Maritimes · Mercantour",
        country: "France",
        distance_m: 24_900.0,
        elevation_gain_m: 1_650.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.2564, 6.9248), (44.3266, 6.8074)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-de-la-loze",
        youtube_id: "ncYOttUqC-g",
        video_duration_sec: 5_460.0,
        video_start_sec: 24.0,
        name: "Col de la Loze par Méribel",
        region: "Savoie · Tarentaise",
        country: "France",
        distance_m: 23_100.0,
        elevation_gain_m: 1_700.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.4525, 6.5665), (45.3983, 6.5656), (45.4170, 6.6001)],
    },
    FrenchYouTubeSpec {
        id: "yt-cormet-roselend-beaufort",
        youtube_id: "QW1ogRLOZFY",
        video_duration_sec: 3_480.0,
        video_start_sec: 24.0,
        name: "Cormet de Roselend par Beaufort",
        region: "Savoie · Beaufortain",
        country: "France",
        distance_m: 20_400.0,
        elevation_gain_m: 1_230.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.7183, 6.5750), (45.6915, 6.6913)],
    },
    FrenchYouTubeSpec {
        id: "yt-cormet-roselend-bsm",
        youtube_id: "GbF_f8ecsIQ",
        video_duration_sec: 3_300.0,
        video_start_sec: 24.0,
        name: "Cormet de Roselend par Bourg-Saint-Maurice",
        region: "Savoie · Tarentaise",
        country: "France",
        distance_m: 19_700.0,
        elevation_gain_m: 1_150.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.6184, 6.7689), (45.6915, 6.6913)],
    },
    FrenchYouTubeSpec {
        id: "yt-colombiere-grand-bornand",
        youtube_id: "GAazirgV2nA",
        video_duration_sec: 2_520.0,
        video_start_sec: 24.0,
        name: "Col de la Colombière par Le Grand-Bornand",
        region: "Haute-Savoie · Aravis",
        country: "France",
        distance_m: 11_000.0,
        elevation_gain_m: 690.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.9422, 6.4275), (45.9918, 6.4754)],
    },
    FrenchYouTubeSpec {
        id: "yt-lacets-montvernier",
        youtube_id: "JsVd67QgjXI",
        video_duration_sec: 4_320.0,
        video_start_sec: 24.0,
        name: "Les Lacets de Montvernier & Col du Chaussy",
        region: "Savoie · Maurienne",
        country: "France",
        distance_m: 23_600.0,
        elevation_gain_m: 1_030.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.2845, 6.3519), (45.3208, 6.3457), (45.3575, 6.3416)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-de-vars",
        youtube_id: "Ugz8l3DHvqw",
        video_duration_sec: 4_080.0,
        video_start_sec: 24.0,
        name: "Col de Vars par Guillestre",
        region: "Hautes-Alpes · Ubaye",
        country: "France",
        distance_m: 19_600.0,
        elevation_gain_m: 1_120.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.6601, 6.6497), (44.5390, 6.7028)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-agnel",
        youtube_id: "nv0kfwYtGTA",
        video_duration_sec: 5_580.0,
        video_start_sec: 24.0,
        name: "Col Agnel par Château-Queyras",
        region: "Hautes-Alpes · Queyras",
        country: "France",
        distance_m: 23_200.0,
        elevation_gain_m: 1_360.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.7565, 6.7897), (44.6838, 6.9794)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-dallos",
        youtube_id: "pe9Pvri-9GU",
        video_duration_sec: 5_100.0,
        video_start_sec: 24.0,
        name: "Col d'Allos par Colmars",
        region: "Alpes-de-Haute-Provence · Verdon",
        country: "France",
        distance_m: 22_200.0,
        elevation_gain_m: 1_010.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.1816, 6.6263), (44.2974, 6.5944)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-cayolle",
        youtube_id: "YLsZWFHYYao",
        video_duration_sec: 6_300.0,
        video_start_sec: 24.0,
        name: "Col de la Cayolle par Barcelonnette",
        region: "Alpes-de-Haute-Provence · Ubaye",
        country: "France",
        distance_m: 30_000.0,
        elevation_gain_m: 1_200.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.3863, 6.6525), (44.2591, 6.7438)],
    },
    FrenchYouTubeSpec {
        id: "yt-balcon-auris",
        youtube_id: "b54StcxAtKQ",
        video_duration_sec: 3_600.0,
        video_start_sec: 24.0,
        name: "Route du Balcon d'Auris & Col de Cluy",
        region: "Isère · Oisans",
        country: "France",
        distance_m: 24_200.0,
        elevation_gain_m: 900.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.0558, 6.0289), (45.0468, 6.0853), (45.0566, 6.1038)],
    },
    FrenchYouTubeSpec {
        id: "yt-val-thorens",
        youtube_id: "tM1mMYn_jNI",
        video_duration_sec: 5_460.0,
        video_start_sec: 24.0,
        name: "Montée de Val Thorens par Moûtiers",
        region: "Savoie · Tarentaise",
        country: "France",
        distance_m: 37_700.0,
        elevation_gain_m: 1_850.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.4851, 6.5337), (45.2980, 6.5800)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-du-joly",
        youtube_id: "gbr5lVxqPIw",
        video_duration_sec: 4_620.0,
        video_start_sec: 24.0,
        name: "Col du Joly par Beaufort",
        region: "Savoie · Beaufortain",
        country: "France",
        distance_m: 25_100.0,
        elevation_gain_m: 1_240.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.7183, 6.5750), (45.7720, 6.6789)],
    },
    FrenchYouTubeSpec {
        id: "yt-mont-cenis",
        youtube_id: "R3A5qUy1wAw",
        video_duration_sec: 4_440.0,
        video_start_sec: 24.0,
        name: "Lac du Mont-Cenis par Lanslebourg",
        region: "Savoie · Haute-Maurienne",
        country: "France",
        distance_m: 11_100.0,
        elevation_gain_m: 700.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.2869, 6.8780), (45.2592, 6.9016)],
    },
    FrenchYouTubeSpec {
        id: "yt-aubisque-argeles",
        youtube_id: "Wl7xiPkkh_Y",
        video_duration_sec: 4_800.0,
        video_start_sec: 24.0,
        name: "Col d'Aubisque par Argelès-Gazost",
        region: "Hautes-Pyrénées · Pyrénées-Atlantiques",
        country: "France",
        distance_m: 29_800.0,
        elevation_gain_m: 1_450.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(43.0055, -0.0985), (42.9607, -0.2611), (42.9768, -0.3401)],
    },
    FrenchYouTubeSpec {
        id: "yt-aubisque-beost",
        youtube_id: "duK6X2CGtB4",
        video_duration_sec: 3_780.0,
        video_start_sec: 24.0,
        name: "Col d'Aubisque par Béost & Laruns",
        region: "Pyrénées-Atlantiques · Ossau",
        country: "France",
        distance_m: 16_500.0,
        elevation_gain_m: 1_190.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(42.9936, -0.4139), (42.9768, -0.3401)],
    },
    FrenchYouTubeSpec {
        id: "yt-aspin-arreau",
        youtube_id: "V1yzqJNCntM",
        video_duration_sec: 3_000.0,
        video_start_sec: 24.0,
        name: "Col d'Aspin par Arreau",
        region: "Hautes-Pyrénées · Aure",
        country: "France",
        distance_m: 12_500.0,
        elevation_gain_m: 780.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(42.9056, 0.3585), (42.9424, 0.3278)],
    },
    FrenchYouTubeSpec {
        id: "yt-peyresourde-arreau",
        youtube_id: "JR-gPjsUqSI",
        video_duration_sec: 3_240.0,
        video_start_sec: 24.0,
        name: "Col de Peyresourde par Arreau",
        region: "Hautes-Pyrénées · Louron",
        country: "France",
        distance_m: 21_300.0,
        elevation_gain_m: 875.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(42.9056, 0.3585), (42.7975, 0.4457)],
    },
    FrenchYouTubeSpec {
        id: "yt-hautacam",
        youtube_id: "6P9INvMpmK4",
        video_duration_sec: 3_420.0,
        video_start_sec: 24.0,
        name: "Hautacam & Col de Tramassel",
        region: "Hautes-Pyrénées",
        country: "France",
        distance_m: 17_400.0,
        elevation_gain_m: 1_180.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(43.0067, -0.0884), (42.9665, -0.0046)],
    },
    FrenchYouTubeSpec {
        id: "yt-port-de-bales",
        youtube_id: "toQzA1GozyM",
        video_duration_sec: 4_500.0,
        video_start_sec: 24.0,
        name: "Port de Balès par Bagnères-de-Luchon",
        region: "Haute-Garonne · Comminges",
        country: "France",
        distance_m: 20_500.0,
        elevation_gain_m: 1_130.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(42.7905, 0.5939), (42.8744, 0.5008)],
    },
    FrenchYouTubeSpec {
        id: "yt-marie-blanque",
        youtube_id: "HGRssyWI2FI",
        video_duration_sec: 2_040.0,
        video_start_sec: 24.0,
        name: "Col de Marie Blanque par Escot",
        region: "Pyrénées-Atlantiques · Béarn",
        country: "France",
        distance_m: 9_500.0,
        elevation_gain_m: 710.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(43.0748, -0.6061), (43.0703, -0.5076)],
    },
    FrenchYouTubeSpec {
        id: "yt-pailheres",
        youtube_id: "7vaRH15pB7Q",
        video_duration_sec: 4_200.0,
        video_start_sec: 24.0,
        name: "Col de Pailhères par Ax-les-Thermes",
        region: "Ariège · Pyrénées",
        country: "France",
        distance_m: 19_400.0,
        elevation_gain_m: 1_280.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(42.7198, 1.8389), (42.7336, 1.9926)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-des-tentes",
        youtube_id: "M0bIbOYKITM",
        video_duration_sec: 4_500.0,
        video_start_sec: 24.0,
        name: "Col des Tentes — Cirque de Gavarnie",
        region: "Hautes-Pyrénées",
        country: "France",
        distance_m: 19_700.0,
        elevation_gain_m: 1_220.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(42.7867, 0.0221), (42.7327, -0.0102), (42.7145, -0.0442)],
    },
    FrenchYouTubeSpec {
        id: "yt-ventoux-malaucene",
        youtube_id: "_R2iUza46Ao",
        video_duration_sec: 3_720.0,
        video_start_sec: 24.0,
        name: "Mont Ventoux par Malaucène",
        region: "Vaucluse · Provence",
        country: "France",
        distance_m: 21_200.0,
        elevation_gain_m: 1_570.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.1743, 5.1322), (44.1736, 5.2787)],
    },
    FrenchYouTubeSpec {
        id: "yt-ventoux-sault",
        youtube_id: "e50wmnyhk6E",
        video_duration_sec: 4_440.0,
        video_start_sec: 24.0,
        name: "Mont Ventoux par Sault",
        region: "Vaucluse · Provence",
        country: "France",
        distance_m: 25_900.0,
        elevation_gain_m: 1_152.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.0913, 5.4085), (44.1736, 5.2787)],
    },
    FrenchYouTubeSpec {
        id: "yt-verdon-galetas",
        youtube_id: "2kba23c0lqc",
        video_duration_sec: 3_240.0,
        video_start_sec: 24.0,
        name: "Gorges du Verdon — Pont du Galetas → La Palud",
        region: "Alpes-de-Haute-Provence · Verdon",
        country: "France",
        distance_m: 22_200.0,
        elevation_gain_m: 650.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(43.8007, 6.2450), (43.7798, 6.3413)],
    },
    FrenchYouTubeSpec {
        id: "yt-gorges-nesque",
        youtube_id: "iXpPn39WN2U",
        video_duration_sec: 6_300.0,
        video_start_sec: 24.0,
        name: "Gorges de la Nesque & Col de la Liguière",
        region: "Vaucluse · Provence",
        country: "France",
        distance_m: 42_400.0,
        elevation_gain_m: 900.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.0510, 5.2210), (44.0913, 5.4085), (43.9970, 5.4514)],
    },
    FrenchYouTubeSpec {
        id: "yt-luberon-villages",
        youtube_id: "XvOUQOK69TA",
        video_duration_sec: 4_140.0,
        video_start_sec: 24.0,
        name: "Villages perchés du Luberon",
        region: "Vaucluse · Provence",
        country: "France",
        distance_m: 26_000.0,
        elevation_gain_m: 550.0,
        difficulty: Difficulty::Vallonne,
        starter: false,
        waypoints: &[(43.8768, 5.1976), (43.8318, 5.2725), (43.8645, 5.3358)],
    },
    FrenchYouTubeSpec {
        id: "yt-couillole",
        youtube_id: "qm80lHoXr_M",
        video_duration_sec: 3_000.0,
        video_start_sec: 24.0,
        name: "Col de la Couillole par Saint-Sauveur-sur-Tinée",
        region: "Alpes-Maritimes · Mercantour",
        country: "France",
        distance_m: 16_900.0,
        elevation_gain_m: 1_175.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.0846, 7.1046), (44.1003, 7.0226)],
    },
    FrenchYouTubeSpec {
        id: "yt-grand-colombier-culoz",
        youtube_id: "ulYacxIuCAE",
        video_duration_sec: 3_360.0,
        video_start_sec: 24.0,
        name: "Col du Grand Colombier par Culoz",
        region: "Ain · Bugey",
        country: "France",
        distance_m: 14_000.0,
        elevation_gain_m: 1_255.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.8490, 5.7817), (45.9136, 5.7647)],
    },
    FrenchYouTubeSpec {
        id: "yt-cap-corse-nord",
        youtube_id: "ohHlR4joNiY",
        video_duration_sec: 5_520.0,
        video_start_sec: 24.0,
        name: "Cap Corse — Côte Nord",
        region: "Haute-Corse · Corse",
        country: "France",
        distance_m: 50_200.0,
        elevation_gain_m: 750.0,
        difficulty: Difficulty::Vallonne,
        starter: false,
        waypoints: &[(42.9660, 9.4557), (42.8258, 9.3547)],
    },
    FrenchYouTubeSpec {
        id: "yt-cote-dazur",
        youtube_id: "tmDn465M5VY",
        video_duration_sec: 6_900.0,
        video_start_sec: 24.0,
        name: "Côte d'Azur — Littoral & Collines",
        region: "Alpes-Maritimes · Côte d'Azur",
        country: "France",
        distance_m: 30_000.0,
        elevation_gain_m: 520.0,
        difficulty: Difficulty::Vallonne,
        starter: true,
        waypoints: &[(43.6961, 7.2718), (43.7384, 7.4246), (43.7745, 7.4975)],
    },
    FrenchYouTubeSpec {
        id: "yt-lac-sainte-croix",
        youtube_id: "3oCBPg2Webc",
        video_duration_sec: 6_600.0,
        video_start_sec: 24.0,
        name: "Tour du Lac de Sainte-Croix",
        region: "Var · Alpes-de-Haute-Provence",
        country: "France",
        distance_m: 58_700.0,
        elevation_gain_m: 720.0,
        difficulty: Difficulty::Vallonne,
        starter: true,
        waypoints: &[
            (43.8007, 6.2450),
            (43.7580, 6.1530),
            (43.7734, 6.2248),
            (43.8007, 6.2450),
        ],
    },
    FrenchYouTubeSpec {
        id: "yt-provence-hill-towns-1",
        youtube_id: "uS_almR9COw",
        video_duration_sec: 7_200.0,
        video_start_sec: 24.0,
        name: "Villages perchés de Provence — Étape 1",
        region: "Vaucluse · Provence",
        country: "France",
        distance_m: 34_900.0,
        elevation_gain_m: 640.0,
        difficulty: Difficulty::Vallonne,
        starter: false,
        waypoints: &[(43.9114, 5.2000), (43.8758, 5.2800), (43.8295, 5.3945)],
    },
    FrenchYouTubeSpec {
        id: "yt-provence-hill-towns-2",
        youtube_id: "OghCLn71hCw",
        video_duration_sec: 5_580.0,
        video_start_sec: 24.0,
        name: "Villages perchés de Provence — Étape 2",
        region: "Vaucluse · Provence",
        country: "France",
        distance_m: 33_600.0,
        elevation_gain_m: 580.0,
        difficulty: Difficulty::Vallonne,
        starter: false,
        waypoints: &[(43.8295, 5.3945), (43.8805, 5.4585), (43.9510, 5.3600)],
    },
    FrenchYouTubeSpec {
        id: "yt-verdon-etape-3",
        youtube_id: "G4dWFLYw6Is",
        video_duration_sec: 6_780.0,
        video_start_sec: 24.0,
        name: "Gorges du Verdon — Trigance → Pont du Galetas",
        region: "Var · Verdon",
        country: "France",
        distance_m: 58_200.0,
        elevation_gain_m: 950.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[
            (43.7611, 6.4450),
            (43.7290, 6.3180),
            (43.7590, 6.2460),
            (43.8007, 6.2450),
        ],
    },
    FrenchYouTubeSpec {
        id: "yt-lavandes-provence",
        youtube_id: "5IyUho9V4nc",
        video_duration_sec: 1_920.0,
        video_start_sec: 24.0,
        name: "Champs de Lavande & Tournesols — Valensole",
        region: "Alpes-de-Haute-Provence · Provence",
        country: "France",
        distance_m: 15_900.0,
        elevation_gain_m: 220.0,
        difficulty: Difficulty::Vallonne,
        starter: false,
        waypoints: &[(43.8380, 5.9830), (43.8410, 6.0850)],
    },
    FrenchYouTubeSpec {
        id: "yt-ventoux-contreforts-1",
        youtube_id: "U31LDuvGVvo",
        video_duration_sec: 5_940.0,
        video_start_sec: 24.0,
        name: "Contreforts du Mont Ventoux — Étape 1",
        region: "Vaucluse · Provence",
        country: "France",
        distance_m: 28_100.0,
        elevation_gain_m: 520.0,
        difficulty: Difficulty::Vallonne,
        starter: false,
        waypoints: &[(44.2412, 5.0745), (44.2150, 5.2140), (44.1743, 5.1322)],
    },
    FrenchYouTubeSpec {
        id: "yt-ventoux-contreforts-2",
        youtube_id: "L9bJyNffa0U",
        video_duration_sec: 5_220.0,
        video_start_sec: 24.0,
        name: "Contreforts du Mont Ventoux — Étape 2",
        region: "Vaucluse · Drôme Provençale",
        country: "France",
        distance_m: 20_500.0,
        elevation_gain_m: 410.0,
        difficulty: Difficulty::Vallonne,
        starter: false,
        waypoints: &[(44.1743, 5.1322), (44.1228, 5.1802), (44.0885, 5.1270)],
    },
    FrenchYouTubeSpec {
        id: "yt-gorges-cians",
        youtube_id: "qEL7wsyv7XM",
        video_duration_sec: 4_860.0,
        video_start_sec: 24.0,
        name: "Gorges du Cians & Col de la Couillole",
        region: "Alpes-Maritimes · Mercantour",
        country: "France",
        distance_m: 28_200.0,
        elevation_gain_m: 1_250.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.0005, 6.9930), (44.0830, 6.9820), (44.1003, 7.0226)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-du-sabot",
        youtube_id: "gnKJq-4MXl0",
        video_duration_sec: 4_500.0,
        video_start_sec: 24.0,
        name: "Col du Sabot — Joyaux de l'Isère",
        region: "Isère · Oisans",
        country: "France",
        distance_m: 9_500.0,
        elevation_gain_m: 890.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.1460, 6.0650), (45.1885, 6.0822)],
    },
    FrenchYouTubeSpec {
        id: "yt-la-berarde",
        youtube_id: "W8M4e2oVXGs",
        video_duration_sec: 4_320.0,
        video_start_sec: 24.0,
        name: "Vallée du Vénéon → La Bérarde",
        region: "Isère · Écrins",
        country: "France",
        distance_m: 34_900.0,
        elevation_gain_m: 1_050.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.0175, 6.0910), (44.9333, 6.2908)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-du-solude",
        youtube_id: "gj1mtVhHhqY",
        video_duration_sec: 3_060.0,
        video_start_sec: 24.0,
        name: "Col du Solude — Balcon de l'Oisans",
        region: "Isère · Oisans",
        country: "France",
        distance_m: 14_900.0,
        elevation_gain_m: 950.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.0558, 6.0289), (45.0226, 6.0218)],
    },
    FrenchYouTubeSpec {
        id: "yt-oulles",
        youtube_id: "S2wa1Ol-KKQ",
        video_duration_sec: 2_400.0,
        video_start_sec: 24.0,
        name: "Montée d'Oulles — Joyaux de l'Isère",
        region: "Isère · Oisans",
        country: "France",
        distance_m: 8_800.0,
        elevation_gain_m: 720.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.0675, 6.0175), (45.0740, 5.9822)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-dornon",
        youtube_id: "QWJmdGSCBoY",
        video_duration_sec: 2_100.0,
        video_start_sec: 24.0,
        name: "Col d'Ornon par Bourg-d'Oisans",
        region: "Isère · Oisans",
        country: "France",
        distance_m: 15_300.0,
        elevation_gain_m: 640.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.0558, 6.0289), (44.9964, 5.9669)],
    },
    FrenchYouTubeSpec {
        id: "yt-sarenne-alpe-dhuez",
        youtube_id: "5PkpZiWB6WU",
        video_duration_sec: 4_860.0,
        video_start_sec: 24.0,
        name: "Col de Sarenne par l'Alpe d'Huez",
        region: "Isère · Oisans",
        country: "France",
        distance_m: 23_500.0,
        elevation_gain_m: 1_380.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.0558, 6.0289), (45.0915, 6.0695), (45.0853, 6.1432)],
    },
    FrenchYouTubeSpec {
        id: "yt-alpe-dhuez-lac-besson",
        youtube_id: "yZYRw7JPPiU",
        video_duration_sec: 4_380.0,
        video_start_sec: 24.0,
        name: "Alpe d'Huez & Lac Besson",
        region: "Isère · Oisans",
        country: "France",
        distance_m: 19_200.0,
        elevation_gain_m: 1_320.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.0558, 6.0289), (45.0915, 6.0695), (45.1112, 6.0815)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-de-larche",
        youtube_id: "XKyyr23Cnyc",
        video_duration_sec: 2_460.0,
        video_start_sec: 24.0,
        name: "Col de Larche — Vallée de l'Ubaye",
        region: "Alpes-de-Haute-Provence · Ubaye",
        country: "France",
        distance_m: 5_900.0,
        elevation_gain_m: 350.0,
        difficulty: Difficulty::Vallonne,
        starter: false,
        waypoints: &[(44.4510, 6.8480), (44.4222, 6.8975)],
    },
    FrenchYouTubeSpec {
        id: "yt-col-des-champs",
        youtube_id: "jqShJ7sQOeE",
        video_duration_sec: 6_660.0,
        video_start_sec: 24.0,
        name: "Col des Champs par Guillaumes",
        region: "Alpes-Maritimes · Mercantour",
        country: "France",
        distance_m: 28_500.0,
        elevation_gain_m: 1_300.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(44.0890, 6.8540), (44.1753, 6.6939)],
    },
    FrenchYouTubeSpec {
        id: "yt-superbagneres",
        youtube_id: "dUF2adbQPvc",
        video_duration_sec: 3_660.0,
        video_start_sec: 24.0,
        name: "Superbagnères par Bagnères-de-Luchon",
        region: "Haute-Garonne · Pyrénées",
        country: "France",
        distance_m: 18_300.0,
        elevation_gain_m: 1_170.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(42.7905, 0.5939), (42.7664, 0.5784)],
    },
    FrenchYouTubeSpec {
        id: "yt-bagargui",
        youtube_id: "7OeN-G4Jtqs",
        video_duration_sec: 3_840.0,
        video_start_sec: 24.0,
        name: "Col de Bagargui & Burdincurutcheta",
        region: "Pyrénées-Atlantiques · Pays Basque",
        country: "France",
        distance_m: 19_600.0,
        elevation_gain_m: 1_120.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(43.0970, -1.0450), (43.0580, -1.0420), (43.0381, -1.0247)],
    },
    FrenchYouTubeSpec {
        id: "yt-saint-ignace",
        youtube_id: "SAjNegzUWQo",
        video_duration_sec: 780.0,
        video_start_sec: 24.0,
        name: "Col de Saint-Ignace par Ascain",
        region: "Pyrénées-Atlantiques · Pays Basque",
        country: "France",
        distance_m: 4_700.0,
        elevation_gain_m: 175.0,
        difficulty: Difficulty::Vallonne,
        starter: false,
        waypoints: &[(43.3460, -1.6210), (43.3219, -1.6004)],
    },
    FrenchYouTubeSpec {
        id: "yt-grand-colombier-artemare",
        youtube_id: "oinAmS2pcE4",
        video_duration_sec: 3_960.0,
        video_start_sec: 24.0,
        name: "Col du Grand Colombier par Artemare",
        region: "Ain · Bugey",
        country: "France",
        distance_m: 21_600.0,
        elevation_gain_m: 1_240.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.8748, 5.6915), (45.9136, 5.7647)],
    },
    FrenchYouTubeSpec {
        id: "yt-grand-colombier-anglefort",
        youtube_id: "6wSnVqh7vL8",
        video_duration_sec: 3_120.0,
        video_start_sec: 24.0,
        name: "Col du Grand Colombier par Anglefort",
        region: "Ain · Bugey",
        country: "France",
        distance_m: 11_900.0,
        elevation_gain_m: 1_120.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.9122, 5.8094), (45.9136, 5.7647)],
    },
    FrenchYouTubeSpec {
        id: "yt-grand-colombier-lochieu",
        youtube_id: "-XXDbxxt3hY",
        video_duration_sec: 2_460.0,
        video_start_sec: 24.0,
        name: "Col du Grand Colombier par Lochieu",
        region: "Ain · Bugey",
        country: "France",
        distance_m: 24_000.0,
        elevation_gain_m: 900.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.9300, 5.7270), (45.9136, 5.7647)],
    },
    FrenchYouTubeSpec {
        id: "yt-glandon-st-jean",
        youtube_id: "cmIbZ71ybNo",
        video_duration_sec: 5_100.0,
        video_start_sec: 24.0,
        name: "Col du Glandon via Croix de Fer — Saint-Jean",
        region: "Savoie · Maurienne",
        country: "France",
        distance_m: 32_200.0,
        elevation_gain_m: 1_580.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.2768, 6.3484), (45.2275, 6.2032), (45.2397, 6.1755)],
    },
    FrenchYouTubeSpec {
        id: "yt-aubisque-soulor-ferrieres",
        youtube_id: "JCOmJHS7qZk",
        video_duration_sec: 4_800.0,
        video_start_sec: 24.0,
        name: "Col d'Aubisque via Col du Soulor — Ferrières",
        region: "Hautes-Pyrénées · Ossau",
        country: "France",
        distance_m: 21_600.0,
        elevation_gain_m: 1_190.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(43.0085, -0.2640), (42.9607, -0.2611), (42.9768, -0.3401)],
    },
    FrenchYouTubeSpec {
        id: "yt-galibier-st-michel",
        youtube_id: "E-wD-N-RhWA",
        video_duration_sec: 8_160.0,
        video_start_sec: 24.0,
        name: "Col du Galibier intégral — Saint-Michel-de-Maurienne",
        region: "Savoie · Hautes-Alpes",
        country: "France",
        distance_m: 36_400.0,
        elevation_gain_m: 2_090.0,
        difficulty: Difficulty::Montagne,
        starter: false,
        waypoints: &[(45.2185, 6.4735), (45.1653, 6.4285), (45.0641, 6.4077)],
    },
];

pub fn find_french_youtube_spec(id: &str) -> Option<&'static FrenchYouTubeSpec> {
    FRENCH_YOUTUBE_HD_SPECS.iter().find(|spec| spec.id == id)
}

pub fn french_youtube_starter_specs() -> Vec<&'static FrenchYouTubeSpec> {
    FRENCH_YOUTUBE_HD_SPECS
        .iter()
        .filter(|spec| spec.starter)
        .collect()
}

pub fn french_youtube_catalog_entries() -> Vec<CatalogEntry> {
    FRENCH_YOUTUBE_HD_SPECS
        .iter()
        .map(|spec| CatalogEntry {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            region: spec.region.to_string(),
            country: spec.country.to_string(),
            distance_m: spec.distance_m,
            elevation_gain_m: spec.elevation_gain_m,
            difficulty: spec.difficulty,
            codec: "Vidéo 1080p".to_string(),
            size_label: "Vidéo locale 1080p".to_string(),
            source_name: "Bike the World HD".to_string(),
            page_url: format!("https://www.youtube.com/watch?v={}", spec.youtube_id),
            download_url: Some(format!("youtube://{}", spec.youtube_id)),
            installed: false,
        })
        .collect()
}

#[derive(Debug, Deserialize)]
struct OsrmResponse {
    #[serde(default)]
    routes: Vec<OsrmRoute>,
}

#[derive(Debug, Deserialize)]
struct OsrmRoute {
    geometry: OsrmGeometry,
}

#[derive(Debug, Deserialize)]
struct OsrmGeometry {
    #[serde(default)]
    coordinates: Vec<[f64; 2]>,
}

#[derive(Debug, Deserialize)]
struct OpenTopoDataResponse {
    #[serde(default)]
    results: Vec<OpenTopoDataPoint>,
}

#[derive(Debug, Deserialize)]
struct OpenTopoDataPoint {
    #[serde(default)]
    elevation: Option<f64>,
}

#[derive(Debug, Serialize)]
struct OpenElevationRequest {
    locations: Vec<OpenElevationLocation>,
}

#[derive(Debug, Serialize)]
struct OpenElevationLocation {
    latitude: f64,
    longitude: f64,
}

#[derive(Debug, Deserialize)]
struct OpenElevationResponse {
    #[serde(default)]
    results: Vec<OpenElevationResult>,
}

#[derive(Debug, Deserialize)]
struct OpenElevationResult {
    #[serde(default)]
    elevation: Option<f64>,
}

fn opentopodata_gate() -> &'static Mutex<Option<Instant>> {
    static GATE: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(None))
}

fn downsample_indices(total_len: usize, max_samples: usize) -> Vec<usize> {
    if total_len == 0 {
        return Vec::new();
    }
    let cap = max_samples.max(2);
    if total_len <= cap {
        return (0..total_len).collect();
    }
    let last = total_len - 1;
    let mut indices = Vec::with_capacity(cap);
    for i in 0..cap {
        let idx = (i * last) / (cap - 1);
        if indices.last().copied() != Some(idx) {
            indices.push(idx);
        }
    }
    if indices.last().copied() != Some(last) {
        indices.push(last);
    }
    indices
}

fn interpolate_elevations_onto_polyline(
    coords: &[[f64; 2]],
    sampled: &[(usize, f64)],
    fallback_gain_m: f64,
) -> Vec<RawTrackPoint> {
    if coords.is_empty() {
        return Vec::new();
    }

    let mut cum_dist = Vec::with_capacity(coords.len());
    cum_dist.push(0.0);
    for pair in coords.windows(2) {
        let seg = haversine_distance_m(pair[0][1], pair[0][0], pair[1][1], pair[1][0]);
        let prev = cum_dist.last().copied().unwrap_or(0.0);
        cum_dist.push(prev + seg);
    }
    let total_dist = cum_dist.last().copied().unwrap_or(0.0).max(1.0);

    let mut table: Vec<(f64, f64)> = sampled
        .iter()
        .filter_map(|&(idx, alt)| {
            if alt.is_finite() {
                cum_dist.get(idx).copied().map(|d| (d, alt))
            } else {
                None
            }
        })
        .collect();
    table.sort_by(|a, b| a.0.total_cmp(&b.0));

    if table.len() < 2 {
        let base_alt = 400.0;
        let gain = fallback_gain_m.max(0.0);
        return coords
            .iter()
            .zip(cum_dist)
            .map(|(c, d)| {
                let frac = (d / total_dist).clamp(0.0, 1.0);
                RawTrackPoint {
                    lat: c[1],
                    lon: c[0],
                    alt_m: base_alt + gain * frac,
                }
            })
            .collect();
    }

    if table.len() >= 3 {
        let mut despiked = table.clone();
        for idx in 1..table.len() - 1 {
            let mut triple = [table[idx - 1].1, table[idx].1, table[idx + 1].1];
            triple.sort_by(|a, b| a.total_cmp(b));
            despiked[idx].1 = triple[1];
        }
        let table_dists: Vec<f64> = despiked.iter().map(|&(d, _)| d).collect();
        let mut table_alts: Vec<f64> = despiked.iter().map(|&(_, a)| a).collect();
        despike_elevation_endpoints(&table_dists, &mut table_alts);
        for (slot, alt) in despiked.iter_mut().zip(table_alts) {
            slot.1 = alt;
        }
        table = despiked;
    }

    let max_step_grade = 0.16;
    for idx in 1..table.len() {
        let step_d = (table[idx].0 - table[idx - 1].0).max(0.0);
        if step_d > 1.0 {
            let max_delta = step_d * max_step_grade;
            let prev_alt = table[idx - 1].1;
            let clamped = (table[idx].1 - prev_alt).clamp(-max_delta, max_delta);
            table[idx].1 = prev_alt + clamped;
        }
    }

    let first_alt = table[0].1;
    let last_alt = table[table.len() - 1].1;
    let first_d = table[0].0;
    let last_d = table[table.len() - 1].0;

    coords
        .iter()
        .zip(cum_dist)
        .map(|(c, d)| {
            let alt_m = if d <= first_d {
                first_alt
            } else if d >= last_d {
                last_alt
            } else {
                let idx = table
                    .partition_point(|&(td, _)| td <= d)
                    .clamp(1, table.len() - 1);
                let (d0, a0) = table[idx - 1];
                let (d1, a1) = table[idx];
                if (d1 - d0).abs() < 1e-6 {
                    a0
                } else {
                    a0 + (a1 - a0) * ((d - d0) / (d1 - d0))
                }
            };
            RawTrackPoint {
                lat: c[1],
                lon: c[0],
                alt_m,
            }
        })
        .collect()
}

async fn fetch_osrm_geometry(
    client: &reqwest::Client,
    waypoints: &[(f64, f64)],
) -> Result<Vec<[f64; 2]>> {
    if waypoints.len() < 2 {
        return Err(VelowayError::InvalidRoute(
            "Points de passage insuffisants pour OSRM".to_string(),
        ));
    }
    let coords_param = waypoints
        .iter()
        .map(|&(lat, lon)| format!("{lon:.6},{lat:.6}"))
        .collect::<Vec<_>>()
        .join(";");
    let url = format!(
        "https://router.project-osrm.org/route/v1/driving/{coords_param}?overview=full&geometries=geojson"
    );
    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Err(VelowayError::InvalidRoute(format!(
            "Échec OSRM (HTTP {})",
            resp.status()
        )));
    }
    let parsed: OsrmResponse = resp.json().await?;
    let coords = parsed
        .routes
        .into_iter()
        .next()
        .map(|r| r.geometry.coordinates)
        .unwrap_or_default();
    if coords.len() < 2 {
        return Err(VelowayError::InvalidRoute(
            "Géométrie OSRM vide".to_string(),
        ));
    }
    Ok(coords)
}

async fn fetch_srtm_opentopodata(
    client: &reqwest::Client,
    coords: &[[f64; 2]],
    indices: &[usize],
) -> Option<Vec<(usize, f64)>> {
    let locations = indices
        .iter()
        .map(|&idx| format!("{:.5},{:.5}", coords[idx][1], coords[idx][0]))
        .collect::<Vec<_>>()
        .join("|");
    let url = format!("https://api.opentopodata.org/v1/srtm30m?locations={locations}");

    {
        let mut last_call = opentopodata_gate().lock().await;
        if let Some(prev) = *last_call {
            let elapsed = prev.elapsed();
            let min_gap = Duration::from_millis(OPENTOPODATA_MIN_INTERVAL_MS);
            if elapsed < min_gap {
                tokio::time::sleep(min_gap - elapsed).await;
            }
        }
        *last_call = Some(Instant::now());
    }

    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let parsed: OpenTopoDataResponse = resp.json().await.ok()?;
    if parsed.results.len() != indices.len() {
        return None;
    }
    let out: Vec<(usize, f64)> = indices
        .iter()
        .zip(parsed.results)
        .filter_map(|(&idx, item)| item.elevation.filter(|e| e.is_finite()).map(|e| (idx, e)))
        .collect();
    if out.len() >= 2 {
        Some(out)
    } else {
        None
    }
}

async fn fetch_open_elevation(
    client: &reqwest::Client,
    coords: &[[f64; 2]],
    indices: &[usize],
) -> Option<Vec<(usize, f64)>> {
    let payload = OpenElevationRequest {
        locations: indices
            .iter()
            .map(|&idx| OpenElevationLocation {
                latitude: coords[idx][1],
                longitude: coords[idx][0],
            })
            .collect(),
    };
    let resp = client
        .post("https://api.open-elevation.com/api/v1/lookup")
        .json(&payload)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let parsed: OpenElevationResponse = resp.json().await.ok()?;
    if parsed.results.len() != indices.len() {
        return None;
    }
    let out: Vec<(usize, f64)> = indices
        .iter()
        .zip(parsed.results)
        .filter_map(|(&idx, item)| item.elevation.filter(|e| e.is_finite()).map(|e| (idx, e)))
        .collect();
    if out.len() >= 2 {
        Some(out)
    } else {
        None
    }
}

pub async fn install_youtube_hd_route(
    spec: &FrenchYouTubeSpec,
    library: &RouteLibrary,
) -> Result<RouteManifest> {
    let client = reqwest::Client::builder()
        .user_agent("Veloway/0.1 (indoor cycling simulator)")
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    install_youtube_hd_route_with_client(&client, spec, library).await
}

pub(crate) async fn install_youtube_hd_route_with_client(
    client: &reqwest::Client,
    spec: &FrenchYouTubeSpec,
    library: &RouteLibrary,
) -> Result<RouteManifest> {
    let coords = fetch_osrm_geometry(client, spec.waypoints).await?;
    let sample_indices = downsample_indices(coords.len(), MAX_SRTM_SAMPLE_POINTS);

    let sampled_elevations = match fetch_srtm_opentopodata(client, &coords, &sample_indices).await {
        Some(elevs) => elevs,
        None => fetch_open_elevation(client, &coords, &sample_indices)
            .await
            .unwrap_or_default(),
    };

    let raw_points =
        interpolate_elevations_onto_polyline(&coords, &sampled_elevations, spec.elevation_gain_m);
    let mut points = resample_track(&raw_points, YOUTUBE_RESAMPLE_STEP_M);
    let alts: Vec<f64> = points.iter().map(|p| p.alt_m).collect();
    let smoothed = smooth_elevation_savgol(&smooth_elevation_savgol(&alts));
    for (pt, alt) in points.iter_mut().zip(smoothed) {
        pt.alt_m = alt;
    }
    let stats = compute_grades_and_gain(&mut points);
    let distance_m = points.last().map(|p| p.dist_m).unwrap_or(spec.distance_m);

    let active_duration =
        (spec.video_duration_sec - spec.video_start_sec - YOUTUBE_OUTRO_MARGIN_SEC).max(60.0);
    assign_slope_weighted_video_times(&mut points, active_duration);
    for pt in &mut points {
        if let Some(t) = pt.video_sec {
            pt.video_sec = Some(t + spec.video_start_sec);
        }
    }

    let start_sec_int = spec.video_start_sec.round().max(0.0) as u64;
    let manifest = RouteManifest {
        id: spec.id.to_string(),
        name: spec.name.to_string(),
        region: spec.region.to_string(),
        country: spec.country.to_string(),
        visual_mode: VisualMode::Video,
        distance_m,
        elevation_gain_m: stats.total_gain_m,
        max_grade_pct: stats.max_grade_pct,
        avg_grade_pct: stats.avg_grade_pct,
        difficulty: if stats.total_gain_m > 10.0 {
            stats.difficulty
        } else {
            spec.difficulty
        },
        video_file: None,
        video_url: Some(format!(
            "youtube://{}?start={start_sec_int}",
            spec.youtube_id
        )),
        thumbnail_file: Some("thumb.svg".to_string()),
        thumbnail_url: Some(format!(
            "https://i.ytimg.com/vi/{}/hqdefault.jpg",
            spec.youtube_id
        )),
        points,
    };

    let dir = library.route_dir(&manifest.id);
    fs::create_dir_all(&dir)?;
    let svg = generate_route_thumbnail_svg(&manifest);
    fs::write(dir.join("thumb.svg"), svg)?;
    library.save_manifest(&manifest)?;

    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn french_youtube_catalog_has_76_unique_valid_routes_and_10_starters() {
        assert_eq!(FRENCH_YOUTUBE_HD_SPECS.len(), 76);

        let starters = french_youtube_starter_specs();
        assert_eq!(starters.len(), 10);

        let mut ids = HashSet::new();
        let mut yt_ids = HashSet::new();

        for spec in &FRENCH_YOUTUBE_HD_SPECS {
            assert!(spec.id.starts_with("yt-"), "bad id {}", spec.id);
            assert!(ids.insert(spec.id), "duplicate id {}", spec.id);
            assert_eq!(spec.youtube_id.len(), 11, "bad yt id {}", spec.youtube_id);
            assert!(
                yt_ids.insert(spec.youtube_id),
                "duplicate yt {}",
                spec.youtube_id
            );
            assert_eq!(spec.country, "France");
            assert!(spec.distance_m >= 4_000.0);
            assert!(spec.elevation_gain_m >= 100.0);
            assert!(spec.video_duration_sec > spec.video_start_sec + 60.0);
            assert!(spec.waypoints.len() >= 2);
            for &(lat, lon) in spec.waypoints {
                assert!(
                    (41.0..=51.5).contains(&lat) && (-5.5..=10.0).contains(&lon),
                    "out-of-France coords for {}: ({lat}, {lon})",
                    spec.id
                );
            }
        }

        let entries = french_youtube_catalog_entries();
        assert_eq!(entries.len(), 76);
        assert!(entries.iter().all(|e| e.codec == "Vidéo 1080p"));
        assert!(entries.iter().all(|e| e.size_label == "Vidéo locale 1080p"));
        assert!(entries.iter().all(|e| e.source_name == "Bike the World HD"));
        assert!(entries.iter().all(|e| e
            .download_url
            .as_deref()
            .is_some_and(|u| u.starts_with("youtube://"))));
    }

    #[test]
    fn downsample_indices_caps_and_includes_endpoints() {
        let small = downsample_indices(10, 90);
        assert_eq!(small, (0..10).collect::<Vec<_>>());

        let large = downsample_indices(500, 90);
        assert_eq!(large.len(), 90);
        assert_eq!(large.first().copied(), Some(0));
        assert_eq!(large.last().copied(), Some(499));
        for pair in large.windows(2) {
            assert!(pair[0] < pair[1]);
        }
    }

    #[test]
    fn interpolates_srtm_samples_and_falls_back_to_climb_ramp() {
        let coords = [[6.0, 45.0], [6.0, 45.01], [6.0, 45.02]];
        let samples = [(0usize, 700.0), (2usize, 900.0)];
        let raw = interpolate_elevations_onto_polyline(&coords, &samples, 200.0);
        assert_eq!(raw.len(), 3);
        assert!((raw[0].alt_m - 700.0).abs() < 1e-6);
        assert!((raw[1].alt_m - 800.0).abs() < 1.0);
        assert!((raw[2].alt_m - 900.0).abs() < 1e-6);

        let fallback = interpolate_elevations_onto_polyline(&coords, &[], 1_000.0);
        assert_eq!(fallback.len(), 3);
        assert!((fallback[0].alt_m - 400.0).abs() < 1e-6);
        assert!((fallback[2].alt_m - 1_400.0).abs() < 1e-6);
    }

    #[test]
    fn interpolate_elevations_despikes_bad_start_and_end_srtm_samples() {
        let coords: Vec<[f64; 2]> = (0..6).map(|i| [6.0, 45.0 + (i as f64) * 0.002]).collect();
        let samples = [
            (0usize, 900.0),
            (1usize, 500.0),
            (2usize, 510.0),
            (3usize, 520.0),
            (4usize, 530.0),
            (5usize, 100.0),
        ];
        let raw = interpolate_elevations_onto_polyline(&coords, &samples, 100.0);
        assert!(
            (raw[0].alt_m - 500.0).abs() < 20.0,
            "start SRTM spike must be despiked, got {}",
            raw[0].alt_m
        );
        assert!(
            (raw[5].alt_m - 540.0).abs() < 20.0,
            "end SRTM spike must be despiked, got {}",
            raw[5].alt_m
        );
    }
}
