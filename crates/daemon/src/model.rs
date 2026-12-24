//! One module per device model. A model says which hidraw node is its config channel, how to
//! ask for the battery and how to read the answer; the daemon core is model-agnostic.

use crate::hidraw::HidrawInfo;
use crate::state::{Connection, Mode};
use eightbitdo_proto::{commands, dinput, ultimate2};

/// One decoded battery/status answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// Raw (unsmoothed) percent.
    pub percent: u8,
    pub firmware: String,
    pub beta: bool,
    pub colour: u8,
}

pub trait Model: Sync {
    /// Key used in the socket protocol (`"ultimate2"`).
    fn key(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// The controller's mode if this hidraw node is the one to use: the vendor config channel in X-input
    /// mode, the gamepad itself in D-input mode, which is only read.
    fn mode(&self, info: &HidrawInfo) -> Option<Mode>;
    /// The read-only battery request.
    fn battery_request(&self) -> Vec<u8>;
    fn parse_battery(&self, report: &[u8]) -> Option<Reading>;
    /// USB product id of the virtual battery device (distinct from the real ones).
    fn virtual_product_id(&self) -> u16;
    /// Read-only request telling dongle from cable.
    fn connection_request(&self) -> Vec<u8>;
    fn parse_connection(&self, report: &[u8]) -> Option<Connection>;
}

pub fn all() -> &'static [&'static dyn Model] {
    &[&Ultimate2]
}

pub fn find(info: &HidrawInfo) -> Option<(&'static dyn Model, Mode)> {
    all().iter().find_map(|m| Some((*m, m.mode(info)?)))
}

pub struct Ultimate2;

impl Model for Ultimate2 {
    fn key(&self) -> &'static str {
        "ultimate2"
    }
    fn name(&self) -> &'static str {
        "8BitDo Ultimate 2 Wireless"
    }
    fn mode(&self, i: &HidrawInfo) -> Option<Mode> {
        if (i.bus, i.vid) != (3, ultimate2::VID) {
            return None;
        }
        match i.pid {
            // The vendor config interface (2 of 3): its report descriptor starts with usage page 0xFF7A.
            ultimate2::PID_CONFIG if i.rdesc_head.starts_with(&[0x06, 0x7a, 0xff]) => Some(Mode::Xinput),
            // The only interface there.
            ultimate2::PID_DINPUT if i.rdesc_head == dinput::DESCRIPTOR_HEAD => Some(Mode::Dinput),
            _ => None,
        }
    }
    fn battery_request(&self) -> Vec<u8> {
        ultimate2::status_request().to_vec()
    }
    fn parse_battery(&self, report: &[u8]) -> Option<Reading> {
        let s = ultimate2::parse_status(report)?;
        Some(Reading { percent: s.battery_percent, firmware: s.firmware_string(), beta: s.beta, colour: s.colour })
    }
    fn virtual_product_id(&self) -> u16 {
        0xbd01
    }
    fn connection_request(&self) -> Vec<u8> {
        commands::attached_pid().report.to_vec()
    }
    fn parse_connection(&self, report: &[u8]) -> Option<Connection> {
        Some(connection_from_pid(commands::parse_attached_pid(report)?))
    }
}

/// `81 05 08` names the directly attached device: the dongle (6013) or the controller itself
/// on the cable (6012).
fn connection_from_pid(pid: u16) -> Connection {
    match pid {
        0x6013 => Connection::Dongle,
        0x6012 => Connection::Cable,
        _ => Connection::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn info(pid: u16, head: [u8; 8]) -> HidrawInfo {
        HidrawInfo {
            node: PathBuf::from("/dev/hidraw0"),
            sysdev: PathBuf::new(),
            bus: 3,
            vid: 0x2dc8,
            pid,
            uniq: String::new(),
            rdesc_head: head,
        }
    }

    const CONFIG: [u8; 8] = [0x06, 0x7a, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x85];

    /// Only the config interface may be written to: the XInput/keyboard interfaces and the
    /// idle dongle (6013, no replies) must not match.
    #[test]
    fn matches_only_the_config_interface() {
        assert_eq!(Ultimate2.mode(&info(0x310b, CONFIG)), Some(Mode::Xinput));
        assert_eq!(Ultimate2.mode(&info(0x310b, dinput::DESCRIPTOR_HEAD)), None);
        assert_eq!(Ultimate2.mode(&info(0x6013, [0x06, 0xa0, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x85])), None);
    }

    /// Switched on in D-input mode the dongle is a gamepad with this descriptor (seen on a controller).
    /// Anything else with its id is left alone, also over Bluetooth, which nobody has tried.
    #[test]
    fn a_dinput_dongle_is_found_by_its_gamepad_descriptor() {
        let mut i = info(0x6012, dinput::DESCRIPTOR_HEAD);
        assert_eq!(Ultimate2.mode(&i), Some(Mode::Dinput));
        i.bus = 5;
        assert_eq!(Ultimate2.mode(&i), None);
        assert_eq!(Ultimate2.mode(&info(0x6012, CONFIG)), None);
        assert_eq!(Ultimate2.mode(&info(0x6012, [0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 0x01])), None);
    }

    /// Switch mode makes the dongle a Switch Pro Controller (057e:2009): out of scope, never matched,
    /// not even with a look-alike descriptor.
    #[test]
    fn never_matches_a_switch_mode_dongle() {
        let mut i = info(0x2009, CONFIG);
        i.vid = 0x057e;
        assert_eq!(Ultimate2.mode(&i), None);
        i.vid = 0x2dc8;
        assert_eq!(Ultimate2.mode(&i), None);
    }

    /// Our own virtual battery device (bus 6) must never be taken for a controller.
    #[test]
    fn ignores_virtual_devices() {
        let mut i = info(0x310b, CONFIG);
        i.bus = 6;
        assert_eq!(Ultimate2.mode(&i), None);
    }
}
