use crate::types::{ActiveWorkoutState, WorkoutBlock, WorkoutPreset};

const MIN_TARGET_WATTS: f64 = 50.0;
const MAX_TARGET_WATTS: f64 = 800.0;
const MIN_BIAS_PCT: f64 = 80.0;
const MAX_BIAS_PCT: f64 = 120.0;

fn block(
    label: &str,
    duration_sec: u32,
    target_ftp_pct: u16,
    cadence_hint_rpm: Option<u16>,
) -> WorkoutBlock {
    WorkoutBlock {
        label: label.to_string(),
        duration_sec,
        target_ftp_pct,
        cadence_hint_rpm,
    }
}

fn preset(
    id: &str,
    name: &str,
    description: &str,
    category: &str,
    blocks: Vec<WorkoutBlock>,
) -> WorkoutPreset {
    let total_duration_sec = blocks.iter().map(|b| b.duration_sec).sum();
    WorkoutPreset {
        id: id.to_string(),
        name: name.to_string(),
        description: description.to_string(),
        category: category.to_string(),
        total_duration_sec,
        blocks,
    }
}

pub fn builtin_workouts() -> Vec<WorkoutPreset> {
    let mut fractionne_blocks = vec![block("Échauffement", 480, 58, None)];
    for i in 1..=8 {
        fractionne_blocks.push(block(&format!("Effort 30/30 #{i}"), 30, 115, Some(95)));
        fractionne_blocks.push(block(&format!("Récupération #{i}"), 30, 55, None));
    }
    fractionne_blocks.push(block("Récupération centrale", 240, 52, None));
    for i in 9..=14 {
        fractionne_blocks.push(block(&format!("Effort 30/30 #{i}"), 30, 115, Some(95)));
        fractionne_blocks.push(block(&format!("Récupération #{i}"), 30, 55, None));
    }
    fractionne_blocks.push(block("Retour au calme", 240, 50, None));

    let mut force_blocks = vec![block("Échauffement", 360, 58, None)];
    for i in 1..=4 {
        force_blocks.push(block(&format!("Force assise #{i}"), 300, 85, Some(65)));
        force_blocks.push(block(&format!("Souplesse #{i}"), 180, 55, Some(90)));
    }
    force_blocks.push(block("Retour au calme", 120, 50, None));

    vec![
        preset(
            "endurance-30",
            "Endurance douce",
            "Sortie aérobie régulière en zone 2 pour bâtir le fond sans fatigue excessive.",
            "Endurance",
            vec![
                block("Échauffement", 300, 55, None),
                block("Endurance Z2", 1200, 68, Some(85)),
                block("Retour au calme", 300, 50, None),
            ],
        ),
        preset(
            "tempo-40",
            "Pyramide Tempo",
            "Montée progressive en tempo soutenu pour renforcer l'endurance musculaire.",
            "Tempo",
            vec![
                block("Échauffement", 360, 55, None),
                block("Tempo bas", 480, 76, Some(85)),
                block("Tempo haut", 600, 84, Some(85)),
                block("Tempo bas", 480, 76, Some(85)),
                block("Récupération", 480, 52, None),
            ],
        ),
        preset(
            "seuil-3x8",
            "Seuil & Côtes 3 × 8 min",
            "Trois blocs au seuil fonctionnel pour repousser votre puissance soutenable en col.",
            "Seuil",
            vec![
                block("Échauffement", 480, 58, None),
                block("Seuil #1", 480, 92, Some(85)),
                block("Récupération #1", 240, 55, None),
                block("Seuil #2", 480, 92, Some(85)),
                block("Récupération #2", 240, 55, None),
                block("Seuil #3", 480, 92, Some(85)),
                block("Retour au calme", 240, 50, None),
            ],
        ),
        preset(
            "fractionne-30-30",
            "Fractionné 30/30",
            "Deux séries d'intervalles courts à haute intensité pour stimuler la VO2max.",
            "VO2max",
            fractionne_blocks,
        ),
        preset(
            "force-cote",
            "Force en Côte 4 × 5 min",
            "Travail de couple à basse cadence en position assise suivi de phases de vélocité.",
            "Force",
            force_blocks,
        ),
        preset(
            "recup-25",
            "Récupération active",
            "Séance légère à cadence souple pour favoriser la récupération musculaire.",
            "Récupération",
            vec![
                block("Mise en jambes", 300, 48, None),
                block("Souplesse Z1", 900, 56, Some(90)),
                block("Retour au calme", 300, 48, None),
            ],
        ),
    ]
}

pub fn find_workout(id: &str) -> Option<WorkoutPreset> {
    builtin_workouts().into_iter().find(|w| w.id == id)
}

#[derive(Debug, Clone)]
pub struct WorkoutRunner {
    preset: WorkoutPreset,
    block_index: usize,
    block_elapsed_sec: f64,
    total_elapsed_sec: f64,
    bias_pct: f64,
    completed: bool,
}

impl WorkoutRunner {
    pub fn new(preset: WorkoutPreset) -> Self {
        let completed = preset.blocks.is_empty();
        Self {
            preset,
            block_index: 0,
            block_elapsed_sec: 0.0,
            total_elapsed_sec: 0.0,
            bias_pct: 100.0,
            completed,
        }
    }

    pub fn workout_name(&self) -> &str {
        &self.preset.name
    }

    pub fn is_completed(&self) -> bool {
        self.completed
    }

    pub fn bias_pct(&self) -> f64 {
        self.bias_pct
    }

    fn compute_watts(ftp_watts: u16, target_ftp_pct: u16, bias_pct: f64) -> u16 {
        let raw = f64::from(ftp_watts) * (f64::from(target_ftp_pct) / 100.0) * (bias_pct / 100.0);
        raw.round().clamp(MIN_TARGET_WATTS, MAX_TARGET_WATTS) as u16
    }

    pub fn target_watts_for(&self, ftp_watts: u16) -> u16 {
        let pct = self
            .preset
            .blocks
            .get(self.block_index)
            .or_else(|| self.preset.blocks.last())
            .map(|b| b.target_ftp_pct)
            .unwrap_or(50);
        Self::compute_watts(ftp_watts, pct, self.bias_pct)
    }

    pub fn tick(&mut self, dt_sec: f64) -> bool {
        if self.completed || dt_sec <= 0.0 || self.preset.blocks.is_empty() {
            return false;
        }
        let prev_idx = self.block_index;
        let prev_completed = self.completed;
        let total_dur = f64::from(self.preset.total_duration_sec);
        self.total_elapsed_sec = (self.total_elapsed_sec + dt_sec).min(total_dur);
        self.block_elapsed_sec += dt_sec;

        while !self.completed {
            let cur_dur = f64::from(self.preset.blocks[self.block_index].duration_sec);
            if self.block_elapsed_sec >= cur_dur {
                self.block_elapsed_sec -= cur_dur;
                if self.block_index + 1 < self.preset.blocks.len() {
                    self.block_index += 1;
                } else {
                    self.block_elapsed_sec = cur_dur;
                    self.total_elapsed_sec = total_dur;
                    self.completed = true;
                    break;
                }
            } else {
                break;
            }
        }

        self.block_index != prev_idx || self.completed != prev_completed
    }

    pub fn skip_block(&mut self) {
        if self.completed || self.preset.blocks.is_empty() {
            return;
        }
        if self.block_index + 1 < self.preset.blocks.len() {
            self.block_index += 1;
            self.block_elapsed_sec = 0.0;
            self.total_elapsed_sec = self.preset.blocks[..self.block_index]
                .iter()
                .map(|b| f64::from(b.duration_sec))
                .sum();
        } else {
            self.block_elapsed_sec = f64::from(self.preset.blocks[self.block_index].duration_sec);
            self.total_elapsed_sec = f64::from(self.preset.total_duration_sec);
            self.completed = true;
        }
    }

    pub fn set_bias_pct(&mut self, pct: f64) {
        if pct.is_finite() {
            self.bias_pct = pct.clamp(MIN_BIAS_PCT, MAX_BIAS_PCT);
        }
    }

    pub fn snapshot(&self, ftp_watts: u16) -> ActiveWorkoutState {
        let fallback = block("Libre", 0, 50, None);
        let current = self
            .preset
            .blocks
            .get(self.block_index)
            .or_else(|| self.preset.blocks.last())
            .unwrap_or(&fallback);
        let block_duration_sec = current.duration_sec;
        let block_elapsed_sec = self.block_elapsed_sec.min(f64::from(block_duration_sec));
        let block_remaining_sec = if self.completed {
            0.0
        } else {
            (f64::from(block_duration_sec) - block_elapsed_sec).max(0.0)
        };
        let next = if self.completed {
            None
        } else {
            self.preset.blocks.get(self.block_index + 1)
        };

        ActiveWorkoutState {
            workout_id: self.preset.id.clone(),
            workout_name: self.preset.name.clone(),
            block_index: self.block_index,
            total_blocks: self.preset.blocks.len(),
            block_label: current.label.clone(),
            block_elapsed_sec,
            block_remaining_sec,
            block_duration_sec,
            target_watts: Self::compute_watts(ftp_watts, current.target_ftp_pct, self.bias_pct),
            cadence_hint_rpm: current.cadence_hint_rpm,
            next_block_label: next.map(|b| b.label.clone()),
            next_target_watts: next
                .map(|b| Self::compute_watts(ftp_watts, b.target_ftp_pct, self.bias_pct)),
            bias_pct: self.bias_pct,
            total_elapsed_sec: self.total_elapsed_sec,
            total_duration_sec: self.preset.total_duration_sec,
            completed: self.completed,
            blocks: self.preset.blocks.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_workouts_have_consistent_durations() {
        let workouts = builtin_workouts();
        assert_eq!(workouts.len(), 6);
        for w in &workouts {
            assert!(!w.blocks.is_empty());
            let sum: u32 = w.blocks.iter().map(|b| b.duration_sec).sum();
            assert_eq!(w.total_duration_sec, sum);
        }
        assert!(find_workout("endurance-30").is_some());
        assert!(find_workout("fractionne-30-30").is_some());
        assert!(find_workout("inexistant").is_none());
    }

    #[test]
    fn runner_advances_skips_and_applies_bias() {
        let preset = find_workout("endurance-30").expect("preset");
        let mut runner = WorkoutRunner::new(preset);

        assert_eq!(runner.target_watts_for(200), 110);
        runner.set_bias_pct(110.0);
        assert_eq!(runner.target_watts_for(200), 121);
        runner.set_bias_pct(150.0);
        assert_eq!(runner.bias_pct(), 120.0);
        runner.set_bias_pct(100.0);

        assert!(!runner.tick(100.0));
        let snap = runner.snapshot(200);
        assert_eq!(snap.block_index, 0);
        assert!((snap.block_remaining_sec - 200.0).abs() < 1e-6);

        assert!(runner.tick(200.0));
        let snap2 = runner.snapshot(200);
        assert_eq!(snap2.block_index, 1);
        assert_eq!(snap2.target_watts, 136);
        assert_eq!(snap2.cadence_hint_rpm, Some(85));

        runner.skip_block();
        let snap3 = runner.snapshot(200);
        assert_eq!(snap3.block_index, 2);
        assert_eq!(snap3.next_block_label, None);
        assert!(!snap3.completed);

        runner.skip_block();
        let snap_done = runner.snapshot(200);
        assert!(snap_done.completed);
        assert_eq!(snap_done.block_remaining_sec, 0.0);
    }
}
