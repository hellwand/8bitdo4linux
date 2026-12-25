//! Installing the vendor's firmware: the file and the packets (no I/O).
//!
//! The device takes the new image into a second bank while the old one runs, and copies it at the next restart if a
//! record says so. It checks nothing of what it is given, not even the product, and tells nobody about writes that
//! it leaves out, so all of that is checked here and by the caller, who reads the checksums back.
//!
//! No builder takes an address from outside. The packets that erase and write come out of the block loop in
//! [`UpdateFile::parse`] and go through [`in_bank`], which has none for a place outside of the image: behind it are
//! the macros, the pairings and the profiles of the controller, and the factory calibration of the dongle.
//! The commands that enter the bootloader or write to absolute addresses do not exist here. What a controller needs
//! that is in its bootloader already is in [`boot`].
//!
//! Only channel 5: the dongle, or the controller on the cable, never the controller over the radio.
//! Labels: **[V code]** from the code of controller 1.09/1.10 and dongle 1.04/1.06, **[V]** also captured from an
//! update by the vendor's app. We have installed 1.09 and 1.10 on a controller with it, nothing on a dongle.

use sha2::{Digest, Sha256};

use crate::commands::Request;
use crate::crc16_modbus;
use crate::firmware::{
    BANK, BLOCK, Block, Build, CHECKSUM_STEP, READ_MAX, Target, builds, checksum_request, read, read_request, request,
};
use crate::frame::Header;
use modules::Module;

pub mod boot;
pub mod modules;
#[cfg(test)]
mod synthetic;

/// The vendor's app waits as long.
const TIMEOUT_MS: u32 = 3000;
const HEADER_LEN: usize = 28;

macro_rules! enter {
    () => {
        "unplug the cable and the dongle, hold Home for about 12 seconds, then hold LB and RB while you plug the cable in"
    };
}
/// How a controller gets into its bootloader.
pub const ENTER: &str = enter!();
/// For the user of a controller that does not come back. Nothing like it is known for the dongle.
pub const RESCUE: &str = concat!(
    "If the controller does not start any more: ",
    enter!(),
    ". It shows up as \"8BitDo Boot\". Then the command \"8bitdo4linux firmware recover <file>\" can install 8BitDo's .dat \
     file again, or 8BitDo's own software can. We tried LB and RB, but neither of these two."
);

/// A file that may be installed.
pub struct Known {
    pub target: Target,
    pub version: u16,
    pub sha256: &'static str,
}

/// All files that may be installed: the vendor's, unmodified. A new version needs a new release of this tool. What is
/// installed can have changes of ours in it, but those are only made here, see [`modules`].
pub const VENDOR: [Known; 4] = [
    Known {
        target: Target::ControllerOnCable,
        version: 109,
        sha256: "f754df15d0a3fde833f231c7d9d585490e22adfe9145a8dc1b7c85ab5515cbc1",
    },
    Known {
        target: Target::ControllerOnCable,
        version: 110,
        sha256: "968edee528c23d56e2059288f90c109fa5135f060de5b403e72d0b6c50f5eb87",
    },
    Known {
        target: Target::Dongle,
        version: 104,
        sha256: "8fd901304cd8366a4a1551b04fe57ef0f09d09c7a3c08594266e20cd4a87b0fb",
    },
    Known {
        target: Target::Dongle,
        version: 106,
        sha256: "1018a299f3662098fcd7d2a71789d1290bb7603dd1998fe03759c5643cd05401",
    },
];

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Why a file is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileError {
    /// Not one of the known files.
    Unknown,
    /// Extra functions do not fit into this one.
    NoFunctions,
    /// With the extra functions in it, it is none of the tested files. It cannot happen with [`VENDOR`].
    NotTested,
    /// A known file with something wrong in it. It cannot happen with [`VENDOR`].
    Invalid(&'static str),
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FileError::Unknown => f.write_str(
                "this is not one of the original firmware files that can be installed: \
                 8BitDo's .dat files of controller 1.09 and 1.10 and dongle 1.04 and 1.06",
            ),
            FileError::NoFunctions => {
                f.write_str("extra functions can only be put into 8BitDo's firmware 1.10 of the controller")
            }
            FileError::NotTested => f.write_str("the firmware with the extra functions is not the tested one"),
            FileError::Invalid(what) => write!(f, "the firmware file is not valid: {what}"),
        }
    }
}
impl std::error::Error for FileError {}

/// The packets for one block of the bank for updates, all for the place that the block has in the image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateBlock {
    /// Reads the checksums of what is there, to be compared with `sums`.
    pub checksum: Request,
    pub sums: (u16, u32),
    pub erase: Request,
    pub writes: Vec<Request>,
}

/// A checked firmware file, maybe with extra functions put into it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateFile {
    target: Target,
    version: u16,
    functions: Vec<&'static Module>,
    image: Vec<u8>,
    blocks: Vec<UpdateBlock>,
}

impl UpdateFile {
    /// Length of the largest file.
    pub const MAX_LEN: usize = HEADER_LEN + 0x23800;

    pub fn parse(file: &[u8]) -> Result<UpdateFile, FileError> {
        Self::parse_as(file, &VENDOR)
    }

    /// The vendor's file with these extra functions in it. What comes out has to be one of the known builds.
    pub fn parse_with(file: &[u8], functions: &[&'static Module]) -> Result<UpdateFile, FileError> {
        modules::build(file, functions)?;
        let new = Self::parse_as_with(file, &VENDOR, functions)?;
        let same = |b: &Build| new.blocks.iter().zip(&b.blocks).all(|(a, b)| a.sums == b.sums);
        let mut known = builds(new.target, new.version)
            .into_iter()
            .filter(|b| b.has.functions == new.functions && !b.has.is_outdated());
        if known.any(|b| same(&b)) { Ok(new) } else { Err(FileError::NotTested) }
    }

    /// With another list than [`VENDOR`], for tests.
    pub fn parse_as(file: &[u8], known: &[Known]) -> Result<UpdateFile, FileError> {
        Self::parse_as_with(file, known, &[])
    }

    /// As [`Self::parse_with`], but nothing compares the result.
    pub fn parse_as_with(file: &[u8], list: &[Known], functions: &[&'static Module]) -> Result<UpdateFile, FileError> {
        let known = known(file, list)?;
        check(file, known.target, known.version).map_err(FileError::Invalid)?;
        let file = &modules::build_as(file, list, functions)?;
        check(file, known.target, known.version).map_err(FileError::Invalid)?;
        let image = &file[HEADER_LEN..];
        let blocks = (0..).step_by(BLOCK as usize).zip(image.chunks(BLOCK as usize));
        let blocks = blocks.map(|(offset, data)| block(known.target, offset, data)).collect::<Option<_>>();
        let blocks = blocks.ok_or(FileError::Invalid("it does not fit"))?;
        let functions = modules::ALL.into_iter().filter(|m| functions.contains(m)).collect();
        Ok(UpdateFile { target: known.target, version: known.version, functions, image: image.to_vec(), blocks })
    }

    /// Never [`Target::ControllerOverDongle`].
    pub fn target(&self) -> Target {
        self.target
    }
    /// 110 = 1.10.
    pub fn version(&self) -> u16 {
        self.version
    }
    /// The extra functions that were put into it.
    pub fn functions(&self) -> &[&'static Module] {
        &self.functions
    }
    pub fn blocks(&self) -> &[UpdateBlock] {
        &self.blocks
    }

    /// `c4`: writes the record that makes the next restart install the image, whatever causes the restart.
    /// The device does not look at size and version, nor at the image. [V]
    pub fn install(&self) -> Request {
        let mut data = [0u8; 8];
        data[..4].copy_from_slice(&self.target.image_len().to_le_bytes());
        data[4..].copy_from_slice(&u32::from(self.version).to_le_bytes());
        patient(request(self.target, Header { cmd: 0xC4, len: 8, total: 8, ..Header::default() }, &data))
    }
}

fn known<'a>(file: &[u8], list: &'a [Known]) -> Result<&'a Known, FileError> {
    let sha256 = sha256(file);
    list.iter().find(|k| k.sha256 == sha256).ok_or(FileError::Unknown)
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn sum(bytes: &[u8]) -> u32 {
    bytes.iter().map(|&b| u32::from(b)).sum()
}

/// Everything that can be wrong with a file, though its hash is known.
fn check(file: &[u8], target: Target, version: u16) -> Result<(), &'static str> {
    let ensure = |ok: bool, what| if ok { Ok(()) } else { Err(what) };

    ensure(target != Target::ControllerOverDongle, "wrong target")?;
    let size = target.image_len();
    ensure(size.is_multiple_of(CHECKSUM_STEP), "its size cannot be read back")?;
    ensure(file.len() == HEADER_LEN + size as usize && word(file, 8) == Some(size), "wrong size")?;
    let (pid, version) = (u32::from(target.pid()), u32::from(version));
    ensure(word(file, 0) == Some(version), "another version")?;
    ensure(word(file, 4) == Some(BANK), "another address")?;
    ensure(word(file, 12) == Some(pid), "for another device")?;

    let image = &file[HEADER_LEN..];
    ensure(image[8..12] == *b"KNLT", "no firmware image")?;
    // The upper half of the word turns on the check of the sum in the bootloader, as others report.
    ensure(word(image, 0x1C) == Some(pid | 1 << 16), "an image for another device")?;
    ensure(word(image, 0).map(|w| w >> 16) == Some(version), "an image of another version")?;
    let len = word(image, 0x18).map_or(0, |n| n as usize);
    ensure((0x24..image.len()).contains(&len), "wrong length of the image")?;
    let (main, crc) = (&image[..len - 4], word(image, len - 4));
    ensure(crc == Some(crc32(main)), "wrong CRC of the image")?;
    ensure(word(image, len) == Some(sum(main)), "wrong sum of the image")?;
    if target == Target::Dongle {
        return Ok(());
    }
    let second = image.get(len + 4..).unwrap_or_default();
    let len = word(second, 0x14).map_or(0, |n| n as usize);
    let (Some(data), Some(want)) = (second.get(..len), word(second, len)) else {
        return Err("wrong length of the second image");
    };
    ensure(len > 0x14 && sum(data) == want, "wrong sum of the second image")
}

/// CRC-32 as at the end of the image: the usual one without the inversion at its end.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    crc
}

fn patient(r: Request) -> Request {
    Request { timeout_ms: TIMEOUT_MS, ..r }
}

/// What to do in the bank for updates.
#[derive(Debug, Clone, Copy)]
enum InBank<'a> {
    /// `c3`: the checksums of this many bytes.
    Checksum(u32),
    /// `04`: one flash sector, [`BLOCK`] bytes.
    Erase,
    /// `03`: up to 46 bytes.
    Write(&'a [u8]),
}

/// The only maker of packets that erase or write. `offset` counts from the start of the bank, like in the image.
/// `None` for everything that is not inside one block of the image. [V]
fn in_bank(target: Target, offset: u32, what: InBank) -> Option<Request> {
    let whole = offset.is_multiple_of(BLOCK);
    let (len, ok) = match what {
        InBank::Checksum(len) => (len, whole && len.is_multiple_of(CHECKSUM_STEP)),
        InBank::Erase => (1, whole), // the image may end inside of the sector
        InBank::Write(data) => (data.len() as u32, data.len() <= READ_MAX as usize),
    };
    let block_end = (offset - offset % BLOCK).checked_add(BLOCK)?;
    let inside = len > 0 && offset.checked_add(len)? <= block_end.min(target.image_len());
    if !ok || !inside || target == Target::ControllerOverDongle {
        return None;
    }
    let header = Header { offset, ..Header::default() };
    Some(patient(match what {
        InBank::Checksum(len) => checksum_request(target, offset, len),
        InBank::Erase => request(target, Header { cmd: 0x04, ..header }, &[]),
        InBank::Write(data) => request(target, Header { cmd: 0x03, len: len as u16, total: len, ..header }, data),
    }))
}

fn block(target: Target, offset: u32, data: &[u8]) -> Option<UpdateBlock> {
    let writes = (offset..).step_by(READ_MAX as usize).zip(data.chunks(READ_MAX as usize));
    Some(UpdateBlock {
        checksum: in_bank(target, offset, InBank::Checksum(data.len() as u32))?,
        sums: (crc16_modbus(data), data.iter().map(|&b| u32::from(b)).sum()),
        erase: in_bank(target, offset, InBank::Erase)?,
        writes: writes.map(|(at, chunk)| in_bank(target, at, InBank::Write(chunk))).collect::<Option<_>>()?,
    })
}

/// `c1`: lifts the write protection of the flash, as every saved profile does. The vendor's app starts with it. [V]
pub fn unlock(target: Target) -> Request {
    patient(request(target, Header { cmd: 0xC1, ..Header::default() }, &[]))
}

/// `07`: answers, then restarts the device, which installs what [`UpdateFile::install`] has recorded. [V]
pub fn restart(target: Target) -> Request {
    patient(request(target, Header { cmd: 0x07, len: 8, total: 8, ..Header::default() }, &[]))
}

/// The start of the running image, see [`parse_head`].
pub fn head(target: Target) -> Option<Request> {
    read(target, BANK, 0x20).map(patient)
}

/// Version and product id that the running image has in it.
pub fn parse_head(data: &[u8]) -> Option<(u16, u16)> {
    let half = |at: usize| Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]));
    Some((half(2)?, half(0x1C)?))
}

/// The checksums of one block of the running image.
pub fn running(target: Target, block: &Block) -> Option<Request> {
    crate::firmware::checksum(target, block.address, block.len).map(patient)
}

const RECORD_LEN: u32 = 0x34;
/// "An update is waiting." [V code]
const WAITING: u32 = 0xAEB1_4D6C;

/// The record that `c4` writes, right in front of the bank for updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record(Vec<u8>);

impl Record {
    /// Reads it, in two parts. [V code; read from a controller, not from a dongle]
    pub fn read(target: Target) -> [Request; 2] {
        let at = target.checksum_base() - BLOCK;
        [(at, READ_MAX), (at + READ_MAX, RECORD_LEN - READ_MAX)]
            .map(|(address, len)| patient(read_request(target, address, len)))
    }

    /// From what the two requests of [`Record::read`] gave.
    pub fn parse(parts: [&[u8]; 2]) -> Option<Record> {
        let bytes = parts.concat();
        (bytes.len() == RECORD_LEN as usize).then_some(Record(bytes))
    }

    /// What `c4` would write for `file`.
    fn of(file: &UpdateFile) -> Record {
        let mut r = vec![0; RECORD_LEN as usize];
        let fields = [
            (0x0C, u32::from(file.version)),
            (0x18, WAITING),
            (0x1C, file.target.checksum_base()),
            (0x20, file.target.image_len()),
        ];
        for (at, v) in fields {
            r[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        let crc = u32::from(crc16_modbus(&r[..0x30]));
        r[0x30..].copy_from_slice(&crc.to_le_bytes());
        Record(r)
    }

    fn word(&self, at: usize) -> u32 {
        u32::from_le_bytes([self.0[at], self.0[at + 1], self.0[at + 2], self.0[at + 3]])
    }

    /// Will the next restart install something? The bootloader asks the same. It takes a record with a wrong CRC for
    /// an empty one: a power loss inside `c4` leaves such a one, and it stays until the next `c4`. [V code]
    pub fn is_waiting(&self) -> bool {
        self.word(0x18) == WAITING && self.is_whole() && (1..=0x3_EFFF).contains(&self.word(0x20))
    }

    fn is_whole(&self) -> bool {
        self.word(0x30) == u32::from(crc16_modbus(&self.0[..0x30]))
    }

    /// Is it complete, and about `file`?
    pub fn installs(&self, file: &UpdateFile) -> bool {
        self.is_waiting()
            && self.word(0x0C) == u32::from(file.version)
            && self.word(0x1C) == file.target.checksum_base()
            && self.word(0x20) == file.target.image_len()
            && self.word(0x24) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DONGLE: Target = Target::Dongle;
    const CABLE: Target = Target::ControllerOnCable;

    /// Checks everything but the hash.
    fn parse(file: &[u8], target: Target, version: u16) -> Result<UpdateFile, FileError> {
        let sha256: &'static str = sha256(file).leak();
        UpdateFile::parse_as(file, &[Known { target, version, sha256 }])
    }

    fn good(target: Target) -> UpdateFile {
        parse(&synthetic::file(target.pid(), 110, 1), target, 110).unwrap()
    }

    fn u32_at(r: &Request, at: usize) -> u32 {
        u32::from_le_bytes(r.report[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn known_check_values() {
        assert_eq!(crc32(b"123456789"), !0xCBF4_3926);
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    /// The device installs whatever it gets, so a file that is not the vendor's must not even be looked at.
    #[test]
    fn only_the_vendors_files_are_accepted() {
        for target in [DONGLE, CABLE] {
            let file = synthetic::file(target.pid(), 110, 1);
            assert!(parse(&file, target, 110).is_ok(), "valid but for the hash");
            assert_eq!(UpdateFile::parse(&file), Err(FileError::Unknown));
        }
        assert_eq!(UpdateFile::parse(&[]), Err(FileError::Unknown));
        let mut seen: Vec<_> = VENDOR.iter().map(|k| (k.target.pid(), k.version, k.sha256.len())).collect();
        seen.sort_unstable();
        assert_eq!(seen, [(0x6012, 109, 64), (0x6012, 110, 64), (0x6013, 104, 64), (0x6013, 106, 64)]);
    }

    /// Should a wrong hash ever get into the list, each of these still stops a file that would break the device.
    #[test]
    fn a_known_hash_does_not_replace_the_other_checks() {
        for target in [DONGLE, CABLE] {
            let file = synthetic::file(target.pid(), 110, 1);
            let image = HEADER_LEN;
            let main = image + u32::from_le_bytes(file[image + 0x18..image + 0x1C].try_into().unwrap()) as usize;
            let mut places = vec![
                (0, "another version"),
                (4, "another address"),
                (8, "wrong size"),
                (12, "for another device"),
                (image + 2, "an image of another version"),
                (image + 8, "no firmware image"),
                (image + 0x1C, "an image for another device"),
                (image + 0x1E, "an image for another device"),
                (image + 0x1B, "wrong length of the image"),
                (image + 0x500, "wrong CRC of the image"),
                (main - 1, "wrong CRC of the image"),
                (main, "wrong sum of the image"),
            ];
            if target == CABLE {
                places.push((main + 4 + 0x17, "wrong length of the second image"));
                places.push((main + 4 + 0x100, "wrong sum of the second image"));
            }
            for (at, says) in places {
                let mut bad = file.clone();
                bad[at] ^= 0x81;
                assert_eq!(parse(&bad, target, 110), Err(FileError::Invalid(says)), "{at:#x}");
            }
            let cut = &file[..file.len() - 1];
            assert_eq!(parse(cut, target, 110), Err(FileError::Invalid("wrong size")));
            assert!(parse(&[&file[..], &[0]].concat(), target, 110).is_err());
            let other = if target == DONGLE { CABLE } else { DONGLE };
            assert!(parse(&file, other, 110).is_err() && parse(&file, target, 109).is_err());
        }
        assert!(parse(&synthetic::file(0x6012, 110, 1), Target::ControllerOverDongle, 110).is_err());
    }

    /// Bytes of the vendor app's packets, captured while it updated a dongle to 1.06.
    #[test]
    fn the_packets_are_those_of_the_vendors_app() {
        let starts = |r: Request, want: &[u8]| {
            assert_eq!(r.report[..want.len()], *want);
            assert!(r.report[want.len()..].iter().all(|&b| b == 0), "nothing behind it");
            assert_eq!(r.timeout_ms, 3000);
        };
        let file = UpdateFile { target: DONGLE, version: 106, functions: vec![], image: vec![], blocks: vec![] };
        starts(
            file.install(),
            &[0x81, 5, 0xC4, 0, 0, 0, 8, 0, 0x22, 0x1A, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0x9E, 0, 0, 0x6A],
        );
        starts(unlock(DONGLE), &[0x81, 5, 0xC1]);
        starts(restart(DONGLE), &[0x81, 5, 7, 0, 0, 0, 8, 0, 0, 0, 8]);
        starts(
            in_bank(DONGLE, 0x9000, InBank::Erase).unwrap(),
            &[0x81, 5, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x90],
        );
        let w = in_bank(DONGLE, 0x1000 + 46, InBank::Write(&[0xFF; 46])).unwrap();
        let [low, high] = crc16_modbus(&[0xFF; 46]).to_le_bytes();
        assert_eq!(w.report[..18], [0x81, 5, 3, 0, 0, 0, 0x2E, 0, low, high, 0x2E, 0, 0, 0, 0x2E, 0x10, 0, 0]);
        assert_eq!(w.report[18..], [0xFF; 46]);
        let c = in_bank(DONGLE, 0x9000, InBank::Checksum(0xE00)).unwrap();
        assert_eq!((c.report[2], u32_at(&c, 6) & 0xFFFF, u32_at(&c, 10), u32_at(&c, 14)), (0xC3, 12, 0, 0));
        assert_eq!((u32_at(&c, 18), u32_at(&c, 22), u32_at(&c, 26)), (0x9000, 0xE00, 0));
    }

    /// Safety: right behind the bank are macros, pairings and profiles, on the dongle the factory calibration,
    /// which nothing brings back. The firmware lets every one of these through.
    #[test]
    fn no_packet_leaves_the_image() {
        for (t, size) in [(DONGLE, 0x9E00), (CABLE, 0x23800)] {
            let last = size - 0x800; // starts a block on the controller only
            let write = |at, n: usize| in_bank(t, at, InBank::Write(&[0; 64][..n]));
            assert!(write(0, 46).is_some() && write(size - 46, 46).is_some() && write(size - 1, 1).is_some());
            assert!(write(0xFFF, 1).is_some() && write(0x1000 - 46, 46).is_some());
            for (at, n) in [(size, 1), (size - 1, 2), (size - 45, 46), (0, 0), (0, 47), (0xFFF, 2), (u32::MAX, 1)] {
                assert!(write(at, n).is_none(), "{t:?} {at:#x} {n}");
            }
            let erase = |at| in_bank(t, at, InBank::Erase);
            let end = size.next_multiple_of(BLOCK);
            assert!(erase(0).is_some() && erase(end - BLOCK).is_some());
            for at in [1, 0x800, end, size, end + BLOCK, 0x2E000, 0xB000 + BLOCK * 0x20, 0xFFFF_F000, u32::MAX] {
                assert!(erase(at).is_none(), "{t:?} {at:#x}");
            }
            let sums = |at, n| in_bank(t, at, InBank::Checksum(n));
            assert!(sums(0, BLOCK).is_some() && sums(end - BLOCK, size - (end - BLOCK)).is_some());
            for (at, n) in
                [(end - BLOCK, BLOCK), (end, 0x80), (0, 0), (0, 0x81), (0, 0x1080), (0x80, 0x80), (last, 0x880)]
            {
                assert!(sums(at, n).is_none(), "{t:?} {at:#x} {n:#x}");
            }
            // Every place there is, in steps that hit all the edges of sectors and of the image.
            for at in (0..u32::MAX - 0x200).step_by(0x200) {
                if at >= size {
                    assert!(erase(at).is_none() && write(at, 1).is_none() && sums(at, 0x80).is_none(), "{at:#x}");
                }
            }
            for what in [InBank::Erase, InBank::Write(&[0]), InBank::Checksum(0x80)] {
                assert!(in_bank(Target::ControllerOverDongle, 0, what).is_none(), "never over the radio");
            }
        }
    }

    /// All packets there are: which commands, where, and that they carry the whole image.
    #[test]
    fn the_blocks_carry_the_image_and_nothing_else_is_ever_sent() {
        for target in [DONGLE, CABLE] {
            let bytes = synthetic::file(target.pid(), 110, 1);
            let (file, image) = (good(target), &bytes[HEADER_LEN..]);
            let mut written = Vec::new();
            for (b, data) in file.blocks().iter().zip(image.chunks(0x1000)) {
                let at = written.len() as u32;
                assert_eq!((b.erase.report[2], u32_at(&b.erase, 14)), (0x04, at));
                assert_eq!((b.checksum.report[2], u32_at(&b.checksum, 18)), (0xC3, at));
                assert_eq!(u32_at(&b.checksum, 22) as usize, data.len());
                assert_eq!(b.sums.0, crc16_modbus(data));
                for w in &b.writes {
                    assert_eq!((w.report[2], u32_at(w, 14) as usize), (0x03, written.len()));
                    let n = usize::from(w.report[6]);
                    assert_eq!(w.report[8..10], crc16_modbus(&w.report[18..18 + n]).to_le_bytes());
                    written.extend_from_slice(&w.report[18..18 + n]);
                }
            }
            assert!(written == image);

            let mut all = vec![unlock(target), restart(target), file.install(), head(target).unwrap()];
            all.extend(Record::read(target));
            all.extend(file.blocks().iter().flat_map(|b| [&[b.checksum, b.erase][..], &b.writes].concat()));
            for r in all {
                assert!(matches!(r.report[2], 0xC1 | 0xC3 | 0x03 | 0x04 | 0xC4 | 0x07 | 0x05), "{:x?}", r.report);
                assert_eq!((r.report[0], r.report[1], r.report[3]), (0x81, 5, 0), "never over the radio");
            }
        }
    }

    /// A late reply to another packet must not count, or a block would be taken for written that is not.
    #[test]
    fn a_reply_belongs_to_one_packet() {
        let file = good(DONGLE);
        let writes = &file.blocks()[0].writes;
        let mut reply = [0u8; 64];
        reply[..2].copy_from_slice(&[2, 5]);
        reply[4] = 3;
        reply[6..18].copy_from_slice(&writes[1].report[6..18]);
        assert!(writes[1].ack.matches(&reply));
        assert!(!writes[0].ack.matches(&reply) && !writes[2].ack.matches(&reply));
        assert!(!file.blocks()[0].erase.ack.matches(&reply));
    }

    fn record(target: Target, version: u32) -> Vec<u8> {
        let mut r = vec![0u8; 0x34];
        for (at, v) in [(0x0C, version), (0x18, 0xAEB1_4D6C), (0x1C, if target == DONGLE { 0x13000 } else { 0x32000 })]
        {
            r[at..at + 4].copy_from_slice(&u32::to_le_bytes(v));
        }
        sized(r, if target == DONGLE { 0x9E00 } else { 0x23800 })
    }

    /// With this size, and the CRC for it.
    fn sized(mut r: Vec<u8>, size: u32) -> Vec<u8> {
        r[0x20..0x24].copy_from_slice(&size.to_le_bytes());
        let crc = crc16_modbus(&r[..0x30]);
        r[0x30..0x32].copy_from_slice(&crc.to_le_bytes());
        r
    }

    /// The restart is only sent after this says yes.
    #[test]
    fn a_record_is_only_right_with_every_field() {
        for target in [DONGLE, CABLE] {
            let file = good(target);
            let parse = |r: &[u8]| Record::parse([&r[..46], &r[46..]]).unwrap();
            let right = record(target, 110);
            assert!(parse(&right).installs(&file));
            assert_eq!(Record::of(&file), parse(&right));
            for bit in 0..right.len() * 8 {
                let mut r = right.clone();
                r[bit / 8] ^= 1 << (bit % 8);
                assert!(!parse(&r).installs(&file), "bit {bit}");
                assert!(!parse(&r).is_waiting(), "bit {bit}: the bootloader ignores it, and it would stay forever");
            }
            assert!(parse(&right).is_waiting() && parse(&record(target, 109)).is_waiting());
            for (size, waits) in [(0, false), (1, true), (0x3_EFFF, true), (0x3_F000, false)] {
                assert_eq!(parse(&sized(right.clone(), size)).is_waiting(), waits, "{size:#x}");
            }
            assert!(!parse(&record(target, 109)).installs(&file), "right, but for another version");
            assert!(!parse(&[0xFF; 0x34]).is_waiting());
            let at: Vec<_> = Record::read(target).iter().map(|r| (u32_at(r, 14), r.report[6])).collect();
            let start = if target == DONGLE { 0x12000 } else { 0x31000 };
            assert_eq!(at, [(start, 46), (start + 46, 6)]);
        }
        assert_eq!(Record::parse([&[0; 46], &[0; 5]]), None);
    }

    /// With the vendor's files, which are not part of this project: the tables for the comparison and the checks here
    /// agree about them.
    #[test]
    fn the_vendors_files_pass() {
        let Some(dir) = std::env::var_os("EIGHTBITDO4LINUX_FIRMWARE_DIR") else {
            eprintln!("skipped: EIGHTBITDO4LINUX_FIRMWARE_DIR is not set");
            return;
        };
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "dat") {
                continue;
            }
            let file = UpdateFile::parse(&std::fs::read(path).unwrap()).unwrap();
            let original = crate::firmware::original(file.target(), file.version()).unwrap();
            assert!(file.blocks().iter().zip(original).all(|(b, o)| b.sums == o.sums));
            found.push((file.target().pid(), file.version()));
        }
        found.sort_unstable();
        assert_eq!(found, [(0x6012, 109), (0x6012, 110), (0x6013, 104), (0x6013, 106)]);
    }
}
