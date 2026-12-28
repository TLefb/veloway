use std::collections::HashSet;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use crate::storage::Storage;
use crate::types::{ActiveWorkoutState, WorkoutBlock, WorkoutPreset};
use crate::{Result, VelowayError};

const MIN_TARGET_WATTS: f64 = 50.0;
const MAX_TARGET_WATTS: f64 = 800.0;
const MIN_BIAS_PCT: f64 = 80.0;
const MAX_BIAS_PCT: f64 = 120.0;
const MIN_ZWO_FTP_PCT: f64 = 40.0;
const MAX_ZWO_FTP_PCT: f64 = 150.0;
const MAX_ZWO_INTERVAL_REPEATS: usize = 40;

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

pub fn all_workouts(storage: &Storage) -> Vec<WorkoutPreset> {
    let mut combined = Vec::new();
    let mut seen = HashSet::new();
    for workout in storage
        .load_custom_workouts()
        .into_iter()
        .chain(builtin_workouts())
    {
        if seen.insert(workout.id.clone()) {
            combined.push(workout);
        }
    }
    combined
}

pub fn find_workout_with_storage(storage: &Storage, id: &str) -> Option<WorkoutPreset> {
    all_workouts(storage).into_iter().find(|w| w.id == id)
}

#[derive(Clone, Copy)]
enum ZwoMetaField {
    Name,
    Description,
    Category,
}

fn extract_zwo_attrs(e: &BytesStart<'_>) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    for attr in e.attributes().flatten() {
        let key_raw = attr.key.local_name();
        let Ok(key_str) = std::str::from_utf8(key_raw.as_ref()) else {
            continue;
        };
        if let Ok(val) = attr.unescape_value() {
            attrs.push((key_str.to_ascii_lowercase(), val.trim().to_string()));
        }
    }
    attrs
}

fn zwo_attr_f64(attrs: &[(String, String)], key: &str) -> Option<f64> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

fn zwo_attr_duration_sec(attrs: &[(String, String)], key: &str) -> Option<u32> {
    zwo_attr_f64(attrs, key)
        .filter(|&v| v >= 1.0)
        .map(|v| v.round().clamp(1.0, 86_400.0) as u32)
}

fn zwo_attr_cadence_rpm(attrs: &[(String, String)], key: &str) -> Option<u16> {
    zwo_attr_f64(attrs, key)
        .filter(|&v| v > 0.0)
        .map(|v| v.round().clamp(30.0, 160.0) as u16)
}

fn zwo_ftp_pct(power_fraction: f64) -> u16 {
    (power_fraction * 100.0)
        .round()
        .clamp(MIN_ZWO_FTP_PCT, MAX_ZWO_FTP_PCT) as u16
}

fn push_zwo_ramp_blocks(
    blocks: &mut Vec<WorkoutBlock>,
    label_prefix: &str,
    duration_sec: u32,
    power_low: f64,
    power_high: f64,
    cadence: Option<u16>,
) {
    if duration_sec < 3 {
        let mid_pct = zwo_ftp_pct((power_low + power_high) * 0.5);
        blocks.push(block(label_prefix, duration_sec, mid_pct, cadence));
        return;
    }
    let base = duration_sec / 3;
    let rem = (duration_sec % 3) as usize;
    for (idx, step_num) in [1u8, 2, 3].into_iter().enumerate() {
        let dur = base + u32::from(idx < rem);
        let t = (idx as f64) / 2.0;
        let power = power_low + (power_high - power_low) * t;
        blocks.push(block(
            &format!("{label_prefix} {step_num}/3"),
            dur,
            zwo_ftp_pct(power),
            cadence,
        ));
    }
}

fn push_zwo_workout_element(tag: &[u8], e: &BytesStart<'_>, blocks: &mut Vec<WorkoutBlock>) {
    let attrs = extract_zwo_attrs(e);
    if tag.eq_ignore_ascii_case(b"warmup") {
        if let Some(dur) = zwo_attr_duration_sec(&attrs, "duration") {
            let p_low = zwo_attr_f64(&attrs, "powerlow").unwrap_or(0.50);
            let p_high = zwo_attr_f64(&attrs, "powerhigh").unwrap_or(0.75);
            let cadence = zwo_attr_cadence_rpm(&attrs, "cadence");
            push_zwo_ramp_blocks(blocks, "Échauffement", dur, p_low, p_high, cadence);
        }
    } else if tag.eq_ignore_ascii_case(b"cooldown") {
        if let Some(dur) = zwo_attr_duration_sec(&attrs, "duration") {
            let p_low = zwo_attr_f64(&attrs, "powerlow").unwrap_or(0.70);
            let p_high = zwo_attr_f64(&attrs, "powerhigh").unwrap_or(0.45);
            let cadence = zwo_attr_cadence_rpm(&attrs, "cadence");
            push_zwo_ramp_blocks(blocks, "Retour au calme", dur, p_low, p_high, cadence);
        }
    } else if tag.eq_ignore_ascii_case(b"ramp") {
        if let Some(dur) = zwo_attr_duration_sec(&attrs, "duration") {
            let p_low = zwo_attr_f64(&attrs, "powerlow").unwrap_or(0.60);
            let p_high = zwo_attr_f64(&attrs, "powerhigh").unwrap_or(0.95);
            let cadence = zwo_attr_cadence_rpm(&attrs, "cadence");
            push_zwo_ramp_blocks(blocks, "Rampe", dur, p_low, p_high, cadence);
        }
    } else if tag.eq_ignore_ascii_case(b"steadystate") {
        if let Some(dur) = zwo_attr_duration_sec(&attrs, "duration") {
            let power = zwo_attr_f64(&attrs, "power")
                .or_else(|| zwo_attr_f64(&attrs, "powerlow"))
                .unwrap_or(0.70);
            let pct = zwo_ftp_pct(power);
            let cadence = zwo_attr_cadence_rpm(&attrs, "cadence");
            blocks.push(block(&format!("Palier {pct}% FTP"), dur, pct, cadence));
        }
    } else if tag.eq_ignore_ascii_case(b"intervalst") {
        let repeat = zwo_attr_f64(&attrs, "repeat")
            .filter(|&v| v >= 1.0)
            .map(|v| (v.round() as usize).min(MAX_ZWO_INTERVAL_REPEATS))
            .unwrap_or(0);
        let on_dur = zwo_attr_duration_sec(&attrs, "onduration");
        let off_dur = zwo_attr_duration_sec(&attrs, "offduration");
        let on_pct = zwo_ftp_pct(zwo_attr_f64(&attrs, "onpower").unwrap_or(1.0));
        let off_pct = zwo_ftp_pct(zwo_attr_f64(&attrs, "offpower").unwrap_or(0.55));
        let cadence_on = zwo_attr_cadence_rpm(&attrs, "cadence");
        let cadence_off = zwo_attr_cadence_rpm(&attrs, "cadenceresting");
        for idx in 1..=repeat {
            if let Some(dur) = on_dur {
                blocks.push(block(
                    &format!("Intervalle #{idx}"),
                    dur,
                    on_pct,
                    cadence_on,
                ));
            }
            if let Some(dur) = off_dur {
                blocks.push(block(
                    &format!("Récupération #{idx}"),
                    dur,
                    off_pct,
                    cadence_off,
                ));
            }
        }
    } else if tag.eq_ignore_ascii_case(b"freeride") {
        if let Some(dur) = zwo_attr_duration_sec(&attrs, "duration") {
            let cadence = zwo_attr_cadence_rpm(&attrs, "cadence");
            blocks.push(block("Roue libre", dur, 65, cadence));
        }
    }
}

pub fn parse_zwo_workout(id: &str, xml: &str) -> Result<WorkoutPreset> {
    let mut reader = Reader::from_str(xml);
    let mut name = String::new();
    let mut description = String::new();
    let mut category = String::new();
    let mut in_workout = false;
    let mut active_meta: Option<ZwoMetaField> = None;
    let mut blocks = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name_q = e.local_name();
                let tag = name_q.as_ref();
                if tag.eq_ignore_ascii_case(b"workout") {
                    in_workout = true;
                } else if in_workout {
                    push_zwo_workout_element(tag, &e, &mut blocks);
                } else if tag.eq_ignore_ascii_case(b"name") {
                    active_meta = Some(ZwoMetaField::Name);
                } else if tag.eq_ignore_ascii_case(b"description") {
                    active_meta = Some(ZwoMetaField::Description);
                } else if tag.eq_ignore_ascii_case(b"category") {
                    active_meta = Some(ZwoMetaField::Category);
                }
            }
            Ok(Event::Empty(e)) => {
                if in_workout {
                    let name_q = e.local_name();
                    push_zwo_workout_element(name_q.as_ref(), &e, &mut blocks);
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(field) = active_meta {
                    if let Ok(text) = e.unescape() {
                        match field {
                            ZwoMetaField::Name => name.push_str(&text),
                            ZwoMetaField::Description => description.push_str(&text),
                            ZwoMetaField::Category => category.push_str(&text),
                        }
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(field) = active_meta {
                    if let Ok(text) = std::str::from_utf8(e.as_ref()) {
                        match field {
                            ZwoMetaField::Name => name.push_str(text),
                            ZwoMetaField::Description => description.push_str(text),
                            ZwoMetaField::Category => category.push_str(text),
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name_q = e.local_name();
                let tag = name_q.as_ref();
                if tag.eq_ignore_ascii_case(b"workout") {
                    in_workout = false;
                } else if tag.eq_ignore_ascii_case(b"name")
                    || tag.eq_ignore_ascii_case(b"description")
                    || tag.eq_ignore_ascii_case(b"category")
                {
                    active_meta = None;
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(VelowayError::Xml(err.to_string())),
            _ => {}
        }
    }

    if blocks.is_empty() {
        return Err(VelowayError::InvalidRoute(
            "Le fichier .zwo ne contient aucun bloc d'entraînement valide".to_string(),
        ));
    }

    let final_name = match name.trim() {
        "" => match id.trim() {
            "" => "Entraînement ZWO",
            fallback => fallback,
        },
        val => val,
    };
    let final_desc = match description.trim() {
        "" => "Séance structurée importée depuis un fichier Zwift (.zwo).",
        val => val,
    };
    let final_cat = match category.trim() {
        "" => "Personnalisé",
        val => val,
    };

    Ok(preset(id, final_name, final_desc, final_cat, blocks))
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

    #[test]
    fn parse_zwo_workout_handles_all_block_types_and_clamping() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<workout_file>
  <name>Seuil Progressif ZWO</name>
  <description>Séance mixte importée.</description>
  <category>Seuil</category>
  <workout>
    <Warmup Duration="300" PowerLow="0.45" PowerHigh="0.75" Cadence="85"/>
    <SteadyState Duration="240" Power="0.90" Cadence="88">
      <textevent timeoffset="10" message="En rythme"/>
    </SteadyState>
    <IntervalsT Repeat="2" OnDuration="60" OffDuration="30" OnPower="1.80" OffPower="0.20" Cadence="95" CadenceResting="75"/>
    <Ramp Duration="180" PowerLow="0.70" PowerHigh="1.00"/>
    <FreeRide Duration="120"/>
    <Cooldown Duration="300" PowerLow="0.70" PowerHigh="0.40"/>
  </workout>
</workout_file>"#;

        let parsed = parse_zwo_workout("zwo-seuil", xml).expect("parse zwo");
        assert_eq!(parsed.id, "zwo-seuil");
        assert_eq!(parsed.name, "Seuil Progressif ZWO");
        assert_eq!(parsed.description, "Séance mixte importée.");
        assert_eq!(parsed.category, "Seuil");
        assert_eq!(parsed.blocks.len(), 3 + 1 + 4 + 3 + 1 + 3);
        assert_eq!(parsed.total_duration_sec, 300 + 240 + 180 + 180 + 120 + 300);

        assert_eq!(parsed.blocks[0].target_ftp_pct, 45);
        assert_eq!(parsed.blocks[1].target_ftp_pct, 60);
        assert_eq!(parsed.blocks[2].target_ftp_pct, 75);
        assert_eq!(parsed.blocks[0].cadence_hint_rpm, Some(85));

        assert_eq!(parsed.blocks[3].target_ftp_pct, 90);
        assert_eq!(parsed.blocks[3].cadence_hint_rpm, Some(88));

        assert_eq!(parsed.blocks[4].target_ftp_pct, 150);
        assert_eq!(parsed.blocks[4].cadence_hint_rpm, Some(95));
        assert_eq!(parsed.blocks[5].target_ftp_pct, 40);
        assert_eq!(parsed.blocks[5].cadence_hint_rpm, Some(75));

        assert_eq!(parsed.blocks[8].target_ftp_pct, 70);
        assert_eq!(parsed.blocks[9].target_ftp_pct, 85);
        assert_eq!(parsed.blocks[10].target_ftp_pct, 100);

        assert_eq!(parsed.blocks[11].label, "Roue libre");
        assert_eq!(parsed.blocks[11].target_ftp_pct, 65);

        assert_eq!(parsed.blocks[12].target_ftp_pct, 70);
        assert_eq!(parsed.blocks[13].target_ftp_pct, 55);
        assert_eq!(parsed.blocks[14].target_ftp_pct, 40);
    }

    #[test]
    fn parse_zwo_workout_defaults_category_and_rejects_empty_workout() {
        let minimal = r#"<workout_file><workout><SteadyState Duration="60" Power="0.80"/></workout></workout_file>"#;
        let parsed = parse_zwo_workout("zwo-minimal", minimal).expect("minimal zwo");
        assert_eq!(parsed.name, "zwo-minimal");
        assert_eq!(parsed.category, "Personnalisé");
        assert_eq!(parsed.total_duration_sec, 60);

        let capped = r#"<workout_file><workout><IntervalsT Repeat="99" OnDuration="10" OffDuration="10" OnPower="1.1" OffPower="0.5"/></workout></workout_file>"#;
        let capped_parsed = parse_zwo_workout("zwo-cap", capped).expect("capped zwo");
        assert_eq!(capped_parsed.blocks.len(), 80);

        let empty = r#"<workout_file><name>Vide</name><workout></workout></workout_file>"#;
        let err = parse_zwo_workout("zwo-empty", empty).expect_err("empty must fail");
        assert!(matches!(err, VelowayError::InvalidRoute(_)));
    }
}
