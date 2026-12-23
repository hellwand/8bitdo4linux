//! Profiles outside the controller: with the steps of their macros, which its configuration does not
//! have. How to read them from it and write them back with the commands of docs/socket-protocol.md. No
//! I/O: the command line and the app send the commands, each in its own way.

use crate::commands::MACRO_BLOCK;
use crate::macros::{MAX_STEPS, MacroFile, MacroStep, MacroUpload};
use crate::profile::{GamepadMode, MACROS_PER_SLOT, MacroBindings, MacroRecord, Marker, Name, SLOT_COUNT, Slot};
use serde::Deserialize;
use serde_json::{Value, json};

/// The `args` of a request to the daemon.
pub type Args = Vec<String>;

/// The steps of a profile's macros by their place in it, empty where there is none.
pub type Steps = [Vec<MacroStep>; MACROS_PER_SLOT];

/// A copy of `src` for another slot: everything but the macro bindings (their step data lives in
/// flash blocks per slot and is not copied by `profile set`).
pub fn copy_without_macros(src: &Slot) -> Slot {
    let mut s = src.clone();
    s.macros.total_cnt = 0;
    s.macros.records.fill(MacroRecord::UNUSED);
    s
}

/// Puts a macro into a profile that is not on the controller: its record and its steps.
pub fn add_macro(slot: &mut Slot, steps: &mut Steps, up: &MacroUpload) -> Result<(), String> {
    let (i, n) = (usize::from(up.index), up.file.steps.len());
    if i >= MACROS_PER_SLOT || n == 0 || n > MAX_STEPS {
        return Err(format!("macro {i} with {n} steps"));
    }
    let name = Name::new(&up.name).map_err(|e| e.to_string())?;
    if !slot.macros.marker.is_enabled() {
        slot.macros.records.fill(MacroRecord::UNUSED);
        slot.macros.marker = Marker::ENABLED;
    }
    slot.macros.records[i] = MacroRecord {
        name,
        max_steps: n as u16,
        offset: (i * MACRO_BLOCK) as u16,
        key_map: up.trigger,
        cycles_num: up.file.cycles,
        interval_ms: up.file.interval_ms,
        ..MacroRecord::UNUSED
    };
    slot.macros.tidy();
    steps[i].clone_from(&up.file.steps);
    Ok(())
}

/// The macros of a profile, to be written into slot `to` of the controller.
pub fn uploads(slot: &Slot, steps: &Steps, to: usize) -> Vec<MacroUpload> {
    let used = slot.macros.used().into_iter().filter(|(i, _)| !steps[*i].is_empty());
    used.map(|(i, r)| MacroUpload {
        slot: to as u8,
        index: i as u8,
        name: r.name.text().unwrap_or_default(),
        trigger: r.key_map,
        file: MacroFile { cycles: r.cycles_num, interval_ms: r.interval_ms, steps: steps[i].clone() },
    })
    .collect()
}

/// The profile with a record that nothing can start in the place of each macro, or without them.
fn before_macros(slot: &Slot, steps: &Steps, macros: bool) -> Slot {
    let mut s = copy_without_macros(slot);
    s.marker = Marker::ENABLED;
    for (i, r) in slot.macros.used().into_iter().filter(|(i, _)| macros && !steps[*i].is_empty()) {
        s.macros.records[i] = r.hidden();
    }
    s.macros.tidy();
    s
}

pub(crate) fn args<const N: usize>(a: [&str; N]) -> Args {
    a.map(str::to_owned).to_vec()
}

fn profile_set(to: usize, slot: &Slot) -> Args {
    args(["profile", "set", &to.to_string(), &serde_json::to_string(slot).expect("Slot serialises")])
}

/// The commands that put a profile into a slot of the controller, if wanted with its macros.
///
/// The profile is written first, with a record that nothing can start in the place of each macro: if a
/// later command fails, the missing macros show as incomplete.
pub fn put_commands(slot: &Slot, steps: &Steps, to: usize, macros: bool) -> Vec<Args> {
    let mut cmds = vec![profile_set(to, &before_macros(slot, steps, macros))];
    if macros {
        let json = |u: &MacroUpload| serde_json::to_string(u).expect("MacroUpload serialises");
        cmds.extend(uploads(slot, steps, to).iter().map(|u| args(["macro", "upload", &json(u)])));
    }
    cmds
}

/// The same, but the slot counts as empty until everything except the macros is in it. The marker of a
/// slot goes out before the rest of it, so that also a write that breaks off leaves no profile that is
/// a mixture of two.
pub(crate) fn replace_commands(slot: &Slot, steps: &Steps, to: usize, macros: bool) -> Vec<Args> {
    let empty = Slot { marker: Marker::DELETED, ..before_macros(slot, steps, macros) };
    [vec![profile_set(to, &empty)], put_commands(slot, steps, to, macros)].concat()
}

/// A profile as it was read from the controller.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub slot: Slot,
    pub steps: Steps,
    /// Names of its macros that are not in `slot`: with the switch at BT all of them are out of reach, and
    /// one whose saving broke off has no steps.
    pub missing: Vec<String>,
}

/// What the controller holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Contents {
    pub mode: GamepadMode,
    pub active: Option<usize>,
    /// `None`: an empty slot, or one that was not asked for.
    pub slots: [Option<Kept>; SLOT_COUNT],
}

/// Whether a macro of any profile on the controller repeats without end. `all`: the reply to `profile get
/// all`. It has the records of the macros also with the switch at BT, where [`Contents`] has none.
pub fn any_endless(all: &Value) -> bool {
    let endless = |s: &Value| {
        Marker::deserialize(&s["marker"]).is_ok_and(Marker::is_enabled)
            && MacroBindings::deserialize(&s["macros"]).is_ok_and(|m| m.any_endless())
    };
    all["slots"].as_array().is_some_and(|slots| slots.iter().any(endless))
}

/// Reads profiles with the steps of their macros: start with the reply to `profile get all`, send
/// [`Reading::commands`], finish with the replies to them.
pub struct Reading {
    contents: Contents,
    rev: Option<u64>,
    /// Slot, place and record of the macros whose steps are to be read.
    wanted: Vec<(usize, usize, MacroRecord)>,
}

impl Reading {
    /// `only`: the one slot to read, else all.
    pub fn start(all: &Value, only: Option<usize>) -> Result<Reading, String> {
        let bad = |e: serde_json::Error| format!("unexpected profile: {e}");
        let mode = GamepadMode::deserialize(&all["gamepad_mode"]).map_err(bad)?;
        let found = all["slots"].as_array().ok_or("reply to profile get all has no slots")?;
        let (mut slots, mut wanted) = ([const { None }; SLOT_COUNT], Vec::new());
        for (n, v) in found.iter().enumerate().take(SLOT_COUNT).filter(|(n, _)| only.is_none_or(|o| o == *n)) {
            // The bytes of an empty slot can be anything (0xFF on a new controller).
            if !Marker::deserialize(&v["marker"]).is_ok_and(Marker::is_enabled) {
                continue;
            }
            let mut v = v.clone();
            // Never written (0xFF) they are no numbers, which JSON does not have. Switched off they do not matter.
            if !Marker::deserialize(&v["rumble"]["marker"]).is_ok_and(Marker::is_enabled) {
                for level in ["/rumble/left", "/rumble/right"] {
                    if let Some(level) = v.pointer_mut(level).filter(|l| l.is_null()) {
                        *level = json!(0.0);
                    }
                }
            }
            let slot = Slot::deserialize(&v).map_err(|e| {
                let name = v["name"].as_str().unwrap_or_default();
                format!("The profile {name:?} cannot be read. Delete it or write it again first. ({e})")
            })?;
            let mut missing = Vec::new();
            for (i, r) in slot.macros.used().into_iter().chain(slot.macros.incomplete()) {
                if mode == GamepadMode::Windows && r.is_used() && usize::from(r.max_steps) <= MAX_STEPS {
                    wanted.push((n, i, *r));
                } else {
                    let name = r.name.text().filter(|t| !t.is_empty());
                    missing.push(name.unwrap_or_else(|| format!("Macro {}", i + 1)));
                }
            }
            slots[n] = Some(Kept { slot: copy_without_macros(&slot), steps: Steps::default(), missing });
        }
        let active = all["cur_slot"].as_u64().map(|n| n as usize).filter(|n| *n < SLOT_COUNT);
        Ok(Reading { contents: Contents { mode, active, slots }, rev: all["rev"].as_u64(), wanted })
    }

    /// One per macro.
    pub fn commands(&self) -> Vec<Args> {
        self.wanted.iter().map(|(n, i, _)| args(["macro", "read", &n.to_string(), &i.to_string()])).collect()
    }

    pub fn finish(self, replies: &[Value]) -> Result<Contents, String> {
        let mut c = self.contents;
        if replies.len() < self.wanted.len() {
            return Err("Not all macros were read.".to_owned());
        }
        for ((n, i, r), v) in self.wanted.into_iter().zip(replies) {
            // The steps must belong to the profile that was read before.
            if v["rev"].as_u64() != self.rev {
                return Err("The controller has changed meanwhile. Try again.".to_owned());
            }
            let steps = Vec::deserialize(&v["steps"]).map_err(|e| format!("unexpected macro steps: {e}"))?;
            let file = MacroFile { cycles: r.cycles_num, interval_ms: r.interval_ms, steps };
            let name = r.name.text().unwrap_or_default();
            let up = MacroUpload { slot: 0, index: i as u8, name, trigger: r.key_map, file };
            let p = c.slots[n].as_mut().expect("a macro of a profile");
            add_macro(&mut p.slot, &mut p.steps, &up)?;
        }
        Ok(c)
    }
}
