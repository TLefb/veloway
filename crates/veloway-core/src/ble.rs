use std::sync::{Arc, RwLock};
use tokio::sync::{broadcast, watch, Notify};

use crate::types::{SensorState, SimulatorInput};

#[cfg(feature = "ble")]
use std::time::Duration;

#[cfg(feature = "ble")]
use btleplug::api::{
    Central, Characteristic, Manager as _, Peripheral as _, ScanFilter, WriteType,
};
#[cfg(feature = "ble")]
use btleplug::platform::{Adapter, Manager, Peripheral};
#[cfg(feature = "ble")]
use futures::StreamExt;

#[cfg(feature = "ble")]
use crate::ftms::{
    encode_indoor_bike_simulation, encode_request_control, encode_start_resume,
    parse_heart_rate_measurement, parse_indoor_bike_data, FTMS_CONTROL_POINT, FTMS_SERVICE,
    HEART_RATE_MEASUREMENT, HRS_SERVICE, INDOOR_BIKE_DATA,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SensorReading {
    pub power_w: f64,
    pub cadence_rpm: f64,
    pub heart_rate_bpm: Option<u16>,
    pub trainer_speed_kmh: f64,
}

struct SensorHubInner {
    state: RwLock<SensorState>,
    reading: RwLock<SensorReading>,
    simulator_input: RwLock<SimulatorInput>,
    use_simulator: RwLock<bool>,
    grade_tx: watch::Sender<Option<f64>>,
    state_tx: broadcast::Sender<SensorState>,
    scan_notify: Notify,
}

#[derive(Clone)]
pub struct SensorHub {
    inner: Arc<SensorHubInner>,
}

impl SensorHub {
    pub fn new(use_simulator: bool) -> Self {
        let (grade_tx, _grade_rx) = watch::channel(None);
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
                reading: RwLock::new(SensorReading::default()),
                simulator_input: RwLock::new(default_sim),
                use_simulator: RwLock::new(use_simulator),
                grade_tx,
                state_tx,
                scan_notify: Notify::new(),
            }),
        }
    }

    pub fn state(&self) -> SensorState {
        self.inner
            .state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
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
            self.inner
                .reading
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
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
        let _ = self.inner.grade_tx.send(Some(grade_pct));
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
        let snapshot = {
            let mut guard = self.inner.state.write().unwrap_or_else(|e| e.into_inner());
            f(&mut guard);
            guard.clone()
        };
        let _ = self.inner.state_tx.send(snapshot);
    }

    #[cfg(feature = "ble")]
    fn update_reading<F>(&self, f: F)
    where
        F: FnOnce(&mut SensorReading),
    {
        let mut guard = self
            .inner
            .reading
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
        let mut trainer: Option<(Peripheral, Option<Characteristic>)> = None;
        let mut hr_strap: Option<Peripheral> = None;
        let mut grade_rx = self.hub.inner.grade_tx.subscribe();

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
                    self.hub.update_state(|s| {
                        s.trainer_connected = false;
                        s.trainer_name = None;
                    });
                }
            }

            if let Some(ref p) = hr_strap {
                if !p.is_connected().await.unwrap_or(false) {
                    hr_strap = None;
                    self.hub.update_state(|s| {
                        s.hr_connected = false;
                        s.hr_name = None;
                    });
                }
            }

            if trainer.is_none() || hr_strap.is_none() {
                match self.scan_once(&mut trainer, &mut hr_strap).await {
                    Ok(()) => {}
                    Err(err) => {
                        self.hub.update_state(|s| {
                            s.scanning = false;
                            s.last_error = Some(err);
                        });
                    }
                }
            }

            tokio::select! {
                changed = grade_rx.changed() => {
                    if changed.is_ok() {
                        let maybe_grade = *grade_rx.borrow();
                        if let Some(grade_pct) = maybe_grade {
                            if let Some((ref p, Some(ref ctrl))) = trainer {
                                let payload = encode_indoor_bike_simulation(0.0, grade_pct, 0.004, 0.51);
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

    async fn get_adapter() -> std::result::Result<Adapter, String> {
        let manager = Manager::new()
            .await
            .map_err(|e| format!("Impossible d'initialiser Bluetooth : {e}"))?;
        let adapters = manager
            .adapters()
            .await
            .map_err(|e| format!("Impossible de lister les adaptateurs Bluetooth : {e}"))?;
        adapters
            .into_iter()
            .next()
            .ok_or_else(|| "Aucun adaptateur Bluetooth détecté".to_string())
    }

    async fn scan_once(
        &self,
        trainer: &mut Option<(Peripheral, Option<Characteristic>)>,
        hr_strap: &mut Option<Peripheral>,
    ) -> std::result::Result<(), String> {
        let adapter = Self::get_adapter().await?;
        self.hub.update_state(|s| {
            s.scanning = true;
            s.last_error = None;
        });

        let filter = ScanFilter {
            services: vec![FTMS_SERVICE, HRS_SERVICE],
        };
        if adapter.start_scan(filter).await.is_err() {
            adapter
                .start_scan(ScanFilter::default())
                .await
                .map_err(|e| format!("Échec du scan Bluetooth : {e}"))?;
        }

        tokio::time::sleep(Duration::from_secs(3)).await;
        let _ = adapter.stop_scan().await;

        let peripherals = adapter
            .peripherals()
            .await
            .map_err(|e| format!("Échec lecture périphériques Bluetooth : {e}"))?;

        for peripheral in peripherals {
            let props = match peripheral.properties().await {
                Ok(Some(p)) => p,
                _ => continue,
            };

            let name = props
                .local_name
                .clone()
                .unwrap_or_else(|| "Capteur Bluetooth".to_string());

            let has_ftms = props.services.contains(&FTMS_SERVICE);
            let has_hrs = props.services.contains(&HRS_SERVICE);

            if trainer.is_none() && has_ftms {
                if let Ok(ctrl) = self.connect_trainer(&peripheral, &name).await {
                    *trainer = Some((peripheral.clone(), ctrl));
                }
            }

            if hr_strap.is_none()
                && has_hrs
                && !has_ftms
                && self.connect_hr(&peripheral, &name).await.is_ok()
            {
                *hr_strap = Some(peripheral.clone());
            }
        }

        self.hub.update_state(|s| {
            s.scanning = false;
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

        if let Some(ref ctrl) = control_point {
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
            let start = encode_start_resume();
            let _ = peripheral
                .write(ctrl, &start, WriteType::WithResponse)
                .await;
        }

        if let Some(ref data_char) = bike_data {
            peripheral
                .subscribe(data_char)
                .await
                .map_err(|e| format!("Abonnement Indoor Bike Data échoué : {e}"))?;

            if let Ok(mut stream) = peripheral.notifications().await {
                let hub = self.hub.clone();
                tokio::spawn(async move {
                    while let Some(notif) = stream.next().await {
                        if notif.uuid == INDOOR_BIKE_DATA {
                            if let Ok(sample) = parse_indoor_bike_data(&notif.value) {
                                let hr_connected = hub.state().hr_connected;
                                hub.update_reading(|r| {
                                    if let Some(p) = sample.instantaneous_power_w {
                                        r.power_w = f64::from(p.max(0));
                                    }
                                    if let Some(c) = sample.instantaneous_cadence_rpm {
                                        r.cadence_rpm = c.max(0.0);
                                    }
                                    if let Some(s) = sample.instantaneous_speed_kmh {
                                        r.trainer_speed_kmh = s.max(0.0);
                                    }
                                    if !hr_connected {
                                        if let Some(hr) = sample.heart_rate_bpm {
                                            if hr > 0 {
                                                r.heart_rate_bpm = Some(u16::from(hr));
                                            }
                                        }
                                    }
                                });
                            }
                        }
                    }
                });
            }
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
        let hr_char = chars
            .iter()
            .find(|c| c.uuid == HEART_RATE_MEASUREMENT)
            .cloned()
            .ok_or_else(|| "Caractéristique Heart Rate Measurement introuvable".to_string())?;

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
                            hub.update_reading(|r| {
                                r.heart_rate_bpm = Some(bpm);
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
}
