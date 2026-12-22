//! One module per device model. A model says which hidraw node is its config channel, how to
//! ask for the battery and how to read the answer; the daemon core is model-agnostic.

use crate::hidraw::HidrawInfo;
use crate::state::Connection;
use eightbitdo_proto::{commands, ultimate2};

/// One decoded battery/status answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// Raw (unsmoothed) percent.
    pub percent: u8,
    pub firmware: String,
    pub colour: u8,
}

pub trait Model: Sync {
    /// Key used in the socket protocol (`"ultimate2"`).
    fn key(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// Is this hidraw node the model's vendor config channel?
    fn matches(&self, info: &HidrawInfo) -> bool;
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

pub fn find(info: &HidrawInfo) -> Option<&'static dyn Model> {
    all().iter().copied().find(|m| m.matches(info))
}

pub struct Ultimate2;

impl Model for Ultimate2 {
    fn key(&self) -> &'static str {
        "ultimate2"
    }
    fn name(&self) -> &'static str {
        "8BitDo Ultimate 2 Wireless"
    }
    fn matches(&self, i: &HidrawInfo) -> bool {
        // Interface 2 of 2dc8:310b: report descriptor starts 06 7a ff (usage page 0xFF7A).
        i.bus == 3 && i.vid == ultimate2::VID && i.pid == ultimate2::PID_CONFIG && i.rdesc_head == [0x06, 0x7a, 0xff]
    }
    fn battery_request(&self) -> Vec<u8> {
        ultimate2::status_request().to_vec()
    }
    fn parse_battery(&self, report: &[u8]) -> Option<Reading> {
        let s = ultimate2::parse_status(report)?;
        Some(Reading { percent: s.battery_percent, firmware: s.firmware_string(), colour: s.colour })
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

    fn info(pid: u16, head: [u8; 3]) -> HidrawInfo {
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

    /// Only the config interface may be written to: the XInput/keyboard interfaces and the
    /// idle dongle (6013, no replies) must not match.
    #[test]
    fn matches_only_the_config_interface() {
        assert!(Ultimate2.matches(&info(0x310b, [0x06, 0x7a, 0xff])));
        assert!(!Ultimate2.matches(&info(0x310b, [0x05, 0x01, 0x09])));
        assert!(!Ultimate2.matches(&info(0x6013, [0x06, 0xa0, 0xff])));
    }

    /// Our own virtual battery device (bus 6) must never be taken for a controller.
    #[test]
    fn ignores_virtual_devices() {
        let mut i = info(0x310b, [0x06, 0x7a, 0xff]);
        i.bus = 6;
        assert!(!Ultimate2.matches(&i));
    }
}
