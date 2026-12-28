use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch, Notify};
use uuid::Uuid;

use crate::ftms::{CPS_SERVICE, FTMS_SERVICE, HRS_SERVICE, TACX_FEC_SERVICE};
use crate::types::{SensorState, SimulatorInput};

#[cfg(feature = "ble")]
use btleplug::api::{
    Central, Characteristic, Manager as _, Peripheral as _, ScanFilter, WriteType,
};
#[cfg(feature = "ble")]
use btleplug::platform::{Adapter, Manager, Peripheral, PeripheralId};
#[cfg(feature = "ble")]
use futures::StreamExt;

#[cfg(feature = "ble")]
use crate::ftms::{
    encode_indoor_bike_simulation, encode_request_control, encode_set_target_power,
    encode_start_resume, parse_cycling_power_measurement, parse_heart_rate_measurement,
    parse_indoor_bike_data, CYCLING_POWER_MEASUREMENT, FTMS_CONTROL_POINT, HEART_RATE_MEASUREMENT,
    INDOOR_BIKE_DATA,
};

const TRAINER_STALE_TIMEOUT: Duration = Duration::from_secs(4);
const HR_STALE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_DISCOVERED_DEVICES: usize = 12;
pub const MANUFACTURER_ID_GARMIN_TACX: u16 = 0x0087;
pub const MANUFACTURER_ID_POLAR: u16 = 0x006B;

const TRAINER_NAME_KEYWORDS: &[&str] = &[
    "tacx",
    "flux",
    "neo",
    "vortex",
    "bushido",
    "flow",
    "satori",
    "kickr",
    "wahoo",
    "elite",
    "direto",
    "suito",
    "justo",
    "saris",
    "hammer",
    "bkool",
    "jetblack",
    "thinkrider",
    "zwift hub",
    "van rysel",
    "d100",
    "d500",
    "d900",
];

const HR_NAME_KEYWORDS: &[&str] = &[
    "polar",
    "h10",
    "h9",
    "h7",
    "oh1",
    "verity",
    "tickr",
    "hrm",
    "coospo",
    "magene",
    "geonaute",
    "kalenji",
    "decathlon",
    "suunto",
    "whoop",
];

pub fn is_trainer_candidate(name: &str, services: &[Uuid]) -> bool {
    if services
        .iter()
        .any(|u| *u == FTMS_SERVICE || *u == CPS_SERVICE || *u == TACX_FEC_SERVICE)
    {
        return true;
    }
    let lower = name.to_lowercase();
    TRAINER_NAME_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

pub fn is_hr_candidate(name: &str, services: &[Uuid]) -> bool {
    if services.contains(&HRS_SERVICE) {
        return true;
    }
    let lower = name.to_lowercase();
    HR_NAME_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

pub fn is_trainer_manufacturer(manufacturer_ids: &[u16]) -> bool {
    manufacturer_ids.contains(&MANUFACTURER_ID_GARMIN_TACX)
}

pub fn is_hr_manufacturer(manufacturer_ids: &[u16]) -> bool {
    manufacturer_ids.contains(&MANUFACTURER_ID_POLAR)
}

pub fn is_trainer_device(name: &str, services: &[Uuid], manufacturer_ids: &[u16]) -> bool {
    is_trainer_candidate(name, services) || is_trainer_manufacturer(manufacturer_ids)
}

pub fn is_hr_device(name: &str, services: &[Uuid], manufacturer_ids: &[u16]) -> bool {
    is_hr_candidate(name, services) || is_hr_manufacturer(manufacturer_ids)
}

pub fn format_discovered_device(name: &str, services: &[Uuid]) -> String {
    let mut tags = Vec::new();
    if services.contains(&FTMS_SERVICE) {
        tags.push("FTMS");
    }
    if services.contains(&CPS_SERVICE) {
        tags.push("CPS");
    }
    if services.contains(&TACX_FEC_SERVICE) {
        tags.push("FE-C");
    }
    if services.contains(&HRS_SERVICE) {
        tags.push("HRS");
    }
    let trimmed = name.trim();
    let label = if trimmed.is_empty() {
        "Capteur Bluetooth"
    } else {
        trimmed
    };
    if tags.is_empty() {
        label.to_string()
    } else {
        format!("{label} ({})", tags.join(", "))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrainerCommand {
    SimGrade(f64),
    ErgWatts(u16),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SensorReading {
    pub power_w: f64,
    pub cadence_rpm: f64,
    pub heart_rate_bpm: Option<u16>,
    pub trainer_speed_kmh: f64,
}

#[derive(Debug, Default)]
struct LiveReading {
    reading: SensorReading,
    last_trainer_at: Option<Instant>,
    last_hr_at: Option<Instant>,
}

struct SensorHubInner {
    state: RwLock<SensorState>,
    live_reading: RwLock<LiveReading>,
    simulator_input: RwLock<SimulatorInput>,
    use_simulator: RwLock<bool>,
    trainer_cmd_tx: watch::Sender<Option<TrainerCommand>>,
    state_tx: broadcast::Sender<SensorState>,
    scan_notify: Notify,
}

#[derive(Clone)]
pub struct SensorHub {
    inner: Arc<SensorHubInner>,
}

impl SensorHub {
    pub fn new(use_simulator: bool) -> Self {
        let (trainer_cmd_tx, _trainer_cmd_rx) = watch::channel(None);
        let (state_tx, _state_rx) = broadcast::channel(32);

        let initial_state = if use_simulator {
            SensorState {
                trainer_connected: true,
                trainer_name: Some("Simulateur Veloway".to_string()),
                hr_connected: true,
                hr_name: Some("Simulateur FC".to_string()),
                scanning: false,
                simulator_active: true,
                last_error: None,
                ..SensorState::default()
            }
        } else {
            SensorState::default()
        };

        let default_sim = SimulatorInput {
            power_w: 0.0,
            cadence_rpm: 0.0,
            heart_rate_bpm: Some(120),
        };

        Self {
            inner: Arc::new(SensorHubInner {
                state: RwLock::new(initial_state),
                live_reading: RwLock::new(LiveReading::default()),
                simulator_input: RwLock::new(default_sim),
                use_simulator: RwLock::new(use_simulator),
                trainer_cmd_tx,
                state_tx,
                scan_notify: Notify::new(),
            }),
        }
    }

    pub fn state(&self) -> SensorState {
        let mut state = self
            .inner
            .state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let reading = self.reading();
        state.live_power_w = reading.power_w;
        state.live_cadence_rpm = reading.cadence_rpm;
        state.live_hr_bpm = reading.heart_rate_bpm;
        state
    }

    pub fn reading(&self) -> SensorReading {
        let use_sim = *self
            .inner
            .use_simulator
            .read()
            .unwrap_or_else(|e| e.into_inner());
        if use_sim {
            let sim = *self
                .inner
                .simulator_input
                .read()
                .unwrap_or_else(|e| e.into_inner());
            SensorReading {
                power_w: sim.power_w.max(0.0),
                cadence_rpm: sim.cadence_rpm.max(0.0),
                heart_rate_bpm: sim.heart_rate_bpm,
                trainer_speed_kmh: 0.0,
            }
        } else {
            let live = self
                .inner
                .live_reading
                .read()
                .unwrap_or_else(|e| e.into_inner());
            let mut reading = live.reading.clone();
            let now = Instant::now();
            if live
                .last_trainer_at
                .is_none_or(|ts| now.saturating_duration_since(ts) > TRAINER_STALE_TIMEOUT)
            {
                reading.power_w = 0.0;
                reading.cadence_rpm = 0.0;
                reading.trainer_speed_kmh = 0.0;
            }
            if live
                .last_hr_at
                .is_none_or(|ts| now.saturating_duration_since(ts) > HR_STALE_TIMEOUT)
            {
                reading.heart_rate_bpm = None;
            }
            reading
        }
    }

    pub fn is_simulator_enabled(&self) -> bool {
        *self
            .inner
            .use_simulator
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_use_simulator(&self, enabled: bool) {
        {
            let mut flag = self
                .inner
                .use_simulator
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *flag = enabled;
        }
        let sim = *self
            .inner
            .simulator_input
            .read()
            .unwrap_or_else(|e| e.into_inner());
        self.update_state(|state| {
            if enabled {
                state.simulator_active = true;
                state.trainer_connected = true;
                state.trainer_name = Some("Simulateur Veloway".to_string());
                state.hr_connected = sim.heart_rate_bpm.is_some();
                state.hr_name = sim.heart_rate_bpm.map(|_| "Simulateur FC".to_string());
                state.scanning = false;
                state.last_error = None;
            } else {
                state.simulator_active = false;
                state.trainer_connected = false;
                state.trainer_name = None;
                state.hr_connected = false;
                state.hr_name = None;
            }
        });
        if !enabled {
            self.inner.scan_notify.notify_one();
        }
    }

    pub fn set_simulator_input(&self, input: SimulatorInput) {
        {
            let mut sim = self
                .inner
                .simulator_input
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *sim = input;
        }
        if self.is_simulator_enabled() {
            self.update_state(|state| {
                state.simulator_active = true;
                state.trainer_connected = true;
                state.trainer_name = Some("Simulateur Veloway".to_string());
                state.hr_connected = input.heart_rate_bpm.is_some();
                state.hr_name = input.heart_rate_bpm.map(|_| "Simulateur FC".to_string());
            });
        }
    }

    pub fn send_simulation_grade(&self, grade_pct: f64) {
        let _ = self
            .inner
            .trainer_cmd_tx
            .send(Some(TrainerCommand::SimGrade(grade_pct)));
        let normalized = if grade_pct == 0.0 { 0.0 } else { grade_pct };
        let label = format!("Sim {normalized:+.1} %");
        self.update_state(|state| {
            state.last_trainer_command = Some(label);
        });
    }

    pub fn send_target_power(&self, watts: u16) {
        let _ = self
            .inner
            .trainer_cmd_tx
            .send(Some(TrainerCommand::ErgWatts(watts)));
        let label = format!("ERG {watts} W");
        self.update_state(|state| {
            state.last_trainer_command = Some(label);
        });
    }

    pub fn trigger_resistance_test(&self) -> SensorState {
        self.send_simulation_grade(6.0);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let hub = self.clone();
            handle.spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let still_test = hub
                    .inner
                    .state
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .last_trainer_command
                    .as_deref()
                    == Some("Sim +6.0 %");
                if still_test {
                    hub.send_simulation_grade(0.0);
                }
            });
        }
        self.state()
    }

    pub fn subscribe_state(&self) -> broadcast::Receiver<SensorState> {
        self.inner.state_tx.subscribe()
    }

    pub fn trigger_scan(&self) -> SensorState {
        if self.is_simulator_enabled() {
            return self.state();
        }
        self.update_state(|state| {
            state.scanning = true;
            state.last_error = None;
        });
        self.inner.scan_notify.notify_one();
        self.state()
    }

    fn update_state<F>(&self, f: F)
    where
        F: FnOnce(&mut SensorState),
    {
        let mut snapshot = {
            let mut guard = self.inner.state.write().unwrap_or_else(|e| e.into_inner());
            f(&mut guard);
            guard.clone()
        };
        let reading = self.reading();
        snapshot.live_power_w = reading.power_w;
        snapshot.live_cadence_rpm = reading.cadence_rpm;
        snapshot.live_hr_bpm = reading.heart_rate_bpm;
        let _ = self.inner.state_tx.send(snapshot);
    }

    #[cfg(any(feature = "ble", test))]
    fn update_live_reading<F>(&self, f: F)
    where
        F: FnOnce(&mut LiveReading),
    {
        let mut guard = self
            .inner
            .live_reading
            .write()
            .unwrap_or_else(|e| e.into_inner());
        f(&mut guard);
    }

    pub fn spawn_background_loop(&self) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        tokio::spawn(async move {
            #[cfg(feature = "ble")]
            {
                let backend = BtleplugBackend::new(hub);
                backend.run_loop().await;
            }
            #[cfg(not(feature = "ble"))]
            {
                loop {
                    hub.inner.scan_notify.notified().await;
                    if !hub.is_simulator_enabled() {
                        hub.update_state(|state| {
                            state.scanning = false;
                            state.last_error =
                                Some("Support Bluetooth désactivé à la compilation".to_string());
                        });
                    }
                }
            }
        })
    }
}

#[cfg(feature = "ble")]
pub struct BtleplugBackend {
    hub: SensorHub,
}

#[cfg(feature = "ble")]
impl BtleplugBackend {
    pub fn new(hub: SensorHub) -> Self {
        Self { hub }
    }

    pub async fn run_loop(&self) {
        let mut cached_adapters: Vec<Adapter> = Vec::new();
        let mut trainer: Option<(Peripheral, Option<Characteristic>)> = None;
        let mut hr_strap: Option<Peripheral> = None;
        let mut trainer_cmd_rx = self.hub.inner.trainer_cmd_tx.subscribe();

        loop {
            if self.hub.is_simulator_enabled() {
                if let Some((p, _)) = trainer.take() {
                    let _ = p.disconnect().await;
                }
                if let Some(p) = hr_strap.take() {
                    let _ = p.disconnect().await;
                }
                tokio::select! {
                    _ = self.hub.inner.scan_notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
                continue;
            }

            if let Some((ref p, _)) = trainer {
                if !p.is_connected().await.unwrap_or(false) {
                    trainer = None;
                    self.hub.update_live_reading(|live| {
                        live.reading.power_w = 0.0;
                        live.reading.cadence_rpm = 0.0;
                        live.reading.trainer_speed_kmh = 0.0;
                        live.last_trainer_at = None;
                    });
                    self.hub.update_state(|s| {
                        s.trainer_connected = false;
                        s.trainer_name = None;
                    });
                }
            }

            if let Some(ref p) = hr_strap {
                if !p.is_connected().await.unwrap_or(false) {
                    hr_strap = None;
                    self.hub.update_live_reading(|live| {
                        live.reading.heart_rate_bpm = None;
                        live.last_hr_at = None;
                    });
                    self.hub.update_state(|s| {
                        s.hr_connected = false;
                        s.hr_name = None;
                    });
                }
            }

            if trainer.is_none() || hr_strap.is_none() {
                if cached_adapters.is_empty() {
                    match Self::get_adapters().await {
                        Ok(adapters) => {
                            cached_adapters = adapters;
                        }
                        Err(err) => {
                            self.hub.update_state(|s| {
                                s.scanning = false;
                                s.last_error = Some(err);
                            });
                        }
                    }
                }
                if !cached_adapters.is_empty() {
                    if let Err(err) = self
                        .scan_once(&cached_adapters, &mut trainer, &mut hr_strap)
                        .await
                    {
                        cached_adapters.clear();
                        self.hub.update_state(|s| {
                            s.scanning = false;
                            s.last_error = Some(err);
                        });
                    }
                }
            }

            tokio::select! {
                changed = trainer_cmd_rx.changed() => {
                    if changed.is_ok() {
                        let maybe_cmd = *trainer_cmd_rx.borrow();
                        if let Some(cmd) = maybe_cmd {
                            if let Some((ref p, Some(ref ctrl))) = trainer {
                                let payload = match cmd {
                                    TrainerCommand::SimGrade(grade_pct) => {
                                        encode_indoor_bike_simulation(0.0, grade_pct, 0.004, 0.51)
                                    }
                                    TrainerCommand::ErgWatts(watts) => {
                                        encode_set_target_power(watts.min(2000) as i16)
                                    }
                                };
                                let _ = p.write(ctrl, &payload, WriteType::WithResponse).await;
                            }
                        }
                    }
                }
                _ = self.hub.inner.scan_notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(4)) => {}
            }
        }
    }

    async fn get_adapters() -> std::result::Result<Vec<Adapter>, String> {
        let manager = Manager::new()
            .await
            .map_err(|e| format!("Impossible d'initialiser Bluetooth : {e}"))?;
        let adapters = manager
            .adapters()
            .await
            .map_err(|e| format!("Impossible de lister les adaptateurs Bluetooth : {e}"))?;
        if adapters.is_empty() {
            return Err("Aucun adaptateur Bluetooth détecté".to_string());
        }
        Ok(adapters)
    }

    async fn scan_once(
        &self,
        adapters: &[Adapter],
        trainer: &mut Option<(Peripheral, Option<Characteristic>)>,
        hr_strap: &mut Option<Peripheral>,
    ) -> std::result::Result<(), String> {
        self.hub.update_state(|s| {
            s.scanning = true;
            s.last_error = None;
        });

        let mut active_adapters: Vec<&Adapter> = Vec::new();
        let mut last_adapter_err: Option<String> = None;
        for adapter in adapters {
            match adapter.start_scan(ScanFilter::default()).await {
                Ok(()) => active_adapters.push(adapter),
                Err(e) => {
                    last_adapter_err = Some(format!("Échec du scan Bluetooth : {e}"));
                }
            }
        }
        if active_adapters.is_empty() {
            return Err(last_adapter_err.unwrap_or_else(|| {
                "Aucun adaptateur Bluetooth disponible pour le scan".to_string()
            }));
        }

        tokio::time::sleep(Duration::from_secs(4)).await;
        for adapter in &active_adapters {
            let _ = adapter.stop_scan().await;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;

        let mut peripherals = Vec::new();
        let mut read_any_adapter = false;
        let mut last_read_err: Option<String> = None;
        for adapter in &active_adapters {
            match adapter.peripherals().await {
                Ok(mut list) => {
                    read_any_adapter = true;
                    peripherals.append(&mut list);
                }
                Err(e) => {
                    last_read_err = Some(format!("Échec lecture périphériques Bluetooth : {e}"));
                }
            }
        }
        if !read_any_adapter {
            return Err(last_read_err
                .unwrap_or_else(|| "Échec lecture périphériques Bluetooth".to_string()));
        }

        let mut priority_discovered: Vec<String> = Vec::new();
        let mut other_discovered: Vec<String> = Vec::new();
        let mut trainer_id: Option<PeripheralId> = trainer.as_ref().map(|(p, _)| p.id());
        let mut last_connect_err: Option<String> = None;

        for peripheral in peripherals {
            let props = match peripheral.properties().await {
                Ok(Some(p)) => p,
                _ => continue,
            };

            let raw_name = props.local_name.clone().unwrap_or_default();
            let has_name = !raw_name.trim().is_empty();
            let name = if has_name {
                raw_name.trim().to_string()
            } else {
                "Capteur Bluetooth".to_string()
            };

            let manufacturer_ids: Vec<u16> = props.manufacturer_data.keys().copied().collect();
            let trainer_match = is_trainer_device(&name, &props.services, &manufacturer_ids);
            let hr_match = is_hr_device(&name, &props.services, &manufacturer_ids);

            if has_name || !props.services.is_empty() || trainer_match || hr_match {
                let formatted = format_discovered_device(&name, &props.services);
                if trainer_match || hr_match {
                    if !priority_discovered.contains(&formatted) {
                        priority_discovered.push(formatted);
                    }
                } else if !other_discovered.contains(&formatted) {
                    other_discovered.push(formatted);
                }
            }

            if trainer.is_none() && trainer_match {
                match self.connect_trainer(&peripheral, &name).await {
                    Ok(ctrl) => {
                        trainer_id = Some(peripheral.id());
                        *trainer = Some((peripheral.clone(), ctrl));
                    }
                    Err(err) => {
                        last_connect_err = Some(err);
                    }
                }
            }

            let is_connected_trainer = trainer_id.as_ref().is_some_and(|id| *id == peripheral.id());

            if hr_strap.is_none() && hr_match && !is_connected_trainer {
                match self.connect_hr(&peripheral, &name).await {
                    Ok(()) => {
                        *hr_strap = Some(peripheral.clone());
                    }
                    Err(err) => {
                        last_connect_err = Some(err);
                    }
                }
            }
        }

        let mut discovered = priority_discovered;
        for item in other_discovered {
            if discovered.len() >= MAX_DISCOVERED_DEVICES {
                break;
            }
            if !discovered.contains(&item) {
                discovered.push(item);
            }
        }
        discovered.truncate(MAX_DISCOVERED_DEVICES);

        let no_sensors = trainer.is_none() && hr_strap.is_none();
        self.hub.update_state(|s| {
            s.scanning = false;
            s.discovered_devices = discovered;
            if no_sensors {
                if let Some(err) = last_connect_err {
                    s.last_error = Some(err);
                }
            }
        });
        Ok(())
    }

    async fn connect_trainer(
        &self,
        peripheral: &Peripheral,
        name: &str,
    ) -> std::result::Result<Option<Characteristic>, String> {
        if !peripheral.is_connected().await.unwrap_or(false) {
            peripheral
                .connect()
                .await
                .map_err(|e| format!("Connexion trainer échouée : {e}"))?;
        }
        peripheral
            .discover_services()
            .await
            .map_err(|e| format!("Découverte services trainer échouée : {e}"))?;

        let chars = peripheral.characteristics();
        let bike_data = chars.iter().find(|c| c.uuid == INDOOR_BIKE_DATA).cloned();
        let control_point = chars.iter().find(|c| c.uuid == FTMS_CONTROL_POINT).cloned();
        let cps_char = chars
            .iter()
            .find(|c| c.uuid == CYCLING_POWER_MEASUREMENT)
            .cloned();

        if bike_data.is_none() && cps_char.is_none() {
            let _ = peripheral.disconnect().await;
            return Err(format!("Aucun service FTMS ou CPS détecté sur {name}"));
        }

        if let Some(ref ctrl) = control_point {
            let _ = peripheral.subscribe(ctrl).await;
            let req = encode_request_control();
            if peripheral
                .write(ctrl, &req, WriteType::WithResponse)
                .await
                .is_err()
            {
                let _ = peripheral
                    .write(ctrl, &req, WriteType::WithoutResponse)
                    .await;
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
            let start = encode_start_resume();
            let _ = peripheral
                .write(ctrl, &start, WriteType::WithResponse)
                .await;
        }

        let mut subscribed_any = false;
        let mut sub_err: Option<String> = None;

        if let Some(ref data_char) = bike_data {
            match peripheral.subscribe(data_char).await {
                Ok(()) => subscribed_any = true,
                Err(e) => sub_err = Some(format!("Abonnement Indoor Bike Data échoué : {e}")),
            }
        }

        if let Some(ref cps) = cps_char {
            match peripheral.subscribe(cps).await {
                Ok(()) => subscribed_any = true,
                Err(e) => {
                    if sub_err.is_none() {
                        sub_err = Some(format!("Abonnement Cycling Power échoué : {e}"));
                    }
                }
            }
        }

        if !subscribed_any {
            let _ = peripheral.disconnect().await;
            return Err(sub_err.unwrap_or_else(|| {
                "Impossible de s'abonner aux données du home trainer".to_string()
            }));
        }

        let has_bike_data = bike_data.is_some();
        if let Ok(mut stream) = peripheral.notifications().await {
            let hub = self.hub.clone();
            tokio::spawn(async move {
                let mut seen_ftms_power = false;
                while let Some(notif) = stream.next().await {
                    if notif.uuid == INDOOR_BIKE_DATA {
                        if let Ok(sample) = parse_indoor_bike_data(&notif.value) {
                            let hr_connected = hub.state().hr_connected;
                            let now = Instant::now();
                            if sample.instantaneous_power_w.is_some() {
                                seen_ftms_power = true;
                            }
                            hub.update_live_reading(|live| {
                                live.last_trainer_at = Some(now);
                                if let Some(p) = sample.instantaneous_power_w {
                                    live.reading.power_w = f64::from(p.max(0));
                                }
                                if let Some(c) = sample.instantaneous_cadence_rpm {
                                    live.reading.cadence_rpm = c.max(0.0);
                                }
                                if let Some(s) = sample.instantaneous_speed_kmh {
                                    live.reading.trainer_speed_kmh = s.max(0.0);
                                }
                                if !hr_connected {
                                    if let Some(hr) = sample.heart_rate_bpm {
                                        if hr > 0 {
                                            live.reading.heart_rate_bpm = Some(u16::from(hr));
                                            live.last_hr_at = Some(now);
                                        }
                                    }
                                }
                            });
                        }
                    } else if notif.uuid == CYCLING_POWER_MEASUREMENT {
                        if let Ok(watts) = parse_cycling_power_measurement(&notif.value) {
                            let now = Instant::now();
                            hub.update_live_reading(|live| {
                                live.last_trainer_at = Some(now);
                                if !has_bike_data || !seen_ftms_power {
                                    live.reading.power_w = f64::from(watts.max(0));
                                }
                            });
                        }
                    }
                }
            });
        }

        self.hub.update_state(|s| {
            s.trainer_connected = true;
            s.trainer_name = Some(name.to_string());
            s.last_error = None;
        });

        Ok(control_point)
    }

    async fn connect_hr(
        &self,
        peripheral: &Peripheral,
        name: &str,
    ) -> std::result::Result<(), String> {
        if !peripheral.is_connected().await.unwrap_or(false) {
            peripheral
                .connect()
                .await
                .map_err(|e| format!("Connexion ceinture FC échouée : {e}"))?;
        }
        peripheral
            .discover_services()
            .await
            .map_err(|e| format!("Découverte services FC échouée : {e}"))?;

        let chars = peripheral.characteristics();
        let Some(hr_char) = chars
            .iter()
            .find(|c| c.uuid == HEART_RATE_MEASUREMENT)
            .cloned()
        else {
            let _ = peripheral.disconnect().await;
            return Err("Caractéristique Heart Rate Measurement introuvable".to_string());
        };

        peripheral
            .subscribe(&hr_char)
            .await
            .map_err(|e| format!("Abonnement FC échoué : {e}"))?;

        if let Ok(mut stream) = peripheral.notifications().await {
            let hub = self.hub.clone();
            tokio::spawn(async move {
                while let Some(notif) = stream.next().await {
                    if notif.uuid == HEART_RATE_MEASUREMENT {
                        if let Ok(bpm) = parse_heart_rate_measurement(&notif.value) {
                            let now = Instant::now();
                            hub.update_live_reading(|live| {
                                live.reading.heart_rate_bpm = Some(bpm);
                                live.last_hr_at = Some(now);
                            });
                        }
                    }
                }
            });
        }

        self.hub.update_state(|s| {
            s.hr_connected = true;
            s.hr_name = Some(name.to_string());
            s.last_error = None;
        });

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulator_mode_updates_readings_and_state() {
        let hub = SensorHub::new(true);
        let state = hub.state();
        assert!(state.simulator_active);
        assert!(state.trainer_connected);

        hub.set_simulator_input(SimulatorInput {
            power_w: 235.0,
            cadence_rpm: 89.0,
            heart_rate_bpm: Some(154),
        });

        let reading = hub.reading();
        assert_eq!(reading.power_w, 235.0);
        assert_eq!(reading.cadence_rpm, 89.0);
        assert_eq!(reading.heart_rate_bpm, Some(154));

        hub.set_use_simulator(false);
        assert!(!hub.state().simulator_active);
        assert!(!hub.state().trainer_connected);
    }

    #[test]
    fn stale_ble_readings_zero_out_and_trainer_commands_dispatch() {
        let hub = SensorHub::new(false);
        let fresh = Instant::now();
        hub.update_live_reading(|live| {
            live.reading = SensorReading {
                power_w: 220.0,
                cadence_rpm: 88.0,
                heart_rate_bpm: Some(150),
                trainer_speed_kmh: 32.0,
            };
            live.last_trainer_at = Some(fresh);
            live.last_hr_at = Some(fresh);
        });

        let current = hub.reading();
        assert_eq!(current.power_w, 220.0);
        assert_eq!(current.heart_rate_bpm, Some(150));

        if let Some(stale_trainer) = fresh.checked_sub(Duration::from_secs(5)) {
            hub.update_live_reading(|live| {
                live.last_trainer_at = Some(stale_trainer);
            });
            let after_trainer_stale = hub.reading();
            assert_eq!(after_trainer_stale.power_w, 0.0);
            assert_eq!(after_trainer_stale.cadence_rpm, 0.0);
            assert_eq!(after_trainer_stale.trainer_speed_kmh, 0.0);
            assert_eq!(after_trainer_stale.heart_rate_bpm, Some(150));
        }

        if let Some(stale_hr) = fresh.checked_sub(Duration::from_secs(10)) {
            hub.update_live_reading(|live| {
                live.last_hr_at = Some(stale_hr);
            });
            let after_hr_stale = hub.reading();
            assert_eq!(after_hr_stale.heart_rate_bpm, None);
        }

        let rx = hub.inner.trainer_cmd_tx.subscribe();
        hub.send_simulation_grade(5.5);
        assert_eq!(*rx.borrow(), Some(TrainerCommand::SimGrade(5.5)));
        assert_eq!(
            hub.state().last_trainer_command.as_deref(),
            Some("Sim +5.5 %")
        );
        hub.send_target_power(245);
        assert_eq!(*rx.borrow(), Some(TrainerCommand::ErgWatts(245)));
        assert_eq!(
            hub.state().last_trainer_command.as_deref(),
            Some("ERG 245 W")
        );
    }

    #[test]
    fn state_carries_live_simulator_readings_and_resistance_test() {
        let hub = SensorHub::new(true);
        hub.set_simulator_input(SimulatorInput {
            power_w: 215.0,
            cadence_rpm: 87.0,
            heart_rate_bpm: Some(146),
        });

        let snapshot = hub.state();
        assert_eq!(snapshot.live_power_w, 215.0);
        assert_eq!(snapshot.live_cadence_rpm, 87.0);
        assert_eq!(snapshot.live_hr_bpm, Some(146));
        assert_eq!(snapshot.last_trainer_command, None);

        let tested = hub.trigger_resistance_test();
        assert_eq!(tested.last_trainer_command.as_deref(), Some("Sim +6.0 %"));
        assert_eq!(tested.live_power_w, 215.0);
        assert_eq!(tested.live_cadence_rpm, 87.0);
        assert_eq!(tested.live_hr_bpm, Some(146));

        hub.send_target_power(260);
        assert_eq!(
            hub.state().last_trainer_command.as_deref(),
            Some("ERG 260 W")
        );
    }

    #[test]
    fn trainer_and_hr_candidate_detection_covers_names_and_uuids() {
        assert!(is_trainer_candidate("TACX FLUX 2 12345", &[]));
        assert!(is_trainer_candidate("Wahoo KICKR CORE", &[]));
        assert!(is_trainer_candidate("Van Rysel D500", &[]));
        assert!(is_trainer_candidate("Unknown Device", &[FTMS_SERVICE]));
        assert!(is_trainer_candidate("Unknown Device", &[CPS_SERVICE]));
        assert!(is_trainer_candidate("Unknown Device", &[TACX_FEC_SERVICE]));
        assert!(!is_trainer_candidate("Sony WH-1000XM5", &[]));
        assert!(!is_trainer_candidate("Polar H10 9A8B7C", &[HRS_SERVICE]));

        assert!(is_hr_candidate("Polar H10 9A8B7C", &[]));
        assert!(is_hr_candidate("Garmin HRM-Pro", &[]));
        assert!(is_hr_candidate("Unknown Strap", &[HRS_SERVICE]));
        assert!(!is_hr_candidate("Sony WH-1000XM5", &[]));
        assert!(!is_hr_candidate("TACX FLUX 2 12345", &[FTMS_SERVICE]));
    }

    #[test]
    fn format_discovered_device_appends_detected_service_tags() {
        assert_eq!(
            format_discovered_device("TACX FLUX 2 12345", &[FTMS_SERVICE, CPS_SERVICE]),
            "TACX FLUX 2 12345 (FTMS, CPS)"
        );
        assert_eq!(
            format_discovered_device("Polar H10 9A8B7C", &[HRS_SERVICE]),
            "Polar H10 9A8B7C (HRS)"
        );
        assert_eq!(
            format_discovered_device("Tacx Neo", &[TACX_FEC_SERVICE]),
            "Tacx Neo (FE-C)"
        );
        assert_eq!(
            format_discovered_device("Sony WH-1000XM5", &[]),
            "Sony WH-1000XM5"
        );
        assert_eq!(
            format_discovered_device("   ", &[FTMS_SERVICE]),
            "Capteur Bluetooth (FTMS)"
        );
    }

    #[test]
    fn manufacturer_id_matchers_detect_garmin_tacx_and_polar() {
        assert!(is_trainer_manufacturer(&[0x0087]));
        assert!(is_trainer_device("Capteur Bluetooth", &[], &[0x0087]));
        assert!(!is_trainer_manufacturer(&[0x006B]));
        assert!(!is_trainer_device("Capteur Bluetooth", &[], &[0x004C]));

        assert!(is_hr_manufacturer(&[0x006B]));
        assert!(is_hr_device("Capteur Bluetooth", &[], &[0x006B]));
        assert!(!is_hr_manufacturer(&[0x0087]));
        assert!(!is_hr_device("Capteur Bluetooth", &[], &[0x004C]));
    }
}
