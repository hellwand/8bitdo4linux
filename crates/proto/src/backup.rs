//! A backup of the whole controller as one file, and the plan to restore it (docs/backup-file.md).
//! No I/O.
//!
//! In the file: the three slots, each like a profile file of the app (settings, and the macros with
//! their steps as `macro upload` takes them), which one is active, and the LED effect. Not in it:
//! pairings, calibration, serial numbers and addresses.

use crate::VERSION;
use crate::kept::{self, Args, Contents, Kept, Steps, add_macro, args, copy_without_macros};
use crate::macros::MacroUpload;
use crate::profile::{GamepadMode, LedEffect, Marker, MarkerState, Name, SLOT_COUNT, Slot};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use std::io::Read;
use std::time::{SystemTime, UNIX_EPOCH};

/// Marks the file (`"format"`).
pub const FORMAT: &str = "8bitdo4linux-backup";
/// Raised when an older version could not restore the file correctly.
pub const FORMAT_VERSION: u64 = 1;
/// Longer files are refused unread. The longest backup, twelve macros of 200 steps, has about 500 KB.
pub const MAX_LEN: usize = 2 << 20;

/// The controller has separate profiles for each position of its switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Store {
    /// Also with the cable.
    #[serde(rename = "2.4 GHz")]
    Radio,
    Bluetooth,
}

impl Store {
    pub fn text(self) -> &'static str {
        match self {
            Store::Radio => "2.4 GHz",
            Store::Bluetooth => "Bluetooth",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Backup {
    /// When it was made, as text.
    pub saved: String,
    /// The version of 8bitdo4linux that made it.
    pub tool: String,
    pub model: String,
    pub firmware: Option<String>,
    pub store: Store,
    pub active: Option<usize>,
    /// `Other` only if it was read from a controller: a ring light that is on. It is not in the file, but restoring any
    /// effect has to switch it off.
    pub led: LedEffect,
    pub slots: [Option<Kept>; SLOT_COUNT],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(rename = "format")]
    _format: String,
    #[serde(rename = "version")]
    _version: u64,
    saved: String,
    tool: String,
    controller: Controller,
    /// Has to be there, also if it is `null`.
    #[serde(deserialize_with = "Option::deserialize")]
    active: Option<usize>,
    led: LedEffect,
    slots: [Option<FileSlot>; SLOT_COUNT],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Controller {
    model: String,
    #[serde(deserialize_with = "Option::deserialize")]
    firmware: Option<String>,
    store: Store,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSlot {
    profile: Slot,
    #[serde(deserialize_with = "at_most_four")]
    macros: Vec<MacroUpload>,
    #[serde(deserialize_with = "at_most_four")]
    missing_macros: Vec<String>,
}

fn at_most_four<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    let v = Vec::deserialize(d)?;
    if v.len() > crate::profile::MACROS_PER_SLOT {
        return Err(serde::de::Error::custom("a profile has at most four macros"));
    }
    Ok(v)
}

/// Profiles as text: `"GTA"`. `{:?}` also keeps control characters away from a terminal.
pub fn quoted(slot: &Slot) -> String {
    slot.name.text().filter(|n| !n.trim().is_empty()).map_or_else(|| "without a name".to_owned(), |n| format!("{n:?}"))
}

/// Refuses values that no controller or app writes. A record that is switched off can hold anything.
fn check(k: &Kept) -> Result<(), String> {
    let s = &k.slot;
    let bad = |what: &str| Err(format!("The profile {} has {what}.", quoted(s)));
    let markers = [
        s.rumble.marker,
        s.sticks.marker,
        s.triggers.marker,
        s.special.marker,
        s.map.marker,
        s.macros.marker,
        s.x_rumble.marker,
        s.motion.marker,
        s.dynamic.marker,
        s.hotwheel.marker,
        s.single.marker,
    ];
    if s.marker != Marker::ENABLED || markers.iter().any(|m| matches!(m.state(), MarkerState::Other(_))) {
        return bad("an unknown marker");
    }
    if s.rumble.marker.is_enabled() && ![s.rumble.left, s.rumble.right].iter().all(|v| (0.0..=1.0).contains(v)) {
        return bad("a vibration level that is not between 0 and 1");
    }
    let (st, tr, mo, xr) = (&s.sticks, &s.triggers, &s.motion, &s.x_rumble);
    if st.marker.is_enabled()
        && (st.left_start > st.left_end || st.right_start > st.right_end || st.left_end.max(st.right_end) > 128)
    {
        return bad("a stick range outside 0 to 128, or one that ends before it starts");
    }
    if tr.marker.is_enabled() && (tr.lt_start > tr.lt_end || tr.rt_start > tr.rt_end) {
        return bad("a trigger range that ends before it starts");
    }
    if xr.marker.is_enabled()
        && (xr.left_start > xr.left_end || xr.right_start > xr.right_end || xr.left_end.max(xr.right_end) > 100)
    {
        return bad("a vibration range outside 0 to 100, or one that ends before it starts");
    }
    if mo.marker.is_enabled() && (!(1..=10).contains(&mo.sensitivity) || mo.dead_zone > 100) {
        return bad("a motion sensitivity outside 1 to 10, or a dead zone above 100");
    }
    if s.hotwheel.marker.is_enabled() && !(1..=15).contains(&s.hotwheel.speed) {
        return bad("a lighting speed outside 1 to 15");
    }
    let colours = [s.dynamic.colour, s.dynamic.background, s.hotwheel.colour, s.hotwheel.background];
    let records = [s.dynamic.marker, s.dynamic.marker, s.hotwheel.marker, s.hotwheel.marker];
    let used = colours.iter().zip(records).chain(s.single.colours.iter().map(|c| (c, s.single.marker)));
    if used.into_iter().any(|(c, m)| m.is_enabled() && c.0 > 0xFF_FFFF) {
        return bad("a color that is none");
    }
    // One button starts a macro, or none.
    if s.macros.used().iter().any(|(_, r)| r.key_map.raw().count_ones() > 1) {
        return bad("a macro with an unknown start button");
    }
    Ok(())
}

/// The path of a field that only one of the two has. The values do not matter: 0.4 is not written as it is read.
fn odd_field(a: &Value, b: &Value) -> Option<String> {
    let inside = |k: &dyn std::fmt::Display, a, b| odd_field(a, b).map(|f| format!("{k}.{f}"));
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            let only = a.keys().find(|k| !b.contains_key(*k)).or_else(|| b.keys().find(|k| !a.contains_key(*k)));
            only.cloned().or_else(|| a.iter().find_map(|(k, v)| inside(k, v, &b[k])))
        }
        (Value::Array(a), Value::Array(b)) => a.iter().zip(b).enumerate().find_map(|(i, (a, b))| inside(&i, a, b)),
        _ => None,
    }
}

impl FileSlot {
    fn read(self) -> Result<Kept, String> {
        let slot = copy_without_macros(&self.profile);
        // A record without its steps would play whatever the controller has in its place.
        if slot != self.profile {
            return Err(format!("The profile {} names macros without their steps.", quoted(&slot)));
        }
        if self.missing_macros.iter().any(|m| Name::new(m).is_err()) {
            return Err("This backup is damaged: the name of a missing macro is too long.".to_owned());
        }
        let mut k = Kept { slot, steps: Steps::default(), missing: self.missing_macros };
        for m in &self.macros {
            let bad = |e: String| format!("A macro of the profile {} cannot be used: {e}.", quoted(&self.profile));
            if k.steps.get(usize::from(m.index)).is_some_and(|s| !s.is_empty()) {
                return Err(bad("there are two in the same place".to_owned()));
            }
            add_macro(&mut k.slot, &mut k.steps, m).map_err(bad)?;
        }
        check(&k)?;
        Ok(k)
    }
}

impl Backup {
    /// `led`: the reply to `settings led get`; `model` and `firmware`: from the state of the daemon.
    pub fn new(
        c: Contents,
        led: &Value,
        model: &str,
        firmware: Option<&str>,
        now: SystemTime,
    ) -> Result<Backup, String> {
        let store = match c.mode {
            GamepadMode::Windows => Store::Radio,
            GamepadMode::Android => Store::Bluetooth,
            other => return Err(format!("The controller does not say where its profiles belong ({other:?}).")),
        };
        let led = LedEffect::deserialize(&led["effect"]).map_err(|e| format!("unexpected LED effect: {e}"))?;
        Ok(Backup {
            saved: utc(now),
            tool: VERSION.to_owned(),
            model: model.to_owned(),
            firmware: firmware.map(str::to_owned),
            store,
            active: c.active.filter(|n| c.slots[*n].is_some()),
            led,
            slots: c.slots,
        })
    }

    /// Refuses what [`Backup::parse`] would. To be called before a new backup is saved: one that cannot be
    /// restored is worse than none.
    pub fn check(&self) -> Result<(), String> {
        self.slots.iter().flatten().try_for_each(check)
    }

    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(&self.to_json()).unwrap_or_default() + "\n"
    }

    fn to_json(&self) -> Value {
        let slot = |k: &Kept| {
            json!({
                "profile": copy_without_macros(&k.slot),
                "macros": kept::uploads(&k.slot, &k.steps, 0),
                "missing_macros": k.missing,
            })
        };
        json!({
            "format": FORMAT,
            "version": FORMAT_VERSION,
            "saved": self.saved,
            "tool": self.tool,
            "controller": {"model": self.model, "firmware": self.firmware, "store": self.store},
            "active": self.active,
            // How the controller shows it without the extra function for it.
            "led": if matches!(self.led, LedEffect::Other(_)) { LedEffect::Off } else { self.led },
            "slots": self.slots.each_ref().map(|s| s.as_ref().map(slot)),
        })
    }

    /// Reads and checks all of a file.
    pub fn read(from: impl Read) -> Result<Backup, String> {
        let mut bytes = Vec::new();
        from.take(MAX_LEN as u64 + 1).read_to_end(&mut bytes).map_err(|e| format!("The file cannot be read: {e}"))?;
        Backup::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<Backup, String> {
        if bytes.len() > MAX_LEN {
            return Err("This file is too large for a backup.".to_owned());
        }
        let damaged = |e: serde_json::Error| format!("This backup is damaged or incomplete: {e}");
        let v: Value =
            serde_json::from_slice(bytes).map_err(|e| format!("This is no backup, or it is damaged: {e}"))?;
        if v["format"] != FORMAT {
            return Err("This file is no backup of a controller.".to_owned());
        }
        match v["version"].as_u64() {
            Some(FORMAT_VERSION) => {}
            Some(n) if n > FORMAT_VERSION => {
                return Err("This backup was made by a newer version of 8bitdo4linux. Update it first.".to_owned());
            }
            _ => return Err("This backup is damaged: it has no valid version.".to_owned()),
        }
        let f = File::deserialize(&v).map_err(damaged)?;
        let texts = [Some(&f.saved), Some(&f.tool), Some(&f.controller.model), f.controller.firmware.as_ref()];
        if texts.into_iter().flatten().any(|t| t.chars().count() > 100 || t.contains(char::is_control)) {
            return Err("This backup is damaged: its date, version or model is no plain text.".to_owned());
        }
        let mut slots = [const { None }; SLOT_COUNT];
        for (to, from) in slots.iter_mut().zip(f.slots) {
            *to = from.map(FileSlot::read).transpose()?;
        }
        if f.active.is_some_and(|n| slots.get(n).is_none_or(Option::is_none)) {
            return Err("This backup is damaged: the active profile is not in it.".to_owned());
        }
        if matches!(f.led, LedEffect::Other(_)) {
            return Err("This backup is damaged: unknown lighting effect.".to_owned());
        }
        let b = Backup {
            saved: f.saved,
            tool: f.tool,
            model: f.controller.model,
            firmware: f.controller.firmware,
            store: f.controller.store,
            active: f.active,
            led: f.led,
            slots,
        };
        // Records of a profile are read tolerantly, but here a misspelled field would be a setting that gets lost.
        match odd_field(&v, &b.to_json()) {
            Some(f) => Err(format!("This backup is damaged: the field {f:?} is missing or unknown.")),
            None => Ok(b),
        }
    }

    /// The macros that are not in it, with the number of their slot.
    pub fn missing(&self) -> Vec<(usize, &str)> {
        let all = self.slots.iter().enumerate().flat_map(|(n, s)| s.iter().map(move |k| (n, k)));
        all.flat_map(|(n, k)| k.missing.iter().map(move |m| (n, m.as_str()))).collect()
    }
}

/// How far a restore got.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Slots that hold what is in the backup now. Those that did already are in none of the lists.
    pub done: Vec<usize>,
    /// Slots whose first command failed: as before, or empty.
    pub unsure: Vec<usize>,
    /// Slots that were begun: empty, or with macros that are shown as incomplete.
    pub broken: Vec<usize>,
    /// Slots that still hold what they did.
    pub untouched: Vec<usize>,
    /// Everything, also the active profile and the LED effect.
    pub complete: bool,
}

/// What it takes to restore a backup.
#[derive(Debug, Clone, PartialEq)]
pub struct Restore {
    /// Does the slot get something else than it holds?
    pub changed: [bool; SLOT_COUNT],
    /// Macros of the backed up profiles that will not be there, by slot: they are not in the file, or the
    /// switch of the controller is at BT.
    pub left_out: [Vec<String>; SLOT_COUNT],
    /// Macros on the controller that go away for good, by slot: at BT they cannot be copied before. (An
    /// incomplete one has no steps to lose.)
    pub lost: [Vec<String>; SLOT_COUNT],
    /// The slot each command is for.
    of: Vec<Option<usize>>,
    commands: Vec<Args>,
}

impl Restore {
    /// How many macros will not be there. To be said at the end too: a restore is complete without them.
    pub fn left_out_count(&self) -> usize {
        self.left_out.iter().map(Vec::len).sum()
    }

    /// `now`: what the controller holds.
    pub fn new(now: &Backup, file: &Backup) -> Result<Restore, String> {
        if now.model != file.model {
            return Err("This backup is of another model of controller.".to_owned());
        }
        let macros = now.store == Store::Radio;
        let (mut changed, mut left_out) = ([false; SLOT_COUNT], [const { Vec::new() }; SLOT_COUNT]);
        let mut lost = left_out.clone();
        let mut steps: Vec<(Option<usize>, Args)> = Vec::new();
        for (n, (old, new)) in now.slots.iter().zip(&file.slots).enumerate() {
            let cmds = match new {
                None => vec![args(["profile", "delete", &n.to_string()])],
                Some(k) => {
                    left_out[n].clone_from(&k.missing);
                    if !macros {
                        left_out[n].extend(k.slot.macros.used().iter().map(|(_, r)| r.name.text().unwrap_or_default()));
                    }
                    kept::replace_commands(&k.slot, &k.steps, n, macros)
                }
            };
            changed[n] = match (old, new) {
                (None, None) => false,
                (Some(old), Some(new)) => !holds(old, new, macros),
                _ => true,
            };
            if !changed[n] && !macros {
                // What the slot keeps is not left out. With the switch at 2.4G a missing one has no steps there either.
                let kept = old.as_ref().map_or(&[][..], |k| &k.missing);
                left_out[n].retain(|m| !kept.contains(m));
            }
            if changed[n] {
                if let Some(old) = old.as_ref().filter(|_| !macros) {
                    lost[n].clone_from(&old.missing);
                }
                steps.extend(cmds.into_iter().map(|c| (Some(n), c)));
            }
        }
        if changed.contains(&true) {
            // No profile is used while it is written. A macro that is playing only stands still meanwhile, and
            // goes on in what was written: see `kept::any_endless`.
            steps.insert(0, (None, args(["profile", "activate", "none"])));
        }
        if now.led != file.led {
            let effect = match file.led {
                LedEffect::Dynamic => "dynamic",
                LedEffect::Hotwheel => "hotwheel",
                LedEffect::Custom => "custom",
                LedEffect::Off | LedEffect::Other(_) => "off",
            };
            steps.push((None, args(["settings", "led", effect])));
        }
        // Always: it also saves what the controller only holds until it is switched off.
        let active = file.active.map_or_else(|| "none".to_owned(), |n| n.to_string());
        steps.push((None, args(["profile", "activate", &active, "--persist"])));
        let (of, commands) = steps.into_iter().unzip();
        Ok(Restore { changed, left_out, lost, of, commands })
    }

    /// To be sent in this order, until one fails.
    pub fn commands(&self) -> &[Args] {
        &self.commands
    }

    /// `replies`: to the commands that were sent, `None` for a failed one.
    pub fn outcome(&self, replies: &[Option<&Value>]) -> Outcome {
        let good = |r: &Option<&Value>| r.is_some_and(|v| v["verified"] != false);
        let mut o =
            Outcome { complete: replies.len() == self.of.len() && replies.iter().all(good), ..Outcome::default() };
        for n in (0..SLOT_COUNT).filter(|n| self.changed[*n]) {
            let own = || (0..self.of.len()).filter(|i| self.of[*i] == Some(n));
            let list = if own().all(|i| replies.get(i).is_some_and(good)) {
                &mut o.done
            } else if own().next().is_some_and(|i| replies.get(i) == Some(&None)) {
                &mut o.unsure
            } else if own().any(|i| i < replies.len()) {
                &mut o.broken
            } else {
                &mut o.untouched
            };
            list.push(n);
        }
        o
    }
}

/// Is `old`, on the controller, all that writing `new` could give?
fn holds(old: &Kept, new: &Kept, macros: bool) -> bool {
    let same = if macros {
        (&old.slot, &old.steps) == (&new.slot, &new.steps)
    } else {
        // Out of reach, but the names tell whether the slot has other macros than the profile.
        copy_without_macros(&old.slot) == copy_without_macros(&new.slot)
    };
    same && (old.missing.is_empty() || old.missing == new.missing)
}

/// `2026-12-23 18:05 UTC`
pub fn utc(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // Days to a date with years that start in March (H. Hinnant, "days_from_civil").
    let z = secs / 86400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = era * 400 + yoe + u64::from(month <= 2);
    format!("{year}-{month:02}-{day:02} {:02}:{:02} UTC", secs / 3600 % 24, secs / 60 % 60)
}
