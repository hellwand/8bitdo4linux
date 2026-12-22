//! Virtual HID gamepad that only carries a battery, via /dev/uhid.
//!
//! Approach and event handling follow bolt-uhid by Tomáš Procházka (MIT OR Apache-2.0,
//! <https://github.com/SuchAFuriousDeath/bolt-uhid>; see third-party/bolt-uhid-LICENSE-MIT),
//! modified: gamepad descriptor instead of keyboard/mouse, hand-built uhid events.
//!
//! hid-input turns the Battery Strength field into a power_supply. UPower types the battery
//! from the udev properties of the sibling input device: a Game Pad application collection with
//! buttons and X/Y axes makes udev's input_id set `ID_INPUT_JOYSTICK`, which UPower lists as
//! "gaming-input". The report never sends presses or movement. Keeping games away from this
//! fake pad is the job of packaging/udev/72-8bitdo4linux.rules.
//!
//! The device appears asynchronously after `UHID_CREATE2`, so the first input report is often
//! dropped. Until hid-input has seen a report it asks for one (`UHID_GET_REPORT`); we answer
//! from the last report and then send it as input too. We also resend on `UHID_OPEN`.
//! Dropping [`UhidBattery`] closes the fd, which destroys the device.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};

const UHID_PATH: &str = "/dev/uhid";
const REPORT_ID: u8 = 1;

// enum uhid_event_type
const UHID_OPEN: u32 = 4;
const UHID_GET_REPORT: u32 = 9;
const UHID_GET_REPORT_REPLY: u32 = 10;
const UHID_CREATE2: u32 = 11;
const UHID_INPUT2: u32 = 12;
const UHID_SET_REPORT: u32 = 13;
const UHID_SET_REPORT_REPLY: u32 = 14;

const BUS_VIRTUAL: u16 = 0x06;
const EIO: u16 = 5;
/// Prefix of the HID kernel name of our devices: `0006:<VID>:<PID>.xxxx`.
pub const VENDOR: u32 = 0x2dc8;
/// Report: id, buttons(2)+pad, X, Y, battery %, charging flag + pad.
const REPORT_LEN: usize = 6;

/// Game Pad (usage page 1, usage 5): 2 buttons and X/Y axes that never change, then battery.
#[rustfmt::skip]
const RDESC: [u8; 76] = [
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x05,       // Usage (Game Pad)
    0xA1, 0x01,       // Collection (Application)
    0x85, REPORT_ID,  //   Report ID
    0x05, 0x09,       //   Usage Page (Button)
    0x19, 0x01,       //   Usage Minimum (1)
    0x29, 0x02,       //   Usage Maximum (2)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x02,       //   Report Count (2)
    0x81, 0x02,       //   Input (Data,Var,Abs)   buttons, never pressed
    0x75, 0x06,       //   Report Size (6)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x03,       //   Input (Const)          padding
    0x05, 0x01,       //   Usage Page (Generic Desktop)
    0x09, 0x30,       //   Usage (X)
    0x09, 0x31,       //   Usage (Y)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x75, 0x08,       //   Report Size (8)
    0x95, 0x02,       //   Report Count (2)
    0x81, 0x02,       //   Input (Data,Var,Abs)   X, Y, always centred
    0x05, 0x06,       //   Usage Page (Generic Device Controls)
    0x09, 0x20,       //   Usage (Battery Strength)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x64,       //   Logical Maximum (100)
    0x75, 0x08,       //   Report Size (8)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x02,       //   Input (Data,Var,Abs)   battery %
    0x05, 0x85,       //   Usage Page (Battery System)
    0x09, 0x44,       //   Usage (Charging)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x02,       //   Input (Data,Var,Abs)   charging flag
    0x95, 0x07,       //   Report Count (7)
    0x81, 0x03,       //   Input (Const)          padding
    0xC0,             // End Collection
];

fn put_str(buf: &mut Vec<u8>, s: &str, field: usize) {
    let mut end = s.len().min(field - 1);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    buf.extend_from_slice(&s.as_bytes()[..end]);
    buf.resize(buf.len() + (field - end), 0);
}

/// `UHID_CREATE2` (struct uhid_create2_req, packed, native endian).
fn create2_event(name: &str, uniq: &str, vendor: u32, product: u32) -> Vec<u8> {
    let mut e = Vec::with_capacity(280 + RDESC.len());
    e.extend_from_slice(&UHID_CREATE2.to_ne_bytes());
    put_str(&mut e, name, 128);
    put_str(&mut e, "8bitdo4linux", 64);
    put_str(&mut e, uniq, 64);
    e.extend_from_slice(&(RDESC.len() as u16).to_ne_bytes());
    e.extend_from_slice(&BUS_VIRTUAL.to_ne_bytes());
    e.extend_from_slice(&vendor.to_ne_bytes());
    e.extend_from_slice(&product.to_ne_bytes());
    e.extend_from_slice(&1u32.to_ne_bytes()); // version
    e.extend_from_slice(&0u32.to_ne_bytes()); // country
    e.extend_from_slice(&RDESC);
    e
}

/// The one input report we ever send: nothing pressed, sticks centred.
fn report(percent: u8, charging: bool) -> [u8; REPORT_LEN] {
    [REPORT_ID, 0, 0x80, 0x80, percent.min(100), u8::from(charging)]
}

fn input2_event(r: [u8; REPORT_LEN]) -> Vec<u8> {
    let mut e = UHID_INPUT2.to_ne_bytes().to_vec();
    e.extend_from_slice(&(REPORT_LEN as u16).to_ne_bytes());
    e.extend_from_slice(&r);
    e
}

fn get_report_reply(id: u32, r: Option<[u8; REPORT_LEN]>) -> Vec<u8> {
    let mut e = UHID_GET_REPORT_REPLY.to_ne_bytes().to_vec();
    e.extend_from_slice(&id.to_ne_bytes());
    match r {
        Some(r) => {
            e.extend_from_slice(&0u16.to_ne_bytes());
            e.extend_from_slice(&(REPORT_LEN as u16).to_ne_bytes());
            e.extend_from_slice(&r);
        }
        None => {
            e.extend_from_slice(&EIO.to_ne_bytes());
            e.extend_from_slice(&0u16.to_ne_bytes());
        }
    }
    e
}

fn set_report_reply(id: u32) -> Vec<u8> {
    let mut e = UHID_SET_REPORT_REPLY.to_ne_bytes().to_vec();
    e.extend_from_slice(&id.to_ne_bytes());
    e.extend_from_slice(&EIO.to_ne_bytes());
    e
}

/// What the kernel asked for, parsed from the start of an event.
#[derive(Debug, PartialEq, Eq)]
enum Kernel {
    Open,
    GetReport { id: u32, rnum: u8, input: bool },
    SetReport { id: u32 },
    Other,
}

fn parse_kernel(buf: &[u8]) -> Kernel {
    let word = |o: usize| buf.get(o..o + 4).map(|b| u32::from_ne_bytes(b.try_into().expect("4 bytes")));
    match word(0) {
        Some(UHID_OPEN) => Kernel::Open,
        Some(UHID_GET_REPORT) => match (word(4), buf.get(8), buf.get(9)) {
            (Some(id), Some(&rnum), Some(&rtype)) => Kernel::GetReport { id, rnum, input: rtype == 2 },
            _ => Kernel::Other,
        },
        Some(UHID_SET_REPORT) => word(4).map_or(Kernel::Other, |id| Kernel::SetReport { id }),
        _ => Kernel::Other,
    }
}

pub struct UhidBattery {
    file: File,
    last: Option<[u8; REPORT_LEN]>,
}

impl UhidBattery {
    /// `uniq` must be unique per device; it becomes part of the power_supply name.
    pub fn create(name: &str, uniq: &str, product: u16) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(UHID_PATH)?;
        let mut u = Self { file, last: None };
        u.send(&create2_event(name, uniq, VENDOR, product.into()))?;
        Ok(u)
    }

    pub fn report(&mut self, percent: u8, charging: bool) -> io::Result<()> {
        let r = report(percent, charging);
        self.last = Some(r);
        self.send(&input2_event(r))
    }

    /// Handle one kernel event; call when the fd is readable.
    pub fn handle_kernel_event(&mut self) -> io::Result<()> {
        let mut buf = [0u8; 64]; // a read takes the whole event off the queue, however much fits
        let n = self.file.read(&mut buf)?;
        match parse_kernel(&buf[..n]) {
            Kernel::Open => self.resend(),
            Kernel::GetReport { id, rnum, input } => {
                let r = self.last.filter(|_| rnum == REPORT_ID && input);
                self.send(&get_report_reply(id, r))?;
                if r.is_some() { self.resend() } else { Ok(()) }
            }
            Kernel::SetReport { id } => self.send(&set_report_reply(id)),
            Kernel::Other => Ok(()),
        }
    }

    fn resend(&mut self) -> io::Result<()> {
        match self.last {
            Some(r) => self.send(&input2_event(r)),
            None => Ok(()),
        }
    }

    /// uhid takes exactly one event per write().
    fn send(&mut self, event: &[u8]) -> io::Result<()> {
        self.file.write_all(event)
    }
}

impl AsFd for UhidBattery {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16_at(b: &[u8], o: usize) -> u16 {
        u16::from_ne_bytes([b[o], b[o + 1]])
    }

    /// struct uhid_event / uhid_create2_req offsets (packed): wrong offsets would create a
    /// device with garbage name/ids or none at all.
    #[test]
    fn create2_layout_matches_the_uapi() {
        let e = create2_event("pad", "ser", 0x2dc8, 0xbd01);
        assert_eq!(e.len(), 280 + RDESC.len());
        assert_eq!(&e[4..7], b"pad");
        assert_eq!(&e[196..199], b"ser");
        assert_eq!(u16_at(&e, 260) as usize, RDESC.len());
        assert_eq!(u16_at(&e, 262), BUS_VIRTUAL);
        assert_eq!(u32::from_ne_bytes(e[264..268].try_into().unwrap()), 0x2dc8);
        assert_eq!(u32::from_ne_bytes(e[268..272].try_into().unwrap()), 0xbd01);
        assert_eq!(&e[280..], &RDESC[..]);
    }

    /// The descriptor must describe exactly the 6-byte report we send (hid-input reads the
    /// battery from the byte after id, buttons and two axes) and be a Game Pad: that is what
    /// makes udev set ID_INPUT_JOYSTICK and UPower say "gaming-input".
    #[test]
    fn descriptor_is_a_gamepad_with_battery_after_the_axes() {
        assert_eq!(&RDESC[..6], &[0x05, 0x01, 0x09, 0x05, 0xA1, 0x01]);
        let r = report(77, true);
        assert_eq!(r.len(), REPORT_LEN);
        assert_eq!((r[4], r[5]), (77, 1));
        // 2 buttons + 6 pad bits = 1 byte, X, Y = 2 bytes, then the battery byte.
        assert_eq!(r[0], REPORT_ID);
        assert_eq!(&r[1..4], &[0, 0x80, 0x80]);
    }

    #[test]
    fn percent_is_clamped_to_the_logical_maximum() {
        assert_eq!(report(250, false)[4], 100);
    }

    #[test]
    fn kernel_events_are_parsed() {
        assert_eq!(parse_kernel(&UHID_OPEN.to_ne_bytes()), Kernel::Open);
        let mut g = UHID_GET_REPORT.to_ne_bytes().to_vec();
        g.extend_from_slice(&42u32.to_ne_bytes());
        g.extend_from_slice(&[REPORT_ID, 2]);
        assert_eq!(parse_kernel(&g), Kernel::GetReport { id: 42, rnum: REPORT_ID, input: true });
        assert_eq!(parse_kernel(&6u32.to_ne_bytes()), Kernel::Other);
        assert_eq!(parse_kernel(&[1]), Kernel::Other);
    }

    #[test]
    fn strings_are_nul_terminated_and_truncated_on_char_boundary() {
        let mut v = Vec::new();
        put_str(&mut v, "abž", 4);
        assert_eq!(v, b"ab\0\0");
    }
}
