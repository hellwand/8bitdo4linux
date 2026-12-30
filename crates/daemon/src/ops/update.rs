//! Installs 8BitDo's firmware on the controller (cable only) or on the dongle.
//!
//! The device takes the new image into a second bank while the old one runs. So everything before the install
//! command can break off at any time and leaves the old firmware running, and the next try skips the finished
//! blocks. The install command writes a record, and from then on any restart may install the image, whoever causes
//! it: there is no way back and no cancel ([`Gate`]), and nothing is sent any more without knowing what the
//! device has. What the bootloader does then was read in its code, and tried on a controller.
//!
//! The device does not check anything and calls writes good that it left out, so only the checksums count that are
//! read back. The input nodes are held open all the time (see `evdev.rs`), and nothing else is sent: this runs in
//! the worker.
//!
//! For a controller that is in its bootloader see [`recover`].

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use eightbitdo_proto::commands::{self, Ack, Request};
use eightbitdo_proto::crc16_modbus;
use eightbitdo_proto::firmware::{self, Target};
use eightbitdo_proto::profile::LedEffect;
use eightbitdo_proto::rings::{self, STAR_SINCE};
use eightbitdo_proto::ultimate2::{firmware_string, parse_status};
use eightbitdo_proto::update::modules::{Contents, Module, RINGS, suffix};
use eightbitdo_proto::update::{self, FileError, Record, UpdateFile};
use serde_json::{Value, json};

use super::{OpError, Sink, Transport, extra, read_led};

mod recover;
pub use recover::{Recover, recover};

/// Tries for one packet, always the same bytes: doing it twice changes nothing.
const TRIES: usize = 3;
/// How long the device may take to install and to come back; the vendor's app needed 8 s for a controller.
const RETURN_WAIT: Duration = Duration::from_secs(60);
/// In percent, also with the cable: if that slips while the second chip is written, only the battery carries it to the
/// end, and nothing repairs a chip that is half written. The bootloader does not check it. The number is our
/// judgement: with power from the cable the level reads up to about 20 % too high.
const BATTERY_MIN: u8 = 50;
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// The texts are shown by the command line and by the app.
const COMPARE: &str =
    "compare its firmware with the original (page Firmware in the app, or 8bitdo4linux firmware --compare)";

/// `firmware install`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Install {
    /// The content of the vendor's file, checked here whatever the client says about it.
    pub file: Vec<u8>,
    /// To be put into it, here: a finished image is never taken from a client.
    pub functions: Vec<&'static Module>,
    /// Without it only the checks are made, which read.
    pub confirm: bool,
    pub allow_same_or_older: bool,
    pub allow_modified: bool,
    /// Not from the client: what the controller showed before the ring light, if that is known.
    pub stock_led: Option<LedEffect>,
}

/// One update at a time, and a cancel that is either in time or refused.
#[derive(Debug, Default)]
pub struct Gate(AtomicU8);

impl Gate {
    const IDLE: u8 = 0;
    const RUNNING: u8 = 1;
    const CANCELLED: u8 = 2;
    const INSTALLING: u8 = 3;

    fn step(&self, from: u8, to: u8) -> bool {
        self.0.compare_exchange(from, to, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }
    /// `false`: one is queued or running already.
    pub fn start(&self) -> bool {
        self.step(Self::IDLE, Self::RUNNING)
    }
    /// `false`: nothing is running, or it is too late.
    pub fn cancel(&self) -> bool {
        self.step(Self::RUNNING, Self::CANCELLED)
    }
    /// The point of no return. `false`: cancelled before.
    fn no_return(&self) -> bool {
        self.step(Self::RUNNING, Self::INSTALLING)
    }
    pub fn end(&self) {
        self.0.store(Self::IDLE, Ordering::SeqCst);
    }
    pub fn is_busy(&self) -> bool {
        self.0.load(Ordering::SeqCst) != Self::IDLE
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst) == Self::CANCELLED
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The config channel: the controller on the cable, or a dongle with a controller.
    Config,
    /// A dongle without a controller.
    Idle,
    /// The bootloader. Controller and dongle have the same USB id there, so nobody knows which one it is.
    Bootloader,
}

/// A hidraw node of a device that may be meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub path: PathBuf,
    /// Every re-enumeration makes a new one.
    pub sysdev: PathBuf,
    pub kind: Kind,
}

/// The USB side.
pub trait Bus {
    fn nodes(&mut self) -> Vec<Node>;
    /// Opens a node for commands, with the input nodes of the device held.
    fn open(&mut self, node: &Node) -> Result<Box<dyn Transport>, String>;
    fn pause(&mut self, time: Duration);
    /// Since the start.
    fn elapsed(&self) -> Duration;
}

/// Why a packet did not get through.
#[derive(Debug)]
enum Trouble {
    Refused,
    NoReply,
    Gone(io::Error),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Refused => f.write_str("it refused a packet"),
            Trouble::NoReply => f.write_str("it did not answer"),
            Trouble::Gone(e) => write!(f, "the connection broke ({e})"),
        }
    }
}

impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Self {
        Trouble::Gone(e)
    }
}

/// Sends `r` up to `tries` times, until its own reply is there. A refusal ends it at once.
fn ask(t: &mut dyn Transport, r: &Request, tries: usize) -> Result<Vec<u8>, Trouble> {
    for _ in 0..tries {
        while t.recv(Duration::ZERO)?.is_some() {} // late replies
        t.send(&r.report)?;
        let deadline = Instant::now() + Duration::from_millis(u64::from(r.timeout_ms));
        while let Some(reply) = t.recv(deadline.saturating_duration_since(Instant::now()))? {
            if r.ack.matches(&reply) {
                let refused = matches!(r.ack, Ack::Flash { .. } | Ack::Boot { .. }) && reply[2..4] != [0, 0];
                return if refused { Err(Trouble::Refused) } else { Ok(reply) };
            }
            if Instant::now() >= deadline {
                break;
            }
        }
    }
    Err(Trouble::NoReply)
}

fn sums(t: &mut dyn Transport, r: &Request) -> Result<(u16, u32), Trouble> {
    firmware::parse_checksum(&ask(t, r, TRIES)?).ok_or(Trouble::NoReply)
}

fn read_record(t: &mut dyn Transport, target: Target) -> Result<Record, Trouble> {
    let [a, b] = Record::read(target);
    let (a, b) = (ask(t, &a, TRIES)?, ask(t, &b, TRIES)?);
    let parts = firmware::parse_read(&a).zip(firmware::parse_read(&b));
    parts.and_then(|(a, b)| Record::parse([a, b])).ok_or(Trouble::NoReply)
}

/// Version and product id in the running image.
fn read_head(t: &mut dyn Transport, target: Target) -> Result<(u16, u16), Trouble> {
    let reply = ask(t, &update::head(target).ok_or(Trouble::Refused)?, TRIES)?;
    firmware::parse_read(&reply).and_then(update::parse_head).ok_or(Trouble::NoReply)
}

/// The checksums of the running image, with the rest of its last flash block. The blocks are those of `version`.
fn read_running(
    t: &mut dyn Transport,
    (target, version): (Target, u16),
    phase: &str,
    sink: &mut Sink,
) -> Result<Sums, Trouble> {
    let blocks = firmware::original(target, version).unwrap_or_default();
    let mut all = Vec::with_capacity(blocks.len());
    for (i, b) in blocks.iter().enumerate() {
        all.push(sums(t, &update::running(target, b).ok_or(Trouble::Refused)?)?);
        sink(phase, i + 1, blocks.len());
    }
    Ok(all)
}

fn name(target: Target) -> &'static str {
    if target == Target::Dongle { "dongle" } else { "controller" }
}

/// CRC-16 and byte sum of every block.
type Sums = Vec<(u16, u32)>;
type Opened = (Node, Box<dyn Transport>);

/// All devices of the kind of `target`, by their own answer.
fn candidates(bus: &mut dyn Bus, target: Target, not: Option<&Node>, tries: usize) -> Result<Vec<Opened>, String> {
    let mut found = Vec::new();
    for node in bus.nodes() {
        let other = not.is_some_and(|n| n.sysdev == node.sysdev);
        if other || node.kind == Kind::Bootloader || node.kind == Kind::Idle && target != Target::Dongle {
            continue;
        }
        let mut t = bus.open(&node)?;
        let reply = ask(&mut *t, &commands::attached_pid(), tries).map_err(|e| e.to_string())?;
        if commands::parse_attached_pid(&reply) == Some(target.pid()) {
            found.push((node, t));
        }
    }
    Ok(found)
}

/// Is a controller linked to this dongle? The idle one has no controller by its USB id.
fn is_linked(t: &mut dyn Transport, node: &Node) -> Result<bool, Trouble> {
    if node.kind == Kind::Idle {
        return Ok(false);
    }
    commands::parse_linked(&ask(t, &commands::linked(), TRIES)?).ok_or(Trouble::NoReply)
}

/// `None`: enough for an update, or a dongle, which has none.
fn low_battery(t: &mut dyn Transport, target: Target) -> Result<Option<u8>, Trouble> {
    if target == Target::Dongle {
        return Ok(None);
    }
    let status = parse_status(&ask(t, &commands::status(), TRIES)?).ok_or(Trouble::NoReply)?;
    Ok(Some(status.battery_percent).filter(|p| *p < BATTERY_MIN))
}

struct Ready<'a> {
    file: &'a UpdateFile,
    node: Node,
    t: Box<dyn Transport>,
    /// See [`read_running`].
    before: Vec<(u16, u32)>,
    /// What runs is a known original, or one with extra functions.
    known: bool,
    /// The version of the ring light in what runs, 0 without it.
    rings: u8,
}

#[derive(Default)]
struct Checks {
    list: Vec<Value>,
    failed: Vec<String>,
    target: Option<Target>,
    from: Option<u16>,
    to: Option<u16>,
}

impl Checks {
    fn add(&mut self, check: &str, ok: bool, text: impl Into<String>) {
        let text = text.into();
        self.list.push(json!({"check": check, "ok": ok, "text": text}));
        if !ok {
            self.failed.push(text);
        }
    }

    /// Everything that can be known before the first write. All of it reads only. `None` if it ended early,
    /// with a failed check in the list.
    fn run<'a>(
        &mut self,
        bus: &mut dyn Bus,
        file: Result<&'a UpdateFile, FileError>,
        want: &Install,
        unsaved: bool,
        sink: &mut Sink,
    ) -> Option<Ready<'a>> {
        let file = match file {
            Ok(f) => f,
            Err(e) => {
                self.add("file", false, e.to_string());
                return None;
            }
        };
        let target = file.target();
        let (it, to) = (name(target), full_name(file.version(), file.functions()));
        (self.target, self.to) = (Some(target), Some(file.version()));
        let original = if file.functions().is_empty() { "original " } else { "" };
        self.add("file", true, format!("8BitDo's {original}firmware {to} for the {it}"));

        self.add(
            "settings",
            !unsaved,
            if unsaved {
                "there are settings that are not saved in the controller, and the update would lose them: connect it as \
                 before and save them (with Apply in the app, or 8bitdo4linux settings commit)"
            } else {
                "nothing is waiting to be saved"
            },
        );

        // It may be the device that is meant. And after the restart it would be taken for that one.
        if bus.nodes().iter().any(|n| n.kind == Kind::Bootloader) {
            let text =
                "a controller or a dongle is in its bootloader (USB id 2dc8:3208), where an update is not possible";
            self.add(
                "device",
                false,
                format!(
                    "{text}. If it is the {it}: {}. If not, unplug it. For a controller that does not start any more there is \
                     \"Repair a Controller\" in the main menu of the app, or the command \"8bitdo4linux firmware recover\"",
                    leave_bootloader(target)
                ),
            );
            return None;
        }
        let mut found = match candidates(bus, target, None, TRIES) {
            Ok(found) => found,
            Err(e) => {
                self.add("device", false, format!("a device could not be asked what it is: {e}"));
                return None;
            }
        };
        let n = if found.is_empty() { "no" } else { "more than one" };
        let (Some((node, mut t)), true) = (found.pop(), found.is_empty()) else {
            let how = match target {
                Target::Dongle => "plug in exactly one, and switch the controller off",
                _ => "connect exactly one with a USB cable; over the dongle it is never updated",
            };
            self.add("device", false, format!("{n} {it} found: {how}"));
            return None;
        };
        self.add("device", true, format!("one {it}, connected by USB"));

        match self.look(&mut *t, &node, file, want, sink) {
            Ok(Some((before, runs))) => {
                let rings = runs.map_or(0, |has| has.version(&RINGS));
                Some(Ready { file, node, t, before, known: runs.is_some(), rings })
            }
            Ok(None) => None,
            Err(e) => {
                self.add("reading", false, format!("the {it} could not be read: {e}"));
                None
            }
        }
    }

    /// The checks of the device, with the checksums of [`Ready`] and the functions in what runs, if it is known. `None`:
    /// it is not what it says.
    fn look(
        &mut self,
        t: &mut dyn Transport,
        node: &Node,
        file: &UpdateFile,
        want: &Install,
        sink: &mut Sink,
    ) -> Result<Option<(Sums, Option<Contents>)>, Trouble> {
        let (target, it) = (file.target(), name(file.target()));
        if target == Target::Dongle {
            let linked = is_linked(t, node)?;
            let text = if linked { "a controller is connected to the dongle: switch it off" } else { "it is off" };
            self.add("controller off", !linked, text);
        } else {
            let low = low_battery(t, target)?;
            let text = match low {
                None => format!("charged to {BATTERY_MIN} % or more"),
                Some(p) => format!(
                    "the battery is at {p} %: charge it to {BATTERY_MIN} % or more first, for it has to finish the update if \
                     the cable slips"
                ),
            };
            self.add("battery", low.is_none(), text);
        }
        let (version, pid) = read_head(t, target)?;
        let right = pid == target.pid();
        let text = if right { "belongs to" } else { "does not belong to" };
        self.add("product", right, format!("the running firmware {text} a {it}"));
        if !right {
            return Ok(None);
        }
        self.from = Some(version);
        let waiting = read_record(t, target)?.is_waiting();
        self.add(
            "no other update",
            !waiting,
            if waiting {
                format!(
                    "an update is already waiting in the {it} and may be installed when it restarts: {}, wait a \
                     minute, then try again",
                    restart_how(target)
                )
            } else {
                "none is waiting to be installed".into()
            },
        );

        let before = read_running(t, (target, file.version()), "check", sink)?;
        let runs = firmware::recognise(target, version, &before);
        let (known, from) = (runs.is_some(), firmware_string(version) + &runs.unwrap_or_default().suffix());
        let text = match (known, want.allow_modified) {
            (true, _) => format!("the installed firmware is 8BitDo's {from}"),
            (false, true) => format!("the installed firmware ({from}) is not a known original; allowed"),
            (false, false) => format!(
                "the installed firmware ({from}) is not a known original of 8BitDo; the command line replaces it with --allow-modified"
            ),
        };
        self.add("installed firmware", known || want.allow_modified, text);

        // The second chip is only written if the version changes: that is left to an update with the original.
        if !file.functions().is_empty() && version != file.version() {
            let to = firmware_string(file.version());
            let text = format!("they need the installed firmware {to}: install the same file first without them");
            self.add("extra functions", false, text);
        }
        let to = full_name(file.version(), file.functions());
        // An older version of the same functions is not "the same" either.
        if version == file.version() && runs.is_some_and(|has| has.is_outdated() || has.functions != file.functions()) {
            self.add("version", true, format!("{to} replaces {from}"));
            return Ok(Some((before, runs)));
        }
        let (newer, allowed) = (file.version() > version, want.allow_same_or_older);
        let what = format!("{to} is {} the installed {from}", if newer { "newer than" } else { "not newer than" });
        let hint = match (newer, allowed) {
            (true, _) => "",
            (false, true) => "; allowed",
            (false, false) => "; the command line installs it all the same with --allow-same-or-older",
        };
        self.add("version", newer || allowed, what + hint);
        Ok(Some((before, runs)))
    }
}

fn restart_how(target: Target) -> &'static str {
    match target {
        Target::Dongle => "unplug it and plug it in again",
        _ => "unplug the cable, hold Home until it is off, and connect it again",
    }
}

/// The controller's bootloader has no way out but a command (see [`recover`]) and the power. It does not look at the
/// cable. That Home cuts the power is known from other people only.
fn leave_bootloader(target: Target) -> &'static str {
    match target {
        Target::Dongle => "unplug it and plug it in again",
        _ => {
            "unplug the cable (that alone does not end it), hold Home for about 12 seconds, let go, and connect it again \
             without pressing LB or RB"
        }
    }
}

/// "1.10", or "1.10 with extra functions: ...".
fn full_name(version: u16, functions: &[&Module]) -> String {
    firmware_string(version) + &suffix(functions)
}

/// Without an installation. An earlier one can have left something that may not start again.
fn keeps(target: Target, known: bool) -> String {
    let it = name(target);
    if known {
        return format!("the {it} keeps its old firmware");
    }
    format!(
        "the {it} keeps the firmware that it had, which is not a known original. If an installation has damaged it, {} and \
         install the file again",
        stay_on(target)
    )
}

fn stay_on(target: Target) -> &'static str {
    if target == Target::Dongle { "do not unplug it" } else { "do not switch it off" }
}

/// How an update ended: a word for programs and what the user has to know.
struct End {
    state: &'static str,
    text: String,
}

fn end(state: &'static str, text: impl Into<String>) -> End {
    End { state, text: text.into() }
}

/// Checks everything, and with `confirm` installs `file`, which is `want.file` checked. `unsaved`: the daemon knows
/// of settings that are not in the flash.
pub fn install(
    bus: &mut dyn Bus,
    file: Result<&UpdateFile, FileError>,
    want: &Install,
    unsaved: bool,
    gate: &Gate,
    sink: &mut Sink,
) -> Result<Value, OpError> {
    let sink: &mut Sink = &mut percents(sink);
    let mut checks = Checks::default();
    let ready = checks.run(bus, file, want, unsaved, sink);
    conclude("install", checks, want.confirm, ready, |r| update(bus, r, want.stock_led, gate, sink))
}

/// One event per percent: there are thousands of packets.
fn percents(sink: &mut Sink) -> impl FnMut(&str, usize, usize) {
    let mut last = (String::new(), 0);
    move |phase, done, total| {
        let percent = (done * 100).checked_div(total).unwrap_or(0);
        if total == 0 {
            sink(phase, 0, 0);
        } else if (last.0.as_str(), last.1) != (phase, percent) {
            last = (phase.to_owned(), percent);
            sink(phase, percent, 100);
        }
    }
}

/// The result of the checks, or with `confirm` of `run`, which needs all of them to be fine.
fn conclude<R>(
    command: &str,
    checks: Checks,
    confirm: bool,
    ready: Option<R>,
    run: impl FnOnce(R) -> End,
) -> Result<Value, OpError> {
    let version = |v: Option<u16>| v.map(firmware_string);
    let mut result = json!({
        "target": checks.target.map(name),
        "from": version(checks.from),
        "to": version(checks.to),
        "checks": checks.list,
    });
    let e = if !confirm {
        let ok = checks.failed.is_empty();
        result["ready"] = ok.into();
        end("checked", if ok { "everything is fine; nothing was changed" } else { "not possible; nothing was changed" })
    } else {
        match ready.filter(|_| checks.failed.is_empty()) {
            Some(r) => run(r),
            None => return Err(OpError { code: "update_refused", msg: checks.failed.join(". ") }),
        }
    };
    eprintln!("8bitdo4linux: firmware {command}: {}: {}", e.state, e.text);
    result["state"] = e.state.into();
    result["text"] = e.text.into();
    Ok(result)
}

/// Why the transfer ended early.
enum Stop {
    Cancelled,
    Trouble(Trouble),
    /// A block is not what was written, twice.
    Differs,
}

impl From<Trouble> for Stop {
    fn from(t: Trouble) -> Self {
        Stop::Trouble(t)
    }
}

/// Brings the image into the bank for updates and reads all of it back.
fn transfer(t: &mut dyn Transport, file: &UpdateFile, gate: &Gate, sink: &mut Sink) -> Result<(), Stop> {
    let go_on = || if gate.is_cancelled() { Err(Stop::Cancelled) } else { Ok(()) };
    let total = file.blocks().iter().map(|b| b.writes.len()).sum();
    let mut done = 0;
    let write = |t: &mut dyn Transport, b: &update::UpdateBlock, on: &mut dyn FnMut()| -> Result<(), Stop> {
        ask(t, &b.erase, TRIES)?;
        for w in &b.writes {
            go_on()?;
            ask(t, w, TRIES)?;
            on();
        }
        Ok(())
    };
    go_on()?;
    ask(t, &update::unlock(file.target()), TRIES)?;
    for b in file.blocks() {
        go_on()?;
        if sums(t, &b.checksum)? == b.sums {
            done += b.writes.len(); // from an earlier try
            sink("transfer", done, total);
            continue;
        }
        go_on()?;
        write(t, b, &mut || {
            done += 1;
            sink("transfer", done, total);
        })?;
    }
    for (i, b) in file.blocks().iter().enumerate() {
        go_on()?;
        if sums(t, &b.checksum)? != b.sums {
            write(t, b, &mut || {})?;
            if sums(t, &b.checksum)? != b.sums {
                return Err(Stop::Differs);
            }
        }
        sink("verify", i + 1, file.blocks().len());
    }
    go_on()
}

/// What is known after the install command.
enum Recorded {
    Yes,
    /// The record is not there or damaged, so nothing will happen.
    No,
    /// It could not be read, or it is another one.
    Unclear,
    /// The device went away. If the record was written, the restart installs the image.
    Gone,
}

/// `c4`, until the record can be read back.
fn record(t: &mut dyn Transport, file: &UpdateFile) -> Recorded {
    let mut waiting = false;
    for _ in 0..TRIES {
        // Whatever it answers, only the record counts. Sending the same again is safe.
        if let Err(Trouble::Gone(_)) = ask(t, &file.install(), 1) {
            return Recorded::Gone;
        }
        match read_record(t, file.target()) {
            Ok(r) if r.installs(file) => return Recorded::Yes,
            Ok(r) => waiting = r.is_waiting(),
            Err(Trouble::Gone(_)) => return Recorded::Gone,
            Err(_) => return Recorded::Unclear,
        }
    }
    if waiting { Recorded::Unclear } else { Recorded::No }
}

/// The ring light has to be off, or the controller cannot be updated.
struct RingsOff {
    /// The version of the function in what runs.
    version: u8,
    /// The effect that takes its place.
    stock: Option<LedEffect>,
    was_on: bool,
}

impl RingsOff {
    /// Asked of every controller: one with a firmware that is not known may have the function too, and one without it can
    /// have been left with dark rings.
    fn ensure(&mut self, t: &mut dyn Transport, (target, known): (Target, bool)) -> Result<(), End> {
        if target == Target::Dongle {
            return Ok(());
        }
        let left = match read_led(t, &mut |_, _, _| {}) {
            // An installation is also the way to repair the second chip, which does not answer then.
            Err(_) if self.version == 0 => return Ok(()),
            Err(e) => Err(e),
            Ok(_) => extra::leave_rings(t, self.stock, self.version >= STAR_SINCE),
        };
        let (led, on) = left.map_err(|e| {
            let text =
                "nothing was installed, because the ring light has to be off for it and could not be switched off";
            end("stopped", format!("{text}: {}; {}", e.msg, keeps(target, known)))
        })?;
        (self.stock, self.was_on) = (Some(led), self.was_on || on);
        Ok(())
    }
}

/// Switches the ring light off before anything is written: nobody has tried what happens if it draws while a firmware is
/// installed. And once more before there is no way back, for the star button can switch it on during the transfer, and
/// without its function the rings would stay dark.
fn update(bus: &mut dyn Bus, mut ready: Ready, stock: Option<LedEffect>, gate: &Gate, sink: &mut Sink) -> End {
    let has = ready.rings > 0;
    let stays = ready.file.functions().contains(&&RINGS);
    let mut rings = RingsOff { version: ready.rings, stock, was_on: false };
    if let Err(e) = rings.ensure(&mut *ready.t, (ready.file.target(), ready.known)) {
        return e;
    }
    let mut e = transfer_and_install(bus, ready, &mut rings, gate, sink);
    if rings.was_on {
        e.text += ". The ring light was switched off for the installation";
        // Only if its function is there now and also after the next restart.
        let there = match e.state {
            "installed" | "installed_incomplete" => stays,
            "stopped" | "cancelled" | "not_installed" => has,
            _ => has && stays,
        };
        if there {
            e.text += ". \"8bitdo4linux settings rings set <effect>\" switches it on again, and \"8bitdo4linux settings \
                       rings get\" shows which effect is stored";
        }
    }
    e
}

fn transfer_and_install(bus: &mut dyn Bus, ready: Ready, rings: &mut RingsOff, gate: &Gate, sink: &mut Sink) -> End {
    let Ready { file, node, mut t, before, known, .. } = ready;
    let (target, it) = (file.target(), name(file.target()));
    let cancelled = || end("cancelled", format!("cancelled; {}", keeps(target, known)));
    let stopped = |why: String| {
        let text = format!(
            "nothing was installed: {why}; {}. Connect it again and start over; the parts that are done are skipped",
            keeps(target, known)
        );
        end("stopped", text)
    };
    match transfer(&mut *t, file, gate, sink) {
        Ok(()) => {}
        Err(Stop::Cancelled) => return cancelled(),
        Err(Stop::Trouble(e)) => return stopped(e.to_string()),
        Err(Stop::Differs) => return stopped("it does not hold what was written".into()),
    }
    if let Err(e) = rings.ensure(&mut *t, (target, known)) {
        return e;
    }
    // Once more, right before there is no way back.
    match ask(&mut *t, &commands::attached_pid(), TRIES) {
        Ok(r) if commands::parse_attached_pid(&r) == Some(target.pid()) => {}
        Ok(_) => return stopped("another device answers".into()),
        Err(e) => return stopped(e.to_string()),
    }
    match low_battery(&mut *t, target) {
        Ok(None) => {}
        Ok(Some(p)) => return stopped(format!("the battery is at {p} %, and it needs {BATTERY_MIN} %")),
        Err(e) => return stopped(e.to_string()),
    }
    if target == Target::Dongle {
        match is_linked(&mut *t, &node) {
            Ok(false) => {}
            Ok(true) => return stopped("a controller was switched on".into()),
            Err(e) => return stopped(e.to_string()),
        }
    }
    if !gate.no_return() {
        return cancelled();
    }
    sink("installing", 0, 0);
    let recorded = record(&mut *t, file);
    match recorded {
        Recorded::No => return stopped("it did not take the install command".into()),
        Recorded::Unclear => {
            let how = restart_how(target);
            return end(
                "unclear",
                format!(
                    "the new firmware is completely in the {it}, but it is not known whether it will be installed. Restart \
                     it now: {how}. Leave it alone for a minute, then {COMPARE}"
                ),
            );
        }
        // Once: without an answer it may be restarting already.
        Recorded::Yes => _ = ask(&mut *t, &update::restart(target), 1),
        Recorded::Gone => {}
    }
    drop(t);
    sink("restarting", 0, 0);
    after(bus, file, &node, (&before, known), matches!(recorded, Recorded::Yes), sink)
}

/// What a device that is back says about itself.
struct Back {
    running: Vec<(u16, u32)>,
    waiting: bool,
    /// The second chip answers. A dongle has none.
    chip: bool,
    /// It is set to an effect in which it shows only what the function for the ring light sends.
    rings: bool,
}

/// For a firmware without that function. Otherwise it looks like a broken chip.
fn dark(back: &Back) -> &'static str {
    if back.rings {
        ". The lights around the sticks are dark, because the controller is still set to the ring light, which this \
         firmware does not have. \"8bitdo4linux settings rings off\" or the star button on the controller brings them back"
    } else {
        ""
    }
}

fn look_again(t: &mut dyn Transport, (target, version): (Target, u16), sink: &mut Sink) -> Result<Back, Trouble> {
    let (_, pid) = read_head(t, target)?;
    if pid != target.pid() {
        return Err(Trouble::Refused);
    }
    let running = read_running(t, (target, version), "compare", sink)?;
    let waiting = read_record(t, target)?.is_waiting();
    // Its answer comes from the second chip. The controller leaves out some of them (see `read_led`).
    let led = if target == Target::Dongle { None } else { ask(t, &commands::led_effect_get(), TRIES).ok() };
    let rings = led.as_deref().and_then(commands::parse_led_effect).is_some_and(rings::is_ours);
    Ok(Back { running, waiting, chip: target == Target::Dongle || led.is_some(), rings })
}

/// Waits until the device is back, but not as `old`, and reads what runs on it. `None`: not in time.
fn come_back(bus: &mut dyn Bus, what: (Target, u16), old: &Node, sink: &mut Sink) -> Option<Back> {
    let deadline = bus.elapsed() + RETURN_WAIT;
    while bus.elapsed() < deadline {
        bus.pause(LOOK_EVERY);
        // A device that is not ready yet, or restarts once more, is asked again later.
        if let Ok(mut found) = candidates(bus, what.0, Some(old), 1)
            && let (Some((_, mut t)), true) = (found.pop(), found.is_empty())
            && let Ok(back) = look_again(&mut *t, what, sink)
        {
            return Some(back);
        }
    }
    None
}

/// Waits for the device and says what runs on it. It only reads.
fn after(
    bus: &mut dyn Bus,
    file: &UpdateFile,
    old: &Node,
    (before, known): (&[(u16, u32)], bool),
    recorded: bool,
    sink: &mut Sink,
) -> End {
    let (it, how) = (name(file.target()), restart_how(file.target()));
    let to = full_name(file.version(), file.functions());
    let Some(back) = come_back(bus, (file.target(), file.version()), old, sink) else {
        let nodes = bus.nodes();
        if nodes.iter().any(|n| n.kind == Kind::Bootloader) {
            let last = match file.target() {
                Target::Dongle => {
                    "If it is in the bootloader again, it needs the original firmware from a tool that can talk to the \
                     bootloader; this one cannot"
                }
                _ => update::RESCUE,
            };
            return end(
                "bootloader",
                format!(
                    "the {it} stays in its bootloader and does not work at the moment. The update may still wait in it, and \
                     is installed when it leaves the bootloader. Do this: {}. Then leave it alone for a minute, and \
                     {COMPARE}. {last}",
                    leave_bootloader(file.target())
                ),
            );
        }
        if recorded && nodes.iter().any(|n| n.sysdev == old.sysdev) {
            return end(
                "waiting",
                format!(
                    "firmware {to} is ready in the {it}, but it did not restart. It is installed at the next restart: \
                     {how}. Then leave it alone for a minute"
                ),
            );
        }
        let last = if file.target() == Target::Dongle { String::new() } else { format!(". {}", update::RESCUE) };
        return end(
            "unknown",
            format!(
                "the {it} did not come back within {} seconds. It may still be installing: leave it alone for two \
                 minutes. Then restart it: {how}, and {COMPARE}{last}",
                RETURN_WAIT.as_secs()
            ),
        );
    };
    // First: when the installed version is installed again, what runs is right before the bootloader did anything. A
    // controller whose cable was pulled at the install command goes on with its battery.
    if back.waiting {
        return end(
            "waiting",
            format!(
                "the {it} is back, but the update still waits in it and is installed at the next restart: {how}. Then leave \
                 it alone for a minute"
            ),
        );
    }
    // Without the rest of the last flash block, which is not in the file.
    let new: Vec<_> = file.blocks().iter().map(|b| b.sums).collect();
    if back.running.starts_with(&new) {
        let mut text = format!("firmware {to} is installed and was read back completely");
        if file.target() != Target::Dongle {
            text += if back.chip {
                ". Try both sticks, the triggers and the lights: their chip cannot be compared"
            } else {
                ". But the chip for sticks, triggers and lights does not answer. Restart the controller; if that does not \
                 help, install the other version and then this one again"
            };
            // They need this version to be there already.
            if !back.chip && !file.functions().is_empty() {
                text += ", first without extra functions, then with them";
            }
            if !file.functions().contains(&&RINGS) {
                text += dark(&back);
            }
        }
        let state = if back.chip { "installed" } else { "installed_incomplete" };
        return end(state, text);
    }
    if back.running == before {
        return end(
            "not_installed",
            format!(
                "the {it} is back, and nothing was installed: {}. No update is waiting in it, and it can be tried again",
                keeps(file.target(), known)
            ),
        );
    }
    let without = if file.functions().is_empty() { "" } else { " without extra functions" };
    end(
        "damaged",
        format!(
            "the {it} runs, but its firmware is neither the old nor the new one: {}, and install the file again now{without} \
             (on the command line with --allow-modified and --allow-same-or-older)",
            stay_on(file.target())
        ),
    )
}

#[cfg(test)]
pub mod sim;
#[cfg(test)]
#[path = "../../../proto/src/update/synthetic.rs"]
mod synthetic;
#[cfg(test)]
pub mod tests;
