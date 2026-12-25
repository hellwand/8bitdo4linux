//! Device operations behind the profile / settings / macro / rumble socket commands.
//!
//! Everything here runs inside the worker thread, over a [`Transport`] (the hidraw node in
//! production, an in-memory controller in the tests). One rule governs all of it: one request at
//! a time, wait for its acknowledgement, and on a missing acknowledgement stop and report. The
//! dongle may be stuck, so nothing is ever retried. Every write is read back and compared.

use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use eightbitdo_proto::commands::{self, CalTarget, ObjectReader, Request, UnknownBank};
use eightbitdo_proto::home_led::HomeLed;
use eightbitdo_proto::macros::{self, MacroUpload, steps_from_wire};
use eightbitdo_proto::plan::{self, Diff, PlanKind};
use eightbitdo_proto::profile::{
    Colour, Config, GamepadMode, LedEffect, MACROS_PER_SLOT, MacroRecord, Marker, OBJECT_LEN, RecordKind, Rumble,
    SLOT_COUNT, Slot, slot_marker_offset,
};
use eightbitdo_proto::rings;
use eightbitdo_proto::switch_off::SwitchOff;
use eightbitdo_proto::update::{UpdateFile, modules};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use serde_json::{Value, json};

/// Longest rumble test accepted.
pub const MAX_RUMBLE_MS: u64 = 5000;

/// Progress callback: phase, steps done, steps total.
pub type Sink<'a> = dyn FnMut(&str, usize, usize) + 'a;
/// Owned progress callback handed to the worker.
pub type BoxedSink = Box<dyn FnMut(&str, usize, usize) + Send>;

/// Report-level I/O with the config channel.
pub trait Transport {
    fn send(&mut self, report: &[u8; 64]) -> io::Result<()>;
    /// The next incoming report, `None` if none arrives within `timeout`.
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>>;
    /// Lets the controller do something.
    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// A hidraw node.
pub struct HidrawTransport(pub File);

impl Transport for HidrawTransport {
    fn send(&mut self, report: &[u8; 64]) -> io::Result<()> {
        io::Write::write_all(&mut self.0, report)
    }
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        let ms = u16::try_from(timeout.as_millis()).unwrap_or(u16::MAX);
        let mut fds = [PollFd::new(self.0.as_fd(), PollFlags::POLLIN)];
        if poll(&mut fds, PollTimeout::from(ms)).map_err(io::Error::from)? == 0 {
            return Ok(None);
        }
        let mut buf = [0u8; 64];
        let n = io::Read::read(&mut self.0, &mut buf)?;
        Ok(Some(buf[..n].to_vec()))
    }
}

/// A hidraw node without report ids, as the bootloader has it: there the kernel wants a 0 in front.
pub struct BootTransport(pub HidrawTransport);

impl Transport for BootTransport {
    fn send(&mut self, report: &[u8; 64]) -> io::Result<()> {
        io::Write::write_all(&mut self.0.0, &[&[0], &report[..]].concat())
    }
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        self.0.recv(timeout)
    }
}

/// How far the writes of an operation got; it tells what a failure left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reached {
    /// Nothing was written.
    Nothing,
    /// The working copy was written, maybe only in part, and no commit was sent for it.
    WorkingCopy,
    /// The commit was sent, but nothing says that it was done.
    Commit,
    /// The commit was acknowledged.
    Flash,
}

/// A transport that notes how far the writes got, and where they belong.
pub struct Traced<'a> {
    pub t: &'a mut dyn Transport,
    pub reached: Reached,
    /// The profile store that the working copy belongs to, as last read.
    pub bank: Option<GamepadMode>,
    /// The configuration as read so far.
    seen: ObjectReader,
    /// What the flash holds while a second write follows the first commit (a macro upload), which was
    /// read back in between.
    pub flash: Option<Config>,
}

impl<'a> Traced<'a> {
    pub fn new(t: &'a mut dyn Transport) -> Self {
        Traced { t, reached: Reached::Nothing, bank: None, seen: ObjectReader::default(), flash: None }
    }
}

impl Transport for Traced<'_> {
    fn send(&mut self, report: &[u8; 64]) -> io::Result<()> {
        if self.reached == Reached::Flash && (report[2], report[3]) == (0x01, 0) {
            self.flash = self.seen.finish().map(|image| Config::parse(&image));
        }
        self.reached = match (report[2], report[3]) {
            (0x01, 0) => Reached::WorkingCopy,
            (0x06, 0) => Reached::Commit,
            // Each request waits for the acknowledgement of the one before (see `execute`).
            _ if self.reached == Reached::Commit => Reached::Flash,
            _ => self.reached,
        };
        self.t.send(report)
    }
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        let r = self.t.recv(timeout)?;
        r.iter().for_each(|r| _ = self.seen.push(r));
        if let Some((0, d)) = r.as_deref().and_then(commands::parse_read_reply)
            && let Some(h) = Header::parse(d)
        {
            self.bank = Some(h.bank);
        }
        Ok(r)
    }
    fn pause(&mut self, time: Duration) {
        self.t.pause(time);
    }
}

/// The first 20 bytes of the configuration.
struct Header {
    /// Marker per slot.
    slots: [Marker; SLOT_COUNT],
    /// Which profile store the working copy was loaded from. The firmware writes it at power-on.
    bank: GamepadMode,
    /// `cur_slot` (what the vendor app uses as "current slot").
    active: u16,
}

impl Header {
    fn parse(d: &[u8]) -> Option<Header> {
        let d = d.first_chunk::<20>()?;
        let marker = |s| {
            let at = slot_marker_offset(s);
            Marker(u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]))
        };
        Some(Header {
            slots: std::array::from_fn(marker),
            bank: GamepadMode::from_raw(u16::from_le_bytes([d[16], d[17]])),
            active: u16::from_le_bytes([d[18], d[19]]),
        })
    }
}

/// A failed operation; `code` is a socket error code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpError {
    pub code: &'static str,
    pub msg: String,
}

impl OpError {
    pub fn bad_args(msg: impl Into<String>) -> Self {
        Self { code: "bad_args", msg: msg.into() }
    }
    pub fn device(msg: impl Into<String>) -> Self {
        Self { code: "device_error", msg: msg.into() }
    }
    /// `wait`: until the controller may be asked something.
    pub fn just_linked(wait: Duration) -> Self {
        let msg = format!("the controller linked just now; try again in {} s", wait.as_secs() + 1);
        Self { code: "device_busy", msg }
    }
    /// The controller is in D-input mode.
    pub fn read_only() -> Self {
        let msg = "settings are not available in D-input mode; hold Home until the controller is off, \
                   then press Home alone to switch it on in X-input mode";
        Self { code: "read_only_mode", msg: msg.into() }
    }
}

impl From<UnknownBank> for OpError {
    fn from(e: UnknownBank) -> Self {
        OpError::device(e.to_string())
    }
}

impl From<io::Error> for OpError {
    fn from(e: io::Error) -> Self {
        OpError::device(format!("device I/O: {e}"))
    }
}

/// What an operation tells the worker besides the JSON result.
#[derive(Debug, Default)]
pub struct Outcome {
    pub result: Value,
    /// The configuration as last seen on the device (after the operation).
    pub config: Option<Config>,
    /// The active slot, when only that was read.
    pub active: Option<u16>,
    /// The LED effect, when it was read or written.
    pub led: Option<LedEffect>,
    /// The device content was changed.
    pub changed: bool,
    /// ... but only the controller's working copy: without a commit the change ends at power-off.
    pub uncommitted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Which {
    Slot(usize),
    All,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    ProfileList,
    ProfileActive,
    /// Switches the active slot (`None` = none); `persist` also commits it to flash.
    ProfileActivate {
        slot: Option<u8>,
        persist: bool,
    },
    ProfileGet(Which),
    ProfileSet(usize, Box<Slot>),
    ProfileDelete(usize),
    SettingsSet(usize, Value),
    /// `SettingsSet` without the flash commit: the controller uses the values at once. The worker
    /// commits a little later, or with `hold` only when something else makes it.
    SettingsTry {
        slot: usize,
        patch: Value,
        hold: bool,
    },
    /// Commits what the controller holds (see `SettingsTry`).
    SettingsCommit,
    LedGet,
    LedSet(LedEffect),
    /// The switch-off time, only with the extra function for it (see [`extra`]).
    SwitchOffGet,
    /// `None`: the standard.
    SwitchOffSet(Option<SwitchOff>),
    /// The brightness of the Home LED, the same way.
    HomeLedGet,
    HomeLedSet(Option<HomeLed>),
    /// The ring light, the same way.
    RingsGet,
    RingsSet(extra::RingsWant),
    /// To the effect from before, which the worker remembers.
    RingsOff,
    /// Erases what is not whole among these settings, with `true`; else it only looks.
    ExtraRepair(bool),
    MacroUpload(Box<MacroUpload>),
    MacroRead(u8, u8),
    /// Removes a macro from its profile.
    MacroDelete(u8, u8),
    RumbleTest {
        left: u8,
        right: u8,
        ms: u64,
    },
    /// Runs the motors for as long as it is repeated; the worker stops them if it is not (see
    /// `worker::RUMBLE_HOLD`). Returns at once.
    ///
    /// `full`: as if the active profile had both motors saved at the highest level. The controller
    /// multiplies with the saved levels, so the worker replaces them in its working copy, never in
    /// its flash, until the motors stop (see `worker::Dev::raise`).
    RumbleHold {
        left: u8,
        right: u8,
        full: bool,
    },
    /// Starts a calibration session (the worker keeps it, see `worker::Dev::calibration`).
    CalibrateStart(CalTarget),
    /// Saves the session's calibration. The target is not on the wire of the request: the
    /// worker fills in the session's (`None` = no session, refused).
    CalibrateSave(Option<CalTarget>),
    /// Ends the session in the daemon; sends nothing to the controller (handled by the worker).
    CalibrateAbort,
    /// The versions of controller and dongle; the worker knows most of it (see `worker::Dev::firmware`).
    Firmware,
    /// Compares the running firmware with the vendor's (see [`firmware::compare`]).
    FirmwareCompare,
    /// Installs a firmware file (see [`update`]); the worker does it, for it is not about one of its devices.
    FirmwareInstall(update::Install),
    /// Looks at a controller that is in its bootloader, and brings it out of there.
    FirmwareRecover(update::Recover),
    /// Clears all slots, motion and lighting (never touches calibration).
    Reset,
}

impl Op {
    /// Does it leave the controller's content alone, whether it works or not?
    pub fn only_reads(&self) -> bool {
        matches!(
            self,
            Op::ProfileList
                | Op::ProfileActive
                | Op::ProfileGet(_)
                | Op::LedGet
                | Op::SwitchOffGet
                | Op::HomeLedGet
                | Op::RingsGet
                | Op::ExtraRepair(false)
                | Op::MacroRead(..)
                | Op::RumbleTest { .. }
                | Op::RumbleHold { .. }
                | Op::SettingsCommit
                | Op::Firmware
                | Op::FirmwareCompare
                | Op::FirmwareInstall(_)
                | Op::FirmwareRecover(_)
        )
    }

    /// Does it need the [`update::Gate`]?
    pub fn is_update(&self) -> bool {
        matches!(self, Op::FirmwareInstall(_) | Op::FirmwareRecover(_))
    }

    /// Does it replace settings by those of a client for good? With `--live` a client goes on from what it
    /// wrote before, and takes nothing back.
    pub fn replaces_settings(&self) -> bool {
        matches!(self, Op::ProfileSet(..) | Op::SettingsSet(..))
    }

    /// Does it end with a commit? If there is nothing to write none is sent; see `Dev::run_op`.
    pub fn commits(&self) -> bool {
        matches!(
            self,
            Op::ProfileSet(..)
                | Op::ProfileDelete(_)
                | Op::ProfileActivate { persist: true, .. }
                | Op::SettingsSet(..)
                | Op::SettingsCommit
                | Op::MacroUpload(_)
                | Op::MacroDelete(..)
                | Op::Reset
        )
    }
}

fn slot_arg(s: &str) -> Result<usize, OpError> {
    s.parse::<usize>().ok().filter(|&n| n < SLOT_COUNT).ok_or_else(|| OpError::bad_args("slot must be 0, 1 or 2"))
}

fn json_arg<T: serde::de::DeserializeOwned>(what: &str, s: &str) -> Result<T, OpError> {
    serde_json::from_str(s).map_err(|e| OpError::bad_args(format!("{what}: {e}")))
}

fn num_arg<T: std::str::FromStr>(what: &str, s: &str) -> Result<T, OpError> {
    s.parse().map_err(|_| OpError::bad_args(format!("{what}: not a valid number: {s}")))
}

/// Parses the `args` of a request. `Ok(None)`: not a device operation.
pub fn parse(args: &[String]) -> Result<Option<Op>, OpError> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let arity = |n: usize| {
        if a.len() == n {
            Ok(())
        } else {
            Err(OpError::bad_args(format!("{} {}: expected {} arguments", a[0], a.get(1).unwrap_or(&""), n - 2)))
        }
    };
    Ok(Some(match a.as_slice() {
        ["profile", "list", ..] => {
            arity(2)?;
            Op::ProfileList
        }
        ["profile", "active", ..] => {
            arity(2)?;
            Op::ProfileActive
        }
        ["profile", "activate", ..] => {
            let persist = match a.as_slice() {
                [_, _, _] => false,
                [_, _, _, "--persist"] => true,
                _ => return Err(OpError::bad_args("profile activate: expected <0|1|2|none> [--persist]")),
            };
            let slot = if a[2] == "none" { None } else { Some(slot_arg(a[2])? as u8) };
            Op::ProfileActivate { slot, persist }
        }
        ["profile", "get", ..] => {
            arity(3)?;
            Op::ProfileGet(if a[2] == "all" { Which::All } else { Which::Slot(slot_arg(a[2])?) })
        }
        ["profile", "set", ..] => {
            arity(4)?;
            Op::ProfileSet(slot_arg(a[2])?, Box::new(json_arg("slot JSON", a[3])?))
        }
        ["profile", "delete", ..] => {
            arity(3)?;
            Op::ProfileDelete(slot_arg(a[2])?)
        }
        ["settings", "set", ..] => {
            let hold = match a.last() {
                Some(&"--live") => Some(false),
                Some(&"--no-commit") => Some(true),
                _ => None,
            };
            arity(4 + usize::from(hold.is_some()))?;
            let patch: Value = json_arg("merge patch", a[3])?;
            if !patch.is_object() {
                return Err(OpError::bad_args("merge patch must be a JSON object"));
            }
            let slot = slot_arg(a[2])?;
            match hold {
                Some(hold) => Op::SettingsTry { slot, patch, hold },
                None => Op::SettingsSet(slot, patch),
            }
        }
        ["settings", "commit", ..] => {
            arity(2)?;
            Op::SettingsCommit
        }
        ["settings", "led", ..] => {
            arity(3)?;
            match a[2] {
                "get" => Op::LedGet,
                "dynamic" => Op::LedSet(LedEffect::Dynamic),
                "hotwheel" => Op::LedSet(LedEffect::Hotwheel),
                "custom" => Op::LedSet(LedEffect::Custom),
                "off" => Op::LedSet(LedEffect::Off),
                other => {
                    return Err(OpError::bad_args(format!(
                        "unknown LED effect {other}; use get, dynamic, hotwheel, custom or off"
                    )));
                }
            }
        }
        ["settings", "switch-off", rest @ ..] => match rest {
            ["get"] => Op::SwitchOffGet,
            ["default"] => Op::SwitchOffSet(None),
            ["set", "never"] => Op::SwitchOffSet(Some(SwitchOff::NEVER)),
            ["set", minutes] => {
                let time = minutes.parse().ok().and_then(SwitchOff::after);
                let max = SwitchOff::MAX_MINUTES;
                let bad =
                    || OpError::bad_args(format!("the switch-off time must be 1 to {max} full minutes, or never"));
                Op::SwitchOffSet(Some(time.ok_or_else(bad)?))
            }
            _ => return Err(OpError::bad_args("usage: settings switch-off get | set <minutes>|never | default")),
        },
        ["settings", "home-led", rest @ ..] => match rest {
            ["get"] => Op::HomeLedGet,
            ["default"] => Op::HomeLedSet(None),
            ["set", percent] => {
                let light = percent.parse().ok().and_then(HomeLed::new);
                let bad = || OpError::bad_args("the brightness of the Home LED must be 0 to 100 (percent)");
                Op::HomeLedSet(Some(light.ok_or_else(bad)?))
            }
            _ => return Err(OpError::bad_args("usage: settings home-led get | set <0-100> | default")),
        },
        ["settings", "rings", rest @ ..] => match rest {
            ["get"] => Op::RingsGet,
            ["off"] => Op::RingsOff,
            ["set", kind, flags @ ..] => Op::RingsSet(rings_want(kind, flags)?),
            _ => return Err(OpError::bad_args(RINGS_USAGE)),
        },
        ["settings", "extra", rest @ ..] => match rest {
            ["repair"] => Op::ExtraRepair(false),
            ["repair", "--confirm"] => Op::ExtraRepair(true),
            _ => return Err(OpError::bad_args("usage: settings extra repair [--confirm]")),
        },
        ["macro", "upload", ..] => {
            arity(3)?;
            Op::MacroUpload(Box::new(json_arg("macro JSON", a[2])?))
        }
        ["macro", what @ ("read" | "delete"), ..] => {
            arity(4)?;
            let slot = slot_arg(a[2])? as u8;
            let index: u8 = num_arg("index", a[3])?;
            if usize::from(index) >= MACROS_PER_SLOT {
                return Err(OpError::bad_args("macro index must be 0..3"));
            }
            if *what == "read" { Op::MacroRead(slot, index) } else { Op::MacroDelete(slot, index) }
        }
        ["rumble", "test", ..] => {
            arity(5)?;
            let ms: u64 = num_arg("ms", a[4])?;
            if ms == 0 || ms > MAX_RUMBLE_MS {
                return Err(OpError::bad_args(format!("ms must be 1..{MAX_RUMBLE_MS}")));
            }
            Op::RumbleTest { left: num_arg("left (0-255)", a[2])?, right: num_arg("right (0-255)", a[3])?, ms }
        }
        ["rumble", "hold", ..] => {
            let full = a.last() == Some(&"--full");
            arity(4 + usize::from(full))?;
            Op::RumbleHold { left: num_arg("left (0-255)", a[2])?, right: num_arg("right (0-255)", a[3])?, full }
        }
        ["calibrate", "start", ..] => {
            arity(3)?;
            Op::CalibrateStart(
                CalTarget::from_name(a[2])
                    .ok_or_else(|| OpError::bad_args("calibration target must be both, sticks or triggers"))?,
            )
        }
        ["calibrate", "save", ..] => {
            arity(2)?;
            Op::CalibrateSave(None)
        }
        ["calibrate", "abort", ..] => {
            arity(2)?;
            Op::CalibrateAbort
        }
        ["firmware"] => Op::Firmware,
        ["firmware", "compare"] => Op::FirmwareCompare,
        ["firmware", "install", file, flags @ ..] => {
            let file = firmware_file(file)?;
            let mut want = update::Install { file, ..update::Install::default() };
            let mut flags = flags.iter();
            while let Some(flag) = flags.next() {
                match *flag {
                    "--with" => {
                        let name = flags.next().copied().unwrap_or_default();
                        let unknown = || OpError::bad_args(format!("there is no extra function \"{name}\""));
                        want.functions.push(modules::by_name(name).ok_or_else(unknown)?);
                    }
                    "--confirm" => want.confirm = true,
                    "--allow-same-or-older" => want.allow_same_or_older = true,
                    "--allow-modified" => want.allow_modified = true,
                    other => return Err(OpError::bad_args(format!("firmware install: unknown flag {other}"))),
                }
            }
            Op::FirmwareInstall(want)
        }
        ["firmware", "recover", rest @ ..] => {
            let (rest, confirm) = match rest {
                [rest @ .., "--confirm"] => (rest, true),
                _ => (rest, false),
            };
            let file = match rest {
                [] => None,
                [file] => Some(firmware_file(file)?),
                _ => return Err(OpError::bad_args("usage: firmware recover [<file as hex>] [--confirm]")),
            };
            Op::FirmwareRecover(update::Recover { file, confirm })
        }
        ["firmware", ..] => {
            return Err(OpError::bad_args(
                "usage: firmware [compare | install <file as hex> [flags] | recover [<file as hex>] [--confirm] | cancel]",
            ));
        }
        ["reset", ..] => {
            if a != ["reset", "--confirm"] {
                return Err(OpError::bad_args("reset needs exactly the argument --confirm"));
            }
            Op::Reset
        }
        ["profile" | "settings" | "macro" | "rumble" | "calibrate", ..] => {
            return Err(OpError::bad_args(format!("{}: unknown subcommand", a[0])));
        }
        _ => return Ok(None),
    }))
}

const RINGS_USAGE: &str = "usage: settings rings get | set rainbow|comet|sparks|battery|sticks [--speed <0-100>] \
                           [--brightness <0-100>] [--color <RRGGBB>] [--color2 <RRGGBB>] | off";

fn rings_want(kind: &str, flags: &[&str]) -> Result<extra::RingsWant, OpError> {
    let usage = || OpError::bad_args(RINGS_USAGE);
    let kind = rings::Kind::by_name(kind).ok_or_else(usage)?;
    let mut want = extra::RingsWant { kind, speed: None, brightness: None, color: None, color2: None };
    let percent = |s: &str| s.parse().ok().and_then(rings::Percent::new).ok_or_else(usage).map(Some);
    let color = |s: &str| {
        let digits = s.strip_prefix('#').unwrap_or(s);
        let whole = digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit());
        let n = u32::from_str_radix(digits, 16).ok().filter(|_| whole);
        n.map(|n| Some(Colour(n))).ok_or_else(usage)
    };
    for pair in flags.chunks(2) {
        match *pair {
            ["--speed", v] => want.speed = percent(v)?,
            ["--brightness", v] => want.brightness = percent(v)?,
            ["--color", v] => want.color = color(v)?,
            ["--color2", v] => want.color2 = color(v)?,
            _ => return Err(usage()),
        }
    }
    Ok(want)
}

/// A firmware file as hex. The size first: nothing that large is one.
fn firmware_file(hex: &str) -> Result<Vec<u8>, OpError> {
    let file = Some(hex).filter(|f| f.len() <= 2 * UpdateFile::MAX_LEN).and_then(|f| hex::decode(f).ok());
    file.ok_or_else(|| OpError::bad_args("expected a firmware file as hex"))
}

// ---- execution ---------------------------------------------------------------------------

/// Sends `steps` one by one; each must be acknowledged before the next goes out. A missing ack
/// stops everything: no resend, the caller gets `device_error`. Returns the acks.
pub fn execute(
    t: &mut dyn Transport,
    steps: &[Request],
    phase: &'static str,
    sink: &mut Sink,
) -> Result<Vec<Vec<u8>>, OpError> {
    // Anything left over from an earlier exchange must not be taken for an ack.
    while t.recv(Duration::ZERO)?.is_some() {}
    let mut acks = Vec::with_capacity(steps.len());
    for (i, req) in steps.iter().enumerate() {
        t.send(&req.report)?;
        let deadline = Instant::now() + Duration::from_millis(u64::from(req.timeout_ms));
        let ack = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let got = if left.is_zero() { None } else { t.recv(left)? };
            match got {
                Some(r) if req.ack.matches(&r) => break r,
                Some(_) => {} // unrelated report: skip
                None => {
                    return Err(OpError::device(format!(
                        "{phase}: no acknowledgement for request {}/{} (command {:02x} {:02x}) within {} ms; \
                         stopped without retrying, the controller or dongle may need a moment (or a power cycle)",
                        i + 1,
                        steps.len(),
                        req.report[2],
                        req.report[3],
                        req.timeout_ms
                    )));
                }
            }
        };
        acks.push(ack);
        if steps.len() > 4 {
            sink(phase, i + 1, steps.len());
        }
    }
    Ok(acks)
}

/// Reads the whole configuration object.
pub fn read_config(t: &mut dyn Transport, phase: &'static str, sink: &mut Sink) -> Result<Config, OpError> {
    let acks = execute(t, &plan::read_plan(None).steps, phase, sink)?;
    let mut reader = ObjectReader::default();
    acks.iter().for_each(|r| {
        reader.push(r);
    });
    let image = reader.finish().ok_or_else(|| OpError::device("the controller's configuration read was incomplete"))?;
    Ok(Config::parse(&image))
}

fn header_in(acks: &[Vec<u8>]) -> Result<Header, OpError> {
    acks.iter()
        .find_map(|r| commands::parse_read_reply(r).filter(|(off, _)| *off == 0).and_then(|(_, d)| Header::parse(d)))
        .ok_or_else(|| OpError::device("the header read returned no data"))
}

fn read_header(t: &mut dyn Transport, sink: &mut Sink) -> Result<Header, OpError> {
    let mut steps = vec![commands::enter_config()];
    steps.extend(commands::read_header());
    steps.push(commands::leave_config());
    header_in(&execute(t, &steps, "read", sink)?)
}

/// Switches the active slot with the one safe partial write (offset 0x12, length 2), checks it
/// with `0D`, and only then, if asked, commits it. Without `persist` nothing is committed: the
/// slot holds until power-off, or until something else commits. A commit
/// is a 4 KiB flash erase/write of the whole object, so it is never sent unless wanted, and not
/// after a failed read-back.
fn activate(t: &mut dyn Transport, slot: Option<u8>, persist: bool, sink: &mut Sink) -> Result<Outcome, OpError> {
    let want = slot.map_or(3, u16::from);
    let header = header_in(&execute(t, &[commands::enter_config(), commands::read_header()[0]], "read", sink)?)?;
    let commit = if persist { Some(commands::commit(header.bank)) } else { None };
    let refused = match (slot, &commit) {
        (Some(n), _) if !header.slots[usize::from(n)].is_enabled() => {
            Some(OpError::bad_args(format!("slot {n} holds no profile; activating it would only apply defaults")))
        }
        (_, Some(Err(e))) => Some((*e).into()),
        _ => None,
    };
    if let Some(e) = refused {
        // Leave config mode again; nothing was written.
        execute(t, &[commands::leave_config()], "read", sink)?;
        return Err(e);
    }
    let acks = execute(t, &[commands::set_active_slot(slot)], "write", sink)?;
    if commands::parse_write_ack(&acks[0]) != Some(2) {
        return Err(OpError::device("the controller did not accept the 2-byte write"));
    }
    let acks = execute(t, &[commands::active_slot_get()], "verify", sink)?;
    let got = commands::parse_active_slot(&acks[0]).ok_or_else(|| OpError::device("unreadable active slot reply"))?;
    // 0D answers 6 for "no valid slot active", which is what "none" (cur_slot 3) reads as on
    // the real controller (captured 2026-12-22).
    let verified = got == want || (slot.is_none() && got == 6);
    let persisted = persist && verified;
    let mut tail = Vec::new();
    if let Some(Ok(commit)) = commit.filter(|_| verified) {
        tail.extend(commit);
    }
    tail.push(commands::leave_config());
    execute(t, &tail, "commit", sink)?;
    let active = (got < SLOT_COUNT as u16).then_some(got);
    Ok(Outcome {
        result: json!({"active": active, "persisted": persisted, "verified": verified}),
        active: Some(got),
        changed: true,
        ..Outcome::default()
    })
}

pub fn same_on_device(a: &Config, b: &Config) -> bool {
    plan::diff(&a.to_bytes(), &b.to_bytes()) == Diff::Unchanged
}

fn list_json(c: &Config) -> Value {
    let slots: Vec<Value> = c
        .slots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let valid = s.marker.is_enabled();
            let macros = if valid { s.macros.used().len() } else { 0 };
            json!({"slot": i, "valid": valid, "name": valid.then(|| s.name.text()).flatten(), "macros": macros})
        })
        .collect();
    json!({"gamepad_mode": c.gamepad_mode, "cur_slot": c.cur_slot, "slots": slots})
}

struct Written {
    result: Value,
    after: Config,
    /// Raw `0D` answer, when `cur_slot` was cleared.
    active: Option<u16>,
}

/// Writes `new` over `old` (the object just read): plan, execute, read back, compare. With
/// `deactivate` the one safe 2-byte `cur_slot` write (3 = none) goes in before the commit the plan
/// already ends with, so that one flash commit persists both; it is then checked with `0D`
/// (`active` in the result: the raw answer, 6 = no valid slot).
fn write_verified(
    t: &mut dyn Transport,
    old: &Config,
    new: &Config,
    deactivate: bool,
    sink: &mut Sink,
) -> Result<Written, OpError> {
    let mut p = plan::write_plan(old, new)?;
    if deactivate {
        if p.kind == PlanKind::Empty {
            p = plan::commit_plan(old.gamepad_mode)?;
        }
        // The plan ends with the two requests of the commit and the leave.
        p.steps.insert(p.steps.len() - 3, commands::set_active_slot(None));
    }
    let (kind, writes) = match plan::diff(&old.to_bytes(), &new.to_bytes()) {
        Diff::Unchanged => ("empty", vec![]),
        Diff::Full => ("full", vec![json!({"offset": 0, "len": OBJECT_LEN})]),
        Diff::Partial(ws) => ("partial", ws.iter().map(|w| json!({"offset": w.offset, "len": w.len})).collect()),
    };
    if p.kind == PlanKind::Empty {
        return Ok(Written {
            result: json!({"plan": kind, "writes": writes, "verified": true}),
            after: old.clone(),
            active: None,
        });
    }
    execute(t, &p.steps, "write", sink)?;
    let after = read_config(t, "verify", sink)?;
    let mut verified = same_on_device(&after, new);
    let mut result = json!({"plan": kind, "writes": writes, "verified": verified});
    let mut active = None;
    if deactivate {
        let acks = execute(t, &[commands::active_slot_get()], "verify", sink)?;
        let got =
            commands::parse_active_slot(&acks[0]).ok_or_else(|| OpError::device("unreadable active slot reply"))?;
        verified &= got == 6 || got == 3;
        result["verified"] = json!(verified);
        result["active"] = Value::Null;
        active = Some(got);
    }
    Ok(Written { result, after, active })
}

/// RFC 7386 JSON merge patch.
pub fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(p) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = json!({});
    }
    let t = target.as_object_mut().expect("object");
    for (k, v) in p {
        if v.is_null() {
            t.remove(k);
        } else {
            merge_patch(t.entry(k.clone()).or_insert(Value::Null), v);
        }
    }
}

fn set_slot(
    t: &mut dyn Transport,
    old: Config,
    slot: usize,
    new_slot: Slot,
    deactivate: bool,
    sink: &mut Sink,
) -> Result<Outcome, OpError> {
    let mut new = old.clone();
    new.slots[slot] = new_slot;
    let w = write_verified(t, &old, &new, deactivate, sink)?;
    let changed = w.result["plan"] != "empty" || deactivate;
    let mut config = w.after;
    if deactivate {
        config.cur_slot = 3;
    }
    Ok(Outcome { result: w.result, config: Some(config), changed, active: w.active, ..Outcome::default() })
}

/// Is `new` a macro with other steps than the controller has for `old`, the record in the same place?
fn lacks_steps(old: &MacroRecord, new: &MacroRecord) -> bool {
    new.is_used() && (old.max_steps, old.offset) != (new.max_steps, new.offset)
}

/// `new` for slot `n` of `c`. The JSON of a profile has the records of its macros but not their steps, so it
/// may come from another slot, or from before a macro was saved again. Such a record is refused, also one that
/// only differs in name, repeats or pause: it is most likely another macro of the same length. Without the
/// marker it is cleared, or a later write of the marker would bring it to life.
fn without_lost_macros(c: &Config, n: usize, mut new: Slot) -> Result<Slot, OpError> {
    let enabled = new.macros.marker.is_enabled();
    for (j, (old, new)) in c.slots[n].macros.records.iter().zip(&mut new.macros.records).enumerate() {
        let same = (&old.name, old.cycles_num, old.interval_ms) == (&new.name, new.cycles_num, new.interval_ms);
        if !lacks_steps(old, new) && (same || !new.is_used()) {
            continue;
        }
        if enabled {
            return Err(OpError::bad_args(format!(
                "slot {n} does not have the steps of macro {j} of this profile, which are not part of the JSON; set \
                 macros.marker to 0 to write the profile without macros, then add them with macro upload"
            )));
        }
        *new = MacroRecord::UNUSED;
    }
    Ok(new)
}

/// The slot of `c` with the merge patch applied.
fn patched(c: &Config, n: usize, patch: &Value) -> Result<Slot, OpError> {
    if !c.slots[n].marker.is_enabled() {
        return Err(OpError::bad_args(format!("slot {n} holds no profile; create it with profile set")));
    }
    let mut v = serde_json::to_value(&c.slots[n]).map_err(|e| OpError { code: "internal", msg: e.to_string() })?;
    merge_patch(&mut v, patch);
    let new: Slot = serde_json::from_value(v)
        .map_err(|e| OpError::bad_args(format!("the patch does not give a valid slot: {e}")))?;
    // A patch names all records of the macros. One made before another program changed them, or before an
    // upload broke off, would put a button back on steps that are not there any more (see `upload_plan`).
    let mut records = c.slots[n].macros.records.iter().zip(&new.macros.records);
    if patch.get("macros").is_some() && records.any(|(old, new)| lacks_steps(old, new)) {
        return Err(OpError::bad_args("the macros of this profile have changed meanwhile; read it again"));
    }
    Ok(new)
}

/// The records of slot `n` that `patch` names, as (offset, length), and the header (slot flags).
/// `None` for a key that is no record.
fn patched_ranges(n: usize, patch: &Value) -> Option<Vec<(usize, usize)>> {
    let mut ranges = vec![(0, 20)];
    for key in patch.as_object()?.keys() {
        let kind = match key.as_str() {
            "marker" => continue, // in the header
            "name" => RecordKind::Name,
            "rumble" => RecordKind::Rumble,
            "sticks" => RecordKind::Sticks,
            "triggers" => RecordKind::Triggers,
            "special" => RecordKind::Special,
            "map" => RecordKind::MapKey,
            "macros" => RecordKind::MacroFun,
            "x_rumble" => RecordKind::XRumble,
            "motion" => RecordKind::Motion,
            "dynamic" => RecordKind::Dynamic,
            "hotwheel" => RecordKind::Hotwheel,
            "single" => RecordKind::Single,
            _ => return None,
        };
        ranges.push((kind.offset(n), kind.size()));
    }
    Some(ranges)
}

/// `base` with the packets that hold `ranges` read again.
fn read_parts(
    t: &mut dyn Transport,
    base: &Config,
    ranges: &[(usize, usize)],
    phase: &'static str,
    sink: &mut Sink,
) -> Result<Config, OpError> {
    let mut steps = vec![commands::enter_config()];
    steps.extend(commands::read_object_parts(ranges));
    steps.push(commands::leave_config());
    let acks = execute(t, &steps, phase, sink)?;
    let (mut image, mut filled) = (base.to_bytes(), [false; OBJECT_LEN]);
    for (off, data) in acks.iter().filter_map(|r| commands::parse_read_reply(r)) {
        if off + data.len() <= OBJECT_LEN {
            image[off..off + data.len()].copy_from_slice(data);
            filled[off..off + data.len()].fill(true);
        }
    }
    if ranges.iter().any(|&(o, l)| filled[o..o + l].contains(&false)) {
        return Err(OpError::device("the controller's configuration read was incomplete"));
    }
    Ok(Config::parse(&image))
}

/// `settings set` without reading the whole object twice, which took nearly all of its 0.9 s over
/// the dongle. Only the records the patch names are read before and after the write; `known`, an
/// earlier read, stands in for the rest. `None`, with nothing written, if those records are not as
/// in `known` any more (somebody else changed them) or this is no partial write: the caller then
/// does it the long way. Without `commit` the flash is left alone: the firmware uses its working
/// copy, and applies each write to it at once.
fn settings_set_quick(
    t: &mut dyn Transport,
    known: &Config,
    n: usize,
    patch: &Value,
    commit: bool,
    sink: &mut Sink,
) -> Result<Option<Outcome>, OpError> {
    let Some(ranges) = patched_ranges(n, patch).filter(|_| known.slots[n].marker.is_enabled()) else {
        return Ok(None);
    };
    let old = read_parts(t, known, &ranges, "read", sink)?;
    if !same_on_device(&old, known) {
        return Ok(None);
    }
    let mut new = old.clone();
    new.slots[n] = patched(&old, n, patch)?;
    let Diff::Partial(writes) = plan::diff(&old.to_bytes(), &new.to_bytes()) else { return Ok(None) };
    // The JSON form of a slot tidies up a name with leftovers behind its end: not looked at above.
    if writes.iter().any(|w| !ranges.iter().any(|&(o, l)| o <= w.offset && w.offset + w.len <= o + l)) {
        return Ok(None);
    }
    let mut p = plan::write_plan(&old, &new)?;
    if !commit {
        p = p.without_commit();
    }
    execute(t, &p.steps, "write", sink)?;
    let after = read_parts(t, &new, &ranges, "verify", sink)?;
    let writes: Vec<_> = writes.iter().map(|w| json!({"offset": w.offset, "len": w.len})).collect();
    let result = json!({"plan": "partial", "writes": writes, "verified": same_on_device(&after, &new)});
    Ok(Some(Outcome { result, config: Some(after), changed: true, uncommitted: !commit, ..Outcome::default() }))
}

/// `known` with the header and the vibration levels of all slots as the controller has them now.
pub fn read_rumble(t: &mut dyn Transport, known: Option<&Config>) -> Result<Config, OpError> {
    let sink: &mut Sink = &mut |_, _, _| {};
    let Some(known) = known else { return read_config(t, "read", sink) };
    let mut ranges = vec![(0, 20)];
    ranges.extend((0..SLOT_COUNT).map(|n| (RecordKind::Rumble.offset(n), RecordKind::Rumble.size())));
    read_parts(t, known, &ranges, "read", sink)
}

/// Changes the vibration levels of slot `n` in the controller's working copy only. `old`: what
/// [`read_rumble`] has just returned.
pub fn write_rumble(t: &mut dyn Transport, old: &Config, n: usize, rumble: Rumble) -> Result<(), OpError> {
    let sink: &mut Sink = &mut |_, _, _| {};
    let mut new = old.clone();
    new.slots[n].rumble = rumble;
    let p = plan::write_plan(old, &new)?;
    if p.kind != PlanKind::Partial {
        return Err(OpError { code: "internal", msg: "the vibration levels are no partial write".into() });
    }
    execute(t, &p.without_commit().steps, "write", sink)?;
    if read_rumble(t, Some(&new))?.slots[n].rumble != rumble {
        return Err(OpError::device("the controller did not take over the vibration levels"));
    }
    Ok(())
}

fn delete_slot(s: &mut Slot) {
    // Like the app's clearConfigWith: markers of all records but motion and LED go to 0.
    s.marker = Marker::DELETED;
    s.rumble.marker = Marker::DELETED;
    s.sticks.marker = Marker::DELETED;
    s.triggers.marker = Marker::DELETED;
    s.special.marker = Marker::DELETED;
    s.map.marker = Marker::DELETED;
    s.macros.marker = Marker::DELETED;
    s.x_rumble.marker = Marker::DELETED;
}

/// Runs one operation. `known`: the configuration as last read, if any; it may be outdated.
pub fn run(op: &Op, known: Option<&Config>, t: &mut dyn Transport, sink: &mut Sink) -> Result<Outcome, OpError> {
    match op {
        Op::ProfileList => {
            let c = read_config(t, "read", sink)?;
            Ok(Outcome { result: list_json(&c), config: Some(c), ..Outcome::default() })
        }
        Op::ProfileActive => {
            // The LED effect too: the controller's star button changes it, like its profile
            // button changes the slot, and only a read shows either.
            let raw = read_header(t, sink)?.active;
            let led = read_led(t, sink)?;
            let slot = (raw < SLOT_COUNT as u16).then_some(raw);
            Ok(Outcome {
                result: json!({"slot": slot, "raw": raw, "led": led}),
                active: Some(raw),
                led: Some(led),
                ..Outcome::default()
            })
        }
        Op::ProfileActivate { slot, persist } => activate(t, *slot, *persist, sink),
        Op::ProfileGet(which) => {
            let c = read_config(t, "read", sink)?;
            let result = match which {
                Which::All => serde_json::to_value(&c),
                Which::Slot(n) => serde_json::to_value(&c.slots[*n]).map(|p| json!({"slot": n, "profile": p})),
            }
            .map_err(|e| OpError { code: "internal", msg: e.to_string() })?;
            Ok(Outcome { result, config: Some(c), ..Outcome::default() })
        }
        Op::ProfileSet(n, slot) => {
            let old = read_config(t, "read", sink)?;
            let s = without_lost_macros(&old, *n, (**slot).clone())?;
            set_slot(t, old, *n, s, false, sink)
        }
        Op::ProfileDelete(n) => {
            let old = read_config(t, "read", sink)?;
            let mut s = old.slots[*n].clone();
            delete_slot(&mut s);
            // The active profile goes away: the controller falls back to "No profile" (cur_slot 3)
            // in the same transaction, else a re-created slot would silently become active again.
            let deactivate = usize::from(old.cur_slot) == *n;
            set_slot(t, old, *n, s, deactivate, sink)
        }
        Op::SettingsSet(n, patch) => {
            if let Some(k) = known
                && let Some(out) = settings_set_quick(t, k, *n, patch, true, sink)?
            {
                return Ok(out);
            }
            let old = read_config(t, "read", sink)?;
            let s = patched(&old, *n, patch)?;
            set_slot(t, old, *n, s, false, sink)
        }
        Op::SettingsTry { slot, patch, .. } => {
            if let Some(k) = known
                && let Some(out) = settings_set_quick(t, k, *slot, patch, false, sink)?
            {
                return Ok(out);
            }
            let old = read_config(t, "read", sink)?;
            if let Some(out) = settings_set_quick(t, &old, *slot, patch, false, sink)? {
                return Ok(out);
            }
            // Nothing to write, or more than single records: then with the commit.
            let s = patched(&old, *slot, patch)?;
            set_slot(t, old, *slot, s, false, sink)
        }
        Op::SettingsCommit => {
            let bank = read_header(t, sink)?.bank;
            execute(t, &plan::commit_plan(bank)?.steps, "commit", sink)?;
            Ok(Outcome { result: json!({}), ..Outcome::default() })
        }
        Op::LedGet => {
            let effect = read_led(t, sink)?;
            Ok(Outcome { result: json!({"effect": effect}), led: Some(effect), ..Outcome::default() })
        }
        Op::LedSet(e) => {
            let effect = set_led(t, *e, sink)?;
            Ok(Outcome {
                result: json!({"effect": effect, "verified": effect == *e}),
                changed: true,
                led: Some(effect),
                ..Outcome::default()
            })
        }
        Op::MacroUpload(up) => upload_macro(t, up, sink),
        Op::MacroRead(slot, index) => {
            let c = read_config(t, "read", sink)?;
            let r = bound_macro(&c, *slot, *index)?;
            let steps = read_macro_steps(t, c.gamepad_mode, *slot, *index, r.max_steps, sink)?;
            let result = json!({
                "slot": slot, "index": index, "name": r.name.text(), "trigger": r.key_map,
                "cycles": r.cycles_num, "interval_ms": r.interval_ms, "steps": steps,
            });
            Ok(Outcome { result, config: Some(c), ..Outcome::default() })
        }
        Op::MacroDelete(slot, index) => {
            let old = read_config(t, "read", sink)?;
            if !has_macro(&old, *slot, *index) {
                return Err(no_macro(*slot, *index));
            }
            let new = macros::unbind(&old, *slot, *index).map_err(|e| OpError::bad_args(e.to_string()))?;
            let w = write_verified(t, &old, &new, false, sink)?;
            Ok(Outcome {
                result: json!({"slot": slot, "index": index, "verified": w.result["verified"]}),
                config: Some(w.after),
                changed: true,
                ..Outcome::default()
            })
        }
        Op::RumbleTest { left, right, ms } => {
            // No ack exists for 08; the stop is sent whatever happens in between.
            t.send(&commands::rumble_report(*left, *right))?;
            std::thread::sleep(Duration::from_millis(*ms));
            t.send(&commands::rumble_report(0, 0))?;
            Ok(Outcome { result: json!({"left": left, "right": right, "ms": ms}), ..Outcome::default() })
        }
        Op::RumbleHold { left, right, .. } => {
            t.send(&commands::rumble_report(*left, *right))?;
            Ok(Outcome { result: json!({"left": left, "right": right}), ..Outcome::default() })
        }
        Op::CalibrateStart(target) => {
            calibrate::start(t, *target, sink, calibrate::START_WAIT, calibrate::PROGRESS_EVERY)
        }
        Op::CalibrateSave(Some(target)) => calibrate::save(t, *target, sink),
        Op::CalibrateSave(None) => Err(OpError { code: "internal", msg: "calibrate save without a target".into() }),
        Op::CalibrateAbort | Op::Firmware | Op::FirmwareInstall(_) | Op::FirmwareRecover(_) => Ok(Outcome::default()),
        Op::SwitchOffGet => Ok(Outcome { result: extra::switch_off_get(t)?, ..Outcome::default() }),
        Op::SwitchOffSet(time) => Ok(Outcome { result: extra::switch_off_set(t, *time)?, ..Outcome::default() }),
        Op::HomeLedGet => Ok(Outcome { result: extra::home_led_get(t)?, ..Outcome::default() }),
        Op::HomeLedSet(light) => Ok(Outcome { result: extra::home_led_set(t, *light)?, ..Outcome::default() }),
        Op::RingsGet => extra::rings_get(t),
        Op::RingsSet(want) => extra::rings_set(t, *want, &mut None),
        Op::RingsOff => extra::rings_off(t, None),
        Op::ExtraRepair(confirm) => Ok(Outcome { result: extra::repair(t, *confirm)?, ..Outcome::default() }),
        Op::FirmwareCompare => Ok(Outcome { result: firmware::compare(t)?, ..Outcome::default() }),
        Op::Reset => reset(t, sink),
    }
}

/// The never-written state of the lighting, motion and macro-binding records: what the first
/// image read from a factory-fresh controller (fixture `img_00_R_341.bin`) holds, which is 0xFF
/// everywhere but the header. `Config::default()` is that image.
fn reset_config(old: &Config) -> Config {
    let mut new = old.clone();
    new.slots.iter_mut().for_each(delete_slot);
    // Motion, dynamic, hotwheel and single-LED records of all slots are one contiguous range
    // (1172..1592, including their padding bytes): copy it from the never-written image.
    let mut bytes = new.to_bytes();
    bytes[MOTION_LED_RANGE].copy_from_slice(&Config::default().to_bytes()[MOTION_LED_RANGE]);
    Config::parse(&bytes)
}

/// Offsets of the motion records of slot 0 up to the end of the object (the LED records follow).
const MOTION_LED_RANGE: std::ops::RangeFrom<usize> = 1172..;

/// The macros: `(slot, index)` of every enabled binding with steps.
fn bound_macros(c: &Config) -> Vec<(u8, u8)> {
    let mut v = Vec::new();
    for (s, slot) in c.slots.iter().enumerate() {
        if !slot.macros.marker.is_enabled() {
            continue;
        }
        for (j, r) in slot.macros.records.iter().enumerate() {
            if r.max_steps > 0 && usize::from(r.max_steps) <= macros::MAX_STEPS {
                v.push((s as u8, j as u8));
            }
        }
    }
    v
}

/// Safe reset from known writes only: profile object (slots cleared like `profile delete`,
/// motion/LED records back to the never-written bytes), LED effect command. The steps of the macros
/// stay in flash, out of reach (see [`macros::unbind`]). Calibration and the firmware's factory
/// commands are not involved.
fn reset(t: &mut dyn Transport, sink: &mut Sink) -> Result<Outcome, OpError> {
    let old = read_config(t, "read", sink)?;
    let new = reset_config(&old);
    let bound = bound_macros(&old);
    let deactivate = old.cur_slot != 3;
    let w = write_verified(t, &old, &new, deactivate, sink)?;
    let led = LedEffect::Dynamic; // the app's default effect is not recorded anywhere; Dynamic is the first theme
    let effect = set_led(t, led, sink)?;
    let verified = w.result["verified"] == true && effect == led;
    let mut config = w.after;
    config.cur_slot = 3;
    Ok(Outcome {
        result: json!({
            "slots_cleared": SLOT_COUNT, "led": effect, "macros_erased": bound.len(),
            "motion": "off", "active": null, "verified": verified,
        }),
        config: Some(config),
        changed: true,
        active: w.active,
        led: Some(effect),
        ..Outcome::default()
    })
}

/// Is there a macro to delete, complete or not?
pub fn has_macro(c: &Config, slot: u8, index: u8) -> bool {
    bound_macros(c).contains(&(slot, index))
        || c.slots[usize::from(slot)].macros.incomplete().iter().any(|(j, _)| *j == usize::from(index))
}

fn no_macro(slot: u8, index: u8) -> OpError {
    OpError::bad_args(format!("slot {slot} has no macro {index}"))
}

/// The binding of macro `index` in `slot`, or the error that there is none.
fn bound_macro(c: &Config, slot: u8, index: u8) -> Result<MacroRecord, OpError> {
    if !bound_macros(c).contains(&(slot, index)) {
        return Err(no_macro(slot, index));
    }
    Ok(c.slots[usize::from(slot)].macros.records[usize::from(index)])
}

/// How long the first request for the LED effect may take before it is sent again.
const LED_FIRST_TIMEOUT_MS: u32 = 250;

fn read_led(t: &mut dyn Transport, sink: &mut Sink) -> Result<LedEffect, OpError> {
    // Over the cable the controller leaves about one in ten of these unanswered, only these, and always
    // answers the next one (measured, firmware 1.10; answers take 5 ms). Reading twice changes nothing.
    let ask = commands::led_effect_get();
    let acks = execute(t, &[Request { timeout_ms: LED_FIRST_TIMEOUT_MS, ..ask }], "read", sink)
        .or_else(|_| execute(t, &[ask], "read", sink))?;
    commands::parse_led_effect(&acks[0]).ok_or_else(|| OpError::device("unreadable LED effect reply"))
}

/// How long the second chip may take to save an effect. Until then it can still report the one from before.
const LED_SAVED: Duration = Duration::from_secs(1);

/// Sets the lighting effect and returns the one that the controller has after that. The controller acknowledges it
/// before the second chip has it, and a command that comes while that chip saves another one can be lost [V code]. Each
/// one that arrives is a write in the second chip, so it is sent once more only if the effect is still another one after
/// a while. If it was the wanted one before, that says nothing yet: a press of the star button may be saved right now.
fn set_led(t: &mut dyn Transport, want: LedEffect, sink: &mut Sink) -> Result<LedEffect, OpError> {
    let set = [commands::led_effect_set(want)];
    let is_news = read_led(t, sink)? != want;
    let sent = execute(t, &set, "write", sink);
    let now = read_led(t, sink)?;
    if is_news && now == want || sent.is_ok() && read_led_again(t, sink)? == want {
        return Ok(want);
    }
    execute(t, &set, "write", sink)?;
    let now = read_led(t, sink)?;
    if is_news && now == want { Ok(now) } else { read_led_again(t, sink) }
}

fn read_led_again(t: &mut dyn Transport, sink: &mut Sink) -> Result<LedEffect, OpError> {
    t.pause(LED_SAVED);
    read_led(t, sink)
}

fn read_macro_steps(
    t: &mut dyn Transport,
    mode: GamepadMode,
    slot: u8,
    index: u8,
    max_steps: u16,
    sink: &mut Sink,
) -> Result<Vec<macros::MacroStep>, OpError> {
    let p = macros::read_plan(mode, slot, index, max_steps).map_err(|e| OpError::bad_args(e.to_string()))?;
    let acks = execute(t, &p.steps, "read macro", sink)?;
    let total = usize::from(max_steps) * macros::STEP_LEN;
    let base = usize::from(index) * commands::MACRO_BLOCK;
    let mut buf = vec![0u8; total];
    let mut filled = vec![false; total];
    for (off, data) in acks.iter().filter_map(|r| commands::parse_macro_read_reply(r)) {
        let Some(at) = off.checked_sub(base).filter(|at| at + data.len() <= total) else { continue };
        buf[at..at + data.len()].copy_from_slice(data);
        filled[at..at + data.len()].fill(true);
    }
    if !filled.iter().all(|&f| f) {
        return Err(OpError::device("the macro read was incomplete"));
    }
    Ok(steps_from_wire(&buf))
}

fn upload_macro(t: &mut dyn Transport, up: &MacroUpload, sink: &mut Sink) -> Result<Outcome, OpError> {
    let current = read_config(t, "read", sink)?;
    if current.slots.get(usize::from(up.slot)).is_some_and(|s| !s.marker.is_enabled()) {
        return Err(OpError::bad_args(format!("slot {} holds no profile; create it with profile set", up.slot)));
    }
    let p = macros::upload_plan(&current, up).map_err(|e| OpError::bad_args(e.to_string()))?;
    // Also if the working copy has the hidden record already, after an upload that broke off: the flash
    // may still have the macro.
    let mut hide = plan::write_plan(&current, &p.hidden)?;
    if hide.kind == PlanKind::Empty {
        hide = plan::commit_plan(current.gamepad_mode)?;
    }
    execute(t, &hide.steps, "write profile", sink)?;
    let hidden = read_macro_records(t, &p.hidden, up.slot, sink)?;
    if !same_on_device(&hidden, &p.hidden) {
        return Err(OpError::device("the controller did not take over the profile; the macro was not written"));
    }
    write_macro(t, up, &p, &hidden, sink).map_err(|e| OpError {
        msg: format!(
            "{}. The macro may be incomplete: save it again. If buttons stay pressed, press the profile button on \
             the controller",
            e.msg
        ),
        ..e
    })
}

/// The part of an upload while the macro is hidden, and the end of that.
fn write_macro(
    t: &mut dyn Transport,
    up: &MacroUpload,
    p: &macros::MacroUploadPlan,
    hidden: &Config,
    sink: &mut Sink,
) -> Result<Outcome, OpError> {
    execute(t, &p.data.steps, "write macro", sink)?;
    let n = up.file.steps.len();
    // The controller acknowledges steps it did not write as well.
    if read_macro_steps(t, hidden.gamepad_mode, up.slot, up.index, n as u16, sink)? != up.file.steps {
        return Err(OpError::device("the controller holds other steps than were written"));
    }
    execute(t, &plan::write_plan(hidden, &p.config)?.steps, "write profile", sink)?;
    let after = read_macro_records(t, &p.config, up.slot, sink)?;
    Ok(Outcome {
        result: json!({
            "slot": up.slot, "index": up.index, "steps": n, "verified": same_on_device(&after, &p.config),
        }),
        config: Some(after),
        changed: true,
        ..Outcome::default()
    })
}

/// `base` with the header and the macro records of `slot` as the controller has them.
fn read_macro_records(t: &mut dyn Transport, base: &Config, slot: u8, sink: &mut Sink) -> Result<Config, OpError> {
    let records = (RecordKind::MacroFun.offset(usize::from(slot)), RecordKind::MacroFun.size());
    read_parts(t, base, &[(0, 20), records], "verify", sink)
}

mod calibrate;
pub mod extra;
pub mod firmware;
#[cfg(test)]
pub mod tests;
pub mod update;
