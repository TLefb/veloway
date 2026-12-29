use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::Serialize;
use uuid::Uuid;

use crate::route::slugify;
use crate::types::{RideRecord, UserProfile, WorkoutPreset};
use crate::workout::parse_zwo_workout;
use crate::Result;

#[derive(Debug, Clone)]
pub struct Storage {
    data_dir: PathBuf,
}

impl Storage {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn routes_dir(&self) -> PathBuf {
        self.data_dir.join("routes")
    }

    pub fn workouts_dir(&self) -> PathBuf {
        self.data_dir.join("workouts")
    }

    fn profile_path(&self) -> PathBuf {
        self.data_dir.join("profile.json")
    }

    fn history_path(&self) -> PathBuf {
        self.data_dir.join("history.json")
    }

    fn favorites_path(&self) -> PathBuf {
        self.data_dir.join("favorites.json")
    }

    fn checkpoints_path(&self) -> PathBuf {
        self.data_dir.join("checkpoints.json")
    }

    fn ensure_dir(&self) -> Result<()> {
        fs::create_dir_all(&self.data_dir)?;
        Ok(())
    }

    fn write_json_atomic<T: Serialize + ?Sized>(&self, path: &Path, value: &T) -> Result<()> {
        self.ensure_dir()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("data.json");
        let tmp_path = path.with_file_name(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
        let bytes = serde_json::to_vec_pretty(value)?;
        {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        fs::rename(&tmp_path, path)?;
        Ok(())
    }

    fn read_json_or_default<T: DeserializeOwned>(&self, path: &Path, default: T) -> Result<T> {
        if !path.exists() {
            return Ok(default);
        }
        let content = fs::read_to_string(path)?;
        let parsed = serde_json::from_str(&content)?;
        Ok(parsed)
    }

    pub fn load_profile(&self) -> Result<UserProfile> {
        let default_profile = UserProfile {
            routes_dir: self.routes_dir().to_string_lossy().into_owned(),
            ..UserProfile::default()
        };
        let path = self.profile_path();
        if !path.exists() {
            return Ok(default_profile);
        }
        let content = fs::read_to_string(&path)?;
        let mut profile = match serde_json::from_str::<UserProfile>(&content) {
            Ok(parsed) => parsed,
            Err(_) => {
                let backup_path = path.with_file_name("profile.json.corrupt");
                let _ = fs::rename(&path, &backup_path);
                return Ok(default_profile);
            }
        };
        if profile.routes_dir.is_empty() {
            profile.routes_dir = self.routes_dir().to_string_lossy().into_owned();
        }
        Ok(profile)
    }

    pub fn save_profile(&self, profile: &UserProfile) -> Result<()> {
        self.write_json_atomic(&self.profile_path(), profile)
    }

    pub fn load_history(&self) -> Result<Vec<RideRecord>> {
        self.read_json_or_default(&self.history_path(), Vec::new())
    }

    pub fn save_history(&self, records: &[RideRecord]) -> Result<()> {
        self.write_json_atomic(&self.history_path(), records)
    }

    pub fn append_ride(&self, record: RideRecord) -> Result<Vec<RideRecord>> {
        let mut records = self.load_history()?;
        records.insert(0, record);
        self.save_history(&records)?;
        Ok(records)
    }

    pub fn delete_ride(&self, ride_id: &str) -> Result<Vec<RideRecord>> {
        let mut records = self.load_history()?;
        records.retain(|r| r.id != ride_id);
        self.save_history(&records)?;
        Ok(records)
    }

    pub fn best_ride_for_route(
        &self,
        route_id: &str,
        route_distance_m: f64,
    ) -> Result<Option<RideRecord>> {
        let records = self.load_history()?;
        Ok(select_best_ride(&records, route_id, route_distance_m))
    }

    pub fn load_favorites(&self) -> Result<HashSet<String>> {
        self.read_json_or_default(&self.favorites_path(), HashSet::new())
    }

    pub fn save_favorites(&self, favorites: &HashSet<String>) -> Result<()> {
        self.write_json_atomic(&self.favorites_path(), favorites)
    }

    pub fn toggle_favorite(&self, route_id: &str) -> Result<bool> {
        let mut favorites = self.load_favorites()?;
        let is_now_fav = if favorites.contains(route_id) {
            favorites.remove(route_id);
            false
        } else {
            favorites.insert(route_id.to_string());
            true
        };
        self.save_favorites(&favorites)?;
        Ok(is_now_fav)
    }

    pub fn load_checkpoints(&self) -> Result<HashMap<String, f64>> {
        self.read_json_or_default(&self.checkpoints_path(), HashMap::new())
    }

    pub fn set_checkpoint(&self, route_id: &str, distance_m: f64) -> Result<()> {
        let mut checkpoints = self.load_checkpoints()?;
        checkpoints.insert(route_id.to_string(), distance_m.max(0.0));
        self.write_json_atomic(&self.checkpoints_path(), &checkpoints)
    }

    pub fn clear_checkpoint(&self, route_id: &str) -> Result<()> {
        let mut checkpoints = self.load_checkpoints()?;
        if checkpoints.remove(route_id).is_some() {
            self.write_json_atomic(&self.checkpoints_path(), &checkpoints)?;
        }
        Ok(())
    }

    pub fn load_custom_workouts(&self) -> Vec<WorkoutPreset> {
        let dir = self.workouts_dir();
        let Ok(entries) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut workouts = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let is_zwo = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zwo"));
            if !is_zwo {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let id = format!("zwo-{}", slugify(stem));
            if let Ok(xml) = fs::read_to_string(&path) {
                if let Ok(preset) = parse_zwo_workout(&id, &xml) {
                    workouts.push(preset);
                }
            }
        }
        workouts.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        workouts
    }

    pub fn save_zwo_workout(&self, filename: &str, xml: &str) -> Result<WorkoutPreset> {
        let raw_stem = Path::new(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(filename);
        let stem = slugify(raw_stem);
        let id = format!("zwo-{stem}");
        let preset = parse_zwo_workout(&id, xml)?;

        let dir = self.workouts_dir();
        fs::create_dir_all(&dir)?;
        let target_path = dir.join(format!("{stem}.zwo"));
        let tmp_path = dir.join(format!(".{stem}.zwo.{}.tmp", Uuid::new_v4()));
        {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(xml.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp_path, &target_path)?;
        Ok(preset)
    }
}

pub fn select_best_ride(
    records: &[RideRecord],
    route_id: &str,
    route_distance_m: f64,
) -> Option<RideRecord> {
    let completion_threshold = (route_distance_m * 0.98).max(1.0);
    records
        .iter()
        .filter(|r| {
            r.route_id == route_id && r.duration_sec > 0.0 && r.distance_m >= completion_threshold
        })
        .min_by(|a, b| a.duration_sec.total_cmp(&b.duration_sec))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn profile_and_favorites_roundtrip_atomically() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());

        let profile = storage.load_profile().expect("default profile");
        assert_eq!(profile.weight_kg, 75.0);
        assert_eq!(profile.bike_weight_kg, 9.0);
        assert_eq!(profile.max_hr, 175);
        assert_eq!(profile.resting_hr, 60);
        assert_eq!(profile.slope_intensity_pct, 100.0);
        assert!(!profile.use_simulator);

        let mut updated = profile;
        updated.rider_name = "Thibault".to_string();
        updated.weight_kg = 72.5;
        storage.save_profile(&updated).expect("save profile");

        let reloaded = storage.load_profile().expect("reload profile");
        assert_eq!(reloaded.rider_name, "Thibault");
        assert_eq!(reloaded.weight_kg, 72.5);

        assert!(storage.toggle_favorite("alpe-dhuez").expect("fav on"));
        assert!(storage
            .load_favorites()
            .expect("load favs")
            .contains("alpe-dhuez"));
        assert!(!storage.toggle_favorite("alpe-dhuez").expect("fav off"));

        assert!(storage
            .load_checkpoints()
            .expect("empty checkpoints")
            .is_empty());
        storage
            .set_checkpoint("alpe-dhuez", 4250.5)
            .expect("set checkpoint");
        assert_eq!(
            storage
                .load_checkpoints()
                .expect("load checkpoints")
                .get("alpe-dhuez")
                .copied(),
            Some(4250.5)
        );
        storage
            .clear_checkpoint("alpe-dhuez")
            .expect("clear checkpoint");
        assert!(!storage
            .load_checkpoints()
            .expect("reloaded checkpoints")
            .contains_key("alpe-dhuez"));
    }

    #[test]
    fn custom_zwo_workouts_save_load_and_skip_invalid_files() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());

        assert!(storage.load_custom_workouts().is_empty());

        let xml_a = r#"<workout_file><name>Zebra Tempo</name><workout><SteadyState Duration="300" Power="0.82"/></workout></workout_file>"#;
        let xml_b = r#"<workout_file><name>Alpha Seuil</name><workout><SteadyState Duration="600" Power="0.95"/></workout></workout_file>"#;

        let saved_a = storage
            .save_zwo_workout("../Mon Entraînement Zebra.zwo", xml_a)
            .expect("save zwo a");
        assert_eq!(saved_a.id, "zwo-mon-entrainement-zebra");
        assert!(storage
            .workouts_dir()
            .join("mon-entrainement-zebra.zwo")
            .exists());

        let saved_b = storage
            .save_zwo_workout("alpha_seuil.ZWO", xml_b)
            .expect("save zwo b");
        assert_eq!(saved_b.id, "zwo-alpha-seuil");

        fs::write(storage.workouts_dir().join("corrupt.zwo"), "<broken").expect("corrupt zwo");
        fs::write(storage.workouts_dir().join("notes.txt"), "ignored").expect("notes txt");

        let loaded = storage.load_custom_workouts();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].name, "Alpha Seuil");
        assert_eq!(loaded[1].name, "Zebra Tempo");

        let all = crate::workout::all_workouts(&storage);
        assert_eq!(all.len(), 8);
        assert_eq!(all[0].id, "zwo-alpha-seuil");
        assert_eq!(all[1].id, "zwo-mon-entrainement-zebra");
        assert!(crate::workout::find_workout_with_storage(&storage, "zwo-alpha-seuil").is_some());
        assert!(crate::workout::find_workout_with_storage(&storage, "endurance-30").is_some());
    }

    #[test]
    fn delete_ride_removes_matching_entry_and_persists_atomically() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());

        let make_record = |id: &str| RideRecord {
            id: id.to_string(),
            route_id: "alpe-dhuez-21-virages".to_string(),
            route_name: "Alpe d'Huez".to_string(),
            started_at_iso: "2026-01-01T10:00:00Z".to_string(),
            duration_sec: 1200.0,
            distance_m: 13_800.0,
            elevation_gain_m: 1120.0,
            avg_speed_kmh: 18.0,
            avg_power_w: 230.0,
            max_power_w: 350.0,
            avg_hr_bpm: Some(155.0),
            max_hr_bpm: Some(172),
            is_personal_best: false,
            previous_best_sec: None,
            samples: Vec::new(),
            normalized_power_w: 235.0,
            kilojoules: 276.0,
            avg_cadence_rpm: 82.0,
            hr_zone_sec: [0.0; 5],
            workout_name: None,
            paused_sec: 0.0,
            pause_count: 0,
        };

        storage
            .append_ride(make_record("ride-1"))
            .expect("append 1");
        storage
            .append_ride(make_record("ride-2"))
            .expect("append 2");
        assert_eq!(storage.load_history().expect("history").len(), 2);

        let remaining = storage.delete_ride("ride-1").expect("delete ride-1");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "ride-2");

        let reloaded = storage.load_history().expect("reload history");
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].id, "ride-2");

        let unchanged = storage.delete_ride("non-existent").expect("delete missing");
        assert_eq!(unchanged.len(), 1);
        assert_eq!(unchanged[0].id, "ride-2");
    }

    #[test]
    fn corrupt_profile_is_backed_up_and_returns_default() {
        let dir = tempdir().expect("tempdir");
        let storage = Storage::new(dir.path().to_path_buf());
        fs::write(dir.path().join("profile.json"), "{ invalid json").expect("write corrupt");

        let profile = storage.load_profile().expect("recover default profile");
        assert_eq!(profile.weight_kg, 75.0);
        assert!(!dir.path().join("profile.json").exists());
        assert_eq!(
            fs::read_to_string(dir.path().join("profile.json.corrupt")).expect("read backup"),
            "{ invalid json"
        );
    }

    #[test]
    fn select_best_ride_only_accepts_completed_rides() {
        let make = |id: &str, distance_m: f64, duration_sec: f64| RideRecord {
            id: id.to_string(),
            route_id: "col-test".to_string(),
            route_name: "Col Test".to_string(),
            started_at_iso: "2026-01-01T10:00:00Z".to_string(),
            duration_sec,
            distance_m,
            elevation_gain_m: 100.0,
            avg_speed_kmh: 20.0,
            avg_power_w: 220.0,
            max_power_w: 300.0,
            avg_hr_bpm: None,
            max_hr_bpm: None,
            is_personal_best: false,
            previous_best_sec: None,
            samples: Vec::new(),
            normalized_power_w: 220.0,
            kilojoules: 100.0,
            avg_cadence_rpm: 85.0,
            hr_zone_sec: [0.0; 5],
            workout_name: None,
            paused_sec: 0.0,
            pause_count: 0,
        };

        let partial = make("partial", 5_000.0, 600.0);
        assert!(select_best_ride(std::slice::from_ref(&partial), "col-test", 10_000.0).is_none());

        let slow_complete = make("complete-slow", 9_900.0, 1_800.0);
        let fast_complete = make("complete-fast", 10_000.0, 1_500.0);
        let best = select_best_ride(
            &[partial, slow_complete, fast_complete],
            "col-test",
            10_000.0,
        )
        .expect("completed best");
        assert_eq!(best.id, "complete-fast");
    }
}
