//! A controller on the cable or a dongle, as far as an update needs it: flash, the commands with the behaviour that
//! the firmware's code has (also its silent omissions), a restart, and everything that can go wrong on the way.
//!
//! The restart is modelled on the code of the two bootloaders: it copies the bank if the record is valid, the first
//! sector last, and only then clears the record. None of it was tried on a device yet.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use eightbitdo_proto::crc16_modbus;
use eightbitdo_proto::firmware::{self, Target};

use super::synthetic::crc32;
use super::*;

const BANK_A: usize = 0x5000;
const SECTOR: usize = 0x1000;

/// What happens at one packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// It arrives, but the reply does not.
    LostReply,
    LostRequest,
    /// The reply comes together with the next one.
    LateReply,
    /// Status 1, and nothing is done.
    Refused,
    /// From here on it says nothing and does nothing.
    Silent,
    /// The cable is pulled before or after it did what the packet says. A controller goes on with its battery.
    Unplugged {
        done: bool,
    },
    /// The power is gone; `half`: in the middle of erasing or writing.
    PowerLoss {
        half: bool,
    },
    /// A bit of what is written stays wrong; `always`: also when it is written again.
    BadWrite {
        always: bool,
    },
}

impl Fault {
    pub const ALL: [Fault; 11] = [
        Fault::LostReply,
        Fault::LostRequest,
        Fault::LateReply,
        Fault::Refused,
        Fault::Silent,
        Fault::Unplugged { done: false },
        Fault::Unplugged { done: true },
        Fault::PowerLoss { half: false },
        Fault::PowerLoss { half: true },
        Fault::BadWrite { always: false },
        Fault::BadWrite { always: true },
    ];
}

pub struct Device {
    target: Target,
    size: usize,
    base: usize,
    record: usize,
    flash: Vec<u8>,
    /// The code that runs, from the last start. `None`: off, or in the bootloader.
    running: Option<Vec<u8>>,
    /// Pretends that the image it was made with is the original of this version, until another one is installed.
    pub original: Option<u16>,
    pub controller_linked: bool,
    /// A dongle without a controller, by its USB id.
    pub idle: bool,
    /// In percent: the first answer, and all later ones.
    pub battery: [u8; 2],
    second_chip: bool,
    on_usb: bool,
    /// The user puts a pulled cable back in soon.
    pub is_plugged_in_again: bool,
    enumeration: u32,
    clock: Duration,
    back_at: Option<Duration>,
    /// The power goes when the bootloader has copied this many sectors.
    pub power_loss_in_copy: Option<usize>,
    /// The new firmware does not start the second chip.
    pub second_chip_dies: bool,
    /// In the bootloader: it finds nothing to start, or was told to stay there.
    pub bootloader: bool,
    /// LB and RB are pressed at the next restart: it stays in the bootloader and does not look at the record.
    pub buttons_are_pressed: bool,
    pub ignores_install: bool,
    pub ignores_restart: bool,
    /// The bootloader does not install, and clears the record.
    pub refuses_to_install: bool,
    fault: Option<(usize, Fault)>,
    bad_place: Option<usize>,
    replies: VecDeque<Vec<u8>>,
    late: Vec<Vec<u8>>,
    /// The command byte and channel of every packet.
    pub got: Vec<(u8, u8)>,
    /// Is called before each packet with its number.
    pub before_packet: Option<Box<dyn FnMut(usize)>>,
}

/// Everything that is not firmware: the bootloader, pairings, profiles, calibration.
fn others() -> &'static Vec<u8> {
    static OTHERS: OnceLock<Vec<u8>> = OnceLock::new();
    OTHERS.get_or_init(|| (0..0x80000u32).map(|i| (i * 7 + (i >> 8)) as u8).collect())
}

/// CRC-16 and byte sum. Kept, because the tests ask for the same blocks thousands of times.
fn sums_of(part: &[u8]) -> (u16, u32) {
    static KNOWN: Mutex<BTreeMap<Vec<u8>, (u16, u32)>> = Mutex::new(BTreeMap::new());
    let mut known = KNOWN.lock().unwrap();
    if let Some(sums) = known.get(part) {
        return *sums;
    }
    let sums = (crc16_modbus(part), part.iter().map(|&b| u32::from(b)).sum());
    known.insert(part.to_vec(), sums);
    sums
}

/// The image of a firmware file.
pub fn image(file: &[u8]) -> &[u8] {
    &file[28..]
}

impl Device {
    pub fn new(target: Target, file: &[u8]) -> Device {
        let (size, base): (usize, usize) =
            if target == Target::Dongle { (0x9E00, 0x13000) } else { (0x23800, 0x32000) };
        let mut flash = others().clone();
        let record = base - SECTOR;
        flash[BANK_A..record + SECTOR].fill(0xFF);
        flash[base..base + size.next_multiple_of(SECTOR)].fill(0xFF);
        flash[BANK_A..BANK_A + size].copy_from_slice(image(file));
        Device {
            target,
            size,
            base,
            record,
            flash,
            running: Some(image(file).to_vec()),
            original: None,
            controller_linked: false,
            idle: target == Target::Dongle,
            battery: [80; 2],
            second_chip: true,
            on_usb: true,
            is_plugged_in_again: false,
            enumeration: 0,
            clock: Duration::ZERO,
            back_at: None,
            power_loss_in_copy: None,
            second_chip_dies: false,
            bootloader: false,
            buttons_are_pressed: false,
            ignores_install: false,
            ignores_restart: false,
            refuses_to_install: false,
            fault: None,
            bad_place: None,
            replies: VecDeque::new(),
            late: Vec::new(),
            got: Vec::new(),
            before_packet: None,
        }
    }

    /// From now on, `fault` happens at the packet with this number, counted from here.
    pub fn fails_at(&mut self, n: usize, fault: Fault) {
        self.fault = Some((self.got.len() + n, fault));
    }

    /// Fills the bank for updates as an earlier try would have, but for the blocks in `without`.
    pub fn stage(&mut self, file: &[u8], without: &[usize]) {
        self.flash[self.base..self.base + self.size].copy_from_slice(image(file));
        for block in without {
            self.flash[self.base + block * SECTOR..][..SECTOR].fill(0x5A);
        }
    }

    pub fn runs(&self, file: &[u8]) -> bool {
        self.running.as_deref() == Some(image(file))
    }

    /// What is neither firmware nor the bank for it: every byte has to stay.
    pub fn others_are_untouched(&self) -> bool {
        assert_eq!(self.record + SECTOR, self.base);
        let end = self.base + self.size.next_multiple_of(SECTOR);
        self.flash[..BANK_A] == others()[..BANK_A] && self.flash[end..] == others()[end..]
    }

    fn word(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.flash[at..at + 4].try_into().unwrap())
    }

    pub fn update_waits(&self) -> bool {
        let crc = u32::from(crc16_modbus(&self.flash[self.record..self.record + 0x30]));
        self.word(self.record + 0x18) == 0xAEB1_4D6C && self.word(self.record + 0x30) == crc
    }

    /// Would the bootloader start the image in bank A?
    fn can_start(&self) -> bool {
        let image = &self.flash[BANK_A..BANK_A + self.size];
        let word = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap());
        let len = word(0x18) as usize;
        image[8..12] == *b"KNLT"
            && u32::from(self.target.pid()) == word(0x1C) & 0xFFFF
            && len < image.len()
            && word(len - 4) == crc32(&image[..len - 4])
    }

    /// Power off and on again. The user does that, or the restart command.
    pub fn power_on(&mut self) {
        (self.running, self.on_usb, self.back_at) = (None, false, None);
        self.fault = None;
        self.replies.clear();
        self.late.clear();
        self.bootloader = std::mem::take(&mut self.buttons_are_pressed);
        if self.bootloader {
            self.enumeration += 1;
            self.on_usb = true;
            return;
        }
        if self.update_waits() {
            assert_eq!(self.word(self.record + 0x20) as usize, self.size);
            assert_eq!(self.word(self.record + 0x1C) as usize, self.base);
            if !self.refuses_to_install {
                let sectors = self.size.div_ceil(SECTOR);
                for (done, i) in (1..sectors).chain([0]).enumerate() {
                    if self.power_loss_in_copy.take_if(|n| *n == done).is_some() {
                        self.flash[BANK_A + i * SECTOR..][..SECTOR / 2].fill(0xFF);
                        return;
                    }
                    let from = self.base + i * SECTOR;
                    self.flash.copy_within(from..from + SECTOR, BANK_A + i * SECTOR);
                }
                self.second_chip = !self.second_chip_dies;
                self.original = None;
            }
            self.flash[self.record..self.record + SECTOR].fill(0xFF);
        }
        self.enumeration += 1;
        self.on_usb = true;
        if self.can_start() {
            self.running = Some(self.flash[BANK_A..BANK_A + self.size].to_vec());
        } else {
            self.bootloader = true;
        }
    }

    fn erase(&mut self, at: usize, half: bool) {
        // The upper limit: left out without a word.
        if at <= if self.target == Target::Dongle { 0x1F000 } else { 0x7F000 } {
            let sector = at - at % SECTOR;
            self.flash[sector..sector + if half { SECTOR / 2 } else { SECTOR }].fill(0xFF);
        }
    }

    fn program(&mut self, at: usize, data: &[u8]) {
        if at + data.len() <= if self.target == Target::Dongle { 0x20000 } else { 0x7F000 } {
            for (cell, b) in self.flash[at..].iter_mut().zip(data) {
                *cell &= b; // flash only clears bits
            }
            if let Some(bad) = self.bad_place.filter(|b| (at..at + data.len()).contains(b)) {
                self.flash[bad] ^= 1;
            }
        }
    }

    fn unplug(&mut self) {
        self.on_usb = false;
        self.replies.clear();
    }

    fn power_loss(&mut self) {
        self.unplug();
        self.running = None;
    }

    fn receive(&mut self, p: &[u8; 64]) -> io::Result<()> {
        if !self.on_usb {
            return Err(io::Error::from_raw_os_error(nix::libc::ENODEV));
        }
        let n = self.got.len();
        if let Some(mut f) = self.before_packet.take() {
            f(n);
            self.before_packet = Some(f);
        }
        self.got.push((p[1], p[2]));
        let now = |f: Fault| self.fault == Some((n, f));
        if self.fault.is_some_and(|(at, f)| f == Fault::Silent && n >= at) || now(Fault::LostRequest) {
            return Ok(());
        }
        if now(Fault::Unplugged { done: false }) || now(Fault::PowerLoss { half: false }) {
            let power = now(Fault::PowerLoss { half: false });
            if power {
                self.power_loss()
            } else {
                self.unplug()
            }
            return Err(io::Error::from_raw_os_error(nix::libc::ENODEV));
        }
        let (lost, late, refused) = (now(Fault::LostReply), now(Fault::LateReply), now(Fault::Refused));
        let (pulled, half) = (now(Fault::Unplugged { done: true }), now(Fault::PowerLoss { half: true }));
        if let Some((_, Fault::BadWrite { always })) = self.fault.filter(|(at, _)| *at == n)
            && p[2] == 0x03
        {
            self.bad_place = Some(self.base + u32::from_le_bytes(p[14..18].try_into().unwrap()) as usize);
            let reply = self.execute(p, false, false);
            self.replies.push_back(reply);
            if !always {
                self.bad_place = None;
            }
            return Ok(());
        }
        let reply = self.execute(p, refused, half);
        if half {
            self.power_loss();
        } else if pulled {
            self.unplug();
        } else if late {
            self.late.push(reply);
        } else if !lost {
            self.replies.extend(self.late.drain(..));
            self.replies.push_back(reply);
        }
        Ok(())
    }

    fn execute(&mut self, p: &[u8; 64], refused: bool, half: bool) -> Vec<u8> {
        assert_eq!(p[0], 0x81);
        let u32_at = |i: usize| u32::from_le_bytes(p[i..i + 4].try_into().unwrap());
        let len = usize::from(u16::from_le_bytes([p[6], p[7]]));
        let mut a = vec![0u8; 64];
        if p[1] == 4 {
            a[..6].copy_from_slice(&[2, 4, 4, 0, p[2], p[3]]);
            match (p[2], p[3], self.target) {
                (0x41, 0, Target::ControllerOnCable) => a[18] = 3,
                (0x21, 1, Target::ControllerOnCable) => {
                    a[18] = self.battery[0];
                    self.battery[0] = self.battery[1];
                }
                (0x20, 1, Target::Dongle) => a[18] = u8::from(self.controller_linked),
                other => panic!("not a command for this: {other:x?}"),
            }
            if refused || p[2] == 0x41 && !self.second_chip {
                a[4] = 0xFF; // no answer to this
            }
            return a;
        }
        assert_eq!((p[1], p[3]), (5, 0), "nothing over the radio, and nothing like 51 00 or 61 01");
        a[..5].copy_from_slice(&[2, 5, u8::from(refused), 0, p[2]]);
        a[6..18].copy_from_slice(&p[6..18]);
        if refused {
            return a;
        }
        let offset = u32_at(14);
        let place = (self.base as u32).wrapping_add(offset) as usize;
        let in_reach = place >= self.record;
        match p[2] {
            0x08 => {
                (a[6], a[10]) = (2, 2);
                a[18..20].copy_from_slice(&self.target.pid().to_le_bytes());
            }
            0x05 => {
                assert!((1..=46).contains(&len));
                let at = offset as usize;
                a[18..18 + len].copy_from_slice(&self.flash[at..at + len]);
            }
            0xC1 => a[31] = 0x10,
            0xC3 => {
                let at = (self.base as u32).wrapping_add(u32_at(18)) as usize;
                let part = &self.flash[at..at + ((u32_at(22) as usize & 0x7FFF) >> 7) * 0x80];
                let blocks = self.original.and_then(|v| firmware::original(self.target, v)).unwrap_or_default();
                let original = blocks.iter().find(|b| b.address as usize == at).map(|b| b.sums);
                let (crc, sum) = original.unwrap_or_else(|| sums_of(part));
                a[18..20].copy_from_slice(&crc.to_le_bytes());
                a[20..24].copy_from_slice(&sum.to_le_bytes());
            }
            0x04 if in_reach => self.erase(place, half),
            0x03 if in_reach && crc16_modbus(&p[18..18 + len]).to_le_bytes() == p[8..10] => {
                self.program(place, &p[18..18 + if half { len / 2 } else { len }]);
            }
            0x04 | 0x03 => a[2] = 1,
            0xC4 if self.ignores_install => {} // and says that all is well
            0xC4 => {
                let mut r = [0u8; 0x34];
                r[0x0C..0x10].copy_from_slice(&p[22..26]);
                r[0x18..0x1C].copy_from_slice(&0xAEB1_4D6Cu32.to_le_bytes());
                r[0x1C..0x20].copy_from_slice(&(self.base as u32).to_le_bytes());
                r[0x20..0x24].copy_from_slice(&p[18..22]);
                let crc = u32::from(crc16_modbus(&r[..0x30]));
                r[0x30..].copy_from_slice(&crc.to_le_bytes());
                self.erase(self.record, false);
                self.program(self.record, &r[..if half { 0x1C } else { r.len() }]);
            }
            0x07 if self.ignores_restart => {}
            0x07 => {
                // Answers first. Gone from USB a little later, and back after a while.
                self.back_at = Some(self.clock + Duration::from_secs(12));
            }
            other => panic!("never to be sent: {other:x}"),
        }
        a
    }

    fn pass(&mut self, time: Duration) {
        self.clock += time;
        if self.back_at.is_some() {
            self.on_usb = false;
        } else if !self.on_usb && self.running.is_some() && self.is_plugged_in_again {
            self.on_usb = true;
            self.enumeration += 1;
        }
        if self.back_at.is_some_and(|t| t <= self.clock) {
            self.power_on();
        }
    }
}

/// The device behind the interface that the operation uses. Time only passes in here.
pub struct Sim(pub Rc<RefCell<Device>>);

struct Channel(Rc<RefCell<Device>>, u32);

impl Transport for Channel {
    fn send(&mut self, report: &[u8; 64]) -> io::Result<()> {
        assert_eq!(self.1, self.0.borrow().enumeration, "an old node");
        self.0.borrow_mut().receive(report)
    }
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        let mut d = self.0.borrow_mut();
        if !d.on_usb {
            return Err(io::Error::from_raw_os_error(nix::libc::ENODEV));
        }
        let reply = d.replies.pop_front();
        if reply.is_none() {
            d.clock += timeout;
        }
        Ok(reply)
    }
}

impl Bus for Sim {
    fn nodes(&mut self) -> Vec<Node> {
        let d = self.0.borrow();
        let kind = match () {
            () if d.bootloader => Kind::Bootloader,
            () if d.idle => Kind::Idle,
            () => Kind::Config,
        };
        let sysdev = PathBuf::from(format!("a.{}", d.enumeration));
        if d.on_usb { vec![Node { path: "/nowhere/hidraw0".into(), sysdev, kind }] } else { vec![] }
    }
    fn open(&mut self, _: &Node) -> Result<Box<dyn Transport>, String> {
        let n = self.0.borrow().enumeration;
        Ok(Box::new(Channel(self.0.clone(), n)))
    }
    fn pause(&mut self, time: Duration) {
        self.0.borrow_mut().pass(time);
    }
    fn elapsed(&self) -> Duration {
        self.0.borrow().clock
    }
}
