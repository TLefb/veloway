use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::Serialize;
use uuid::Uuid;

use crate::types::{RideRecord, UserProfile};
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
        let mut profile = self.read_json_or_default(&self.profile_path(), default_profile)?;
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
}

pub fn select_best_ride(
    records: &[RideRecord],
    route_id: &str,
    route_distance_m: f64,
) -> Option<RideRecord> {
    let completion_threshold = (route_distance_m * 0.98).max(1.0);
    let mut matching: Vec<&RideRecord> = records
        .iter()
        .filter(|r| r.route_id == route_id && r.duration_sec > 0.0)
        .collect();

    if matching.is_empty() {
        return None;
    }

    let completed: Vec<&RideRecord> = matching
        .iter()
        .copied()
        .filter(|r| r.distance_m >= completion_threshold)
        .collect();

    if !completed.is_empty() {
        let best = completed
            .into_iter()
            .min_by(|a, b| a.duration_sec.total_cmp(&b.duration_sec))?;
        return Some(best.clone());
    }

    matching.sort_by(|a, b| {
        b.distance_m
            .total_cmp(&a.distance_m)
            .then_with(|| a.duration_sec.total_cmp(&b.duration_sec))
    });
    matching.first().map(|r| (*r).clone())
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
}
