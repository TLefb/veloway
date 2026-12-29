use std::fmt::Write as _;

use chrono::{DateTime, Duration, SecondsFormat, Utc};

use crate::route::{sample_at_distance, slugify, RouteManifest};
use crate::types::{ExportedRideFile, RideRecord};

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn parse_start_time(started_at_iso: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(started_at_iso)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn format_iso(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn sample_coords(route: Option<&RouteManifest>, distance_m: f64) -> (f64, f64) {
    route
        .and_then(|r| sample_at_distance(&r.points, distance_m))
        .map(|s| (s.lat, s.lon))
        .unwrap_or((0.0, 0.0))
}

pub fn export_ride_gpx(record: &RideRecord, route: Option<&RouteManifest>) -> ExportedRideFile {
    let start_dt = parse_start_time(&record.started_at_iso);
    let start_iso = format_iso(start_dt);
    let escaped_name = xml_escape(&record.route_name);
    let filename = format!(
        "veloway-{}-{}.gpx",
        slugify(&record.route_name),
        start_dt.format("%Y%m%d-%H%M")
    );

    let mut xml = String::with_capacity(record.samples.len() * 220 + 512);
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        xml,
        r#"<gpx version="1.1" creator="Veloway" xmlns="http://www.topografix.com/GPX/1/1" xmlns:gpxtpx="http://www.garmin.com/xmlschemas/TrackPointExtension/v1">"#
    );
    let _ = writeln!(xml, "  <metadata>");
    let _ = writeln!(xml, "    <name>{escaped_name}</name>");
    let _ = writeln!(xml, "    <time>{start_iso}</time>");
    let _ = writeln!(xml, "  </metadata>");
    let _ = writeln!(xml, "  <trk>");
    let _ = writeln!(xml, "    <name>{escaped_name}</name>");
    let _ = writeln!(xml, "    <type>VirtualRide</type>");
    let _ = writeln!(xml, "    <trkseg>");

    for sample in &record.samples {
        let (lat, lon) = sample_coords(route, sample.distance_m);
        let sample_dt =
            start_dt + Duration::milliseconds((sample.elapsed_sec * 1000.0).round() as i64);
        let sample_iso = format_iso(sample_dt);
        let power = sample.power_w.max(0.0).round() as u32;
        let cadence = sample.cadence_rpm.max(0.0).round() as u16;

        let _ = writeln!(xml, r#"      <trkpt lat="{lat:.6}" lon="{lon:.6}">"#);
        let _ = writeln!(xml, "        <ele>{:.1}</ele>", sample.altitude_m);
        let _ = writeln!(xml, "        <time>{sample_iso}</time>");
        let _ = writeln!(xml, "        <extensions>");
        let _ = writeln!(xml, "          <power>{power}</power>");
        let _ = writeln!(xml, "          <gpxtpx:TrackPointExtension>");
        if let Some(hr) = sample.heart_rate_bpm {
            let _ = writeln!(xml, "            <gpxtpx:hr>{hr}</gpxtpx:hr>");
        }
        let _ = writeln!(xml, "            <gpxtpx:cad>{cadence}</gpxtpx:cad>");
        let _ = writeln!(xml, "          </gpxtpx:TrackPointExtension>");
        let _ = writeln!(xml, "        </extensions>");
        let _ = writeln!(xml, "      </trkpt>");
    }

    let _ = writeln!(xml, "    </trkseg>");
    let _ = writeln!(xml, "  </trk>");
    let _ = writeln!(xml, "</gpx>");

    ExportedRideFile {
        filename,
        mime_type: "application/gpx+xml".to_string(),
        content: xml,
    }
}

pub fn export_ride_tcx(record: &RideRecord, route: Option<&RouteManifest>) -> ExportedRideFile {
    let start_dt = parse_start_time(&record.started_at_iso);
    let start_iso = format_iso(start_dt);
    let escaped_name = xml_escape(&record.route_name);
    let filename = format!(
        "veloway-{}-{}.tcx",
        slugify(&record.route_name),
        start_dt.format("%Y%m%d-%H%M")
    );
    let calories = record.kilojoules.max(0.0).round() as u32;

    let mut xml = String::with_capacity(record.samples.len() * 320 + 768);
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        xml,
        r#"<TrainingCenterDatabase xmlns="http://www.garmin.com/xmlschemas/TrainingCenterDatabase/v2" xmlns:ns3="http://www.garmin.com/xmlschemas/ActivityExtension/v2">"#
    );
    let _ = writeln!(xml, "  <Activities>");
    let _ = writeln!(xml, r#"    <Activity Sport="Biking">"#);
    let _ = writeln!(xml, "      <Id>{start_iso}</Id>");
    let _ = writeln!(xml, "      <Notes>{escaped_name}</Notes>");
    let _ = writeln!(xml, r#"      <Lap StartTime="{start_iso}">"#);
    let _ = writeln!(
        xml,
        "        <TotalTimeSeconds>{:.1}</TotalTimeSeconds>",
        record.duration_sec.max(0.0)
    );
    let _ = writeln!(
        xml,
        "        <DistanceMeters>{:.1}</DistanceMeters>",
        record.distance_m.max(0.0)
    );
    let _ = writeln!(xml, "        <Calories>{calories}</Calories>");
    if let Some(avg_hr) = record.avg_hr_bpm {
        let _ = writeln!(
            xml,
            "        <AverageHeartRateBpm><Value>{}</Value></AverageHeartRateBpm>",
            avg_hr.max(0.0).round() as u16
        );
    }
    if let Some(max_hr) = record.max_hr_bpm {
        let _ = writeln!(
            xml,
            "        <MaximumHeartRateBpm><Value>{max_hr}</Value></MaximumHeartRateBpm>"
        );
    }
    let _ = writeln!(xml, "        <Intensity>Active</Intensity>");
    let _ = writeln!(xml, "        <TriggerMethod>Manual</TriggerMethod>");
    let _ = writeln!(xml, "        <Track>");

    let first_dist = record.samples.first().map(|s| s.distance_m).unwrap_or(0.0);
    for sample in &record.samples {
        let (lat, lon) = sample_coords(route, sample.distance_m);
        let sample_dt =
            start_dt + Duration::milliseconds((sample.elapsed_sec * 1000.0).round() as i64);
        let sample_iso = format_iso(sample_dt);
        let speed_mps = (sample.speed_kmh / 3.6).max(0.0);
        let watts = sample.power_w.max(0.0).round() as u32;
        let cadence = sample.cadence_rpm.clamp(0.0, 254.0).round() as u8;
        let trackpoint_dist_m = (sample.distance_m - first_dist).max(0.0);

        let _ = writeln!(xml, "          <Trackpoint>");
        let _ = writeln!(xml, "            <Time>{sample_iso}</Time>");
        let _ = writeln!(xml, "            <Position>");
        let _ = writeln!(
            xml,
            "              <LatitudeDegrees>{lat:.6}</LatitudeDegrees>"
        );
        let _ = writeln!(
            xml,
            "              <LongitudeDegrees>{lon:.6}</LongitudeDegrees>"
        );
        let _ = writeln!(xml, "            </Position>");
        let _ = writeln!(
            xml,
            "            <AltitudeMeters>{:.1}</AltitudeMeters>",
            sample.altitude_m
        );
        let _ = writeln!(
            xml,
            "            <DistanceMeters>{trackpoint_dist_m:.1}</DistanceMeters>"
        );
        if let Some(hr) = sample.heart_rate_bpm {
            let _ = writeln!(
                xml,
                "            <HeartRateBpm><Value>{hr}</Value></HeartRateBpm>"
            );
        }
        let _ = writeln!(xml, "            <Cadence>{cadence}</Cadence>");
        let _ = writeln!(xml, "            <Extensions>");
        let _ = writeln!(xml, "              <ns3:TPX>");
        let _ = writeln!(xml, "                <ns3:Speed>{speed_mps:.2}</ns3:Speed>");
        let _ = writeln!(xml, "                <ns3:Watts>{watts}</ns3:Watts>");
        let _ = writeln!(xml, "              </ns3:TPX>");
        let _ = writeln!(xml, "            </Extensions>");
        let _ = writeln!(xml, "          </Trackpoint>");
    }

    let _ = writeln!(xml, "        </Track>");
    let _ = writeln!(xml, "      </Lap>");
    let _ = writeln!(xml, "    </Activity>");
    let _ = writeln!(xml, "  </Activities>");
    let _ = writeln!(xml, "</TrainingCenterDatabase>");

    ExportedRideFile {
        filename,
        mime_type: "application/vnd.garmin.tcx+xml".to_string(),
        content: xml,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Difficulty, RideSample, RoutePoint, VisualMode};

    fn sample_manifest() -> RouteManifest {
        RouteManifest {
            id: "col-test".to_string(),
            name: "Col & Crête <Nord>".to_string(),
            region: "Alpes".to_string(),
            country: "France".to_string(),
            visual_mode: VisualMode::StreetView,
            distance_m: 1000.0,
            elevation_gain_m: 80.0,
            max_grade_pct: 9.0,
            avg_grade_pct: 8.0,
            difficulty: Difficulty::Montagne,
            video_file: None,
            video_url: None,
            thumbnail_file: None,
            thumbnail_url: None,
            points: vec![
                RoutePoint {
                    dist_m: 0.0,
                    lat: 45.0500,
                    lon: 6.0300,
                    alt_m: 700.0,
                    grade_pct: 8.0,
                    bearing_deg: 45.0,
                    video_sec: None,
                    pano_url: None,
                },
                RoutePoint {
                    dist_m: 1000.0,
                    lat: 45.0600,
                    lon: 6.0400,
                    alt_m: 780.0,
                    grade_pct: 8.0,
                    bearing_deg: 45.0,
                    video_sec: None,
                    pano_url: None,
                },
            ],
        }
    }

    fn sample_record() -> RideRecord {
        RideRecord {
            id: "ride-1".to_string(),
            route_id: "col-test".to_string(),
            route_name: "Col & Crête <Nord>".to_string(),
            started_at_iso: "2026-06-15T08:30:00Z".to_string(),
            duration_sec: 120.0,
            distance_m: 500.0,
            elevation_gain_m: 40.0,
            avg_speed_kmh: 15.0,
            avg_power_w: 245.0,
            max_power_w: 290.0,
            avg_hr_bpm: Some(152.0),
            max_hr_bpm: Some(165),
            is_personal_best: true,
            previous_best_sec: None,
            samples: vec![
                RideSample {
                    elapsed_sec: 0.0,
                    distance_m: 0.0,
                    speed_kmh: 14.4,
                    power_w: 240.0,
                    cadence_rpm: 84.0,
                    heart_rate_bpm: Some(148),
                    grade_pct: 8.0,
                    altitude_m: 700.0,
                },
                RideSample {
                    elapsed_sec: 60.0,
                    distance_m: 500.0,
                    speed_kmh: 15.6,
                    power_w: 255.0,
                    cadence_rpm: 88.0,
                    heart_rate_bpm: Some(158),
                    grade_pct: 8.0,
                    altitude_m: 740.0,
                },
            ],
            normalized_power_w: 248.0,
            kilojoules: 29.4,
            avg_cadence_rpm: 86.0,
            hr_zone_sec: [0.0, 0.0, 60.0, 60.0, 0.0],
            workout_name: Some("Seuil & Côtes 3 × 8 min".to_string()),
            paused_sec: 0.0,
            pause_count: 0,
        }
    }

    #[test]
    fn gpx_export_produces_valid_xml_with_escaped_name_and_extensions() {
        let route = sample_manifest();
        let record = sample_record();
        let file = export_ride_gpx(&record, Some(&route));

        assert!(file.filename.ends_with(".gpx"));
        assert_eq!(file.mime_type, "application/gpx+xml");
        assert!(file
            .content
            .contains("xmlns=\"http://www.topografix.com/GPX/1/1\""));
        assert!(file
            .content
            .contains("<name>Col &amp; Crête &lt;Nord&gt;</name>"));
        assert!(file.content.contains(r#"lat="45.055000" lon="6.035000""#));
        assert!(file.content.contains("<time>2026-06-15T08:31:00Z</time>"));
        assert!(file.content.contains("<power>255</power>"));
        assert!(file.content.contains("<gpxtpx:hr>158</gpxtpx:hr>"));
        assert!(file.content.contains("<gpxtpx:cad>88</gpxtpx:cad>"));
    }

    #[test]
    fn tcx_export_produces_valid_xml_with_lap_summary_and_trackpoints() {
        let route = sample_manifest();
        let record = sample_record();
        let file = export_ride_tcx(&record, Some(&route));

        assert!(file.filename.ends_with(".tcx"));
        assert_eq!(file.mime_type, "application/vnd.garmin.tcx+xml");
        assert!(file.content.contains("<TrainingCenterDatabase"));
        assert!(file.content.contains(r#"<Activity Sport="Biking">"#));
        assert!(file
            .content
            .contains("<Notes>Col &amp; Crête &lt;Nord&gt;</Notes>"));
        assert!(file
            .content
            .contains("<TotalTimeSeconds>120.0</TotalTimeSeconds>"));
        assert!(file
            .content
            .contains("<DistanceMeters>500.0</DistanceMeters>"));
        assert!(file.content.contains("<Calories>29</Calories>"));
        assert!(file
            .content
            .contains("<LatitudeDegrees>45.055000</LatitudeDegrees>"));
        assert!(file
            .content
            .contains("<LongitudeDegrees>6.035000</LongitudeDegrees>"));
        assert!(file
            .content
            .contains("<HeartRateBpm><Value>158</Value></HeartRateBpm>"));
        assert!(file.content.contains("<Cadence>88</Cadence>"));
        assert!(file.content.contains("<ns3:Watts>255</ns3:Watts>"));
    }

    #[test]
    fn tcx_export_offsets_checkpoint_trackpoint_distance_while_keeping_gps_position() {
        let route = sample_manifest();
        let mut record = sample_record();
        record.distance_m = 400.0;
        record.samples[0].distance_m = 500.0;
        record.samples[1].distance_m = 900.0;

        let file = export_ride_tcx(&record, Some(&route));
        assert!(file
            .content
            .contains("<DistanceMeters>0.0</DistanceMeters>"));
        assert!(file
            .content
            .contains("<DistanceMeters>400.0</DistanceMeters>"));
        assert!(!file
            .content
            .contains("<DistanceMeters>900.0</DistanceMeters>"));
        assert!(file
            .content
            .contains("<LatitudeDegrees>45.055000</LatitudeDegrees>"));
        assert!(file
            .content
            .contains("<LatitudeDegrees>45.059000</LatitudeDegrees>"));
    }
}
