//! Where the extra functions of the controller (see [`modules`]) keep their settings, and the packets for it (no I/O).
//!
//! All are in one flash sector, 0x78000, which 8BitDo's firmware does not use: 32 bytes for each function, with a record
//! at their start and 0xFF behind it. A function without a valid record does what the original does. The stock macro
//! commands erase and write the sector: bank 3, slot 6 is that address. A record cannot be written over another one, and
//! an erase takes those of all functions.
//!
//! The firmware checks no address, and next to this one are the pairings and the controller's own address. So the packets
//! are constants, and only the function and its record are filled in; the builders for macros still refuse this slot.
//! **[V]**, for the reading, the erase and the writes on one controller, over the cable and over the dongle.

use crate::commands::{Ack, Request};
use crate::crc16_modbus;
use crate::firmware::from_report;
use crate::frame::REPORT_LEN;
use crate::home_led::HomeLed;
use crate::rings::Rings;
use crate::switch_off::SwitchOff;
use crate::update::modules::{self, Module};

/// So much is read and written for each function.
pub(crate) const RECORD_LEN: usize = 32;
const SECTOR_LEN: usize = 0x1000;
/// Of the data in a packet.
const DATA: usize = 18;
/// Of the low byte of the address in a packet that reads or writes a record.
const PLACE: usize = 14;

/// `05`: a record.
const READ: [u8; DATA] = [0x81, 0x05, 0x05, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x80, 0x07, 0x00];
/// `c3`: the checksums of the whole sector.
const SECTOR: [u8; 30] = [
    0x81, 0x05, 0xC3, 0, 0, 0, 0x0C, 0, 0xCA, 0x17, 0, 0, 0, 0, 0, 0, 0, 0, // data: offset and length
    0x00, 0x60, 0x04, 0x00, 0x00, 0x10, 0, 0, 0, 0, 0, 0,
];
/// `04 01`: the sector.
const ERASE: [u8; DATA] = [0x81, 0x04, 0x04, 0x01, 0x06, 0x03, 0x00, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
/// `03 01`: a record, without its CRC (8 and 9) and itself.
const WRITE: [u8; DATA] = [0x81, 0x04, 0x03, 0x01, 0x06, 0x03, 0x20, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0];

/// A record with one number, which is there a second time with all bits inverted.
pub(crate) fn word_record(marker: &[u8; 4], value: u16) -> [u8; RECORD_LEN] {
    let mut b = [0xFF; RECORD_LEN];
    b[..4].copy_from_slice(marker);
    b[4..6].copy_from_slice(&value.to_le_bytes());
    b[6..8].copy_from_slice(&(!value).to_le_bytes());
    b
}

/// The setting of one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    SwitchOff(SwitchOff),
    HomeLed(HomeLed),
    Rings(Rings),
}

impl Setting {
    /// The function that it is for.
    pub fn module(self) -> &'static Module {
        match self {
            Setting::SwitchOff(_) => &modules::SWITCH_OFF,
            Setting::HomeLed(_) => &modules::HOME_LED,
            Setting::Rings(_) => &modules::RINGS,
        }
    }

    fn record(self) -> [u8; RECORD_LEN] {
        match self {
            Setting::SwitchOff(v) => v.record(),
            Setting::HomeLed(v) => v.record(),
            Setting::Rings(v) => v.record(),
        }
    }
}

/// What the place of one function holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stored {
    /// Nothing: the function does what the original does.
    Nothing,
    Value(Setting),
    /// Neither: not from us, or a write that broke off.
    Other,
}

impl Stored {
    /// From what [`read`] gave for `m`. The record of another function does not count.
    pub fn parse(m: &Module, data: &[u8]) -> Stored {
        if data == [0xFF; RECORD_LEN] {
            return Stored::Nothing;
        }
        let mut words = SwitchOff::all().map(Setting::SwitchOff).chain(HomeLed::all().map(Setting::HomeLed));
        let found = words.find(|s| s.record() == data).or_else(|| Rings::parse(data).map(Setting::Rings));
        found.filter(|s| s.module() == m).map_or(Stored::Other, Stored::Value)
    }
}

/// What the places of all functions hold, in the order of [`modules::ALL`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sector(pub [Stored; modules::ALL.len()]);

impl Sector {
    pub const EMPTY: Sector = Sector([Stored::Nothing; modules::ALL.len()]);

    pub fn of(&self, m: &Module) -> Stored {
        modules::ALL.iter().zip(self.0).find(|(a, _)| **a == m).map_or(Stored::Other, |(_, s)| s)
    }

    /// The same with another content for `m`.
    pub fn with(mut self, m: &Module, stored: Stored) -> Sector {
        for (a, s) in modules::ALL.iter().zip(&mut self.0) {
            if *a == m {
                *s = stored;
            }
        }
        self
    }

    /// Without what is not ours.
    pub fn only_ours(self) -> Sector {
        Sector(self.0.map(|s| if s == Stored::Other { Stored::Nothing } else { s }))
    }

    pub fn settings(self) -> impl Iterator<Item = Setting> {
        self.0.into_iter().filter_map(|s| match s {
            Stored::Value(v) => Some(v),
            _ => None,
        })
    }

    /// The checksums of the whole sector if it has this and nothing else. `None` if there is something in it that is not ours.
    pub fn sums(self) -> Option<(u16, u32)> {
        let mut sector = [0xFF; SECTOR_LEN];
        for setting in self.settings() {
            let at = usize::from(setting.module().slot());
            sector[at..at + RECORD_LEN].copy_from_slice(&setting.record());
        }
        let sum = sector.iter().map(|&b| u32::from(b)).sum();
        (!self.0.contains(&Stored::Other)).then(|| (crc16_modbus(&sector), sum))
    }
}

fn report(start: &[u8]) -> [u8; REPORT_LEN] {
    let mut r = [0; REPORT_LEN];
    r[..start.len()].copy_from_slice(start);
    r
}

/// Channel 5 is the attached device. Over the dongle that is the dongle, whose own flash has nothing to do with this;
/// the controller behind it is channel 6.
fn reading(mut r: [u8; REPORT_LEN], over_dongle: bool) -> Request {
    r[1] = if over_dongle { 0x06 } else { 0x05 };
    from_report(r)
}

/// For [`Stored::parse`], with [`crate::firmware::parse_read`].
pub fn read(m: &Module, over_dongle: bool) -> Request {
    let mut r = report(&READ);
    r[PLACE] = m.slot();
    reading(r, over_dongle)
}

/// For [`Sector::sums`], with [`crate::firmware::parse_checksum`].
pub fn checksum(over_dongle: bool) -> Request {
    reading(report(&SECTOR), over_dongle)
}

/// Erases the settings of all functions. This one and [`write`] reach the controller over the cable and over the dongle.
pub fn erase() -> Request {
    Request::new(report(&ERASE), Ack::Controller { cmd: 0x04, sub: 0x01 }).slow()
}

/// Writes `setting` into its place, which has to be erased.
pub fn write(setting: Setting) -> Request {
    let (mut r, data) = (report(&WRITE), setting.record());
    r[8..10].copy_from_slice(&crc16_modbus(&data).to_le_bytes());
    r[PLACE] = setting.module().slot();
    r[DATA..DATA + RECORD_LEN].copy_from_slice(&data);
    Request::new(r, Ack::Controller { cmd: 0x03, sub: 0x01 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::macro_erase;
    use crate::firmware::parse_read;
    use crate::profile::GamepadMode;
    use crate::rings::Kind;
    use modules::{ALL, HOME_LED, RINGS, SWITCH_OFF};

    fn all() -> impl Iterator<Item = Setting> {
        let rings = Kind::ALL.map(|k| Setting::Rings(Rings::standard(k)));
        SwitchOff::all().map(Setting::SwitchOff).chain(HomeLed::all().map(Setting::HomeLed)).chain(rings)
    }

    fn minutes(m: u16) -> Setting {
        Setting::SwitchOff(SwitchOff::after(m).unwrap())
    }
    fn percent(p: u8) -> Setting {
        Setting::HomeLed(HomeLed::new(p).unwrap())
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
        for (m, place) in [(&SWITCH_OFF, "00"), (&HOME_LED, "20"), (&RINGS, "E0")] {
            let rest = format!("05 00 00 00 20 00 00 00 00 00 00 00 {place} 80 07 00");
            assert_packet(read(m, false), &format!("81 05 {rest}"), 0);
            assert_packet(read(m, true), &format!("81 06 {rest}"), 0);
        }
        let sector = "C3 00 00 00 0C 00 CA 17 00 00 00 00 00 00 00 00 00 60 04 00 00 10 00 00 00 00 00 00";
        assert_packet(checksum(false), &format!("81 05 {sector}"), 0);
        assert_packet(checksum(true), &format!("81 06 {sector}"), 0);
        assert_packet(erase(), "81 04 04 01 06 03 00 10 00 00 00 00 00 00 00 00 00 00", 0);
        let write = |s, crc: &str, place: &str, record: &str| {
            let start = format!("81 04 03 01 06 03 20 00 {crc} 20 00 00 00 {place} 00 00 00 {record}");
            assert_packet(super::write(s), &start, 50 - start.split(' ').count());
        };
        write(minutes(1), "47 4E", "00", "4F 46 46 31 57 02 A8 FD");
        write(minutes(60), "5D 23", "00", "4F 46 46 31 9F 8C 60 73");
        write(Setting::SwitchOff(SwitchOff::NEVER), "6A 4B", "00", "4F 46 46 31 FF FF 00 00");
        write(percent(10), "5C D8", "20", "48 4F 4D 45 C8 00 37 FF");
        let comet = "52 4E 47 31 02 33 FF 00 60 FF 00 00 00 10 5C FD";
        write(Setting::Rings(Rings::standard(Kind::Comet)), "3F 52", "E0", comet);
    }

    /// Nothing but the place, the record and its CRC differs between any two writes, and there are only these places.
    #[test]
    fn only_the_function_and_its_value_can_be_chosen() {
        let first = write(minutes(1)).report;
        for s in all() {
            let r = write(s).report;
            let same = |range: std::ops::Range<usize>| r[range.clone()] == first[range];
            assert!(same(0..8) && same(10..14) && same(15..18) && same(34..64), "{s:?}");
            assert_eq!(r[14], [0x00, 0x20, 0xE0][ALL.iter().position(|m| *m == s.module()).unwrap()]);
        }
        assert!(macro_erase(GamepadMode::Windows, 6, 0).is_err(), "not with the builders for macros");
    }

    /// What is taken for ours is erased, so everything else has to be told apart: one other bit is enough.
    #[test]
    fn only_a_whole_record_in_its_own_place_is_ours() {
        for m in ALL {
            assert_eq!(Stored::parse(m, &[0xFF; RECORD_LEN]), Stored::Nothing);
            for s in all() {
                let want = if s.module() == m { Stored::Value(s) } else { Stored::Other };
                assert_eq!(Stored::parse(m, &s.record()), want);
            }
            let own = all().filter(|s| s.module() == m).step_by(37).map(Setting::record);
            for start in own.chain([[0xFF; RECORD_LEN]]) {
                for bit in 0..RECORD_LEN * 8 {
                    let mut b = start;
                    b[bit / 8] ^= 1 << (bit % 8);
                    assert_eq!(Stored::parse(m, &b), Stored::Other, "{}: bit {bit}", m.name);
                }
            }
            for short in [&[][..], &[0xFF; 8], &minutes(1).record()[..8]] {
                assert_eq!(Stored::parse(m, short), Stored::Other);
            }
        }
        // The sum of a ring record is right in these, but the function would not show them, or not know them.
        for (at, v) in [(4, 0), (4, 6), (7, 1)] {
            let mut b = Rings::standard(Kind::Rainbow).record();
            b[at] = v;
            let sum: u16 = b[4..14].iter().map(|&b| u16::from(b)).sum();
            b[14..16].copy_from_slice(&(!sum).to_le_bytes());
            assert_eq!(Stored::parse(&RINGS, &b), Stored::Other, "{at}: {v}");
        }
    }

    /// The empty sector gave these on a controller. Each record has its part in them, and in its own place.
    #[test]
    fn the_checksums_of_the_sector() {
        assert_eq!(Sector::EMPTY.sums(), Some((0xBFFE, 0xFF000)));
        let mut sector = Sector::EMPTY;
        let mut seen = vec![sector.sums()];
        for s in [minutes(30), percent(40), Setting::Rings(Rings::standard(Kind::Battery))] {
            assert_eq!(sector.of(s.module()), Stored::Nothing);
            sector = sector.with(s.module(), Stored::Value(s));
            assert_eq!(sector.of(s.module()), Stored::Value(s));
            assert!(!seen.contains(&sector.sums()));
            seen.push(sector.sums());
        }
        assert_eq!(sector.settings().count(), 3);
        let bad = sector.with(&HOME_LED, Stored::Other);
        assert_eq!(bad.sums(), None);
        assert_eq!(bad.only_ours(), sector.with(&HOME_LED, Stored::Nothing));
    }

    /// A late reply about another place must not be taken for this one.
    #[test]
    fn a_reply_to_another_read_does_not_count() {
        for (i, m) in ALL.iter().enumerate() {
            let r = read(m, true);
            let mut reply = [0u8; REPORT_LEN];
            reply[..6].copy_from_slice(&[2, 5, 0, 0, 5, 0]);
            reply[6..DATA].copy_from_slice(&r.report[6..DATA]);
            assert!(r.ack.matches(&reply) && parse_read(&reply).is_some_and(|d| d.len() == RECORD_LEN));
            assert!(ALL[..i].iter().all(|other| !read(other, true).ack.matches(&reply)));
            reply[16] = 0;
            assert!(!r.ack.matches(&reply));
        }
    }
}
