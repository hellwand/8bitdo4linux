//! Intent tests: a fake controller (in-memory configuration object, built from the real device
//! images of crates/proto/tests/fixtures) answers the way the firmware does; the operations must
//! produce exactly the planned reports, never retry, and report read-back mismatches.

use std::collections::{BTreeMap, VecDeque};

use super::*;
use eightbitdo_proto::macros::MacroFile;
use eightbitdo_proto::profile::Output;

const IMG_02: &[u8] = include_bytes!("../../../proto/tests/fixtures/img_02_W_379.bin");
const IMG_17: &[u8] = include_bytes!("../../../proto/tests/fixtures/img_17_R_972.bin");
const JUMP_INI: &[u8] = include_bytes!("../../../proto/tests/fixtures/jump.ini");

struct Fake {
    obj: [u8; OBJECT_LEN],
    macros: BTreeMap<(u8, u8), Vec<u8>>,
    led: u8,
    queue: VecDeque<Vec<u8>>,
    sent: Vec<[u8; 64]>,
    /// Answer this many requests, then go silent.
    answers_left: Option<usize>,
    /// Acknowledge writes but keep nothing (a broken flash).
    drop_writes: bool,
    /// Reports that arrive before the next ack (stale input).
    noise: Vec<Vec<u8>>,
}

impl Fake {
    fn new(image: &[u8]) -> Self {
        Fake {
            obj: image.try_into().unwrap(),
            macros: BTreeMap::new(),
            led: 5,
            queue: VecDeque::new(),
            sent: Vec::new(),
            answers_left: None,
            drop_writes: false,
            noise: Vec::new(),
        }
    }

    fn config(&self) -> Config {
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
            (0x40, 0) => self.led = r[4],
            (0x41, 0) => a[18] = self.led,
            (0x04, 1) => {
                self.macros.insert((r[4], (off / 4096) as u8), vec![0xFF; 4096]);
            }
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
                return Ok(());
            }
            *n -= 1;
        }
        self.queue.extend(self.noise.drain(..));
        let a = self.answer(report);
        self.queue.push_back(a);
        Ok(())
    }
    fn recv(&mut self, _timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        Ok(self.queue.pop_front())
    }
}

fn run_op(op: &Op, f: &mut Fake) -> Result<Outcome, OpError> {
    run(op, f, &mut |_, _, _| {})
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
        reports(&plan::write_plan(&old, &new).steps),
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
    assert_eq!(out.result, json!({"slot": 2, "raw": 2}));
    assert_eq!(f.sent.len(), 3, "enter, one header read, leave");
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
    assert_eq!(parse(&args(&["status"])).unwrap(), None);
    for bad in [
        vec!["profile", "get", "3"],
        vec!["profile", "get"],
        vec!["profile", "set", "0", "not json"],
        vec!["settings", "set", "0", "[1]"],
        vec!["settings", "led", "rainbow"],
        vec!["rumble", "test", "256", "0", "100"],
        vec!["rumble", "test", "1", "1", "0"],
        vec!["rumble", "test", "1", "1", "999999"],
        vec!["macro", "read", "0", "4"],
        vec!["profile", "frobnicate"],
    ] {
        assert_eq!(parse(&args(&bad)).unwrap_err().code, "bad_args", "{bad:?}");
    }
}
