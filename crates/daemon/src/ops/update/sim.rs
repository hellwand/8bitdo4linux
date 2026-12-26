//! A controller on the cable or a dongle, as far as an update needs it: flash, the commands with the behaviour that
//! the firmware's code has (also its silent omissions), a restart, and everything that can go wrong on the way.
//!
//! The start and the bootloader of the controller are modelled on the code of the two bootloaders: a copy with a valid
//! record is repeated after a power loss, one without is not, an empty first sector ends in reading for hours, and a
//! damaged image can be started. The normal way was seen on a controller, the traps were not.
//!
//! It also has the macro commands, which reach any address, the dongle in between, whose own flash answers on channel 5,
//! what the extra functions make of their records, and the lighting effect that the second chip keeps.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use eightbitdo_proto::crc16_modbus;
use eightbitdo_proto::firmware::{self, Target};
use eightbitdo_proto::update::modules::{self, Contents, Module};

use super::*;

const BANK_A: usize = 0x5000;
const SECTOR: usize = 0x1000;
/// Where the extra functions keep their settings. Empty in a new controller.
pub const SETTINGS: usize = 0x78000;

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
    /// With `original`: that one with these extra functions.
    pub functions: &'static [&'static Module],
    /// And this is their release.
    pub release: u8,
    /// This is a controller, and a dongle 1.06 is at the USB port.
    pub behind_dongle: bool,
    pub controller_linked: bool,
    /// For how many steps of 100 ms no button was pressed on the controller behind the dongle. Above [`Device::limit`] it
    /// is off, and says nothing to the dongle.
    pub unused: u32,
    /// A dongle without a controller, by its USB id.
    pub idle: bool,
    /// In percent: the first answer, and all later ones.
    pub battery: [u8; 2],
    pub second_chip: bool,
    /// The lighting effect. It is kept in the second chip, whatever firmware runs.
    pub effect: u8,
    /// How often that was written. Every time wears the second chip, also with the same value.
    pub effect_writes: usize,
    /// The second chip acknowledges another effect and keeps its own.
    pub keeps_effect: bool,
    /// So many commands for another effect do not get to the second chip, and are acknowledged too.
    pub lost_effects: usize,
    /// So long the second chip reports the effect from before.
    pub saves_effect_for: Duration,
    reported: (u8, Duration),
    /// An effect that the star button chose, and when the second chip hears of it.
    star: Option<(u8, Duration)>,
    /// [`Device::press_star`] at the packet with this number.
    pub star_at: Option<(usize, u8, Duration)>,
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
    /// It reads flash for hours, and only a power loss ends that.
    pub hangs: bool,
    /// LB and RB are pressed at the next restart: it stays in the bootloader and does not look at the record.
    pub buttons_are_pressed: bool,
    pub ignores_install: bool,
    /// It erases nothing on `04` in the bootloader or on `04 01`, and says that all is well.
    pub ignores_erase: bool,
    pub ignores_restart: bool,
    /// The bootloader does not install, and clears the record.
    pub refuses_to_install: bool,
    fault: Option<(usize, Fault)>,
    bad_place: Option<usize>,
    replies: VecDeque<Vec<u8>>,
    late: Vec<Vec<u8>>,
    /// The channel and the command byte of every packet, with 0 as the channel in the bootloader.
    pub got: Vec<(u8, u8)>,
    /// Is called before each packet with its number.
    pub before_packet: Option<Box<dyn FnMut(usize)>>,
}

/// Everything that is not firmware: the bootloader, pairings, profiles, calibration.
fn others() -> &'static Vec<u8> {
    static OTHERS: OnceLock<Vec<u8>> = OnceLock::new();
    OTHERS.get_or_init(|| {
        let mut flash: Vec<u8> = (0..0x80000u32).map(|i| (i * 7 + (i >> 8)) as u8).collect();
        flash[SETTINGS..SETTINGS + SECTOR].fill(0xFF);
        flash
    })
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

/// The address that the firmware makes of bank, slot and offset in a macro command. It checks none of them.
fn macro_place(p: &[u8; 64]) -> usize {
    let (slot, offset) = (usize::from(p[4]), u32::from_le_bytes(p[14..18].try_into().unwrap()) as usize);
    match p[5] {
        3 => (slot + 0x18) * 0x4000 + offset,
        1 => (slot + 0x1B) * 0x4000 + offset,
        _ => 0x60000,
    }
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
            functions: &[],
            release: modules::RELEASE,
            behind_dongle: false,
            controller_linked: false,
            unused: 0,
            idle: target == Target::Dongle,
            battery: [80; 2],
            second_chip: true,
            effect: 3,
            effect_writes: 0,
            keeps_effect: false,
            lost_effects: 0,
            saves_effect_for: Duration::ZERO,
            reported: (0, Duration::ZERO),
            star: None,
            star_at: None,
            on_usb: true,
            is_plugged_in_again: false,
            enumeration: 0,
            clock: Duration::ZERO,
            back_at: None,
            power_loss_in_copy: None,
            second_chip_dies: false,
            bootloader: false,
            hangs: false,
            buttons_are_pressed: false,
            ignores_install: false,
            ignores_erase: false,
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

    pub fn runs_nothing(&self) -> bool {
        self.running.is_none()
    }

    /// What is neither firmware nor the bank for it: every byte has to stay.
    pub fn others_are_untouched(&self) -> bool {
        assert_eq!(self.record + SECTOR, self.base);
        let end = self.base + self.size.next_multiple_of(SECTOR);
        self.flash[..BANK_A] == others()[..BANK_A] && self.flash[end..] == others()[end..]
    }

    /// Of a device without an update: every byte but the settings of the extra functions is as it was, also the firmware.
    pub fn only_the_settings_changed(&self) -> bool {
        let fresh = Device::new(self.target, &[&[0; 28], self.running.as_deref().unwrap_or(&[0; 0x23800])].concat());
        let same = |range: std::ops::Range<usize>| self.flash[range.clone()] == fresh.flash[range];
        same(0..SETTINGS) && same(SETTINGS + SECTOR..self.flash.len())
    }

    /// Does the running firmware call this function? `calls`: the place and our bytes there.
    fn calls(&self, (at, code): (usize, [u8; 4])) -> bool {
        self.running.as_ref().is_some_and(|r| r[at - BANK_A..][..4] == code)
    }

    /// Is this entry in the directory of the running firmware?
    fn has_module(&self, entry: [u8; 4]) -> bool {
        (0xB00C..0xB02C).step_by(4).any(|at| self.calls((at, entry)))
    }

    /// The number of a record with this marker, if it is whole.
    fn number(&self, at: usize, marker: &[u8; 4]) -> Option<u32> {
        let both = self.word(at + 4);
        (self.flash[at..at + 4] == *marker && (both >> 16) + (both & 0xFFFF) == 0xFFFF).then_some(both & 0xFFFF)
    }

    /// After how many steps of 100 ms without a button the running firmware switches off, as its code does it.
    pub fn limit(&self) -> u32 {
        let limit = self.number(SETTINGS, b"OFF1").filter(|l| *l >= 599);
        limit.filter(|_| self.calls((0xF3D0, [0xFB, 0x97, 0x36, 0x9E]))).unwrap_or(8999)
    }

    /// How bright the running firmware makes the Home LED while the controller is linked, of 2000.
    pub fn home_led(&self) -> u32 {
        let light = self.number(SETTINGS + 0x20, b"HOME").filter(|l| *l <= 2000);
        light.filter(|_| self.calls((0xF736, [0xFB, 0x97, 0xE3, 0x9C]))).unwrap_or(2000)
    }

    /// What the running firmware draws on the rings, as the bytes 4 to 13 of a record. `None`: nothing. Version 1 does
    /// not know the effect 5. Since version 3 it also draws with the effects 8 to 12, and what the record is not for has fixed
    /// colours and speeds. Those of the sparks are others since version 4.
    pub fn rings(&self) -> Option<Vec<u8>> {
        const LOOKS: [[u8; 7]; 5] = [
            [26, 0xFF, 0xFF, 0xFF, 0, 0, 0],
            [51, 0x60, 0xFF, 0, 0, 0, 0x10],
            [77, 0xE0, 0xFF, 0xA0, 0x02, 0x08, 0],
            [38, 0xFF, 0, 0x20, 0, 0x18, 0],
            [38, 0xC0, 0x40, 0xFF, 0, 0, 0x10],
        ];
        let at = SETTINGS + 0xE0;
        let (values, check) = (&self.flash[at + 4..at + 14], self.half(at + 14));
        let last = if self.has_module([8, 1, 0x00, 0xC0]) { 4 } else { 5 };
        let sum: usize = values.iter().map(|&b| usize::from(b)).sum();
        let whole = self.flash[at..at + 4] == *b"RNG1" && sum + check == 0xFFFF && (1..=last).contains(&values[0]);
        if !whole || !self.calls((0xD986, [0xFE, 0x97, 0x3B, 0x9B])) {
            return None;
        }
        let kind = match self.effect {
            7 => values[0],
            n @ 8..=12 if self.has_star() => n - 7,
            _ => return None,
        };
        if kind == values[0] {
            return Some(values.to_vec());
        }
        let [speed, colours @ ..] = match kind {
            3 if self.has_module([8, 3, 0x00, 0xC0]) => [77, 0xC0, 0x40, 0xFF, 0, 0x08, 0x08],
            _ => LOOKS[usize::from(kind) - 1],
        };
        Some([&[kind, speed, values[2], 0], &colours[..]].concat())
    }

    /// Does the star button go through the effects of the ring light?
    fn has_star(&self) -> bool {
        [3, 4].iter().any(|v| self.has_module([8, *v, 0x00, 0xC0]))
    }

    /// The star button was pressed until `effect` was there. The second chip hears of it after `later`.
    pub fn press_star(&mut self, effect: u8, later: Duration) {
        assert!(self.has_star());
        self.star = Some((effect, self.clock + later));
    }

    /// Lets time pass, as if nobody asked anything.
    pub fn wait(&mut self, time: Duration) {
        self.clock += time;
        self.hear_of_star();
    }

    fn hear_of_star(&mut self) {
        if let Some((effect, _)) = self.star.take_if(|(_, at)| *at <= self.clock) {
            self.reported = (self.effect, self.clock + self.saves_effect_for);
            self.effect = effect;
        }
    }

    fn word(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.flash[at..at + 4].try_into().unwrap())
    }

    pub fn update_waits(&self) -> bool {
        let crc = u32::from(crc16_modbus(&self.flash[self.record..self.record + 0x30]));
        self.word(self.record + 0x18) == 0xAEB1_4D6C && self.word(self.record + 0x30) == crc
    }

    fn version(&self) -> u16 {
        self.original.unwrap_or(self.half(BANK_A + 2) as u16)
    }

    fn half(&self, at: usize) -> usize {
        usize::from(u16::from_le_bytes([self.flash[at], self.flash[at + 1]]))
    }

    /// The byte sum of an image without its last bytes, and behind it what it should be. `None`: the length is the one of
    /// an erased sector, and it reads for hours.
    fn sum_is_right(&self, start: usize, len: usize, without: usize) -> Option<bool> {
        let sum = |len: usize| self.flash[start..start + len].iter().map(|&b| u32::from(b)).sum::<u32>();
        (len <= 0x20000).then(|| self.word(start + len) == sum(len.saturating_sub(without)))
    }

    /// The same for the main image in a bank. The length is always the one in bank A.
    fn main_is_right(&self, bank: usize) -> Option<bool> {
        if self.flash[BANK_A + 0x1E] == 0 {
            return Some(true);
        }
        let len = self.word(BANK_A + 0x18) as usize;
        self.sum_is_right(bank, len, 4)
    }

    /// Copies what the record says to bank A, the first sector last. `false`: the power went.
    fn copy(&mut self, source: usize, size: usize) -> bool {
        if self.half(source + 0x1C) != usize::from(self.target.pid()) {
            return true; // without having done anything
        }
        let sectors = size.div_ceil(SECTOR);
        self.flash[BANK_A..BANK_A + sectors * SECTOR].fill(0xFF);
        for (done, i) in (1..sectors).chain([0]).enumerate() {
            let from = source + i * SECTOR;
            let lost = self.power_loss_in_copy.take_if(|n| *n == done).is_some();
            self.flash.copy_within(from..from + if lost { SECTOR / 2 } else { SECTOR }, BANK_A + i * SECTOR);
            if lost {
                return false;
            }
        }
        self.second_chip = !self.second_chip_dies;
        self.original = None;
        true
    }

    /// Power off and on again. The user does that, or the restart command.
    pub fn power_on(&mut self) {
        (self.running, self.on_usb, self.back_at, self.hangs) = (None, false, None, false);
        (self.fault, self.unused) = (None, 0);
        self.replies.clear();
        self.late.clear();
        self.bootloader = std::mem::take(&mut self.buttons_are_pressed);
        if self.bootloader || self.start() {
            self.enumeration += 1;
            self.on_usb = true;
        }
    }

    /// What the bootloaders do without LB and RB, in their order and with their traps. `false`: not on USB after it.
    fn start(&mut self) -> bool {
        let mut record = self.flash[self.record..self.record + 0x34].to_vec();
        if u32::from(crc16_modbus(&record[..0x30])).to_le_bytes() != record[0x30..] {
            record.fill(0);
        }
        let word = |at: usize| u32::from_le_bytes(record[at..at + 4].try_into().unwrap()) as usize;
        let (waits, source, size) = (word(0x18) == 0xAEB1_4D6C, word(0x1C), word(0x20));
        if waits {
            assert_eq!((source, size), (self.base, self.size), "nobody knows what such a record does");
            if !self.refuses_to_install && !self.copy(source, size) {
                return false;
            }
            record[0x18..0x1C].fill(0);
            let crc = u32::from(crc16_modbus(&record[..0x30]));
            record[0x30..].copy_from_slice(&crc.to_le_bytes());
            self.erase(self.record, false);
            self.program(self.record, &record);
        }
        let Some(mut right) = self.main_is_right(BANK_A) else {
            self.hangs = true;
            return false;
        };
        if !right && self.main_is_right(self.base) == Some(true) {
            // Without a "waiting" for the case that the power goes, and what came of it is not looked at. An empty record
            // says 0 for all, so nothing is copied, and what is damaged is started.
            if !self.copy(source, size) {
                return false;
            }
            right = true;
        }
        if right && self.target != Target::Dongle {
            let second = BANK_A + self.word(BANK_A + 0x18) as usize + 4;
            match self.sum_is_right(second, self.word(second + 0x14) as usize, 0) {
                Some(ok) => right = ok,
                None => {
                    self.hangs = true;
                    return false;
                }
            }
        }
        let starts = right
            && !matches!(self.word(BANK_A + 2), 0 | u32::MAX)
            && self.half(BANK_A + 0x1C) == usize::from(self.target.pid())
            && self.flash[BANK_A + 8..BANK_A + 12] == *b"KNLT"
            && self.half(BANK_A + 0x0C) * 16 <= 0x7200;
        self.bootloader = !starts;
        self.running = starts.then(|| self.flash[BANK_A..BANK_A + self.size].to_vec());
        true
    }

    /// As if the user pressed LB and RB while the cable is plugged in.
    pub fn enter_bootloader(&mut self) {
        self.buttons_are_pressed = true;
        self.power_on();
    }

    /// The cable of a device that was not switched off.
    pub fn plug_in(&mut self) {
        assert!(!self.on_usb && (self.bootloader || self.running.is_some()));
        self.fault = None;
        self.on_usb = true;
        self.enumeration += 1;
    }

    /// Something that happened to the flash before.
    pub fn put(&mut self, at: usize, data: &[u8]) {
        self.flash[at..at + data.len()].copy_from_slice(data);
    }

    pub fn flash(&self, range: std::ops::Range<usize>) -> &[u8] {
        &self.flash[range]
    }

    /// The record that `c4` writes, or `half` of it.
    pub fn write_record(&mut self, size: u32, version: u32, half: bool) {
        let mut r = [0u8; 0x34];
        for (at, v) in [(0x0C, version), (0x18, 0xAEB1_4D6C), (0x1C, self.base as u32), (0x20, size)] {
            r[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        let crc = u32::from(crc16_modbus(&r[..0x30]));
        r[0x30..].copy_from_slice(&crc.to_le_bytes());
        self.erase(self.record, false);
        self.program(self.record, &r[..if half { 0x1C } else { r.len() }]);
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
        (self.running, self.bootloader) = (None, false);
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
        if let Some((_, effect, later)) = self.star_at.take_if(|(at, ..)| *at == n) {
            self.press_star(effect, later);
        }
        let boot = self.bootloader;
        self.got.push(if boot { (0, p[1]) } else { (p[1], p[2]) });
        let for_controller = p[1] == 6 || p[1] == 4 && p[2] != 0x00;
        if self.behind_dongle && for_controller && self.unused > self.limit() {
            return Ok(());
        }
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
            && p[if boot { 1 } else { 2 }] == 0x03
        {
            let (base, at) = if boot { (0, 13) } else { (self.base, 14) };
            let place = base + u32::from_le_bytes(p[at..at + 4].try_into().unwrap()) as usize;
            self.bad_place = Some(if !boot && p[1] == 4 { macro_place(p) + 4 } else { place });
            let reply = self.execute(p, false, false);
            self.replies.push_back(reply);
            if !always {
                self.bad_place = None;
            }
            return Ok(());
        }
        let reply = self.execute(p, refused, half);
        if boot && self.back_at.is_some() {
            // It restarts before it acknowledges the packet.
            self.on_usb = false;
            return Err(io::Error::from_raw_os_error(nix::libc::EPROTO));
        }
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
        if self.bootloader {
            return self.execute_boot(p, refused, half);
        }
        assert_eq!(p[0], 0x81);
        let u32_at = |i: usize| u32::from_le_bytes(p[i..i + 4].try_into().unwrap());
        let len = usize::from(u16::from_le_bytes([p[6], p[7]]));
        let mut a = vec![0u8; 64];
        if p[1] == 4 {
            a[..6].copy_from_slice(&[2, 4, 4, 0, p[2], p[3]]);
            match (p[2], p[3], self.target) {
                (0x41, 0, Target::ControllerOnCable) => {
                    self.hear_of_star();
                    let (old, until) = self.reported;
                    a[18] = if self.clock < until { old } else { self.effect };
                }
                (0x40, 0, Target::ControllerOnCable) => {
                    self.hear_of_star();
                    if !refused {
                        // The module forgets the press, whatever becomes of the command.
                        self.star = None;
                    }
                    if !refused && self.lost_effects > 0 {
                        self.lost_effects -= 1;
                    } else if !refused && self.second_chip {
                        self.effect_writes += 1;
                        self.reported = (self.effect, self.clock + self.saves_effect_for);
                        self.effect = if self.keeps_effect { self.effect } else { p[4] };
                    }
                }
                (0x00, 1, _) => {
                    let (version, pid) =
                        if self.behind_dongle { (106, 0x6013) } else { (self.version(), self.target.pid()) };
                    a[18..20].copy_from_slice(&version.to_le_bytes());
                    a[22..24].copy_from_slice(&pid.to_le_bytes());
                }
                // They acknowledge everything, and check neither the place nor the CRC.
                (0x04, 1, Target::ControllerOnCable) if !refused && !self.ignores_erase => {
                    self.erase(macro_place(p), half)
                }
                (0x03, 1, Target::ControllerOnCable) if !refused => {
                    self.program(macro_place(p), &p[18..18 + if half { 5 } else { len }]);
                }
                (0x04 | 0x03, 1, _) => {}
                (0x21, 1, Target::ControllerOnCable) => {
                    a[19..21].copy_from_slice(&self.version().to_le_bytes());
                    a[18] = self.battery[0];
                    self.battery[0] = self.battery[1];
                }
                (0x20, 1, Target::Dongle) => a[18] = u8::from(self.controller_linked),
                other => panic!("not a command for this: {other:x?}"),
            }
            if refused || matches!(p[2], 0x40 | 0x41) && !self.second_chip {
                a[4] = 0xFF; // no answer to this
            }
            return a;
        }
        assert_eq!(p[3], 0, "nothing like 51 00 or 61 01");
        assert!(p[1] == 5 || p[1] == 6 && self.behind_dongle, "nothing over the radio");
        a[..5].copy_from_slice(&[2, 5, u8::from(refused), 0, p[2]]);
        a[6..18].copy_from_slice(&p[6..18]);
        if refused {
            return a;
        }
        if self.behind_dongle {
            assert!(matches!(p[2], 0x05 | 0xC3), "over the radio only reading");
            if p[1] == 5 {
                // The dongle answers. Nobody has tried what it has there; empty is the most dangerous answer.
                let empty = [0xFF; SECTOR];
                match p[2] {
                    0x05 => a[18..18 + len].copy_from_slice(&empty[..len]),
                    _ => {
                        let (crc, sum) = sums_of(&empty);
                        a[18..20].copy_from_slice(&crc.to_le_bytes());
                        a[20..24].copy_from_slice(&sum.to_le_bytes());
                    }
                }
                return a;
            }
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
                let builds = self.original.map(|v| firmware::builds(self.target, v)).unwrap_or_default();
                let release = if self.functions.is_empty() { 0 } else { self.release };
                let has = Contents { functions: self.functions, release };
                let build = builds.into_iter().find(|b| b.has == has);
                let blocks = build.map(|b| b.blocks).unwrap_or_default();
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
                self.write_record(u32_at(18), u32_at(22), half);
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

    /// In the bootloader. The addresses are absolute, and only the first 0x5000 bytes are safe.
    fn execute_boot(&mut self, p: &[u8; 64], refused: bool, half: bool) -> Vec<u8> {
        assert_eq!((p[0], p[2], p[3], p[4]), (5, 0, 0, 0));
        let u32_at = |i: usize| u32::from_le_bytes(p[i..i + 4].try_into().unwrap()) as usize;
        let (len, address) = (usize::from(u16::from_le_bytes([p[5], p[6]])), u32_at(13));
        let mut a = vec![0u8; 64];
        a[..5].copy_from_slice(&[0, 5, u8::from(refused), 0, p[1]]);
        a[6..18].copy_from_slice(&p[5..17]);
        if p[1] != 0x05 && p[1] != 0x03 {
            a[6..8].fill(0);
            a[10..14].fill(0);
        }
        if refused {
            return a;
        }
        let ours = self.target != Target::Dongle && (self.record..self.base + 0x24000).contains(&address);
        match p[1] {
            0x08 => {
                (a[6], a[10]) = (2, 2);
                a[18..20].copy_from_slice(&self.target.pid().to_le_bytes());
            }
            0x05 => {
                assert!((1..=46).contains(&len));
                a[18..18 + len].copy_from_slice(&self.flash[address..address + len]);
            }
            0x04 => {
                assert!(ours && u32_at(9) == SECTOR && address.is_multiple_of(SECTOR), "erases {address:#x}");
                if !self.ignores_erase {
                    self.erase(address, half);
                }
            }
            0x03 => {
                assert!(ours && (1..=46).contains(&len), "writes {address:#x}");
                if crc16_modbus(&p[17..17 + len]).to_le_bytes() == p[7..9] {
                    self.program(address, &p[17..17 + if half { len / 2 } else { len }]);
                } else {
                    a[2] = 1;
                }
            }
            0x07 if self.ignores_restart => {}
            0x07 => self.back_at = Some(self.clock + Duration::from_secs(5)),
            other => panic!("never to be sent to the bootloader: {other:x}"),
        }
        a
    }

    fn pass(&mut self, time: Duration) {
        self.clock += time;
        if self.back_at.is_some() {
            self.on_usb = false;
        } else if !self.on_usb && (self.running.is_some() || self.bootloader) && self.is_plugged_in_again {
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
    fn pause(&mut self, time: Duration) {
        self.0.borrow_mut().clock += time;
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
