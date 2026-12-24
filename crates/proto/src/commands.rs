//! Command builders and reply parsers of the Ultimate 2 config channel (no I/O).
//!
//! Every builder returns [`Request`]s: a 64-byte OUT report plus the matcher for the reply that
//! acknowledges it. The caller sends one request, reads reports until [`Ack::matches`] accepts
//! one (or `timeout_ms` passes), then sends the next. The vendor DLL re-sends partial writes 2-3
//! times; the device does not need that, send each request once and resend only on timeout.
//!
//! Sources: `protocol-from-code.md` sections 1.3 and 3, captures in `protocol-observed.md`.
//! Bytes after the payload are zero (the app leaves uninitialised 0xCC/leftover bytes there; the
//! device ignores them). Labels: **[V]** verified, **[H]** hypothesis.

use crate::frame::{CH_CONTROLLER, Header, IN_ID, REPORT_LEN, build_out, is_reply};
use crate::macros::{MAX_STEPS, MacroError, STEP_LEN};
use crate::profile::{GamepadMode, LedEffect, MACROS_PER_SLOT, OBJECT_LEN, SLOT_COUNT};

/// Largest payload of a profile read/write chunk. [V]
pub const CHUNK: usize = 45;
/// Largest payload of a macro read/write chunk. [V]
pub const MACRO_CHUNK: usize = 32;
/// Size of the macro step block per macro (one 4 KiB flash block). [V]
pub const MACRO_BLOCK: usize = 4096;
/// Channel of dongle-local commands.
pub const CH_DONGLE: u8 = 0x05;

/// Default wait for a reply.
pub const TIMEOUT_MS: u32 = 1000;
/// Wait for the commit (`06`) and macro erase (`04 01`) acks: the app polls about 4 s. [H]
pub const SLOW_TIMEOUT_MS: u32 = 4000;

/// Which reply acknowledges a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ack {
    /// Channel-4 reply `02 04 04 00 <cmd> <sub>` (also for reads and writes).
    Controller { cmd: u8, sub: u8 },
    /// Channel-4 reply to the calibration commands: like `Controller`, but the length byte [2] is
    /// 04 or 05, because the dongle's ack carries the co-processor's status there (firmware analysis).
    ControllerStatus { cmd: u8, sub: u8 },
    /// The ack to calibrate save (`61`). Firmware 1.09/1.10 builds it with the helper at 0x11428,
    /// which copies the status over the command word: the controller answers
    /// `02 04 04 00 <status> 00`, the `61` is gone (captured over the dongle: `02 04 04 00 05 00`,
    /// 17 ms after the request). The documented `02 04 <status> 00 61 00` is accepted as well.
    CalibrateSaved,
    /// Channel-5 reply `02 05 .. .. <cmd>` (dongle-local).
    Dongle { cmd: u8 },
    /// Reply `02 05 <status u16>` with the header of the request in it (firmware channels). A late reply to
    /// another request has another header.
    Flash { header: [u8; 14] },
    /// The same from the bootloader (see [`crate::update::boot`]): `00 05 <status u16>`.
    Boot { header: [u8; 14] },
    /// The odd answer to `81 05 00 21 01`: `02 22 <fw> ..`.
    ColourVersion,
}

impl Ack {
    /// True if `reply` is the answer to the request that carries this matcher.
    pub fn matches(&self, reply: &[u8]) -> bool {
        match *self {
            Ack::Controller { cmd, sub } => {
                reply.len() >= 6 && reply[2] == 0x04 && reply[3] == 0 && is_reply(reply, cmd, sub)
            }
            Ack::ControllerStatus { cmd, sub } => {
                reply.len() >= 6 && matches!(reply[2], 0x04 | 0x05) && reply[3] == 0 && is_reply(reply, cmd, sub)
            }
            Ack::CalibrateSaved => {
                reply.len() >= 6
                    && reply[0] == IN_ID
                    && reply[1] == 0x04
                    && reply[3] == 0
                    && reply[5] == 0
                    && ((matches!(reply[2], 0x04 | 0x05) && reply[4] == 0x61)
                        || (reply[2] == 0x04 && matches!(reply[4], 0x04 | 0x05)))
            }
            Ack::Dongle { cmd } => reply.len() >= 5 && reply[0] == IN_ID && reply[1] == CH_DONGLE && reply[4] == cmd,
            Ack::Flash { header } => reply.len() >= 18 && reply[..2] == [IN_ID, CH_DONGLE] && reply[4..18] == header,
            Ack::Boot { header } => reply.len() == REPORT_LEN && reply[..2] == [0, CH_DONGLE] && reply[4..18] == header,
            Ack::ColourVersion => reply.len() >= 2 && reply[0] == IN_ID && reply[1] == 0x22,
        }
    }
}

/// One OUT report and how to recognise its acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub report: [u8; REPORT_LEN],
    pub ack: Ack,
    pub timeout_ms: u32,
}

impl Request {
    pub(crate) fn new(report: [u8; REPORT_LEN], ack: Ack) -> Request {
        Request { report, ack, timeout_ms: TIMEOUT_MS }
    }
    pub(crate) fn slow(mut self) -> Request {
        self.timeout_ms = SLOW_TIMEOUT_MS;
        self
    }
}

/// Header-only controller command; `crc_ffff` reproduces the app's `ff ff` in bytes 8..9
/// (commands 14, 20, 40, 41), zero otherwise.
fn simple(cmd: u8, sub: u8, arg: u16, crc_ffff: bool) -> Request {
    let mut r = build_out(Header { channel: CH_CONTROLLER, cmd, sub, arg, ..Header::default() }, &[]);
    if crc_ffff {
        r[8..10].copy_from_slice(&0xFFFFu16.to_le_bytes());
    }
    Request::new(r, Ack::Controller { cmd, sub })
}

// ---- session control -------------------------------------------------------------------

/// `07 00`: enter config mode; wraps every config transaction. [V call, H exact effect]
pub fn enter_config() -> Request {
    simple(0x07, 0, 0, false)
}

/// `07 01`: leave config mode. [V call, H exact effect]
pub fn leave_config() -> Request {
    simple(0x07, 0, 1, false)
}

/// `14 00 <mode> 00`: selects the flash store of the following commits: 1 the one for Bluetooth,
/// anything else the one for 2.4 GHz, which is also the selection after every boot. Reads and writes
/// go to the working copy and ignore it. The app sends it once before reading a profile. [V code]
pub fn select_platform_bank(mode: GamepadMode) -> Request {
    simple(0x14, 0, mode.raw(), true)
}

/// The header names no known profile store, so nobody knows where a commit belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownBank(pub GamepadMode);

impl std::fmt::Display for UnknownBank {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "nothing was saved: the controller does not say where its profiles belong (bank {}); \
             switch it off and on and try again",
            self.0.raw()
        )
    }
}
impl std::error::Error for UnknownBank {}

/// `14 <bank>`, `06 00 23 01`: writes the whole working copy to the flash store of `bank`; the ack
/// can take seconds. [V] `bank` is the `gamepad_mode` just read from the working copy: the firmware
/// notes there which store it was loaded from. The two always go together, because the selection is
/// lost with every restart of the controller, and another program may have left its own. [V code]
pub fn commit(bank: GamepadMode) -> Result<[Request; 2], UnknownBank> {
    match bank {
        GamepadMode::Android | GamepadMode::Windows => {
            Ok([select_platform_bank(bank), simple(0x06, 0, 0x0123, false).slow()])
        }
        _ => Err(UnknownBank(bank)),
    }
}

// ---- profile object ----------------------------------------------------------------------

fn read_chunk(offset: usize, len: usize, total: usize) -> Request {
    // The app's CRC covers its 0xCC fill; we compute it over the zeros we send.
    let r = build_out(
        Header {
            channel: CH_CONTROLLER,
            cmd: 0x02,
            len: len as u16,
            total: total as u32,
            offset: offset as u32,
            ..Header::default()
        },
        &[0u8; CHUNK][..len],
    );
    Request::new(r, Ack::Controller { cmd: 0x02, sub: 0 })
}

/// 36 read requests covering the 1592-byte object (35 x 45 + 17). [V]
pub fn read_object() -> Vec<Request> {
    (0..OBJECT_LEN).step_by(CHUNK).map(|off| read_chunk(off, CHUNK.min(OBJECT_LEN - off), OBJECT_LEN)).collect()
}

/// Reads of the [`read_object`] packets that hold any byte of `ranges` (offset, length): the same
/// requests as for the whole object, only fewer.
pub fn read_object_parts(ranges: &[(usize, usize)]) -> Vec<Request> {
    let hit = |off: usize| ranges.iter().any(|&(o, l)| o < off + CHUNK && off < o + l);
    (0..OBJECT_LEN)
        .step_by(CHUNK)
        .filter(|&off| hit(off))
        .map(|off| read_chunk(off, CHUNK.min(OBJECT_LEN - off), OBJECT_LEN))
        .collect()
}

/// The 20-byte header read (`cur_slot` at data bytes 0..2). [V] The app repeats it 5 times before a full write; once is enough.
pub fn read_header() -> Vec<Request> {
    vec![read_chunk(0, 20, 20)]
}

/// Offset of `cur_slot` in the profile object, the only bytes [`set_active_slot`] can write.
const ACTIVE_OFFSET: u32 = 0x12;

/// `01` partial write of exactly offset 0x12, length 2 (`cur_slot`): switches the active slot at
/// once (the firmware re-applies the mapping after every `01`). `Some(0..=2)` selects a slot,
/// `None` writes 3 ("none"). The firmware does not bounds-check offset or length, so this is the
/// one write builder that takes no offset or data from the caller. Not persistent without
/// [`commit`]. [V code, firmware analysis; never sent to a device]
pub fn set_active_slot(slot: Option<u8>) -> Request {
    let value: u16 = match slot {
        Some(n) => {
            assert!(n < 3, "slot out of range");
            u16::from(n)
        }
        None => 3,
    };
    let r = build_out(
        Header {
            channel: CH_CONTROLLER,
            cmd: 0x01,
            len: 2,
            total: OBJECT_LEN as u32,
            offset: ACTIVE_OFFSET,
            ..Header::default()
        },
        &value.to_le_bytes(),
    );
    Request::new(r, Ack::Controller { cmd: 0x01, sub: 0 })
}

/// `0D`: the effective active slot (read-only, ignores its argument). [V code, firmware analysis]
pub fn active_slot_get() -> Request {
    simple(0x0D, 0, 0, false)
}

/// Value of a `0D` reply (data bytes 18..20): 0/1/2 = that slot, 3 = none, 6 = the selected
/// slot is not valid (defaults apply). [V code for the values, H for the reply position]
pub fn parse_active_slot(reply: &[u8]) -> Option<u16> {
    (reply.len() > 19 && is_reply(reply, 0x0D, 0)).then(|| u16::from_le_bytes([reply[18], reply[19]]))
}

/// Payload of a read reply: `(offset, bytes)`; `None` if `reply` is not a read reply.
pub fn parse_read_reply(reply: &[u8]) -> Option<(usize, &[u8])> {
    if reply.len() < REPORT_LEN || !is_reply(reply, 0x02, 0) {
        return None;
    }
    let len = usize::from(u16::from_le_bytes([reply[6], reply[7]]));
    let offset = u32::from_le_bytes([reply[14], reply[15], reply[16], reply[17]]) as usize;
    (len <= REPORT_LEN - 18).then(|| (offset, &reply[18..18 + len]))
}

/// Reassembles the object from read replies, in any order.
#[derive(Debug, Clone)]
pub struct ObjectReader {
    buf: Box<[u8; OBJECT_LEN]>,
    filled: Box<[bool; OBJECT_LEN]>,
}

impl Default for ObjectReader {
    fn default() -> Self {
        ObjectReader { buf: Box::new([0; OBJECT_LEN]), filled: Box::new([false; OBJECT_LEN]) }
    }
}

impl ObjectReader {
    /// Feeds a reply; returns `true` if it was a read chunk inside the object.
    pub fn push(&mut self, reply: &[u8]) -> bool {
        let Some((off, data)) = parse_read_reply(reply) else { return false };
        if off + data.len() > OBJECT_LEN {
            return false;
        }
        self.buf[off..off + data.len()].copy_from_slice(data);
        self.filled[off..off + data.len()].fill(true);
        true
    }
    /// The object once every byte has arrived.
    pub fn finish(&self) -> Option<[u8; OBJECT_LEN]> {
        self.filled.iter().all(|&f| f).then_some(*self.buf)
    }
}

/// `01` write chunks for `data` placed at `offset` of the 1592-byte object (<= 45 bytes each). [V]
pub fn write_range(offset: usize, data: &[u8]) -> Vec<Request> {
    assert!(offset + data.len() <= OBJECT_LEN, "write outside the object");
    data.chunks(CHUNK)
        .enumerate()
        .map(|(i, c)| {
            let r = build_out(
                Header {
                    channel: CH_CONTROLLER,
                    cmd: 0x01,
                    len: c.len() as u16,
                    total: OBJECT_LEN as u32,
                    offset: (offset + i * CHUNK) as u32,
                    ..Header::default()
                },
                c,
            );
            Request::new(r, Ack::Controller { cmd: 0x01, sub: 0 })
        })
        .collect()
}

/// Full-object write: 36 chunks. Rewrites all three slots. [V]
pub fn write_object(image: &[u8; OBJECT_LEN]) -> Vec<Request> {
    write_range(0, image)
}

/// Bytes accepted according to a write ack (`[6..7]`), `None` if `reply` is no write ack.
pub fn parse_write_ack(reply: &[u8]) -> Option<u16> {
    (reply.len() >= 8 && is_reply(reply, 0x01, 0)).then(|| u16::from_le_bytes([reply[6], reply[7]]))
}

// ---- rumble ----------------------------------------------------------------------------

/// `08`: rumble motors, left strength in the length low byte, right in the high byte (0..255).
/// The firmware answers nothing and runs the motors for its own fixed time, so there is no
/// [`Request`] (no ack to wait for); send `rumble_report(0, 0)` to stop early. Reaches the
/// controller through the dongle's allow-list. [H from firmware analysis, never captured]
pub fn rumble_report(left: u8, right: u8) -> [u8; REPORT_LEN] {
    build_out(
        Header {
            channel: CH_CONTROLLER,
            cmd: 0x08,
            len: u16::from(left) | (u16::from(right) << 8),
            ..Header::default()
        },
        &[],
    )
}

// ---- calibration -------------------------------------------------------------------------

/// What a calibration covers (the argument byte of `60`/`61`). [V code, firmware analysis]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalTarget {
    Both,
    Sticks,
    Triggers,
}

impl CalTarget {
    pub fn arg(self) -> u8 {
        match self {
            CalTarget::Both => 0,
            CalTarget::Sticks => 1,
            CalTarget::Triggers => 2,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            CalTarget::Both => "both",
            CalTarget::Sticks => "sticks",
            CalTarget::Triggers => "triggers",
        }
    }
    pub fn from_name(s: &str) -> Option<CalTarget> {
        [CalTarget::Both, CalTarget::Sticks, CalTarget::Triggers].into_iter().find(|t| t.name() == s)
    }
}

/// How long the `60` ack may take: the chip first samples 32 rest positions of the sticks.
pub const CAL_START_TIMEOUT_MS: u32 = 15_000;

/// `60 00 <arg> 00 00 00 FF FF`: start calibration. The ack comes only after the co-processor
/// answered, i.e. after the rest-position sampling (seconds). From here until `61` the chip
/// holds the sticks neutral. These two builders are the only calibration frames the daemon can
/// produce; the factory/bootloader commands found in the firmware have no builder. [V code]
pub fn calibrate_start(target: CalTarget) -> Request {
    let mut r = simple(0x60, 0, u16::from(target.arg()), true);
    r.ack = Ack::ControllerStatus { cmd: 0x60, sub: 0 };
    r.timeout_ms = CAL_START_TIMEOUT_MS;
    r
}

/// `61 00 <arg> 00 00 00 FF FF`: capture the tracked extremes and save. Status 05 in the ack is
/// the normal success answer (the co-processor reply has no payload). [V code]
pub fn calibrate_save(target: CalTarget) -> Request {
    let mut r = simple(0x61, 0, u16::from(target.arg()), true).slow();
    r.ack = Ack::CalibrateSaved;
    r
}

// ---- LED effect ------------------------------------------------------------------------

/// What the star button sets for "off". The vendor app writes `5` on normal controllers, which is dark there;
/// in the firmware `5` is a Dynamic theme of the Wuchang edition.
const LED_OFF: u8 = 6;

/// `40 00 <effect> 00`: set the LED effect. [V]
pub fn led_effect_set(effect: LedEffect) -> Request {
    let raw = if effect == LedEffect::Off { LED_OFF } else { effect.raw() };
    simple(0x40, 0, u16::from(raw), true)
}

/// `41 00`: read the LED effect. [V]
pub fn led_effect_get() -> Request {
    simple(0x41, 0, 0, true)
}

/// Effect from a `41` reply (data byte 18). [V] Earlier versions and the vendor app leave `5` for "off".
pub fn parse_led_effect(reply: &[u8]) -> Option<LedEffect> {
    (reply.len() > 18 && is_reply(reply, 0x41, 0)).then(|| match reply[18] {
        LED_OFF => LedEffect::Off,
        n => LedEffect::from_raw(n),
    })
}

// ---- device / connection queries -------------------------------------------------------

/// Reply of `00 01`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Firmware, 110 = V1.10.
    pub firmware: u16,
    pub beta: bool,
    /// 0x6012 = controller on cable, 0x6013 = dongle. [V]
    pub pid: u16,
}

impl DeviceInfo {
    pub fn firmware_string(&self) -> String {
        crate::ultimate2::firmware_string(self.firmware)
    }
}

/// `00 01`: info of the directly attached device. [V]
pub fn device_info() -> Request {
    simple(0x00, 0x01, 0, false)
}

pub fn parse_device_info(reply: &[u8]) -> Option<DeviceInfo> {
    (reply.len() >= 24 && is_reply(reply, 0x00, 0x01)).then(|| DeviceInfo {
        firmware: u16::from_le_bytes([reply[18], reply[19]]),
        beta: reply[20] != 0,
        pid: u16::from_le_bytes([reply[22], reply[23]]),
    })
}

/// `05 01`: position of the controller's transport switch (1 = 2.4 GHz/USB, 0 = Bluetooth), not
/// the output mode (X-input/D-input/Switch, picked by a button held at power-on). It selects the
/// profile bank, but only once the controller has restarted, about 1 s after the switch was moved:
/// `gamepad_mode` in the header says which one it works with. [V read, V firmware analysis]
pub fn input_mode() -> Request {
    simple(0x05, 0x01, 0, false)
}

/// Bank from a `05 01` reply: byte 18 = 1 (2.4 GHz/USB) -> bank 3, 0 (Bluetooth) -> bank 1. [V code]
pub fn parse_input_mode(reply: &[u8]) -> Option<GamepadMode> {
    (reply.len() > 18 && is_reply(reply, 0x05, 0x01))
        .then(|| if reply[18] == 1 { GamepadMode::Windows } else { GamepadMode::Android })
}

/// `81 05 08`: PID of the directly attached device (dongle-local channel). [V]
pub fn attached_pid() -> Request {
    let r = build_out(Header { channel: CH_DONGLE, cmd: 0x08, ..Header::default() }, &[]);
    Request::new(r, Ack::Dongle { cmd: 0x08 })
}

pub fn parse_attached_pid(reply: &[u8]) -> Option<u16> {
    (reply.len() >= 20 && Ack::Dongle { cmd: 0x08 }.matches(reply)).then(|| u16::from_le_bytes([reply[18], reply[19]]))
}

/// Reply of `81 05 00 21 01`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColourVersion {
    /// Firmware of the attached device (byte 2), e.g. 0x6A.
    pub firmware: u8,
    /// Colour variant (byte 6): 2 "MM", 3 "XT", 4 "LT" editions. [V code]
    pub colour: u8,
}

/// `81 05 00 21 01`: firmware and colour variant of the attached device. [V]
pub fn colour_version() -> Request {
    let r = build_out(Header { channel: CH_DONGLE, cmd: 0x00, sub: 0x21, arg: 1, ..Header::default() }, &[]);
    Request::new(r, Ack::ColourVersion)
}

pub fn parse_colour_version(reply: &[u8]) -> Option<ColourVersion> {
    (reply.len() >= 7 && Ack::ColourVersion.matches(reply))
        .then(|| ColourVersion { firmware: reply[2], colour: reply[6] })
}

/// `20 01`: is a controller linked to the dongle? [V code]
pub fn linked() -> Request {
    simple(0x20, 0x01, 0, true)
}

/// Linked state of a `20 01` reply: byte 18 == 1; byte 6 is always 1. [V: replies captured over the dongle
/// while the controller restarted had byte 18 = 0, then 1]
pub fn parse_linked(reply: &[u8]) -> Option<bool> {
    (reply.len() > 18 && is_reply(reply, 0x20, 0x01)).then(|| reply[18] == 1)
}

/// `21 01` controller status through the dongle (battery, firmware, colour); parser in
/// [`crate::ultimate2::parse_status`].
pub fn status() -> Request {
    Request::new(crate::ultimate2::status_request(), Ack::Controller { cmd: 0x21, sub: 0x01 })
}

// ---- macros ----------------------------------------------------------------------------

/// The argument of the macro commands. Everything that would reach other data is refused here: the
/// firmware turns bank, slot and offset into a flash address and checks none of them. In the
/// Bluetooth bank the macros of slot 2 lie on the pairings (0x74000) and the radio calibration
/// (0x77000), so only the 2.4 GHz bank is allowed. [V code]
fn macro_arg(mode: GamepadMode, slot: u8, j: u8, steps: usize) -> Result<u16, MacroError> {
    if mode != GamepadMode::Windows {
        return Err(MacroError::WrongBank);
    }
    if usize::from(slot) >= SLOT_COUNT || usize::from(j) >= MACROS_PER_SLOT {
        return Err(MacroError::BadIndex);
    }
    if steps > MAX_STEPS {
        return Err(MacroError::TooManySteps(steps));
    }
    Ok((mode.raw() << 8) | u16::from(slot))
}

/// Padded size of `n` steps as sent: `n * 10` rounded up to 32. [V]
pub fn macro_wire_len(steps: usize) -> usize {
    (steps * 10).div_ceil(MACRO_CHUNK) * MACRO_CHUNK
}

/// `04 01`: erase the 4 KiB step block `j` (0..4) of `slot`; the ack takes about 4 s. [V]
pub fn macro_erase(mode: GamepadMode, slot: u8, j: u8) -> Result<Request, MacroError> {
    let arg = macro_arg(mode, slot, j, 0)?;
    let r = build_out(
        Header {
            channel: CH_CONTROLLER,
            cmd: 0x04,
            sub: 0x01,
            arg,
            len: MACRO_BLOCK as u16, // u32 at [6..9]
            offset: u32::from(j) * MACRO_BLOCK as u32,
            ..Header::default()
        },
        &[],
    );
    Ok(Request::new(r, Ack::Controller { cmd: 0x04, sub: 0x01 }).slow())
}

/// `03 01` write chunks of 32 bytes (CRC per chunk). `steps` is the raw step data (10 bytes per
/// step); it is zero-padded to a multiple of 32 as the device expects. `total` = padded length +
/// `j * 4096`, `offset` = `j * 4096 + pos`. Goes straight to flash. [V code, not yet captured]
pub fn macro_write(mode: GamepadMode, slot: u8, j: u8, steps: &[u8]) -> Result<Vec<Request>, MacroError> {
    let arg = macro_arg(mode, slot, j, steps.len().div_ceil(STEP_LEN))?;
    let base = u32::from(j) * MACRO_BLOCK as u32;
    let mut padded = steps.to_vec();
    padded.resize(steps.len().div_ceil(MACRO_CHUNK) * MACRO_CHUNK, 0);
    let total = padded.len() as u32 + base;
    let requests = padded
        .chunks(MACRO_CHUNK)
        .enumerate()
        .map(|(i, c)| {
            let r = build_out(
                Header {
                    channel: CH_CONTROLLER,
                    cmd: 0x03,
                    sub: 0x01,
                    arg,
                    len: c.len() as u16,
                    total,
                    offset: base + (i * MACRO_CHUNK) as u32,
                },
                c,
            );
            Request::new(r, Ack::Controller { cmd: 0x03, sub: 0x01 })
        })
        .collect();
    Ok(requests)
}

/// `02 01` read chunks (32 bytes) for macro `j` with `max_steps` steps; `total` = steps * 10. [V code]
pub fn macro_read(mode: GamepadMode, slot: u8, j: u8, max_steps: u16) -> Result<Vec<Request>, MacroError> {
    let arg = macro_arg(mode, slot, j, usize::from(max_steps))?;
    let base = u32::from(j) * MACRO_BLOCK as u32;
    let total = usize::from(max_steps) * STEP_LEN;
    let requests = (0..total)
        .step_by(MACRO_CHUNK)
        .map(|pos| {
            let len = MACRO_CHUNK.min(total - pos);
            let r = build_out(
                Header {
                    channel: CH_CONTROLLER,
                    cmd: 0x02,
                    sub: 0x01,
                    arg,
                    len: len as u16,
                    total: total as u32,
                    offset: base + pos as u32,
                },
                &[0u8; MACRO_CHUNK][..len],
            );
            Request::new(r, Ack::Controller { cmd: 0x02, sub: 0x01 })
        })
        .collect();
    Ok(requests)
}

/// Step bytes of a `02 01` reply: `(offset, bytes)`.
pub fn parse_macro_read_reply(reply: &[u8]) -> Option<(usize, &[u8])> {
    if reply.len() < REPORT_LEN || !is_reply(reply, 0x02, 0x01) {
        return None;
    }
    let len = usize::from(u16::from_le_bytes([reply[6], reply[7]]));
    let offset = u32::from_le_bytes([reply[14], reply[15], reply[16], reply[17]]) as usize;
    (len <= MACRO_CHUNK).then(|| (offset, &reply[18..18 + len]))
}

#[cfg(test)]
mod calibrate_tests {
    use super::*;

    const TARGETS: [CalTarget; 3] = [CalTarget::Both, CalTarget::Sticks, CalTarget::Triggers];

    /// Exact wire bytes: `81 04 60 00 aa 00 00 00 FF FF`, zeros after.
    #[test]
    fn frames_are_exactly_the_documented_bytes() {
        for (t, aa) in TARGETS.into_iter().zip(0u8..) {
            for (req, cmd) in [(calibrate_start(t), 0x60), (calibrate_save(t), 0x61)] {
                let mut want = [0u8; REPORT_LEN];
                want[..10].copy_from_slice(&[0x81, 0x04, cmd, 0x00, aa, 0, 0, 0, 0xFF, 0xFF]);
                assert_eq!(req.report, want);
            }
        }
    }

    /// Safety: a bug in the calibration code must not be able to reach the commands that reflash
    /// LED/colour data (`81 05 00 61 01`), reboot into the bootloader (`81 05 00 51 00`) or set
    /// factory mode (`66 AA 64`): only channel 4, command 60 or 61, sub 0, argument 0..2.
    #[test]
    fn builders_cannot_produce_factory_or_bootloader_frames() {
        for t in TARGETS {
            for r in [calibrate_start(t).report, calibrate_save(t).report] {
                assert_eq!((r[0], r[1]), (0x81, CH_CONTROLLER));
                assert!(matches!(r[2], 0x60 | 0x61) && r[3] == 0 && r[4] <= 2);
                assert!(r[5..8].iter().all(|&b| b == 0) && r[8..10] == [0xFF, 0xFF] && r[10..].iter().all(|&b| b == 0));
                assert_ne!(r[1], CH_DONGLE, "channel 5 carries the provisioning commands");
                assert!(!r.windows(3).any(|w| w == [0x66, 0xAA, 0x64]));
            }
        }
    }

    #[test]
    fn status_ack_accepts_04_and_05_only_for_its_command() {
        let ack = calibrate_start(CalTarget::Triggers).ack;
        assert!(ack.matches(&[0x02, 0x04, 0x05, 0x00, 0x60, 0x00]), "captured over the dongle");
        assert!(ack.matches(&[0x02, 0x04, 0x04, 0x00, 0x60, 0x00]));
        assert!(!ack.matches(&[0x02, 0x04, 0x05, 0x00, 0x61, 0x00]));
        assert!(!ack.matches(&[0x02, 0x04, 0x06, 0x00, 0x60, 0x00]));
    }

    /// The save ack as the firmware really sends it: its helper overwrites the `61` with the
    /// status, so waiting for `61` missed every save (the calibration was saved anyway; #57).
    #[test]
    fn save_ack_is_recognised_in_the_firmwares_shifted_layout() {
        let ack = calibrate_save(CalTarget::Both).ack;
        assert!(ack.matches(&[0x02, 0x04, 0x04, 0x00, 0x05, 0x00]), "captured over the dongle");
        assert!(ack.matches(&[0x02, 0x04, 0x04, 0x00, 0x04, 0x00]));
        assert!(ack.matches(&[0x02, 0x04, 0x05, 0x00, 0x61, 0x00]), "the documented layout still counts");
        assert!(!ack.matches(&[0x02, 0x04, 0x05, 0x00, 0x60, 0x00]), "not the start ack");
        assert!(!ack.matches(&[0x02, 0x04, 0x04, 0x00, 0x06, 0x00]), "no other status");
        assert!(!ack.matches(&[0x02, 0x05, 0x04, 0x00, 0x05, 0x00]), "not a dongle reply");
    }
}

#[cfg(test)]
mod active_slot_tests {
    use super::*;

    /// The firmware does not bounds-check `01`: a wrong offset or length corrupts RAM. Whatever
    /// the input, the frame is a write of exactly two bytes at 0x12, with the CRCs from the firmware analysis.
    #[test]
    fn only_offset_0x12_len_2_with_the_documented_crc() {
        let cases = [
            (Some(0), 0u16, [0x01, 0xB0]),
            (Some(1), 1, [0x00, 0x20]),
            (Some(2), 2, [0x00, 0xD0]),
            (None, 3, [0x01, 0x40]),
        ];
        for (slot, value, crc) in cases {
            let r = set_active_slot(slot).report;
            assert_eq!(&r[..8], &[0x81, 0x04, 0x01, 0x00, 0, 0, 2, 0], "cmd 01, length 2");
            assert_eq!(&r[8..10], &crc, "CRC over the two data bytes");
            assert_eq!(&r[10..14], &[0x38, 0x06, 0, 0], "total = object length");
            assert_eq!(&r[14..18], &[0x12, 0, 0, 0], "offset 0x12");
            assert_eq!(&r[18..20], &value.to_le_bytes());
            assert!(r[20..].iter().all(|&b| b == 0));
        }
    }

    #[test]
    #[should_panic(expected = "slot out of range")]
    fn a_slot_above_two_cannot_be_built() {
        set_active_slot(Some(3));
    }

    #[test]
    fn active_slot_read_and_parse() {
        let r = active_slot_get().report;
        assert_eq!(&r[..6], &[0x81, 0x04, 0x0D, 0, 0, 0]);
        let mut reply = [0u8; 64];
        reply[..6].copy_from_slice(&[0x02, 0x04, 0x04, 0x00, 0x0D, 0x00]);
        for v in [0u8, 1, 2, 3, 6] {
            reply[18] = v;
            assert_eq!(parse_active_slot(&reply), Some(u16::from(v)));
        }
        reply[4] = 0x0E;
        assert_eq!(parse_active_slot(&reply), None);
        assert!(active_slot_get().ack.matches(&{
            reply[4] = 0x0D;
            reply
        }));
    }
}
