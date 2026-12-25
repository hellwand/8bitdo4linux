//! Intent tests: a fake controller (in-memory configuration object, built from the real device
//! images of crates/proto/tests/fixtures) answers the way the firmware does; the operations must
//! produce exactly the planned reports, never retry, and report read-back mismatches.

use std::collections::{BTreeMap, VecDeque};

use super::*;
use eightbitdo_proto::backup::{Backup, Restore};
use eightbitdo_proto::commands::CalTarget;
use eightbitdo_proto::kept::{Kept, Reading, copy_without_macros};
use eightbitdo_proto::macros::{MacroFile, MacroUpload};
use eightbitdo_proto::profile::{GamepadMode, Output};

pub const IMG_02: &[u8] = include_bytes!("../../../proto/tests/fixtures/img_02_W_379.bin");
const IMG_17: &[u8] = include_bytes!("../../../proto/tests/fixtures/img_17_R_972.bin");
const JUMP_INI: &[u8] = include_bytes!("../../../proto/tests/fixtures/jump.ini");

#[derive(Clone)]
pub struct Fake {
    /// The working copy: what reads show and games feel.
    pub obj: [u8; OBJECT_LEN],
    /// What is left of it after power-off: the store for 2.4 GHz.
    pub flash: [u8; OBJECT_LEN],
    /// The store for Bluetooth.
    pub bluetooth: [u8; OBJECT_LEN],
    /// The store the next commit goes to (command `14`).
    selected: u8,
    macros: BTreeMap<(u8, u8), Vec<u8>>,
    led: u8,
    queue: VecDeque<Vec<u8>>,
    pub sent: Vec<[u8; 64]>,
    /// Answer this many requests, then go silent.
    pub answers_left: Option<usize>,
    /// ... but still do what the first of the others asks for: only its answer is lost.
    answer_lost: bool,
    /// Acknowledge writes but keep nothing (a broken flash).
    drop_writes: bool,
    /// The same for the steps of macros.
    drop_steps: bool,
    /// Reports that arrive before the next ack (stale input).
    noise: Vec<Vec<u8>>,
    /// The first this many `recv` calls find nothing, even if an ack is queued (a slow chip).
    silent_polls: usize,
    /// So many requests for the LED effect stay without an answer, as over the cable.
    led_unanswered: usize,
}

impl Fake {
    pub fn new(image: &[u8]) -> Self {
        Fake {
            obj: image.try_into().unwrap(),
            flash: image.try_into().unwrap(),
            bluetooth: image.try_into().unwrap(),
            selected: 3,
            macros: BTreeMap::new(),
            led: 5,
            queue: VecDeque::new(),
            sent: Vec::new(),
            answers_left: None,
            answer_lost: false,
            drop_writes: false,
            drop_steps: false,
            noise: Vec::new(),
            silent_polls: 0,
            led_unanswered: 0,
        }
    }

    pub fn store(&mut self, bank: u8) -> &mut [u8; OBJECT_LEN] {
        if bank == 1 { &mut self.bluetooth } else { &mut self.flash }
    }

    /// Off and on, or its switch moved: 3 = 2.4G, 1 = BT.
    pub fn restart(&mut self, bank: u8) {
        self.obj = *self.store(bank);
        self.obj[16] = bank;
        self.selected = 3;
    }

    pub fn config(&self) -> Config {
        Config::parse(&self.obj)
    }

    fn answer(&mut self, r: &[u8; 64]) -> Vec<u8> {
        let (cmd, sub) = (r[2], r[3]);
        let len = usize::from(u16::from_le_bytes([r[6], r[7]]));
        let off = u32::from_le_bytes([r[14], r[15], r[16], r[17]]) as usize;
        let mut a = vec![0u8; 64];
        a[..6].copy_from_slice(&[0x02, 0x04, 0x04, 0x00, cmd, sub]);
        a[6..18].copy_from_slice(&r[6..18]);
        match (cmd, sub) {
            (0x02, 0) => a[18..18 + len].copy_from_slice(&self.obj[off..off + len]),
            (0x01, 0) => {
                if !self.drop_writes {
                    self.obj[off..off + len].copy_from_slice(&r[18..18 + len]);
                }
            }
            (0x14, 0) => self.selected = if r[4] == 1 { 1 } else { 3 },
            (0x06, _) => *self.store(self.selected) = self.obj,
            (0x60 | 0x61, 0) => a[2] = 0x05, // the chip's status in the length byte; 05 = done
            (0x40, 0) => self.led = r[4],
            (0x41, 0) => a[18] = self.led,
            (0x0D, 0) => {
                // like the firmware (live capture 2026-12-22): the slot if its flag is valid, else 6;
                // "none" (cur_slot 3) also reads as 6
                let cur = usize::from(self.obj[18]);
                let valid = cur < 3 && self.config().slots[cur].marker.is_enabled();
                a[18] = if valid { cur as u8 } else { 6 };
            }
            (0x04, 1) => {
                self.macros.insert((r[4], (off / 4096) as u8), vec![0xFF; 4096]);
            }
            (0x03, 1) if self.drop_steps => {}
            (0x03, 1) => {
                let (j, base) = ((off / 4096) as u8, off / 4096 * 4096);
                let block = self.macros.entry((r[4], j)).or_insert_with(|| vec![0xFF; 4096]);
                block[off - base..off - base + len].copy_from_slice(&r[18..18 + len]);
            }
            (0x02, 1) => {
                let (j, base) = ((off / 4096) as u8, off / 4096 * 4096);
                let block = self.macros.get(&(r[4], j)).cloned().unwrap_or_else(|| vec![0xFF; 4096]);
                a[18..18 + len].copy_from_slice(&block[off - base..off - base + len]);
            }
            _ => {}
        }
        a
    }
}

impl Transport for Fake {
    fn send(&mut self, report: &[u8; 64]) -> io::Result<()> {
        self.sent.push(*report);
        if let Some(n) = self.answers_left.as_mut() {
            if *n == 0 {
                if std::mem::take(&mut self.answer_lost) {
                    self.answer(report);
                }
                return Ok(());
            }
            *n -= 1;
        }
        self.queue.extend(self.noise.drain(..));
        if (report[2], report[3]) == (0x41, 0) && self.led_unanswered > 0 {
            self.led_unanswered -= 1;
            return Ok(());
        }
        let a = self.answer(report);
        self.queue.push_back(a);
        Ok(())
    }
    fn recv(&mut self, _timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        if self.silent_polls > 0 && !self.queue.is_empty() {
            self.silent_polls -= 1;
            return Ok(None);
        }
        Ok(self.queue.pop_front())
    }
}

fn run_op(op: &Op, f: &mut Fake) -> Result<Outcome, OpError> {
    run(op, None, f, &mut |_, _, _| {})
}

fn reports(steps: &[Request]) -> Vec<[u8; 64]> {
    steps.iter().map(|s| s.report).collect()
}

/// Slot 0 with a left-stick start that differs from what the device holds.
fn sticks_slot(f: &Fake) -> Slot {
    let mut s = f.config().slots[0].clone();
    s.sticks.left_start = s.sticks.left_start.wrapping_add(7);
    s
}

/// The device must see exactly what the planner derived from what it just read, in the app's
/// order: read, then the plan's reports, then a read-back. Anything extra is traffic a stuck
/// dongle would not forgive.
#[test]
fn profile_set_sends_exactly_the_plans_reports() {
    let mut f = Fake::new(IMG_17);
    let old = f.config();
    let slot = sticks_slot(&f);
    let mut new = old.clone();
    new.slots[0] = slot.clone();
    let expected = [
        reports(&plan::read_plan(None).steps),
        reports(&plan::write_plan(&old, &new).unwrap().steps),
        reports(&plan::read_plan(None).steps),
    ]
    .concat();

    let out = run_op(&Op::ProfileSet(0, Box::new(slot)), &mut f).unwrap();

    assert_eq!(f.sent, expected);
    assert_eq!(out.result["plan"], "partial");
    assert_eq!(out.result["verified"], true);
    assert_eq!(f.config().slots[0].sticks.left_start, IMG_17_STICKS_LEFT_START.wrapping_add(7));
    assert!(out.changed);
}

/// Setting what the device already holds must not touch flash.
#[test]
fn unchanged_profile_set_writes_nothing() {
    let mut f = Fake::new(IMG_17);
    let slot = f.config().slots[0].clone();
    let out = run_op(&Op::ProfileSet(0, Box::new(slot)), &mut f).unwrap();
    assert_eq!(out.result["plan"], "empty");
    assert_eq!(f.sent.len(), plan::read_plan(None).steps.len(), "only the read");
    assert!(!out.changed);
}

/// A missing ack means the dongle may be stuck: stop at once, send nothing more, resend nothing.
#[test]
fn a_missing_ack_aborts_without_any_retry() {
    let mut f = Fake::new(IMG_17);
    // the read works (38 requests), the write's enter-config is answered, the first chunk is not
    f.answers_left = Some(plan::read_plan(None).steps.len() + 1);
    let slot = sticks_slot(&f);
    let err = run_op(&Op::ProfileSet(0, Box::new(slot)), &mut f).unwrap_err();
    assert_eq!(err.code, "device_error");
    assert!(err.msg.contains("no acknowledgement"), "{}", err.msg);
    let expected = plan::read_plan(None).steps.len() + 2;
    assert_eq!(f.sent.len(), expected, "the unanswered request was sent exactly once, nothing after it");
    assert_eq!(f.sent[expected - 1][2], 0x01, "it was the first write chunk");
    assert_eq!(f.config().slots[0].sticks.left_start, IMG_17_STICKS_LEFT_START);
}

const IMG_17_STICKS_LEFT_START: u8 = {
    // slot 0 sticks record at 152, start byte at +4
    IMG_17[152 + 4]
};

/// A device that acks but does not keep the data must not be reported as a success.
#[test]
fn read_back_mismatch_is_reported_as_unverified() {
    let mut f = Fake::new(IMG_17);
    f.drop_writes = true;
    let slot = sticks_slot(&f);
    let out = run_op(&Op::ProfileSet(0, Box::new(slot)), &mut f).unwrap();
    assert_eq!(out.result["verified"], false);
}

/// Stale or unrelated input must neither count as an ack nor break the exchange.
#[test]
fn unrelated_reports_are_skipped_not_taken_for_acks() {
    let mut f = Fake::new(IMG_17);
    f.noise = vec![vec![0x02, 0x04, 0x04, 0x00, 0x99, 0x00, 0, 0], vec![0x01; 8]];
    let out = run_op(&Op::ProfileList, &mut f).unwrap();
    assert_eq!(out.result["slots"].as_array().unwrap().len(), 3);
}

#[test]
fn list_reports_names_validity_and_active_slot() {
    let mut f = Fake::new(IMG_02);
    let out = run_op(&Op::ProfileList, &mut f).unwrap();
    let c = f.config();
    assert_eq!(out.result["cur_slot"], c.cur_slot);
    assert_eq!(out.result["slots"][0]["valid"], true);
    assert_eq!(out.result["slots"][0]["name"], c.slots[0].name.text().unwrap());
    assert_eq!(out.result["slots"][1]["valid"], false);
    assert_eq!(out.result["slots"][1]["name"], Value::Null, "an unused slot has no name, not 0xFF garbage");
}

/// The 20-byte header read is where the app takes the active slot from (bytes 18..19).
#[test]
fn active_slot_comes_from_the_header_read() {
    let mut img = IMG_17.to_vec();
    img[18] = 2;
    let mut f = Fake::new(&img);
    let out = run_op(&Op::ProfileActive, &mut f).unwrap();
    assert_eq!((&out.result["slot"], &out.result["raw"]), (&json!(2), &json!(2)));
    // The LED effect is read with it: the poll is the only way to see the star button's change.
    assert!(out.led.is_some() && out.result["led"] == json!(out.led));
    assert_eq!(f.sent.len(), 4, "enter, one header read, leave, then the LED effect read");
    img[18] = 3;
    let mut f = Fake::new(&img);
    assert_eq!(run_op(&Op::ProfileActive, &mut f).unwrap().result["slot"], Value::Null, "3 = none");
}

/// A merge patch changes only what it names: every other byte of the object survives, and
/// the write is the small partial one.
#[test]
fn settings_patch_changes_only_the_named_fields() {
    let mut f = Fake::new(IMG_17);
    let before = f.obj;
    let new_start = IMG_17_STICKS_LEFT_START + 2;
    let patch = json!({"sticks": {"left_start": new_start}});
    let out = run_op(&Op::SettingsSet(0, patch), &mut f).unwrap();
    assert_eq!(out.result["plan"], "partial");
    assert_eq!(out.result["writes"], json!([{"offset": 152, "len": 8}]));
    let diff: Vec<usize> = (0..OBJECT_LEN).filter(|&i| f.obj[i] != before[i]).collect();
    assert!(diff.iter().all(|i| (152..160).contains(i)), "touched {diff:?}");
    assert_eq!(f.obj[156], new_start);
}

#[test]
fn settings_patch_on_an_empty_slot_or_with_bad_values_is_refused_before_any_write() {
    let mut f = Fake::new(IMG_02);
    let e = run_op(&Op::SettingsSet(1, json!({"sticks": {"left_start": 1}})), &mut f).unwrap_err();
    assert_eq!(e.code, "bad_args");
    let e = run_op(&Op::SettingsSet(0, json!({"sticks": {"left_start": "x"}})), &mut f).unwrap_err();
    assert_eq!(e.code, "bad_args");
    assert_eq!(f.sent.len(), 2 * plan::read_plan(None).steps.len(), "reads only");
}

#[test]
fn delete_clears_the_markers_like_the_app_and_keeps_led_and_motion() {
    let mut f = Fake::new(IMG_17);
    let motion = f.config().slots[0].motion;
    let out = run_op(&Op::ProfileDelete(0), &mut f).unwrap();
    assert_eq!(out.result["verified"], true);
    let s = &f.config().slots[0];
    assert_eq!((s.marker, s.map.marker, s.special.marker), (Marker::DELETED, Marker::DELETED, Marker::DELETED));
    assert_eq!(s.motion, motion);
    let list = run_op(&Op::ProfileList, &mut f).unwrap();
    assert_eq!(list.result["slots"][0]["valid"], false);
}

/// The controller now and then leaves this one request unanswered over the cable. That must not make a
/// read fail, nor a reset that has already done its work; a controller that says nothing at all must.
#[test]
fn an_unanswered_request_for_the_led_effect_is_repeated_once() {
    for op in [Op::LedGet, Op::LedSet(LedEffect::Hotwheel), Op::ProfileActive, Op::Reset] {
        let mut f = Fake::new(IMG_17);
        f.led_unanswered = 1;
        assert!(run_op(&op, &mut f).is_ok(), "{op:?}");
        f.led_unanswered = 2;
        assert!(run_op(&op, &mut f).is_err(), "{op:?}");
    }
}

#[test]
fn led_effect_is_set_and_read_back() {
    let mut f = Fake::new(IMG_17);
    let out = run_op(&Op::LedSet(LedEffect::Hotwheel), &mut f).unwrap();
    assert_eq!(out.result, json!({"effect": "Hotwheel", "verified": true}));
    assert_eq!(run_op(&Op::LedGet, &mut f).unwrap().result, json!({"effect": "Hotwheel"}));
}

#[test]
fn macro_upload_is_verified_and_reads_back_identically() {
    let mut f = Fake::new(IMG_02);
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    let up = MacroUpload { slot: 0, index: 1, name: "jump".into(), trigger: Output::P1, file: file.clone() };
    let out = run_op(&Op::MacroUpload(Box::new(up)), &mut f).unwrap();
    assert_eq!(out.result, json!({"slot": 0, "index": 1, "steps": 39, "verified": true}));
    let read = run_op(&Op::MacroRead(0, 1), &mut f).unwrap();
    assert_eq!(read.result["steps"], serde_json::to_value(&file.steps).unwrap());
    assert_eq!(read.result["name"], "jump");
    // an unbound macro is an argument error, not a device error
    assert_eq!(run_op(&Op::MacroRead(0, 3), &mut f).unwrap_err().code, "bad_args");
}

fn count(f: &Fake, cmd: u8) -> usize {
    f.sent.iter().filter(|r| r[2] == cmd).count()
}

/// Why: every setting used to take 0.9 s, nearly all of it for reading the whole object twice. With
/// a copy that is still right, only the packets of the changed record and the header are read.
#[test]
fn settings_set_with_a_known_configuration_reads_only_what_it_changes() {
    let mut f = Fake::new(IMG_02);
    let (known, mut want) = (f.config(), f.config());
    want.slots[0].sticks.left_start = 38;
    let op = Op::SettingsSet(0, json!({"sticks": {"left_start": 38}}));
    let out = run(&op, Some(&known), &mut f, &mut |_, _, _| {}).unwrap();
    assert_eq!((&out.result["verified"], out.changed), (&json!(true), true));
    assert_eq!(f.config().to_bytes(), want.to_bytes());
    assert_eq!(out.config.unwrap().to_bytes(), want.to_bytes());
    assert!(count(&f, 0x02) <= 6, "{} read packets", count(&f, 0x02));
}

/// Why: records are written whole. Another computer (over another link) may have changed another
/// field of the same record since the copy was made; writing the record from the copy would undo
/// that and still read back as written.
#[test]
fn an_outdated_copy_does_not_undo_a_change_in_the_same_record() {
    let mut f = Fake::new(IMG_02);
    let known = f.config();
    let mut now = known.clone();
    now.slots[0].sticks.right_start = 21; // same record as the setting
    now.slots[0].triggers.lt_start = 77; // another record
    now.cur_slot = 2;
    f.obj = now.to_bytes();
    let op = Op::SettingsSet(0, json!({"sticks": {"left_start": 38}}));
    let out = run(&op, Some(&known), &mut f, &mut |_, _, _| {}).unwrap();
    now.slots[0].sticks.left_start = 38;
    assert_eq!(f.config().to_bytes(), now.to_bytes());
    assert_eq!(out.result["verified"], true);
    assert_eq!(out.config.unwrap().to_bytes(), now.to_bytes(), "read anew, not taken from the copy");
}

/// Why: a value that the copy already has gives nothing to write there. If the controller holds
/// something else by now, the setting must still arrive, not only be reported.
#[test]
fn a_setting_that_only_the_outdated_copy_holds_is_written() {
    let mut f = Fake::new(IMG_02);
    let known = f.config();
    let lt = known.slots[0].triggers.lt_start;
    let mut now = known.clone();
    now.slots[0].triggers.lt_start = lt + 9;
    f.obj = now.to_bytes();
    let op = Op::SettingsSet(0, json!({"sticks": {"left_start": 38}, "triggers": {"lt_start": lt}}));
    let out = run(&op, Some(&known), &mut f, &mut |_, _, _| {}).unwrap();
    assert_eq!(out.result["verified"], true);
    assert_eq!((f.config().slots[0].sticks.left_start, f.config().slots[0].triggers.lt_start), (38, lt));
}

/// Why: the slot may have been deleted elsewhere; the copy must not bring settings into it.
#[test]
fn a_slot_deleted_since_the_copy_is_refused_without_writing() {
    let mut f = Fake::new(IMG_02);
    let known = f.config();
    let mut now = known.clone();
    now.slots[0].marker = Marker::DELETED;
    f.obj = now.to_bytes();
    let op = Op::SettingsSet(0, json!({"sticks": {"left_start": 38}}));
    assert_eq!(run(&op, Some(&known), &mut f, &mut |_, _, _| {}).unwrap_err().code, "bad_args");
    assert_eq!(count(&f, 0x01), 0);
}

/// Why: a write that did not stick is reported, not tried again.
#[test]
fn a_quick_write_that_does_not_stick_is_reported_and_not_repeated() {
    let mut f = Fake::new(IMG_02);
    let known = f.config();
    f.drop_writes = true;
    let op = Op::SettingsSet(0, json!({"sticks": {"left_start": 38}}));
    let out = run(&op, Some(&known), &mut f, &mut |_, _, _| {}).unwrap();
    assert_eq!((&out.result["verified"], count(&f, 0x01)), (&json!(false), 1));
    assert_eq!(out.config.unwrap().to_bytes(), known.to_bytes(), "what the controller really holds");
}

/// Why: only what was read just before may be written, also when more than the patch asks for changes
/// (here a name with leftovers behind its end, which its JSON form does not have).
#[test]
fn a_write_outside_the_records_read_goes_the_long_way() {
    let mut f = Fake::new(IMG_02);
    let name = RecordKind::Name.offset(0);
    f.obj[name + 28..name + 32].copy_from_slice(&[0, 0, 0, b'x']);
    let known = f.config();
    let op = Op::SettingsSet(0, json!({"sticks": {"left_start": 38}}));
    let out = run(&op, Some(&known), &mut f, &mut |_, _, _| {}).unwrap();
    assert_eq!(out.result["verified"], true);
    assert!(count(&f, 0x02) > 72, "the whole object before and after the write");
}

/// Why: a record left out of `patched_ranges` would be written without a look at the controller.
#[test]
fn the_ranges_of_a_patch_cover_everything_it_can_change() {
    let mut base = Config::parse(&IMG_02.try_into().unwrap());
    base.slots = std::array::from_fn(|_| base.slots[0].clone());
    let mut other = Config::default();
    for s in 0..SLOT_COUNT {
        other.slots[s].marker = Marker::DELETED;
        (other.slots[s].rumble.left, other.slots[s].rumble.right) = (0.1, 0.1); // 0xFF is no number
        let v = serde_json::to_value(&other.slots[s]).unwrap();
        for (key, value) in v.as_object().unwrap() {
            let patch = json!({ key: value });
            let mut slot = serde_json::to_value(&base.slots[s]).unwrap();
            merge_patch(&mut slot, &patch);
            let mut new = base.clone();
            new.slots[s] = serde_json::from_value(slot).unwrap();
            let (a, b) = (base.to_bytes(), new.to_bytes());
            let ranges = patched_ranges(s, &patch).unwrap_or_else(|| panic!("{key} is unknown"));
            for i in (0..OBJECT_LEN).filter(|&i| a[i] != b[i]) {
                assert!(ranges.iter().any(|&(o, l)| (o..o + l).contains(&i)), "{key}: byte {i} not read");
            }
        }
    }
}

/// Deleting one macro must not touch the others, nor its own steps: they may just be playing.
#[test]
fn macro_delete_unbinds_and_keeps_the_other_macros() {
    let mut f = Fake::new(IMG_02);
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    for (index, trigger) in [(0, Output::P2), (1, Output::P1)] {
        let up = MacroUpload { slot: 0, index, name: "jump".into(), trigger, file: file.clone() };
        run_op(&Op::MacroUpload(Box::new(up)), &mut f).unwrap();
    }
    f.sent.clear();
    let out = run_op(&Op::MacroDelete(0, 1), &mut f).unwrap();
    assert_eq!(out.result, json!({"slot": 0, "index": 1, "verified": true}));
    let bindings = &out.config.unwrap().slots[0].macros;
    assert_eq!((bindings.used().len(), bindings.records[1].key_map), (1, Output::Disabled));
    assert_eq!((count(&f, 0x04), commits(&f)), (0, 1));
    assert_eq!(run_op(&Op::MacroDelete(0, 1), &mut f).unwrap_err().code, "bad_args", "already gone");
    let other = run_op(&Op::MacroRead(0, 0), &mut f).unwrap();
    assert_eq!(other.result["steps"], serde_json::to_value(&file.steps).unwrap());
    // Deleting the first one of two leaves a gap; the list tells the macros, not the records.
    let up = MacroUpload { slot: 0, index: 1, name: "jump".into(), trigger: Output::P1, file };
    run_op(&Op::MacroUpload(Box::new(up)), &mut f).unwrap();
    let out = run_op(&Op::MacroDelete(0, 0), &mut f).unwrap();
    assert_eq!(out.config.unwrap().slots[0].macros.total_cnt, 2);
    assert_eq!(run_op(&Op::ProfileList, &mut f).unwrap().result["slots"][0]["macros"], 1);
}

/// Why: a button whose macro points at erased steps holds everything down for minutes (#94). So wherever
/// an upload breaks off, and also after a power cut there, every button that starts something must find all
/// of its steps. The other macros go on working, and saving again repairs it.
#[test]
fn an_upload_that_breaks_off_anywhere_leaves_no_button_on_broken_steps() {
    let new = MacroFile::parse_ini(JUMP_INI).unwrap();
    // Shorter and longer than the new one: an old record must not get the new steps, nor the other way.
    let old = |n: usize| {
        let step = macros::MacroStep { ms: 77, keys: 0x10, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
        MacroFile { cycles: 3, interval_ms: 9, steps: vec![step; n] }
    };
    let upload = |index, trigger, file: &MacroFile| {
        let up = MacroUpload { slot: 0, index, name: format!("m{index}"), trigger, file: file.clone() };
        Op::MacroUpload(Box::new(up))
    };
    for (index, before) in [(0u8, Some(old(5))), (1, Some(old(60))), (0, None), (1, None)] {
        let other = 1 - index;
        let start = || {
            let mut f = Fake::new(IMG_02);
            run_op(&upload(other, Output::P2, &old(3)), &mut f).unwrap();
            if let Some(b) = &before {
                run_op(&upload(index, Output::P1, b), &mut f).unwrap();
            }
            f.sent.clear();
            f
        };
        let op = upload(index, Output::P1, &new);
        let mut whole = start();
        run_op(&op, &mut whole).unwrap();
        assert_eq!(commits(&whole), 2);
        let mut incomplete = 0;
        for (n, answer_lost) in (0..whole.sent.len()).flat_map(|n| [(n, false), (n, true)]) {
            let at = format!("macro {index}, {n} answers, the next one done: {answer_lost}");
            let mut f = start();
            (f.answers_left, f.answer_lost) = (Some(n), answer_lost);
            assert_eq!(run_op(&op, &mut f).unwrap_err().code, "device_error", "{at}");
            for (what, image) in [("working copy", f.obj), ("flash", f.flash)] {
                let m = Config::parse(&image).slots[0].macros;
                for (j, r) in m.records.iter().enumerate() {
                    if r.key_map == Output::Disabled || r.max_steps == 0 {
                        assert!(r.key_map == Output::Disabled || r.is_incomplete(), "{at}: a dead button ({what})");
                        continue;
                    }
                    assert!(j < usize::from(m.total_cnt), "{at}: macro {j} is not looked at ({what})");
                    let steps = steps_from_wire(&f.macros[&(0, j as u8)][..usize::from(r.max_steps) * 10]);
                    let good = if j == usize::from(other) {
                        steps == old(3).steps
                    } else {
                        steps == new.steps || before.as_ref().is_some_and(|b| steps == b.steps)
                    };
                    assert!(good, "{at}: macro {j} plays something else ({what})");
                }
                assert!(m.used().iter().any(|(j, _)| *j == usize::from(other)), "{at}: the other macro ({what})");
            }
            // Nothing that is erased or half written goes unnoticed after a restart.
            let block = f.macros.get(&(0, index)).cloned().unwrap_or_default();
            let done = block.starts_with(&new.wire_steps());
            let untouched = before.as_ref().map_or(block.is_empty(), |b| block.starts_with(&b.wire_steps()));
            if !done && !untouched {
                let m = Config::parse(&f.flash).slots[0].macros;
                assert_eq!(m.incomplete().iter().map(|(j, _)| *j).collect::<Vec<_>>(), [usize::from(index)], "{at}");
                incomplete += 1;
            }
            // Saving it again, right away or after switching off and on.
            f.answers_left = None;
            if n % 2 == 0 {
                f.restart(3);
            }
            assert_eq!(run_op(&op, &mut f).unwrap().result["verified"], true, "{at}");
            assert_eq!((f.obj, f.flash), (whole.obj, whole.obj), "{at}");
            assert_eq!(f.macros, whole.macros, "{at}");
        }
        assert!(incomplete > 10, "{incomplete}");
    }
}

/// Why: the firmware looks at the first `total_cnt` records only, and an upload or a deletion rewrites that
/// number while a record is hidden. Whatever is changed in a profile with a gap and an incomplete macro, and
/// wherever it breaks off, the other macros must be found and have their steps. A profile of an earlier
/// version, with the number of macros there, is repaired by the first write.
#[test]
fn the_other_macros_stay_playable_at_every_step() {
    let step = |ms| macros::MacroStep { ms, keys: 0x10, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    // Every macro has its own steps, also the new one of the same index.
    let file = |n: u16| MacroFile { cycles: 1, interval_ms: 0, steps: vec![step(n); 4 + usize::from(n)] };
    let keys = [Output::P1, Output::P2, Output::P3, Output::P4];
    let upload = |index: u8, n| {
        let trigger = keys[usize::from(index)];
        Op::MacroUpload(Box::new(MacroUpload { slot: 0, index, name: format!("m{n}"), trigger, file: file(n) }))
    };
    // 0 empty, 1 a macro, 2 incomplete, 3 a macro.
    let start = |earlier: bool| {
        let mut f = Fake::new(IMG_02);
        for index in 0..4 {
            run_op(&upload(index, u16::from(index)), &mut f).unwrap();
        }
        run_op(&Op::MacroDelete(0, 0), &mut f).unwrap();
        f.drop_steps = true;
        run_op(&upload(2, 9), &mut f).unwrap_err();
        f.drop_steps = false;
        if earlier {
            f.obj[RecordKind::MacroFun.offset(0) + 4] = 2;
            f.flash = f.obj;
        }
        f.sent.clear();
        f
    };
    let mut ops: Vec<Op> = (0..4).map(|i| upload(i, 10 + u16::from(i))).collect();
    ops.extend((1..4).map(|i| Op::MacroDelete(0, i)));
    for (op, earlier) in ops.iter().flat_map(|op| [(op, false), (op, true)]) {
        let own = match op {
            Op::MacroUpload(up) => up.index,
            Op::MacroDelete(_, index) => *index,
            _ => unreachable!(),
        };
        let before = start(earlier);
        assert_eq!(before.config().slots[0].macros.total_cnt, if earlier { 2 } else { 4 });
        let check = |f: &Fake, at: &str| {
            for image in [f.obj, f.flash] {
                let m = Config::parse(&image).slots[0].macros;
                for (j, r) in m.used() {
                    // The deleted one with half a write, and all of an earlier version until the first one.
                    if j != usize::from(own) && image != before.obj {
                        assert!(j < usize::from(m.total_cnt), "{at}: macro {j} is not looked at");
                    }
                    if r.key_map != Output::Disabled {
                        let steps = steps_from_wire(&f.macros[&(0, j as u8)][..usize::from(r.max_steps) * 10]);
                        let new = j == usize::from(own) && steps == file(10 + j as u16).steps;
                        assert!(new || steps == file(j as u16).steps, "{at}: macro {j} plays something else");
                    }
                }
                for j in [1, 3].into_iter().filter(|j| *j != own) {
                    assert!(m.records[usize::from(j)].is_used(), "{at}: macro {j} is gone");
                    assert_eq!(m.records[usize::from(j)].key_map, keys[usize::from(j)]);
                }
                assert!(own == 2 || m.records[2].is_incomplete(), "{at}: nothing tells of the incomplete one");
            }
        };
        let mut whole = before.clone();
        run_op(op, &mut whole).unwrap();
        check(&whole, "done");
        let last = Config::parse(&whole.flash).slots[0].macros;
        assert_eq!(last.total_cnt, if *op == Op::MacroDelete(0, 3) { 3 } else { 4 }, "{op:?}");
        for (n, answer_lost) in (0..whole.sent.len()).flat_map(|n| [(n, false), (n, true)]) {
            let mut f = before.clone();
            (f.answers_left, f.answer_lost) = (Some(n), answer_lost);
            run_op(op, &mut f).unwrap_err();
            check(&f, &format!("{op:?}, earlier: {earlier}, {n} answers, the next one done: {answer_lost}"));
        }
    }
}

/// Why: the Buttons page sends the records of all macros with their buttons. If a macro was saved again or
/// broke off in the meantime, the old record would play steps that are erased or belong to another macro.
#[test]
fn a_patch_cannot_put_a_button_back_on_old_steps() {
    let mut f = Fake::new(IMG_02);
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    let up = MacroUpload { slot: 0, index: 0, name: "jump".into(), trigger: Output::P1, file };
    run_op(&Op::MacroUpload(Box::new(up.clone())), &mut f).unwrap();
    let macros = f.config().slots[0].macros;
    let patch = |key| {
        let mut m = macros;
        m.records[0].key_map = key;
        Op::SettingsSet(0, json!({"macros": m}))
    };
    assert_eq!(run_op(&patch(Output::P2), &mut f).unwrap().result["verified"], true, "only the button");
    f.drop_steps = true;
    run_op(&Op::MacroUpload(Box::new(up)), &mut f).unwrap_err();
    let before = f.obj;
    let known = f.config();
    for known in [None, Some(&known)] {
        let e = run(&patch(Output::P2), known, &mut f, &mut |_, _, _| {}).unwrap_err();
        assert!(e.code == "bad_args" && e.msg.contains("changed meanwhile"), "{e:?}");
    }
    assert_eq!(f.obj, before);
    run_op(&Op::SettingsSet(0, json!({"sticks": {"left_start": 40}})), &mut f).unwrap();
}

/// Why: the JSON of a profile names its macros, but their steps are only on the controller, per slot. Copied to
/// another slot, or put back after a macro was saved again, a button would play erased steps or another macro.
#[test]
fn a_profile_cannot_bring_macros_whose_steps_are_not_there() {
    let mut f = Fake::new(IMG_02);
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    let upload = |f: &mut Fake, n: usize| {
        let file = MacroFile { steps: file.steps[..n].to_vec(), ..file.clone() };
        let up = MacroUpload { slot: 0, index: 1, name: "jump".into(), trigger: Output::P1, file };
        run_op(&Op::MacroUpload(Box::new(up)), f).unwrap();
    };
    upload(&mut f, file.steps.len());
    let backup = f.config().slots[0].clone();
    let set = |n, s: &Slot| Op::ProfileSet(n, Box::new(s.clone()));
    let refused = |f: &mut Fake, n, s: &Slot| {
        let before = f.obj;
        let e = run_op(&set(n, s), f).unwrap_err();
        assert!(e.code == "bad_args" && e.msg.contains("steps of macro 1"), "{e:?}");
        assert!(f.obj == before && f.flash == before);
    };
    // Back to its own slot, also after it was deleted: the steps are still there.
    run_op(&Op::ProfileDelete(0), &mut f).unwrap();
    assert_eq!(run_op(&set(0, &backup), &mut f).unwrap().result["verified"], true);
    assert_eq!(f.config().slots[0].macros.used().len(), 1);
    // Another slot; without a button as well, as one can be chosen later.
    refused(&mut f, 1, &backup);
    let mut no_button = backup.clone();
    no_button.macros.records[1].key_map = Output::Disabled;
    refused(&mut f, 1, &no_button);
    // As the message says. Switching the macros on afterwards does not bring them back.
    let mut off = backup.clone();
    off.macros.marker = Marker::DELETED;
    assert_eq!(run_op(&set(1, &off), &mut f).unwrap().result["verified"], true);
    assert_eq!(f.config().slots[1].name, backup.name);
    refused(&mut f, 1, &backup);
    run_op(&Op::SettingsSet(1, json!({"macros": {"marker": Marker::ENABLED}})), &mut f).unwrap();
    assert!(f.config().slots[1].macros.used().is_empty());
    // Another macro of the same length was saved in its place.
    let up = MacroUpload { slot: 0, index: 1, name: "reload".into(), trigger: Output::P1, file: file.clone() };
    run_op(&Op::MacroUpload(Box::new(up)), &mut f).unwrap();
    refused(&mut f, 0, &backup);
    // A shorter one.
    upload(&mut f, 2);
    refused(&mut f, 0, &backup);
}

/// Why: hiding the first macro takes two packets, its steps go with the first and its button with the
/// second. Lost in between, the next save of anything makes that permanent: a button that does nothing. It
/// has to show, and to go away with the next change of the macros.
#[test]
fn a_macro_hidden_by_half_is_shown_and_can_be_removed() {
    let start = || {
        let mut f = Fake::new(IMG_02);
        let file = MacroFile { cycles: 0, ..MacroFile::parse_ini(JUMP_INI).unwrap() };
        for (index, trigger) in [(0, Output::P1), (1, Output::P2)] {
            let up = MacroUpload { slot: 0, index, name: "jump".into(), trigger, file: file.clone() };
            run_op(&Op::MacroUpload(Box::new(up)), &mut f).unwrap();
        }
        f.sent.clear();
        f
    };
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    let up = |index, trigger| {
        Op::MacroUpload(Box::new(MacroUpload { slot: 0, index, name: "new".into(), trigger, file: file.clone() }))
    };
    let mut f = start();
    run_op(&up(0, Output::P1), &mut f).unwrap();
    let write = f.sent.iter().position(|r| r[2] == 0x01).unwrap();
    for repair in [Op::MacroDelete(0, 0), Op::MacroDelete(0, 1), up(0, Output::P1)] {
        let mut f = start();
        f.answers_left = Some(write + 1);
        run_op(&up(0, Output::P1), &mut f).unwrap_err();
        f.answers_left = None;
        run_op(&Op::SettingsSet(0, json!({"hotwheel": {"speed": 3}})), &mut f).unwrap();
        let m = Config::parse(&f.flash).slots[0].macros;
        assert_eq!((m.records[0].max_steps, m.records[0].key_map), (0, Output::P1), "the case this is about");
        assert_eq!(m.incomplete().iter().map(|(j, _)| *j).collect::<Vec<_>>(), [0]);
        run_op(&repair, &mut f).unwrap();
        let m = Config::parse(&f.flash).slots[0].macros;
        assert!(m.records.iter().all(|r| r.key_map == Output::Disabled || r.is_used()), "{repair:?}: {m:?}");
        assert_eq!(m.incomplete().len(), usize::from(repair == Op::MacroDelete(0, 1)), "still to be repaired");
    }
}

/// Why: the working copy may have the hidden record while the flash still has the old macro. Without a
/// commit before the erase, a power cut would bring that one back on erased steps.
#[test]
fn a_repeated_upload_saves_the_hidden_record_again() {
    let mut f = Fake::new(IMG_02);
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    let up = MacroUpload { slot: 0, index: 0, name: "jump".into(), trigger: Output::P1, file };
    let op = Op::MacroUpload(Box::new(up.clone()));
    run_op(&op, &mut f).unwrap();
    f.obj = macros::upload_plan(&f.config(), &up).unwrap().hidden.to_bytes();
    f.sent.clear();
    run_op(&op, &mut f).unwrap();
    let first = |cmd| f.sent.iter().position(|r| r[2] == cmd).unwrap();
    assert!(first(0x06) < first(0x04));
    assert_eq!(commits(&f), 2);
}

/// Why: the controller acknowledges steps it refused to write. The macro must stay off then.
#[test]
fn steps_that_did_not_arrive_are_never_enabled() {
    let mut f = Fake::new(IMG_02);
    f.drop_steps = true;
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    let up = MacroUpload { slot: 0, index: 0, name: "jump".into(), trigger: Output::P1, file };
    let e = run_op(&Op::MacroUpload(Box::new(up)), &mut f).unwrap_err();
    assert!(e.msg.contains("save it again"), "{e:?}");
    let m = f.config().slots[0].macros;
    assert_eq!((m.used().len(), m.incomplete().len(), commits(&f)), (0, 1, 1));
    // It is no macro to read, but it can be removed.
    assert_eq!(run_op(&Op::MacroRead(0, 0), &mut f).unwrap_err().code, "bad_args");
    run_op(&Op::MacroDelete(0, 0), &mut f).unwrap();
    assert!(f.config().slots[0].macros.incomplete().is_empty());
    assert_eq!(run_op(&Op::MacroDelete(0, 0), &mut f).unwrap_err().code, "bad_args");
}

/// Why: with the cable in and the switch at BT, the steps of a macro can overwrite the Bluetooth
/// pairings (#92). A profile there may still list macros of an earlier version: they can be removed.
#[test]
fn no_macro_command_is_sent_in_the_bluetooth_bank() {
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    for slot in 0..3u8 {
        let mut f = Fake::new(IMG_02);
        let s = usize::from(slot);
        f.obj[4 * s..4 * s + 4].copy_from_slice(&eightbitdo_proto::profile::ENABLE_FLAG.to_le_bytes());
        for index in 0..4 {
            let up = MacroUpload { slot, index, name: "jump".into(), trigger: Output::P1, file: file.clone() };
            run_op(&Op::MacroUpload(Box::new(up)), &mut f).unwrap();
        }
        f.obj[16] = 1;
        f.sent.clear();
        let before = f.obj;
        for index in 0..4 {
            let up = MacroUpload { slot, index, name: "jump".into(), trigger: Output::P1, file: file.clone() };
            for op in [Op::MacroUpload(Box::new(up)), Op::MacroRead(slot, index)] {
                let e = run_op(&op, &mut f).unwrap_err();
                assert!(e.code == "bad_args" && e.msg.contains("2.4G"), "{e:?}");
            }
        }
        assert_eq!(f.obj, before);
        for index in 0..2 {
            assert_eq!(run_op(&Op::MacroDelete(slot, index), &mut f).unwrap().result["verified"], true);
        }
        assert_eq!(run_op(&Op::Reset, &mut f).unwrap().result["macros_erased"], 2);
        assert!(f.sent.iter().all(|r| r[3] != 1), "no 02 01, 03 01 or 04 01");
    }
}

/// An empty slot is flash garbage around its marker: a binding there would belong to no profile.
#[test]
fn a_macro_needs_a_profile() {
    let mut f = Fake::new(IMG_02);
    run_op(&Op::ProfileDelete(0), &mut f).unwrap();
    f.sent.clear();
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    let up = MacroUpload { slot: 0, index: 0, name: "jump".into(), trigger: Output::P1, file };
    assert_eq!(run_op(&Op::MacroUpload(Box::new(up)), &mut f).unwrap_err().code, "bad_args");
    assert!(!f.sent.iter().any(|r| r[2] == 0x01 && r[3] == 0), "nothing written");
}

#[test]
fn rumble_sends_the_motors_then_always_the_stop() {
    let mut f = Fake::new(IMG_17);
    run_op(&Op::RumbleTest { left: 10, right: 200, ms: 1 }, &mut f).unwrap();
    assert_eq!(f.sent.len(), 2);
    assert_eq!(&f.sent[0][6..8], &[10, 200]);
    assert_eq!(&f.sent[1][6..8], &[0, 0], "motors must not be left running");
}

#[test]
fn merge_patch_follows_rfc_7386() {
    let mut v = json!({"a": {"b": 1, "c": 2}, "d": [1, 2], "e": 5});
    merge_patch(&mut v, &json!({"a": {"b": null, "x": 3}, "d": [9], "e": null}));
    assert_eq!(v, json!({"a": {"c": 2, "x": 3}, "d": [9]}));
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn parse_accepts_the_contract_shapes_and_rejects_bad_ones() {
    assert_eq!(parse(&args(&["profile", "get", "all"])).unwrap(), Some(Op::ProfileGet(Which::All)));
    assert_eq!(parse(&args(&["profile", "get", "2"])).unwrap(), Some(Op::ProfileGet(Which::Slot(2))));
    assert_eq!(parse(&args(&["settings", "led", "off"])).unwrap(), Some(Op::LedSet(LedEffect::Off)));
    assert_eq!(
        parse(&args(&["rumble", "test", "1", "2", "300"])).unwrap(),
        Some(Op::RumbleTest { left: 1, right: 2, ms: 300 })
    );
    for (a, full) in [(&["rumble", "hold", "255", "0"][..], false), (&["rumble", "hold", "255", "0", "--full"], true)] {
        assert_eq!(parse(&args(a)).unwrap(), Some(Op::RumbleHold { left: 255, right: 0, full }));
    }
    let switch_off = |a: &[&str]| parse(&args(&[&["settings", "switch-off"], a].concat())).unwrap().unwrap();
    assert_eq!(switch_off(&["get"]), Op::SwitchOffGet);
    assert_eq!(switch_off(&["set", "109"]), Op::SwitchOffSet(SwitchOff::after(109)));
    assert_eq!(switch_off(&["set", "never"]), Op::SwitchOffSet(Some(SwitchOff::NEVER)));
    assert_eq!(switch_off(&["default"]), Op::SwitchOffSet(None));
    let settings = |a: &[&str]| parse(&args(&[&["settings"], a].concat())).unwrap().unwrap();
    assert_eq!(settings(&["home-led", "get"]), Op::HomeLedGet);
    assert_eq!(settings(&["home-led", "set", "0"]), Op::HomeLedSet(HomeLed::new(0)));
    assert_eq!(settings(&["home-led", "default"]), Op::HomeLedSet(None));
    assert_eq!(settings(&["rings", "get"]), Op::RingsGet);
    assert_eq!(settings(&["rings", "off"]), Op::RingsOff);
    assert_eq!(settings(&["extra", "repair"]), Op::ExtraRepair(false));
    assert_eq!(settings(&["extra", "repair", "--confirm"]), Op::ExtraRepair(true));
    let want = extra::RingsWant { kind: rings::Kind::Comet, speed: None, brightness: None, color: None, color2: None };
    assert_eq!(settings(&["rings", "set", "comet"]), Op::RingsSet(want));
    let flags = ["--color2", "#0000ff", "--speed", "7", "--brightness", "100", "--color", "FF8000"];
    let want = extra::RingsWant {
        speed: rings::Percent::new(7),
        brightness: rings::Percent::new(100),
        color: Some(Colour(0xFF_8000)),
        color2: Some(Colour(0xFF)),
        ..want
    };
    assert_eq!(settings(&[&["rings", "set", "comet"], &flags[..]].concat()), Op::RingsSet(want));
    assert_eq!(parse(&args(&["status"])).unwrap(), None);
    for bad in [
        vec!["profile", "get", "3"],
        vec!["profile", "get"],
        vec!["profile", "set", "0", "not json"],
        vec!["settings", "set", "0", "[1]"],
        vec!["settings", "led", "rainbow"],
        vec!["settings", "switch-off"],
        vec!["settings", "switch-off", "set"],
        vec!["settings", "switch-off", "set", "0"],
        vec!["settings", "switch-off", "set", "110"],
        vec!["settings", "switch-off", "set", "1.5"],
        vec!["settings", "switch-off", "set", "-1"],
        vec!["settings", "switch-off", "get", "0"],
        vec!["settings", "home-led"],
        vec!["settings", "home-led", "set", "101"],
        vec!["settings", "home-led", "set", "-1"],
        vec!["settings", "home-led", "set", "off"],
        vec!["settings", "rings"],
        vec!["settings", "rings", "set"],
        vec!["settings", "rings", "set", "off"],
        vec!["settings", "rings", "set", "comet", "--speed"],
        vec!["settings", "rings", "set", "comet", "--speed", "101"],
        vec!["settings", "rings", "set", "comet", "--color", "+12345"],
        vec!["settings", "rings", "set", "comet", "--color", "fff"],
        vec!["settings", "rings", "set", "comet", "--colour", "ffffff"],
        vec!["settings", "rings", "off", "Custom"],
        vec!["settings", "extra"],
        vec!["settings", "extra", "repair", "confirm"],
        vec!["rumble", "test", "256", "0", "100"],
        vec!["rumble", "test", "1", "1", "0"],
        vec!["rumble", "hold", "256", "0"],
        vec!["rumble", "hold", "1", "1", "100"],
        vec!["rumble", "test", "1", "1", "999999"],
        vec!["macro", "read", "0", "4"],
        vec!["macro", "delete", "0", "4"],
        vec!["macro", "delete", "0"],
        vec!["profile", "frobnicate"],
    ] {
        assert_eq!(parse(&args(&bad)).unwrap_err().code, "bad_args", "{bad:?}");
    }
}

// ---- calibration -------------------------------------------------------------------------

fn frame(prefix: &[u8]) -> [u8; 64] {
    let mut r = [0u8; 64];
    r[..prefix.len()].copy_from_slice(prefix);
    r
}

/// The chip samples 32 rest positions before it acks: the wait must survive that, say so to the
/// client while it lasts, and send the start command exactly once (no resend while waiting).
#[test]
fn calibrate_start_waits_for_a_slow_ack_and_reports_centering() {
    let mut f = Fake::new(IMG_17);
    f.silent_polls = 4;
    let mut stages = Vec::new();
    let out =
        run(&Op::CalibrateStart(CalTarget::Both), None, &mut f, &mut |p, _, total| stages.push((p.to_string(), total)))
            .unwrap();
    assert_eq!(out.result, json!({"stage": "moving", "target": "both"}));
    assert_eq!(f.sent, vec![frame(&[0x81, 0x04, 0x60, 0, 0, 0, 0, 0, 0xFF, 0xFF])]);
    assert!(stages.len() >= 2 && stages.iter().all(|s| *s == ("centering".to_string(), 0)), "{stages:?}");
}

#[test]
fn calibrate_start_arguments_select_the_target_byte() {
    for (t, arg, name) in [(CalTarget::Sticks, 1, "sticks"), (CalTarget::Triggers, 2, "triggers")] {
        let mut f = Fake::new(IMG_17);
        let out = run_op(&Op::CalibrateStart(t), &mut f).unwrap();
        assert_eq!((f.sent[0][2], f.sent[0][4]), (0x60, arg));
        assert_eq!(out.result["target"], name);
    }
}

/// No ack: stop, say the controller may still be calibrating, never resend.
#[test]
fn calibrate_start_without_ack_fails_loudly_and_does_not_retry() {
    let mut f = Fake::new(IMG_17);
    f.answers_left = Some(0);
    let e = calibrate::start(
        &mut f,
        CalTarget::Both,
        &mut |_, _, _| {},
        Duration::from_millis(30),
        Duration::from_millis(5),
    )
    .unwrap_err();
    assert_eq!(e.code, "device_error");
    assert!(e.msg.contains("calibration mode"), "{}", e.msg);
    assert_eq!(f.sent.len(), 1);
}

#[test]
fn calibrate_save_sends_61_with_the_sessions_target_and_accepts_status_05() {
    let mut f = Fake::new(IMG_17);
    let out = run_op(&Op::CalibrateSave(Some(CalTarget::Triggers)), &mut f).unwrap();
    assert_eq!(f.sent, vec![frame(&[0x81, 0x04, 0x61, 0, 2, 0, 0, 0, 0xFF, 0xFF])]);
    assert_eq!(out.result, json!({"saved": true, "target": "triggers"}));
}

#[test]
fn calibrate_abort_sends_nothing() {
    let mut f = Fake::new(IMG_17);
    run_op(&Op::CalibrateAbort, &mut f).unwrap();
    assert!(f.sent.is_empty(), "abort must not touch the controller");
}

#[test]
fn firmware_parse_shapes() {
    assert_eq!(parse(&args(&["firmware"])).unwrap(), Some(Op::Firmware));
    assert_eq!(parse(&args(&["firmware", "compare"])).unwrap(), Some(Op::FirmwareCompare));
    // Without a flag nothing is written, and every flag has to be asked for.
    let install = |flags: &[&str]| match parse(&args(&[&["firmware", "install", "00ff"], flags].concat())) {
        Ok(Some(Op::FirmwareInstall(i))) => {
            assert_eq!(i.file, [0, 0xFF]);
            (i.confirm, i.allow_same_or_older, i.allow_modified)
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(install(&[]), (false, false, false));
    assert_eq!(install(&["--confirm"]), (true, false, false));
    assert_eq!(install(&["--allow-modified", "--confirm"]), (true, false, true));
    assert_eq!(install(&["--allow-same-or-older"]), (false, true, false));
    let functions = |flags: &[&str]| match parse(&args(&[&["firmware", "install", "00ff"], flags].concat())) {
        Ok(Some(Op::FirmwareInstall(i))) => i.functions.iter().map(|m| m.name).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert!(functions(&["--confirm"]).is_empty(), "only if they are asked for by name");
    assert_eq!(functions(&["--with", "switch-off", "--confirm"]), ["switch-off"]);
    let several = functions(&["--with", "rings", "--confirm", "--with", "home-led", "--with", "switch-off"]);
    assert_eq!(several, ["rings", "home-led", "switch-off"]);
    let recover = |rest: &[&str]| match parse(&args(&[&["firmware", "recover"], rest].concat())) {
        Ok(Some(op @ Op::FirmwareRecover(_))) if op.is_update() => op,
        other => panic!("{other:?}"),
    };
    let want = |file, confirm| Op::FirmwareRecover(update::Recover { file, confirm });
    assert_eq!(recover(&[]), want(None, false));
    assert_eq!(recover(&["--confirm"]), want(None, true));
    assert_eq!(recover(&["00ff"]), want(Some(vec![0, 0xFF]), false));
    assert_eq!(recover(&["00ff", "--confirm"]), want(Some(vec![0, 0xFF]), true));
    let large = "00".repeat(UpdateFile::MAX_LEN + 1);
    for bad in [
        vec!["firmware", "update"],
        vec!["firmware", "compare", "x"],
        vec!["firmware", "install"],
        vec!["firmware", "install", "/etc/passwd"],
        vec!["firmware", "install", &large],
        vec!["firmware", "install", "00", "--force"],
        vec!["firmware", "install", "00", "--with"],
        vec!["firmware", "install", "00", "--with", "--confirm"],
        vec!["firmware", "install", "00", "--with", "turbo"],
        vec!["firmware", "recover", "00", "--with", "switch-off"],
        vec!["firmware", "recover", "--force"],
        vec!["firmware", "recover", "/etc/passwd"],
        vec!["firmware", "recover", "--confirm", "00"],
        vec!["firmware", "recover", "00", "00", "--confirm"],
    ] {
        assert_eq!(parse(&args(&bad)).unwrap_err().code, "bad_args", "{bad:?}");
    }
}

/// The bootloader has no report ids. Without the 0 in front the kernel would take the first byte for one.
#[test]
fn a_packet_for_the_bootloader_gets_a_zero_in_front() {
    let (ours, mut theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    let mut t = BootTransport(HidrawTransport(File::from(std::os::fd::OwnedFd::from(ours))));
    let report = eightbitdo_proto::update::boot::leave().report;
    t.send(&report).unwrap();
    let mut got = [0xEE; 100];
    let n = io::Read::read(&mut theirs, &mut got).unwrap();
    assert!(n == 65 && got[0] == 0 && got[1..65] == report);
}

#[test]
fn calibrate_parse_shapes() {
    assert_eq!(parse(&args(&["calibrate", "start", "sticks"])).unwrap(), Some(Op::CalibrateStart(CalTarget::Sticks)));
    assert_eq!(parse(&args(&["calibrate", "save"])).unwrap(), Some(Op::CalibrateSave(None)));
    assert_eq!(parse(&args(&["calibrate", "abort"])).unwrap(), Some(Op::CalibrateAbort));
    for bad in [
        vec!["calibrate", "start", "left"],
        vec!["calibrate", "start"],
        vec!["calibrate", "save", "x"],
        vec!["calibrate"],
    ] {
        assert_eq!(parse(&args(&bad)).unwrap_err().code, "bad_args", "{bad:?}");
    }
}

// ---- reset -------------------------------------------------------------------------------

#[test]
fn reset_parse_requires_the_literal_confirmation() {
    assert_eq!(parse(&args(&["reset", "--confirm"])).unwrap(), Some(Op::Reset));
    for bad in [vec!["reset"], vec!["reset", "yes"], vec!["reset", "--confirm", "x"]] {
        assert_eq!(parse(&args(&bad)).unwrap_err().code, "bad_args", "{bad:?}");
    }
}

/// After a reset the object holds what a factory-fresh controller holds (img_00: 0xFF) for
/// lighting, motion and macro-bound records; slots are cleared like `profile delete`; the
/// stick calibration frames (60/61) and the firmware's factory commands are never sent.
#[test]
fn reset_restores_the_factory_records_and_sends_only_known_writes() {
    const IMG_00: &[u8] = include_bytes!("../../../proto/tests/fixtures/img_00_R_341.bin");
    let mut f = Fake::new(IMG_17);
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    let up = MacroUpload { slot: 0, index: 1, name: "jump".into(), trigger: Output::P1, file };
    run_op(&Op::MacroUpload(Box::new(up)), &mut f).unwrap();
    f.sent.clear();
    let before = f.obj;

    let out = run_op(&Op::Reset, &mut f).unwrap();

    assert_eq!(
        out.result,
        json!({"slots_cleared": 3, "led": "Dynamic", "macros_erased": 1, "motion": "off", "active": null, "verified": true})
    );
    let after = f.obj;
    for s in 0..3 {
        let fe = |o: usize, n: usize| after[o..o + n].iter().all(|&b| b == IMG_00[o]);
        for (o, n) in [(1172 + 12 * s, 12), (1208 + 12 * s, 12), (1244 + 16 * s, 16), (1292 + 100 * s, 100)] {
            assert!(fe(o, n), "record at {o}: {:02x?}", &after[o..o + n]);
        }
        assert_eq!(IMG_00[1172 + 12 * s], 0xFF, "the template is the never-written 0xFF");
        for (o, n) in [(4 * s, 4), (116 + 12 * s, 4), (152 + 8 * s, 4), (176 + 8 * s, 4), (200 + 8 * s, 4)] {
            assert_eq!(after[o..o + n], [0; 4], "marker at {o}");
        }
        assert_eq!(after[500 + 216 * s..504 + 216 * s], [0; 4]);
        assert_eq!(after[1148 + 8 * s..1152 + 8 * s], [0; 4]);
        assert_eq!(after[20 + 32 * s..52 + 32 * s], before[20 + 32 * s..52 + 32 * s], "names are left alone");
    }
    assert_eq!(f.led, 2);
    for r in &f.sent {
        assert_eq!(r[0..2], [0x81, 0x04], "only channel 4: no dongle/provisioning commands");
        assert!(matches!(r[2], 0x01 | 0x02 | 0x06 | 0x07 | 0x0D | 0x14 | 0x40 | 0x41), "command {:02x}", r[2]);
        assert!(!matches!(r[2], 0x60 | 0x61), "calibration is not part of a reset");
    }
}

/// Marks slot 1 valid (the fixture holds one profile) and makes slot 0 the active one.
fn second_valid_slot(f: &mut Fake) -> u8 {
    f.obj[4..8].copy_from_slice(&eightbitdo_proto::profile::ENABLE_FLAG.to_le_bytes());
    f.obj[18..20].copy_from_slice(&0u16.to_le_bytes());
    assert!(f.config().slots[0].marker.is_enabled() && f.config().slots[1].marker.is_enabled());
    1
}

fn activate_op(slot: Option<u8>, persist: bool) -> Op {
    Op::ProfileActivate { slot, persist }
}

/// Without --persist the switch must never reach flash: no bank select, no commit. Exactly
/// enter, header read, the 2-byte write, `0D`, leave.
#[test]
fn activate_without_persist_sends_no_commit() {
    let mut f = Fake::new(IMG_17);
    let target = second_valid_slot(&mut f);
    let out = run_op(&activate_op(Some(target), false), &mut f).unwrap();
    let expected = [
        commands::enter_config().report,
        commands::read_header()[0].report,
        commands::set_active_slot(Some(target)).report,
        commands::active_slot_get().report,
        commands::leave_config().report,
    ];
    assert_eq!(f.sent, expected);
    assert_eq!(out.result, json!({"active": target, "persisted": false, "verified": true}));
    assert_eq!(out.active, Some(u16::from(target)));
    assert!(f.sent.iter().all(|r| r[2] != 0x06 && r[2] != 0x14), "nothing may be committed");
}

/// With --persist the bank must be the one of the working copy, or the profile lands in the other
/// mode's flash store.
#[test]
fn activate_with_persist_selects_the_bank_then_commits() {
    for bank in [GamepadMode::Windows, GamepadMode::Android] {
        let mut f = Fake::new(IMG_17);
        f.restart(bank.raw() as u8);
        let out = run_op(&activate_op(None, true), &mut f).unwrap();
        let expected = [
            commands::enter_config().report,
            commands::read_header()[0].report,
            commands::set_active_slot(None).report,
            commands::active_slot_get().report,
            commands::commit(bank).unwrap()[0].report,
            commands::commit(bank).unwrap()[1].report,
            commands::leave_config().report,
        ];
        assert_eq!(f.sent, expected);
        assert_eq!(&f.sent[4][..6], &[0x81, 0x04, 0x14, 0x00, bank.raw() as u8, 0x00]);
        assert_eq!(out.result, json!({"active": null, "persisted": true, "verified": true}));
        assert_eq!(f.config().cur_slot, 3);
    }
}

/// An empty slot would only fall back to defaults: refuse, write nothing, leave config mode.
#[test]
fn activating_an_empty_slot_is_refused_without_writing() {
    let mut f = Fake::new(IMG_17);
    let empty = (0..3u8).find(|&n| !f.config().slots[usize::from(n)].marker.is_enabled()).expect("an empty slot");
    let before = f.obj;
    let err = run_op(&activate_op(Some(empty), true), &mut f).unwrap_err();
    assert_eq!(err.code, "bad_args");
    assert_eq!(f.obj, before);
    assert!(f.sent.iter().all(|r| r[2] != 0x01 && r[2] != 0x06 && r[2] != 0x14));
    assert_eq!(f.sent.last().unwrap(), &commands::leave_config().report);
}

/// If `0D` does not report what was written, say so and do not burn a flash cycle on it.
#[test]
fn a_0d_mismatch_is_unverified_and_not_committed() {
    let mut f = Fake::new(IMG_17);
    f.drop_writes = true;
    let target = second_valid_slot(&mut f);
    let out = run_op(&activate_op(Some(target), true), &mut f).unwrap();
    assert_eq!(out.result["verified"], false);
    assert_eq!(out.result["persisted"], false);
    assert!(f.sent.iter().all(|r| r[2] != 0x06), "no commit after a failed read-back");
}

#[test]
fn activate_arguments() {
    let p = |a: &[&str]| parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(p(&["profile", "activate", "1"]).unwrap(), Some(activate_op(Some(1), false)));
    assert_eq!(p(&["profile", "activate", "none", "--persist"]).unwrap(), Some(activate_op(None, true)));
    for bad in [&["profile", "activate"][..], &["profile", "activate", "3"], &["profile", "activate", "1", "x"]] {
        assert_eq!(p(bad).unwrap_err().code, "bad_args");
    }
}

pub fn commits(f: &Fake) -> usize {
    f.sent.iter().filter(|r| r[2] == 0x06).count()
}

/// Why: with the cable in and the switch at BT, a save used to put the Bluetooth profiles over the ones
/// for 2.4 GHz (#93). Another program may have selected the wrong store just before.
#[test]
fn every_commit_goes_to_the_store_of_the_working_copy() {
    let sticks = |n: u8| json!({"sticks": {"left_start": n}});
    let (img, known) = (Fake::new(IMG_02), |f: &Fake| Some(f.config()));
    let ops = [
        Op::ProfileSet(0, Box::new(sticks_slot(&img))),
        Op::ProfileDelete(0),
        Op::ProfileDelete(1),
        Op::SettingsSet(0, sticks(40)),
        Op::SettingsCommit,
        activate_op(Some(0), true),
        activate_op(None, true),
        Op::Reset,
    ];
    for bank in [1u8, 3] {
        for op in &ops {
            for quick in [false, true] {
                let mut f = Fake::new(IMG_02);
                f.restart(bank);
                f.obj[18] = 0; // an active slot, also as something not yet saved
                f.selected = 4 - bank;
                let known = known(&f).filter(|_| quick);
                run(op, known.as_ref(), &mut f, &mut |_, _, _| {}).unwrap();
                assert_eq!({ f.obj }, *f.store(bank), "{op:?} in bank {bank}");
                assert_eq!(f.store(4 - bank)[..], IMG_02[..], "{op:?} in bank {bank}");
                let commit = f.sent.iter().position(|r| r[2] == 0x06).unwrap();
                assert_eq!(f.sent[commit - 1][2..6], [0x14, 0, bank, 0], "right before it");
                assert_eq!(commits(&f), 1);
            }
        }
    }
}

/// Why: a guess could cost the profiles of the other store.
#[test]
fn nothing_is_written_if_the_store_is_unknown() {
    for op in [
        Op::ProfileDelete(0),
        Op::SettingsSet(0, json!({"sticks": {"left_start": 40}})),
        Op::SettingsCommit,
        activate_op(Some(0), true),
        Op::Reset,
    ] {
        let mut f = Fake::new(IMG_02);
        f.obj[16] = 0;
        let e = run_op(&op, &mut f).unwrap_err();
        assert!(e.msg.contains("bank 0"), "{e:?}");
        assert!(f.sent.iter().all(|r| !matches!(r[2], 0x01 | 0x06)), "{op:?}");
    }
}

/// Deleting the active profile must not leave cur_slot pointing at it: a slot created there later
/// would silently become active. One commit persists the delete and the switch to "No profile".
#[test]
fn deleting_the_active_slot_switches_to_none_in_the_same_commit() {
    let mut f = Fake::new(IMG_17);
    f.obj[18..20].copy_from_slice(&0u16.to_le_bytes());
    assert!(f.config().slots[0].marker.is_enabled());
    f.sent.clear();
    let out = run_op(&Op::ProfileDelete(0), &mut f).unwrap();
    assert_eq!(out.result["active"], Value::Null);
    assert_eq!(out.result["verified"], true);
    assert_eq!(f.config().cur_slot, 3);
    assert_eq!(out.active, Some(6), "0D answers 6 for none");
    assert_eq!(out.config.unwrap().cur_slot, 3);
    assert_eq!(commits(&f), 1);
    let set = commands::set_active_slot(None).report;
    assert_eq!(f.sent.iter().filter(|r| **r == set).count(), 1);
}

#[test]
fn deleting_an_inactive_slot_leaves_cur_slot_alone() {
    let mut f = Fake::new(IMG_17);
    second_valid_slot(&mut f);
    f.obj[18..20].copy_from_slice(&1u16.to_le_bytes());
    f.sent.clear();
    let out = run_op(&Op::ProfileDelete(0), &mut f).unwrap();
    assert_eq!(f.config().cur_slot, 1);
    assert!(out.result.get("active").is_none());
    assert_eq!(out.active, None);
    let set = commands::set_active_slot(None).report;
    assert!(f.sent.iter().all(|r| *r != set));
    assert_eq!(commits(&f), 1);
}

#[test]
fn reset_ends_with_no_active_profile() {
    let mut f = Fake::new(IMG_17);
    f.obj[18..20].copy_from_slice(&0u16.to_le_bytes());
    let out = run_op(&Op::Reset, &mut f).unwrap();
    assert_eq!(f.config().cur_slot, 3);
    assert_eq!(out.active, Some(6));
    assert_eq!(out.result["verified"], true);
}

/// Why: with `--live` a colour is tried out without wearing the flash. The controller's working copy
/// has it (read back), the flash does not, and nothing outside the record is written.
#[test]
fn a_live_setting_reaches_the_working_copy_but_not_the_flash() {
    let known = Fake::new(IMG_02).config();
    let args = ["settings", "set", "0", r#"{"hotwheel":{"speed":9}}"#, "--live"].map(String::from);
    let op = parse(&args).unwrap().unwrap();
    // Also as the first command, before the daemon has read the configuration.
    for known in [Some(&known), None] {
        let mut f = Fake::new(IMG_02);
        let out = run(&op, known, &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!((&out.result["verified"], out.uncommitted), (&json!(true), true));
        assert_eq!((f.config().slots[0].hotwheel.speed, commits(&f)), (9, 0));
        assert_eq!(f.flash, IMG_02);
        assert_eq!(f.sent.last().unwrap()[2..5], [0x07, 0, 1], "config mode is left as usual");
        let record = RecordKind::Hotwheel.offset(0)..RecordKind::Hotwheel.offset(0) + RecordKind::Hotwheel.size();
        assert!((0..OBJECT_LEN).all(|i| record.contains(&i) || f.obj[i] == IMG_02[i]));
        run(&Op::SettingsCommit, None, &mut f, &mut |_, _, _| {}).unwrap();
        assert_eq!(f.flash, f.obj);
    }
}

#[test]
fn live_settings_arguments() {
    let p = |a: &[&str]| parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let hold = |a: &[&str]| match p(a) {
        Ok(Some(Op::SettingsTry { hold, .. })) => Some(hold),
        _ => None,
    };
    assert_eq!(hold(&["settings", "set", "0", "{}", "--live"]), Some(false));
    assert_eq!(hold(&["settings", "set", "0", "{}", "--no-commit"]), Some(true));
    assert_eq!(p(&["settings", "set", "0", "{}"]), Ok(Some(Op::SettingsSet(0, json!({})))));
    assert_eq!(p(&["settings", "commit"]), Ok(Some(Op::SettingsCommit)));
    for bad in [&["settings", "set", "0", "--live"][..], &["settings", "set", "0", "{}", "--later"]] {
        assert_eq!(p(bad).unwrap_err().code, "bad_args", "{bad:?}");
    }
}

/// Sends the commands of a client one by one, like it: the first error ends it.
fn send_all(f: &mut Fake, commands: &[Vec<String>]) -> Vec<Option<Value>> {
    let mut replies = Vec::new();
    for c in commands {
        replies.push(run_op(&parse(c).unwrap().unwrap(), f).ok().map(|o| o.result));
        if replies.last() == Some(&None) {
            break;
        }
    }
    replies
}

fn read_backup(f: &mut Fake) -> Backup {
    let ask = |f: &mut Fake, a: &[&str]| send_all(f, &[args(a)]).remove(0).unwrap();
    let reading = Reading::start(&ask(f, &["profile", "get", "all"]), None).unwrap();
    let steps: Vec<Value> = send_all(f, &reading.commands()).into_iter().map(Option::unwrap).collect();
    let led = ask(f, &["settings", "led", "get"]);
    Backup::new(reading.finish(&steps).unwrap(), &led, "ultimate2", None, std::time::UNIX_EPOCH).unwrap()
}

/// Why: a restore is many writes, and the cable can be pulled at any of them. Whatever the controller has
/// then, in use or after switching it off, a slot must hold the old profile, or the new one with every macro
/// playing its own steps or shown as incomplete, or nothing. Restoring once more must repair all of it.
#[test]
fn a_restore_that_breaks_off_anywhere_leaves_no_half_profile_that_looks_whole() {
    let step = |ms| macros::MacroStep { ms, keys: 0x10, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    let upload = |slot, index, n: usize| {
        let file = MacroFile { cycles: 0, interval_ms: 9, steps: vec![step(100 * (n as u16)); n] };
        let up = MacroUpload { slot, index, name: format!("m{n}"), trigger: Output::P1, file };
        vec!["macro".into(), "upload".into(), serde_json::to_string(&up).unwrap()]
    };
    let set = |f: &Fake, name: &str, start: u8| {
        let mut s = f.config().slots[0].clone();
        (s.marker, s.name) = (Marker::ENABLED, eightbitdo_proto::profile::Name::new(name).unwrap());
        (s.sticks.left_start, s.dynamic.colour.0, s.x_rumble.left_end) = (start, u32::from(start), start);
        (s.macros.marker, s.macros.records) = (Marker::DELETED, [MacroRecord::UNUSED; MACROS_PER_SLOT]);
        serde_json::to_string(&s).unwrap()
    };
    // What the backup is of: profiles in 0 and 1, the second is active.
    let mut source = Fake::new(IMG_17);
    let (a, b) = (set(&source, "New A", 11), set(&source, "New B", 12));
    let setup = [
        args(&["profile", "set", "0", &a]),
        args(&["profile", "set", "1", &b]),
        upload(0, 0, 4),
        upload(0, 2, 9),
        upload(1, 0, 2),
        args(&["profile", "delete", "2"]),
        args(&["settings", "led", "hotwheel"]),
        args(&["profile", "activate", "1", "--persist"]),
    ];
    assert!(send_all(&mut source, &setup).iter().all(Option::is_some));
    let file = Backup::parse(read_backup(&mut source).to_text().as_bytes()).unwrap();
    // What it is restored over: other profiles in 0 and 2, with other macros; 1 is empty.
    let mut start = Fake::new(IMG_17);
    let (a, c) = (set(&start, "Old A", 21), set(&start, "Old C", 23));
    let setup = [
        args(&["profile", "set", "0", &a]),
        args(&["profile", "delete", "1"]),
        args(&["profile", "set", "2", &c]),
        upload(0, 0, 5),
        upload(0, 1, 3),
        args(&["profile", "activate", "0", "--persist"]),
    ];
    assert!(send_all(&mut start, &setup).iter().all(Option::is_some));
    let old = read_backup(&mut start);
    let plan = Restore::new(&old, &file).unwrap();
    start.sent.clear();

    let mut whole = start.clone();
    let replies = send_all(&mut whole, plan.commands());
    let sent: Vec<_> = whole.sent.iter().map(|r| r[2]).enumerate().collect();
    assert!(plan.outcome(&replies.iter().map(Option::as_ref).collect::<Vec<_>>()).complete);
    assert_eq!((read_backup(&mut whole).slots, read_backup(&mut whole).active), (file.slots.clone(), Some(1)));
    whole.restart(3);
    let after = read_backup(&mut whole);
    assert_eq!((&after.slots, after.active, after.led), (&file.slots, Some(1), file.led), "it is in the flash");

    let (mut cuts, mut empty, mut incomplete) = (0, 0, 0);
    // Reading changes nothing; one cut before each of the others and one after it.
    let points = sent.into_iter().filter(|(_, cmd)| *cmd != 0x02);
    for (n, answer_lost) in points.flat_map(|(n, _)| [(n, false), (n, true)]) {
        let at = format!("{n} answers, the next one done: {answer_lost}");
        let mut f = start.clone();
        (f.answers_left, f.answer_lost) = (Some(n), answer_lost);
        let replies = send_all(&mut f, plan.commands());
        let o = plan.outcome(&replies.iter().map(Option::as_ref).collect::<Vec<_>>());
        cuts += 1;
        for (what, image) in [("working copy", f.obj), ("flash", f.flash)] {
            let c = Config::parse(&image);
            for (s, slot) in c.slots.iter().enumerate() {
                let at = format!("{at}: slot {s} ({what})");
                if !slot.marker.is_enabled() {
                    empty += 1;
                    assert!(o.untouched.iter().all(|u| *u != s || old.slots[s].is_none()), "{at}: {o:?}");
                    continue;
                }
                let bare = copy_without_macros(slot);
                let is = |k: &&Kept| {
                    let mut want = copy_without_macros(&k.slot);
                    want.macros.marker = bare.macros.marker;
                    want == bare
                };
                let unsure = o.unsure.contains(&s);
                let k = [&old, &file]
                    .into_iter()
                    .take(if unsure { 1 } else { 2 })
                    .filter_map(|b| b.slots[s].as_ref())
                    .find(is);
                let k = k.unwrap_or_else(|| panic!("{at}: a mixture"));
                for (j, want) in k.steps.iter().enumerate() {
                    let r = &slot.macros.records[j];
                    if want.is_empty() {
                        assert!(!r.is_used() && !r.is_incomplete(), "{at}: macro {j} of nowhere");
                    } else if r.is_incomplete() {
                        assert!(!unsure, "{at}: macro {j} is not as before");
                        incomplete += 1;
                    } else {
                        assert_eq!(usize::from(r.max_steps), want.len(), "{at}: macro {j} is gone unnoticed");
                        let block = &f.macros[&(s as u8, j as u8)];
                        assert_eq!(steps_from_wire(&block[..want.len() * 10]), *want, "{at}: macro {j}");
                    }
                }
            }
        }
        f.answers_left = None;
        let now = read_backup(&mut f);
        for s in o.done.iter() {
            assert_eq!(now.slots[*s], file.slots[*s], "{at}: slot {s} was called restored");
        }
        for s in o.untouched.iter() {
            assert_eq!(now.slots[*s], old.slots[*s], "{at}: slot {s} was called untouched");
        }
        // Again, right away or after switching off and on.
        if n % 2 == 0 {
            f.restart(3);
        }
        let again = Restore::new(&read_backup(&mut f), &file).unwrap();
        assert!(send_all(&mut f, again.commands()).iter().all(Option::is_some), "{at}");
        f.restart(3);
        let end = read_backup(&mut f);
        assert_eq!((end.slots, end.active, end.led), (file.slots.clone(), file.active, file.led), "{at}");
    }
    assert!(cuts > 100 && empty > 100 && incomplete > 100, "{cuts} {empty} {incomplete}");
}
