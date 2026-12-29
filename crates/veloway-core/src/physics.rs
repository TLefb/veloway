use crate::types::UserProfile;

pub const DEFAULT_CRR: f64 = 0.004;
pub const DEFAULT_CDA: f64 = 0.41;
pub const DEFAULT_AIR_DENSITY: f64 = 1.225;
pub const GRAVITY_MPS2: f64 = 9.80665;
pub const DRIVETRAIN_EFFICIENCY: f64 = 0.97;
const MIN_PROPULSION_SPEED_MPS: f64 = 0.25;
const MAX_SPEED_MPS: f64 = 35.0;
const MAX_SUBSTEP_SEC: f64 = 0.02;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CyclingPhysics {
    pub rider_mass_kg: f64,
    pub bike_mass_kg: f64,
    pub crr: f64,
    pub cda: f64,
    pub air_density: f64,
    pub gravity: f64,
    pub drivetrain_efficiency: f64,
}

impl Default for CyclingPhysics {
    fn default() -> Self {
        Self {
            rider_mass_kg: 75.0,
            bike_mass_kg: 9.0,
            crr: DEFAULT_CRR,
            cda: DEFAULT_CDA,
            air_density: DEFAULT_AIR_DENSITY,
            gravity: GRAVITY_MPS2,
            drivetrain_efficiency: DRIVETRAIN_EFFICIENCY,
        }
    }
}

impl CyclingPhysics {
    pub fn new(rider_mass_kg: f64, bike_mass_kg: f64) -> Self {
        Self {
            rider_mass_kg: rider_mass_kg.max(30.0),
            bike_mass_kg: bike_mass_kg.max(4.0),
            ..Self::default()
        }
    }

    pub fn from_profile(profile: &UserProfile) -> Self {
        Self::new(profile.weight_kg, profile.bike_weight_kg)
    }

    pub fn total_mass_kg(&self) -> f64 {
        (self.rider_mass_kg + self.bike_mass_kg).max(35.0)
    }

    pub fn step_speed_mps(
        &self,
        current_speed_mps: f64,
        power_w: f64,
        grade_pct: f64,
        dt_sec: f64,
    ) -> f64 {
        if dt_sec <= 0.0 {
            return current_speed_mps.clamp(0.0, MAX_SPEED_MPS);
        }

        let mass = self.total_mass_kg();
        let slope_rad = (grade_pct / 100.0).atan();
        let f_gravity = mass * self.gravity * slope_rad.sin();
        let f_rolling = mass * self.gravity * self.crr * slope_rad.cos();
        let aero_k = 0.5 * self.air_density * self.cda;
        let effective_power = power_w.max(0.0) * self.drivetrain_efficiency;

        let clamped_dt = dt_sec.min(2.0);
        let substeps = ((clamped_dt / MAX_SUBSTEP_SEC).ceil() as usize).max(1);
        let h = clamped_dt / (substeps as f64);

        let mut v = current_speed_mps.clamp(0.0, MAX_SPEED_MPS);

        for _ in 0..substeps {
            let f_drive = if effective_power > 0.0 {
                effective_power / v.max(MIN_PROPULSION_SPEED_MPS)
            } else {
                0.0
            };

            let f_net = if v <= 0.01 {
                let forward = f_drive - f_gravity;
                if forward > f_rolling {
                    forward - f_rolling
                } else {
                    0.0
                }
            } else {
                let f_aero = aero_k * v * v;
                f_drive - f_gravity - f_rolling - f_aero
            };

            let next_v = v + (f_net / mass) * h;
            if next_v <= 0.0 {
                v = 0.0;
            } else {
                v = next_v.min(MAX_SPEED_MPS);
            }
        }

        if v < 0.03 && effective_power <= 0.0 && (-f_gravity) <= f_rolling {
            0.0
        } else {
            v
        }
    }

    pub fn equilibrium_speed_mps(&self, power_w: f64, grade_pct: f64) -> f64 {
        let mass = self.total_mass_kg();
        let slope_rad = (grade_pct / 100.0).atan();
        let f_gravity = mass * self.gravity * slope_rad.sin();
        let f_rolling = mass * self.gravity * self.crr * slope_rad.cos();
        let a = 0.5 * self.air_density * self.cda;
        let b = f_gravity + f_rolling;
        let c = power_w.max(0.0) * self.drivetrain_efficiency;

        if c <= 0.0 {
            if b >= 0.0 {
                return 0.0;
            }
            return ((-b) / a).sqrt().clamp(0.0, MAX_SPEED_MPS);
        }

        let mut v = if b < 0.0 {
            ((-b) / a).sqrt() + 2.0
        } else {
            (c / a).cbrt().max(1.0)
        };

        for _ in 0..40 {
            let f = a * v * v * v + b * v - c;
            if f.abs() < 1e-9 {
                break;
            }
            let df = 3.0 * a * v * v + b;
            if df.abs() < 1e-9 {
                v += 0.5;
                continue;
            }
            let next_v = v - f / df;
            if next_v <= 0.01 {
                v *= 0.5;
            } else {
                v = next_v;
            }
        }

        v.clamp(0.0, MAX_SPEED_MPS)
    }
}

pub fn heart_rate_zone(hr_bpm: u16, max_hr: u16, resting_hr: u16) -> u8 {
    if max_hr == 0 {
        return 1;
    }

    let ratio = if max_hr > resting_hr {
        (f64::from(hr_bpm) - f64::from(resting_hr)) / (f64::from(max_hr) - f64::from(resting_hr))
    } else {
        f64::from(hr_bpm) / f64::from(max_hr)
    };

    if ratio < 0.60 {
        1
    } else if ratio < 0.70 {
        2
    } else if ratio < 0.80 {
        3
    } else if ratio < 0.90 {
        4
    } else {
        5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_equilibrium_speed_is_realistic() {
        let physics = CyclingPhysics::default();
        let speed_mps = physics.equilibrium_speed_mps(200.0, 0.0);
        let speed_kmh = speed_mps * 3.6;
        assert!(
            (29.0..=36.0).contains(&speed_kmh),
            "expected ~32.6 km/h at 200W flat, got {speed_kmh}"
        );
    }

    #[test]
    fn uphill_climb_speed_is_realistic() {
        let physics = CyclingPhysics::default();
        let speed_mps = physics.equilibrium_speed_mps(250.0, 8.0);
        let speed_kmh = speed_mps * 3.6;
        assert!(
            (11.0..=14.0).contains(&speed_kmh),
            "expected ~12.4 km/h at 250W 8%, got {speed_kmh}"
        );
    }

    #[test]
    fn downhill_accelerates_at_zero_watts() {
        let physics = CyclingPhysics::default();
        let mut v = 0.0;
        for _ in 0..100 {
            v = physics.step_speed_mps(v, 0.0, -6.0, 0.1);
        }
        assert!(
            v > 5.0,
            "bike must accelerate downhill from standstill at 0W, got {v} m/s"
        );
    }

    #[test]
    fn coasting_on_flat_slows_to_standstill() {
        let physics = CyclingPhysics::default();
        let mut v = 8.0;
        for _ in 0..1500 {
            v = physics.step_speed_mps(v, 0.0, 0.0, 0.1);
        }
        assert_eq!(v, 0.0);
    }

    #[test]
    fn uphill_at_zero_watts_never_rolls_backwards() {
        let physics = CyclingPhysics::default();
        let mut v = 3.0;
        for _ in 0..100 {
            v = physics.step_speed_mps(v, 0.0, 10.0, 0.1);
        }
        assert_eq!(v, 0.0);
    }

    #[test]
    fn step_integration_converges_to_equilibrium() {
        let physics = CyclingPhysics::default();
        let eq = physics.equilibrium_speed_mps(240.0, 4.0);
        let mut v = 0.0;
        for _ in 0..1200 {
            v = physics.step_speed_mps(v, 240.0, 4.0, 0.1);
        }
        assert!(
            (v - eq).abs() < 0.05,
            "stepped speed {v} should match equilibrium {eq}"
        );
    }

    #[test]
    fn heart_rate_zones_karvonen() {
        assert_eq!(heart_rate_zone(110, 180, 60), 1);
        assert_eq!(heart_rate_zone(135, 180, 60), 2);
        assert_eq!(heart_rate_zone(150, 180, 60), 3);
        assert_eq!(heart_rate_zone(162, 180, 60), 4);
        assert_eq!(heart_rate_zone(175, 180, 60), 5);
    }

    #[test]
    fn low_power_on_steep_climb_sustains_forward_speed() {
        let physics = CyclingPhysics::default();
        let eq = physics.equilibrium_speed_mps(90.0, 12.0);
        assert!(eq > 0.7, "equilibrium speed should be positive, got {eq}");

        let mut v = 0.0;
        for _ in 0..300 {
            v = physics.step_speed_mps(v, 90.0, 12.0, 0.1);
        }
        assert!(
            v > 0.7 && (v - eq).abs() < 0.05,
            "90W on +12% climb must sustain positive forward speed ~{eq} m/s, got {v} m/s"
        );
    }
}
