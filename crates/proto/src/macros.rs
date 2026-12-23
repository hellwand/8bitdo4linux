//! Macro steps and the app's `.ini` macro file (no I/O).
//!
//! A macro is a list of 10-byte steps stored in its own 4 KiB flash block, separate from the
//! profile object; the profile only holds the binding (see [`crate::profile::MacroRecord`]).
//! Layout: `protocol-from-code.md` section 3. Labels: **[V]** verified, **[H]** hypothesis.

use crate::commands::{self, MACRO_BLOCK};
use crate::plan::Plan;
use crate::profile::{
    Config, GamepadMode, MACROS_PER_SLOT, MacroRecord, Marker, Name, NameTooLong, Output, SLOT_COUNT,
};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Steps per macro (app limit). [V]
pub const MAX_STEPS: usize = 200;
/// Size of one step on the wire.
pub const STEP_LEN: usize = 10;
/// Size of the `.ini` file: `u16 count, 2 pad, u32 cycles, u32 interval, 200 steps`. [V]
pub const INI_LEN: usize = 12 + MAX_STEPS * STEP_LEN;

/// One macro step. [V layout]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroStep {
    /// Duration in milliseconds.
    pub ms: u16,
    /// Pressed buttons: low 16 bits of the output masks (see [`Output`]).
    pub keys: u16,
    /// Analog trigger. The firmware (1.10, over the dongle) plays the high byte as RT and ignores
    /// the low byte; there is none for LT. The key bits of LT and RT press them fully [V, evdev].
    ///
    /// The vendor app writes LT to the high and RT to the low byte. [`MacroFile::parse_ini`] turns
    /// that into key bits, so that its files play as they were meant.
    pub trigger: u16,
    /// Left stick: low byte X, high byte Y, centre 0x7F7F.
    pub left_joy: u16,
    /// Right stick, same encoding.
    pub right_joy: u16,
}

const LT_KEY: u16 = Output::Lt.raw() as u16;
const RT_KEY: u16 = Output::Rt.raw() as u16;

impl MacroStep {
    /// A step of the vendor app's file, with the triggers as key bits.
    fn file_triggers_as_keys(mut self) -> MacroStep {
        self.keys |=
            if self.trigger >> 8 != 0 { LT_KEY } else { 0 } | if self.trigger & 0xFF != 0 { RT_KEY } else { 0 };
        self.trigger = 0;
        self
    }
    /// The opposite for a step from the controller, where the high byte is RT.
    fn played_trigger_as_key(mut self) -> MacroStep {
        self.keys |= if self.trigger >> 8 != 0 { RT_KEY } else { 0 };
        self.trigger = 0;
        self
    }
    fn read(b: &[u8]) -> MacroStep {
        let w = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        MacroStep { ms: w(0), keys: w(2), trigger: w(4), left_joy: w(6), right_joy: w(8) }
    }
    fn write(&self, out: &mut Vec<u8>) {
        for v in [self.ms, self.keys, self.trigger, self.left_joy, self.right_joy] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// A macro as stored in the app's `.ini` file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroFile {
    pub cycles: u32,
    pub interval_ms: u32,
    pub steps: Vec<MacroStep>,
}

/// The `.ini` data is malformed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacroError {
    /// Wrong file length (expected [`INI_LEN`]).
    BadLength(usize),
    /// Step count above [`MAX_STEPS`].
    TooManySteps(usize),
    /// Slot or macro index out of range.
    BadIndex,
    /// Not the 2.4 GHz bank (see `commands::macro_arg`).
    WrongBank,
    /// No step: nothing to upload.
    Empty,
    Name(NameTooLong),
}

impl fmt::Display for MacroError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MacroError::BadLength(n) => write!(f, "macro file must be {INI_LEN} bytes, got {n}"),
            MacroError::TooManySteps(n) => write!(f, "{n} steps, at most {MAX_STEPS}"),
            MacroError::BadIndex => write!(f, "slot must be 0..3 and macro index 0..4"),
            MacroError::WrongBank => write!(
                f,
                "macros can only be read and saved while the switch on the controller is at 2.4G, also with the \
                 cable: at BT, their place in the controller's memory also holds its Bluetooth pairings. Set the \
                 switch to 2.4G and try again"
            ),
            MacroError::Empty => write!(f, "macro has no steps"),
            MacroError::Name(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for MacroError {}

impl MacroFile {
    /// Parses the 2012-byte `.ini` format. [V]
    pub fn parse_ini(bytes: &[u8]) -> Result<MacroFile, MacroError> {
        if bytes.len() != INI_LEN {
            return Err(MacroError::BadLength(bytes.len()));
        }
        let count = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
        if count > MAX_STEPS {
            return Err(MacroError::TooManySteps(count));
        }
        Ok(MacroFile {
            cycles: u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes")),
            interval_ms: u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes")),
            steps: bytes[12..12 + count * STEP_LEN]
                .as_chunks::<STEP_LEN>()
                .0
                .iter()
                .map(|c| MacroStep::read(c).file_triggers_as_keys())
                .collect(),
        })
    }

    /// Serialises to the `.ini` format (unused steps zero).
    pub fn to_ini(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(INI_LEN);
        out.extend_from_slice(&(self.steps.len() as u16).to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&self.cycles.to_le_bytes());
        out.extend_from_slice(&self.interval_ms.to_le_bytes());
        for s in &self.steps {
            s.played_trigger_as_key().write(&mut out);
        }
        out.resize(INI_LEN, 0);
        out
    }

    /// Step data as sent to the device (10 bytes per step, not padded).
    pub fn wire_steps(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.steps.len() * STEP_LEN);
        for s in &self.steps {
            s.write(&mut out);
        }
        out
    }
}

/// Steps from device bytes (a `02 01` read, `max_steps` x 10 bytes).
pub fn steps_from_wire(bytes: &[u8]) -> Vec<MacroStep> {
    bytes.as_chunks::<STEP_LEN>().0.iter().map(|c| MacroStep::read(c)).collect()
}

/// What to upload: where, under which name, on which button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroUpload {
    /// Profile slot 0..3.
    pub slot: u8,
    /// Macro index within the slot 0..4 (selects the 4 KiB block).
    pub index: u8,
    /// At most 16 characters.
    pub name: String,
    /// Button that triggers the macro (allowed in the app: face buttons, D-pad, P1..P5, bumpers,
    /// triggers, stick clicks, Select, Start).
    pub trigger: Output,
    pub file: MacroFile,
}

/// The configuration without macro `index` of `slot`. Its steps stay in flash:
/// nothing reaches them any more, every upload erases them first, and a macro that is just playing
/// ends normally.
pub fn unbind(current: &Config, slot: u8, index: u8) -> Result<Config, MacroError> {
    let (s, j) = (usize::from(slot), usize::from(index));
    if s >= SLOT_COUNT || j >= MACROS_PER_SLOT {
        return Err(MacroError::BadIndex);
    }
    let mut config = current.clone();
    let b = &mut config.slots[s].macros;
    b.records[j] = MacroRecord::UNUSED;
    b.tidy();
    Ok(config)
}

/// Result of [`upload_plan`].
#[derive(Debug, Clone, PartialEq)]
pub struct MacroUploadPlan {
    /// 1. To be saved first: the profile with a record that nothing can start
    ///    ([`MacroRecord::is_incomplete`]) in place of the macro.
    pub hidden: Config,
    /// 2. Erase block, write steps (own `07 00`/`07 01` wrap [H]). Both go straight to flash.
    pub data: Plan,
    /// 3. To be saved once the steps were read back: the profile with the macro.
    pub config: Config,
}

/// The parts of an upload. The order matters: a record plays whatever is in its block, also when it is
/// erased, which is every button held for 65 s per step [V code]. So no record with a button may point at
/// a block that is not complete, neither in the working copy nor in flash, wherever the upload breaks off.
/// (The app saves the finished record first. [V code])
pub fn upload_plan(current: &Config, up: &MacroUpload) -> Result<MacroUploadPlan, MacroError> {
    let (slot, j) = (usize::from(up.slot), usize::from(up.index));
    if slot >= SLOT_COUNT || j >= MACROS_PER_SLOT {
        return Err(MacroError::BadIndex);
    }
    let n = up.file.steps.len();
    if n == 0 {
        return Err(MacroError::Empty);
    }
    if n > MAX_STEPS {
        return Err(MacroError::TooManySteps(n));
    }
    let name = Name::new(&up.name).map_err(MacroError::Name)?;

    let mut config = current.clone();
    let mode = config.gamepad_mode;
    let bindings = &mut config.slots[slot].macros;
    if !bindings.marker.is_enabled() {
        // Blank or deleted slot: the other records are 0xFF/garbage, start them cleared.
        bindings.records.fill(MacroRecord::UNUSED);
    }
    bindings.marker = Marker::ENABLED;
    let rec = &mut bindings.records[j];
    rec.name = name;
    rec.gamepad_mode = mode.raw() as u8;
    rec.special_flag = 0;
    rec.max_steps = n as u16;
    rec.offset = (j * MACRO_BLOCK) as u16;
    rec.key_map = up.trigger;
    rec.cycles_num = up.file.cycles;
    rec.interval_ms = up.file.interval_ms;
    let rec = *rec;
    bindings.tidy();

    let mut hidden = config.clone();
    let bindings = &mut hidden.slots[slot].macros;
    // 0 cycles (it repeats without end) would make this look like a cleared record.
    bindings.records[j] =
        MacroRecord { max_steps: 0, key_map: Output::Disabled, cycles_num: rec.cycles_num.max(1), ..rec };
    bindings.tidy();

    let mut steps = vec![commands::enter_config(), commands::macro_erase(mode, up.slot, up.index)?];
    steps.extend(commands::macro_write(mode, up.slot, up.index, &up.file.wire_steps())?);
    steps.push(commands::leave_config());
    Ok(MacroUploadPlan { hidden, data: Plan { kind: crate::plan::PlanKind::Macro, steps }, config })
}

/// Read plan for one macro (`02 01` chunks inside `07 00` / `07 01`).
pub fn read_plan(mode: GamepadMode, slot: u8, index: u8, max_steps: u16) -> Result<Plan, MacroError> {
    let mut steps = vec![commands::enter_config()];
    steps.extend(commands::macro_read(mode, slot, index, max_steps)?);
    steps.push(commands::leave_config());
    Ok(Plan { kind: crate::plan::PlanKind::Macro, steps })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(keys: u16, trigger: u16) -> MacroFile {
        let step = MacroStep { ms: 100, keys, trigger, left_joy: 0x7F7F, right_joy: 0x7F7F };
        MacroFile { cycles: 1, interval_ms: 0, steps: vec![step] }
    }

    /// Why: the vendor app writes LT as 0xFF00, which the controller plays as RT (measured). Its
    /// files must play the trigger their author recorded.
    #[test]
    fn triggers_of_vendor_files_become_the_key_bits_the_controller_plays() {
        for (vendor, keys) in [(0xFF00, 0x4000), (0x00FF, 0x8000), (0xFFFF, 0xC000), (0, 0)] {
            let mut ini = one(0, 0).to_ini();
            ini[16..18].copy_from_slice(&u16::to_le_bytes(vendor));
            assert_eq!(MacroFile::parse_ini(&ini).unwrap(), one(keys, 0), "{vendor:#x}");
        }
        // A macro from the controller with RT in the high byte still is RT after export and import.
        assert_eq!(MacroFile::parse_ini(&one(0, 0xFF00).to_ini()).unwrap(), one(0x8000, 0));
    }
}
