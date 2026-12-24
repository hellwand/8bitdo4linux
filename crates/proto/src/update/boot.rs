//! A controller in its bootloader (USB id 2dc8:3208): the packets to look at it, to install a file and to leave (no
//! I/O).
//!
//! The bootloader takes absolute addresses and would erase profiles and pairings as well, so only [`change`] makes
//! packets that erase or write, and only for the record and the bank for updates. The running bank is never written
//! from here: the bootloader itself copies the other one, and can do that again after a power loss. Its command `02` and
//! the special addresses do not exist here.
//!
//! The dongle has the same USB id there and other addresses: [`product`] has to be asked first.
//! Everything is **[V code]**, from the controller's bootloader. Tried on a controller are `08`, `05` and `07`.

use crate::commands::{Ack, CH_DONGLE, Request};
use crate::firmware::{BLOCK, READ_MAX, Target, original};
use crate::frame::{Header, REPORT_LEN, build_out};

use super::{RECORD_LEN, Record, UpdateFile, VENDOR, patient};

const CONTROLLER: Target = Target::ControllerOnCable;

/// The same layout as for the running firmware, but without the report id, so all of it is one byte earlier.
/// `replies`: what the reply has instead of `len` and `total`; the rest of the header comes back as it is.
fn request(cmd: u8, header: Header, data: &[u8], replies: (u16, u32)) -> Request {
    let mut report = build_out(Header { channel: CH_DONGLE, cmd, ..header }, data);
    report.copy_within(1.., 0);
    report[REPORT_LEN - 1] = 0;
    let mut header = [cmd; 14];
    header[1] = 0;
    header[2..4].copy_from_slice(&replies.0.to_le_bytes());
    header[4..6].copy_from_slice(&report[7..9]);
    header[6..10].copy_from_slice(&replies.1.to_le_bytes());
    header[10..].copy_from_slice(&report[13..17]);
    patient(Request::new(report, Ack::Boot { header }))
}

/// `08`: which device it is, see [`parse_product`].
pub fn product() -> Request {
    request(0x08, Header::default(), &[], (2, 2))
}

/// 0x6012 is the controller, 0x6013 the dongle.
pub fn parse_product(reply: &[u8]) -> Option<u16> {
    (reply.len() == REPORT_LEN && reply[2..6] == [0, 0, 0x08, 0]).then(|| u16::from_le_bytes([reply[18], reply[19]]))
}

/// `07`: restarts at once, so that the reply and even the acknowledgement of the packet are often missing. The start
/// looks at LB and RB again, installs what the record says, and comes back here if the image is not right.
pub fn leave() -> Request {
    request(0x07, Header::default(), &[], (0, 0))
}

enum Change<'a> {
    /// `04`: one flash sector.
    Erase,
    /// `03`: up to 46 bytes.
    Write(&'a [u8]),
}

/// The only maker of packets that erase or write. `None` for everything that is not inside of the record or of one block
/// of the image in the bank for updates.
fn change(address: u32, what: Change) -> Option<Request> {
    let bank = CONTROLLER.checksum_base();
    let sector = address - address % BLOCK;
    let end = match sector {
        s if s == bank - BLOCK => s + RECORD_LEN,
        s if s >= bank => s.checked_add(BLOCK)?.min(bank + CONTROLLER.image_len()),
        _ => return None,
    };
    let header = Header { offset: address, ..Header::default() };
    match what {
        Change::Erase => {
            // The length is in `total`. Without one it erases nothing, and with a larger one more sectors.
            let header = Header { total: BLOCK, ..header };
            (address == sector && sector < end).then(|| request(0x04, header, &[], (0, 0)))
        }
        Change::Write(data) => {
            let len = data.len() as u32;
            let inside = (1..=READ_MAX).contains(&len) && address.checked_add(len)? <= end;
            inside.then(|| request(0x03, Header { len: len as u16, ..header }, data, (len as u16, 0)))
        }
    }
}

/// `05`. The addresses come from this module only.
fn reads(address: u32, len: u32) -> Vec<Request> {
    let part = |at| {
        let n = READ_MAX.min(address + len - at);
        request(0x05, Header { len: n as u16, offset: at, ..Header::default() }, &[], (n as u16, 0))
    };
    (address..address + len).step_by(READ_MAX as usize).map(part).collect()
}

/// Something to be written into a sector of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub erase: Request,
    pub writes: Vec<Request>,
    /// They read all of `data` back.
    pub reads: Vec<Request>,
    pub data: Vec<u8>,
}

fn part(address: u32, data: &[u8]) -> Option<Part> {
    let writes = (address..).step_by(READ_MAX as usize).zip(data.chunks(READ_MAX as usize));
    Some(Part {
        erase: change(address, Change::Erase)?,
        writes: writes.map(|(at, chunk)| change(at, Change::Write(chunk))).collect::<Option<_>>()?,
        reads: reads(address, data.len() as u32),
        data: data.to_vec(),
    })
}

/// All that has to be written to install a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    /// The image in the bank for updates.
    pub blocks: Vec<Part>,
    /// Makes the next start install it: only to be written when all blocks were read back.
    pub record: Part,
}

impl Recovery {
    /// `None` for a file for the dongle.
    pub fn new(file: &UpdateFile) -> Option<Recovery> {
        if file.target != CONTROLLER {
            return None;
        }
        let bank = CONTROLLER.checksum_base();
        let blocks = (bank..).step_by(BLOCK as usize).zip(file.image.chunks(BLOCK as usize));
        Some(Recovery {
            blocks: blocks.map(|(at, data)| part(at, data)).collect::<Option<_>>()?,
            record: part(bank - BLOCK, &Record::of(file).0)?,
        })
    }
}

/// Reads the record, for [`Record::parse`].
pub fn read_record() -> [Request; 2] {
    let r = reads(CONTROLLER.checksum_base() - BLOCK, RECORD_LEN);
    [r[0], r[1]]
}

/// Reads the running image, one list for each block of [`original`].
pub fn read_running() -> Vec<Vec<Request>> {
    // The places are the same for every version.
    original(CONTROLLER, 110).unwrap_or_default().iter().map(|b| reads(b.address, b.len)).collect()
}

/// CRC-16 and byte sum of every block of the originals for the controller, by version.
pub fn originals() -> Vec<(u16, Vec<(u16, u32)>)> {
    let versions = VENDOR.iter().filter(|k| k.target == CONTROLLER).map(|k| k.version);
    versions.filter_map(|v| Some((v, original(CONTROLLER, v)?.iter().map(|b| b.sums).collect()))).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Known, sha256, synthetic};
    use super::*;
    use crate::crc16_modbus;
    use crate::firmware::parse_read;

    fn file(pid: u16) -> (Vec<u8>, UpdateFile) {
        let bytes = synthetic::file(pid, 110, 1);
        let target = if pid == 0x6013 { Target::Dongle } else { CONTROLLER };
        let file = UpdateFile::parse_as(&bytes, &[Known { target, version: 110, sha256: sha256(&bytes).leak() }]);
        (bytes[28..].to_vec(), file.unwrap())
    }

    fn u32_at(r: &Request, at: usize) -> u32 {
        u32::from_le_bytes(r.report[at..at + 4].try_into().unwrap())
    }

    /// `08`, `05` and `07` are the packets that a real controller answered (or obeyed), the others are from the
    /// bootloader's code. A wrong place of the length would erase more than one sector.
    #[test]
    fn the_packets_are_those_that_the_bootloader_reads() {
        let is = |r: Request, want: &[u8]| {
            assert_eq!(r.report[..want.len()], *want);
            assert!(r.report[want.len()..].iter().all(|&b| b == 0), "nothing behind it");
            assert_eq!(r.timeout_ms, 3000);
        };
        is(product(), &[5, 8]);
        is(leave(), &[5, 7]);
        let [a, b] = read_record();
        is(a, &[5, 5, 0, 0, 0, 46, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x10, 0x03]);
        is(b, &[5, 5, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0x2E, 0x10, 0x03]);
        is(change(0x32000, Change::Erase).unwrap(), &[5, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0x10, 0, 0, 0x00, 0x20, 0x03]);
        let [low, high] = crc16_modbus(&[0xA5; 46]).to_le_bytes();
        let w = change(0x3202E, Change::Write(&[0xA5; 46])).unwrap();
        assert_eq!(w.report[..17], [5, 3, 0, 0, 0, 46, 0, low, high, 0, 0, 0, 0, 0x2E, 0x20, 0x03, 0]);
        assert_eq!((&w.report[17..63], w.report[63]), (&[0xA5; 46][..], 0));
    }

    /// Safety: the bootloader erases and writes wherever it is told to. In front of the record is the running
    /// firmware, behind the bank are the macros, pairings and profiles.
    #[test]
    fn nothing_but_the_record_and_the_bank_can_be_changed() {
        let write = |at, n: usize| change(at, Change::Write(&[0; 64][..n])).is_some();
        let erase = |at| change(at, Change::Erase).is_some();
        assert!(erase(0x31000) && erase(0x32000) && erase(0x55000));
        assert!(write(0x31000, 46) && write(0x3102E, 6) && write(0x32000, 46) && write(0x557FF, 1));
        let bad = [(0x30FFF, 1), (0x30FFF, 2), (0x3102F, 6), (0x31034, 1), (0x31FFF, 2), (0x32FFF, 2), (0x557FF, 2)];
        assert!(
            bad.iter().all(|&(at, n)| !write(at, n)) && !write(0x55800, 1) && !write(0x32000, 0) && !write(0x32000, 47)
        );
        assert!(!write(u32::MAX, 1) && !erase(0xFFFF_F000));
        // Every sector there is, and places in it.
        for sector in (0..=u32::MAX - 0xFFF).step_by(0x1000) {
            assert_eq!(erase(sector), (0x31000..0x56000).contains(&sector), "{sector:#x}");
            assert!(
                (0x31000..0x56000).contains(&sector) || !write(sector, 1) && !write(sector + 0xFFF, 1),
                "{sector:#x}"
            );
        }
        assert!((0x31001..0x32000).chain(0x55001..0x57000).all(|at| !erase(at)));
    }

    /// All packets of a whole repair: the image and nothing else, all of it read back, and no other commands.
    #[test]
    fn a_recovery_carries_the_image_and_the_record() {
        let (image, file) = file(0x6012);
        let r = Recovery::new(&file).unwrap();
        let mut at = 0x32000;
        for (part, data) in
            r.blocks.iter().chain([&r.record]).zip(image.chunks(0x1000).chain([&Record::of(&file).0[..]]))
        {
            if part == &r.record {
                at = 0x31000;
            }
            assert_eq!((part.erase.report[1], u32_at(&part.erase, 9), u32_at(&part.erase, 13)), (4, 0x1000, at));
            let (mut written, mut read) = (Vec::new(), 0);
            for w in &part.writes {
                let n = usize::from(w.report[5]);
                assert_eq!((w.report[1], u32_at(w, 13) as usize), (3, at as usize + written.len()));
                written.extend_from_slice(&w.report[17..17 + n]);
            }
            for r in &part.reads {
                assert_eq!((r.report[1], u32_at(r, 13)), (5, at + read));
                read += u32::from(r.report[5]);
            }
            assert!(written == data && part.data == data && read as usize == data.len());
            at += 0x1000;
        }
        assert_eq!(r.blocks.len(), 36);
    }

    /// The addresses are those of the controller. On a dongle they are the factory calibration and beyond.
    #[test]
    fn there_is_no_recovery_with_a_file_for_the_dongle() {
        assert!(Recovery::new(&file(0x6013).1).is_none());
    }

    /// The replies that a controller gave. One to another packet must not count, or a block would be called good that
    /// was not read.
    #[test]
    fn a_reply_belongs_to_one_packet() {
        let reply = |head: &[u8]| [head, &vec![0; 64 - head.len()]].concat();
        let is = reply(&[0, 5, 0, 0, 8, 0, 2, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0x12, 0x60]);
        assert!(product().ack.matches(&is) && parse_product(&is) == Some(0x6012));
        let first = reply(&[0, 5, 0, 0, 5, 0, 0x2E, 0, 0, 0, 0, 0, 0, 0, 0, 0x10, 3, 0]);
        let second = reply(&[0, 5, 0, 0, 5, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0x2E, 0x10, 3, 0]);
        let [a, b] = read_record();
        assert!(a.ack.matches(&first) && !a.ack.matches(&second) && !a.ack.matches(&is));
        assert!(b.ack.matches(&second) && !b.ack.matches(&first) && !b.ack.matches(&second[..63]));
        assert_eq!(parse_read(&second).map(<[u8]>::len), Some(6));
        let mut other = first.clone();
        other[0] = 2;
        assert!(!a.ack.matches(&other), "of a running firmware");
        assert_eq!(parse_product(&first), None);
        // Erasing answers without its length, writing with it.
        let erased = reply(&[0, 5, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x20, 3, 0]);
        assert!(change(0x32000, Change::Erase).unwrap().ack.matches(&erased));
        assert!(!change(0x33000, Change::Erase).unwrap().ack.matches(&erased));
        let [low, high] = crc16_modbus(&[7; 6]).to_le_bytes();
        let written = reply(&[0, 5, 0, 0, 3, 0, 6, 0, low, high, 0, 0, 0, 0, 0, 0x20, 3, 0]);
        assert!(change(0x32000, Change::Write(&[7; 6])).unwrap().ack.matches(&written));
        assert!(!change(0x32000, Change::Write(&[8; 6])).unwrap().ack.matches(&written));
    }

    /// A gap would be a place where damage is not noticed, and the comparison would never fit.
    #[test]
    fn the_running_image_is_read_in_the_blocks_of_the_originals() {
        let blocks = read_running();
        for (_, sums) in originals() {
            assert_eq!(sums.len(), blocks.len());
        }
        for (reads, block) in blocks.iter().zip(original(CONTROLLER, 110).unwrap()) {
            assert_eq!(u32_at(&reads[0], 13), block.address);
            assert_eq!(reads.iter().map(|r| u32::from(r.report[5])).sum::<u32>(), block.len);
        }
        assert_eq!(originals().iter().map(|o| o.0).collect::<Vec<_>>(), [109, 110]);
    }
}
