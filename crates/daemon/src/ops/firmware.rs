//! Which firmware runs, and whether it is the vendor's. Only reads, and only the running image (see
//! [`eightbitdo_proto::firmware`]), so a request without an answer is sent once more.
//!
//! The controller behind the dongle is asked for checksums too (`c3`, about 30 ms per 4 KiB), though the
//! dongle then keeps its USB mode for about 20 s: a controller switched off meanwhile is seen as connected
//! until that is over. Without that, the flash would have to be read itself (`05`): 3206 requests of 46 bytes,
//! at 14 ms about 45 s in which nothing else could be done.

use eightbitdo_proto::commands::{self, DeviceInfo, Request};
use eightbitdo_proto::firmware::{self, Target};
use eightbitdo_proto::ultimate2;
use eightbitdo_proto::update::modules::Contents;
use serde_json::{Value, json};

use super::{OpError, Transport, execute};

pub(super) fn ask(t: &mut dyn Transport, r: Request) -> Result<Vec<u8>, OpError> {
    let mut once = || execute(t, &[r], "firmware", &mut |_, _, _| {}).map(|mut acks| acks.remove(0));
    once().or_else(|_| once())
}

/// The device at the USB port: the dongle, or the controller on the cable.
pub fn attached(t: &mut dyn Transport) -> Result<DeviceInfo, OpError> {
    let info = commands::parse_device_info(&ask(t, commands::device_info())?);
    info.filter(|i| [Target::Dongle.pid(), Target::ControllerOnCable.pid()].contains(&i.pid))
        .ok_or_else(|| OpError::device("the attached device does not say that it is a dongle or a controller"))
}

/// What a device runs, by the checksums of all blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Runs {
    /// The vendor's with these extra functions, or without any the original.
    Known(Contents),
    Modified,
    /// We have no values of this version.
    Unknown,
}

/// What `target` runs, which says that it has `version`.
pub(super) fn runs(t: &mut dyn Transport, target: Target, version: u16) -> Result<Runs, OpError> {
    let Some(blocks) = firmware::original(target, version) else { return Ok(Runs::Unknown) };
    let refused = || OpError::device("the firmware could not be read");
    // The values are of this device only.
    let id = firmware::read(target, firmware::PRODUCT_ID_AT, 2).ok_or_else(refused)?;
    if firmware::parse_read(&ask(t, id)?) != Some(&target.pid().to_le_bytes()) {
        return Err(OpError::device("another device answers"));
    }
    let mut sums = Vec::with_capacity(blocks.len());
    for b in &blocks {
        let r = firmware::checksum(target, b.address, b.len).ok_or_else(refused)?;
        sums.push(firmware::parse_checksum(&ask(t, r)?).ok_or_else(refused)?);
    }
    if let Some(has) = firmware::recognise(target, version, &sums) {
        return Ok(Runs::Known(has));
    }
    for (b, _) in blocks.iter().zip(&sums).filter(|(b, sums)| b.sums != **sums) {
        eprintln!("8bitdo4linux: firmware of {target:?}: the block at {:#x} is not the original", b.address);
    }
    Ok(Runs::Modified)
}

/// `version` and `beta` of a device, and what [`runs`] says; the flag tells whether it could be read.
fn result(t: &mut dyn Transport, target: Target, version: u16, beta: bool) -> (Value, bool) {
    // A beta has the number of the version it leads to.
    let r = if beta { Ok(Runs::Unknown) } else { runs(t, target, version) };
    let text = match &r {
        Ok(Runs::Known(has)) if has.functions.is_empty() => "original",
        Ok(Runs::Known(_)) => "extended",
        Ok(Runs::Modified) => "modified",
        Ok(Runs::Unknown) => "unknown",
        Err(e) => {
            eprintln!("8bitdo4linux: firmware of {target:?}: {}", e.msg);
            "failed"
        }
    };
    let mut v = json!({"version": ultimate2::firmware_string(version), "result": text});
    if let (Ok(Runs::Known(has)), "extended") = (&r, text) {
        v["functions"] = has.functions.iter().map(|m| m.name).collect();
        v["older"] = has.outdated().map(|m| m.name).collect();
    }
    (v, r.is_ok())
}

/// Compares the running firmware of the controller, and of the dongle if there is one.
pub fn compare(t: &mut dyn Transport) -> Result<Value, OpError> {
    let here = attached(t)?;
    if here.pid == Target::ControllerOnCable.pid() {
        let (controller, _) = result(t, Target::ControllerOnCable, here.firmware, here.beta);
        return Ok(json!({"controller": controller, "dongle": null}));
    }
    let behind = ask(t, commands::status()).ok().and_then(|r| ultimate2::parse_status(&r));
    let (dongle, alive) = result(t, Target::Dongle, here.firmware, here.beta);
    let controller = match behind {
        // A dongle that stopped answering is left alone.
        Some(s) if alive => result(t, Target::ControllerOverDongle, s.firmware, s.beta).0,
        s => json!({"version": s.map(|s| s.firmware_string()), "result": "failed"}),
    };
    Ok(json!({"controller": controller, "dongle": dongle}))
}

#[cfg(test)]
pub mod tests {
    use std::collections::{BTreeSet, VecDeque};
    use std::io;
    use std::time::Duration;

    use super::*;

    const DONGLE: u16 = 0x6013;
    const CONTROLLER: u16 = 0x6012;

    /// A dongle with a controller, or a controller on the cable, with the vendor's firmware.
    pub struct Fake {
        pub attached: u16,
        pub controller: u16,
        pub dongle: u16,
        /// Product id in the image of the controller.
        controller_id: u16,
        pub beta: bool,
        /// It has the switch-off time.
        pub extended: bool,
        /// It has all functions, in version 1.
        pub older: bool,
        /// Blocks of the controller with other content.
        changed: BTreeSet<u32>,
        /// Requests (counted from 0) whose answer is lost, or comes only after the next one.
        lost: BTreeSet<usize>,
        late: BTreeSet<usize>,
        pub silent_from: usize,
        /// The answer to this one says "refused".
        refused: Option<usize>,
        held: Vec<Vec<u8>>,
        queue: VecDeque<Vec<u8>>,
        pub sent: Vec<[u8; 64]>,
    }

    impl Fake {
        pub fn new(attached: u16) -> Fake {
            Fake {
                attached,
                controller: 110,
                dongle: 106,
                controller_id: CONTROLLER,
                beta: false,
                extended: false,
                older: false,
                changed: BTreeSet::new(),
                lost: BTreeSet::new(),
                late: BTreeSet::new(),
                silent_from: usize::MAX,
                refused: None,
                held: Vec::new(),
                queue: VecDeque::new(),
                sent: Vec::new(),
            }
        }

        fn answer(&self, r: &[u8; 64]) -> Vec<u8> {
            let u32_at = |i: usize| u32::from_le_bytes(r[i..i + 4].try_into().unwrap());
            let mut a = vec![0u8; 64];
            if r[1] == 4 {
                a[..6].copy_from_slice(&[2, 4, 4, 0, r[2], r[3]]);
                let here = if self.attached == DONGLE { self.dongle } else { self.controller };
                match (r[2], r[3]) {
                    (0x00, 0x01) => {
                        a[18..20].copy_from_slice(&here.to_le_bytes());
                        a[20] = u8::from(self.beta);
                        a[22..24].copy_from_slice(&self.attached.to_le_bytes());
                    }
                    (0x21, 0x01) => {
                        a[18] = 60;
                        a[19..21].copy_from_slice(&self.controller.to_le_bytes());
                    }
                    other => panic!("not a command for this: {other:x?}"),
                }
                return a;
            }
            // Channel 5 is the attached device, 6 the controller behind the dongle.
            let device = if r[1] == 6 { CONTROLLER } else { self.attached };
            assert!(r[1] == 5 || r[1] == 6 && self.attached == DONGLE);
            a[..5].copy_from_slice(&[2, 5, 0, 0, r[2]]);
            a[6..18].copy_from_slice(&r[6..18]);
            match r[2] {
                0x05 => {
                    assert_eq!((u32_at(14), r[6]), (0x501C, 2));
                    let id = if device == CONTROLLER { self.controller_id } else { device };
                    a[18..20].copy_from_slice(&id.to_le_bytes());
                }
                0xC3 => {
                    let (base, version, target) = match device {
                        CONTROLLER => (0x32000u32, self.controller, Target::ControllerOnCable),
                        _ => (0x13000, self.dongle, Target::Dongle),
                    };
                    let at = base.wrapping_add(u32_at(18));
                    let mut builds = firmware::builds(target, version);
                    let build = if self.older { builds.len() - 1 } else { usize::from(self.extended) };
                    let blocks = builds.remove(if device == CONTROLLER { build } else { 0 }).blocks;
                    let b = blocks.iter().find(|b| (b.address, b.len) == (at, u32_at(22))).expect("a block");
                    let changed = device == CONTROLLER && self.changed.contains(&at);
                    a[18..20].copy_from_slice(&(b.sums.0 ^ u16::from(changed)).to_le_bytes());
                    a[20..24].copy_from_slice(&b.sums.1.to_le_bytes());
                }
                other => panic!("never to be sent: {other:x}"),
            }
            a
        }
    }

    impl Transport for Fake {
        fn send(&mut self, report: &[u8; 64]) -> io::Result<()> {
            let n = self.sent.len();
            self.sent.push(*report);
            let mut a = self.answer(report);
            if self.refused == Some(n) {
                a[2] = 1;
            }
            if self.late.contains(&n) {
                self.held.push(a);
            } else if !self.lost.contains(&n) && n < self.silent_from {
                self.queue.extend(self.held.drain(..));
                self.queue.push_back(a);
            }
            Ok(())
        }
        fn recv(&mut self, _timeout: Duration) -> io::Result<Option<Vec<u8>>> {
            Ok(self.queue.pop_front())
        }
    }

    fn results(f: &mut Fake) -> (Value, Value) {
        let v = compare(f).unwrap();
        (v["controller"]["result"].clone(), v["dongle"]["result"].clone())
    }

    /// The contract with the clients, and every block asked for once on the right channel.
    #[test]
    fn the_original_is_recognised_over_dongle_and_cable() {
        let mut f = Fake::new(DONGLE);
        let want = json!({
            "controller": {"version": "1.10", "result": "original"},
            "dongle": {"version": "1.06", "result": "original"},
        });
        assert_eq!(compare(&mut f).unwrap(), want);
        let sums = |ch| f.sent.iter().filter(|r| r[1] == ch && r[2] == 0xC3).count();
        assert_eq!((sums(5), sums(6), f.sent.len()), (10, 37, 51), "info, status, two ids and the blocks");

        let mut f = Fake::new(CONTROLLER);
        f.controller = 109;
        let want = json!({"controller": {"version": "1.09", "result": "original"}, "dongle": null});
        assert_eq!(compare(&mut f).unwrap(), want);
        assert!(f.sent.iter().all(|r| r[1] != 6));
    }

    /// Our own build must not look like a foreign one, nor like the original. One other block, and nothing is known.
    #[test]
    fn a_firmware_with_extra_functions_is_recognised_by_all_its_blocks() {
        for attached in [DONGLE, CONTROLLER] {
            let mut f = Fake::new(attached);
            f.extended = true;
            let v = compare(&mut f).unwrap();
            let want = json!({"version": "1.10", "result": "extended", "functions": ["switch-off"], "older": []});
            assert_eq!(v["controller"], want);
            for at in [0x5000, 0xB000, 0xF000, 0x28800] {
                f.changed = BTreeSet::from([at]);
                let v = compare(&mut f).unwrap();
                assert_eq!(v["controller"], json!({"version": "1.10", "result": "modified"}), "{at:#x}");
            }
            // Version 1 is ours too, and the client has to know that there is something newer.
            (f.older, f.changed) = (true, BTreeSet::new());
            let want = json!({"version": "1.10", "result": "extended",
                "functions": ["switch-off", "home-led", "rings"], "older": ["home-led", "rings"]});
            assert_eq!(compare(&mut f).unwrap()["controller"], want);
        }
    }

    /// The last block is empty in the original; modified firmware uses it.
    #[test]
    fn one_other_block_is_enough_for_modified() {
        for at in [0x5000, 0x28000, 0x28800] {
            let mut f = Fake::new(DONGLE);
            f.changed.insert(at);
            assert_eq!(results(&mut f), (json!("modified"), json!("original")), "{at:#x}");
        }
    }

    /// Calling a version modified only because we do not know it would be a false alarm.
    #[test]
    fn a_version_without_values_is_unknown_and_not_read() {
        let mut f = Fake::new(DONGLE);
        f.controller = 108;
        assert_eq!(results(&mut f), (json!("unknown"), json!("original")));
        assert!(f.sent.iter().all(|r| r[1] != 6));
        let mut f = Fake::new(CONTROLLER);
        f.beta = true;
        assert_eq!(results(&mut f).0, "unknown", "a beta of 1.10 is not 1.10");
    }

    /// Single answers get lost over the radio, and a late one has the values of another block.
    #[test]
    fn a_lost_or_late_answer_does_not_change_the_result() {
        let mut f = Fake::new(DONGLE);
        f.lost.extend([0, 5, 30]);
        f.late.extend([8, 20]);
        assert_eq!(results(&mut f), (json!("original"), json!("original")));
        assert_eq!(f.sent.len(), 51 + 5, "each of them was asked for once more");
    }

    #[test]
    fn a_reading_that_breaks_off_is_failed_and_ends_at_once() {
        let mut f = Fake::new(DONGLE);
        f.changed.insert(0x5000);
        f.silent_from = 30;
        assert_eq!(results(&mut f), (json!("failed"), json!("original")), "not modified: it was not read completely");
        assert_eq!(f.sent.len(), 32, "one more try, then nothing");

        // Nor is the controller asked through a dongle that does not answer.
        let mut f = Fake::new(DONGLE);
        f.silent_from = 6;
        assert_eq!(results(&mut f), (json!("failed"), json!("failed")));
        assert_eq!(f.sent.len(), 8);

        let mut f = Fake::new(DONGLE);
        f.refused = Some(4);
        assert_eq!(results(&mut f).1, "failed", "a refusal has no values");
    }

    /// Nobody may be told that a firmware was modified because the wrong device answered.
    #[test]
    fn values_are_never_applied_to_another_device() {
        let mut f = Fake::new(DONGLE);
        f.controller_id = DONGLE;
        assert_eq!(results(&mut f), (json!("failed"), json!("original")));
        let mut f = Fake::new(0x6014);
        assert_eq!(compare(&mut f).unwrap_err().code, "device_error");
        assert_eq!(f.sent.len(), 1);
    }
}
