//! The switch-off time of a controller that has the extra function for it, see
//! [`SWITCH_OFF`](crate::update::modules::SWITCH_OFF) (no I/O).
//!
//! It is a record of 8 bytes in a flash sector of its own, 0x78000, which 8BitDo's firmware does not use: "OFF1", the
//! limit in steps of 100 ms, and the limit with all bits inverted. Without a valid record it is 15 minutes, as in the
//! original. The stock macro commands erase and write it: bank 3, slot 6 is that address.
//!
//! The firmware checks no address, and next to this one are the pairings and the controller's own address. So the packets
//! are constants, and only the limit is filled in; the builders for macros still refuse this slot.
//! **[V code]**, run in an emulator. Of all this only the checksum of the sector was asked for on a controller.

use crate::commands::{Ack, Request};
use crate::crc16_modbus;
use crate::firmware::from_report;
use crate::frame::REPORT_LEN;

/// So much of the sector is read and written.
const LEN: usize = 32;
const SECTOR_LEN: usize = 0x1000;
/// Of the data in a packet.
const DATA: usize = 18;

/// `05`: the first bytes of the sector.
const READ: [u8; DATA] = [0x81, 0x05, 0x05, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x80, 0x07, 0x00];
/// `c3`: the checksums of the whole sector.
const SECTOR: [u8; 30] = [
    0x81, 0x05, 0xC3, 0, 0, 0, 0x0C, 0, 0xCA, 0x17, 0, 0, 0, 0, 0, 0, 0, 0, // data: offset and length
    0x00, 0x60, 0x04, 0x00, 0x00, 0x10, 0, 0, 0, 0, 0, 0,
];
/// `04 01`: the sector.
const ERASE: [u8; DATA] = [0x81, 0x04, 0x04, 0x01, 0x06, 0x03, 0x00, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
/// `03 01`: the first bytes of the sector, without their CRC (8 and 9) and themselves.
const WRITE: [u8; DATA] = [0x81, 0x04, 0x03, 0x01, 0x06, 0x03, 0x20, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0];

/// A switch-off time that can be stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwitchOff(u16);

impl SwitchOff {
    pub const MAX_MINUTES: u16 = 109;
    /// The counter of the firmware has 16 bits, so it is never above this.
    pub const NEVER: SwitchOff = SwitchOff(u16::MAX);

    /// 1 to [`Self::MAX_MINUTES`].
    pub fn after(minutes: u16) -> Option<SwitchOff> {
        (1..=Self::MAX_MINUTES).contains(&minutes).then(|| SwitchOff(minutes * 600 - 1))
    }
    /// `None`: never.
    pub fn minutes(self) -> Option<u16> {
        (self != Self::NEVER).then(|| (self.0 + 1) / 600)
    }

    fn bytes(self) -> [u8; LEN] {
        let mut b = [0xFF; LEN];
        b[..4].copy_from_slice(b"OFF1");
        b[4..6].copy_from_slice(&self.0.to_le_bytes());
        b[6..8].copy_from_slice(&(!self.0).to_le_bytes());
        b
    }
}

/// What the sector holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stored {
    /// Nothing: the standard, 15 minutes.
    Nothing,
    Time(SwitchOff),
    /// Neither: not from us, or a write that broke off.
    Other,
}

impl Stored {
    /// From what [`read`] gave.
    pub fn parse(data: &[u8]) -> Stored {
        let all = (1..=SwitchOff::MAX_MINUTES).filter_map(SwitchOff::after).chain([SwitchOff::NEVER]);
        match data {
            d if d == [0xFF; LEN] => Stored::Nothing,
            d => all.into_iter().find(|t| t.bytes() == d).map_or(Stored::Other, Stored::Time),
        }
    }

    /// The checksums of the sector if it has this and nothing else. `None` for [`Stored::Other`].
    pub fn sector_sums(self) -> Option<(u16, u32)> {
        let mut sector = [0xFF; SECTOR_LEN];
        match self {
            Stored::Nothing => {}
            Stored::Time(t) => sector[..LEN].copy_from_slice(&t.bytes()),
            Stored::Other => return None,
        }
        Some((crc16_modbus(&sector), sector.iter().map(|&b| u32::from(b)).sum()))
    }
}

fn report(start: &[u8]) -> [u8; REPORT_LEN] {
    let mut r = [0; REPORT_LEN];
    r[..start.len()].copy_from_slice(start);
    r
}

/// Channel 5 is the attached device. Over the dongle that is the dongle, whose own flash has nothing to do with this;
/// the controller behind it is channel 6.
fn reading(start: &[u8], over_dongle: bool) -> Request {
    let mut r = report(start);
    r[1] = if over_dongle { 0x06 } else { 0x05 };
    from_report(r)
}

/// For [`Stored::parse`], with [`crate::firmware::parse_read`].
pub fn read(over_dongle: bool) -> Request {
    reading(&READ, over_dongle)
}

/// For [`Stored::sector_sums`], with [`crate::firmware::parse_checksum`].
pub fn checksum(over_dongle: bool) -> Request {
    reading(&SECTOR, over_dongle)
}

/// Erases the sector. This one and [`write`] reach the controller over the cable and over the dongle.
pub fn erase() -> Request {
    Request::new(report(&ERASE), Ack::Controller { cmd: 0x04, sub: 0x01 }).slow()
}

/// Writes `time` into the erased sector.
pub fn write(time: SwitchOff) -> Request {
    let (mut r, data) = (report(&WRITE), time.bytes());
    r[8..10].copy_from_slice(&crc16_modbus(&data).to_le_bytes());
    r[DATA..DATA + LEN].copy_from_slice(&data);
    Request::new(r, Ack::Controller { cmd: 0x03, sub: 0x01 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::macro_erase;
    use crate::firmware::parse_read;
    use crate::profile::GamepadMode;

    fn all() -> impl Iterator<Item = SwitchOff> {
        (1..=109).map(|m| SwitchOff::after(m).unwrap()).chain([SwitchOff::NEVER])
    }

    fn assert_packet(r: Request, start: &str, fill: usize) {
        let hex: Vec<u8> = start.split(' ').map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        let mut want = [0u8; REPORT_LEN];
        want[..hex.len()].copy_from_slice(&hex);
        want[hex.len()..hex.len() + fill].fill(0xFF);
        assert_eq!(r.report, want, "{start}");
    }

    /// The packets that ran through the firmware's own code in the emulator. Another slot erases the pairings (5) or
    /// the controller's own address (7), another bank a macro.
    #[test]
    fn the_packets_are_the_tested_ones() {
        assert_packet(read(false), "81 05 05 00 00 00 20 00 00 00 00 00 00 00 00 80 07 00", 0);
        assert_packet(read(true), "81 06 05 00 00 00 20 00 00 00 00 00 00 00 00 80 07 00", 0);
        let sector = "C3 00 00 00 0C 00 CA 17 00 00 00 00 00 00 00 00 00 60 04 00 00 10 00 00 00 00 00 00";
        assert_packet(checksum(false), &format!("81 05 {sector}"), 0);
        assert_packet(checksum(true), &format!("81 06 {sector}"), 0);
        assert_packet(erase(), "81 04 04 01 06 03 00 10 00 00 00 00 00 00 00 00 00 00", 0);
        let write = |time, crc: &str, limit: &str| {
            let start = format!("81 04 03 01 06 03 20 00 {crc} 20 00 00 00 00 00 00 00 4F 46 46 31 {limit}");
            assert_packet(super::write(time), &start, 24);
        };
        write(SwitchOff::after(1).unwrap(), "47 4E", "57 02 A8 FD");
        write(SwitchOff::after(60).unwrap(), "5D 23", "9F 8C 60 73");
        write(SwitchOff::NEVER, "6A 4B", "FF FF 00 00");
    }

    /// Nothing but the limit and its CRC differs between any two writes.
    #[test]
    fn only_the_limit_can_be_chosen() {
        let first = write(SwitchOff::NEVER).report;
        for t in all() {
            let r = write(t).report;
            let same = |range: std::ops::Range<usize>| r[range.clone()] == first[range];
            assert!(same(0..8) && same(10..22) && same(26..64), "{t:?}");
        }
        assert!(macro_erase(GamepadMode::Windows, 6, 0).is_err(), "not with the builders for macros");
    }

    /// Below 1 minute the controller would hardly stay on, and 110 minutes do not fit into the counter.
    #[test]
    fn only_full_minutes_in_the_range_exist() {
        assert!([0, 110, u16::MAX].iter().all(|m| SwitchOff::after(*m).is_none()));
        assert!((1..=109).all(|m| SwitchOff::after(m).unwrap().minutes() == Some(m)));
        assert_eq!(SwitchOff::NEVER.minutes(), None);
        assert_eq!((SwitchOff::after(1).unwrap().0, SwitchOff::after(109).unwrap().0), (599, 65399));
    }

    /// What is taken for ours is erased, so everything else has to be told apart: one other bit is enough.
    #[test]
    fn only_a_whole_record_is_ours() {
        assert_eq!(Stored::parse(&[0xFF; LEN]), Stored::Nothing);
        for t in all() {
            assert_eq!(Stored::parse(&t.bytes()), Stored::Time(t));
        }
        for start in [[0xFF; LEN], SwitchOff::NEVER.bytes(), SwitchOff::after(30).unwrap().bytes()] {
            for bit in 0..LEN * 8 {
                let mut b = start;
                b[bit / 8] ^= 1 << (bit % 8);
                assert_eq!(Stored::parse(&b), Stored::Other, "bit {bit}");
            }
        }
        for short in [&[][..], &[0xFF; 8], &SwitchOff::NEVER.bytes()[..8]] {
            assert_eq!(Stored::parse(short), Stored::Other);
        }
    }

    /// The empty sector gave these on a controller.
    #[test]
    fn the_checksums_of_the_sector() {
        assert_eq!(Stored::Nothing.sector_sums(), Some((0xBFFE, 0xFF000)));
        assert_eq!(Stored::Other.sector_sums(), None);
        assert_ne!(Stored::Time(SwitchOff::NEVER).sector_sums(), Stored::Nothing.sector_sums());
    }

    /// A late reply about another place must not be taken for this one.
    #[test]
    fn a_reply_to_another_read_does_not_count() {
        let r = read(true);
        let mut reply = [0u8; REPORT_LEN];
        reply[..6].copy_from_slice(&[2, 5, 0, 0, 5, 0]);
        reply[6..DATA].copy_from_slice(&r.report[6..DATA]);
        assert!(r.ack.matches(&reply) && parse_read(&reply).is_some_and(|d| d.len() == LEN));
        reply[16] = 0;
        assert!(!r.ack.matches(&reply));
    }
}
