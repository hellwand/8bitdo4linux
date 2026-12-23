//! Transaction plans: the report sequences the vendor app sends, as pure data.
//!
//! The daemon executes a [`Plan`] step by step (send, wait for the ack, next). Plans mirror the
//! app's transactions: `07 00` ... `14`, `06 23 01`, `07 01` around writes, one partial write per
//! changed record (the 12 writer shapes of `protocol-from-code.md` 2.2), a full 36-chunk write
//! when something outside those records changed.

use crate::commands::{self, CHUNK, Request, UnknownBank};
use crate::profile::{
    BUTTON_COUNT, Button, ButtonMap, CRC_OFFSET, CUR_SLOT_OFFSET, Config, GamepadMode, MACRO_RECORD_LEN,
    MACROS_PER_SLOT, MacroBindings, OBJECT_LEN, RecordKind, SLOT_COUNT, slot_marker_offset,
};

/// What a plan does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanKind {
    /// Nothing to send: old and new are equal for everything the device stores.
    Empty,
    /// Read the whole object.
    Read,
    /// Partial writes of the changed records.
    Partial,
    /// Full 36-chunk write of all three slots.
    Full,
    /// Only a commit.
    Commit,
    /// Macro step upload/read (see [`crate::macros`]).
    Macro,
}

/// A sequence of requests to execute in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub kind: PlanKind,
    pub steps: Vec<Request>,
}

impl Plan {
    /// The same writes to the working copy only.
    pub fn without_commit(mut self) -> Plan {
        self.steps.retain(|r| !matches!(r.report[2], 0x14 | 0x06));
        self
    }
}

/// Plan to read the object: `07 00`, optional `14 <bank>`, 36 reads, `07 01`. Feed the replies of
/// the read steps to [`commands::ObjectReader`]. [V]
pub fn read_plan(bank: Option<GamepadMode>) -> Plan {
    let mut steps = vec![commands::enter_config()];
    steps.extend(bank.map(commands::select_platform_bank));
    steps.extend(commands::read_object());
    steps.push(commands::leave_config());
    Plan { kind: PlanKind::Read, steps }
}

/// `writes` and a commit to the store of `bank`. The app sends no `14` there and relies on the one from
/// its last read (see [`commands::commit`]).
fn wrap(kind: PlanKind, writes: Vec<Request>, bank: GamepadMode) -> Result<Plan, UnknownBank> {
    let mut steps = vec![commands::enter_config()];
    steps.extend(writes);
    steps.extend(commands::commit(bank)?);
    steps.push(commands::leave_config());
    Ok(Plan { kind, steps })
}

/// Commits the working copy as it is; `bank`: from its header.
pub fn commit_plan(bank: GamepadMode) -> Result<Plan, UnknownBank> {
    wrap(PlanKind::Commit, Vec::new(), bank)
}

/// Full write of `new` (all three slots): `07 00`, 36 x `01`, commit, `07 01`. The app also
/// reads the 20-byte header 5 times before; that read is not needed. [V]
pub fn full_write_plan(new: &Config) -> Result<Plan, UnknownBank> {
    wrap(PlanKind::Full, commands::write_object(&new.to_bytes()), new.gamepad_mode)
}

/// One contiguous range to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeWrite {
    pub offset: usize,
    pub len: usize,
}

/// Result of comparing two images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Diff {
    /// Nothing the device stores differs.
    Unchanged,
    /// Only these records differ.
    Partial(Vec<RangeWrite>),
    /// Something outside the partial writers differs (header mode, x-rumble, flags, unknown bytes).
    Full,
}

/// True for bytes the host does not drive: `crc_value` (12..16, the firmware does not check it)
/// and `cur_slot` (18..20, owned by the firmware).
fn ignored(i: usize) -> bool {
    (CRC_OFFSET..CRC_OFFSET + 4).contains(&i) || (CUR_SLOT_OFFSET..CUR_SLOT_OFFSET + 2).contains(&i)
}

/// Finds the minimal set of the app's partial writes that turns `old` into `new`.
pub fn diff(old: &[u8; OBJECT_LEN], new: &[u8; OBJECT_LEN]) -> Diff {
    let changed = |o: usize, l: usize| old[o..o + l] != new[o..o + l];
    let mut writes: Vec<RangeWrite> = Vec::new();
    let mut covered = [false; OBJECT_LEN];
    let mut add = |o: usize, l: usize, writes: &mut Vec<RangeWrite>| {
        covered[o..o + l].fill(true);
        writes.push(RangeWrite { offset: o, len: l });
    };

    for s in 0..SLOT_COUNT {
        // Rename: slot flag, name, crc (three writes, one commit).
        let (flag, name) = (slot_marker_offset(s), RecordKind::Name.offset(s));
        if changed(flag, 4) || changed(name, 32) {
            add(flag, 4, &mut writes);
            add(name, 32, &mut writes);
            add(CRC_OFFSET, 4, &mut writes);
        }
        for kind in [RecordKind::Rumble, RecordKind::Sticks, RecordKind::Triggers, RecordKind::Special] {
            let o = kind.offset(s);
            if changed(o, kind.size()) {
                add(o, kind.size(), &mut writes);
            }
        }
        for b in Button::ALL {
            let o = ButtonMap::entry_offset(s, b);
            if changed(o, 4) {
                add(o, 4, &mut writes);
            }
        }
        debug_assert_eq!(BUTTON_COUNT, 22);
        // Macro bindings: whole record, or only the names if nothing else changed.
        let mo = RecordKind::MacroFun.offset(s);
        let name_at = |j: usize| MacroBindings::name_offset(s, j);
        let other_changed = (mo..mo + RecordKind::MacroFun.size()).any(|i| {
            let in_name = (0..MACROS_PER_SLOT).any(|j| (name_at(j)..name_at(j) + 32).contains(&i));
            !in_name && old[i] != new[i]
        });
        if other_changed {
            add(mo, RecordKind::MacroFun.size(), &mut writes);
        } else {
            for j in 0..MACROS_PER_SLOT {
                if changed(name_at(j), 32) {
                    add(name_at(j), 32, &mut writes);
                }
            }
        }
        debug_assert_eq!(MACRO_RECORD_LEN, 52);
        for kind in [RecordKind::Motion, RecordKind::Dynamic, RecordKind::Hotwheel, RecordKind::Single] {
            let o = kind.offset(s);
            if changed(o, kind.size()) {
                add(o, kind.size(), &mut writes);
            }
        }
    }

    let uncovered = (0..OBJECT_LEN).any(|i| old[i] != new[i] && !covered[i] && !ignored(i));
    let any_change = (0..OBJECT_LEN).any(|i| old[i] != new[i] && !ignored(i));
    if uncovered {
        return Diff::Full;
    }
    if !any_change {
        return Diff::Unchanged;
    }
    let packets: usize = writes.iter().map(|w| w.len.div_ceil(CHUNK)).sum();
    if packets >= OBJECT_LEN.div_ceil(CHUNK) {
        return Diff::Full;
    }
    Diff::Partial(writes)
}

/// The app's transaction to turn `old` (as read from the device) into `new`: partial writes of
/// the changed records if possible, else a full write; empty if nothing differs. `crc_value` and
/// `cur_slot` differences are ignored (the firmware does not check the former and owns the latter).
pub fn write_plan(old: &Config, new: &Config) -> Result<Plan, UnknownBank> {
    let (o, n) = (old.to_bytes(), new.to_bytes());
    match diff(&o, &n) {
        Diff::Unchanged => Ok(Plan { kind: PlanKind::Empty, steps: Vec::new() }),
        Diff::Full => full_write_plan(new),
        Diff::Partial(writes) => {
            let reqs =
                writes.iter().flat_map(|w| commands::write_range(w.offset, &n[w.offset..w.offset + w.len])).collect();
            wrap(PlanKind::Partial, reqs, old.gamepad_mode)
        }
    }
}
