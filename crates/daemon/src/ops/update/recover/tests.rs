//! The repair of a controller in its bootloader against the simulated one, and every fault on the way.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use super::super::sim::{Device, Fault, Sim, image};
use super::super::tests::made_up;
use super::*;

const DONGLE: Target = Target::Dongle;
const BANK_B: usize = 0x32000;

/// What the controller has in it before it gets into the bootloader. It runs, or should run, 1.09.
type Start = fn(&mut Device);

const FINE: Start = |_| {};
/// In the middle of the main image, so that its sum is wrong.
const DAMAGED: Start = |d| d.put(0x9000, &[0x5A; 0x800]);
/// A copy that was not repeated after a power loss: it would read for hours.
const BLANK: Start = |d| d.put(0x5000, &[0xFF; 0x1000]);
/// An update that nobody has checked waits, and it is not complete.
const WAITING: Start = |d| {
    DAMAGED(d);
    d.stage(&made_up(CONTROLLER, 109).0, &[30]);
    d.write_record(0x23800, 109, false);
};
/// The same version is in the bank for updates, but nothing says that it is to be copied.
const OTHER_BANK: Start = |d| {
    DAMAGED(d);
    d.stage(&made_up(CONTROLLER, 109).0, &[]);
};
/// The running firmware is fine, and an incomplete update waits.
const FINE_WAITING: Start = |d| {
    d.stage(&made_up(CONTROLLER, 110).0, &[30]);
    d.write_record(0x23800, 110, false);
};
const STARTS: [Start; 5] = [FINE, DAMAGED, BLANK, WAITING, OTHER_BANK];

struct Case {
    device: Rc<RefCell<Device>>,
    old: Arc<Vec<u8>>,
    new: Arc<Vec<u8>>,
    file: Arc<UpdateFile>,
    /// The running bank as it was.
    before: Vec<u8>,
    events: Vec<(String, usize, usize)>,
}

/// As [`boot::originals`] has them: the rest of the last block, which is empty, counts too.
fn sums_of(image: &[u8]) -> Sums {
    let sums = |b: &[u8]| (crc16_modbus(b), b.iter().map(|&b| u32::from(b)).sum());
    image.chunks(0x1000).chain([&[0xFF; 0x800][..]]).map(sums).collect()
}

/// The made-up images as the known originals.
fn originals() -> &'static [(u16, Sums)] {
    static ALL: std::sync::OnceLock<Vec<(u16, Sums)>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| [109, 110].map(|v| (v, sums_of(image(&made_up(CONTROLLER, v).0)))).to_vec())
}

fn is_change(cmd: &(u8, u8)) -> bool {
    *cmd == (0, 0x03) || *cmd == (0, 0x04)
}

impl Case {
    fn new(start: Start) -> Case {
        Case::with(start, made_up(CONTROLLER, 109).0, made_up(CONTROLLER, 110))
    }

    fn with(start: Start, old: Arc<Vec<u8>>, (new, file): (Arc<Vec<u8>>, Arc<UpdateFile>)) -> Case {
        let mut d = Device::new(CONTROLLER, &old);
        start(&mut d);
        d.enter_bootloader();
        let before = d.flash(0x5000..0x29000).to_vec();
        Case { device: Rc::new(RefCell::new(d)), old, new, file, before, events: vec![] }
    }

    fn run(&mut self, file: bool, confirm: bool, gate: &Gate) -> Result<Value, OpError> {
        let events = &mut self.events;
        let sink: &mut Sink = &mut |phase, done, total| events.push((phase.to_owned(), done, total));
        let file = file.then_some(Ok(&*self.file));
        recover(&mut Sim(self.device.clone()), file, confirm, originals(), gate, sink)
    }

    fn repair(&mut self) -> Result<Value, OpError> {
        let gate = Gate::default();
        assert!(gate.start());
        self.run(true, true, &gate)
    }

    fn leave(&mut self) -> Result<Value, OpError> {
        let gate = Gate::default();
        assert!(gate.start());
        self.run(false, true, &gate)
    }

    fn count(&self, cmd: u8) -> usize {
        self.device.borrow().got.iter().filter(|g| **g == (0, cmd)).count()
    }

    /// Whatever happened: nothing else was written, a damaged firmware was not started, and what the user is told is
    /// true.
    fn check(&self, r: &Result<Value, OpError>, what: &str) {
        let (says, text) = says(r);
        let d = self.device.borrow();
        assert!(d.others_are_untouched(), "{what}: other data was written");
        let same = d.flash(0x5000..0x29000) == self.before;
        let damaged = ![&self.old, &self.new].iter().any(|i| self.before.starts_with(image(i)));
        // The simulator panics if this side writes there; it can only be the copy of the bootloader.
        assert!(same || d.got.contains(&(0, 0x07)), "{what}: the running bank was changed");
        match says.as_str() {
            "installed" | "installed_incomplete" => assert!(d.runs(&self.new) && !d.update_waits(), "{what}"),
            "stopped" | "cancelled" => {
                assert!(same && text.contains("unchanged") && text.contains(ENTER), "{what}: {text}");
                let warns = text.contains("An update from before may still wait");
                assert!(warns || !d.update_waits(), "{what}: {text}");
                assert_eq!(text.contains(NOT_BEFORE), warns || damaged, "{what}: {text}");
                assert!(!warns || !d.got.contains(&(0, 0x03)), "{what}: written while it waits, or a false alarm");
            }
            "unclear" => {
                assert!(same && text.contains(ENTER) && d.got.iter().any(is_change), "{what}: {text}");
                // The bank is right and the record may not be there: this is when a damaged firmware is started.
                assert_eq!(text.contains(NOT_BEFORE), damaged, "{what}: {text}");
            }
            "bootloader" => {
                assert!(d.bootloader && d.update_waits() && text.contains(update::RESCUE), "{what}: {text}")
            }
            "unknown" => assert!(text.contains(update::RESCUE) && d.got.contains(&(0, 0x07)), "{what}: {text}"),
            "update_refused" => assert!(same && !d.got.iter().any(is_change), "{what}: {text}"),
            other => panic!("{what}: {other}: {text}"),
        }
    }
}

/// The state, or the code of an error, and the text.
fn says(r: &Result<Value, OpError>) -> (String, String) {
    match r {
        Ok(v) => (v["state"].as_str().unwrap().to_owned(), v["text"].as_str().unwrap().to_owned()),
        Err(e) => (e.code.to_owned(), e.msg.clone()),
    }
}

#[test]
fn a_controller_is_repaired_from_every_state() {
    for (i, start) in STARTS.into_iter().enumerate() {
        let mut c = Case::new(start);
        let r = c.repair();
        assert_eq!(says(&r).0, "installed", "start {i}: {r:?}");
        c.check(&r, &format!("start {i}"));
        let r = r.unwrap();
        assert_eq!((&r["target"], &r["to"]), (&json!("controller"), &json!("1.10")));
        assert_eq!(r["from"], if i == 0 { json!("1.09") } else { Value::Null });
        let mut phases: Vec<&str> = c.events.iter().map(|(p, ..)| p.as_str()).collect();
        phases.dedup();
        assert_eq!(phases, ["check", "transfer", "verify", "installing", "restarting", "compare"]);
    }
}

/// The order is what makes it safe: no old record while the bank is written, and no new one before all was read back.
#[test]
fn the_record_goes_first_and_comes_last() {
    let mut c = Case::new(WAITING);
    assert_eq!(says(&c.repair()).0, "installed");
    let got = c.device.borrow().got.clone();
    let mut order: Vec<u8> = got.iter().filter(|g| g.0 == 0).map(|g| g.1).collect();
    order.dedup();
    let blocks = [[0x04, 0x03]; 36].concat();
    let want = [&[0x08, 0x05, 0x04, 0x05][..], &blocks, &[0x05, 0x04, 0x03, 0x05, 0x07]].concat();
    assert_eq!(order, want);
    assert_eq!((c.count(0x04), c.count(0x07)), (39, 1));
}

/// Also if the bootloader calls it erased, as it does with everything it leaves out: with the record of before, the
/// next start would install half a bank.
#[test]
fn nothing_is_written_while_an_old_update_waits() {
    let mut c = Case::new(WAITING);
    c.device.borrow_mut().ignores_erase = true;
    let r = c.repair();
    c.check(&r, "the record cannot be erased");
    assert_eq!(says(&r).0, "stopped");
    assert_eq!((c.count(0x04), c.count(0x03)), (3, 0));
    assert!(c.device.borrow().update_waits());
}

/// Without a file the command refuses to leave while an update waits, so it must not be offered as a way out.
#[test]
fn while_an_update_waits_the_old_firmware_is_not_offered() {
    let mut c = Case::new(FINE_WAITING);
    c.device.borrow_mut().ignores_erase = true;
    let r = c.repair();
    c.check(&r, "the record cannot be erased");
    let (state, text) = says(&r);
    assert!(state == "stopped" && !text.contains("recover --confirm"), "{text}");
    assert_eq!(says(&c.leave()).0, "update_refused");
}

/// Somebody who only looks at a controller that works must not be told that it may not be started any more.
#[test]
fn a_failed_look_does_not_forbid_to_start_a_good_controller() {
    for (file, confirm) in [(false, false), (false, true), (true, true)] {
        let mut c = Case::new(FINE);
        c.device.borrow_mut().fails_at(20, Fault::Silent);
        let gate = Gate::default();
        assert!(gate.start());
        let text = match c.run(file, confirm, &gate) {
            Ok(v) => v["checks"].to_string(),
            Err(e) => e.msg,
        };
        assert!(text.contains("could not be read") && text.contains("Nothing was changed"), "{text}");
        assert!(text.contains(leave_bootloader(CONTROLLER)) && !text.contains(NOT_BEFORE), "{text}");
    }
}

/// A half-written second chip can keep the controller from starting, and the same version never writes it again: without
/// this the user would repeat the same file for ever.
#[test]
fn if_the_same_version_does_not_start_the_other_one_is_named() {
    let end = |version: u16, file: bool| {
        let new = || Case::with(FINE, made_up(CONTROLLER, version).0, made_up(CONTROLLER, 110));
        let run = |c: &mut Case| says(&if file { c.repair() } else { c.leave() });
        let mut c = new();
        run(&mut c);
        let restart = c.device.borrow().got.iter().position(|g| *g == (0, 0x07)).unwrap();
        let mut c = new();
        // Stands for a controller that does not come back.
        c.device.borrow_mut().fails_at(restart, Fault::PowerLoss { half: false });
        let (state, text) = run(&mut c);
        assert_eq!(state, "unknown", "{text}");
        text.contains(OTHER_VERSION)
    };
    assert!(end(110, true) && end(110, false));
    assert!(!end(109, true), "here the version changes, and the chip is written");
}

/// The default must be safe to try at any time.
#[test]
fn without_confirm_nothing_but_reading_happens() {
    for start in STARTS {
        for file in [true, false] {
            let mut c = Case::new(start);
            let r = c.run(file, false, &Gate::default()).unwrap();
            assert_eq!(r["state"], "checked");
            assert_eq!(r["ready"], file || start as usize == FINE as usize, "{r}");
            assert!(c.device.borrow().got.iter().all(|g| matches!(g, (0, 0x08 | 0x05))));
            assert!(c.device.borrow().bootloader);
        }
    }
}

/// Command 7 with a damaged image comes right back or starts it, and with a waiting update it installs what nobody has
/// looked at.
#[test]
fn it_only_leaves_with_an_original_and_nothing_waiting() {
    let mut c = Case::new(FINE);
    let flash = c.device.borrow().flash(0..0x80000).to_vec();
    let r = c.leave();
    let (state, text) = says(&r);
    assert!(state == "left" && text.contains("1.09"), "{text}");
    assert!(c.device.borrow().runs(&c.old) && c.device.borrow().flash(0..0x80000) == flash);
    assert!(c.device.borrow().got.iter().all(|g| !is_change(g)));

    for (start, why) in [
        (FINE_WAITING, "an update is waiting"),
        (WAITING, "an update is waiting"),
        (DAMAGED, "damaged or not a known original"),
        (BLANK, "damaged or not a known original"),
        (|d| d.put(0x28900, &[0]), "damaged or not a known original"),
    ] as [(Start, &str); 5]
    {
        let mut c = Case::new(start);
        let (state, text) = says(&c.leave());
        assert!(state == "update_refused" && text.contains(why) && text.contains("8BitDo's file"), "{state}: {text}");
        assert_eq!(c.count(0x07), 0);
    }
}

/// How it ends when the restart is not as it should be.
#[test]
fn the_end_of_leaving_is_told() {
    let end = |set: Start| {
        let mut c = Case::new(FINE);
        set(&mut c.device.borrow_mut());
        says(&c.leave())
    };
    let (state, text) = end(|d| d.buttons_are_pressed = true);
    assert!(state == "bootloader" && text.contains("Let go of LB and RB"), "{text}");
    let (state, text) = end(|d| d.ignores_restart = true);
    assert!(state == "bootloader" && text.contains("still in its bootloader"), "{text}");
    let (state, text) = end(|d| d.second_chip = false);
    assert!(state == "left_incomplete" && text.contains("the other version"), "{text}");
}

/// The dongle has the same USB id. Its factory calibration, which nothing brings back, is where the controller has its
/// running firmware.
#[test]
fn a_dongle_is_refused_after_one_question() {
    for file in [true, false] {
        let mut c = Case::new(FINE);
        *c.device.borrow_mut() = Device::new(DONGLE, &made_up(DONGLE, 104).0);
        c.device.borrow_mut().enter_bootloader();
        let gate = Gate::default();
        assert!(gate.start());
        let e = c.run(file, true, &gate).unwrap_err();
        assert!(e.code == "update_refused" && e.msg.contains("this is a dongle"), "{}", e.msg);
        assert_eq!(c.device.borrow().got, [(0, 0x08)]);
    }
}

#[test]
fn what_is_not_right_is_refused_before_the_first_packet() {
    let run = |c: &Case, file: Option<Result<&UpdateFile, FileError>>| {
        let r = recover(&mut Sim(c.device.clone()), file, true, originals(), &Gate::default(), &mut |_, _, _| {});
        assert!(c.device.borrow().got.is_empty());
        r.unwrap_err().msg
    };
    let c = Case::new(DAMAGED);
    assert!(run(&c, Some(Err(FileError::Unknown))).contains("not one of the original firmware files"));
    assert!(run(&c, Some(Ok(&made_up(DONGLE, 106).1))).contains("this file is for the dongle"));
    // A controller that runs is updated the normal way.
    c.device.borrow_mut().put(0x5000, image(&c.old));
    c.device.borrow_mut().power_on();
    let msg = run(&c, Some(Ok(&c.file)));
    assert!(msg.contains("no controller is in its bootloader") && msg.contains(ENTER), "{msg}");
}

/// Nobody would know which one is meant, and after the restart another controller would be taken for this one.
#[test]
fn it_must_be_the_only_device() {
    struct With(Sim, Vec<Kind>);
    impl Bus for With {
        fn nodes(&mut self) -> Vec<Node> {
            let others = self.1.iter().map(|&kind| Node { path: "/nowhere/hidraw9".into(), sysdev: "b".into(), kind });
            self.0.nodes().into_iter().chain(others).collect()
        }
        fn open(&mut self, n: &Node) -> Result<Box<dyn Transport>, String> {
            assert_ne!(n.sysdev, *"b", "another device was opened");
            self.0.open(n)
        }
        fn pause(&mut self, time: Duration) {
            self.0.pause(time);
        }
        fn elapsed(&self) -> Duration {
            self.0.elapsed()
        }
    }
    for (other, fine) in [(Kind::Config, false), (Kind::Bootloader, false), (Kind::Idle, true)] {
        let c = Case::new(DAMAGED);
        let bus = &mut With(Sim(c.device.clone()), vec![other]);
        let r = recover(bus, Some(Ok(&c.file)), false, originals(), &Gate::default(), &mut |_, _, _| {}).unwrap();
        assert_eq!(r["ready"], fine, "{other:?}: {r}");
        assert_eq!(c.device.borrow().got.is_empty(), !fine);
    }
}

/// Which packets the faults are tried at: all, or those at both ends of every phase and some in between.
fn places(start: Start, all: bool) -> (Vec<usize>, usize) {
    let mut c = Case::new(start);
    assert_eq!(says(&c.repair()).0, "installed");
    let got = &c.device.borrow().got;
    let restart = got.iter().position(|g| *g == (0, 0x07)).unwrap();
    let first = got.iter().position(is_change).unwrap();
    // The bank: every block has an erase, 89 whole packets and a rest, the last one ends in the middle.
    let (filled, last) = (first + 4 + 35 * 91 + 1 + 45, restart - 5);
    let edges = [0, 4, first, first + 3, filled, last, restart, got.len() - 1];
    let near = |n: &usize| edges.iter().any(|e| e.abs_diff(*n) <= 3);
    ((0..got.len()).filter(|n| all || near(n) || n % 1499 == 0).collect(), restart)
}

/// Every fault at these packets; then into the bootloader and the same command again.
fn every_fault(start: Start, all: bool) -> BTreeMap<String, usize> {
    let (places, restart) = places(start, all);
    let ends = Mutex::new(BTreeMap::new());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(&n) = places.get(i / Fault::ALL.len()) else { return };
                    let fault = Fault::ALL[i % Fault::ALL.len()];
                    let what = format!("{fault:?} at packet {n} (restart at {restart})");
                    let mut c = Case::new(start);
                    c.device.borrow_mut().fails_at(n, fault);
                    let r = c.repair();
                    let state = says(&r).0;
                    c.check(&r, &what);
                    let small = matches!(
                        fault,
                        Fault::LostReply | Fault::LostRequest | Fault::LateReply | Fault::BadWrite { always: false }
                    );
                    if small && (n, fault) == (restart, Fault::LostRequest) {
                        assert_eq!(state, "bootloader", "{what}");
                    } else if small {
                        assert_eq!(state, "installed", "{what}: {r:?}");
                    }
                    // With the cable only pulled it is still in the bootloader.
                    let pulled = matches!(fault, Fault::Unplugged { .. }) && c.device.borrow().bootloader;
                    if pulled {
                        c.device.borrow_mut().plug_in();
                    } else {
                        c.device.borrow_mut().enter_bootloader();
                    }
                    if fault != (Fault::BadWrite { always: true }) {
                        c.device.borrow_mut().got.clear();
                        c.before = c.device.borrow().flash(0x5000..0x29000).to_vec();
                        let again = c.repair();
                        assert_eq!(says(&again).0, "installed", "{what}, then again: {again:?}");
                        c.check(&again, &what);
                    }
                    *ends.lock().unwrap().entry(state).or_default() += 1;
                }
            });
        }
    });
    ends.into_inner().unwrap()
}

/// The point of the simulator: whatever happens whenever, the same command ends with a good image.
#[test]
fn after_a_fault_the_same_command_repairs_it() {
    for start in [WAITING, BLANK] {
        let ends = every_fault(start, false);
        for state in ["installed", "stopped", "update_refused", "bootloader", "unclear", "unknown"] {
            assert!(ends.contains_key(state), "no fault ended as {state}: {ends:?}");
        }
    }
}

/// The same at every packet, about 100 000 repairs for each start. `cargo test --release -- --ignored every_packet`
#[test]
#[ignore = "slow without --release"]
fn after_a_fault_at_every_packet_the_same_command_repairs_it() {
    for (i, start) in STARTS.into_iter().enumerate() {
        eprintln!("start {i}: {:?}", every_fault(start, true));
    }
}

/// A user who does not press LB and RB after an interruption: a good firmware still runs. A damaged one does not run
/// because of what was written, but for the short time in which the bank is complete and the record is not.
#[test]
fn a_start_after_an_interruption_does_no_harm() {
    let mut c = Case::new(FINE);
    assert_eq!(says(&c.repair()).0, "installed");
    let got = c.device.borrow().got.clone();
    let writes: Vec<usize> = (0..got.len()).filter(|n| got[*n] == (0, 0x03)).collect();
    // The two last ones are the record, and one is needed for the first block to be complete.
    let bank = writes.len() - 3;
    for n in writes[..=bank].iter().step_by(61).chain(&writes[bank - 2..]) {
        for start in [FINE, DAMAGED, OTHER_BANK] {
            let mut c = Case::new(start);
            c.device.borrow_mut().fails_at(*n, Fault::PowerLoss { half: true });
            let r = c.repair();
            c.check(&r, "a power loss");
            c.device.borrow_mut().power_on();
            let d = c.device.borrow();
            if start as usize == FINE as usize {
                assert!(d.runs(&c.old), "a power loss at {n}");
            } else {
                assert!(d.bootloader || *n > writes[bank], "a power loss at {n} starts the damaged firmware");
            }
        }
    }
}

/// The traps of the bootloader that the texts warn of. If the simulator did not have them, the tests here would prove
/// nothing.
#[test]
fn the_simulator_has_the_traps_of_the_bootloader() {
    let new = |start: Start| {
        let mut d = Device::new(CONTROLLER, &made_up(CONTROLLER, 109).0);
        start(&mut d);
        d
    };
    let mut d = new(BLANK);
    d.power_on();
    assert!(d.hangs && d.runs_nothing());
    d.enter_bootloader();
    assert!(d.bootloader && !d.hangs, "LB and RB are looked at first");
    let mut d = new(DAMAGED);
    d.power_on();
    assert!(d.bootloader);
    let mut d = new(OTHER_BANK);
    d.power_on();
    assert!(!d.bootloader && !d.runs_nothing() && !d.runs(&made_up(CONTROLLER, 109).0), "a damaged one is started");
    // With a used record it is copied, and a power loss during that is not repaired.
    let used: Start = |d| {
        d.stage(&made_up(CONTROLLER, 109).0, &[]);
        d.write_record(0x23800, 109, false);
        d.power_on();
        DAMAGED(d);
    };
    let mut d = new(used);
    d.power_on();
    assert!(d.runs(&made_up(CONTROLLER, 109).0));
    let mut d = new(used);
    d.power_loss_in_copy = Some(20);
    d.power_on();
    d.power_on();
    assert!(d.hangs);
}

/// In time nothing is installed, and later it is refused.
#[test]
fn a_cancel_is_in_time_or_refused() {
    let (places, restart) = places(DAMAGED, false);
    for n in places {
        let mut c = Case::new(DAMAGED);
        let gate = Rc::new(Gate::default());
        let accepted = Rc::new(std::cell::Cell::new(None));
        let (g, a) = (gate.clone(), accepted.clone());
        c.device.borrow_mut().before_packet = Some(Box::new(move |i| {
            if i == n {
                a.set(Some(g.cancel()));
            }
        }));
        assert!(gate.start());
        let r = c.run(true, true, &gate);
        // The record is an erase, two writes and two reads.
        let in_time = n < restart - 5;
        assert_eq!(accepted.get(), Some(in_time), "packet {n} (restart at {restart})");
        assert_eq!(says(&r).0, if in_time { "cancelled" } else { "installed" }, "packet {n}");
        if in_time {
            let d = c.device.borrow();
            assert!(!d.got.iter().skip(n + 1).any(|g| is_change(g) && *g != (0, 0x04)), "it still writes after {n}");
        }
        c.check(&r, &format!("cancel at {n}"));
    }
}

/// Faults while it only leaves: nothing is written, whatever happens.
#[test]
fn leaving_writes_nothing_whatever_happens() {
    let mut c = Case::new(FINE);
    let flash = c.device.borrow().flash(0..0x80000).to_vec();
    assert_eq!(says(&c.leave()).0, "left");
    let got = c.device.borrow().got.clone();
    let restart = got.iter().position(|g| *g == (0, 0x07)).unwrap();
    for n in (0..restart).step_by(499).chain(restart - 2..got.len()) {
        for fault in Fault::ALL {
            let mut c = Case::new(FINE);
            c.device.borrow_mut().fails_at(n, fault);
            let (state, text) = says(&c.leave());
            let known = ["left", "left_incomplete", "update_refused", "bootloader", "unknown"];
            assert!(known.contains(&state.as_str()), "{fault:?} at {n}: {state}: {text}");
            c.device.borrow_mut().enter_bootloader();
            assert!(c.device.borrow().flash(0..0x80000) == flash, "{fault:?} at {n}");
            assert_eq!(says(&c.leave()).0, "left", "{fault:?} at {n}, then again");
        }
    }
}

/// With the vendor's files, which are not part of this project, the real list and the real checksums.
#[test]
fn the_vendors_files_repair_a_controller() {
    let Some(dir) = std::env::var_os("EIGHTBITDO4LINUX_FIRMWARE_DIR") else {
        eprintln!("skipped: EIGHTBITDO4LINUX_FIRMWARE_DIR is not set");
        return;
    };
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "dat") {
            let bytes = std::fs::read(path).unwrap();
            let file = UpdateFile::parse(&bytes).unwrap();
            files.insert((file.target().pid(), file.version()), (Arc::new(bytes), Arc::new(file)));
        }
    }
    let originals = boot::originals();
    let run = |c: &Case, file: Option<Result<&UpdateFile, FileError>>| {
        let gate = Gate::default();
        assert!(gate.start());
        recover(&mut Sim(c.device.clone()), file, true, &originals, &gate, &mut |_, _, _| {})
    };
    for (from, to) in [(109, 110), (110, 109), (110, 110)] {
        let (old, new) = (files[&(0x6012, from)].0.clone(), files[&(0x6012, to)].clone());
        let c = Case::with(FINE, old.clone(), new.clone());
        let (state, text) = says(&run(&c, None));
        assert!(state == "left" && text.contains(&firmware_string(from)), "{text}");
        for start in [FINE, DAMAGED, BLANK] {
            let c = Case::with(start, old.clone(), new.clone());
            let r = run(&c, Some(Ok(&c.file)));
            assert_eq!(says(&r).0, "installed");
            c.check(&r, "a repair");
        }
    }
    let c = Case::with(FINE, files[&(0x6012, 110)].0.clone(), files[&(0x6012, 110)].clone());
    assert!(run(&c, Some(Ok(&files[&(0x6013, 106)].1))).unwrap_err().msg.contains("for the dongle"));
}

/// The restart looks at the buttons again. The update is not lost then, and the text must not sound as if it was.
#[test]
fn with_lb_and_rb_still_pressed_the_update_waits() {
    let mut c = Case::new(DAMAGED);
    c.device.borrow_mut().buttons_are_pressed = true;
    let r = c.repair();
    let (state, text) = says(&r);
    assert_eq!(state, "bootloader");
    c.check(&r, "LB and RB at the restart");
    assert!(c.device.borrow().flash(BANK_B..BANK_B + 0x23800) == image(&c.new));
    // The simple way comes first, and it works: no restart by hand in between.
    let simple = text.find("Let go of LB and RB, leave the cable in, and run the same command again");
    assert!(simple.is_some() && simple < text.find("hold Home"), "{text}");
    c.device.borrow_mut().got.clear();
    assert_eq!(says(&c.repair()).0, "installed");
}

/// The repair knows only firmware without the ring light. Its effect stays in the second chip, and then a controller that
/// is fine looks as if its lights were broken.
#[test]
fn dark_rings_after_a_repair_are_explained() {
    for (effect, says) in [(7, true), (3, false)] {
        let mut c = Case::new(DAMAGED);
        c.device.borrow_mut().effect = effect;
        let r = c.repair().unwrap();
        let text = r["text"].as_str().unwrap();
        assert_eq!((&r["state"], text.contains("settings rings off")), (&"installed".into(), says), "{text}");
        let mut c = Case::new(FINE);
        c.device.borrow_mut().effect = effect;
        let r = c.leave().unwrap();
        assert_eq!((&r["state"], r["text"].as_str().unwrap().contains("rings off")), (&"left".into(), says), "{r}");
    }
}
