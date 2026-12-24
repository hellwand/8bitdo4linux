//! Ultimate 2 Wireless: the battery/status query (`21 01`) and its reply.

use crate::frame::{CH_CONTROLLER, Header, REPORT_LEN, build_out, is_reply};
use serde::Serialize;

/// USB IDs: dongle with a linked controller in X-input mode and controller on cable share this PID.
pub const VID: u16 = 0x2dc8;
pub const PID_CONFIG: u16 = 0x310b;
/// Dongle with a controller switched on in D-input mode: a gamepad and nothing else, so no vendor commands
/// (see [`crate::dinput`]). `05 08` also reports 6012, for the controller on the cable.
pub const PID_DINPUT: u16 = 0x6012;
/// Dongle without a linked controller (no replies).
pub const PID_DONGLE_IDLE: u16 = 0x6013;

/// `81 04 21 01 00 00 06`: controller status through the dongle (read-only).
pub fn status_request() -> [u8; REPORT_LEN] {
    build_out(Header { channel: CH_CONTROLLER, cmd: 0x21, sub: 0x01, len: 6, ..Header::default() }, &[])
}

/// Decoded `21 01` reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Status {
    /// Raw battery value (byte 18); noisy by +-4 between reads, smooth before use.
    pub battery_percent: u8,
    /// Controller firmware, e.g. 110 for V1.10.
    pub firmware: u16,
    /// Byte 21; `false` in all captures. [V code, vendor app]
    pub beta: bool,
    /// Colour variant (byte 23).
    pub colour: u8,
}

impl Status {
    pub fn firmware_string(&self) -> String {
        firmware_string(self.firmware)
    }
}

/// 110 is "1.10".
pub fn firmware_string(version: u16) -> String {
    format!("{}.{:02}", version / 100, version % 100)
}

/// Parses a `21 01` reply; `None` if `report` is some other packet.
pub fn parse_status(report: &[u8]) -> Option<Status> {
    if report.len() < 24 || !is_reply(report, 0x21, 0x01) {
        return None;
    }
    Some(Status {
        battery_percent: report[18],
        firmware: u16::from_le_bytes([report[19], report[20]]),
        beta: report[21] != 0,
        colour: report[23],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shape of a real reply (`02 04 04 00 21 01 06 00 ...`, byte 18 = 61 %, fw 0x6e = V1.10).
    fn reply(battery: u8) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[..8].copy_from_slice(&[0x02, 0x04, 0x04, 0x00, 0x21, 0x01, 0x06, 0x00]);
        r[18] = battery;
        r[19] = 0x6e;
        r[23] = 0x01;
        r
    }

    #[test]
    fn parses_battery_firmware_colour() {
        let s = parse_status(&reply(61)).unwrap();
        assert_eq!((s.battery_percent, s.firmware, s.colour), (61, 110, 1));
        assert_eq!(s.firmware_string(), "1.10");
    }

    /// Other traffic on the channel (e.g. input polls, other command echoes) must not be
    /// mistaken for a battery reading.
    #[test]
    fn ignores_other_packets() {
        let mut r = reply(61);
        r[4] = 0x03;
        assert!(parse_status(&r).is_none());
        assert!(parse_status(&[0x02, 0x04]).is_none());
    }
}
