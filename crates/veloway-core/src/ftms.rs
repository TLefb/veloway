use uuid::Uuid;

use crate::{Result, VelowayError};

pub const fn bluetooth_uuid(short_id: u16) -> Uuid {
    Uuid::from_u128(0x0000_0000_0000_1000_8000_0080_5f9b_34fb | ((short_id as u128) << 96))
}

pub const FTMS_SERVICE: Uuid = bluetooth_uuid(0x1826);
pub const INDOOR_BIKE_DATA: Uuid = bluetooth_uuid(0x2AD2);
pub const FTMS_CONTROL_POINT: Uuid = bluetooth_uuid(0x2AD9);
pub const CPS_SERVICE: Uuid = bluetooth_uuid(0x1818);
pub const CYCLING_POWER_MEASUREMENT: Uuid = bluetooth_uuid(0x2A63);
pub const TACX_FEC_SERVICE: Uuid = Uuid::from_u128(0x6e40_fec1_b5a3_f393_e0a9_e50e_24dc_ca9e);
pub const HRS_SERVICE: Uuid = bluetooth_uuid(0x180D);
pub const HEART_RATE_MEASUREMENT: Uuid = bluetooth_uuid(0x2A37);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct IndoorBikeSample {
    pub instantaneous_speed_kmh: Option<f64>,
    pub average_speed_kmh: Option<f64>,
    pub instantaneous_cadence_rpm: Option<f64>,
    pub average_cadence_rpm: Option<f64>,
    pub total_distance_m: Option<u32>,
    pub resistance_level: Option<i16>,
    pub instantaneous_power_w: Option<i16>,
    pub average_power_w: Option<i16>,
    pub total_energy_kcal: Option<u16>,
    pub energy_per_hour_kcal: Option<u16>,
    pub energy_per_minute_kcal: Option<u8>,
    pub heart_rate_bpm: Option<u8>,
    pub metabolic_equivalent: Option<f64>,
    pub elapsed_time_sec: Option<u16>,
    pub remaining_time_sec: Option<u16>,
}

fn take_u8(bytes: &[u8], offset: &mut usize) -> Result<u8> {
    if *offset + 1 > bytes.len() {
        return Err(VelowayError::Protocol(
            "trame FTMS Indoor Bike Data tronquée (u8)".to_string(),
        ));
    }
    let v = bytes[*offset];
    *offset += 1;
    Ok(v)
}

fn take_u16_le(bytes: &[u8], offset: &mut usize) -> Result<u16> {
    if *offset + 2 > bytes.len() {
        return Err(VelowayError::Protocol(
            "trame FTMS Indoor Bike Data tronquée (u16)".to_string(),
        ));
    }
    let v = u16::from_le_bytes([bytes[*offset], bytes[*offset + 1]]);
    *offset += 2;
    Ok(v)
}

fn take_i16_le(bytes: &[u8], offset: &mut usize) -> Result<i16> {
    if *offset + 2 > bytes.len() {
        return Err(VelowayError::Protocol(
            "trame FTMS Indoor Bike Data tronquée (i16)".to_string(),
        ));
    }
    let v = i16::from_le_bytes([bytes[*offset], bytes[*offset + 1]]);
    *offset += 2;
    Ok(v)
}

fn take_u24_le(bytes: &[u8], offset: &mut usize) -> Result<u32> {
    if *offset + 3 > bytes.len() {
        return Err(VelowayError::Protocol(
            "trame FTMS Indoor Bike Data tronquée (u24)".to_string(),
        ));
    }
    let v = u32::from_le_bytes([bytes[*offset], bytes[*offset + 1], bytes[*offset + 2], 0]);
    *offset += 3;
    Ok(v)
}

pub fn parse_indoor_bike_data(bytes: &[u8]) -> Result<IndoorBikeSample> {
    let mut offset = 0usize;
    let flags = take_u16_le(bytes, &mut offset)?;
    let mut sample = IndoorBikeSample::default();

    if (flags & 0x0001) == 0 {
        sample.instantaneous_speed_kmh = Some(f64::from(take_u16_le(bytes, &mut offset)?) * 0.01);
    }
    if (flags & 0x0002) != 0 {
        sample.average_speed_kmh = Some(f64::from(take_u16_le(bytes, &mut offset)?) * 0.01);
    }
    if (flags & 0x0004) != 0 {
        sample.instantaneous_cadence_rpm = Some(f64::from(take_u16_le(bytes, &mut offset)?) * 0.5);
    }
    if (flags & 0x0008) != 0 {
        sample.average_cadence_rpm = Some(f64::from(take_u16_le(bytes, &mut offset)?) * 0.5);
    }
    if (flags & 0x0010) != 0 {
        sample.total_distance_m = Some(take_u24_le(bytes, &mut offset)?);
    }
    if (flags & 0x0020) != 0 {
        sample.resistance_level = Some(take_i16_le(bytes, &mut offset)?);
    }
    if (flags & 0x0040) != 0 {
        sample.instantaneous_power_w = Some(take_i16_le(bytes, &mut offset)?);
    }
    if (flags & 0x0080) != 0 {
        sample.average_power_w = Some(take_i16_le(bytes, &mut offset)?);
    }
    if (flags & 0x0100) != 0 {
        sample.total_energy_kcal = Some(take_u16_le(bytes, &mut offset)?);
        sample.energy_per_hour_kcal = Some(take_u16_le(bytes, &mut offset)?);
        sample.energy_per_minute_kcal = Some(take_u8(bytes, &mut offset)?);
    }
    if (flags & 0x0200) != 0 {
        sample.heart_rate_bpm = Some(take_u8(bytes, &mut offset)?);
    }
    if (flags & 0x0400) != 0 {
        sample.metabolic_equivalent = Some(f64::from(take_u8(bytes, &mut offset)?) * 0.1);
    }
    if (flags & 0x0800) != 0 {
        sample.elapsed_time_sec = Some(take_u16_le(bytes, &mut offset)?);
    }
    if (flags & 0x1000) != 0 {
        sample.remaining_time_sec = Some(take_u16_le(bytes, &mut offset)?);
    }

    Ok(sample)
}

pub fn encode_request_control() -> Vec<u8> {
    vec![0x00]
}

pub fn encode_reset() -> Vec<u8> {
    vec![0x01]
}

pub fn encode_start_resume() -> Vec<u8> {
    vec![0x07]
}

pub fn encode_stop_pause(pause: bool) -> Vec<u8> {
    vec![0x08, if pause { 0x02 } else { 0x01 }]
}

pub fn encode_set_target_power(watts: i16) -> Vec<u8> {
    let clamped = watts.clamp(0, 2000);
    let bytes = clamped.to_le_bytes();
    vec![0x05, bytes[0], bytes[1]]
}

pub fn encode_indoor_bike_simulation(wind_mps: f64, grade_pct: f64, crr: f64, cw: f64) -> Vec<u8> {
    let wind_raw = (wind_mps * 1000.0)
        .round()
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
    let grade_raw = (grade_pct * 100.0)
        .round()
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
    let crr_raw = (crr * 10_000.0).round().clamp(0.0, 255.0) as u8;
    let cw_raw = (cw * 100.0).round().clamp(0.0, 255.0) as u8;

    let wind_bytes = wind_raw.to_le_bytes();
    let grade_bytes = grade_raw.to_le_bytes();

    vec![
        0x11,
        wind_bytes[0],
        wind_bytes[1],
        grade_bytes[0],
        grade_bytes[1],
        crr_raw,
        cw_raw,
    ]
}

pub fn parse_cycling_power_measurement(bytes: &[u8]) -> Result<i16> {
    if bytes.len() < 4 {
        return Err(VelowayError::Protocol(
            "trame Cycling Power Measurement tronquée".to_string(),
        ));
    }
    Ok(i16::from_le_bytes([bytes[2], bytes[3]]))
}

pub fn parse_heart_rate_measurement(bytes: &[u8]) -> Result<u16> {
    if bytes.is_empty() {
        return Err(VelowayError::Protocol(
            "trame Heart Rate Measurement vide".to_string(),
        ));
    }
    let flags = bytes[0];
    let is_u16 = (flags & 0x01) != 0;
    if is_u16 {
        if bytes.len() < 3 {
            return Err(VelowayError::Protocol(
                "trame Heart Rate Measurement 16 bits tronquée".to_string(),
            ));
        }
        Ok(u16::from_le_bytes([bytes[1], bytes[2]]))
    } else {
        if bytes.len() < 2 {
            return Err(VelowayError::Protocol(
                "trame Heart Rate Measurement 8 bits tronquée".to_string(),
            ));
        }
        Ok(u16::from(bytes[1]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuids_match_bluetooth_sig() {
        assert_eq!(
            FTMS_SERVICE.to_string(),
            "00001826-0000-1000-8000-00805f9b34fb"
        );
        assert_eq!(
            INDOOR_BIKE_DATA.to_string(),
            "00002ad2-0000-1000-8000-00805f9b34fb"
        );
        assert_eq!(
            FTMS_CONTROL_POINT.to_string(),
            "00002ad9-0000-1000-8000-00805f9b34fb"
        );
        assert_eq!(
            CPS_SERVICE.to_string(),
            "00001818-0000-1000-8000-00805f9b34fb"
        );
        assert_eq!(
            CYCLING_POWER_MEASUREMENT.to_string(),
            "00002a63-0000-1000-8000-00805f9b34fb"
        );
        assert_eq!(
            TACX_FEC_SERVICE.to_string(),
            "6e40fec1-b5a3-f393-e0a9-e50e24dcca9e"
        );
        assert_eq!(
            HRS_SERVICE.to_string(),
            "0000180d-0000-1000-8000-00805f9b34fb"
        );
        assert_eq!(
            HEART_RATE_MEASUREMENT.to_string(),
            "00002a37-0000-1000-8000-00805f9b34fb"
        );
    }

    #[test]
    fn parse_indoor_bike_data_full_packet() {
        let flags: u16 = 0x0004 | 0x0010 | 0x0040 | 0x0200 | 0x0800;
        let mut buf = Vec::new();
        buf.extend_from_slice(&flags.to_le_bytes());
        buf.extend_from_slice(&3250u16.to_le_bytes());
        buf.extend_from_slice(&176u16.to_le_bytes());
        buf.extend_from_slice(&[0xE8, 0x03, 0x00]);
        buf.extend_from_slice(&245i16.to_le_bytes());
        buf.push(152u8);
        buf.extend_from_slice(&600u16.to_le_bytes());

        let parsed = parse_indoor_bike_data(&buf).expect("parse ftms");
        assert_eq!(parsed.instantaneous_speed_kmh, Some(32.5));
        assert_eq!(parsed.instantaneous_cadence_rpm, Some(88.0));
        assert_eq!(parsed.total_distance_m, Some(1000));
        assert_eq!(parsed.instantaneous_power_w, Some(245));
        assert_eq!(parsed.heart_rate_bpm, Some(152));
        assert_eq!(parsed.elapsed_time_sec, Some(600));
    }

    #[test]
    fn parse_indoor_bike_data_bit0_set_omits_instantaneous_speed() {
        let flags: u16 = 0x0001 | 0x0040;
        let mut buf = Vec::new();
        buf.extend_from_slice(&flags.to_le_bytes());
        buf.extend_from_slice(&180i16.to_le_bytes());

        let parsed = parse_indoor_bike_data(&buf).expect("parse without speed");
        assert_eq!(parsed.instantaneous_speed_kmh, None);
        assert_eq!(parsed.instantaneous_power_w, Some(180));
    }

    #[test]
    fn encode_simulation_parameters_matches_spec() {
        let pkt = encode_indoor_bike_simulation(1.25, -4.5, 0.004, 0.51);
        assert_eq!(pkt.len(), 7);
        assert_eq!(pkt[0], 0x11);
        assert_eq!(i16::from_le_bytes([pkt[1], pkt[2]]), 1250);
        assert_eq!(i16::from_le_bytes([pkt[3], pkt[4]]), -450);
        assert_eq!(pkt[5], 40);
        assert_eq!(pkt[6], 51);
    }

    #[test]
    fn encode_control_opcodes() {
        assert_eq!(encode_request_control(), vec![0x00]);
        assert_eq!(encode_reset(), vec![0x01]);
        assert_eq!(encode_start_resume(), vec![0x07]);
        assert_eq!(encode_stop_pause(false), vec![0x08, 0x01]);
        assert_eq!(encode_stop_pause(true), vec![0x08, 0x02]);
    }

    #[test]
    fn encode_set_target_power_clamps_and_encodes_le() {
        assert_eq!(encode_set_target_power(250), vec![0x05, 0xFA, 0x00]);
        assert_eq!(encode_set_target_power(-50), vec![0x05, 0x00, 0x00]);
        assert_eq!(encode_set_target_power(2500), vec![0x05, 0xD0, 0x07]);
        assert_eq!(encode_set_target_power(0), vec![0x05, 0x00, 0x00]);
    }

    #[test]
    fn parse_hrs_8bit_and_16bit() {
        assert_eq!(
            parse_heart_rate_measurement(&[0x00, 142]).expect("8bit"),
            142
        );
        assert_eq!(
            parse_heart_rate_measurement(&[0x01, 0x10, 0x01]).expect("16bit"),
            272
        );
        assert!(parse_heart_rate_measurement(&[]).is_err());
        assert!(parse_heart_rate_measurement(&[0x01, 0x10]).is_err());
    }

    #[test]
    fn parse_cycling_power_measurement_decodes_watts_and_rejects_short_packets() {
        assert_eq!(
            parse_cycling_power_measurement(&[0x00, 0x00, 0xFA, 0x00]).expect("250W"),
            250
        );
        assert_eq!(
            parse_cycling_power_measurement(&[0x2C, 0x00, 0x00, 0x00, 0x01, 0x02]).expect("0W"),
            0
        );
        assert_eq!(
            parse_cycling_power_measurement(&[0x00, 0x00, 0xF6, 0xFF]).expect("-10W"),
            -10
        );
        assert!(parse_cycling_power_measurement(&[]).is_err());
        assert!(parse_cycling_power_measurement(&[0x00, 0x00, 0x10]).is_err());
    }
}
