//! The single worker that owns all device I/O.
//!
//! One thread, one poll loop over: a wake pipe (jobs from socket clients), the kernel uevent
//! netlink socket (hotplug), and the uhid fds of the virtual battery devices. Battery sampling
//! is a small per-device state machine driven by deadlines, so nothing blocks for seconds.
//! Device operations (profiles, settings, macros, rumble) are [`Job::Op`]s executed here, one at a
//! time; while one runs the device is marked busy and no sample is scheduled for it, and sampling
//! resumes only after a short quiet time ([`OP_QUIET`]).
//! While at least one client watches the state, the active slot is read every [`ACTIVE_POLL`]
//! so that a profile switch with the controller's own button reaches the clients.
//!
//! In D-input mode the controller is only read: nothing is sent to it, its node is opened without write
//! access and only for a moment ([`Dev::open`], [`read_battery`]), because it sends about 1000 reports per
//! second to whoever has it open. It has the same id as in X-input mode, so what is still to be saved or put
//! back there ([`Left`]) has to wait until that mode is back.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::socket::{AddressFamily, MsgFlags, NetlinkAddr, SockFlag, SockProtocol, SockType, bind, recv, socket};

use crate::hidraw::{self, HidrawInfo};
use crate::hub::Hub;
use crate::model::{self, Model, Reading};
use crate::ops::update::{self, Bus, Gate, Install};
use crate::ops::{self, BootTransport, HidrawTransport, Op, OpError, Outcome, Reached, Traced, Transport};
use crate::smooth::median;
use crate::state::{CalibrationState, Connection, DeviceState, Mode, PROTOCOL, ProfilesSummary, State};
use crate::uhid::UhidBattery;
use eightbitdo_proto::commands::{CalTarget, DeviceInfo, rumble_report};
use eightbitdo_proto::dinput;
use eightbitdo_proto::firmware::Target;
use eightbitdo_proto::profile::{Config, GamepadMode, LedEffect, Rumble};
use eightbitdo_proto::ultimate2;
use eightbitdo_proto::update::{UpdateFile, boot};

/// Reads per sample, spacing between them, and spacing between samples.
const READS_PER_SAMPLE: usize = 3;
const READ_SPACING: Duration = Duration::from_secs(2);
const SAMPLE_INTERVAL: Duration = Duration::from_secs(60);
const REPLY_TIMEOUT: Duration = Duration::from_millis(1000);
/// Hotplug events are coalesced; sysfs is rescanned this long after the last one.
const RESCAN_DELAY: Duration = Duration::from_millis(300);
/// Safety net in case a uevent was missed.
const FULL_RESCAN: Duration = Duration::from_secs(30);
/// Quiet time after a controller links before the first query: the dongle re-enumerates once
/// right after linking, and the evdev nodes held by `evdev::hold` must be open first.
const SETTLE: Duration = Duration::from_millis(500);
/// If the link drops this soon after a query, the query is assumed to have caused it and the
/// settle time for that device is doubled (up to SETTLE_MAX), so a power-on/off loop cannot form.
const BLAME_WINDOW: Duration = Duration::from_secs(10);
const SETTLE_MAX: Duration = Duration::from_secs(300);
/// Only a link that drops this soon after it came up can be the power-on/off loop the settle
/// backoff guards against. Later drops are the idle auto-off or the user (with the active-slot
/// poll every few seconds, every such drop comes "right after a query").
const LOOP_WINDOW: Duration = Duration::from_secs(60);
/// A client request during the settle time waits for its end when that is this close, instead of
/// failing with `device_busy` (a client loads right when the controller appears).
const SETTLE_WAIT_MAX: Duration = Duration::from_secs(3);
/// No battery query this soon after a device operation.
const OP_QUIET: Duration = Duration::from_secs(2);
/// Spacing of the active-slot reads while a client watches (the header read of `profile active`),
/// and the pause after a failed one.
const ACTIVE_POLL: Duration = Duration::from_secs(3);
const ACTIVE_POLL_BACKOFF: Duration = Duration::from_secs(60);
/// `settings set --live`: the commit follows this long after the last change, so that trying out
/// colours is one flash erase and not one per change.
const COMMIT_DELAY: Duration = Duration::from_secs(5);
/// The next try after a commit without an answer.
const COMMIT_BACKOFF: Duration = Duration::from_secs(60);
/// After a comparison of the firmware over the dongle a restart of the controller does not show for this long:
/// the dongle keeps its USB mode for about 20 s.
const RESTART_HIDDEN: Duration = Duration::from_secs(25);
/// A calibration session ends without saving if no `calibrate save` arrives within this time.
const CALIBRATION_TIMEOUT: Duration = Duration::from_secs(120);
/// `rumble hold` runs the motors this long unless it is repeated: a client that crashes or loses its
/// connection must not leave them running. Below the controller's own limit (about 1 s per command).
const RUMBLE_HOLD: Duration = Duration::from_millis(700);

/// An open calibration session of one controller (the chip itself has no notion of it).
#[derive(Debug, Clone, Copy)]
struct Calibration {
    target: CalTarget,
    since: u64,
    deadline: Instant,
}

/// Vibration levels replaced by the highest ones in the working copy, for a `rumble hold --full`.
#[derive(Debug, Clone, Copy)]
struct Raised {
    bank: GamepadMode,
    slot: usize,
    /// What to put back.
    saved: Rumble,
}

/// What the working copy of a controller has that its flash has not, for when its link is lost: that
/// happens, or the link changes to the cable, without the controller being switched off.
#[derive(Debug, Clone)]
struct Left {
    raised: Option<Raised>,
    unsaved: bool,
    torn: bool,
    commit_at: Option<Instant>,
    flash: Option<Config>,
    bank: Option<GamepadMode>,
    stored: Option<Option<u8>>,
    /// See [`Dev::in_step`].
    in_step: bool,
}

fn full(r: Rumble) -> Rumble {
    Rumble { left: 1.0, right: 1.0, ..r }
}

pub enum Job {
    /// Sample all devices now; the sender is signalled when every sample finished.
    Refresh(Sender<()>),
    /// A device operation; the result goes back through `done`.
    Op(Box<OpJob>),
    /// The daemon ends: commit what is not saved, signal the sender and do nothing more.
    Shutdown(Sender<()>),
}

pub struct OpJob {
    /// Device id; `None` = the only connected one.
    pub device: Option<String>,
    pub op: Op,
    pub progress: ops::BoxedSink,
    /// Gets the result before `progress` is dropped.
    pub done: Sender<Result<serde_json::Value, OpError>>,
    /// The client was told that the operation failed: do not start it any more.
    pub abandoned: Arc<AtomicBool>,
}

/// Handle for other threads to submit jobs.
pub struct Handle {
    tx: Sender<Job>,
    wake: UnixStream,
    /// A client starts it before it submits an [`Op::is_update`]; the worker ends it. It is here because a
    /// cancel cannot be a job: the worker is busy with the update.
    pub update: Arc<Gate>,
}

impl Handle {
    /// Without a worker: the jobs go to the receiver.
    #[cfg(test)]
    pub fn for_test() -> (Handle, Receiver<Job>) {
        let (tx, rx) = channel();
        (Handle { tx, wake: UnixStream::pair().unwrap().1, update: Arc::default() }, rx)
    }

    pub fn submit(&self, job: Job) {
        if self.tx.send(job).is_ok() {
            self.wake();
        }
    }

    /// Makes the worker look at its deadlines again (e.g. a client started watching).
    pub fn wake(&self) {
        let _ = (&self.wake).write(&[1]);
    }
}

pub struct Options {
    /// Create the virtual battery device (needs /dev/uhid).
    pub uhid: bool,
}

/// What a scan found, by device id.
type Found = BTreeMap<String, (&'static dyn Model, Mode, HidrawInfo)>;

struct Dev {
    id: String,
    model: &'static dyn Model,
    mode: Mode,
    node: PathBuf,
    /// The hid device behind `node`; every re-enumeration makes a new one.
    sysdev: PathBuf,
    connection: Connection,
    /// Samples in progress: raw reads so far and how many attempts were made.
    reads: Vec<u8>,
    attempts: usize,
    sampling: bool,
    next: Instant,
    /// No query before this instant (see SETTLE).
    ready_at: Instant,
    /// When the last query was sent, to blame a link drop on it.
    last_query: Option<Instant>,
    /// When this link came up.
    linked_at: Instant,
    /// Completed samples on this link; a second one proves the settle time was enough.
    samples: u32,
    battery: Option<u8>,
    last: Option<Reading>,
    /// What the dongle, or the controller on the cable, says about itself; asked for once.
    attached: Option<DeviceInfo>,
    uhid: Option<UhidBattery>,
    uhid_failed: bool,
    /// Its input nodes are held open (see `evdev.rs`).
    held: bool,
    /// A device operation is running: no sampling.
    busy: bool,
    profiles: Option<ProfilesSummary>,
    /// See [`DeviceState::extra_rev`].
    extra_rev: u32,
    /// The configuration as last read, for quick writes (see [`ops::run`]). Maybe outdated: another
    /// computer can change it over another link.
    image: Option<Config>,
    /// Next read of the active slot (only while a client watches).
    next_poll: Instant,
    /// Open calibration session: no battery queries, other commands refused.
    calibration: Option<Calibration>,
    /// The motors run because of a `rumble hold`: stop them at this instant.
    rumble_until: Option<Instant>,
    /// The levels are to be put back when the motors stop. They are nobody's settings: every other
    /// operation, and so every commit, puts them back first, and `image` never shows them raised.
    /// `rumble_until` is set for as long as this is.
    raised: Option<Raised>,
    /// The controller's working copy has settings its flash does not have (see [`Op::SettingsTry`]).
    unsaved: bool,
    /// The last write broke off: the working copy may hold half of it, or what it was to replace. Until a
    /// write goes through, nothing is committed unasked; switched off, the controller has its old content back.
    torn: bool,
    /// A commit went through since the controller was found. Before that nobody knows whether the flash has
    /// what the working copy shows: a write may have broken off while an earlier daemon was running.
    committed: bool,
    /// When to commit it; `None` with `unsaved`: only together with something else.
    commit_at: Option<Instant>,
    /// The configuration before the first write that `unsaved` or `torn` is about, if it is known: what
    /// the flash holds.
    flash: Option<Config>,
    /// The active slot that the flash holds, if it is known: see [`Dev::active_saved`].
    stored: Option<Option<u8>>,
    /// The flash has the active slot of the working copy, which was not read yet.
    in_step: bool,
    /// A write that changes the active slot broke off: if it is another one now, that was us.
    switch_lost: bool,
    /// The profile store that the working copy belongs to, as last read. The controller has one for
    /// 2.4 GHz and one for Bluetooth, and restarts with the other one when its switch is moved.
    bank: Option<GamepadMode>,
    /// Back after a lost link with `unsaved` or `torn` from before. If the controller was switched
    /// off, it has forgotten those settings: the next read tells, by comparing with `flash`. (Its other
    /// profile store shows in `bank`, see [`Dev::run_op`].)
    relinked: bool,
    /// Until then the controller may have been switched off and on without a lost link (see [`RESTART_HIDDEN`]).
    /// Kept until a read after that time: with unsaved settings it means the same as `relinked`.
    hidden_until: Option<Instant>,
}

impl Dev {
    fn new(id: String, model: &'static dyn Model, mode: Mode, info: &HidrawInfo, settle: Duration) -> Self {
        let ready_at = Instant::now() + settle;
        Self {
            id,
            model,
            mode,
            node: info.node.clone(),
            sysdev: info.sysdev.clone(),
            // Telling dongle from cable needs more than the read-only battery query
            // (both are 2dc8:310b with identical strings); not guessed.
            connection: match mode {
                Mode::Xinput => Connection::Unknown,
                Mode::Dinput => Connection::Dongle, // see `Model::mode`
            },
            reads: Vec::new(),
            attempts: 0,
            sampling: true,
            next: ready_at,
            ready_at,
            last_query: None,
            linked_at: Instant::now(),
            samples: 0,
            battery: None,
            last: None,
            attached: None,
            uhid: None,
            uhid_failed: false,
            held: false,
            busy: false,
            profiles: None,
            extra_rev: 0,
            image: None,
            next_poll: ready_at,
            calibration: None,
            rumble_until: None,
            raised: None,
            unsaved: false,
            torn: false,
            committed: false,
            commit_at: None,
            flash: None,
            stored: None,
            in_step: false,
            switch_lost: false,
            bank: None,
            relinked: false,
            hidden_until: None,
        }
    }

    /// The node for commands.
    fn open(&self) -> io::Result<File> {
        match self.mode {
            Mode::Xinput => hidraw::open(&self.node, &self.sysdev),
            Mode::Dinput => Err(io::Error::other("nothing is sent in D-input mode")),
        }
    }

    /// May a battery query go out now?
    fn due(&self, now: Instant) -> bool {
        !self.busy && self.calibration.is_none() && self.next <= now && self.ready_at <= now
    }

    /// May the active slot be read now? Only while someone watches, once the profile summary
    /// exists (the first profile read made it), and never inside an operation or calibration.
    fn poll_due(&self, now: Instant, watched: bool) -> bool {
        watched
            && self.profiles.is_some()
            && !self.busy
            && self.calibration.is_none()
            && self.ready_at <= now
            && self.next_poll <= now
    }

    /// Runs a device operation exclusively: no sampling while `f` runs, and none for
    /// [`OP_QUIET`] afterwards (no active-slot read for [`ACTIVE_POLL`]). A drop of the link soon
    /// after is blamed on us like for a query.
    fn exec<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.busy = true;
        self.last_query = Some(Instant::now());
        let r = f(self);
        self.busy = false;
        let now = Instant::now();
        self.last_query = Some(now);
        self.next = self.next.max(now + OP_QUIET);
        self.next_poll = self.next_poll.max(now + ACTIVE_POLL);
        r
    }

    /// One read of the active slot (see [`Dev::poll_due`]).
    fn poll_active(&mut self) {
        let r = match self.open() {
            Ok(file) => {
                let mut t = HidrawTransport(file);
                self.exec(|_| ops::run(&Op::ProfileActive, None, &mut t, &mut |_, _, _| {}))
            }
            Err(e) => Err(OpError::device(format!("open {}: {e}", self.node.display()))),
        };
        self.polled(r, Instant::now());
    }

    /// Takes a poll's result: a different slot changes the state (so watchers get an event), the
    /// same one changes nothing. A failure only delays the next poll; unlike a failed write it
    /// cannot have changed the device, so no revision bump.
    fn polled(&mut self, r: Result<Outcome, OpError>, now: Instant) {
        match r {
            Ok(o) => self.note(&o),
            Err(e) => {
                eprintln!("8bitdo4linux: {}: reading the active profile failed: {}", self.id, e.msg);
                self.next_poll = self.next_poll.max(now + ACTIVE_POLL_BACKOFF);
            }
        }
    }

    /// Keeps the state's profile summary in step with what the operation saw or changed.
    fn note(&mut self, out: &Outcome) {
        let before = self.profiles.as_ref().map(|p| p.active);
        let rev = self.profiles.as_ref().map_or(0, |p| p.rev) + u32::from(out.changed);
        if let Some(c) = &out.config {
            let names = c.slots.iter().map(|s| s.marker.is_enabled().then(|| s.name.text()).flatten()).collect();
            let active = (c.cur_slot < 3).then_some(c.cur_slot as u8);
            let led = self.profiles.as_ref().and_then(|p| p.led);
            self.profiles = Some(ProfilesSummary { active, names, rev, led, unsaved: false, active_saved: None });
        } else if let Some(raw) = out.active
            && let Some(p) = self.profiles.as_mut()
        {
            p.active = (raw < 3).then_some(raw as u8);
            p.rev = rev;
        } else if let Some(p) = self.profiles.as_mut() {
            p.rev = rev;
        }
        if let Some(p) = self.profiles.as_ref().filter(|_| out.config.is_some() || out.active.is_some()) {
            // Another one, but not by us: the profile button, which commits (see `put_back`).
            let button = !std::mem::take(&mut self.switch_lost) && before.is_some_and(|b| b != p.active);
            if std::mem::take(&mut self.in_step) || button {
                self.stored = Some(p.active);
            }
        }
        if let Some(l) = out.led
            && let Some(p) = self.profiles.as_mut()
        {
            p.led = Some(l);
        }
    }

    /// Runs `op` over `t` (see [`Dev::exec`]) and updates the profile summary.
    fn run_op(&mut self, op: &Op, t: &mut dyn Transport, sink: &mut ops::Sink) -> Result<serde_json::Value, OpError> {
        let next_poll = self.next_poll;
        let (hold, raise) = match *op {
            Op::RumbleHold { left, right, full } => (true, full && (left > 0 || right > 0)),
            _ => (false, false),
        };
        let switched = |r: Raised| self.profiles.as_ref().is_some_and(|p| p.active.map(usize::from) != Some(r.slot));
        // Not into a write, nor into the commit that comes by itself: it blocks the worker for longer
        // than a hold lasts. A client that still holds goes on right after it.
        if !hold || self.raised.is_some_and(|r| !raise || switched(r)) {
            self.stop_rumble(t).inspect_err(|_| self.hold_back(op))?;
        }
        if raise && self.raised.is_none() {
            self.exec(|d| d.raise(t))?;
        }
        let res = self.exec(|d| {
            let known = d.image.take();
            if !d.unsaved && !d.torn {
                d.flash.clone_from(&known);
            }
            let t = &mut Traced::new(t);
            let mut out = ops::run(op, known.as_ref(), t, sink);
            // Its other profiles, whatever operation notices it: what was not saved is gone.
            if t.bank.is_some_and(|now| d.bank.is_some_and(|b| b != now)) {
                (d.unsaved, d.torn, d.commit_at, d.flash, d.relinked) = (false, false, None, None, false);
                (d.stored, d.in_step) = (None, true);
            }
            d.bank = t.bank.or(d.bank);
            let first_commit = t.flash.is_some();
            d.flash = t.flash.take().or(d.flash.take());
            if t.reached == Reached::Nothing && matches!(&out, Err(e) if e.code == "device_error") {
                d.hold_back(op);
            }
            // A deletion that broke off: the working copy has no such macro any more, but the flash may.
            if let Op::MacroDelete(slot, index) = *op
                && (d.unsaved || d.torn)
                && matches!(&out, Err(e) if e.code == "bad_args")
                && d.flash.as_ref().is_none_or(|f| ops::has_macro(f, slot, index))
            {
                let result = serde_json::json!({"slot": slot, "index": index, "verified": true});
                out = Ok(Outcome { result, ..Outcome::default() });
            }
            // A write is planned against the working copy. If that holds the values already, nothing
            // was written, but they may not be in the flash. (A reset does not tell whether it wrote.)
            if (d.unsaved || d.torn || !d.committed)
                && op.commits()
                && matches!(&out, Ok(o) if !o.changed || *op == Op::Reset && t.reached == Reached::Nothing)
                && *op != Op::SettingsCommit
                && let Err(e) = ops::run(&Op::SettingsCommit, None, t, sink)
            {
                out = Err(e);
            }
            d.track_commit(op, &out, t.reached, Instant::now());
            if d.may_have_forgotten()
                && op.only_reads()
                && let Ok(Outcome { config: Some(c), .. }) = &out
            {
                d.relinked = false;
                d.hidden_until = d.hidden_until.filter(|t| *t > Instant::now());
                if d.flash.as_ref().is_some_and(|f| ops::same_on_device(f, c)) {
                    (d.unsaved, d.torn, d.commit_at) = (false, false, None);
                }
            }
            d.image = match &out {
                Ok(o) if o.config.is_some() => o.config.clone(),
                // The effect is not part of the configuration, and the active slot is always read.
                Ok(o) if !o.changed || matches!(op, Op::LedSet(_) | Op::ProfileActivate { .. }) => known,
                _ => None,
            };
            if let (Op::RumbleHold { left, right, .. }, Ok(_)) = (op, &out) {
                d.rumble_until = (*left > 0 || *right > 0).then(|| Instant::now() + RUMBLE_HOLD);
            }
            let stored = d.stored;
            // A failed write may still have changed the device; make watchers look again. A failed
            // read has not: they would read again, fail again and never stop.
            match &out {
                Ok(o) => d.note(o),
                Err(_) => d.note(&Outcome { changed: !op.only_reads(), ..Outcome::default() }),
            }
            d.track_active(op, out.is_err(), stored, t.reached, first_commit);
            let rev = d.profiles.as_ref().map(|p| p.rev);
            out.map(|mut o| {
                // So that a client can tell the event about its own change from others.
                if let (Some(rev), Some(m)) = (rev, o.result.as_object_mut()) {
                    m.insert("rev".into(), rev.into());
                }
                if let (Op::SettingsSet(..) | Op::SettingsTry { .. } | Op::SettingsCommit, Some(m)) =
                    (op, o.result.as_object_mut())
                {
                    m.insert("saved".into(), (!d.unsaved).into());
                }
                o.result
            })
        });
        // Repeated several times a second and without a reply from the controller: it must not hold
        // off the active-slot read, or a switch on the controller goes unseen for as long as it runs.
        if hold {
            self.next_poll = next_poll;
        }
        res
    }

    /// Ends a `rumble hold`. It fails if the replaced levels could not be put back; nothing may be
    /// committed then, and it is tried again later.
    fn stop_rumble(&mut self, t: &mut dyn Transport) -> Result<(), OpError> {
        if self.rumble_until.take().is_some()
            && let Err(e) = t.send(&rumble_report(0, 0))
        {
            eprintln!("8bitdo4linux: {}: stopping the motors failed: {e}", self.id);
        }
        let Some(r) = self.raised else { return Ok(()) };
        let res = self.exec(|d| d.put_back(r, t));
        if let Err(e) = &res {
            eprintln!("8bitdo4linux: {}: putting the vibration levels back failed: {}", self.id, e.msg);
            self.rumble_until = Some(Instant::now() + COMMIT_BACKOFF);
        }
        res
    }

    /// [`Dev::stop_rumble`] outside of an operation.
    fn end_rumble(&mut self) {
        match self.open() {
            Ok(file) => _ = self.stop_rumble(&mut HidrawTransport(file)),
            // The controller is gone, and stops by itself.
            Err(_) => self.rumble_until = self.raised.map(|_| Instant::now() + COMMIT_BACKOFF),
        }
    }

    /// Replaces the active profile's vibration levels by the highest ones in the working copy.
    fn raise(&mut self, t: &mut dyn Transport) -> Result<(), OpError> {
        let c = ops::read_rumble(t, self.image.as_ref())?;
        self.note(&Outcome { active: Some(c.cur_slot), ..Outcome::default() });
        self.image = Some(c.clone());
        let slot = usize::from(c.cur_slot);
        // Without a profile, or without levels in it, the controller does not reduce anything.
        let Some(saved) = c.slots.get(slot).filter(|s| s.marker.is_enabled()).map(|s| s.rumble) else { return Ok(()) };
        // Values that are no numbers could not be compared when they are put back.
        let odd = saved.left.is_nan() || saved.right.is_nan();
        if !saved.marker.is_enabled() || saved == full(saved) || odd {
            return Ok(());
        }
        // Before the write: without its answer nobody knows whether it got there.
        self.raised = Some(Raised { bank: c.gamepad_mode, slot, saved });
        self.rumble_until.get_or_insert(Instant::now() + RUMBLE_HOLD);
        ops::write_rumble(t, &c, slot, full(saved))
    }

    fn put_back(&mut self, r: Raised, t: &mut dyn Transport) -> Result<(), OpError> {
        let c = ops::read_rumble(t, self.image.as_ref())?;
        // Else it was switched off in between or has its other profiles now, or somebody else wrote.
        if c.gamepad_mode == r.bank && c.slots[r.slot].rumble == full(r.saved) {
            ops::write_rumble(t, &c, r.slot, r.saved)?;
            // Switched with the profile button, which commits the whole working copy.
            if usize::from(c.cur_slot) != r.slot && !self.torn {
                self.unsaved = true;
                self.flash = None; // the button has changed it
                self.commit_at = Some(Instant::now() + COMMIT_DELAY);
            }
        }
        self.raised = None;
        Ok(())
    }

    /// `op` could not even start to write. What waits for its commit may be just what the client wants to
    /// replace, e.g. to take back a write whose commit had no answer: it is not committed unasked any more.
    fn hold_back(&mut self, op: &Op) {
        if self.unsaved && op.replaces_settings() {
            (self.torn, self.commit_at) = (true, None);
        }
    }

    /// Keeps `unsaved`, `torn` and `commit_at` in step with an operation. Every commit stores the
    /// whole working copy, whatever wrote it.
    fn track_commit(&mut self, op: &Op, out: &Result<Outcome, OpError>, reached: Reached, now: Instant) {
        let live = matches!(op, Op::SettingsTry { .. });
        match out {
            Ok(o) if o.uncommitted => (self.unsaved, self.torn) = (true, false),
            // Without the commit if the read-back failed.
            Ok(o) if o.result["persisted"] == false => {}
            Ok(o) if op.commits() || live && o.changed => {
                (self.unsaved, self.torn, self.committed) = (false, false, true);
            }
            // Nothing to write, because the write that broke off had got there. Maybe it did so before this
            // daemon was started: then the flash may have something else than what was read.
            Ok(_) if live && (self.torn || !self.committed) => {
                if !self.torn && !self.unsaved {
                    self.flash = None;
                }
                (self.unsaved, self.torn) = (true, false);
            }
            Err(_) if op.commits() || live => match reached {
                Reached::Nothing => {}
                Reached::WorkingCopy => (self.torn, self.commit_at) = (true, None),
                Reached::Commit => {
                    (self.unsaved, self.torn) = (true, false);
                    self.flash = None; // it may have the new content already
                    self.commit_at = Some(now + COMMIT_BACKOFF);
                }
                Reached::Flash => (self.unsaved, self.torn, self.committed) = (false, false, true),
            },
            _ => {}
        }
        if !self.unsaved {
            self.commit_at = None;
        } else if out.is_ok() && matches!(op, Op::SettingsTry { hold: false, .. }) {
            self.commit_at = Some(now + COMMIT_DELAY);
        }
    }

    /// Keeps `stored` in step with an operation; `before`: what it was. Every commit stores the active slot.
    fn track_active(
        &mut self,
        op: &Op,
        failed: bool,
        before: Option<Option<u8>>,
        reached: Reached,
        first_commit: bool,
    ) {
        if matches!(op, Op::ProfileActivate { .. }) {
            (self.stored, self.in_step) = (before, false);
        }
        if failed
            && matches!(reached, Reached::WorkingCopy | Reached::Commit)
            && matches!(op, Op::ProfileActivate { .. } | Op::ProfileDelete(_) | Op::Reset)
        {
            self.switch_lost = true;
        }
        if reached == Reached::Commit {
            (self.stored, self.in_step) = (None, false);
        } else if reached == Reached::Flash || first_commit {
            self.stored = self.profiles.as_ref().map(|p| p.active);
            (self.in_step, self.switch_lost) = (self.stored.is_none(), false);
        }
    }

    /// Is the active slot still active after the controller was switched off? `None`: not known, as with a
    /// controller that was there before the daemon.
    fn active_saved(&self) -> Option<bool> {
        if self.in_step {
            return Some(true);
        }
        self.stored.map(|s| self.profiles.as_ref().is_some_and(|p| p.active == s))
    }

    fn left(&self) -> Left {
        Left {
            raised: self.raised,
            unsaved: self.unsaved,
            torn: self.torn,
            commit_at: self.commit_at,
            flash: self.flash.clone(),
            bank: self.bank,
            stored: self.stored,
            in_step: false,
        }
    }

    /// Is the commit of unsaved settings due?
    fn commit_due(&self, now: Instant) -> bool {
        self.calibration.is_none() && self.ready_at <= now && self.commit_at.is_some_and(|t| t <= now)
    }

    /// Is there something to commit when nobody is left to wait for?
    fn savable(&self) -> bool {
        self.unsaved && !self.torn
    }

    fn commit(&mut self) {
        let r = match self.open() {
            Ok(file) => self.save(&mut HidrawTransport(file)),
            Err(e) => Err(OpError::device(format!("open {}: {e}", self.node.display()))),
        };
        if let Err(e) = r {
            eprintln!("8bitdo4linux: {}: saving the settings failed: {}", self.id, e.msg);
            self.commit_at = Some(Instant::now() + COMMIT_BACKOFF);
        }
    }

    /// Was the controller perhaps switched off since the last write? Then a read has to tell what is left.
    fn may_have_forgotten(&self) -> bool {
        self.relinked || self.hidden_until.is_some()
    }

    fn save(&mut self, t: &mut dyn Transport) -> Result<(), OpError> {
        if self.may_have_forgotten() {
            self.run_op(&Op::ProfileGet(ops::Which::All), t, &mut |_, _, _| {})?;
            if !self.unsaved {
                return Ok(());
            }
        }
        self.run_op(&Op::SettingsCommit, t, &mut |_, _, _| {}).map(|_| ())
    }

    /// The versions, each `null` if it could not be read. `dongle` is `null` without one.
    fn firmware(&mut self, t: &mut dyn Transport) -> serde_json::Value {
        if self.attached.is_none() {
            match self.exec(|_| ops::firmware::attached(t)) {
                Ok(i) => self.attached = Some(i),
                Err(e) => eprintln!("8bitdo4linux: {}: reading the firmware version failed: {}", self.id, e.msg),
            }
        }
        let cable = self.attached.map_or(self.connection == Connection::Cable, |i| i.pid != Target::Dongle.pid());
        let on_cable = self.attached.filter(|_| cable).map(|i| (i.firmware_string(), i.beta));
        let (version, beta) = self
            .last
            .as_ref()
            .map(|r| (r.firmware.clone(), r.beta))
            .or(on_cable)
            .map_or((None, false), |(v, b)| (Some(v), b));
        let dongle = serde_json::json!({"version": self.attached.map(|i| i.firmware_string())});
        serde_json::json!({
            "controller": {"version": version, "beta": beta},
            "dongle": if cable { serde_json::Value::Null } else { dongle },
        })
    }

    /// Neither a query that repeats by itself nor a write: it has no part in the settle backoff, the unsaved
    /// settings or the profile revision.
    fn compare_firmware(&mut self, t: &mut dyn Transport) -> Result<serde_json::Value, OpError> {
        self.stop_rumble(t)?; // it takes longer than a hold lasts
        let last_query = self.last_query;
        let r = self.exec(|_| ops::run(&Op::FirmwareCompare, None, t, &mut |_, _, _| {}));
        self.last_query = last_query;
        let v = r?.result;
        if !v["dongle"].is_null() {
            self.hidden_until = Some(Instant::now() + RESTART_HIDDEN);
        }
        Ok(v)
    }

    /// The settings of the extra functions. Like [`Dev::compare_firmware`], which it does first. They have no part in the
    /// profiles, but the ring light changes the lighting effect. `stock`: the one from before it, as far as it is known.
    fn extra(
        &mut self,
        op: &Op,
        t: &mut dyn Transport,
        stock: &mut Option<LedEffect>,
    ) -> Result<serde_json::Value, OpError> {
        self.stop_rumble(t)?;
        let last_query = self.last_query;
        let r = self.exec(|_| match op {
            Op::RingsSet(want) => ops::extra::rings_set(t, *want, stock),
            Op::RingsOff => ops::extra::rings_off(t, *stock),
            _ => ops::run(op, None, t, &mut |_, _, _| {}),
        });
        self.last_query = last_query;
        // Also after a failure, and if nobody knows the way: too often costs one read before the next commit.
        let on_cable = self.attached.is_some_and(|i| i.pid != Target::Dongle.pid());
        if !on_cable && self.connection != Connection::Cable {
            self.hidden_until = Some(Instant::now() + RESTART_HIDDEN);
        }
        // Also after a failure, which may have changed something.
        self.extra_rev += u32::from(!op.only_reads());
        let o = r?;
        self.note(&Outcome { led: o.led, ..Outcome::default() });
        Ok(o.result)
    }

    /// During a calibration session only `save` and `abort` are allowed, in D-input mode nothing at all.
    fn gate(&self, op: &Op) -> Result<(), OpError> {
        if self.mode == Mode::Dinput {
            return Err(OpError::read_only());
        }
        match (&self.calibration, op) {
            (Some(_), Op::CalibrateSave(_) | Op::CalibrateAbort) | (None, _) => Ok(()),
            (Some(c), _) => Err(OpError {
                code: "device_busy",
                msg: format!(
                    "calibration ({}) is in progress: finish it with calibrate save or calibrate abort",
                    c.target.name()
                ),
            }),
        }
    }

    fn begin_calibration(&mut self, target: CalTarget) {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.calibration = Some(Calibration { target, since, deadline: Instant::now() + CALIBRATION_TIMEOUT });
    }

    /// Ends a session whose time is up (nothing is saved or sent); true if one ended.
    fn expire_calibration(&mut self, now: Instant) -> bool {
        if self.calibration.is_some_and(|c| c.deadline <= now) {
            eprintln!("8bitdo4linux: {}: calibration timed out after 120 s, session ended without saving", self.id);
            self.calibration = None;
            self.next = self.next.max(now + OP_QUIET);
            return true;
        }
        false
    }

    fn restart_sampling(&mut self) {
        self.reads.clear();
        self.attempts = 0;
        self.sampling = true;
        self.next = Instant::now().max(self.ready_at);
    }

    fn state(&self) -> DeviceState {
        DeviceState {
            id: self.id.clone(),
            model: self.model.key(),
            name: self.model.name(),
            mode: self.mode,
            connection: self.connection,
            battery_percent: self.battery,
            charging: match self.connection {
                Connection::Cable => Some(true),
                Connection::Dongle => Some(false),
                Connection::Unknown => None,
            },
            firmware: self.last.as_ref().map(|r| r.firmware.clone()),
            colour: self.last.as_ref().map(|r| r.colour),
            hidraw: self.node.display().to_string(),
            profiles: self.profiles.clone().map(|p| ProfilesSummary {
                unsaved: self.unsaved || self.torn,
                active_saved: self.active_saved(),
                ..p
            }),
            extra_rev: self.extra_rev,
            calibration: self.calibration.map(|c| CalibrationState { target: c.target.name(), since: c.since }),
        }
    }
}

/// The USB side of a firmware update.
struct Usb {
    /// The hid devices whose input nodes are held.
    held: Vec<PathBuf>,
    start: Instant,
}

/// What a node is for an update.
fn update_kind(i: &HidrawInfo) -> Option<update::Kind> {
    if let Some((_, mode)) = model::find(i) {
        return (mode == Mode::Xinput).then_some(update::Kind::Config);
    }
    match (i.bus, i.vid, i.pid) {
        // The only interface of a dongle without a controller; its descriptor starts with usage page 0xFFA0.
        (3, ultimate2::VID, 0x6013) if i.rdesc_head.starts_with(&[0x06, 0xa0, 0xff]) => Some(update::Kind::Idle),
        (3, ultimate2::VID, 0x3208) => Some(update::Kind::Bootloader),
        _ => None,
    }
}

impl Bus for Usb {
    fn nodes(&mut self) -> Vec<update::Node> {
        let node = |i: HidrawInfo| Some(update::Node { kind: update_kind(&i)?, path: i.node, sysdev: i.sysdev });
        hidraw::scan().into_iter().filter_map(node).collect()
    }
    fn open(&mut self, node: &update::Node) -> Result<Box<dyn Transport>, String> {
        if !self.held.contains(&node.sysdev) {
            // As in `Worker::take_in`: let all its nodes appear, hold them, and leave it alone for a moment.
            self.pause(RESCAN_DELAY);
            match node.kind {
                update::Kind::Config => _ = crate::evdev::hold_all(&node.sysdev)?,
                _ => _ = crate::evdev::hold(&node.sysdev), // it has none
            }
            self.pause(SETTLE);
            self.held.push(node.sysdev.clone());
        }
        let file = hidraw::open(&node.path, &node.sysdev).map_err(|e| format!("open {}: {e}", node.path.display()))?;
        let t = HidrawTransport(file);
        Ok(if node.kind == update::Kind::Bootloader { Box::new(BootTransport(t)) } else { Box::new(t) })
    }
    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
    fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
}

pub struct Worker {
    hub: Arc<Hub>,
    rx: Receiver<Job>,
    wake: UnixStream,
    netlink: Option<OwnedFd>,
    devs: BTreeMap<String, Dev>,
    /// Per device id: settle time for its next link (grows when a query seems to drop the link).
    settle: BTreeMap<String, Duration>,
    /// Per device id: what to put back or to save once the controller is there again.
    left: BTreeMap<String, Left>,
    /// By device id: the lighting effect that a controller had before the ring light, as long as the daemon runs.
    stock_led: BTreeMap<String, LedEffect>,
    opts: Options,
    /// The controllers that were there before the daemon are found.
    scanned: bool,
    rescan_at: Option<Instant>,
    next_full_rescan: Instant,
    waiting: Vec<Sender<()>>,
    /// A client was watching in the last pass.
    watched: bool,
    update: Arc<Gate>,
}

pub fn spawn(hub: Arc<Hub>, opts: Options) -> std::io::Result<Handle> {
    let (tx, rx) = channel();
    let (wake_r, wake_w) = UnixStream::pair()?;
    wake_r.set_nonblocking(true)?;
    let netlink = open_uevent_socket()
        .map_err(|e| eprintln!("8bitdo4linux: no uevent socket ({e}); falling back to periodic rescans"))
        .ok();
    let update = Arc::new(Gate::default());
    let mut w = Worker {
        hub,
        rx,
        wake: wake_r,
        netlink,
        devs: BTreeMap::new(),
        settle: BTreeMap::new(),
        left: BTreeMap::new(),
        stock_led: BTreeMap::new(),
        opts,
        scanned: false,
        rescan_at: Some(Instant::now()),
        next_full_rescan: Instant::now() + FULL_RESCAN,
        waiting: Vec::new(),
        watched: false,
        update: update.clone(),
    };
    std::thread::Builder::new().name("worker".into()).spawn(move || w.run())?;
    Ok(Handle { tx, wake: wake_w, update })
}

/// Kernel uevents (multicast group 1): `add@/devices/...\0ACTION=add\0SUBSYSTEM=hidraw\0...`.
fn open_uevent_socket() -> nix::Result<OwnedFd> {
    let fd = socket(
        AddressFamily::Netlink,
        SockType::Datagram,
        SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK,
        SockProtocol::NetlinkKObjectUEvent,
    )?;
    bind(std::os::fd::AsRawFd::as_raw_fd(&fd), &NetlinkAddr::new(0, 1))?;
    Ok(fd)
}

/// Is this uevent datagram about a hidraw node?
fn is_hidraw_event(msg: &[u8]) -> bool {
    msg.split(|&b| b == 0).any(|f| f == b"SUBSYSTEM=hidraw")
}

impl Worker {
    fn run(&mut self) {
        loop {
            self.wait_for_events();
            self.drain_wake();
            self.drain_netlink();
            self.rescan_if_due();
            self.expire_calibrations();
            self.stop_rumble_due();
            self.commit_due();
            self.sample_due();
            self.poll_due();
            self.finish_refreshes();
            self.publish();
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        let watched = self.hub.watched();
        self.devs
            .values()
            // Not during a calibration: no sample is due then, so nothing would move `next` on and
            // the loop would spin on a deadline in the past.
            .filter(|d| d.calibration.is_none())
            .map(|d| d.next.max(d.ready_at))
            .chain(self.devs.values().filter_map(|d| d.calibration.map(|c| c.deadline)))
            .chain(
                self.devs
                    .values()
                    .filter(|d| watched && d.profiles.is_some() && d.calibration.is_none())
                    .map(|d| d.next_poll.max(d.ready_at)),
            )
            .chain(self.devs.values().filter_map(|d| d.rumble_until.map(|t| t.max(d.ready_at))))
            .chain(
                self.devs
                    .values()
                    .filter(|d| d.calibration.is_none())
                    .filter_map(|d| d.commit_at.map(|t| t.max(d.ready_at))),
            )
            .chain(self.rescan_at)
            .chain(std::iter::once(self.next_full_rescan))
            .min()
    }

    fn wait_for_events(&mut self) {
        let timeout =
            self.next_deadline().map_or(Duration::from_secs(30), |d| d.saturating_duration_since(Instant::now()));
        let ms = u16::try_from(timeout.as_millis().min(60_000)).unwrap_or(u16::MAX);
        let ids: Vec<String> = self.devs.iter().filter(|(_, d)| d.uhid.is_some()).map(|(k, _)| k.clone()).collect();
        let ready: Vec<bool>;
        {
            let mut fds = vec![PollFd::new(self.wake.as_fd(), PollFlags::POLLIN)];
            if let Some(nl) = &self.netlink {
                fds.push(PollFd::new(nl.as_fd(), PollFlags::POLLIN));
            }
            let base = fds.len();
            for id in &ids {
                fds.push(PollFd::new(self.devs[id].uhid.as_ref().expect("filtered").as_fd(), PollFlags::POLLIN));
            }
            let _ = poll(&mut fds, PollTimeout::from(ms));
            ready = fds[base..]
                .iter()
                .map(|f| {
                    f.revents()
                        .is_some_and(|r| r.intersects(PollFlags::POLLIN | PollFlags::POLLHUP | PollFlags::POLLERR))
                })
                .collect();
        }
        for (id, r) in ids.iter().zip(ready) {
            if r && let Some(d) = self.devs.get_mut(id)
                && let Some(u) = d.uhid.as_mut()
                && let Err(e) = u.handle_kernel_event()
            {
                eprintln!("8bitdo4linux: uhid for {id}: {e}; recreating on next sample");
                d.uhid = None;
            }
        }
    }

    fn drain_wake(&mut self) {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        while let Ok(job) = self.rx.try_recv() {
            match job {
                Job::Refresh(done) => {
                    // A device in a calibration session is not queried; do not wait for it.
                    self.devs.values_mut().filter(|d| d.calibration.is_none()).for_each(Dev::restart_sampling);
                    self.waiting.push(done);
                }
                Job::Op(job) => self.run_job(*job),
                Job::Shutdown(done) => {
                    self.devs.values_mut().filter(|d| d.rumble_until.is_some()).for_each(Dev::end_rumble);
                    self.devs.values_mut().filter(|d| d.savable()).for_each(Dev::commit);
                    self.publish();
                    let _ = done.send(());
                    // Nothing may be written after that commit; the process ends now.
                    loop {
                        std::thread::park();
                    }
                }
            }
        }
    }

    fn run_job(&mut self, mut job: OpJob) {
        let updates = job.op.is_update();
        if job.abandoned.load(Ordering::Relaxed) {
            if updates {
                self.update.end();
            }
            return;
        }
        let r = if updates {
            let r = self.update_firmware(&job.op, &mut *job.progress);
            self.update.end();
            r
        } else {
            self.run_job_inner(&mut job)
        };
        // The same as `Dev::hold_back`, for a controller that is away or in D-input mode.
        if matches!(&r, Err(e) if matches!(e.code, "no_device" | "read_only_mode")) && job.op.replaces_settings() {
            let named = |id: &String| job.device.as_ref().is_none_or(|d| d == id);
            for (_, l) in self.left.iter_mut().filter(|(id, l)| l.unsaved && named(id)) {
                (l.torn, l.commit_at) = (true, None);
            }
        }
        let _ = job.done.send(r);
    }

    fn update_firmware(&mut self, op: &Op, sink: &mut ops::Sink) -> Result<serde_json::Value, OpError> {
        // What is there now, with its input nodes held.
        self.rescan_at = Some(Instant::now());
        self.rescan_if_due();
        let held = self.devs.values().filter(|d| d.held).map(|d| d.sysdev.clone()).collect();
        let bus = &mut Usb { held, start: Instant::now() };
        let r = match op {
            Op::FirmwareInstall(want) => self.install_on(bus, want, sink),
            // Nothing is sent to other devices: it is refused if there are any.
            Op::FirmwareRecover(want) => {
                let file = want.file.as_deref().map(UpdateFile::parse);
                let file = file.as_ref().map(|f| f.as_ref().map_err(|e| *e));
                update::recover(bus, file, want.confirm, &boot::originals(), &self.update, sink)
            }
            _ => Err(OpError::bad_args("not an update")),
        };
        self.rescan_at = Some(Instant::now());
        r
    }

    /// Nothing else is sent to any controller meanwhile, as this blocks the worker. The daemon may be stopped during
    /// it: until the install command that is the same as a cancel. After it only the restart of the device is left, and
    /// then reading.
    fn install_on(
        &mut self,
        bus: &mut dyn Bus,
        want: &Install,
        sink: &mut ops::Sink,
    ) -> Result<serde_json::Value, OpError> {
        for d in self.devs.values_mut() {
            d.gate(&Op::FirmwareCompare)?;
            let wait = d.ready_at.saturating_duration_since(Instant::now());
            if wait > SETTLE_WAIT_MAX {
                return Err(OpError::just_linked(wait));
            }
            std::thread::sleep(wait);
            if d.rumble_until.is_some() {
                d.end_rumble();
            }
        }
        let file = UpdateFile::parse_with(&want.file, &want.functions);
        // Nobody knows here which controller it is, only that it is a single one.
        let mut stock = self.stock_led.values();
        let want = &Install { stock_led: stock.next().copied().filter(|_| stock.next().is_none()), ..want.clone() };
        update::install(bus, file.as_ref().map_err(|e| *e), want, self.unsaved(), &self.update, sink)
    }

    /// Would a restart of any controller lose settings? Also of one that is not there now: on the cable it may be the
    /// one that was at the dongle.
    fn unsaved(&self) -> bool {
        self.devs.values().any(|d| d.unsaved || d.torn || d.raised.is_some())
            || self.left.values().any(|l| l.unsaved || l.torn || l.raised.is_some())
    }

    fn run_job_inner(&mut self, job: &mut OpJob) -> Result<serde_json::Value, OpError> {
        let id = match (&job.device, self.devs.len()) {
            (Some(id), _) => id.clone(),
            (None, 1) => self.devs.keys().next().expect("one device").clone(),
            (None, 0) => return Err(OpError { code: "no_device", msg: "no controller connected".into() }),
            (None, _) => return Err(OpError::bad_args("several controllers connected; add --device <id>")),
        };
        let d =
            self.devs.get_mut(&id).ok_or_else(|| OpError { code: "no_device", msg: format!("no controller {id}") })?;
        d.gate(&job.op)?;
        if job.op == Op::CalibrateAbort {
            let was = d.calibration.take();
            if let Some(c) = was {
                eprintln!("8bitdo4linux: {id}: calibration ({}) aborted, nothing saved", c.target.name());
            }
            return Ok(serde_json::json!({"aborted": was.is_some()}));
        }
        let mut wait = d.ready_at.saturating_duration_since(Instant::now());
        if !wait.is_zero() && wait <= SETTLE_WAIT_MAX {
            std::thread::sleep(wait);
            wait = Duration::ZERO;
        }
        if !wait.is_zero() {
            d.hold_back(&job.op);
            return Err(OpError::just_linked(wait));
        }
        let file = d.open().map_err(|e| {
            d.hold_back(&job.op);
            OpError::device(format!("open {}: {e}", d.node.display()))
        })?;
        let mut t = HidrawTransport(file);
        match job.op {
            Op::Firmware => return Ok(d.firmware(&mut t)),
            Op::FirmwareCompare => return d.compare_firmware(&mut t),
            Op::SwitchOffGet
            | Op::SwitchOffSet(_)
            | Op::HomeLedGet
            | Op::HomeLedSet(_)
            | Op::RingsGet
            | Op::RingsSet(_)
            | Op::RingsOff
            | Op::ExtraRepair(_) => {
                let mut stock = self.stock_led.get(&id).copied();
                let r = d.extra(&job.op, &mut t, &mut stock);
                // Also after a failure: the ring light may be on.
                self.stock_led.extend(stock.map(|led| (id, led)));
                return r;
            }
            _ => {}
        }
        let mut op = job.op.clone();
        if let Op::CalibrateSave(target) = &mut op {
            let c =
                d.calibration.ok_or_else(|| OpError::bad_args("no calibration in progress; use calibrate start"))?;
            *target = Some(c.target);
        }
        if matches!(op, Op::CalibrateStart(_) | Op::CalibrateSave(_)) {
            d.stop_rumble(&mut t)?;
            // Not a profile operation: no profile revision bump, session handling afterwards.
            let r = d.exec(|_| ops::run(&op, None, &mut t, &mut *job.progress)).map(|o| o.result);
            if r.is_ok() {
                match op {
                    Op::CalibrateStart(target) => d.begin_calibration(target),
                    _ => d.calibration = None,
                }
            }
            return r;
        }
        d.run_op(&op, &mut t, &mut *job.progress)
    }

    fn drain_netlink(&mut self) {
        let Some(nl) = &self.netlink else { return };
        let mut buf = [0u8; 8192];
        while let Ok(n) = recv(std::os::fd::AsRawFd::as_raw_fd(nl), &mut buf, MsgFlags::MSG_DONTWAIT) {
            if n == 0 {
                break;
            }
            if is_hidraw_event(&buf[..n]) {
                self.rescan_at = Some(Instant::now() + RESCAN_DELAY);
            }
        }
    }

    fn rescan_if_due(&mut self) {
        let now = Instant::now();
        let hotplug = self.rescan_at.is_some_and(|t| t <= now);
        if !hotplug && now < self.next_full_rescan {
            return;
        }
        self.rescan_at = None;
        self.next_full_rescan = now + FULL_RESCAN;

        let mut found: Found = BTreeMap::new();
        for info in hidraw::scan() {
            if let Some((m, mode)) = model::find(&info) {
                let id = if info.uniq.is_empty() { info.node.display().to_string() } else { info.uniq.clone() };
                found.insert(id, (m, mode, info));
            }
        }
        self.take_in(found, now);
    }

    fn take_in(&mut self, found: Found, now: Instant) {
        self.forget_missing(&found, now);
        for (id, (m, mode, info)) in found {
            match self.devs.get_mut(&id) {
                Some(d) => d.node = info.node, // the node changes when the device hot-switches
                None => {
                    eprintln!("8bitdo4linux: {} {id} at {}", m.name(), info.node.display());
                    let d = match mode {
                        Mode::Xinput => {
                            // Before any vendor command: keep the controller's input endpoints drained,
                            // or the dongle hangs on its reply (see evdev.rs).
                            let held = crate::evdev::hold(&info.sysdev);
                            if held == 0 {
                                eprintln!("8bitdo4linux: {id}: no input nodes held; queries may hang the dongle");
                            }
                            let settle = settle_for(&self.settle, &id);
                            let mut d = Dev::new(id.clone(), m, mode, &info, settle);
                            d.held = held > 0;
                            d.in_step = self.scanned; // switched on, unless `left` knows better
                            self.adopt(&mut d);
                            d
                        }
                        Mode::Dinput => {
                            // The mode is chosen when switching on, and its profile button saves the active
                            // slot at once. The rest shows when the settings can be read again.
                            if let Some(l) = self.left.get_mut(&id) {
                                (l.stored, l.in_step) = (None, true);
                            }
                            Dev::new(id.clone(), m, mode, &info, SETTLE)
                        }
                    };
                    self.devs.insert(id, d);
                }
            }
        }
        self.scanned = true;
    }

    /// A controller that is back may still have replaced levels and unsaved settings.
    fn adopt(&mut self, d: &mut Dev) {
        let Some(l) = self.left.remove(&d.id) else { return };
        (d.raised, d.unsaved, d.torn, d.commit_at, d.flash) = (l.raised, l.unsaved, l.torn, l.commit_at, l.flash);
        (d.bank, d.stored, d.in_step) = (l.bank, l.stored, l.in_step);
        d.rumble_until = d.raised.map(|_| d.ready_at);
        d.relinked = d.unsaved || d.torn;
    }

    /// Gone: dropping the Dev closes its uhid fd, which destroys the virtual device, and ends
    /// a calibration session.
    ///
    /// A known id on another hid device was gone in between (unseen when an operation blocked the
    /// worker): it starts over too, so its new input nodes are held before the first query.
    fn forget_missing(&mut self, found: &Found, now: Instant) {
        let (settle, left) = (&mut self.settle, &mut self.left);
        self.devs.retain(|id, d| {
            let keep = found.get(id).is_some_and(|(_, _, info)| info.sysdev == d.sysdev);
            if !keep {
                eprintln!("8bitdo4linux: {id} disappeared");
                // Without the settings in D-input mode; what is left of X-input mode stays.
                let known = d.mode == Mode::Xinput;
                if known && (d.raised.is_some() || d.unsaved || d.torn || d.active_saved() != Some(true)) {
                    left.insert(id.clone(), d.left());
                }
                if d.calibration.is_some() {
                    eprintln!("8bitdo4linux: {id}: calibration session ended (device gone), nothing saved");
                }
                if d.unsaved {
                    eprintln!("8bitdo4linux: {id}: its last settings were not saved; switched off, it forgets them");
                }
                if let Some(next) = blamed_settle(d.last_query, d.linked_at, now, settle_for(settle, id)) {
                    eprintln!(
                        "8bitdo4linux: {id} dropped right after a query; waiting {}s after the next link",
                        next.as_secs()
                    );
                    settle.insert(id.clone(), next);
                }
            }
            keep
        });
    }

    fn expire_calibrations(&mut self) {
        let now = Instant::now();
        self.devs.values_mut().for_each(|d| {
            d.expire_calibration(now);
        });
    }

    fn stop_rumble_due(&mut self) {
        let now = Instant::now();
        let due = |d: &&mut Dev| d.rumble_until.is_some_and(|t| t <= now) && d.ready_at <= now;
        self.devs.values_mut().filter(due).for_each(Dev::end_rumble);
    }

    fn sample_due(&mut self) {
        let now = Instant::now();
        let uhid_enabled = self.opts.uhid;
        for d in self.devs.values_mut() {
            if !d.due(now) {
                continue;
            }
            sample_step(d, uhid_enabled);
            // Two samples on one link: the settle time worked, forget any backoff.
            if d.samples >= 2 && d.mode == Mode::Xinput {
                self.settle.remove(&d.id);
            }
        }
    }

    /// Saves unsaved settings when it is time, or when the last watching client went away.
    fn commit_due(&mut self) {
        let now = Instant::now();
        let watched = self.hub.watched();
        let left = std::mem::replace(&mut self.watched, watched) && !watched;
        for d in self.devs.values_mut() {
            if left && d.savable() {
                d.commit_at = Some(now);
            }
            if d.commit_due(now) {
                d.commit();
            }
        }
    }

    /// Device operations ran before this in the same loop pass (jobs are drained first), and
    /// [`Dev::exec`] holds the poll off for a while after each.
    fn poll_due(&mut self) {
        let now = Instant::now();
        let watched = self.hub.watched();
        for d in self.devs.values_mut().filter(|d| d.poll_due(now, watched)) {
            d.poll_active();
        }
    }

    fn finish_refreshes(&mut self) {
        if !self.waiting.is_empty() && self.devs.values().all(|d| !d.sampling) {
            self.waiting.drain(..).for_each(|s| {
                let _ = s.send(());
            });
        }
    }

    fn publish(&self) {
        let state = State { protocol: PROTOCOL, devices: self.devs.values().map(Dev::state).collect() };
        self.hub.set(state);
    }
}

/// One read of the sampling state machine; after the last read of a sample the median is
/// published (and sent to the virtual battery device).
fn sample_step(d: &mut Dev, uhid_enabled: bool) {
    d.attempts += 1;
    let got = read_battery(d);
    if let Some(percent) = got {
        d.reads.push(percent);
    }
    // No reply at all on the first try (e.g. cable): do not spend two more timeouts. In D-input mode the
    // dongle may only not know the level yet.
    let give_up = d.reads.is_empty() && d.mode == Mode::Xinput;
    if d.attempts < READS_PER_SAMPLE && !give_up {
        d.next = Instant::now() + READ_SPACING;
        return;
    }
    if let Some(p) = median(&d.reads) {
        d.battery = Some(p);
        if uhid_enabled {
            update_uhid(d, p);
        }
    } else {
        d.battery = None;
    }
    d.reads.clear();
    d.attempts = 0;
    d.samples += 1;
    d.sampling = false;
    d.next = Instant::now() + SAMPLE_INTERVAL;
}

fn settle_for(settle: &BTreeMap<String, Duration>, id: &str) -> Duration {
    settle.get(id).copied().unwrap_or(SETTLE)
}

/// The settle time to use after a link drop, if the drop came within BLAME_WINDOW of a query and
/// within LOOP_WINDOW of the link coming up.
fn blamed_settle(
    last_query: Option<Instant>,
    linked_at: Instant,
    dropped: Instant,
    current: Duration,
) -> Option<Duration> {
    let q = last_query?;
    let short_link = dropped.saturating_duration_since(linked_at) <= LOOP_WINDOW;
    (short_link && dropped.saturating_duration_since(q) <= BLAME_WINDOW).then(|| (current * 2).min(SETTLE_MAX))
}

/// The raw percentage. In X-input mode this also notes what else the answer tells.
fn read_battery(d: &mut Dev) -> Option<u8> {
    if d.mode == Mode::Dinput {
        return battery_from_input(&d.node)
            .map_err(|e| eprintln!("8bitdo4linux: read {}: {e}", d.node.display()))
            .ok()
            .flatten();
    }
    d.last_query = Some(Instant::now());
    let mut f = d.open().map_err(|e| eprintln!("8bitdo4linux: open {}: {e}", d.node.display())).ok()?;
    let reading = hidraw::query(&mut f, &d.model.battery_request(), REPLY_TIMEOUT, |r| d.model.parse_battery(r))
        .map_err(|e| eprintln!("8bitdo4linux: read {}: {e}", d.node.display()))
        .ok()
        .flatten()?;
    if d.connection == Connection::Unknown {
        let model = d.model;
        if let Ok(Some(c)) =
            hidraw::query(&mut f, &model.connection_request(), REPLY_TIMEOUT, |r| model.parse_connection(r))
        {
            d.connection = c;
        }
    }
    let percent = reading.percent;
    d.last = Some(reading);
    Some(percent)
}

/// The battery level out of the input reports of D-input mode. The node is closed again at once.
pub fn battery_from_input(node: &Path) -> io::Result<Option<u8>> {
    let mut f = hidraw::open_to_read(node)?;
    hidraw::receive(&mut f, REPLY_TIMEOUT, |r| dinput::parse(r)?.battery)
}

fn update_uhid(d: &mut Dev, percent: u8) {
    let charging = d.connection == Connection::Cable;
    if d.uhid.is_none() && !d.uhid_failed {
        // Same name as the controller has over Bluetooth, so desktop battery lists treat both
        // connections as one entry.
        let name = d.model.name().to_string();
        match UhidBattery::create(&name, &d.id, d.model.virtual_product_id()) {
            Ok(u) => d.uhid = Some(u),
            Err(e) => {
                eprintln!("8bitdo4linux: cannot create the virtual battery device: {e}");
                d.uhid_failed = true;
            }
        }
    }
    if let Some(u) = d.uhid.as_mut()
        && let Err(e) = u.report(percent, charging)
    {
        eprintln!("8bitdo4linux: battery report failed: {e}");
        d.uhid = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::tests::{Fake, IMG_02, commits};
    use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
    use eightbitdo_proto::profile::{LedEffect, Marker, Output};

    /// A drop right after our query must lengthen the wait, or the controller would be switched
    /// off again on every power-on (seen with a query 0.3 s after linking).
    #[test]
    fn drop_after_query_doubles_settle_up_to_max() {
        let q = Instant::now();
        assert_eq!(blamed_settle(Some(q), q, q + Duration::from_secs(3), SETTLE), Some(SETTLE * 2));
        assert_eq!(blamed_settle(Some(q), q, q + Duration::from_secs(3), SETTLE_MAX), Some(SETTLE_MAX));
    }

    /// Ordinary power-offs (auto-off after idle, user) are not our fault: no backoff.
    #[test]
    fn drop_long_after_query_is_not_blamed() {
        let q = Instant::now();
        assert_eq!(blamed_settle(Some(q), q, q + Duration::from_secs(45), SETTLE), None);
        assert_eq!(blamed_settle(None, q, q, SETTLE), None);
    }

    /// With the active-slot poll every 3 s, the idle auto-off after 15 minutes always comes
    /// "right after a query". Blaming it would make every later power-on wait longer (seen on the
    /// hardware: the app's first load hit `device_busy`). Only a short-lived link is the loop.
    #[test]
    fn auto_off_after_a_long_link_is_not_blamed_even_right_after_a_poll() {
        let linked = Instant::now();
        let poll = linked + Duration::from_secs(900);
        assert_eq!(blamed_settle(Some(poll), linked, poll + Duration::from_secs(2), SETTLE), None);
    }

    #[test]
    fn recognises_hidraw_uevents_only() {
        let hid = b"add@/devices/x/hidraw/hidraw7\0ACTION=add\0SUBSYSTEM=hidraw\0MAJOR=243\0";
        let usb = b"add@/devices/x\0ACTION=add\0SUBSYSTEM=usb\0";
        assert!(is_hidraw_event(hid));
        assert!(!is_hidraw_event(usb));
    }

    fn test_dev() -> Dev {
        let info = HidrawInfo {
            node: PathBuf::from("/dev/hidraw0"),
            sysdev: PathBuf::new(),
            bus: 3,
            vid: 0x2dc8,
            pid: 0x310b,
            uniq: String::new(),
            rdesc_head: [0x06, 0x7a, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x85],
        };
        let mut d = Dev::new("X".into(), &model::Ultimate2, Mode::Xinput, &info, Duration::ZERO);
        d.next = Instant::now();
        d
    }

    /// A battery query in the middle of a profile write could upset the dongle: none may be
    /// scheduled while an operation runs, nor right after it.
    #[test]
    fn no_battery_sampling_during_or_right_after_an_operation() {
        let mut d = test_dev();
        let later = Instant::now() + Duration::from_millis(10);
        assert!(d.due(later), "a sample is due before the operation");
        let during = d.exec(|d| d.due(later + Duration::from_secs(3600)));
        assert!(!during, "not even a long-overdue sample may run inside an operation");
        assert!(!d.due(Instant::now()), "quiet time after the operation");
        assert!(d.due(Instant::now() + OP_QUIET + Duration::from_millis(50)), "sampling resumes afterwards");
    }

    /// Watchers must see an event after a write even when names and active slot did not change.
    #[test]
    fn summary_revision_counts_changes_and_reads_do_not() {
        let mut d = test_dev();
        let c = eightbitdo_proto::profile::Config::from_slice(include_bytes!(
            "../../proto/tests/fixtures/img_17_R_972.bin"
        ))
        .unwrap();
        d.note(&Outcome { config: Some(c.clone()), ..Outcome::default() });
        let first = d.profiles.clone().unwrap();
        assert_eq!(first.rev, 0);
        assert_eq!(first.names[0].as_deref(), c.slots[0].name.text().as_deref());
        assert_eq!(first.names[1], None);
        d.note(&Outcome { config: Some(c), changed: true, ..Outcome::default() });
        assert_eq!(d.profiles.as_ref().unwrap().rev, 1);
        d.note(&Outcome { active: Some(2), ..Outcome::default() });
        assert_eq!(d.profiles.as_ref().unwrap().active, Some(2));
        assert_eq!(d.profiles.as_ref().unwrap().rev, 1);
    }

    /// A controller that acknowledges nothing.
    struct Silent;
    impl Transport for Silent {
        fn send(&mut self, _: &[u8; 64]) -> std::io::Result<()> {
            Ok(())
        }
        fn recv(&mut self, _: Duration) -> std::io::Result<Option<Vec<u8>>> {
            Ok(None)
        }
    }

    /// Why: a failed operation may have changed anything, so the copy for quick writes must go; and
    /// clients need the revision to tell their own changes from others.
    #[test]
    fn a_failed_operation_drops_the_copy_and_replies_carry_the_revision() {
        let mut d = dev_with_profiles(Some(0));
        d.image = Some(Config::default());
        let r = d.run_op(&Op::RumbleTest { left: 0, right: 0, ms: 1 }, &mut Silent, &mut |_, _, _| {}).unwrap();
        assert_eq!(r["rev"], 4);
        assert!(d.image.is_some(), "a rumble test changes nothing");
        d.run_op(&Op::ProfileList, &mut Silent, &mut |_, _, _| {}).unwrap_err();
        assert!(d.image.is_none());
    }

    /// Why: an app that crashes while a motor runs sends no stop. The worker has to wake up in time
    /// to do it, before the controller's own limit, and only once.
    #[test]
    fn a_hold_that_is_not_repeated_is_stopped() {
        struct Sent(Vec<[u8; 64]>);
        impl Transport for Sent {
            fn send(&mut self, r: &[u8; 64]) -> std::io::Result<()> {
                self.0.push(*r);
                Ok(())
            }
            fn recv(&mut self, _: Duration) -> std::io::Result<Option<Vec<u8>>> {
                Ok(None)
            }
        }
        let mut t = Sent(Vec::new());
        let mut d = test_dev();
        let next_poll = d.next_poll;
        let mut hold = |d: &mut Dev, left, right| {
            d.run_op(&Op::RumbleHold { left, right, full: false }, &mut t, &mut |_, _, _| {}).unwrap();
        };
        hold(&mut d, 0, 9);
        let first = d.rumble_until.expect("a deadline");
        assert!(first <= Instant::now() + Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(5));
        hold(&mut d, 0, 9);
        assert!(d.rumble_until.unwrap() > first, "repeating it goes on");
        assert_eq!(d.next_poll, next_poll, "a switch of the profile on the controller is still seen meanwhile");
        hold(&mut d, 0, 0);
        assert!(d.rumble_until.is_none(), "stopped by the client");
        hold(&mut d, 3, 0);
        let mut w = test_worker();
        let deadline = d.rumble_until;
        w.devs.insert("X".into(), d);
        assert!(w.next_deadline() <= deadline, "the worker wakes up for it");
        let d = w.devs.get_mut("X").unwrap();
        t.0.clear();
        d.stop_rumble(&mut t).unwrap();
        d.stop_rumble(&mut t).unwrap();
        assert_eq!(t.0, [rumble_report(0, 0)]);
    }

    /// Why: clients read again when the revision rises. If a failed read raised it, each attempt on
    /// a stuck dongle would start the next one.
    #[test]
    fn only_a_failed_write_raises_the_revision() {
        let mut d = dev_with_profiles(Some(0));
        let mut rev_after = |op| {
            d.run_op(&op, &mut Silent, &mut |_, _, _| {}).unwrap_err();
            d.profiles.as_ref().unwrap().rev
        };
        for op in [Op::ProfileList, Op::ProfileActive, Op::ProfileGet(ops::Which::All), Op::LedGet, Op::MacroRead(0, 0)]
        {
            assert_eq!(rev_after(op.clone()), 4, "{op:?}");
        }
        assert_eq!(rev_after(Op::LedSet(LedEffect::Off)), 5);
    }

    fn speed(speed: u8, hold: bool) -> Op {
        Op::SettingsTry { slot: 0, patch: serde_json::json!({"hotwheel": {"speed": speed}}), hold }
    }

    /// Why: trying out colours used to be one flash erase per change. Now it is one for all of them,
    /// and until then the state must not claim that they are saved.
    #[test]
    fn live_changes_are_committed_once_after_a_pause() {
        let mut d = test_dev();
        let mut f = Fake::new(IMG_02);
        for n in [3, 4, 5] {
            let r = d.run_op(&speed(n, false), &mut f, &mut |_, _, _| {}).unwrap();
            assert_eq!((&r["verified"], &r["saved"]), (&true.into(), &false.into()));
        }
        assert!(d.state().profiles.unwrap().unsaved);
        let now = Instant::now();
        assert!(!d.commit_due(now + COMMIT_DELAY / 2) && d.commit_due(now + COMMIT_DELAY));
        assert_eq!(commits(&f), 0);
        let rev = d.profiles.as_ref().unwrap().rev;
        d.run_op(&Op::SettingsCommit, &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!((commits(&f), f.flash), (1, f.obj));
        assert!(!d.state().profiles.unwrap().unsaved && !d.commit_due(now + COMMIT_BACKOFF * 2));
        assert_eq!(d.profiles.as_ref().unwrap().rev, rev, "the content is the same: nobody has to read it again");
    }

    /// Why: colours can be tried out and the vibration right after. The test is no write, so it must
    /// not hold off the commit or make it forgotten; and the commit takes seconds, in which nobody
    /// would stop the motors.
    #[test]
    fn a_hold_and_a_pending_commit_leave_each_other_alone() {
        let hold = Op::RumbleHold { left: 9, right: 0, full: false };
        let mut d = test_dev();
        let mut f = Fake::new(IMG_02);
        d.run_op(&hold, &mut f, &mut |_, _, _| {}).unwrap();
        assert!(!d.unsaved && !d.torn && d.commit_at.is_none(), "a hold is no write");
        d.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap();
        let due = d.commit_at;
        f.sent.clear();
        for _ in 0..2 {
            d.run_op(&hold, &mut f, &mut |_, _, _| {}).unwrap();
        }
        assert!(d.unsaved && due.is_some() && d.commit_at == due);
        assert_eq!(f.sent, [rumble_report(9, 0); 2], "no stop between the repeats");
        f.sent.clear();
        d.run_op(&Op::SettingsCommit, &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!(f.sent[0], rumble_report(0, 0), "stopped before the commit");
        assert_eq!((commits(&f), f.sent.iter().filter(|r| r[2] == 0x08).count()), (1, 1));
        assert!(!d.unsaved && d.rumble_until.is_none());
        // Torn stays torn: a hold that works is not the write that repairs it.
        d.torn = true;
        d.run_op(&hold, &mut f, &mut |_, _, _| {}).unwrap();
        assert!(d.torn);
    }

    const FULL: Op = Op::RumbleHold { left: 204, right: 0, full: true };

    /// A controller with profiles 0 (active; left 2 of 5, right off) and 1 saved.
    fn weak() -> Fake {
        let mut c = Config::from_slice(IMG_02).unwrap();
        c.cur_slot = 0;
        c.slots[0].rumble = Rumble { marker: Marker::ENABLED, left: 0.4, right: 0.0 };
        c.slots[1] = c.slots[0].clone();
        Fake::new(&c.to_bytes())
    }

    fn levels(image: &[u8]) -> (f32, f32) {
        let r = Config::from_slice(image).unwrap().slots[0].rumble;
        (r.left, r.right)
    }

    /// Why: a level above the saved one can only be felt if the controller has a higher one, and
    /// nobody has asked to save that. It must be gone with the motors, however they stop.
    #[test]
    fn a_full_hold_lends_the_highest_level_and_puts_the_saved_one_back() {
        let mut f = weak();
        let mut d = test_dev();
        let before = f.obj;
        let op = |d: &mut Dev, f: &mut Fake, op: &Op| d.run_op(op, f, &mut |_, _, _| {}).unwrap();
        op(&mut d, &mut f, &Op::ProfileList);
        let rev = d.profiles.as_ref().unwrap().rev;
        op(&mut d, &mut f, &FULL);
        assert_eq!((levels(&f.obj), levels(&f.flash)), ((1.0, 1.0), (0.4, 0.0)));
        assert_eq!(f.sent.last(), Some(&rumble_report(204, 0)), "only then the motor");
        f.sent.clear();
        op(&mut d, &mut f, &FULL);
        assert_eq!(f.sent, [rumble_report(204, 0)], "a repeat writes nothing");
        assert!(!d.unsaved && d.commit_at.is_none(), "nothing to save");
        assert_eq!(d.profiles.as_ref().unwrap().rev, rev, "nothing to read again either");
        // Released; a level the saved one reaches; not repeated any more (a crash of the app).
        op(&mut d, &mut f, &Op::RumbleHold { left: 0, right: 0, full: false });
        assert!(f.obj == before && d.rumble_until.is_none());
        op(&mut d, &mut f, &FULL);
        op(&mut d, &mut f, &Op::RumbleHold { left: 9, right: 0, full: false });
        assert_eq!((f.obj == before, f.sent.last()), (true, Some(&rumble_report(9, 0))));
        op(&mut d, &mut f, &FULL);
        assert!(d.rumble_until.is_some(), "the worker comes back for it");
        d.stop_rumble(&mut f).unwrap();
        assert_eq!((f.obj == before, commits(&f)), (true, 0));
        // An empty profile record reduces nothing: there is nothing to replace.
        let mut c = Config::from_slice(&before).unwrap();
        c.slots[0].rumble.marker = Marker::NOT_ENABLED;
        let (mut d, mut f) = (test_dev(), Fake::new(&c.to_bytes()));
        op(&mut d, &mut f, &FULL);
        assert!(f.obj == f.flash && d.raised.is_none());
    }

    /// Why: every commit stores the whole working copy, whoever asks for it: a color tried out just
    /// before, another page, the last client leaving.
    #[test]
    fn a_lent_level_is_never_committed() {
        for op in [
            Op::SettingsCommit,
            Op::SettingsSet(0, serde_json::json!({"hotwheel": {"speed": 3}})),
            Op::ProfileDelete(1),
            Op::ProfileActivate { slot: Some(1), persist: true },
        ] {
            let (mut d, mut f) = (test_dev(), weak());
            d.run_op(&speed(4, false), &mut f, &mut |_, _, _| {}).unwrap();
            let due = d.commit_at;
            d.run_op(&FULL, &mut f, &mut |_, _, _| {}).unwrap();
            assert!(due.is_some() && d.commit_at == due && levels(&f.obj) == (1.0, 1.0));
            d.run_op(&op, &mut f, &mut |_, _, _| {}).unwrap();
            assert_eq!((commits(&f), levels(&f.flash), levels(&f.obj)), (1, (0.4, 0.0), (0.4, 0.0)), "{op:?}");
        }
        // Saving a level while it is felt: that one, not the lent one.
        let (mut d, mut f) = (test_dev(), weak());
        d.run_op(&FULL, &mut f, &mut |_, _, _| {}).unwrap();
        let save = Op::SettingsSet(0, serde_json::json!({"rumble": {"left": 0.8}}));
        d.run_op(&save, &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!((levels(&f.flash), d.unsaved), ((0.8, 0.0), false));
    }

    /// Why: if it cannot be put back, a commit would make it permanent. Neither is it given up.
    #[test]
    fn nothing_is_committed_while_a_level_cannot_be_put_back() {
        let write = {
            let (mut d, mut f) = (test_dev(), weak());
            d.run_op(&FULL, &mut f, &mut |_, _, _| {}).unwrap();
            f.sent.iter().position(|r| r[2] == 0x01).unwrap()
        };
        // Also when only the answer to the raising is missing.
        for answers in [write, write + 1, usize::MAX] {
            let (mut d, mut f) = (test_dev(), weak());
            f.answers_left = Some(answers);
            let r = d.run_op(&FULL, &mut f, &mut |_, _, _| {});
            assert_eq!(r.is_ok(), answers == usize::MAX);
            assert!(d.raised.is_some() && d.rumble_until.is_some());
            f.answers_left = Some(0);
            d.unsaved = true;
            d.run_op(&Op::SettingsCommit, &mut f, &mut |_, _, _| {}).unwrap_err();
            assert!(d.unsaved && d.raised.is_some() && d.rumble_until.is_some(), "tried again later");
            assert_eq!(commits(&f), 0);
            f.answers_left = None;
            d.run_op(&Op::SettingsCommit, &mut f, &mut |_, _, _| {}).unwrap();
            assert_eq!((commits(&f), levels(&f.flash), d.raised.is_none()), (1, (0.4, 0.0), true));
        }
    }

    /// Why: the profile button of the controller commits the whole working copy by itself.
    #[test]
    fn a_level_committed_by_the_profile_button_is_put_right() {
        let (mut d, mut f) = (test_dev(), weak());
        d.run_op(&Op::ProfileList, &mut f, &mut |_, _, _| {}).unwrap();
        d.run_op(&FULL, &mut f, &mut |_, _, _| {}).unwrap();
        f.obj[18] = 1;
        f.flash = f.obj;
        d.polled(Ok(Outcome { active: Some(1), ..Outcome::default() }), Instant::now());
        d.run_op(&FULL, &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!((levels(&f.obj), d.raised.unwrap().slot), ((0.4, 0.0), 1), "the new profile is lent it instead");
        assert!(d.unsaved && d.commit_due(Instant::now() + COMMIT_DELAY));
        d.run_op(&Op::SettingsCommit, &mut f, &mut |_, _, _| {}).unwrap();
        let c = Config::from_slice(&f.flash).unwrap();
        assert_eq!((levels(&f.flash), c.slots[1].rumble.left), ((0.4, 0.0), 0.4));
    }

    /// Why: the link can be lost without the controller being switched off, e.g. when the cable is
    /// plugged in: its working copy still has the level. Switched off, it has forgotten it.
    #[test]
    fn a_lent_level_is_remembered_when_the_link_is_lost() {
        let mut f = weak();
        let mut d = test_dev();
        d.run_op(&FULL, &mut f, &mut |_, _, _| {}).unwrap();
        let mut w = test_worker();
        w.devs.insert("X".into(), d);
        w.forget_missing(&BTreeMap::new(), Instant::now());
        for off in [false, true] {
            let mut d = test_dev();
            w.adopt(&mut d);
            assert!(d.raised.is_some() && d.rumble_until == Some(d.ready_at));
            w.left.insert("X".into(), d.left());
            f.sent.clear();
            d.stop_rumble(&mut f).unwrap();
            assert_eq!((levels(&f.obj), f.sent.iter().any(|r| r[2] == 0x01)), ((0.4, 0.0), !off));
        }
    }

    /// Why: a link that is lost while the controller stays on must not turn a colour that everybody
    /// sees into one that nobody saves. Switched off, the controller has its old colours back: calling
    /// those saved, or erasing the flash for them, would be wrong.
    #[test]
    fn unsaved_settings_are_remembered_when_the_link_is_lost() {
        let read = Op::ProfileGet(ops::Which::All);
        for (off, broken) in [(false, false), (true, false), (false, true), (true, true)] {
            let (mut d, mut f) = (test_dev(), Fake::new(IMG_02));
            d.run_op(&read, &mut f, &mut |_, _, _| {}).unwrap();
            if broken {
                let mut whole = test_dev();
                whole.image.clone_from(&d.image);
                f.sent.clear();
                whole.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap();
                let write = f.sent.iter().position(|r| r[2] == 0x01).unwrap();
                f = Fake::new(IMG_02);
                f.answers_left = Some(write + 1);
                d.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap_err();
                f.answers_left = None;
            } else {
                d.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap();
            }
            assert_eq!((d.unsaved, d.torn, f.obj == f.flash), (!broken, broken, false));
            let due = d.commit_at;
            let mut w = test_worker();
            w.devs.insert("X".into(), d);
            w.forget_missing(&BTreeMap::new(), Instant::now());
            if off {
                f.obj = f.flash;
            }
            // Whoever reads first, a client or the commit by itself.
            let (left, tried) = (w.left["X"].clone(), f.obj);
            let mut d = test_dev();
            w.adopt(&mut d);
            assert_eq!(d.commit_at, due);
            d.run_op(&read, &mut f, &mut |_, _, _| {}).unwrap();
            assert_eq!(d.state().profiles.unwrap().unsaved, !off, "off: {off}, broken: {broken}");
            assert_eq!((d.torn, d.commit_at), (broken && !off, due.filter(|_| !off)));
            if !broken {
                w.left.insert("X".into(), left);
                let mut d = test_dev();
                w.adopt(&mut d);
                d.save(&mut f).unwrap();
                assert_eq!((commits(&f), f.flash == tried, d.unsaved), (usize::from(!off), true, false));
            }
        }
    }

    /// Why: moving the switch on the controller restarts it with its other profiles. What was not saved
    /// is gone then; the commit that comes by itself, or putting vibration levels back, must not write
    /// one store over the other (#93).
    #[test]
    fn nothing_of_one_store_is_carried_into_the_other() {
        for (from, to) in [(3u8, 1u8), (1, 3)] {
            for torn in [false, true] {
                let (mut d, mut f) = (test_dev(), weak());
                f.bluetooth = f.flash;
                f.bluetooth[16] = 1;
                f.store(to)[60] ^= 1; // the name of slot 1
                f.restart(from);
                d.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap();
                d.run_op(&FULL, &mut f, &mut |_, _, _| {}).unwrap();
                (d.torn, d.flash) = (torn, None);
                let mut w = test_worker();
                w.devs.insert("X".into(), d);
                w.forget_missing(&BTreeMap::new(), Instant::now());
                // The same levels are saved there as a lent profile has.
                let lent = Config::from_slice(&f.obj).unwrap().slots[0].rumble;
                let mut other = Config::from_slice(f.store(to)).unwrap();
                other.slots[0].rumble = lent;
                *f.store(to) = other.to_bytes();
                f.restart(to);
                let (flash, bluetooth) = (f.flash, f.bluetooth);
                let mut d = test_dev();
                w.adopt(&mut d);
                d.save(&mut f).unwrap();
                assert!(!d.unsaved && !d.torn && d.raised.is_none() && d.commit_at.is_none());
                assert_eq!((commits(&f), f.flash == flash, f.bluetooth == bluetooth), (0, true, true));
                assert_eq!({ f.obj }, *f.store(to));
            }
        }
    }

    /// Why: opening a profile in the app activates it without a commit. After switching off, the old one is
    /// active again; that difference must not make forgotten settings look as if they were still there.
    #[test]
    fn a_profile_activated_without_a_commit_does_not_hide_that_settings_are_gone() {
        let read = Op::ProfileGet(ops::Which::All);
        for off in [true, false] {
            let (mut d, mut f) = (test_dev(), weak());
            for op in [&Op::ProfileActivate { slot: Some(1), persist: false }, &read, &speed(3, false)] {
                d.run_op(op, &mut f, &mut |_, _, _| {}).unwrap();
            }
            let mut w = test_worker();
            w.devs.insert("X".into(), d);
            w.forget_missing(&BTreeMap::new(), Instant::now());
            if off {
                f.restart(3);
            }
            let mut d = test_dev();
            w.adopt(&mut d);
            d.save(&mut f).unwrap();
            assert_eq!((commits(&f), d.unsaved, f.obj == f.flash), (usize::from(!off), false, true), "off: {off}");
        }
    }

    /// Why: a client may be quicker than the commit that comes by itself. Its command reads the header, maybe
    /// not more, and that must do to tell that the unsaved settings are gone with the other store.
    #[test]
    fn any_command_notices_the_other_store() {
        let live = speed(3, false);
        let activate = Op::ProfileActivate { slot: Some(0), persist: false };
        for first in [Op::ProfileActive, activate, Op::MacroRead(0, 0), live.clone()] {
            for torn in [false, true] {
                let (mut d, mut f) = (test_dev(), Fake::new(IMG_02));
                d.run_op(&speed(4, false), &mut f, &mut |_, _, _| {}).unwrap();
                d.torn = torn;
                let mut w = test_worker();
                w.devs.insert("X".into(), d);
                w.forget_missing(&BTreeMap::new(), Instant::now());
                f.restart(1);
                let mut d = test_dev();
                w.adopt(&mut d);
                let done = d.run_op(&first, &mut f, &mut |_, _, _| {});
                assert_eq!(done.is_err(), matches!(first, Op::MacroRead(..)), "{first:?}");
                // A new live change belongs to this store and is still to be saved.
                let new = first == live;
                assert_eq!((d.unsaved, d.torn, d.commit_at.is_some()), (new, false, new), "{first:?}");
                assert_eq!((commits(&f), &f.flash[..]), (0, IMG_02), "{first:?}");
            }
        }
    }

    /// Why: an upload saves the profile twice. If the second write breaks off, the flash has the first one;
    /// compared with the profile from before, a controller that was switched off would look unsaved for good.
    #[test]
    fn an_upload_that_broke_off_is_no_unsaved_change_after_switching_off() {
        let step = MacroStep { ms: 50, keys: 0x10, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
        let file = MacroFile { cycles: 1, interval_ms: 0, steps: vec![step] };
        let up = MacroUpload { slot: 0, index: 0, name: "jump".into(), trigger: Output::P1, file };
        let (op, read) = (Op::MacroUpload(Box::new(up)), Op::ProfileGet(ops::Which::All));
        let mut whole = Fake::new(IMG_02);
        test_dev().run_op(&op, &mut whole, &mut |_, _, _| {}).unwrap();
        let mut late = 0;
        for n in 0..whole.sent.len() {
            for off in [true, false] {
                let (mut d, mut f) = (test_dev(), Fake::new(IMG_02));
                d.run_op(&read, &mut f, &mut |_, _, _| {}).unwrap();
                f.answers_left = Some(n);
                d.run_op(&op, &mut f, &mut |_, _, _| {}).unwrap_err();
                f.answers_left = None;
                if !d.torn {
                    continue;
                }
                late += usize::from(commits(&f) == 1);
                let mut w = test_worker();
                w.devs.insert("X".into(), d);
                w.forget_missing(&BTreeMap::new(), Instant::now());
                if off {
                    f.restart(3);
                }
                let mut d = test_dev();
                w.adopt(&mut d);
                d.run_op(&read, &mut f, &mut |_, _, _| {}).unwrap();
                assert_eq!((d.unsaved, d.torn), (false, f.obj != f.flash), "{n} answers, off: {off}");
            }
        }
        assert!(late > 4, "{late}");
    }

    /// Why: the commit that comes by itself has to go to the right store as well.
    #[test]
    fn a_live_change_is_committed_to_its_store() {
        let (mut d, mut f) = (test_dev(), Fake::new(IMG_02));
        f.restart(1);
        d.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap();
        d.save(&mut f).unwrap();
        assert_eq!((f.bluetooth, &f.flash[..], d.unsaved), (f.obj, IMG_02, false));
    }

    /// Why: writes are planned against the working copy. "Nothing to write" would be reported as
    /// saved although the value is gone after power-off.
    #[test]
    fn saving_what_is_only_in_the_working_copy_commits_it() {
        let set = |n: u8| Op::SettingsSet(0, serde_json::json!({"hotwheel": {"speed": n}}));
        let mut d = test_dev();
        let mut f = Fake::new(IMG_02);
        d.run_op(&speed(3, true), &mut f, &mut |_, _, _| {}).unwrap();
        assert!(d.unsaved && !d.commit_due(Instant::now() + COMMIT_BACKOFF * 2), "--no-commit waits for others");
        let r = d.run_op(&set(3), &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!((&r["plan"], &r["saved"]), (&"empty".into(), &true.into()));
        assert_eq!((commits(&f), f.flash), (1, f.obj));
        d.run_op(&set(3), &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!(commits(&f), 1, "saved already: the flash is left alone");
        // Any other save takes it along.
        d.run_op(&speed(4, false), &mut f, &mut |_, _, _| {}).unwrap();
        d.run_op(&Op::ProfileDelete(1), &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!((d.unsaved, f.flash), (false, f.obj));
    }

    /// Why: after a commit without an answer nobody knows whether the flash has it. Saving the same
    /// again must not answer "saved" without a commit, and a failed commit is not given up.
    #[test]
    fn a_failed_commit_leaves_the_settings_unsaved() {
        let mut d = test_dev();
        let mut f = Fake::new(IMG_02);
        d.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap();
        f.answers_left = Some(5); // the header read, enter config, the store, then silence
        d.run_op(&Op::SettingsCommit, &mut f, &mut |_, _, _| {}).unwrap_err();
        let now = Instant::now();
        assert!(d.unsaved && !d.commit_due(now + COMMIT_DELAY) && d.commit_due(now + COMMIT_BACKOFF));
        // A switch until power-off neither saves nor clears anything.
        f.answers_left = None;
        d.run_op(&Op::ProfileActivate { slot: None, persist: false }, &mut f, &mut |_, _, _| {}).unwrap();
        assert!(d.unsaved);
        d.run_op(&Op::ProfileActivate { slot: Some(0), persist: true }, &mut f, &mut |_, _, _| {}).unwrap();
        assert!(!d.unsaved && d.commit_at.is_none());
    }

    /// Why: a write that broke off leaves half a profile in the working copy. Committing that unasked
    /// would destroy the good one in the flash, which a power cycle still brings back.
    #[test]
    fn a_write_that_broke_off_is_not_committed_unasked() {
        let name = || Op::SettingsSet(0, serde_json::json!({"name": "Other", "hotwheel": {"speed": 3}}));
        let requests = |op: &Op| {
            let mut f = Fake::new(IMG_02);
            test_dev().run_op(op, &mut f, &mut |_, _, _| {}).unwrap();
            f.sent
        };
        for op in [name(), speed(3, false), speed(3, true)] {
            let sent = requests(&op);
            let write = sent.iter().position(|r| r[2] == 0x01).unwrap();
            for (answers, torn) in [(1, false), (write, true), (write + 1, true)] {
                let mut d = test_dev();
                let mut f = Fake::new(IMG_02);
                f.answers_left = Some(answers);
                d.run_op(&op, &mut f, &mut |_, _, _| {}).unwrap_err();
                assert_eq!((d.unsaved, d.torn, d.commit_at), (false, torn, None), "{op:?} after {answers} answers");
                assert_eq!(f.flash, IMG_02);
            }
        }
        // A colour tried out just before does not take the half along, however the app ends.
        let mut w = test_worker();
        let mut d = test_dev();
        let mut f = Fake::new(IMG_02);
        d.run_op(&speed(4, false), &mut f, &mut |_, _, _| {}).unwrap();
        f.answers_left = Some(requests(&name()).iter().position(|r| r[2] == 0x01).unwrap());
        d.run_op(&Op::ProfileDelete(0), &mut f, &mut |_, _, _| {}).unwrap_err();
        assert!(d.unsaved && d.torn && !d.savable());
        d.unsaved = false;
        assert!(d.state().profiles.unwrap().unsaved, "the controller may show it, and nobody has saved it");
        d.unsaved = true;
        w.devs.insert("X".into(), d);
        w.watched = true;
        w.commit_due();
        assert_eq!(w.devs["X"].commit_at, None);
        // Trying the same again finds it in the working copy. It is not saved yet, and then it is.
        for (op, saved) in [(speed(3, false), false), (name(), true)] {
            let (mut d, mut f) = (test_dev(), Fake::new(IMG_02));
            let write = requests(&op).iter().rposition(|r| r[2] == 0x01).unwrap();
            f.answers_left = Some(write + 1);
            d.run_op(&op, &mut f, &mut |_, _, _| {}).unwrap_err();
            f.answers_left = None;
            let r = d.run_op(&op, &mut f, &mut |_, _, _| {}).unwrap();
            assert_eq!((&r["plan"], &r["saved"]), (&"empty".into(), &saved.into()));
            assert_eq!((d.torn, d.commit_at.is_some(), f.flash == f.obj), (false, !saved, saved));
        }
    }

    /// Why: a client that takes a failed write back sends the old values. Wherever the write broke off, they
    /// have to be in the flash then, and if that breaks off too, the daemon must not save the discarded ones by
    /// itself, neither later nor at its end.
    #[test]
    fn a_write_that_broke_off_can_be_taken_back() {
        let set = |c: &Config| {
            let s = &c.slots[0];
            Op::SettingsSet(0, serde_json::json!({"rumble": s.rumble, "hotwheel": s.hotwheel}))
        };
        let old = Config::from_slice(&weak().flash).unwrap();
        let mut new = old.clone();
        new.slots[0].rumble.left = 0.8;
        new.slots[0].hotwheel.speed ^= 1;
        let mut whole = weak();
        test_dev().run_op(&set(&new), &mut whole, &mut |_, _, _| {}).unwrap();
        let is = |image: &[u8], c: &Config| ops::same_on_device(&Config::from_slice(image).unwrap(), c);
        let mut in_doubt = 0;
        for n in 0..whole.sent.len() {
            let (mut d, mut f) = (test_dev(), weak());
            f.answers_left = Some(n);
            d.run_op(&set(&new), &mut f, &mut |_, _, _| {}).unwrap_err();
            in_doubt += usize::from(d.commit_at.is_some());
            f.answers_left = Some(0);
            d.run_op(&set(&old), &mut f, &mut |_, _, _| {}).unwrap_err();
            assert!(!d.savable() && d.commit_at.is_none(), "{n} answers");
            f.answers_left = None;
            let r = d.run_op(&set(&old), &mut f, &mut |_, _, _| {}).unwrap();
            assert_eq!((&r["verified"], &r["saved"]), (&true.into(), &true.into()), "{n} answers");
            assert!(is(&f.flash, &old) && is(&f.obj, &old) && !d.unsaved && !d.torn, "{n} answers");
        }
        assert_eq!(in_doubt, 1, "the commit without an answer");
    }

    /// Why: the link is often gone when a write breaks off. The commit that comes by itself once the
    /// controller is back must not save what the client wanted to take back meanwhile. A command that replaces
    /// nothing says nothing about the settings that wait.
    #[test]
    fn what_was_to_be_replaced_while_the_controller_was_away_is_not_committed() {
        let set = Op::SettingsSet(0, serde_json::json!({"hotwheel": {"speed": 3}}));
        // One of several live writes that did not get there does not take back the one before.
        for (op, held_back) in [(set, true), (speed(3, false), false), (Op::ProfileList, false)] {
            for away in [true, false] {
                let mut w = test_worker();
                let mut d = test_dev();
                d.node = PathBuf::from("/nonexistent"); // never a real controller
                (d.unsaved, d.commit_at) = (true, Some(Instant::now() + COMMIT_BACKOFF));
                w.devs.insert("X".into(), d);
                if away {
                    w.forget_missing(&BTreeMap::new(), Instant::now());
                }
                let (done, rx) = channel();
                let abandoned = Arc::new(AtomicBool::new(false));
                w.run_job(OpJob { device: None, op: op.clone(), progress: Box::new(|_, _, _| {}), done, abandoned });
                rx.recv().unwrap().unwrap_err();
                let mut back = test_dev();
                w.adopt(&mut back);
                let d = if away { &back } else { &w.devs["X"] };
                assert!(d.unsaved, "the client is still told");
                assert_eq!((d.savable(), d.commit_at.is_some()), (!held_back, !held_back), "{op:?}, away: {away}");
            }
        }
    }

    /// Why: a daemon that was started after a write broke off sees the new values in the working copy only.
    /// Saving them again must not be answered with "saved" while the flash has the old ones. Reading alone
    /// writes nothing and warns of nothing.
    #[test]
    fn a_new_daemon_does_not_call_saved_what_it_cannot_know() {
        let set = Op::SettingsSet(0, serde_json::json!({"hotwheel": {"speed": 3}}));
        let mut whole = Fake::new(IMG_02);
        test_dev().run_op(&set, &mut whole, &mut |_, _, _| {}).unwrap();
        let store = whole.sent.iter().position(|r| r[2] == 0x14).unwrap();
        for op in [set.clone(), speed(3, false), speed(3, true)] {
            let mut f = Fake::new(IMG_02);
            f.answers_left = Some(store);
            test_dev().run_op(&set, &mut f, &mut |_, _, _| {}).unwrap_err();
            f.answers_left = None;
            assert!(f.obj != f.flash);
            let mut d = test_dev();
            d.run_op(&Op::ProfileGet(ops::Which::All), &mut f, &mut |_, _, _| {}).unwrap();
            assert!(!d.state().profiles.unwrap().unsaved && !d.savable() && commits(&f) == 0);
            let r = d.run_op(&op, &mut f, &mut |_, _, _| {}).unwrap();
            assert_eq!((&r["plan"], &r["saved"]), (&"empty".into(), &(f.obj == f.flash).into()), "{op:?}");
            assert_eq!((r["saved"] == true, d.savable()), (op == set, op != set), "{op:?}");
            d.run_op(&set, &mut f, &mut |_, _, _| {}).unwrap();
            d.run_op(&set, &mut f, &mut |_, _, _| {}).unwrap();
            assert_eq!((commits(&f), f.flash), (1, f.obj), "once is enough");
        }
        // A reset that writes has its own commit.
        let mut f = Fake::new(IMG_02);
        test_dev().run_op(&Op::Reset, &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!(commits(&f), 1);
    }

    /// Why: that daemon said that it saves the settings. If the link is lost first, what it had read must not
    /// pass for the content of the flash, or it takes the controller for switched off and drops the save.
    #[test]
    fn a_new_daemon_saves_what_it_promised_after_a_lost_link() {
        let mut f = Fake::new(IMG_02);
        let mut c = f.config();
        c.slots[0].hotwheel.speed = 3;
        f.obj = c.to_bytes();
        assert!(f.obj != f.flash);
        let mut w = test_worker();
        let mut d = test_dev();
        d.run_op(&Op::ProfileGet(ops::Which::All), &mut f, &mut |_, _, _| {}).unwrap();
        let r = d.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!((&r["plan"], &r["saved"]), (&"empty".into(), &false.into()));
        w.devs.insert("X".into(), d);
        w.forget_missing(&BTreeMap::new(), Instant::now());
        let mut d = test_dev();
        w.adopt(&mut d);
        d.save(&mut f).unwrap();
        assert_eq!((commits(&f), f.flash, d.unsaved), (1, f.obj, false));
    }

    /// Why: every step of a drag is a live write. One that did not get there says nothing against the one
    /// before, which the client was told would be saved.
    #[test]
    fn a_live_write_that_wrote_nothing_leaves_the_earlier_one_to_be_saved() {
        let (mut d, mut f) = (test_dev(), Fake::new(IMG_02));
        d.run_op(&Op::ProfileGet(ops::Which::All), &mut f, &mut |_, _, _| {}).unwrap();
        d.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap();
        f.answers_left = Some(0);
        d.run_op(&speed(4, false), &mut f, &mut |_, _, _| {}).unwrap_err();
        assert!(d.savable() && d.commit_at.is_some());
        f.answers_left = None;
        d.save(&mut f).unwrap();
        assert_eq!((Config::from_slice(&f.flash).unwrap().slots[0].hotwheel.speed, d.unsaved), (3, false));
    }

    /// Why: only the daemon sees every commit, so it tells whether a profile stays active after power-off.
    /// It must not say so of one that does not, nor claim to know what it cannot.
    #[test]
    fn the_state_tells_whether_the_active_profile_is_saved() {
        let saved = |d: &Dev| d.state().profiles.unwrap().active_saved;
        let op = |d: &mut Dev, f: &mut Fake, op: &Op| d.run_op(op, f, &mut |_, _, _| {});
        let activate = |slot, persist| Op::ProfileActivate { slot: Some(slot), persist };
        let start = || {
            let (mut d, mut f) = (test_dev(), weak());
            d.in_step = true; // it was switched on while the daemon was running
            op(&mut d, &mut f, &Op::ProfileList).unwrap();
            assert_eq!(saved(&d), Some(true));
            (d, f)
        };

        let (mut d, mut f) = start();
        op(&mut d, &mut f, &activate(1, false)).unwrap();
        assert_eq!(saved(&d), Some(false));
        op(&mut d, &mut f, &Op::ProfileList).unwrap();
        op(&mut d, &mut f, &Op::ProfileActive).unwrap();
        assert_eq!(saved(&d), Some(false), "reading does not save it");
        op(&mut d, &mut f, &activate(0, false)).unwrap();
        assert_eq!(saved(&d), Some(true), "the one in the flash again");
        op(&mut d, &mut f, &activate(1, false)).unwrap();
        // A lost link does not save it either.
        let mut w = test_worker();
        w.devs.insert("X".into(), d);
        w.forget_missing(&BTreeMap::new(), Instant::now());
        let mut d = test_dev();
        d.in_step = true;
        w.adopt(&mut d);
        op(&mut d, &mut f, &Op::ProfileList).unwrap();
        assert_eq!(saved(&d), Some(false));
        // Any commit does.
        op(&mut d, &mut f, &speed(3, false)).unwrap();
        assert_eq!(saved(&d), Some(false));
        op(&mut d, &mut f, &Op::SettingsCommit).unwrap();
        assert_eq!((saved(&d), Config::from_slice(&f.flash).unwrap().cur_slot), (Some(true), 1));
        // The profile button commits.
        let mut c = f.config();
        c.cur_slot = 0;
        (f.obj, f.flash) = (c.to_bytes(), c.to_bytes());
        op(&mut d, &mut f, &Op::ProfileActive).unwrap();
        assert_eq!(saved(&d), Some(true));

        // Wherever a persistent switch breaks off: never "saved" while it is not.
        let (mut d, mut whole) = start();
        whole.sent.clear();
        op(&mut d, &mut whole, &activate(1, true)).unwrap();
        assert_eq!(saved(&d), Some(true));
        for n in 0..whole.sent.len() {
            let (mut d, mut f) = start();
            f.answers_left = Some(n);
            op(&mut d, &mut f, &activate(1, true)).unwrap_err();
            f.answers_left = None;
            op(&mut d, &mut f, &Op::ProfileActive).unwrap();
            let same = f.config().cur_slot == Config::from_slice(&f.flash).unwrap().cur_slot;
            assert!(saved(&d).is_none_or(|s| s == same), "{n} answers: {:?}, {same}", saved(&d));
            op(&mut d, &mut f, &activate(1, true)).unwrap();
            assert_eq!(saved(&d), Some(true), "{n} answers");
        }

        // There before the daemon.
        let (mut d, mut f) = (test_dev(), weak());
        op(&mut d, &mut f, &Op::ProfileList).unwrap();
        assert_eq!(saved(&d), None);
        op(&mut d, &mut f, &activate(1, false)).unwrap();
        assert_eq!(saved(&d), None);
        op(&mut d, &mut f, &activate(1, true)).unwrap();
        assert_eq!(saved(&d), Some(true));
    }

    /// Why: a deletion that broke off has gone from the working copy, so there seemed to be nothing left to
    /// delete, but the flash brings the macro back at power-on.
    #[test]
    fn a_macro_deletion_that_broke_off_can_be_repeated() {
        let step = MacroStep { ms: 50, keys: 0x10, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
        let file = MacroFile { cycles: 1, interval_ms: 0, steps: vec![step] };
        let up = MacroUpload { slot: 0, index: 1, name: "jump".into(), trigger: Output::P1, file };
        let mut start = Fake::new(IMG_02);
        test_dev().run_op(&Op::MacroUpload(Box::new(up)), &mut start, &mut |_, _, _| {}).unwrap();
        start.sent.clear();
        let read = Op::ProfileGet(ops::Which::All);
        let mut whole = start.clone();
        test_dev().run_op(&Op::MacroDelete(0, 1), &mut whole, &mut |_, _, _| {}).unwrap();
        let mut gone = 0;
        for n in 0..whole.sent.len() {
            for known in [true, false] {
                let (mut d, mut f) = (test_dev(), start.clone());
                if known {
                    d.run_op(&read, &mut f, &mut |_, _, _| {}).unwrap();
                }
                f.answers_left = Some(n);
                d.run_op(&Op::MacroDelete(0, 1), &mut f, &mut |_, _, _| {}).unwrap_err();
                f.answers_left = None;
                if !d.unsaved && !d.torn && f.obj == f.flash && f.obj != start.obj {
                    continue; // deleted and saved, only the read-back failed
                }
                let working = Config::from_slice(&f.obj).unwrap();
                gone += usize::from(!ops::has_macro(&working, 0, 1));
                if known && d.torn {
                    // Never there: still an error, and no reason to commit half a write.
                    let e = d.run_op(&Op::MacroDelete(0, 3), &mut f, &mut |_, _, _| {}).unwrap_err();
                    assert_eq!((e.code, d.torn), ("bad_args", true));
                }
                let r = d.run_op(&Op::MacroDelete(0, 1), &mut f, &mut |_, _, _| {}).unwrap();
                assert_eq!(r["verified"], true);
                assert!(!ops::has_macro(&Config::from_slice(&f.flash).unwrap(), 0, 1), "{n} answers");
                assert!(f.obj == f.flash && !d.unsaved && !d.torn);
            }
        }
        assert!(gone > 2, "{gone}");
        let e = test_dev().run_op(&Op::MacroDelete(0, 1), &mut whole, &mut |_, _, _| {}).unwrap_err();
        assert_eq!(e.code, "bad_args");
    }

    /// Why: the commit went through, only the read-back failed. Another one would be a needless erase.
    #[test]
    fn a_failed_read_back_after_the_commit_needs_no_second_one() {
        let op = Op::SettingsSet(0, serde_json::json!({"hotwheel": {"speed": 3}}));
        let (mut d, mut f) = (test_dev(), Fake::new(IMG_02));
        d.run_op(&op, &mut f, &mut |_, _, _| {}).unwrap();
        let commit = f.sent.iter().position(|r| r[2] == 0x06).unwrap();
        let (mut d, mut f) = (test_dev(), Fake::new(IMG_02));
        f.answers_left = Some(commit + 3);
        d.run_op(&op, &mut f, &mut |_, _, _| {}).unwrap_err();
        assert_eq!((d.unsaved, d.torn, d.commit_at, f.flash), (false, false, None, f.obj));
    }

    /// Why: the app is closed right after a change; nobody is left who would save it. Settings of the
    /// command line, which never watched, are not touched by that.
    #[test]
    fn the_last_watcher_leaving_makes_the_commit_due() {
        let mut w = test_worker();
        let mut d = test_dev();
        d.unsaved = true;
        d.node = PathBuf::from("/nonexistent"); // never a real controller
        w.devs.insert("X".into(), d);
        w.commit_due();
        assert_eq!(w.devs["X"].commit_at, None);
        w.hub.add_watcher();
        w.commit_due();
        w.hub.remove_watcher();
        let before = Instant::now();
        w.commit_due(); // tries at once and fails
        assert!(w.devs["X"].unsaved && w.devs["X"].commit_at.unwrap() >= before + COMMIT_BACKOFF);
        assert!(w.next_deadline().unwrap() <= Instant::now() + COMMIT_BACKOFF, "the worker wakes up for it");
    }

    fn dev_with_profiles(active: Option<u8>) -> Dev {
        let mut d = test_dev();
        d.profiles = Some(ProfilesSummary {
            active,
            names: vec![Some("GTA".into()), None, None],
            rev: 4,
            led: None,
            unsaved: false,
            active_saved: None,
        });
        d.next_poll = Instant::now();
        d
    }

    /// A profile switch with the controller's button is only noticed by reading; but every read
    /// is radio traffic to a battery device, so it is done only while a client watches, and
    /// never inside or right after an operation (the worker serialises all I/O).
    #[test]
    fn active_slot_is_polled_only_for_watchers_and_never_during_an_operation() {
        let mut d = dev_with_profiles(Some(0));
        let now = Instant::now() + Duration::from_millis(10);
        assert!(d.poll_due(now, true), "watched: due");
        assert!(!d.poll_due(now, false), "nobody watches: no poll");
        assert!(!test_dev().poll_due(now, true), "no profile summary yet: nothing to keep up to date");
        let during = d.exec(|d| d.poll_due(now + Duration::from_secs(3600), true));
        assert!(!during, "not inside an operation");
        assert!(!d.poll_due(Instant::now(), true), "not right after one");
        assert!(d.poll_due(Instant::now() + ACTIVE_POLL + Duration::from_millis(50), true), "every few seconds");
        assert!(!calibrating_dev().poll_due(now + Duration::from_secs(3600), true), "not during calibration");
    }

    /// Watchers get a state event when the slot differs, none when it is the same (the poll must
    /// not flood clients), and a failed read neither changes the state nor retries soon.
    #[test]
    fn a_polled_slot_change_is_broadcast_once() {
        let hub = Arc::new(Hub::new());
        let publish = |d: &Dev| hub.set(State { protocol: PROTOCOL, devices: vec![d.state()] });
        let mut d = dev_with_profiles(Some(0));
        publish(&d);
        let now = Instant::now();
        d.polled(Ok(Outcome { active: Some(1), ..Outcome::default() }), now);
        assert!(publish(&d), "switched on the controller: event");
        assert_eq!(d.profiles.as_ref().unwrap().active, Some(1));
        d.polled(Ok(Outcome { active: Some(1), ..Outcome::default() }), now);
        assert!(!publish(&d), "same slot: no event");
        d.polled(Ok(Outcome { active: Some(3), ..Outcome::default() }), now);
        assert!(publish(&d), "switched to no profile: event");
        assert_eq!(d.profiles.as_ref().unwrap().active, None);
        d.polled(Ok(Outcome { active: Some(3), led: Some(LedEffect::Hotwheel), ..Outcome::default() }), now);
        assert!(publish(&d), "star button on the controller: event");
        d.polled(Ok(Outcome { active: Some(3), led: Some(LedEffect::Hotwheel), ..Outcome::default() }), now);
        assert!(!publish(&d), "same effect: no event");
        d.polled(Err(OpError::device("no ack")), now);
        assert!(!publish(&d), "a failed read changes nothing");
        assert!(!d.poll_due(now + ACTIVE_POLL * 2, true) && d.poll_due(now + ACTIVE_POLL_BACKOFF, true));
    }

    fn calibrating_dev() -> Dev {
        let mut d = test_dev();
        d.begin_calibration(CalTarget::Both);
        d
    }

    /// While the chip holds the sticks neutral, any other command (and a battery query, which
    /// could upset the dongle) would work against the calibration; only save and abort pass.
    #[test]
    fn calibration_session_refuses_everything_but_save_and_abort() {
        let d = calibrating_dev();
        let hold = Op::RumbleHold { left: 1, right: 1, full: false };
        for op in [Op::ProfileList, Op::LedGet, Op::CalibrateStart(CalTarget::Sticks), Op::Reset, hold] {
            assert_eq!(d.gate(&op).unwrap_err().code, "device_busy", "{op:?}");
        }
        assert!(d.gate(&Op::CalibrateSave(None)).is_ok() && d.gate(&Op::CalibrateAbort).is_ok());
        assert!(test_dev().gate(&Op::ProfileList).is_ok());
        assert!(!d.due(Instant::now() + Duration::from_secs(3600)), "no battery polling during a session");
        let st = d.state().calibration.unwrap();
        assert_eq!(st.target, "both");
        assert!(test_dev().state().calibration.is_none());
    }

    /// A forgotten session must not block the controller for good.
    #[test]
    fn calibration_session_times_out_after_120_s_without_saving() {
        let mut d = calibrating_dev();
        let now = Instant::now();
        assert!(!d.expire_calibration(now + Duration::from_secs(119)));
        assert!(d.calibration.is_some());
        assert!(d.expire_calibration(now + CALIBRATION_TIMEOUT + Duration::from_secs(1)));
        assert!(d.calibration.is_none() && d.gate(&Op::ProfileList).is_ok());
    }

    use crate::ops::firmware::tests::Fake as FirmwareFake;

    /// The page asks whenever it is opened: the controller must not be bothered each time.
    #[test]
    fn the_dongle_version_is_asked_for_once_per_connection() {
        let mut d = test_dev();
        let mut f = FirmwareFake::new(0x6013);
        f.silent_from = 0;
        let nothing = serde_json::json!({"controller": {"version": null, "beta": false}, "dongle": {"version": null}});
        assert_eq!(d.firmware(&mut f), nothing, "no answer is no error, and no guess");
        d.last = Some(Reading { percent: 60, firmware: "1.10".into(), beta: false, colour: 1 });
        f = FirmwareFake::new(0x6013);
        let want = serde_json::json!({
            "controller": {"version": "1.10", "beta": false}, "dongle": {"version": "1.06"},
        });
        assert_eq!((d.firmware(&mut f), d.firmware(&mut f)), (want.clone(), want));
        assert_eq!(f.sent.len(), 1);
    }

    /// There the attached device is the controller itself, and the battery may have had no answer yet.
    #[test]
    fn over_the_cable_there_is_no_dongle_version() {
        let mut d = test_dev();
        let want = serde_json::json!({"controller": {"version": "1.10", "beta": false}, "dongle": null});
        assert_eq!(d.firmware(&mut FirmwareFake::new(0x6012)), want);
        let mut d = test_dev();
        d.connection = Connection::Cable;
        let mut f = FirmwareFake::new(0x6012);
        f.silent_from = 0;
        assert_eq!(d.firmware(&mut f)["dongle"], serde_json::Value::Null);
    }

    /// Unsaved settings stay unsaved and get their commit when it was due, the revision stays, and switching the
    /// controller off afterwards does not count as a link that our query dropped.
    #[test]
    fn a_firmware_comparison_leaves_everything_else_alone() {
        let mut d = test_dev();
        d.note(&Outcome { config: Some(Fake::new(IMG_02).config()), ..Outcome::default() });
        d.image = Some(Fake::new(IMG_02).config());
        let (due, before) = (Instant::now() + COMMIT_DELAY, d.profiles.clone());
        (d.unsaved, d.commit_at, d.flash) = (true, Some(due), d.image.clone());
        let v = d.compare_firmware(&mut FirmwareFake::new(0x6013)).unwrap();
        assert_eq!((&v["controller"]["result"], v.get("rev")), (&serde_json::json!("original"), None));
        assert!(d.unsaved && !d.torn && d.commit_at == Some(due) && d.flash.is_some() && d.image.is_some());
        assert_eq!((d.profiles.clone(), d.last_query), (before, None));
        assert!(!d.due(Instant::now()), "but no battery query right after it");
    }

    /// Why: after a comparison the dongle hides that the controller was switched off and on. It has forgotten
    /// the unsaved settings then: calling them saved, or erasing the flash for the old ones, would be wrong.
    #[test]
    fn a_restart_hidden_by_a_firmware_comparison_is_noticed_before_saving() {
        let read = Op::ProfileGet(ops::Which::All);
        for (off, tried_first, over) in (0..8).map(|n| (n & 1 > 0, n & 2 > 0, n & 4 > 0)) {
            let (mut d, mut f) = (test_dev(), Fake::new(IMG_02));
            d.run_op(&read, &mut f, &mut |_, _, _| {}).unwrap();
            if tried_first {
                d.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap();
            }
            d.compare_firmware(&mut FirmwareFake::new(0x6013)).unwrap();
            if !tried_first {
                d.run_op(&speed(3, false), &mut f, &mut |_, _, _| {}).unwrap();
            }
            // A client that reads before the restart does not end the doubt.
            d.run_op(&read, &mut f, &mut |_, _, _| {}).unwrap();
            assert!(d.unsaved && d.commit_at.is_some());
            if off {
                f.obj = f.flash;
            }
            if over {
                d.hidden_until = Some(Instant::now());
            }
            let tried = f.obj;
            d.save(&mut f).unwrap();
            let case = format!("off: {off}, tried first: {tried_first}, over: {over}");
            assert_eq!((commits(&f), f.flash == tried, d.unsaved), (usize::from(!off), true, false), "{case}");
            assert!(d.image.as_ref().is_some_and(|c| ops::same_on_device(c, &f.config())), "{case}");
            assert_eq!(d.hidden_until.is_none(), over, "{case}");
        }
        let mut d = test_dev();
        d.compare_firmware(&mut FirmwareFake::new(0x6012)).unwrap();
        assert!(!d.may_have_forgotten(), "over the cable nothing is hidden");
    }

    /// It compares the firmware first, with the same effect on the dongle, also if it then fails. The value is no part of
    /// the profiles: nothing of them is saved, forgotten or announced as changed.
    #[test]
    fn the_settings_of_extra_functions_leave_the_profiles_alone_and_hide_a_restart() {
        for (pid, connection, hides) in [(0x6013, Connection::Unknown, true), (0x6012, Connection::Cable, false)] {
            let ops = [
                (Op::SwitchOffGet, 0),
                (Op::SwitchOffSet(None), 1),
                (Op::HomeLedSet(None), 1),
                (Op::RingsGet, 0),
                (Op::ExtraRepair(false), 0),
                (Op::ExtraRepair(true), 1),
            ];
            for (op, count) in ops {
                let mut d = test_dev();
                d.connection = connection;
                d.note(&Outcome { config: Some(Fake::new(IMG_02).config()), ..Outcome::default() });
                d.image = Some(Fake::new(IMG_02).config());
                (d.unsaved, d.commit_at) = (true, Some(Instant::now() + COMMIT_DELAY));
                let before = (d.profiles.clone(), d.commit_at);
                assert_eq!(d.extra(&op, &mut FirmwareFake::new(pid), &mut None).unwrap_err().code, "no_function");
                assert!(d.unsaved && !d.torn && d.image.is_some() && d.last_query.is_none());
                assert_eq!((d.profiles.clone(), d.commit_at), before);
                assert_eq!(d.state().extra_rev, count, "{op:?}: a page that shows the settings reads them again");
                assert_eq!(d.may_have_forgotten(), hides);
            }
        }
    }

    /// The controller must not be read in D-input mode nor in the middle of a calibration.
    #[test]
    fn firmware_commands_are_gated_like_the_others() {
        for op in [
            Op::Firmware,
            Op::FirmwareCompare,
            Op::SwitchOffGet,
            Op::SwitchOffSet(None),
            Op::HomeLedSet(None),
            Op::RingsGet,
            Op::RingsOff,
            Op::ExtraRepair(true),
        ] {
            assert_eq!(calibrating_dev().gate(&op).unwrap_err().code, "device_busy");
            let mut d = test_dev();
            d.mode = Mode::Dinput;
            assert_eq!(d.gate(&op).unwrap_err().code, "read_only_mode");
        }
    }

    fn test_worker() -> Worker {
        let (_tx, rx) = channel();
        let (wake, _w) = UnixStream::pair().unwrap();
        Worker {
            hub: Arc::new(Hub::new()),
            rx,
            wake,
            netlink: None,
            devs: BTreeMap::new(),
            settle: BTreeMap::new(),
            left: BTreeMap::new(),
            stock_led: BTreeMap::new(),
            opts: Options { uhid: false },
            scanned: true,
            rescan_at: None,
            next_full_rescan: Instant::now() + FULL_RESCAN,
            waiting: Vec::new(),
            watched: false,
            update: Arc::default(),
        }
    }

    /// The loop sleeps until `next_deadline`; one in the past that nothing moves on is a busy loop.
    #[test]
    fn the_worker_sleeps_during_a_calibration() {
        let mut w = test_worker();
        let mut d = calibrating_dev();
        d.next = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        w.devs.insert("X".into(), d);
        assert!(w.next_deadline().unwrap() > Instant::now() + Duration::from_secs(1));
    }

    /// Its client was told "did not finish in time": doing it later would surprise everybody.
    #[test]
    fn an_abandoned_operation_is_not_started() {
        let mut w = test_worker();
        let (done, rx) = channel();
        let abandoned = Arc::new(AtomicBool::new(true));
        w.run_job(OpJob { device: None, op: Op::ProfileList, progress: Box::new(|_, _, _| {}), done, abandoned });
        assert!(rx.try_recv().is_err(), "it ran (and failed without a device)");
    }

    /// The restart of an update makes a controller forget what it was only trying.
    #[test]
    fn an_update_knows_of_unsaved_settings_of_every_controller() {
        let marks: [fn(&mut Dev); 3] = [
            |d| d.unsaved = true,
            |d| d.torn = true,
            |d| {
                d.raised =
                    Some(Raised { bank: GamepadMode::Windows, slot: 0, saved: Config::default().slots[0].rumble })
            },
        ];
        for mark in marks {
            let mut w = test_worker();
            w.devs.insert("X".into(), test_dev());
            assert!(!w.unsaved());
            mark(w.devs.get_mut("X").unwrap());
            assert!(w.unsaved());
            w.forget_missing(&BTreeMap::new(), Instant::now());
            assert!(w.devs.is_empty() && w.unsaved(), "gone, but not forgotten");
        }
    }

    /// A bus that must not be used.
    struct NoBus;
    impl Bus for NoBus {
        fn nodes(&mut self) -> Vec<update::Node> {
            panic!("looks for devices")
        }
        fn open(&mut self, _: &update::Node) -> Result<Box<dyn Transport>, String> {
            panic!("opens a device")
        }
        fn pause(&mut self, _: Duration) {}
        fn elapsed(&self) -> Duration {
            Duration::ZERO
        }
    }

    /// No device is touched for a file that is not the vendor's, during a calibration or in D-input mode.
    #[test]
    fn an_update_is_refused_without_a_look_at_the_bus() {
        let file = vec![0; 40476];
        let confirm = Install {
            file,
            functions: vec![],
            confirm: true,
            allow_same_or_older: true,
            allow_modified: true,
            stock_led: None,
        };
        let install = |w: &mut Worker| w.install_on(&mut NoBus, &confirm, &mut |_, _, _| {}).unwrap_err().code;
        let mut w = test_worker();
        assert_eq!(install(&mut w), "update_refused");
        w.devs.insert("X".into(), calibrating_dev());
        assert_eq!(install(&mut w), "device_busy");
        let mut d = test_dev();
        d.mode = Mode::Dinput;
        w.devs.insert("X".into(), d);
        assert_eq!(install(&mut w), "read_only_mode");
    }

    /// Whatever is not one of these is left alone: the update writes to what it finds.
    #[test]
    fn only_the_known_interfaces_are_looked_at_for_an_update() {
        let config = [0x06, 0x7a, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x85];
        let idle = [0x06, 0xa0, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x85];
        let kind = |bus, vid, pid, rdesc_head| {
            let (node, sysdev, uniq) = (PathBuf::new(), PathBuf::new(), String::new());
            update_kind(&HidrawInfo { node, sysdev, bus, vid, pid, uniq, rdesc_head })
        };
        assert_eq!(kind(3, 0x2dc8, 0x310b, config), Some(update::Kind::Config));
        assert_eq!(kind(3, 0x2dc8, 0x6013, idle), Some(update::Kind::Idle));
        assert_eq!(kind(3, 0x2dc8, 0x3208, idle), Some(update::Kind::Bootloader));
        let others = [
            (3, 0x2dc8, 0x310b, idle),
            (3, 0x2dc8, 0x6013, config),
            (3, 0x2dc8, 0x6012, dinput::DESCRIPTOR_HEAD),
            (3, 0x2dc8, 0x3109, config),
            (5, 0x2dc8, 0x6013, idle),
            (3, 0x057e, 0x2009, config),
        ];
        assert!(others.iter().all(|&(bus, vid, pid, head)| kind(bus, vid, pid, head).is_none()));
    }

    const NOWHERE: &str = "/nowhere/hidraw0";

    /// A scan that found controller X, always under the same id.
    fn found(mode: Mode, sysdev: &str, node: &str) -> Found {
        let (pid, rdesc_head) = match mode {
            Mode::Xinput => (0x310b, [0x06, 0x7a, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x85]),
            Mode::Dinput => (0x6012, dinput::DESCRIPTOR_HEAD),
        };
        let (node, sysdev) = (node.into(), sysdev.into());
        let info = HidrawInfo { node, sysdev, bus: 3, vid: 0x2dc8, pid, uniq: "X".into(), rdesc_head };
        let (m, mode) = model::find(&info).unwrap();
        BTreeMap::from([("X".into(), (m, mode, info))])
    }

    /// Only a new Dev gets its input nodes held; undrained nodes hang the dongle.
    #[test]
    fn a_controller_back_on_another_hid_device_starts_over() {
        let mut w = test_worker();
        w.devs.insert("X".into(), test_dev());
        w.devs.get_mut("X").unwrap().sysdev = "a.1".into();
        w.forget_missing(&found(Mode::Xinput, "a.1", NOWHERE), Instant::now());
        assert_eq!(w.devs.len(), 1, "the same device stays");
        w.forget_missing(&found(Mode::Xinput, "a.2", NOWHERE), Instant::now());
        assert!(w.devs.is_empty());
    }

    /// A file in place of the node in D-input mode: every open reads the report `raw` once.
    struct Node(PathBuf, Vec<u8>);

    impl Node {
        fn new(test: &str, raw: Vec<u8>) -> Self {
            let path = std::env::temp_dir().join(format!("8bitdo4linux-{test}-{}", std::process::id()));
            std::fs::write(&path, &raw).unwrap();
            Self(path, raw)
        }
        fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }
    }

    impl Drop for Node {
        /// Whatever a test did, nothing may have been written to it.
        fn drop(&mut self) {
            let now = std::fs::read(&self.0);
            let _ = std::fs::remove_file(&self.0);
            if !std::thread::panicking() {
                assert_eq!(now.unwrap(), self.1, "written to the controller in D-input mode");
            }
        }
    }

    fn at_rest(battery: u8) -> Vec<u8> {
        let mut raw = vec![0u8; dinput::REPORT_LEN];
        (raw[0], raw[1], raw[14]) = (0x01, 0x0f, battery);
        raw[2..6].fill(0x7f);
        raw
    }

    fn ask(w: &mut Worker, op: Op) -> Result<serde_json::Value, OpError> {
        let (done, rx) = channel();
        let abandoned = Arc::new(AtomicBool::new(false));
        w.run_job(OpJob { device: None, op, progress: Box::new(|_, _, _| {}), done, abandoned });
        rx.recv().unwrap()
    }

    /// Everything the worker does by itself, as if a long time had passed.
    fn let_pass(w: &mut Worker) {
        for d in w.devs.values_mut() {
            let past = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
            (d.ready_at, d.next, d.next_poll) = (past, past, past);
            d.commit_at = d.commit_at.map(|_| past);
            d.rumble_until = d.rumble_until.map(|_| past);
        }
        w.commit_due();
        w.stop_rumble_due();
        w.sample_due();
        w.poll_due();
    }

    /// Why: the serial number is the same in both modes. Unsaved settings, a lent vibration level and the
    /// slot in the flash belong to X-input mode: they must not be written, forgotten or replaced meanwhile,
    /// and be compared with the controller when it is back. It was switched off for the change, so its
    /// working copy is then the flash, and there is nothing to save.
    #[test]
    fn dinput_mode_leaves_what_xinput_mode_left_behind_alone() {
        let node = Node::new("both-modes", at_rest(62));
        for torn in [false, true] {
            let (mut d, mut f) = (test_dev(), weak());
            d.sysdev = "a.1".into();
            d.in_step = true;
            let activate = Op::ProfileActivate { slot: Some(1), persist: false };
            for op in [&Op::ProfileList, &activate, &speed(3, false), &FULL] {
                d.run_op(op, &mut f, &mut |_, _, _| {}).unwrap();
            }
            d.torn = torn;
            assert!(d.unsaved && d.raised.is_some() && d.commit_at.is_some() && d.active_saved() == Some(false));
            let mut w = test_worker();
            w.devs.insert("X".into(), d);
            w.take_in(found(Mode::Dinput, "a.2", node.path()), Instant::now());
            w.settle.insert("X".into(), SETTLE * 4);
            for _ in 0..2 * READS_PER_SAMPLE {
                let_pass(&mut w);
            }
            let d = &w.devs["X"];
            assert!(!d.unsaved && !d.torn && d.raised.is_none() && d.commit_at.is_none() && d.profiles.is_none());
            assert_eq!((d.battery, w.settle.get("X")), (Some(62), Some(&(SETTLE * 4))));
            // Off and on in the same mode, then back.
            w.take_in(BTreeMap::new(), Instant::now());
            w.take_in(found(Mode::Dinput, "a.3", node.path()), Instant::now());
            w.take_in(found(Mode::Xinput, "a.4", NOWHERE), Instant::now());
            f.flash[18] = 2; // the profile button in D-input mode
            f.restart(3);
            f.sent.clear();
            let d = w.devs.get_mut("X").unwrap();
            assert!(w.left.is_empty() && d.unsaved && d.torn == torn && d.raised.is_some() && d.relinked);
            d.stop_rumble(&mut f).unwrap();
            d.save(&mut f).unwrap();
            let p = d.state().profiles.unwrap();
            assert_eq!((p.active, p.unsaved, p.active_saved), (Some(2), false, Some(true)));
            assert!(!d.torn && d.raised.is_none() && d.commit_at.is_none());
            assert!(f.sent.iter().all(|r| r[2] != 0x01) && commits(&f) == 0, "only read");
            assert_eq!(f.obj, f.flash);
        }
    }

    /// Why: until the next scan the worker takes the controller for the one in X-input mode, and the node in
    /// D-input mode can have the same number. Without hotplug events that lasts up to [`FULL_RESCAN`].
    #[test]
    fn nothing_is_sent_to_a_node_that_was_reused_before_the_next_scan() {
        let node = Node::new("reused", at_rest(62));
        let mut d = test_dev();
        for op in [Op::ProfileList, speed(3, false), FULL] {
            d.run_op(&op, &mut weak(), &mut |_, _, _| {}).unwrap();
        }
        d.node = node.path().into();
        assert!(d.open().is_err());
        let mut w = test_worker();
        w.devs.insert("X".into(), d);
        w.hub.add_watcher();
        let_pass(&mut w);
        assert_eq!(ask(&mut w, Op::ProfileList).unwrap_err().code, "device_error");
        let d = &w.devs["X"];
        assert!(d.unsaved && d.raised.is_some() && d.commit_at.is_some(), "kept for the next scan");
    }

    /// Why: nothing at all is sent in this mode. The refusal has to say how to get out of it, and it must be
    /// the same for everything, also for what would not need the controller.
    #[test]
    fn every_operation_is_refused_in_dinput_mode() {
        let node = Node::new("refused", at_rest(62));
        let mut w = test_worker();
        w.take_in(found(Mode::Dinput, "a.1", node.path()), Instant::now());
        let hold = Op::RumbleHold { left: 1, right: 1, full: false };
        for op in [
            Op::ProfileGet(ops::Which::All),
            Op::ProfileList,
            Op::ProfileActive,
            Op::ProfileActivate { slot: None, persist: true },
            Op::ProfileDelete(0),
            Op::SettingsCommit,
            speed(3, false),
            Op::MacroDelete(0, 0),
            Op::LedGet,
            Op::LedSet(LedEffect::Hotwheel),
            Op::CalibrateStart(CalTarget::Both),
            Op::CalibrateSave(None),
            Op::CalibrateAbort,
            Op::Reset,
            hold,
        ] {
            let name = format!("{op:?}");
            let e = ask(&mut w, op).unwrap_err();
            assert!(e.code == "read_only_mode" && e.msg.contains("press Home alone"), "{name}: {e:?}");
        }
        assert!(w.devs["X"].open().is_err());
    }

    /// Why: as with a controller that is away, whoever wanted to replace unsaved settings must not find them
    /// saved by themselves later.
    #[test]
    fn a_refused_replacement_keeps_unsaved_settings_from_being_saved() {
        let node = Node::new("replacement", at_rest(62));
        let mut d = test_dev();
        d.run_op(&speed(3, false), &mut Fake::new(IMG_02), &mut |_, _, _| {}).unwrap();
        let mut w = test_worker();
        w.devs.insert("X".into(), d);
        w.take_in(found(Mode::Dinput, "a.2", node.path()), Instant::now());
        ask(&mut w, Op::ProfileList).unwrap_err();
        assert!(!w.left["X"].torn && w.left["X"].commit_at.is_some());
        ask(&mut w, Op::SettingsSet(0, serde_json::json!({}))).unwrap_err();
        assert!(w.left["X"].torn && w.left["X"].commit_at.is_none());
    }

    /// The battery has to show up like in X-input mode, and nothing that is not known may be claimed.
    #[test]
    fn dinput_mode_shows_the_battery_and_no_settings() {
        let state = |battery: u8| {
            let node = Node::new(&format!("battery-{battery}"), at_rest(battery));
            let mut w = test_worker();
            w.take_in(found(Mode::Dinput, "a.1", node.path()), Instant::now());
            for _ in 0..READS_PER_SAMPLE {
                assert!(w.devs["X"].sampling);
                let_pass(&mut w);
            }
            assert!(w.devs["X"].next > Instant::now() + SAMPLE_INTERVAL / 2 && !w.devs["X"].sampling);
            serde_json::to_value(w.devs["X"].state()).unwrap()
        };
        let s = state(93);
        assert_eq!((&s["mode"], &s["connection"]), (&"dinput".into(), &"dongle".into()));
        assert_eq!((&s["battery_percent"], &s["charging"]), (&93.into(), &false.into()));
        for unknown in ["profiles", "firmware", "colour", "calibration"] {
            assert!(s[unknown].is_null(), "{unknown}: {s}");
        }
        assert_eq!(serde_json::to_value(test_dev().state()).unwrap()["mode"], "xinput");
    }

    #[test]
    fn calibration_session_ends_when_the_device_disappears() {
        let mut w = test_worker();
        w.devs.insert("X".into(), calibrating_dev());
        w.publish();
        assert!(w.hub.get().1.devices[0].calibration.is_some());
        w.forget_missing(&BTreeMap::new(), Instant::now());
        w.publish();
        assert!(w.hub.get().1.devices.is_empty(), "the session left with the device");
    }
}
