//! Reading the firmware that runs, to compare it with the vendor's (no I/O).
//!
//! The commands of this channel can also erase, write and install firmware (see [`crate::update`]). The two
//! builders here make only the ones that read, `05` (flash) and `c3` (checksums), and only for the running image
//! (bank A): every address is checked in [`Target::holds`]. Which device is attached tells [`crate::commands::device_info`].
//!
//! The tables hold a CRC-16/MODBUS and a byte sum per 0x1000 bytes of the vendor's images, nothing of the images
//! themselves. The second chip of the controller is part of the image, but what runs on it cannot be read.
//! Labels: **[V code]** from the code of controller 1.09/1.10 and dongle 1.04/1.06, **[V]** also captured. The whole
//! comparison was tried on a controller 1.10 (cable and dongle) and a dongle 1.06.

use crate::commands::{Ack, CH_DONGLE, Request};
use crate::frame::{Header, REPORT_LEN, build_out};
use crate::update::modules::{self, Contents};

/// Channel of the controller behind the dongle. Its replies carry [`CH_DONGLE`]. [V]
const CH_BEHIND_DONGLE: u8 = 0x06;
/// Largest payload of a flash read. [V code]
pub(crate) const READ_MAX: u32 = 46;
/// The firmware counts in steps of this, and leaves out a remainder without a word. [V code]
pub(crate) const CHECKSUM_STEP: u32 = 0x80;
/// It looks at 15 bits of the length only. [V code]
const CHECKSUM_MAX: u32 = 0x7F80;
/// Where the running image starts, on both devices. [V code]
pub(crate) const BANK: u32 = 0x5000;
/// The product id in the image, the same as in [`crate::commands::DeviceInfo::pid`]. [V]
pub const PRODUCT_ID_AT: u32 = BANK + 0x1C;
pub(crate) const BLOCK: u32 = 0x1000;

/// Whose firmware to read, and over which way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The dongle.
    Dongle,
    /// The controller on the cable.
    ControllerOnCable,
    /// The controller behind the dongle.
    ControllerOverDongle,
}

impl Target {
    fn channel(self) -> u8 {
        if self == Target::ControllerOverDongle { CH_BEHIND_DONGLE } else { CH_DONGLE }
    }
    pub fn pid(self) -> u16 {
        if self == Target::Dongle { 0x6013 } else { 0x6012 }
    }
    /// Size of the vendor's image. [V]
    pub(crate) fn image_len(self) -> u32 {
        if self == Target::Dongle { 0x9E00 } else { 0x23800 }
    }
    /// End of the vendor's image in flash. [V]
    fn image_end(self) -> u32 {
        BANK + self.image_len()
    }
    /// End of what may be read: on the controller with the rest of the last block, which is empty
    /// in the original and used by some modified firmware.
    fn end(self) -> u32 {
        if self == Target::Dongle { self.image_end() } else { 0x29000 }
    }
    /// `c3` adds this to its offset, without a check and with a wrap at 32 bits: the bank for updates. [V code]
    pub(crate) fn checksum_base(self) -> u32 {
        if self == Target::Dongle { 0x13000 } else { 0x32000 }
    }
    /// Is all of it in the running image?
    fn holds(self, address: u32, len: u32) -> bool {
        len > 0 && address >= BANK && address.checked_add(len).is_some_and(|end| end <= self.end())
    }
}

pub(crate) fn request(target: Target, header: Header, data: &[u8]) -> Request {
    from_report(build_out(Header { channel: target.channel(), ..header }, data))
}

/// A packet of the channels 5 and 6.
pub(crate) fn from_report(report: [u8; REPORT_LEN]) -> Request {
    // The reply has the command where the request has the (unused) argument; the rest is in the same place.
    let mut header = [report[2]; 14];
    header[1] = 0;
    header[2..].copy_from_slice(&report[6..18]);
    Request::new(report, Ack::Flash { header })
}

/// Without a check of the address.
pub(crate) fn read_request(target: Target, address: u32, len: u32) -> Request {
    request(target, Header { cmd: 0x05, len: len as u16, offset: address, ..Header::default() }, &[])
}

/// `05`: up to 46 bytes of flash at `address`. `None` outside of the running image. [V code]
pub fn read(target: Target, address: u32, len: u32) -> Option<Request> {
    (len <= READ_MAX && target.holds(address, len)).then(|| read_request(target, address, len))
}

/// `c3`: the checksums of `len` bytes at `address`. `None` outside of the running image, and for a length that
/// the firmware would count otherwise. [V, for the running image V code]
pub fn checksum(target: Target, address: u32, len: u32) -> Option<Request> {
    if len > CHECKSUM_MAX || !len.is_multiple_of(CHECKSUM_STEP) || !target.holds(address, len) {
        return None;
    }
    Some(checksum_request(target, address.wrapping_sub(target.checksum_base()), len))
}

/// Without a check of the place. `offset` counts from the bank for updates.
pub(crate) fn checksum_request(target: Target, offset: u32, len: u32) -> Request {
    let mut data = [0u8; 12];
    data[..4].copy_from_slice(&offset.to_le_bytes());
    data[4..8].copy_from_slice(&len.to_le_bytes());
    request(target, Header { cmd: 0xC3, len: data.len() as u16, ..Header::default() }, &data)
}

/// The bytes that `05` read; `None` if the device refused (status) or this is another reply.
pub fn parse_read(reply: &[u8]) -> Option<&[u8]> {
    let len = usize::from(*reply.get(6)?);
    (reply.len() == REPORT_LEN && reply[2..6] == [0, 0, 0x05, 0]).then(|| reply.get(18..18 + len))?
}

/// CRC-16 and byte sum of a `c3` reply; `None` as in [`parse_read`].
pub fn parse_checksum(reply: &[u8]) -> Option<(u16, u32)> {
    (reply.len() == REPORT_LEN && reply[2..6] == [0, 0, 0xC3, 0]).then(|| {
        (u16::from_le_bytes([reply[18], reply[19]]), u32::from_le_bytes([reply[20], reply[21], reply[22], reply[23]]))
    })
}

/// A part of the running image and what [`parse_checksum`] gives for the original.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub address: u32,
    pub len: u32,
    pub sums: (u16, u32),
}

/// All blocks of the vendor's image of `version` (110 = 1.10), `None` for a version we have no values of.
pub fn original(target: Target, version: u16) -> Option<Vec<Block>> {
    let sums: &[(u16, u32)] = match (target.pid(), version) {
        (0x6012, 109) => &CONTROLLER_1_09,
        (0x6012, 110) => &CONTROLLER_1_10,
        (0x6013, 104) => &DONGLE_1_04,
        (0x6013, 106) => &DONGLE_1_06,
        _ => return None,
    };
    let end = target.image_end();
    let block = |(address, &sums)| Block { address, len: BLOCK.min(end - address), sums };
    let mut blocks: Vec<Block> = (BANK..end).step_by(BLOCK as usize).zip(sums).map(block).collect();
    if target.end() > end {
        blocks.push(Block { address: end, len: target.end() - end, sums: EMPTY_REST });
    }
    Some(blocks)
}

/// A firmware that we know by its checksums: 8BitDo's, or 8BitDo's with extra functions of this project in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    pub has: Contents,
    pub blocks: Vec<Block>,
}

/// All that we know of `version`, the original first. Empty for a version we have no values of.
pub fn builds(target: Target, version: u16) -> Vec<Build> {
    let Some(blocks) = original(target, version) else { return Vec::new() };
    let ours = target != Target::Dongle && version == modules::VERSION;
    let older = modules::OLDER_BUILDS.iter().map(|p| (p, true));
    let with = modules::BUILDS.iter().map(|p| (p, false)).chain(older).filter(|_| ours).map(|(p, older)| {
        let sums = |b: &Block| p.blocks.iter().find(|(at, _)| *at == b.address).map_or(b.sums, |(_, sums)| *sums);
        Build {
            has: Contents { functions: p.functions, older },
            blocks: blocks.iter().map(|b| Block { sums: sums(b), ..*b }).collect(),
        }
    });
    let with: Vec<_> = with.collect();
    [vec![Build { has: Contents::default(), blocks }], with].concat()
}

/// The extra functions of the firmware whose blocks have these checksums, none for the original. `None`: we do not know
/// it. Only this tells what runs: a marker in the image says nothing about the rest of it.
pub fn recognise(target: Target, version: u16, sums: &[(u16, u32)]) -> Option<Contents> {
    let known = builds(target, version).into_iter().find(|b| b.blocks.iter().map(|b| b.sums).eq(sums.iter().copied()));
    known.map(|b| b.has)
}

/// 0x800 bytes of erased flash (0xFF).
const EMPTY_REST: (u16, u32) = (0x3F00, 0x7F800);

const CONTROLLER_1_09: [(u16, u32); 36] = [
    (0x7EF8, 0x5D4C5),
    (0xA588, 0x5F075),
    (0x2B4F, 0x5D67A),
    (0x3148, 0x60339),
    (0x0E87, 0x19CA8),
    (0x3D26, 0x01C8F),
    (0xDFFE, 0x00000),
    (0xDFFE, 0x00000),
    (0x99D8, 0x65A4E),
    (0x82F1, 0x60D88),
    (0xDDC4, 0x5D0B3),
    (0x022E, 0x605B3),
    (0x8D88, 0x699E1),
    (0x0D21, 0x6DBFA),
    (0x78B5, 0x61D53),
    (0x21DF, 0x6D080),
    (0xF5FF, 0x5BAA8),
    (0xA59A, 0x5F4CC),
    (0xB3A6, 0x61F86),
    (0x5233, 0x610C9),
    (0x0B1F, 0x63544),
    (0x2883, 0x64063),
    (0xB847, 0x32701),
    (0x4967, 0x43220),
    (0x8036, 0x61587),
    (0x4D0B, 0x639F4),
    (0x902B, 0x70CA4),
    (0x6211, 0x6595C),
    (0x6D0F, 0x72FE2),
    (0xEA80, 0x6460A),
    (0x51ED, 0x6C9A8),
    (0xC29A, 0x6A97C),
    (0x210D, 0x67EF6),
    (0x808D, 0x66B4B),
    (0x44D5, 0x70A22),
    (0xE205, 0x1E30C),
];
const CONTROLLER_1_10: [(u16, u32); 36] = [
    (0x01BE, 0x5D4F5),
    (0xB4B0, 0x5F112),
    (0xD752, 0x5D89C),
    (0x0A66, 0x6043D),
    (0x9766, 0x19C59),
    (0x3D26, 0x01C8F),
    (0xDFFE, 0x00000),
    (0xDFFE, 0x00000),
    (0x74A0, 0x65B33),
    (0x3291, 0x60D17),
    (0x172E, 0x5C8C5),
    (0x0A09, 0x60EF2),
    (0x7B74, 0x68C0B),
    (0x3918, 0x6E4CD),
    (0x3C94, 0x61C13),
    (0x8F7E, 0x6D05E),
    (0xB064, 0x5C026),
    (0xDA8B, 0x5F210),
    (0x769A, 0x61F73),
    (0xC02E, 0x6125D),
    (0xF31D, 0x638BF),
    (0xAE2F, 0x63D26),
    (0x1DB7, 0x335DB),
    (0xC580, 0x42059),
    (0x4264, 0x6151C),
    (0x01DC, 0x6411B),
    (0x792A, 0x700A3),
    (0x1705, 0x66191),
    (0xA0E2, 0x73047),
    (0x28FC, 0x64940),
    (0x6896, 0x6CF0E),
    (0xC455, 0x6ADC9),
    (0xE419, 0x66C4B),
    (0x4CBA, 0x6746A),
    (0x4318, 0x71DBA),
    (0x8382, 0x205E8),
];
const DONGLE_1_04: [(u16, u32); 10] = [
    (0xB857, 0x58F17),
    (0x4EF9, 0x5F367),
    (0xBBFB, 0x60246),
    (0xA5BE, 0x7029F),
    (0x02CE, 0x692FF),
    (0xE54D, 0x663FD),
    (0x951A, 0x5C915),
    (0xAD8F, 0x61DB7),
    (0x7037, 0x48F8E),
    (0x97B0, 0x37C3C),
];
const DONGLE_1_06: [(u16, u32); 10] = [
    (0x66AF, 0x58A55),
    (0x3546, 0x5F907),
    (0x5FD3, 0x6068E),
    (0x1AC2, 0x703DC),
    (0x5515, 0x696A0),
    (0x230E, 0x660B8),
    (0xCB6B, 0x5C9A4),
    (0xFEA2, 0x60F27),
    (0x5484, 0x4AF3C),
    (0x3D15, 0x38EF7),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crc16_modbus;

    const TARGETS: [Target; 3] = [Target::Dongle, Target::ControllerOnCable, Target::ControllerOverDongle];

    fn hex(s: &str) -> Vec<u8> {
        s.split(' ').map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    fn assert_frame(r: Option<Request>, want: &str) {
        let (r, want) = (r.unwrap().report, hex(want));
        assert_eq!(r[..want.len()], want);
        assert!(r[want.len()..].iter().all(|&b| b == 0));
    }

    #[test]
    fn frames_are_the_ones_from_the_analysis() {
        use Target::*;
        let read_start = "05 00 00 00 20 00 00 00 00 00 00 00 00 50 00 00";
        assert_frame(read(ControllerOnCable, 0x5000, 32), &format!("81 05 {read_start}"));
        assert_frame(read(ControllerOverDongle, 0x5000, 32), &format!("81 06 {read_start}"));
        let sums = "c3 00 00 00 0c 00 5b 0e 00 00 00 00 00 00 00 00 00 30 fd ff 00 10 00 00 00 00 00 00";
        assert_frame(checksum(ControllerOnCable, 0x5000, 0x1000), &format!("81 05 {sums}"));
        assert_frame(checksum(ControllerOverDongle, 0x5000, 0x1000), &format!("81 06 {sums}"));
        let sums = "c3 00 00 00 0c 00 ae 04 00 00 00 00 00 00 00 00 00 20 ff ff 00 10 00 00 00 00 00 00";
        assert_frame(checksum(Dongle, 0x5000, 0x1000), &format!("81 05 {sums}"));
    }

    /// Outside of the running image are the bootloader, the pairing keys and the bank for updates.
    #[test]
    fn nothing_outside_of_the_running_image_can_be_asked_for() {
        for t in TARGETS {
            let end = if t == Target::Dongle { 0xEE00 } else { 0x29000 };
            assert!(read(t, 0x5000, 1).is_some() && read(t, end - 46, 46).is_some());
            assert!(checksum(t, 0x5000, 0x80).is_some() && checksum(t, end - 0x80, 0x80).is_some());
            for (address, len) in [(0x4FFF, 1), (end - 1, 2), (end, 1), (0x5000, 0), (0x5000, 47), (0x100_5000, 1)] {
                assert!(read(t, address, len).is_none(), "{t:?} {address:#x} {len}");
            }
            let too_long = (0x5000, 0x8000);
            for (address, len) in [(0x4F80, 0x80), (0x4F80, 0x100), (end - 0x80, 0x100), (end, 0x80), too_long] {
                assert!(checksum(t, address, len).is_none(), "{t:?} {address:#x} {len:#x}");
            }
            for (address, len) in [(0x5000, 0), (0x5000, 0x7F), (0x5000, 0x81), (u32::MAX, 0x80), (0x74000, 0x80)] {
                assert!(read(t, address, len).is_none() && checksum(t, address, len).is_none());
            }
        }
        assert!(checksum(Target::ControllerOnCable, 0x5000, 0x7F80).is_some());
    }

    /// Safety: the same channels carry the commands that erase, write and install firmware.
    #[test]
    fn only_reading_commands_can_be_built() {
        for t in TARGETS {
            for address in (0..0x80000).step_by(0x80) {
                for r in [read(t, address, 46), checksum(t, address, 0x80)].into_iter().flatten() {
                    assert!(matches!(r.report[1..4], [5 | 6, 0x05 | 0xC3, 0]));
                }
            }
        }
    }

    /// A late reply to the request before must not count for this one: it has the values of another block.
    #[test]
    fn a_reply_belongs_to_one_request() {
        let [a, b] = [0x5000, 0x6000].map(|at| checksum(Target::ControllerOverDongle, at, 0x1000).unwrap());
        // Captured shape: status 0, then the header of the request, then the values.
        let mut reply = [0u8; REPORT_LEN];
        reply[..4].copy_from_slice(&[0x02, 0x05, 0, 0]);
        reply[4..18].copy_from_slice(&[0xC3, 0, 0x0C, 0, 0x5B, 0x0E, 0, 0, 0, 0, 0, 0, 0, 0]);
        reply[18..24].copy_from_slice(&[0xBE, 0x01, 0xF5, 0xD4, 0x05, 0x00]);
        assert!(a.ack.matches(&reply) && !b.ack.matches(&reply));
        assert_eq!(parse_checksum(&reply), Some((0x01BE, 0x5D4F5)));
        assert_eq!(parse_read(&reply), None);
        reply[2] = 1;
        assert!(a.ack.matches(&reply), "a refusal is an answer");
        assert_eq!(parse_checksum(&reply), None, "without values");
    }

    /// A gap would be a place where a change is not noticed.
    #[test]
    fn the_blocks_cover_the_whole_image_and_all_can_be_asked_for() {
        for (t, version, n) in [
            (Target::Dongle, 104, 10),
            (Target::Dongle, 106, 10),
            (Target::ControllerOnCable, 109, 37),
            (Target::ControllerOverDongle, 110, 37),
        ] {
            let blocks = original(t, version).unwrap();
            assert_eq!(blocks.len(), n);
            let end = blocks.iter().fold(0x5000, |at, b| {
                assert_eq!(b.address, at);
                assert!(checksum(t, b.address, b.len).is_some(), "{b:x?}");
                at + b.len
            });
            assert_eq!(end, t.end());
        }
        let rest = original(Target::ControllerOnCable, 110).unwrap()[36];
        assert_eq!((rest.address, rest.len), (0x28800, 0x800));
        assert_eq!(rest.sums, (crc16_modbus(&[0xFF; 0x800]), 0x800 * 0xFF));
    }

    /// The functions are only offered for a firmware that has them completely: one other block, also one that no function
    /// changes, is enough for "not known".
    #[test]
    fn only_all_blocks_together_are_a_known_firmware() {
        let all = builds(Target::ControllerOverDongle, 110);
        assert_eq!(all.len(), 14, "the original, every set of three functions, and the older versions");
        for build in &all {
            let sums: Vec<_> = build.blocks.iter().map(|b| b.sums).collect();
            assert_eq!(recognise(Target::ControllerOnCable, 110, &sums), Some(build.has));
            assert_eq!(recognise(Target::ControllerOnCable, 109, &sums), None);
            assert_eq!(recognise(Target::ControllerOnCable, 110, &sums[..36]), None, "not all of it was read");
            for i in 0..sums.len() {
                for other in [(sums[i].0 ^ 1, sums[i].1), (sums[i].0, sums[i].1 + 1)] {
                    let mut bad = sums.clone();
                    bad[i] = other;
                    assert_eq!(recognise(Target::ControllerOnCable, 110, &bad), None, "block {i}");
                }
            }
        }
        // Half of a function: some blocks from the one, some from the other.
        let mut half: Vec<_> = all[0].blocks.iter().map(|b| b.sums).collect();
        half[6] = all[1].blocks[6].sums;
        assert_eq!(recognise(Target::ControllerOnCable, 110, &half), None);
    }

    /// Values of one device for the other would call every original modified.
    #[test]
    fn versions_belong_to_their_device() {
        assert!(original(Target::Dongle, 110).is_none() && original(Target::ControllerOnCable, 106).is_none());
        assert!(original(Target::ControllerOnCable, 108).is_none());
    }
}
