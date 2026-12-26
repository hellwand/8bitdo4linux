//! Mock daemon for running the app without root or hardware.
//!
//!   EIGHTBITDO4LINUX_SOCKET=/tmp/mock.sock cargo run -p eightbitdo4linux-app --example mock_daemon
//!   EIGHTBITDO4LINUX_SOCKET=/tmp/mock.sock cargo run -p eightbitdo4linux-app --bin 8bitdo4linux-app
//!
//! Serves the version-1 socket protocol (docs/socket-protocol.md) and the proposed profile
//! commands (docs/profile-protocol.md "Proposed socket commands") on an in-memory `Config` built
//! from the proto test fixtures. Arguments are validated like the contract says (`bad_args`).
//! The dongle's battery drains; a second device (cable, battery unknown) comes and goes; commands
//! addressed to it answer `no_device`.
//! `input watch` streams a synthetic left stick circling slowly, a right stick drifting around
//! its centre and a left trigger pulsing, at 30 Hz.
//! Environment: MOCK_NO_DEVICES=1 empty state, MOCK_DENY=1 access_denied for every client,
//! MOCK_FRESH=1 starts like a factory-fresh controller (all three slots empty, no active slot),
//! MOCK_FAIL_WRITES=1 every write fails with `device_error`, MOCK_UNVERIFIED=n the first n writes get lost
//! and are answered with `verified: false`, MOCK_NO_PROFILES=1 answers the profile
//! commands with `unknown_command` (an old daemon), MOCK_SLOW_MS=n pause per progress step, MOCK_CAL_MS=n centering time, MOCK_CAL_LIMIT=s session limit,
//! MOCK_FULL_INPUT=1 streams both sticks at the edge and both triggers fully pressed (for the
//! calibration wizard), MOCK_SWITCH_EVERY=s switches the active profile to the next saved one every s seconds while a
//! client watches, like the controller's profile button (the daemon notices it by polling),
//! MOCK_TAPS=ms rests the sticks and triggers and, after a second, taps A with this period (for
//! recording macros), MOCK_VERSION=v reports another daemon version than the app's, MOCK_NO_LIVE=1 knows no
//! `settings set --live` (a daemon up to 0.1.5). The state's `mock_commits` counts the flash commits.
//! MOCK_BT=1 has the switch at BT: macros are refused, everything else works.
//! MOCK_DINPUT=1 has the controller in D-input mode: no settings, and every command is refused.
//! MOCK_NO_FIRMWARE=1 does not know `firmware` (a daemon up to 0.3.0). Otherwise the comparison takes a second and
//! finds the original.
//! For tests only: `["mock","firmware","modified"]` is the result for the controller from then on,
//! `"extended"` is the firmware with the extra function for the switch-off time, or with those that are named behind it;
//! `"older"` instead has them in version 1, and `"older-3"` with version 3 of the ring light.
//! `firmware install --with` puts them in, and one without it takes them out. Only then `settings switch-off`, `home-led`
//! and `rings` work.
//! `["mock","lights","lose"]` lets the next change of the Home LED or the ring light fail with nothing stored, `"foreign"`
//! has something else in their places, until `""`.
//! `["mock","switch-off","lose"]` lets the next change of the time fail with the standard left, `"foreign"` has something
//! else in its place, `"fail"` lets the next reading fail.
//! `["mock","version","unknown"]` has no version of the controller, except in the comparison, until `["mock","version","known"]`,
//! `["mock","version","1.09"]` has that one installed, `["mock","version","dongle","1.04"]` the dongle.
//! `firmware install` takes any file that has the header of a firmware file, and wants the controller on the cable
//! (`["mock","cable"]`) or, for the dongle, away (`["mock","unplug"]`). Taking the controller away while it copies to it, or
//! bringing it back while it copies to the dongle, stops it, as do `firmware cancel` and a client that is gone.
//! `["mock","update","<state>"]` lets the next one end like that (`installed` if not set; the states are in
//! docs/socket-protocol.md), `["mock","update","die"]` ends the mock after the install command,
//! `["mock","update","quick"]` installs, and the controller is back before anybody saw it go,
//! `["mock","early"]` answers the next `firmware cancel` as if it had come before the `firmware install` it is for,
//! `["mock","installs"]` returns how often an install command was given.
//! `["mock","ring-light"]` switches the ring light on, as the command line does it with the extra function,
//! `["mock","star"]` is a press of the star button: the next effect in the order that the ring light has since version 3,
//! `["mock","effect","n"]` sets the lighting effect with this number,
//! `["mock","cable"]` has it on the cable, `["mock","break","n"]` lets n more macro commands through, then one fails; an upload
//! then leaves the macro incomplete. `["mock","input","<input event JSON>"]` streams that instead of the synthetic input,
//! `["mock","watching"]` returns how many clients get the input,
//! `["mock","rumble"]` returns the strengths of all `rumble hold` so far, and which had `--full`,
//! `["mock","delay","ms"]` makes the next command take that long,
//! `["mock","tear"]` makes the next `settings set` reach the controller but fail without a commit,
//! `["mock","refuse"]` refuses the next `settings set` or `macro upload` with `device_busy`,
//! `["mock","cut","n"]` lets n more writing commands through and refuses all others until `["mock","cut","off"]`,
//! `["mock","unplug"]` takes the controller away, `["mock","unplug","cut"]` with the next command that `cut` refuses,
//! `["mock","plug"]` brings it back,
//! `["mock","dinput"]` switches it to D-input mode and `["mock","xinput"]` back, both without taking it away in between,
//! `["mock","refused"]` returns how many commands came in D-input mode,
//! `["mock","switch"]` moves the controller's switch between 2.4G and BT; both positions have the same profiles here,
//! `["mock","several"]` refuses commands without `--device` from then on, as if a second controller had come,
//! `["mock","pause","ms"]` is MOCK_SLOW_MS from then on,
//! `["mock","restart"]` makes it forget what the flash holds, like a daemon that was restarted.

use eightbitdo_proto::macros::{MAX_STEPS, MacroUpload};
use eightbitdo_proto::plan::{self, Diff};
use eightbitdo_proto::profile::{
    Button, ButtonMap, Colour, Config, GamepadMode, LedEffect, MACROS_PER_SLOT, Marker, Name, Output, SLOT_COUNT, Slot,
};
use eightbitdo_proto::rings::{self, EFFECT, Kind, Percent, Rings};
use eightbitdo_proto::update::RESCUE;
use eightbitdo_proto::update::modules;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Fail = (&'static str, String);

fn bad(msg: impl Into<String>) -> Fail {
    ("bad_args", msg.into())
}

pub struct Mock {
    pub config: Config,
    /// The active slot that the flash holds, if it is known.
    pub stored: Option<u16>,
    pub led: LedEffect,
    /// Counts the writes, like the daemon; also in every reply.
    pub rev: u64,
    /// Step counts per (slot, index) of uploaded macros.
    pub macro_steps: HashMap<(usize, usize), Value>,
    /// Calibration session: target and start (unix seconds).
    pub calibration: Option<(String, u64)>,
    /// Set by `mock input`.
    pub input: Option<Value>,
    /// Clients that get the input.
    pub watching: u32,
    pub holds: Vec<[u8; 2]>,
    pub full: Vec<bool>,
    /// Settings not committed yet (`--live`, `--no-commit`), and when to do it.
    pub unsaved: bool,
    pub commit_at: Option<Instant>,
    pub commits: u64,
    /// Set by `mock tear`; `torn` like in the daemon.
    pub tear: bool,
    pub torn: bool,
    /// Set by `mock refuse`.
    pub refuse: bool,
    /// Set by `mock delay`.
    pub delay: Duration,
    /// Set by `mock break`.
    pub break_after: Option<u64>,
    /// Set by `mock cut`.
    pub cut_after: Option<u64>,
    /// Set by `mock unplug`: now, or with the next refusal by `cut_after`.
    pub gone: bool,
    pub gone_with_cut: bool,
    /// Set by `mock dinput` or MOCK_DINPUT=1, and what was refused for it.
    pub dinput: bool,
    pub refused: u64,
    /// Set by `mock firmware`.
    pub compared: String,
    /// Extra functions in it, and their release.
    pub functions: Vec<String>,
    pub release: u8,
    /// Counts the commands that may have changed a setting of them.
    pub extra_rev: u64,
    pub home_led: Option<u8>,
    pub rings: Option<Rings>,
    /// The effect before the ring light.
    pub led_before: LedEffect,
    /// Set by `mock lights`.
    pub lights_fault: String,
    /// The switch-off time: `None` if none is stored, `Some(null)` for never.
    pub switch_off: Option<Value>,
    /// Set by `mock switch-off`.
    pub switch_off_fault: String,
    /// Set by `mock version` and by an update: of the controller and of the dongle.
    pub versions: [String; 2],
    pub version_known: bool,
    pub update: Update,
    /// Set by `mock update`.
    pub update_ends: String,
    pub installs: u64,
    /// Set by `mock early`.
    pub early: bool,
    /// Set by `mock cable`.
    pub cable: bool,
    /// Set by `mock several`.
    pub several: bool,
    /// Milliseconds per progress step.
    pub pause: u64,
    /// So many writes are still to get lost.
    pub lost_writes: u64,
}

/// `Gate` of the daemon.
#[derive(Clone, Copy, PartialEq)]
pub enum Update {
    Idle,
    Running,
    Cancelled,
    Installing,
}

/// Shorter than the daemon's, for the tests.
const COMMIT_DELAY: Duration = Duration::from_secs(2);

const DEVICE_ID: &str = "A1B2C3D4E5";
const SECOND_ID: &str = "F6E5D4C3B2";

fn fixture() -> Config {
    let mut cfg = Config::from_slice(include_bytes!("../../proto/tests/fixtures/img_17_R_972.bin")).expect("fixture");
    let bt = std::env::var_os("MOCK_BT").is_some();
    cfg.gamepad_mode = if bt { GamepadMode::Android } else { GamepadMode::Windows };
    cfg.cur_slot = 0;
    // Slot 0 from the capture, slot 1 a variant of it, slot 2 never written.
    let mut s0 = cfg.slots[0].clone();
    s0.marker = Marker::ENABLED;
    if s0.name.text().is_none_or(|n| n.is_empty()) {
        s0.name = Name::new("GTA").expect("short");
    }
    let mut s1 = s0.clone();
    s1.name = Name::new("Racing").expect("short");
    s1.rumble.left = 0.4;
    s1.motion.marker = Marker::ENABLED;
    s1.motion.target = eightbitdo_proto::profile::MotionTarget::RightStick;
    s1.motion.method = eightbitdo_proto::profile::MotionMethod::Hold;
    s1.motion.button = Output::Rt;
    s1.motion.sensitivity = 7;
    s1.motion.dead_zone = 30;
    cfg.slots[0] = s0;
    cfg.slots[1] = s1;
    if std::env::var_os("MOCK_FRESH").is_some() {
        // A factory-fresh controller: no slot written, no active slot (header cur_slot 3).
        for s in &mut cfg.slots {
            s.marker = Marker::NOT_ENABLED;
            s.name = Name::new("").expect("empty");
        }
        cfg.cur_slot = 3;
    }
    cfg
}

impl Default for Mock {
    fn default() -> Self {
        Self::new()
    }
}

impl Mock {
    pub fn new() -> Mock {
        let config = fixture();
        Mock {
            stored: Some(config.cur_slot),
            config,
            led: LedEffect::Hotwheel,
            macro_steps: HashMap::new(),
            calibration: None,
            rev: 1,
            input: None,
            watching: 0,
            holds: vec![],
            full: vec![],
            unsaved: false,
            commit_at: None,
            commits: 0,
            tear: false,
            torn: false,
            refuse: false,
            delay: Duration::ZERO,
            break_after: None,
            cut_after: None,
            gone: false,
            gone_with_cut: false,
            dinput: std::env::var_os("MOCK_DINPUT").is_some(),
            refused: 0,
            compared: "original".into(),
            functions: vec![],
            release: modules::RELEASE,
            home_led: None,
            extra_rev: 0,
            rings: None,
            led_before: LedEffect::Dynamic,
            lights_fault: String::new(),
            switch_off: None,
            switch_off_fault: String::new(),
            versions: ["1.10".into(), "1.06".into()],
            version_known: true,
            update: Update::Idle,
            update_ends: "installed".into(),
            installs: 0,
            early: false,
            cable: false,
            several: false,
            pause: std::env::var("MOCK_SLOW_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(120),
            lost_writes: std::env::var("MOCK_UNVERIFIED").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
        }
    }

    fn slot_index(s: &str) -> Result<usize, Fail> {
        let n: usize = s.parse().map_err(|_| bad(format!("slot must be 0..{SLOT_COUNT}, got {s:?}")))?;
        if n >= SLOT_COUNT { Err(bad(format!("slot must be 0..{SLOT_COUNT}, got {n}"))) } else { Ok(n) }
    }

    fn now() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
    }

    /// The daemon ends a session after 120 s without save (MOCK_CAL_LIMIT overrides, for tests).
    pub fn tick(&mut self) {
        let limit: u64 = std::env::var("MOCK_CAL_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(120);
        if self.calibration.as_ref().is_some_and(|(_, since)| Self::now() >= since + limit) {
            self.calibration = None;
        }
        if self.commit_at.is_some_and(|t| t <= Instant::now()) {
            self.flash();
        }
    }

    /// Commits everything to the flash.
    pub fn flash(&mut self) {
        self.commits += 1;
        self.stored = Some(self.config.cur_slot);
        self.unsaved = false;
        self.torn = false;
        self.commit_at = None;
    }

    /// The controller's profile button: the next saved slot becomes active (wrapping).
    pub fn press_profile_button(&mut self) {
        let cur = usize::from(self.config.cur_slot);
        let next = (1..=SLOT_COUNT).map(|k| (cur + k) % SLOT_COUNT).find(|&i| self.config.slots[i].marker.is_enabled());
        if let Some(n) = next {
            self.config.cur_slot = n as u16;
            self.stored = Some(n as u16);
        }
    }

    pub fn calibration_json(&self) -> Value {
        match &self.calibration {
            Some((t, since)) => json!({"target": t, "since": since}),
            None => Value::Null,
        }
    }

    pub fn profiles_summary(&self) -> Value {
        let mut v = json!({
            "active": (self.config.cur_slot < 3).then_some(self.config.cur_slot),
            "rev": self.rev,
            "led": self.led,
            "names": self.config.slots.iter().map(|s| if s.marker.is_enabled() { s.name.text() } else { None }).collect::<Vec<_>>(),
        });
        if std::env::var_os("MOCK_NO_LIVE").is_none() {
            v["unsaved"] = json!(self.unsaved || self.torn);
            v["active_saved"] = json!(self.stored.map(|s| s == self.config.cur_slot));
        }
        v
    }

    fn version(&self) -> Option<&str> {
        self.version_known.then_some(&self.versions[0])
    }

    fn list(&self) -> Value {
        let slots: Vec<Value> = self
            .config
            .slots
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let valid = s.marker.is_enabled();
                json!({"slot": i, "valid": valid, "name": if valid { s.name.text() } else { None }, "macros": s.macros.used().len()})
            })
            .collect();
        json!({"gamepad_mode": self.config.gamepad_mode, "cur_slot": self.config.cur_slot, "slots": slots})
    }

    /// The write result of the contract: diff of the serialised images, then commit.
    fn commit(&mut self, new: Config, progress: &mut dyn FnMut(Value)) -> Result<Value, Fail> {
        if std::env::var_os("MOCK_FAIL_WRITES").is_some() {
            return Err(("device_error", "the controller did not acknowledge the write (mock)".into()));
        }
        let new = new.rebased_on(&self.config);
        let d = plan::diff(&self.config.to_bytes(), &new.to_bytes());
        let (kind, writes) = match &d {
            Diff::Unchanged => ("empty", vec![]),
            Diff::Partial(w) => ("partial", w.iter().map(|r| json!({"offset": r.offset, "len": r.len})).collect()),
            Diff::Full => ("full", vec![json!({"offset": 0, "len": 1592})]),
        };
        let steps: u64 = match kind {
            "full" => 6,
            "partial" => 3,
            _ => 0,
        };
        let pause: u64 = self.pause;
        for i in 0..steps {
            progress(
                json!({"message": if kind == "full" { "Writing the whole profile" } else { "Writing the changed records" }, "done": i, "total": steps}),
            );
            std::thread::sleep(Duration::from_millis(pause));
        }
        let verified = self.lost_writes == 0;
        if verified {
            self.config = new;
        } else {
            self.lost_writes -= 1;
        }
        Ok(json!({"plan": kind, "writes": writes, "verified": verified}))
    }

    fn need(&self, function: &str) -> Result<(), Fail> {
        if self.compared == "extended" && self.versions[0] == "1.10" && self.functions.iter().any(|f| f == function) {
            return Ok(());
        }
        Err(("no_function", "the firmware in the controller has no such extra function (mock)".into()))
    }

    /// What `mock lights` has set; `lose` holds for one change.
    fn lights_fault(&mut self, get: bool) -> Result<bool, Fail> {
        match self.lights_fault.as_str() {
            "foreign" => {
                let text = "the place for this setting in the controller holds something that this tool did not write. \
                            Nothing was changed";
                Err(("foreign_value", text.into()))
            }
            "lose" if !get => {
                self.lights_fault.clear();
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// `settings home-led`.
    fn home_led(&mut self, what: &[&str]) -> Result<Value, Fail> {
        self.need("home-led")?;
        let new = match what {
            ["get"] => self.home_led,
            ["default"] => None,
            ["set", p] => Some(p.parse().ok().filter(|p| *p <= 100).ok_or_else(|| bad("0 to 100"))?),
            _ => return Err(bad("usage: settings home-led get | set <0-100> | default")),
        };
        if self.lights_fault(what == ["get"])? {
            self.home_led = None;
            return Err(("device_error", "the controller did not answer. No brightness is stored now".into()));
        }
        self.home_led = new;
        Ok(json!({"percent": self.home_led.unwrap_or(100), "stored": self.home_led.is_some()}))
    }

    /// `settings rings`.
    fn rings(&mut self, what: &[&str]) -> Result<Value, Fail> {
        if what == ["off"] {
            if rings::is_ours(self.led) {
                self.led = self.led_before;
            }
            return Ok(json!({"on": false, "led": self.led}));
        }
        self.need("rings")?;
        let lost = self.lights_fault(what == ["get"])?;
        if let ["set", kind, flags @ ..] = what {
            let usage = || bad("usage: settings rings set <effect> [--speed <0-100>] ...");
            let kind = Kind::by_name(kind).ok_or_else(usage)?;
            if !Kind::shown_by(self.rings_version()).contains(&kind) {
                return Err(("older_function", "the ring light in the controller is an older version (mock)".into()));
            }
            let mut r = self.rings.filter(|r| r.kind == kind).unwrap_or(Rings::standard_in(self.rings_version(), kind));
            for f in flags.chunks(2) {
                let [flag, v] = f else { return Err(usage()) };
                let percent = || v.parse().ok().and_then(Percent::new).ok_or_else(usage);
                let colour = || u32::from_str_radix(v, 16).map(Colour).map_err(|_| usage());
                match *flag {
                    "--speed" => r.speed = percent()?,
                    "--brightness" => r.brightness = percent()?,
                    "--color" => r.color = colour()?,
                    "--color2" => r.color2 = colour()?,
                    _ => return Err(usage()),
                }
            }
            if lost {
                self.rings = None;
                return Err(("device_error", "the controller did not answer. No ring light is stored now".into()));
            }
            self.rings = Some(r);
            if !rings::is_ours(self.led) {
                self.led_before = self.led;
            }
            self.led = EFFECT;
        } else if what != ["get"] {
            return Err(bad("usage: settings rings get | set <effect> | off"));
        }
        let mut v = json!({"on": false, "stored": false, "led": self.led});
        if let Some(r) = self.rings {
            let shown = rings::shown(self.led, self.rings, self.rings_version()).map(|s| s.kind.name());
            v = json!({
                "on": shown.is_some(), "shown": shown, "stored": true, "effect": r.kind.name(), "speed": r.speed.get(),
                "brightness": r.brightness.get(), "color": format!("{:06x}", r.color.0),
                "color2": format!("{:06x}", r.color2.0), "led": self.led,
            });
        }
        if what == ["get"] {
            v["version"] = json!(self.rings_version());
            v["effects"] = Kind::shown_by(self.rings_version()).iter().map(|k| k.name()).collect();
        }
        Ok(v)
    }

    fn rings_version(&self) -> u8 {
        self.with(&modules::ALL).version(&modules::RINGS)
    }

    /// The functions that are there in an older version.
    fn older(&self) -> Vec<&str> {
        let older: Vec<_> = self.with(&modules::ALL).outdated().map(|m| m.name).collect();
        self.functions.iter().map(String::as_str).filter(|f| older.contains(f)).collect()
    }

    /// `functions` as they are in the installed firmware.
    fn with(&self, functions: &'static [&'static modules::Module]) -> modules::Contents {
        modules::Contents { functions, release: self.release }
    }

    /// `settings switch-off`, with the texts of the daemon in short.
    fn switch_off(&mut self, what: &[&str]) -> Result<Value, Fail> {
        self.need("switch-off")?;
        match self.switch_off_fault.as_str() {
            "foreign" => {
                let text = "the place for the switch-off time in the controller holds something that this tool did not \
                            write. Nothing was changed. Most likely the controller switches off after its standard time, \
                            15 minutes";
                return Err(("foreign_value", text.into()));
            }
            "fail" if what == ["get"] => {
                self.switch_off_fault.clear();
                return Err(("device_error", "the controller refused to read the value (mock)".into()));
            }
            "lose" if what != ["get"] => {
                (self.switch_off, self.switch_off_fault) = (None, String::new());
                let text = "the switch-off time was not changed as wanted: the controller did not answer. No time is stored \
                            now: the controller switches off after its standard time, 15 minutes. Try it again";
                return Err(("device_error", text.into()));
            }
            _ => {}
        }
        match what {
            ["get"] => {}
            ["default"] => self.switch_off = None,
            ["set", "never"] => self.switch_off = Some(Value::Null),
            ["set", m] => match m.parse::<u16>() {
                Ok(m @ 1..=109) => self.switch_off = Some(json!(m)),
                _ => return Err(bad("the switch-off time must be 1 to 109 full minutes, or never")),
            },
            _ => return Err(bad("usage: settings switch-off get | set <minutes>|never | default")),
        }
        Ok(json!({"minutes": self.switch_off.clone().unwrap_or(json!(15)), "stored": self.switch_off.is_some()}))
    }

    pub fn handle(&mut self, args: &[String], progress: &mut dyn FnMut(Value)) -> Result<Value, Fail> {
        let last = args.iter().rfind(|a| a.starts_with("--") && *a != "--device").map(String::as_str);
        let live = matches!(last, Some("--live" | "--no-commit")) && std::env::var_os("MOCK_NO_LIVE").is_none();
        let plain: Vec<String> = args.iter().filter(|a| !live || Some(a.as_str()) != last).cloned().collect();
        std::thread::sleep(std::mem::take(&mut self.delay));
        if self.update != Update::Idle && args.first().is_some_and(|a| a != "mock") {
            return Err(("device_busy", "a firmware update is running".into()));
        }
        if self.dinput && args.first().is_some_and(|a| a != "mock") {
            self.refused += 1;
            return Err(("read_only_mode", "settings are not available in D-input mode (mock)".into()));
        }
        let what = (args.first().map(String::as_str), args.get(1).map(String::as_str));
        let refusable = matches!(what, (Some("settings"), Some("set")) | (Some("macro"), Some("upload")));
        if refusable && std::mem::take(&mut self.refuse) {
            return Err(("device_busy", "the controller linked just now; try again in 5 s (mock)".into()));
        }
        let writes = match what {
            (Some("profile"), Some(w)) => matches!(w, "set" | "delete" | "activate"),
            (Some("macro"), Some(w)) => w != "read",
            (Some("settings"), Some(_)) => plain.get(2).is_none_or(|a| a != "get"),
            _ => false,
        };
        let extra = matches!(what, (Some("settings"), Some("switch-off" | "home-led" | "rings")));
        self.extra_rev += u64::from(extra && writes);
        if writes && let Some(n) = &mut self.cut_after {
            if *n == 0 {
                self.gone |= std::mem::take(&mut self.gone_with_cut);
                return Err(("device_error", "the controller did not acknowledge the write (mock)".into()));
            }
            *n -= 1;
        }
        let mut r = self.answer(&plain, progress);
        // Every save commits everything; settings with `--live` or `--no-commit` do not.
        let write = args.first().is_some_and(|a| a == "settings") && args.get(1).is_some_and(|a| a == "set");
        if write && r.is_ok() && std::mem::take(&mut self.tear) {
            (self.torn, self.commit_at) = (true, None);
            r = Err(("device_error", "the controller did not acknowledge the write (mock)".into()));
        }
        if let Ok(v) = &mut r
            && v.get("verified").is_some()
        {
            let changed = v["plan"] != "empty";
            if live {
                self.unsaved |= std::mem::take(&mut self.torn) || changed;
                if self.unsaved && last == Some("--live") {
                    self.commit_at = Some(Instant::now() + COMMIT_DELAY);
                }
            } else if (changed || self.unsaved || self.torn) && v["persisted"] != false {
                self.flash();
            }
            if write {
                v["saved"] = json!(!self.unsaved);
            }
        }
        // Every write but an empty one; a failed one may have changed something.
        self.rev += u64::from(match &r {
            Ok(v) => v.get("verified").is_some() && v["plan"] != "empty",
            Err((code, _)) => *code == "device_error",
        });
        if let Ok(Value::Object(m)) = &mut r {
            m.insert("rev".into(), json!(self.rev));
        }
        r
    }

    fn answer(&mut self, args: &[String], progress: &mut dyn FnMut(Value)) -> Result<Value, Fail> {
        let mut args: Vec<String> = args.to_vec();
        // Optional trailing `--device <id>`.
        if args.len() >= 2 && args[args.len() - 2] == "--device" {
            let id = args.pop().expect("id");
            args.pop();
            match id.as_str() {
                DEVICE_ID => {}
                SECOND_ID => return Err(("no_device", "the controller is not linked (mock)".into())),
                other => return Err(("no_device", format!("no device {other}"))),
            }
        } else if self.several && args.first().is_some_and(|a| a != "mock") {
            return Err(bad("several controllers connected; add --device <id>"));
        }
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        self.tick();
        if self.calibration.is_some() && a.first() != Some(&"calibrate") {
            return Err((
                "device_busy",
                "the controller is being calibrated; save or cancel the calibration first".into(),
            ));
        }
        if std::env::var_os("MOCK_NO_PROFILES").is_some()
            && matches!(a.first(), Some(&("profile" | "settings" | "macro" | "rumble")))
        {
            return Err(("unknown_command", format!("unknown command {:?}", a[0])));
        }
        let mut broken = false;
        if let ["macro", what @ ("upload" | "read"), ..] = a.as_slice() {
            if self.config.gamepad_mode != GamepadMode::Windows {
                return Err(bad(eightbitdo_proto::macros::MacroError::WrongBank.to_string()));
            }
            broken = self.break_after == Some(0);
            self.break_after = self.break_after.and_then(|n| n.checked_sub(1));
            if broken && *what == "read" {
                return Err(("device_error", "the macro read was incomplete (mock)".into()));
            }
        }
        let known = std::env::var_os("MOCK_NO_FIRMWARE").is_none();
        match a.as_slice() {
            ["profile", "list"] => Ok(self.list()),
            ["profile", "active"] => {
                let raw = self.config.cur_slot;
                Ok(json!({"slot": (raw < 3).then_some(raw), "raw": raw, "led": self.led}))
            }
            ["profile", "get", "all"] => Ok(serde_json::to_value(&self.config).expect("config")),
            ["profile", "get", s] => {
                let i = Self::slot_index(s)?;
                Ok(json!({"slot": i, "profile": self.config.slots[i]}))
            }
            ["profile", "set", s, js] => {
                let i = Self::slot_index(s)?;
                let slot: Slot = serde_json::from_str(js).map_err(|e| bad(format!("invalid slot JSON: {e}")))?;
                validate(&slot)?;
                let mut new = self.config.clone();
                new.slots[i] = slot;
                self.commit(new, progress)
            }
            ["profile", "activate", which, rest @ ..] => {
                if rest.iter().any(|a| *a != "--persist") {
                    return Err(bad("expected only --persist after the slot"));
                }
                let n = match *which {
                    "none" => 3,
                    s => {
                        let i = Self::slot_index(s)?;
                        if !self.config.slots[i].marker.is_enabled() {
                            return Err(bad(format!("slot {i} has no profile to activate")));
                        }
                        i as u16
                    }
                };
                if std::env::var_os("MOCK_FAIL_WRITES").is_some() {
                    return Err(("device_error", "the controller did not acknowledge the write (mock)".into()));
                }
                if !rest.is_empty() {
                    let pause: u64 = self.pause;
                    std::thread::sleep(Duration::from_millis(pause)); // the flash write
                }
                self.config.cur_slot = n;
                Ok(json!({"active": (n < 3).then_some(n), "persisted": !rest.is_empty(), "verified": true}))
            }
            ["profile", "delete", s] => {
                let i = Self::slot_index(s)?;
                let mut new = self.config.clone();
                let mut slot = new.slots[i].clone();
                slot.marker = Marker::DELETED;
                slot.name = Name::BLANK;
                slot.map = ButtonMap { marker: Marker::DELETED, outputs: [Output::Disabled; 22] };
                for b in Button::ALL {
                    slot.map.set(b, Output::Disabled);
                }
                slot.macros.marker = Marker::DELETED;
                slot.macros.total_cnt = 0;
                for r in &mut slot.macros.records {
                    r.max_steps = 0;
                }
                new.slots[i] = slot;
                self.macro_steps.retain(|(sl, _), _| *sl != i);
                // Like the daemon: deleting the active profile switches to "No profile" (cur_slot 3).
                let was_active = usize::from(self.config.cur_slot) == i;
                let mut res = self.commit(new, progress)?;
                if was_active {
                    self.config.cur_slot = 3;
                    res["active"] = Value::Null;
                }
                Ok(res)
            }
            ["settings", "set", s, patch] => {
                let i = Self::slot_index(s)?;
                if !self.config.slots[i].marker.is_enabled() {
                    return Err(bad(format!("slot {i} is empty; set a whole profile first")));
                }
                let patch: Value = serde_json::from_str(patch).map_err(|e| bad(format!("invalid merge patch: {e}")))?;
                if !patch.is_object() {
                    return Err(bad("the merge patch must be a JSON object"));
                }
                let mut v = serde_json::to_value(&self.config.slots[i]).expect("slot");
                merge(&mut v, &patch, "")?;
                let slot: Slot =
                    serde_json::from_value(v).map_err(|e| bad(format!("patch does not fit the profile: {e}")))?;
                validate(&slot)?;
                let mut new = self.config.clone();
                new.slots[i] = slot;
                self.commit(new, progress)
            }
            ["settings", "commit"] => {
                self.flash();
                Ok(json!({"saved": true}))
            }
            ["settings", "led", "get"] => Ok(json!({"effect": self.led})),
            ["settings", "led", name] => {
                let effect = match *name {
                    "dynamic" => LedEffect::Dynamic,
                    "hotwheel" => LedEffect::Hotwheel,
                    "custom" => LedEffect::Custom,
                    "off" => LedEffect::Off,
                    other => {
                        return Err(bad(format!("unknown LED effect {other:?}; use dynamic, hotwheel, custom or off")));
                    }
                };
                if std::env::var_os("MOCK_FAIL_WRITES").is_some() {
                    return Err(("device_error", "the controller did not acknowledge the write (mock)".into()));
                }
                self.led = effect;
                Ok(json!({"effect": effect}))
            }
            ["macro", "upload", js] => {
                let up: MacroUpload = serde_json::from_str(js).map_err(|e| bad(format!("invalid macro JSON: {e}")))?;
                let (slot, j) = (usize::from(up.slot), usize::from(up.index));
                if slot >= SLOT_COUNT || j >= MACROS_PER_SLOT {
                    return Err(bad("slot must be 0..3 and macro index 0..4"));
                }
                let n = up.file.steps.len();
                if n == 0 || n > MAX_STEPS {
                    return Err(bad(format!("a macro has 1..={MAX_STEPS} steps, got {n}")));
                }
                if !self.config.slots[slot].marker.is_enabled() {
                    return Err(bad(format!("slot {slot} is empty")));
                }
                if Name::new(&up.name).is_err() {
                    return Err(bad("macro name longer than 16 characters"));
                }
                let allowed = [
                    Output::Disabled,
                    Output::A,
                    Output::B,
                    Output::X,
                    Output::Y,
                    Output::Up,
                    Output::Down,
                    Output::Left,
                    Output::Right,
                    Output::P1,
                    Output::P2,
                    Output::P3,
                    Output::P4,
                    Output::Lb,
                    Output::Lt,
                    Output::L3,
                    Output::Rb,
                    Output::Rt,
                    Output::R3,
                    Output::Select,
                    Output::Start,
                ];
                if !allowed.contains(&up.trigger) {
                    return Err(bad(format!("{:?} cannot start a macro", up.trigger)));
                }
                if std::env::var_os("MOCK_FAIL_WRITES").is_some() {
                    return Err(("device_error", "the controller did not acknowledge the write (mock)".into()));
                }
                let pause: u64 = self.pause;
                for (i, what) in
                    ["Writing the profile", "Erasing the macro block", "Writing steps", "Committing"].iter().enumerate()
                {
                    progress(json!({"message": what, "done": i, "total": 4}));
                    std::thread::sleep(Duration::from_millis(pause));
                }
                let mode = self.config.gamepad_mode;
                let b = &mut self.config.slots[slot].macros;
                b.marker = Marker::ENABLED;
                let r = &mut b.records[j];
                r.name = Name::new(&up.name).expect("checked");
                r.gamepad_mode = mode.raw() as u8;
                r.max_steps = n as u16;
                r.offset = (j * 4096) as u16;
                r.key_map = up.trigger;
                r.cycles_num = up.file.cycles;
                r.interval_ms = up.file.interval_ms;
                if broken {
                    *r = r.hidden();
                    b.tidy();
                    self.macro_steps.remove(&(slot, j));
                    return Err(("device_error", "the macro may be incomplete (mock)".into()));
                }
                b.tidy();
                self.macro_steps.insert((slot, j), serde_json::to_value(&up.file.steps).expect("steps"));
                Ok(json!({"slot": slot, "index": j, "steps": n, "verified": true}))
            }
            ["macro", "read", s, idx] => {
                let i = Self::slot_index(s)?;
                let j: usize =
                    idx.parse().ok().filter(|j| *j < MACROS_PER_SLOT).ok_or_else(|| bad("macro index must be 0..4"))?;
                let pause: u64 = self.pause;
                for i in 0..4 {
                    progress(json!({"phase": "read macro", "done": i, "total": 4}));
                    std::thread::sleep(Duration::from_millis(pause));
                }
                match self.macro_steps.get(&(i, j)) {
                    Some(steps) => Ok(json!({"steps": steps})),
                    None => Err(bad(format!("no macro {j} in slot {i}"))),
                }
            }
            ["macro", "delete", s, idx] => {
                let i = Self::slot_index(s)?;
                let j: usize =
                    idx.parse().ok().filter(|j| *j < MACROS_PER_SLOT).ok_or_else(|| bad("macro index must be 0..3"))?;
                if std::env::var_os("MOCK_FAIL_WRITES").is_some() {
                    return Err(("device_error", "the controller did not acknowledge the write (mock)".into()));
                }
                let incomplete = self.config.slots[i].macros.records[j].is_incomplete();
                if self.macro_steps.remove(&(i, j)).is_none() && !incomplete {
                    return Err(bad(format!("slot {i} has no macro {j}")));
                }
                self.config =
                    eightbitdo_proto::macros::unbind(&self.config, i as u8, j as u8).expect("indices checked");
                Ok(json!({"slot": i, "index": j, "verified": true}))
            }
            ["reset", "--confirm"] => {
                if std::env::var_os("MOCK_FAIL_WRITES").is_some() {
                    return Err(("device_error", "the controller did not acknowledge the write (mock)".into()));
                }
                let erased = self.macro_steps.len() as u32;
                let pause: u64 = self.pause;
                let steps = [
                    "Clearing profile 1",
                    "Clearing profile 2",
                    "Clearing profile 3",
                    "Erasing macros",
                    "Resetting lighting and motion",
                ];
                for (i, what) in steps.iter().enumerate() {
                    progress(json!({"message": what, "done": i, "total": steps.len()}));
                    std::thread::sleep(Duration::from_millis(pause));
                }
                let mut new = self.config.clone();
                for slot_ref in &mut new.slots {
                    let mut slot = slot_ref.clone();
                    slot.marker = Marker::DELETED;
                    slot.name = Name::BLANK;
                    slot.map.marker = Marker::DELETED;
                    for b in Button::ALL {
                        slot.map.set(b, Output::Disabled);
                    }
                    slot.macros.marker = Marker::DELETED;
                    slot.macros.total_cnt = 0;
                    for r in &mut slot.macros.records {
                        r.max_steps = 0;
                    }
                    slot.motion.marker = Marker::NOT_ENABLED;
                    *slot_ref = slot;
                }
                new.cur_slot = 3;
                self.config = new.rebased_on(&self.config);
                self.macro_steps.clear();
                self.led = LedEffect::Dynamic;
                Ok(
                    json!({"slots_cleared": SLOT_COUNT, "led": "Dynamic", "macros_erased": erased, "motion": "off", "verified": true}),
                )
            }
            ["calibrate", "start", t] => {
                if !["both", "sticks", "triggers"].contains(t) {
                    return Err(bad(format!("unknown calibration target {t:?}; use both, sticks or triggers")));
                }
                if self.calibration.is_some() {
                    return Err(("device_busy", "a calibration is already running".into()));
                }
                if std::env::var_os("MOCK_FAIL_WRITES").is_some() {
                    return Err((
                        "device_error",
                        "the controller did not answer the calibration request (mock)".into(),
                    ));
                }
                progress(json!({"stage": "centering"}));
                let ms: u64 = std::env::var("MOCK_CAL_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500);
                std::thread::sleep(Duration::from_millis(ms));
                self.calibration = Some(((*t).to_owned(), Self::now()));
                Ok(json!({"stage": "moving", "target": t}))
            }
            ["calibrate", "save"] => match self.calibration.take() {
                Some((t, _)) => Ok(json!({"saved": true, "target": t})),
                None => Err(bad("no calibration in progress")),
            },
            ["calibrate", "abort"] => {
                self.calibration = None;
                Ok(json!({"aborted": true}))
            }
            ["rumble", "test", l, r, ms] => {
                let l: u8 = l.parse().map_err(|_| bad("left strength must be 0..255"))?;
                let r: u8 = r.parse().map_err(|_| bad("right strength must be 0..255"))?;
                let ms: u32 = ms
                    .parse()
                    .ok()
                    .filter(|m| (1..=5000).contains(m))
                    .ok_or_else(|| bad("duration must be 1..5000 ms"))?;
                std::thread::sleep(Duration::from_millis(u64::from(ms.min(600))));
                Ok(json!({"left": l, "right": r, "ms": ms}))
            }
            ["rumble", "hold", l, r, full @ ..] if matches!(full, [] | ["--full"]) => {
                let l: u8 = l.parse().map_err(|_| bad("left strength must be 0..255"))?;
                let r: u8 = r.parse().map_err(|_| bad("right strength must be 0..255"))?;
                self.holds.push([l, r]);
                self.full.push(!full.is_empty());
                Ok(json!({"left": l, "right": r}))
            }
            ["firmware"] if known => Ok(json!({
                "controller": {"version": self.version(), "beta": false},
                "dongle": (!self.cable).then(|| json!({"version": self.versions[1]}))
            })),
            ["firmware", "compare"] if known => {
                std::thread::sleep(Duration::from_millis(1000));
                let mut controller = json!({"version": self.versions[0], "result": self.compared});
                if self.compared == "extended" {
                    (controller["functions"], controller["older"]) = (json!(self.functions), json!(self.older()));
                }
                Ok(json!({
                    "controller": controller,
                    "dongle": (!self.cable).then(|| json!({"version": self.versions[1], "result": "original"}))
                }))
            }
            ["settings", "switch-off", what @ ..] if known => self.switch_off(what),
            ["settings", "home-led", what @ ..] if known => self.home_led(what),
            ["settings", "rings", what @ ..] if known => self.rings(what),
            ["mock", "lights", fault] => {
                self.lights_fault = (*fault).to_owned();
                Ok(json!({}))
            }
            ["mock", "switch-off", fault] => {
                self.switch_off_fault = (*fault).to_owned();
                Ok(json!({}))
            }
            ["mock", "firmware", result, functions @ ..] => {
                self.release = match *result {
                    "older" => 1,
                    "older-3" => 3,
                    _ => modules::RELEASE,
                };
                self.compared = if self.release < modules::RELEASE { "extended" } else { result }.to_owned();
                self.functions = functions.iter().map(|f| (*f).to_owned()).collect();
                if self.compared == "extended" && functions.is_empty() {
                    self.functions = vec!["switch-off".to_owned()];
                }
                Ok(json!({}))
            }
            ["mock", "version", v @ ("known" | "unknown")] => {
                self.version_known = *v == "known";
                Ok(json!({}))
            }
            ["mock", "version", rest @ .., v] => {
                self.versions[rest.len()] = (*v).to_owned();
                Ok(json!({}))
            }
            ["mock", "update", ends] => {
                self.update_ends = (*ends).to_owned();
                Ok(json!({}))
            }
            ["mock", "early"] => {
                self.early = true;
                Ok(json!({}))
            }
            ["mock", "installs"] => Ok(json!(self.installs)),
            ["mock", "ring-light"] => {
                self.led = EFFECT;
                Ok(Value::Null)
            }
            ["mock", "star"] => {
                self.led = match (self.led, self.rings) {
                    (LedEffect::Dynamic, _) => LedEffect::Hotwheel,
                    (LedEffect::Hotwheel, _) => LedEffect::Custom,
                    (LedEffect::Custom, _) => LedEffect::Off,
                    (LedEffect::Off, Some(_)) => LedEffect::Other(8),
                    (EFFECT, Some(r)) if r.kind != Kind::Sticks => LedEffect::Other(8 + r.kind as u8),
                    (LedEffect::Other(n @ 8..=11), Some(_)) => LedEffect::Other(n + 1),
                    _ => LedEffect::Dynamic,
                };
                Ok(Value::Null)
            }
            ["mock", "effect", n] => {
                self.led = LedEffect::Other(n.parse().map_err(|_| bad("a number"))?);
                Ok(Value::Null)
            }
            ["mock", "cable"] => {
                self.cable = true;
                Ok(json!({}))
            }
            ["mock", "input", event] => {
                self.input = Some(serde_json::from_str(event).map_err(|e| bad(e.to_string()))?);
                Ok(json!({}))
            }
            ["mock", "watching"] => Ok(json!(self.watching)),
            ["mock", "break", n] => {
                self.break_after = Some(n.parse().map_err(|_| bad("a number"))?);
                Ok(json!({}))
            }
            ["mock", "delay", ms] => {
                self.delay = Duration::from_millis(ms.parse().map_err(|_| bad("a number"))?);
                Ok(json!({}))
            }
            ["mock", "refuse"] => {
                self.refuse = true;
                Ok(json!({}))
            }
            ["mock", "pause", ms] => {
                self.pause = ms.parse().map_err(|_| bad("a number"))?;
                Ok(json!({}))
            }
            ["mock", "cut", n] => {
                self.cut_after = n.parse().ok();
                Ok(json!({}))
            }
            ["mock", "unplug"] => {
                self.gone = true;
                Ok(json!({}))
            }
            ["mock", "unplug", "cut"] => {
                self.gone_with_cut = true;
                Ok(json!({}))
            }
            ["mock", "plug"] => {
                self.gone = false;
                Ok(json!({}))
            }
            ["mock", mode @ ("dinput" | "xinput")] => {
                self.dinput = *mode == "dinput";
                Ok(json!({}))
            }
            ["mock", "refused"] => Ok(json!(self.refused)),
            ["mock", "several"] => {
                self.several = true;
                Ok(json!({}))
            }
            ["mock", "switch"] => {
                let bt = self.config.gamepad_mode == GamepadMode::Android;
                self.config.gamepad_mode = if bt { GamepadMode::Windows } else { GamepadMode::Android };
                Ok(json!({}))
            }
            ["mock", "restart"] => {
                self.stored = None;
                Ok(json!({}))
            }
            ["mock", "tear"] => {
                self.tear = true;
                Ok(json!({}))
            }
            ["mock", "rumble"] => Ok(json!({"holds": self.holds, "full": self.full})),
            ["profile" | "settings" | "macro" | "rumble" | "calibrate" | "reset", ..] => {
                Err(bad(format!("bad arguments for {:?}", a)))
            }
            _ => Err(("unknown_command", format!("unknown command {:?}", a.first().copied().unwrap_or("")))),
        }
    }
}

/// Field ranges of the contract (values outside them are `bad_args`).
fn validate(s: &Slot) -> Result<(), Fail> {
    let st = &s.sticks;
    if [st.left_start, st.left_end, st.right_start, st.right_end].iter().any(|v| *v > 128) {
        return Err(bad("stick ranges are 0..=128"));
    }
    if st.left_start > st.left_end || st.right_start > st.right_end {
        return Err(bad("stick dead zone above its outer limit"));
    }
    let t = &s.triggers;
    if t.lt_start > t.lt_end || t.rt_start > t.rt_end {
        return Err(bad("trigger dead zone above its outer limit"));
    }
    for v in [s.rumble.left, s.rumble.right] {
        if !(0.0..=1.0).contains(&v) {
            return Err(bad("rumble is 0.0..=1.0"));
        }
    }
    if !(1..=10).contains(&s.motion.sensitivity) {
        return Err(bad("motion sensitivity is 1..=10"));
    }
    if s.motion.dead_zone > 100 {
        return Err(bad("motion dead zone is 0..=100"));
    }
    if s.hotwheel.speed == 0 || s.hotwheel.speed > 15 {
        return Err(bad("hotwheel speed is 1..=15"));
    }
    Ok(())
}

/// RFC 7386 merge patch; unknown keys are rejected (the real slot has a fixed shape).
fn merge(base: &mut Value, patch: &Value, path: &str) -> Result<(), Fail> {
    match patch {
        Value::Object(p) => {
            let Some(b) = base.as_object_mut() else {
                return Err(bad(format!("{path}: cannot patch a non-object with an object")));
            };
            for (k, v) in p {
                let here = format!("{path}/{k}");
                if v.is_null() {
                    return Err(bad(format!("{here}: null (delete) is not allowed on a fixed field")));
                }
                let Some(entry) = b.get_mut(k) else { return Err(bad(format!("{here}: unknown field"))) };
                merge(entry, v, &here)?;
            }
            Ok(())
        }
        other => {
            *base = other.clone();
            Ok(())
        }
    }
}

struct Shared {
    watchers: Vec<UnixStream>,
    started: Instant,
    mock: Mock,
}

fn state(sh: &Shared) -> Value {
    if std::env::var_os("MOCK_NO_DEVICES").is_some() || sh.mock.gone {
        return json!({"protocol": 1, "devices": []});
    }
    let t = sh.started.elapsed().as_secs();
    let mut devices = vec![json!({
        "id": DEVICE_ID, "model": "ultimate2", "name": "8BitDo Ultimate 2 Wireless",
        "connection": if sh.mock.cable { "cable" } else { "dongle" }, "battery_percent": 100u64.saturating_sub(t / 5).max(1),
        "charging": null, "firmware": sh.mock.version(), "colour": 1, "hidraw": "/dev/hidraw13",
        "profiles": sh.mock.profiles_summary(), "extra_rev": sh.mock.extra_rev,
        "calibration": sh.mock.calibration_json(), "mock_commits": sh.mock.commits
    })];
    if sh.mock.dinput {
        devices[0]["mode"] = json!("dinput");
        for unknown in ["firmware", "colour", "profiles", "calibration"] {
            devices[0][unknown] = Value::Null;
        }
    }
    if std::env::var_os("MOCK_SECOND_DEVICE").is_some()
        || (t / 15) % 2 == 1 && std::env::var_os("MOCK_STABLE").is_none()
    {
        devices.push(json!({
            "id": SECOND_ID, "model": "ultimate2", "name": "8BitDo Ultimate 2 Wireless",
            "connection": "cable", "battery_percent": null, "charging": null, "firmware": "1.08"
        }));
    }
    json!({"protocol": 1, "devices": devices})
}

/// The synthetic `input` event at `t` seconds.
pub fn input_event(t: f64) -> Value {
    let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
    if std::env::var_os("MOCK_FULL_INPUT").is_some() {
        // Both sticks circling at the edge and both triggers pressed all the way, in turn: what
        // the calibration wizard asks for, so its Save step can be reached.
        let (c, s) = ((t * 2.0).cos(), (t * 2.0).sin());
        return json!({"event": "input", "device": DEVICE_ID, "connected": true,
            "left": [r3(0.98 * c), r3(0.98 * s)], "right": [r3(0.98 * s), r3(0.98 * c)],
            "lt": r3(0.5 + 0.5 * (t * 1.5).sin()), "rt": r3(0.5 - 0.5 * (t * 1.5).sin())});
    }
    if let Some(period) = std::env::var("MOCK_TAPS").ok().and_then(|v| v.parse::<f64>().ok()) {
        let down = t >= 3.0 && ((t - 3.0) * 1000.0 / period).fract() < 0.5; // the stream starts at 2
        return json!({"event": "input", "device": DEVICE_ID, "connected": true,
            "left": [0.0, 0.0], "right": [0.0, 0.0], "lt": 0.0, "rt": 0.0,
            "buttons": if down { json!(["A"]) } else { json!([]) }, "ms": (t * 1000.0) as u64});
    }
    json!({"event": "input", "device": DEVICE_ID, "connected": true,
        "left": [r3(0.55 * (t * 0.7).cos()), r3(0.55 * (t * 0.7).sin())],
        "right": [r3(0.05 + 0.02 * (t * 0.31).sin()), r3(-0.04 + 0.015 * (t * 0.23).cos())],
        "lt": r3(0.35 + 0.3 * (t * 0.5).sin()), "rt": 0.0,
        // A tap on A every second, for recording macros.
        "buttons": if t.fract() < 0.2 { json!(["A"]) } else { json!([]) }, "ms": (t * 1000.0) as u64})
}

/// Streams [`input_event`] (or what `mock input` set) to `out` until `stop` is set or the client is gone.
fn spawn_input(mut out: UnixStream, shared: Arc<Mutex<Shared>>) -> Arc<std::sync::atomic::AtomicBool> {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || {
        let t0 = Instant::now();
        shared.lock().unwrap().mock.watching += 1;
        while !flag.load(std::sync::atomic::Ordering::Relaxed) {
            let set = shared.lock().unwrap().mock.input.clone();
            if !send(&mut out, &set.unwrap_or_else(|| input_event(t0.elapsed().as_secs_f64() + 2.0))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(33));
        }
        shared.lock().unwrap().mock.watching -= 1;
    });
    stop
}

fn send(s: &mut UnixStream, v: &Value) -> bool {
    writeln!(s, "{v}").is_ok()
}

#[derive(Deserialize)]
struct Req {
    id: u64,
    args: Vec<String>,
}

fn serve(stream: UnixStream, shared: Arc<Mutex<Shared>>) {
    let mut out = stream.try_clone().expect("clone");
    if std::env::var_os("MOCK_DENY").is_some() {
        send(&mut out, &json!({"ok": false, "error": "access denied (mock)", "code": "access_denied"}));
        return;
    }
    let mut input: Option<Arc<std::sync::atomic::AtomicBool>> = None;
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let Ok(req) = serde_json::from_str::<Req>(&line) else {
            send(&mut out, &json!({"ok": false, "error": "bad request", "code": "bad_request"}));
            continue;
        };
        let id = req.id;
        let mut sh = shared.lock().unwrap();
        let first = req.args.first().map(String::as_str);
        match first {
            Some("version") => {
                let daemon = std::env::var("MOCK_VERSION").unwrap_or_else(|_| eightbitdo_proto::VERSION.into());
                send(&mut out, &json!({"id": id, "ok": true, "result": {"daemon": daemon, "protocol": 1}}));
            }
            Some("status" | "refresh") => {
                send(&mut out, &json!({"id": id, "ok": true, "result": state(&sh)}));
            }
            Some("watch") => {
                let ok = send(&mut out, &json!({"id": id, "ok": true, "result": {"subscribed": true}}))
                    && send(&mut out, &json!({"event": "state", "state": state(&sh)}));
                if ok {
                    sh.watchers.push(out.try_clone().expect("clone"));
                }
            }
            Some("input") => {
                if let Some(stop) = input.take() {
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                let a: Vec<&str> = req.args.iter().map(String::as_str).collect();
                let start = matches!(a.as_slice(), ["input", "watch"] | ["input", "watch", "--device", DEVICE_ID]);
                let reply = match a.as_slice() {
                    _ if start => {
                        json!({"id": id, "ok": true, "result": {"subscribed": true, "device": DEVICE_ID}})
                    }
                    ["input", "watch", "--device", other] => {
                        json!({"id": id, "ok": false, "error": format!("no controller {other}"), "code": "no_device"})
                    }
                    ["input", "unwatch"] => json!({"id": id, "ok": true, "result": {"unsubscribed": true}}),
                    _ => json!({"id": id, "ok": false, "error": "usage: input watch|unwatch", "code": "bad_args"}),
                };
                if send(&mut out, &reply) && start {
                    input = Some(spawn_input(out.try_clone().expect("clone"), shared.clone()));
                }
            }
            Some("firmware") if req.args.get(1).is_some_and(|a| a == "cancel") => {
                let cancelled = !std::mem::take(&mut sh.mock.early) && sh.mock.update == Update::Running;
                if cancelled {
                    sh.mock.update = Update::Cancelled;
                }
                send(&mut out, &json!({"id": id, "ok": true, "result": {"cancelled": cancelled}}));
            }
            Some("firmware") if req.args.get(1).is_some_and(|a| a == "install") => {
                let r = if sh.mock.update == Update::Idle {
                    sh.mock.update = Update::Running;
                    drop(sh);
                    let r = install(&shared, &req.args[2..], id, &mut out);
                    shared.lock().unwrap().mock.update = Update::Idle;
                    r
                } else {
                    Err(("device_busy", "a firmware update is running".into()))
                };
                match r {
                    Ok(v) => send(&mut out, &json!({"id": id, "ok": true, "result": v})),
                    Err((code, msg)) => send(&mut out, &json!({"id": id, "ok": false, "error": msg, "code": code})),
                };
            }
            _ => {
                let mut o2 = out.try_clone().expect("clone");
                let res = sh.mock.handle(&req.args, &mut |mut p| {
                    p["event"] = json!("progress");
                    p["id"] = json!(id);
                    send(&mut o2, &p);
                });
                match res {
                    Ok(v) => send(&mut out, &json!({"id": id, "ok": true, "result": v})),
                    Err((code, msg)) => send(&mut out, &json!({"id": id, "ok": false, "error": msg, "code": code})),
                };
            }
        }
    }
    if let Some(stop) = input {
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// `firmware install`, with the checks and texts of the daemon in short. The others can use `shared` meanwhile.
fn install(shared: &Mutex<Shared>, args: &[String], id: u64, out: &mut UnixStream) -> Result<Value, Fail> {
    let word = |at: usize| args[0].get(2 * at..2 * at + 4).and_then(|h| u16::from_str_radix(h, 16).ok());
    let (Some(to), Some(pid)) = (word(0).map(u16::swap_bytes), word(12).map(u16::swap_bytes)) else {
        return Err(bad("no firmware file"));
    };
    let dongle = pid == 0x6013;
    let (it, n) = if dongle { ("dongle", 1) } else { ("controller", 0) };
    let to = format!("{}.{:02}", to / 100, to % 100);
    let flag = |f: &str| args.iter().any(|a| a == f);
    let functions: Vec<String> = args.windows(2).filter(|a| a[0] == "--with").map(|a| a[1].clone()).collect();
    let with = !functions.is_empty();
    let mock = || shared.lock().unwrap();
    let step = Duration::from_millis(mock().mock.pause);
    let from = mock().mock.versions[n].clone();
    let mut report = |mut p: Value| {
        (p["event"], p["id"]) = (json!("progress"), json!(id));
        let there = send(out, &p);
        let mut sh = mock();
        if !there && sh.mock.update == Update::Running {
            sh.mock.update = Update::Cancelled;
        }
        drop(sh);
        std::thread::sleep(step);
    };

    let mut checks =
        vec![json!({"check": "file", "ok": true, "text": format!("8BitDo's original firmware {to} for the {it}")})];
    let mut check = |check: &str, ok: bool, text: String| checks.push(json!({"check": check, "ok": ok, "text": text}));
    let gone = mock().mock.gone;
    let cable = mock().mock.cable;
    if !dongle && (gone || !cable) {
        let text = "no controller found: connect exactly one with a USB cable; over the dongle it is never updated";
        check("device", false, text.into());
    } else {
        if dongle {
            check("controller off", gone, "a controller is connected to the dongle: switch it off".into());
        }
        for done in 1..=4 {
            report(json!({"phase": "check", "done": done * 25, "total": 100}));
        }
        let original = dongle || mock().mock.compared != "modified";
        let text = format!("the installed firmware ({from}) is not a known original of 8BitDo");
        check("installed firmware", original || flag("--allow-modified"), text);
        if with && from != to {
            check("extra functions", false, "they need the installed firmware 1.10".into());
        }
        let other = {
            let m = &mock().mock;
            m.compared != if with { "extended" } else { "original" }
                || m.functions != functions
                || !m.older().is_empty()
        };
        check(
            "version",
            to > from || to == from && other || flag("--allow-same-or-older"),
            format!("{to} is not newer than the installed {from}"),
        );
    }
    let failed: Vec<&str> = checks.iter().filter(|c| c["ok"] == false).filter_map(|c| c["text"].as_str()).collect();
    let ends =
        |state: &str, text: String| Ok(json!({"state": state, "target": it, "from": from, "to": to, "text": text}));
    if !flag("--confirm") {
        let (ready, text) = (failed.is_empty(), "not possible; nothing was changed");
        return Ok(json!({"state": "checked", "ready": ready, "checks": checks, "text": text}));
    }
    if !failed.is_empty() {
        return Err(("update_refused", failed.join(". ")));
    }

    let keeps = if dongle || mock().mock.compared != "modified" {
        "keeps its old firmware"
    } else {
        "keeps the firmware that it had, which is not a known original. If an installation has damaged it, do not switch it \
         off and install the file again"
    };
    for (phase, steps) in [("transfer", 20), ("verify", 5)] {
        for done in 1..=steps {
            report(json!({"phase": phase, "done": done * 100 / steps, "total": 100}));
            if mock().mock.update == Update::Cancelled {
                return ends("cancelled", format!("cancelled; the {it} {keeps}"));
            }
            if mock().mock.gone != dongle {
                let why = if dongle { "a controller was switched on" } else { "the connection broke (No such device)" };
                let text = format!(
                    "nothing was installed: {why}; the {it} {keeps}. Connect it again and start over; the parts that \
                     are done are skipped"
                );
                return ends("stopped", text);
            }
        }
    }
    let state = {
        let mut sh = mock();
        sh.mock.update = Update::Installing;
        sh.mock.installs += 1;
        if rings::is_ours(sh.mock.led) {
            sh.mock.led = sh.mock.led_before;
        }
        std::mem::replace(&mut sh.mock.update_ends, "installed".into())
    };
    for _ in 0..5 {
        report(json!({"stage": "installing"}));
    }
    if state == "die" {
        std::process::exit(0);
    }
    // The device restarts, and stays away if it did not come back.
    let quick = state == "quick";
    let state = if quick { "installed".to_owned() } else { state };
    mock().mock.gone = !quick;
    for _ in 0..10 {
        report(json!({"stage": "restarting"}));
    }
    mock().mock.gone = dongle || matches!(state.as_str(), "unknown" | "bootloader");
    if state.starts_with("installed") {
        for done in 1..=4 {
            report(json!({"phase": "compare", "done": done * 25, "total": 100}));
        }
        let mut sh = mock();
        sh.mock.versions[n].clone_from(&to);
        if !dongle {
            sh.mock.compared = if with { "extended" } else { "original" }.into();
            (sh.mock.functions, sh.mock.release) = (functions, modules::RELEASE);
        }
    }
    if state == "damaged" {
        mock().mock.compared = "modified".into();
    }
    let text = match state.as_str() {
        "installed" if dongle => format!("firmware {to} is installed and was read back completely"),
        "installed" => format!(
            "firmware {to} is installed and was read back completely. Try both sticks, the triggers and the lights: their \
             chip cannot be compared"
        ),
        "bootloader" => format!(
            "the controller stays in its bootloader and does not work at the moment. The update may still wait \
                         in it, and is installed when it leaves the bootloader. Do this: unplug the cable (that alone does \
                         not end it), hold Home for about 12 seconds, let go, and connect it again without pressing LB or \
                         RB. Then leave it alone for a minute, and compare its firmware with the original (page Firmware in \
                         the app, or 8bitdo4linux firmware --compare). {RESCUE}"
        ),
        "unknown" => format!(
            "the controller did not come back within 60 seconds. It may still be installing: leave it alone for two minutes. \
             Then restart it: unplug the cable, hold Home until it is off, and connect it again, and compare its firmware \
             with the original (page Firmware in the app, or 8bitdo4linux firmware --compare). {RESCUE}"
        ),
        "damaged" => format!(
            "the {it} runs, but its firmware is neither the old nor the new one: do not switch it off, and install the \
             file again now (on the command line with --allow-modified and --allow-same-or-older)"
        ),
        other => format!("the update ended as {other}"),
    };
    ends(&state, text)
}

/// Serves on `listener` forever (own threads).
pub fn run(listener: UnixListener) {
    let shared = Arc::new(Mutex::new(Shared { watchers: Vec::new(), started: Instant::now(), mock: Mock::new() }));
    let bg = shared.clone();
    let switch_every = std::env::var("MOCK_SWITCH_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&s| s > 0)
        .map(Duration::from_secs);
    std::thread::spawn(move || {
        let mut last = Value::Null;
        let mut switched = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let mut sh = bg.lock().unwrap();
            sh.mock.tick();
            if let Some(every) = switch_every
                && !sh.watchers.is_empty()
                && switched.elapsed() >= every
            {
                switched = Instant::now();
                sh.mock.press_profile_button();
            }
            let st = state(&sh);
            if st == last {
                continue;
            }
            last = st.clone();
            sh.watchers.retain_mut(|w| send(w, &json!({"event": "state", "state": st})));
        }
    });
    for stream in listener.incoming().flatten() {
        let sh = shared.clone();
        std::thread::spawn(move || serve(stream, sh));
    }
}

fn main() {
    let path = std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap_or_else(|_| {
        eprintln!("set EIGHTBITDO4LINUX_SOCKET to a writable socket path");
        std::process::exit(2);
    });
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind");
    eprintln!("mock daemon listening on {path}");
    run(listener);
}
