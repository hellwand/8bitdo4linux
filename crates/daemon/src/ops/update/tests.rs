//! The whole update against the simulated device, and every fault at every packet.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use eightbitdo_proto::update::Known;
use eightbitdo_proto::update::modules::{self, HOME_LED, RINGS, SWITCH_OFF};

use super::sim::{Device, Fault, SETTINGS, Sim, image};
use super::*;

const CABLE: Target = Target::ControllerOnCable;
const DONGLE: Target = Target::Dongle;

type Set<T> = fn(&mut T);

struct Case {
    device: Rc<RefCell<Device>>,
    old: Arc<Vec<u8>>,
    new: Arc<Vec<u8>>,
    /// `new`, checked.
    file: Arc<UpdateFile>,
    gate: Gate,
    events: Vec<(String, usize, usize)>,
}

/// All that an update may end as after any fault. "damaged" is not in it.
const STATES: [&str; 9] = [
    "installed",
    "installed_incomplete",
    "cancelled",
    "stopped",
    "not_installed",
    "waiting",
    "unclear",
    "unknown",
    "bootloader",
];

type Made = (Arc<Vec<u8>>, Arc<UpdateFile>);

/// A made-up file and what the check makes of it. Kept, because the check takes longer than an update here.
pub fn made_up(target: Target, version: u16) -> Made {
    static MADE: Mutex<BTreeMap<(u16, u16), Made>> = Mutex::new(BTreeMap::new());
    let make = || {
        let bytes = synthetic::file(target.pid(), version, u32::from(version));
        let known = [Known { target, version, sha256: update::sha256(&bytes).leak() }];
        let file = UpdateFile::parse_as(&bytes, &known).unwrap();
        (Arc::new(bytes), Arc::new(file))
    };
    MADE.lock().unwrap().entry((target.pid(), version)).or_insert_with(make).clone()
}

/// As [`Device::functions`].
pub static TIME_ONLY: [&modules::Module; 1] = [&SWITCH_OFF];

/// The made-up controller file 1.10 with the switch-off time in it.
pub fn extended() -> Made {
    with_functions(&TIME_ONLY)
}

/// The made-up controller file 1.10 with these functions in it.
pub fn with_functions(set: &[&'static modules::Module]) -> Made {
    static MADE: Mutex<BTreeMap<Vec<&str>, Made>> = Mutex::new(BTreeMap::new());
    let make = || {
        let original = made_up(CABLE, 110).0;
        let known = [Known { target: CABLE, version: 110, sha256: update::sha256(&original).leak() }];
        let file = UpdateFile::parse_as_with(&original, &known, set).unwrap();
        let writes = file.blocks().iter().flat_map(|b| &b.writes);
        let image = writes.flat_map(|w| w.report[18..18 + usize::from(w.report[6])].to_vec());
        (Arc::new(original[..28].iter().copied().chain(image).collect()), Arc::new(file))
    };
    MADE.lock().unwrap().entry(set.iter().map(|m| m.name).collect()).or_insert_with(make).clone()
}

/// The same as an older release had it, which nothing makes any more: the versions in the directory, and the byte sum. The
/// rest is only there for the real functions.
pub fn older(set: &[&'static modules::Module], release: u8) -> Arc<Vec<u8>> {
    let mut file = with_functions(set).0.to_vec();
    let image = &mut file[28..];
    let main = u32::from_le_bytes(image[0x18..0x1C].try_into().unwrap()) as usize;
    let mut sum = u32::from_le_bytes(image[main..main + 4].try_into().unwrap());
    for i in 0..set.len() {
        let version = &mut image[0x6000 + 12 + 4 * i + 1];
        let old = release.min(*version);
        sum -= u32::from(*version - old);
        *version = old;
    }
    image[main..main + 4].copy_from_slice(&sum.to_le_bytes());
    Arc::new(file)
}

const WANT: Install = Install {
    file: vec![],
    functions: vec![],
    confirm: true,
    allow_same_or_older: false,
    allow_modified: false,
    stock_led: None,
};

impl Case {
    /// An update from the first version to the second one.
    fn new(target: Target) -> Case {
        let (from, to) = if target == DONGLE { (104, 106) } else { (109, 110) };
        Case::between(target, from, to)
    }

    /// Made-up images, of which the device thinks that the old one is original.
    fn between(target: Target, from: u16, to: u16) -> Case {
        let c = Case::with(target, made_up(target, from).0, made_up(target, to));
        c.device.borrow_mut().original = Some(from);
        c
    }

    /// Puts the switch-off time into 1.10.
    fn adding() -> Case {
        let c = Case::with(CABLE, made_up(CABLE, 110).0, extended());
        c.device.borrow_mut().original = Some(110);
        c
    }

    /// Takes it out again.
    fn removing() -> Case {
        let c = Case::with(CABLE, extended().0, made_up(CABLE, 110));
        (c.device.borrow_mut().original, c.device.borrow_mut().functions) = (Some(110), &TIME_ONLY);
        c
    }

    /// From one set of functions to another one, with the ring light on if the first one has it.
    fn changing(from: &'static [&'static modules::Module], to: &[&'static modules::Module]) -> Case {
        let c = Case::with(CABLE, with_functions(from).0, with_functions(to));
        {
            let mut d = c.device.borrow_mut();
            (d.original, d.functions) = (Some(110), from);
            if from.contains(&&RINGS) {
                d.effect = 7;
            }
        }
        c
    }

    /// The same from an older release of `from`.
    fn updating(from: &'static [&'static modules::Module], release: u8, to: &[&'static modules::Module]) -> Case {
        let c = Case::with(CABLE, older(from, release), with_functions(to));
        {
            let mut d = c.device.borrow_mut();
            (d.original, d.functions, d.release) = (Some(110), from, release);
            if from.contains(&&RINGS) {
                d.effect = 7;
            }
        }
        c
    }

    fn with(target: Target, old: Arc<Vec<u8>>, (new, file): (Arc<Vec<u8>>, Arc<UpdateFile>)) -> Case {
        let device = Rc::new(RefCell::new(Device::new(target, &old)));
        Case { device, old, new, file, gate: Gate::default(), events: vec![] }
    }

    /// An earlier try got everything but the first, one in the middle and the last block, so that the tests with
    /// thousands of runs end soon.
    fn nearly_staged(self) -> Case {
        let last = image(&self.new).len().div_ceil(0x1000) - 1;
        self.device.borrow_mut().stage(&self.new, &[0, 4, last]);
        self
    }

    fn install(&mut self, want: &Install) -> Result<Value, OpError> {
        assert!(self.gate.start());
        let events = &mut self.events;
        let sink: &mut Sink = &mut |phase, done, total| events.push((phase.to_owned(), done, total));
        let r = install(&mut Sim(self.device.clone()), Ok(&self.file), want, false, &self.gate, sink);
        self.gate.end();
        r
    }

    fn state(&mut self) -> String {
        self.install(&WANT).unwrap()["state"].as_str().unwrap().to_owned()
    }

    /// The rule for every end: only firmware and its bank were written, the device starts with one of the two
    /// firmwares, and what the user was told is true. `says`: the state, or the code of an error.
    fn check(&self, says: &str, what: &str) {
        let mut d = self.device.borrow_mut();
        let (ran_old, ran_new, waits) = (d.runs(&self.old), d.runs(&self.new), d.update_waits());
        assert!(d.others_are_untouched(), "{what}: other data was written");
        let recorded = d.got.iter().any(|&(_, cmd)| cmd == 0xC4);
        d.power_on();
        let (old, new) = (d.runs(&self.old), d.runs(&self.new));
        assert!(old || new, "{what}: the device does not start any more ({says})");
        match says {
            "installed" | "installed_incomplete" => assert!(ran_new && new && !waits, "{what}: not installed"),
            // Not running any more only if its power was lost.
            "cancelled" | "stopped" | "update_refused" => assert!(!ran_new && old, "{what}: it is not the old one"),
            "not_installed" => assert!(ran_old && old, "{what}: it is not the old one"),
            "bootloader" => assert!(!ran_old && !ran_new && new && waits, "{what}: the update is lost"),
            "waiting" => assert!(ran_old && new && waits, "{what}: the next restart does not install it"),
            "unclear" | "unknown" => assert!(recorded, "{what}: nothing was installed, and that is known"),
            other => panic!("{what}: {other}"),
        }
        // Without its function the ring light would be dark until somebody finds out why.
        assert!(
            !ran_new || self.file.functions().contains(&&RINGS) || !(7..=12).contains(&d.effect),
            "{what}: dark rings"
        );
    }
}

fn says(r: &Result<Value, OpError>) -> String {
    r.as_ref().map_or_else(|e| e.code.to_owned(), |v| v["state"].as_str().unwrap().to_owned())
}

#[test]
fn both_devices_are_updated_and_read_back() {
    for target in [CABLE, DONGLE] {
        let mut c = Case::new(target);
        let r = c.install(&WANT).unwrap();
        let [from, to] = if target == DONGLE { ["1.04", "1.06"] } else { ["1.09", "1.10"] };
        assert!(r["state"] == "installed" && r["from"] == from && r["to"] == to, "{r}");
        // The user is told, in this order, when it cannot be stopped any more.
        let mut phases: Vec<&str> = c.events.iter().map(|(p, ..)| p.as_str()).collect();
        phases.dedup();
        assert_eq!(phases, ["check", "transfer", "verify", "installing", "restarting", "compare"]);
        assert!(c.events.len() < 600, "not one event per packet: {}", c.events.len());
        {
            let d = c.device.borrow();
            let count = |cmd| d.got.iter().filter(|g| **g == (5, cmd)).count();
            assert_eq!((count(0xC4), count(0x07)), (1, 1));
            let blocks = image(&c.new).len().div_ceil(0x1000);
            assert_eq!((count(0xC1), count(0x04)), (1, blocks), "every block is erased once");
            assert_eq!(count(0x03), if target == DONGLE { 888 } else { 3195 }, "as many as the vendor's app sends");
        }
        c.check("installed", "a whole update");
    }
}

/// The default must be safe to try with any controller at any time.
#[test]
fn without_confirm_nothing_but_reading_happens() {
    for target in [CABLE, DONGLE] {
        let mut c = Case::new(target);
        let r = c.install(&Install { confirm: false, ..WANT }).unwrap();
        assert_eq!((&r["state"], &r["ready"]), (&json!("checked"), &json!(true)));
        let checks: Vec<_> = r["checks"].as_array().unwrap().iter().map(|c| c["check"].as_str().unwrap()).collect();
        let own = if target == DONGLE { "controller off" } else { "battery" };
        let all = ["file", "settings", "device", own, "product", "no other update", "installed firmware", "version"];
        assert_eq!(checks, all);
        assert!(c.device.borrow().got.iter().all(|&(_, cmd)| matches!(cmd, 0x08 | 0x05 | 0xC3 | 0x20 | 0x21)));
        c.check("cancelled", "a dry run");
    }
}

/// Runs an update that has to be refused before the first write; what it says.
fn refused(c: &Case, file: Result<&UpdateFile, FileError>, unsaved: bool) -> String {
    c.device.borrow_mut().got.clear();
    let run = |confirm| {
        let want = Install { confirm, ..WANT };
        install(&mut Sim(c.device.clone()), file, &want, unsaved, &c.gate, &mut |_, _, _| {})
    };
    let dry = run(false).unwrap();
    assert_eq!(dry["ready"], false);
    let e = run(true).unwrap_err();
    assert_eq!(e.code, "update_refused");
    assert!(c.device.borrow().got.iter().all(|&(_, cmd)| matches!(cmd, 0x08 | 0x05 | 0xC3 | 0x20 | 0x21)), "{}", e.msg);
    assert!(!dry["target"].is_null() || c.device.borrow().got.is_empty(), "no device before the file is fine");
    e.msg
}

#[test]
fn everything_that_is_not_right_is_refused_before_the_first_write() {
    fn says(c: &Case, file: Result<&UpdateFile, FileError>, unsaved: bool, text: &str) {
        let msg = refused(c, file, unsaved);
        assert!(msg.contains(text), "{msg}");
    }
    for target in [CABLE, DONGLE] {
        let c = &Case::new(target);
        says(c, Err(FileError::Unknown), false, "not one of the original firmware files");
        says(c, Ok(&c.file), true, "settings that are not saved");
        // A right file, but of the other product.
        let (other, version) = if target == CABLE { (DONGLE, 106) } else { (CABLE, 110) };
        says(c, Ok(&made_up(other, version).1), false, &format!("no {} found", name(other)));
    }

    let c = &Case::new(DONGLE);
    (c.device.borrow_mut().idle, c.device.borrow_mut().controller_linked) = (false, true);
    says(c, Ok(&c.file), false, "switch it off");

    let c = &Case::new(CABLE);
    c.device.borrow_mut().battery = [49; 2];
    says(c, Ok(&c.file), false, "the battery is at 49 %");

    let c = &mut Case::new(CABLE);
    c.device.borrow_mut().original = None;
    says(c, Ok(&c.file), false, "--allow-modified");
    let want = Install { allow_modified: true, ..WANT };
    assert_eq!(super::tests::says(&c.install(&want)), "installed");

    let c = &mut Case::new(CABLE);
    c.device.borrow_mut().ignores_restart = true;
    assert_eq!(c.state(), "waiting");
    says(c, Ok(&c.file), false, "already waiting");
}

/// The flags for same and older: a slip must not take anybody back to an old version.
#[test]
fn the_same_or_an_older_version_needs_its_flag() {
    for (from, to) in [(110, 109), (110, 110)] {
        let c = &mut Case::between(CABLE, from, to);
        assert!(refused(c, Ok(&c.file), false).contains("--allow-same-or-older"));
        let want = Install { allow_same_or_older: true, ..WANT };
        assert_eq!(says(&c.install(&want)), "installed");
        c.check("installed", "an older or the same version");
    }
}

/// Two dongles, or two controllers on cables: nobody would know which one it takes.
#[test]
fn two_devices_are_refused() {
    struct Two(Sim, Sim);
    impl Bus for Two {
        fn nodes(&mut self) -> Vec<Node> {
            let mut all = [self.0.nodes(), self.1.nodes()].concat();
            all[1].sysdev = "b".into();
            all
        }
        fn open(&mut self, n: &Node) -> Result<Box<dyn Transport>, String> {
            if n.sysdev == *"b" { self.1.open(n) } else { self.0.open(n) }
        }
        fn pause(&mut self, time: Duration) {
            self.0.pause(time);
        }
        fn elapsed(&self) -> Duration {
            self.0.elapsed()
        }
    }
    let run = |a: &Case, b: &Case, want: &Install| {
        let bus = &mut Two(Sim(a.device.clone()), Sim(b.device.clone()));
        install(bus, Ok(&a.file), want, false, &Gate::default(), &mut |_, _, _| {})
    };
    let (a, b) = (Case::new(CABLE), Case::new(CABLE));
    let e = run(&a, &b, &Install { confirm: true, ..WANT }).unwrap_err();
    assert!(e.msg.contains("more than one controller"), "{}", e.msg);
    // The dongle may stay plugged in while the controller is updated.
    let dongle = Case::new(DONGLE);
    let r = run(&a, &dongle, &Install { confirm: false, ..WANT }).unwrap();
    assert_eq!(r["ready"], true, "{r}");
    assert!(dongle.device.borrow().got.is_empty());
    // In the bootloader both have the same USB id: afterwards it would be taken for the one that was updated.
    dongle.device.borrow_mut().bootloader = true;
    let e = run(&a, &dongle, &Install { confirm: true, ..WANT }).unwrap_err();
    assert!(e.msg.contains("in its bootloader") && e.msg.contains("unplug"), "{}", e.msg);
    assert!(a.device.borrow().got.iter().all(|&(_, cmd)| cmd != 0xC1), "nothing was started");
}

/// How many packets an update has, without the reading after the restart and with it.
fn packets(make: impl Fn() -> Case) -> (usize, usize) {
    let mut c = make();
    assert_eq!(c.state(), "installed");
    let got = &c.device.borrow().got;
    (got.iter().position(|g| g.1 == 0xC4).unwrap(), got.len())
}

/// Every fault at every single packet. Returns how often each state was the end.
fn every_fault(make: impl Fn() -> Case + Sync) -> BTreeMap<String, usize> {
    let (record, all) = packets(&make);
    let ends = Mutex::new(BTreeMap::new());
    std::thread::scope(|s| {
        for fault in Fault::ALL {
            let (make, ends) = (&make, &ends);
            s.spawn(move || {
                for n in 0..all {
                    let mut c = make();
                    c.device.borrow_mut().fails_at(n, fault);
                    let r = c.install(&WANT);
                    let (says, what) = (says(&r), format!("{fault:?} at packet {n} of {all} (install at {record})"));
                    assert!(says == "update_refused" || STATES.contains(&says.as_str()), "{what}: {says}");
                    // One lost, late or badly written packet is nothing to bother anybody with, but for the restart,
                    // which is not sent twice.
                    let small = matches!(
                        fault,
                        Fault::LostReply | Fault::LostRequest | Fault::LateReply | Fault::BadWrite { always: false }
                    );
                    let restart = c.device.borrow().got.get(n).is_some_and(|g| g.1 == 0x07);
                    if small && restart && fault == Fault::LostRequest {
                        assert_eq!(says, "waiting", "{what}");
                    } else if small {
                        assert_eq!(says, "installed", "{what}");
                    }
                    if n < record && !small {
                        // Channel 4 (the battery) knows no refusal: that is only one more reply that is missing.
                        let no_refusal = fault == Fault::Refused && c.device.borrow().got[n].0 == 4;
                        let harmless = no_refusal || matches!(fault, Fault::BadWrite { .. });
                        let harmless = harmless && says == "installed";
                        assert!(harmless || matches!(says.as_str(), "stopped" | "update_refused"), "{what}: {says}");
                    }
                    c.check(&says, &what);
                    // Started again after that, the old firmware can still be updated.
                    if c.device.borrow().runs(&c.old) && fault != (Fault::BadWrite { always: true }) {
                        let again = c.install(&WANT);
                        assert_eq!(self::says(&again), "installed", "{what}, then again: {again:?}");
                        c.check("installed", &what);
                    }
                    *ends.lock().unwrap().entry(says).or_default() += 1;
                }
            });
        }
    });
    ends.into_inner().unwrap()
}

/// The point of the simulator: whatever happens whenever, the device starts, and the user is told the truth.
#[test]
fn no_fault_at_any_packet_leaves_a_dead_device_or_a_wrong_answer() {
    for target in [DONGLE, CABLE] {
        let ends = every_fault(|| Case::new(target).nearly_staged());
        for state in ["installed", "stopped", "update_refused", "waiting", "unclear", "unknown"] {
            assert!(ends.contains_key(state), "no fault ended as {state}: {ends:?}");
        }
    }
}

/// The same with extra functions, in both directions and without any flag: the way back must be as safe as the way there.
#[test]
fn no_fault_at_any_packet_harms_a_change_of_the_extra_functions() {
    for make in [Case::adding, Case::removing] {
        let ends = every_fault(|| make().nearly_staged());
        for state in ["installed", "stopped", "update_refused", "waiting", "unclear", "unknown"] {
            assert!(ends.contains_key(state), "no fault ended as {state}: {ends:?}");
        }
    }
}

/// The ring light has to be off for it, and stays off without its function. Both ways, and also if both have it.
#[test]
fn no_fault_at_any_packet_leaves_dark_rings_or_a_wrong_answer() {
    static ALL: [&modules::Module; 3] = modules::ALL;
    static NO_TIME: [&modules::Module; 2] = [&HOME_LED, &RINGS];
    let changes: [(&'static [&'static modules::Module], &[&'static modules::Module]); 4] =
        [(&ALL, &[]), (&ALL, &TIME_ONLY), (&TIME_ONLY, &ALL), (&NO_TIME, &ALL)];
    for (from, to) in changes {
        every_fault(|| Case::changing(from, to).nearly_staged());
    }
    // From the older versions to the new one, and to the original.
    for (release, to) in [(1, &ALL[..]), (2, &ALL), (3, &ALL), (3, &[])] {
        every_fault(|| Case::updating(&ALL, release, to).nearly_staged());
    }
}

/// Between all sets, and always with a word about the ring light if it was on: the user has to know why it is off now.
#[test]
fn every_set_of_functions_replaces_every_other_one() {
    let sets: Vec<_> = firmware::builds(CABLE, 110).iter().map(|b| b.has).collect();
    let new: Vec<_> = sets.iter().filter(|has| !has.is_outdated()).collect();
    assert_eq!((sets.len(), new.len()), (22, 8));
    // The older versions are also replaced by the new one of the same functions. None of it needs a flag.
    for (from, to) in sets.iter().flat_map(|a| new.iter().map(move |b| (a, *b))).filter(|(a, b)| a != b) {
        let c = Case::updating(from.functions, from.release.max(1), to.functions);
        let (mut c, star, from, to) = (c.nearly_staged(), from.version(&RINGS) >= 3, from.functions, to.functions);
        if star {
            c.device.borrow_mut().effect = 11; // chosen with the star button
        }
        let r = c.install(&Install { stock_led: Some(LedEffect::Off), ..WANT }).unwrap();
        let (text, what) = (r["text"].as_str().unwrap(), format!("{from:?} to {to:?}: {r}"));
        assert_eq!(r["state"], "installed", "{what}");
        assert!(to.iter().all(|m| text.contains(m.title)), "{what}");
        let (had, has) = (from.contains(&&RINGS), to.contains(&&RINGS));
        assert_eq!(text.contains("The ring light was switched off"), had, "{what}");
        assert_eq!(text.contains("settings rings set <effect>"), had && has, "{what}");
        let (effect, writes) = (c.device.borrow().effect, c.device.borrow().effect_writes);
        // With the star button once more at the end, see `a_star_press_does_not_leave_the_ring_light_on`.
        let want = if had { (6, 1 + usize::from(star)) } else { (3, 0) };
        assert_eq!((effect, writes), want, "what was there before: {what}");
        c.check("installed", &what);
    }
}

/// Nobody has tried an installation while the ring light draws, so it does not begin, and nothing is written.
#[test]
fn nothing_is_installed_while_the_ring_light_stays_on() {
    let mut c = Case::changing(&modules::ALL, &[]);
    c.device.borrow_mut().keeps_effect = true;
    let r = c.install(&WANT).unwrap();
    let text = r["text"].as_str().unwrap();
    assert!(
        r["state"] == "stopped" && text.contains("ring light") && text.contains("keeps its old firmware"),
        "{text}"
    );
    assert!(c.device.borrow().got.iter().all(|g| !matches!(g, (5, 0xC1 | 0x04 | 0x03 | 0xC4 | 0x07))));
    // If it is off, nothing is written into the second chip for it, unless there is the star button.
    let mut c = Case::updating(&modules::ALL, 2, &[]).nearly_staged();
    c.device.borrow_mut().effect = 4;
    assert_eq!(c.state(), "installed");
    assert_eq!((c.device.borrow().effect, c.device.borrow().effect_writes), (4, 0));
}

/// The second chip hears of a press up to 3 s later, and a press during the transfer is possible at any time. Either way
/// the firmware without the function would come up with dark rings.
#[test]
fn a_star_press_does_not_leave_the_ring_light_on() {
    // How many packets come before the press, and how long after it the second chip hears of it.
    let (record, _) = packets(|| Case::changing(&modules::ALL, &TIME_ONLY).nearly_staged());
    for (before, led) in [(3, LedEffect::Hotwheel), (6, LedEffect::Off)] {
        for (packet, later) in [(0, 0), (0, 1500), (0, 3000), (record / 2, 0), (record - 12, 0), (record - 12, 3000)] {
            for to in [&[][..], &TIME_ONLY] {
                let mut c = Case::changing(&modules::ALL, to).nearly_staged();
                c.device.borrow_mut().effect = before;
                c.device.borrow_mut().star_at = Some((packet, 8, Duration::from_millis(later)));
                let r = c.install(&Install { stock_led: Some(led), ..WANT }).unwrap();
                c.device.borrow_mut().wait(Duration::from_secs(5));
                let what = format!("{before}, packet {packet}, {later} ms: {r}");
                assert!(r["state"] == "installed" && c.device.borrow().star_at.is_none(), "{what}");
                assert_eq!(c.device.borrow().effect, before, "{what}");
                c.check("installed", &what);
            }
        }
    }
}

/// As the command line does it.
fn switch_on(c: &Case) -> Result<Value, OpError> {
    use eightbitdo_proto::rings::Kind;
    let bus = &mut Sim(c.device.clone());
    let node = bus.nodes().remove(0);
    let mut t = bus.open(&node).unwrap();
    let want = extra::RingsWant { kind: Kind::Comet, speed: None, brightness: None, color: None, color2: None };
    extra::rings_set(&mut *t, want, &mut None).map(|o| o.result)
}

/// The firmware that waits may not have the function: switched on now, the rings are dark after the next restart.
#[test]
fn the_ring_light_stays_off_while_an_update_waits() {
    for (to, has) in [(&[][..], false), (&TIME_ONLY[..], false), (&[&HOME_LED, &RINGS][..], true)] {
        let mut c = Case::changing(&modules::ALL, to).nearly_staged();
        c.device.borrow_mut().ignores_restart = true;
        let r = c.install(&WANT).unwrap();
        assert_eq!(r["state"], "waiting", "{r}");
        assert_eq!(r["text"].as_str().unwrap().contains("settings rings set"), has, "{r}");
        for over_dongle in [false, true] {
            c.device.borrow_mut().behind_dongle = over_dongle;
            let e = switch_on(&c).unwrap_err();
            assert!(e.code == "device_busy" && e.msg.contains("nothing was changed"), "{}", e.msg);
        }
        c.device.borrow_mut().behind_dongle = false;
        assert!(c.device.borrow().got.iter().all(|g| *g != (4, 0x03) && *g != (4, 0x04)));
        c.device.borrow_mut().power_on();
        assert!(c.device.borrow().runs(&c.new) && c.device.borrow().effect != 7);
    }
}

/// It may be another build of ours, or 8BitDo's own software took the function out and left the effect behind.
#[test]
fn the_ring_light_is_switched_off_whatever_firmware_is_there() {
    let want = Install { allow_same_or_older: true, allow_modified: true, ..WANT };
    for known in [false, true] {
        let mut c = if known { Case::removing() } else { Case::changing(&modules::ALL, &[]) }.nearly_staged();
        c.device.borrow_mut().effect = if known { 12 } else { 7 };
        if !known {
            c.device.borrow_mut().original = None;
        }
        let r = c.install(&want).unwrap();
        assert!(r["state"] == "installed" && r["text"].as_str().unwrap().contains("was switched off"), "{r}");
        let d = c.device.borrow();
        assert_eq!((d.effect, d.effect_writes), (2, 1));
        let at = |cmd| d.got.iter().position(|g| *g == cmd).unwrap();
        assert!(at((4, 0x40)) < at((5, 0xC1)), "before the transfer");
    }
}

/// The installation is the only way to repair the second chip, which cannot say then which effect it has.
#[test]
fn a_second_chip_that_does_not_answer_does_not_stop_its_repair() {
    let mut c = Case::new(CABLE).nearly_staged();
    c.device.borrow_mut().second_chip = false;
    assert_eq!(c.state(), "installed");
}

/// 1.10 with other functions is neither "the same" nor a modified firmware, and the user is told what replaces what.
#[test]
fn extra_functions_are_put_in_and_taken_out_without_a_flag() {
    let both = "1.10 with extra functions: switch-off time";
    for (mut c, file, installed, version, text) in [
        (Case::adding(), both, "8BitDo's 1.10", format!("{both} replaces 1.10"), both),
        (
            Case::removing(),
            "original firmware 1.10",
            both,
            format!("1.10 replaces {both}"),
            "firmware 1.10 is installed",
        ),
    ] {
        let dry = c.install(&Install { confirm: false, ..WANT }).unwrap();
        let says = |check: &str| {
            let all = dry["checks"].as_array().unwrap();
            all.iter().find(|c| c["check"] == check).unwrap()["text"].as_str().unwrap().to_owned()
        };
        assert!(says("file").contains(file) && says("installed firmware").ends_with(installed), "{dry}");
        assert!(dry["ready"] == true && says("version") == version, "{dry}");
        let r = c.install(&WANT).unwrap();
        assert!(r["state"] == "installed" && r["text"].as_str().unwrap().contains(text), "{r}");
        c.check("installed", "a change of functions");
    }
    // From an older version to the new one, and the user is told which of them are older.
    let new = "1.10 with extra functions: switch-off time, Home LED, ring light";
    let two = "switch-off time, Home LED, ring light";
    let olds = ["switch-off time, Home LED (older version), ring light", two, two];
    for (release, old) in (1..).zip(olds) {
        let c = &mut Case::updating(&modules::ALL, release, &modules::ALL);
        let dry = c.install(&Install { confirm: false, ..WANT }).unwrap();
        let texts: Vec<_> = dry["checks"].as_array().unwrap().iter().map(|c| c["text"].as_str().unwrap()).collect();
        let want = format!("{new} replaces 1.10 with extra functions: {old} (older version)");
        assert!(dry["ready"] == true && texts.contains(&&*want), "{dry}");
    }
    // The same functions again are the same version again.
    let c = Case::with(CABLE, extended().0, extended());
    (c.device.borrow_mut().original, c.device.borrow_mut().functions) = (Some(110), &TIME_ONLY);
    assert!(refused(&c, Ok(&c.file), false).contains("--allow-same-or-older"));
}

/// The second chip is only written if the version changes. That is the part of an update which nothing repairs, so it is
/// not mixed with a firmware that nobody has tried.
#[test]
fn extra_functions_need_the_same_version_in_the_controller() {
    let mut c = Case::with(CABLE, made_up(CABLE, 109).0, extended());
    c.device.borrow_mut().original = Some(109);
    assert!(refused(&c, Ok(&c.file), false).contains("they need the installed firmware 1.10"));
    let e = c.install(&Install { allow_same_or_older: true, allow_modified: true, ..WANT }).unwrap_err();
    assert!(e.msg.contains("they need the installed firmware 1.10"), "no flag helps: {}", e.msg);

    // What is not known at all stays "modified", also with the marker in it.
    let c = Case::removing();
    c.device.borrow_mut().original = None;
    assert!(refused(&c, Ok(&c.file), false).contains("--allow-modified"));
}

/// The same from an empty bank: more than 100 000 updates. `cargo test --release -- --ignored every_packet`
#[test]
#[ignore = "slow without --release"]
fn no_fault_at_every_packet_of_a_whole_update() {
    for target in [DONGLE, CABLE] {
        eprintln!("{target:?}: {:?}", every_fault(|| Case::new(target)));
    }
    eprintln!("extra functions in: {:?}", every_fault(Case::adding));
    eprintln!("extra functions out: {:?}", every_fault(Case::removing));
}

/// In time it keeps the old firmware, and later it is refused, with nothing in between.
#[test]
fn a_cancel_is_in_time_or_refused_at_every_packet() {
    let (record, all) = packets(|| Case::new(DONGLE).nearly_staged());
    for n in 0..all {
        let c = Case::new(DONGLE).nearly_staged();
        let gate = Rc::new(Gate::default());
        let accepted = Rc::new(std::cell::Cell::new(None));
        let (g, a) = (gate.clone(), accepted.clone());
        c.device.borrow_mut().before_packet = Some(Box::new(move |i| {
            if i == n {
                a.set(Some(g.cancel()));
            }
        }));
        assert!(gate.start());
        let r = install(&mut Sim(c.device.clone()), Ok(&c.file), &WANT, false, &gate, &mut |_, _, _| {});
        let says = says(&r);
        assert_eq!(accepted.get(), Some(n < record), "packet {n}");
        assert_eq!(says, if n < record { "cancelled" } else { "installed" }, "packet {n}");
        if n < record {
            let d = c.device.borrow();
            let writes = d.got.iter().skip(n + 1).filter(|g| !matches!(g.1, 0x08 | 0x05 | 0xC3));
            assert_eq!(writes.count(), 0, "it still writes after the cancel at {n}");
        }
        c.check(&says, &format!("cancel at {n}"));
    }
}

/// After a break anywhere the next try does the rest, and does not write again what is there.
#[test]
fn an_interrupted_transfer_is_continued() {
    let (record, _) = packets(|| Case::new(DONGLE));
    for n in (20..record).step_by(97) {
        let mut c = Case::new(DONGLE);
        c.device.borrow_mut().fails_at(n, Fault::Unplugged { done: true });
        assert_eq!(c.state(), "stopped");
        c.device.borrow_mut().power_on();
        c.device.borrow_mut().got.clear();
        assert_eq!(c.state(), "installed", "after a break at {n}");
        let writes = c.device.borrow().got.iter().filter(|g| g.1 == 0x03).count();
        assert!(writes <= 888 + 90 - n.saturating_sub(40) * 88 / 100, "{writes} writes after a break at {n}");
    }
}

/// The bootloader loses its power while it copies: the user hears nothing good, and the next start repairs it.
#[test]
fn a_power_loss_while_it_copies_is_not_called_installed() {
    for (target, sectors) in [(DONGLE, 10), (CABLE, 36)] {
        for n in 0..sectors {
            let mut c = Case::new(target).nearly_staged();
            c.device.borrow_mut().power_loss_in_copy = Some(n);
            assert_eq!(c.state(), "unknown");
            let mut d = c.device.borrow_mut();
            d.power_on();
            assert!(d.runs(&c.new) && d.others_are_untouched());
        }
    }
}

#[test]
fn what_the_device_does_after_the_restart_is_told() {
    let end = |set: fn(&mut Device)| {
        let mut c = Case::new(CABLE).nearly_staged();
        set(&mut c.device.borrow_mut());
        let r = c.install(&WANT).unwrap();
        (r["state"].as_str().unwrap().to_owned(), r["text"].as_str().unwrap().to_owned())
    };
    let (state, text) = end(|d| d.second_chip_dies = true);
    assert!(state == "installed_incomplete" && text.contains("sticks"), "{text}");
    let (state, text) = end(|d| d.refuses_to_install = true);
    assert!(state == "not_installed" && text.contains("old firmware"), "{text}");
    let (state, text) = end(|d| d.ignores_restart = true);
    assert!(state == "waiting" && text.contains("next restart"), "{text}");
}

/// Only a change of the version writes the second chip, and extra functions are refused then. "This one again" alone
/// would send the user into that refusal.
#[test]
fn the_way_to_repair_the_second_chip_can_be_followed_with_extra_functions() {
    let mut c = Case::adding().nearly_staged();
    c.device.borrow_mut().second_chip_dies = true;
    let r = c.install(&WANT).unwrap();
    assert_eq!(r["state"], "installed_incomplete");
    let text = r["text"].as_str().unwrap();
    assert!(text.ends_with("the other version and then this one again, first without extra functions, then with them"));

    let device = c.device;
    device.borrow_mut().second_chip_dies = false;
    let want = Install { allow_same_or_older: true, allow_modified: true, ..WANT };
    let install = |(_, file): Made| {
        install(&mut Sim(device.clone()), Ok(&file), &want, false, &started(), &mut |_, _, _| {})
            .map(|r| r["state"].clone())
            .map_err(|e| e.code)
    };
    assert_eq!(install(made_up(CABLE, 109)), Ok(json!("installed")));
    assert_eq!(install(extended()), Err("update_refused"));
    assert_eq!(install(made_up(CABLE, 110)), Ok(json!("installed")));
    assert_eq!(install(extended()), Ok(json!("installed")));
}

/// What ran before can be what a failed installation left. "Keeps its old firmware" would send the user away, and the
/// next restart may be the last one.
#[test]
fn a_damaged_firmware_is_not_called_the_old_one() {
    let want = Install { allow_same_or_older: true, allow_modified: true, ..WANT };
    let faults: [(&str, Set<Case>); 3] = [
        ("cancelled", |c| assert!(c.gate.cancel())),
        ("stopped", |c| c.device.borrow_mut().ignores_install = true),
        ("not_installed", |c| c.device.borrow_mut().refuses_to_install = true),
    ];
    for (state, set) in faults {
        for (original, target) in [(Some(109), CABLE), (None, CABLE), (None, DONGLE)] {
            let mut c = Case::new(target).nearly_staged();
            c.device.borrow_mut().original = original;
            assert!(c.gate.start());
            set(&mut c);
            let r = install(&mut Sim(c.device.clone()), Ok(&c.file), &want, false, &c.gate, &mut |_, _, _| {}).unwrap();
            let text = r["text"].as_str().unwrap();
            let warns = if target == DONGLE { "do not unplug it" } else { "do not switch it off" };
            assert_eq!(r["state"], state, "{text}");
            assert_eq!(text.contains("old firmware"), original.is_some(), "{text}");
            assert_eq!(text.contains(warns), original.is_none(), "{text}");
        }
    }
}

/// The first page with the only known way back is gone when it is needed.
#[test]
fn a_controller_that_does_not_come_back_is_told_how_to_rescue_it() {
    let ends: [(&str, Set<Device>); 2] =
        [("bootloader", |d| d.buttons_are_pressed = true), ("unknown", |d| d.power_loss_in_copy = Some(3))];
    for (state, set) in ends {
        for target in [CABLE, DONGLE] {
            let mut c = Case::new(target).nearly_staged();
            set(&mut c.device.borrow_mut());
            let r = c.install(&WANT).unwrap();
            assert_eq!(r["state"], state);
            let text = r["text"].as_str().unwrap();
            assert_eq!(text.contains(update::RESCUE), target == CABLE, "{text}");
        }
    }
}

/// A controller has a battery: with the cable pulled and put in again it is back without a restart. Installing the same
/// version again then looks as if it had worked, though the next restart will still do it.
#[test]
fn a_controller_that_is_plugged_in_again_is_not_taken_for_updated() {
    for from in [109, 110] {
        let make = || {
            let c = Case::between(CABLE, from, 110).nearly_staged();
            // The checksums of what is really there: a made-up image equals its own file, but not the real original.
            c.device.borrow_mut().original = None;
            c.device.borrow_mut().is_plugged_in_again = true;
            c
        };
        let want = Install { allow_same_or_older: true, allow_modified: true, ..WANT };
        let mut c = make();
        c.install(&want).unwrap();
        let (install, all) = {
            let got = &c.device.borrow().got;
            (got.iter().position(|g| g.1 == 0xC4).unwrap(), got.len())
        };
        for (n, done) in (install..all).flat_map(|n| [(n, false), (n, true)]) {
            let mut c = make();
            c.device.borrow_mut().fails_at(n, Fault::Unplugged { done });
            let says = says(&c.install(&want));
            let what = format!("{from}, pulled at packet {n} of {all} (install at {install}), done: {done}");
            if (n, done) == (install, true) {
                assert_eq!(says, "waiting", "{what}");
            }
            c.check(&says, &what);
        }
    }
}

/// The bootloader does not look at the cable, so unplugging alone is no way out, and the update is not over.
#[test]
fn a_device_that_stays_in_the_bootloader_is_told_the_way_out() {
    let mut c = Case::new(CABLE).nearly_staged();
    c.device.borrow_mut().buttons_are_pressed = true;
    let r = c.install(&WANT).unwrap();
    let text = r["text"].as_str().unwrap();
    assert_eq!(r["state"], "bootloader");
    for part in
        ["still wait", "that alone does not end it", "hold Home for about 12 seconds", "without pressing LB or RB"]
    {
        assert!(text.contains(part), "{part}: {text}");
    }
    c.check("bootloader", "LB and RB at the restart");
}

/// If the cable slips while the second chip is written, only the battery is left, and nothing repairs that chip.
#[test]
fn the_battery_is_looked_at_again_before_there_is_no_way_back() {
    let mut c = Case::new(CABLE).nearly_staged();
    c.device.borrow_mut().battery = [50, 49];
    assert_eq!(c.state(), "stopped");
    assert!(c.device.borrow().got.iter().all(|g| g.1 != 0xC4));
    c.device.borrow_mut().battery = [50; 2];
    assert_eq!(c.state(), "installed");
}

/// The restart without a record would only be a restart, but nobody knows what a wrong record does.
#[test]
fn there_is_no_restart_without_the_record() {
    let mut c = Case::new(CABLE).nearly_staged();
    c.device.borrow_mut().ignores_install = true;
    assert_eq!(c.state(), "stopped");
    let count = |cmd| c.device.borrow().got.iter().filter(|g| g.1 == cmd).count();
    assert_eq!((count(0xC4), count(0x07)), (3, 0));
    c.check("stopped", "no record");
}

#[test]
fn only_one_update_at_a_time() {
    let gate = Gate::default();
    assert!(!gate.cancel() && gate.start() && !gate.start() && gate.is_busy());
    assert!(gate.cancel() && !gate.cancel() && !gate.no_return());
    gate.end();
    assert!(gate.start() && gate.no_return() && !gate.cancel() && !gate.start());
}

/// With the vendor's files, which are not part of this project: from the old version to the new one and back, with
/// the real list and the real checksums.
#[test]
fn the_vendors_files_can_be_installed() {
    let Some(dir) = std::env::var_os("EIGHTBITDO4LINUX_FIRMWARE_DIR") else {
        eprintln!("skipped: EIGHTBITDO4LINUX_FIRMWARE_DIR is not set");
        return;
    };
    let files: Vec<Vec<u8>> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "dat"))
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    let get = |target, version| {
        let mut all = files.iter().map(|f| (Arc::new(f.clone()), Arc::new(UpdateFile::parse(f).unwrap())));
        all.find(|(_, f)| (f.target(), f.version()) == (target, version)).unwrap()
    };
    for (target, old, new) in [(CABLE, 109, 110), (DONGLE, 104, 106)] {
        for (from, to, back) in [(old, new, false), (new, old, true)] {
            let mut c = Case::with(target, get(target, from).0, get(target, to));
            let r = c.install(&Install { allow_same_or_older: back, ..WANT }).unwrap();
            assert_eq!((&r["state"], &r["to"]), (&json!("installed"), &json!(firmware_string(to))));
            assert!(r["checks"].as_array().unwrap().iter().all(|c| c["ok"] == true));
            c.check("installed", "a whole update");
        }
    }
}

/// With the vendor's file and the real checksums: put in, used, taken out, put in again.
#[test]
fn the_extra_functions_can_be_installed_and_used() {
    let Some(dir) = std::env::var_os("EIGHTBITDO4LINUX_FIRMWARE_DIR") else {
        eprintln!("skipped: EIGHTBITDO4LINUX_FIRMWARE_DIR is not set");
        return;
    };
    let files = files_in(&dir);
    let file = vendors_1_10(&files);
    let device = Rc::new(RefCell::new(Device::new(CABLE, file)));
    let install = |functions: &[&'static modules::Module]| {
        let file = UpdateFile::parse_with(file, functions).unwrap();
        let r = install(&mut Sim(device.clone()), Ok(&file), &WANT, false, &started(), &mut |_, _, _| {}).unwrap();
        assert_eq!(r["state"], "installed", "{r}");
        let bus = &mut Sim(device.clone());
        let node = bus.nodes().remove(0);
        bus.open(&node).unwrap()
    };
    let runs = |t: &mut dyn Transport| crate::ops::firmware::compare(t).unwrap()["controller"]["result"].clone();
    let limit = || device.borrow().limit();

    let mut t = install(&[&SWITCH_OFF]);
    assert_eq!((runs(&mut *t), limit()), (json!("extended"), 8999), "nothing is stored yet");
    crate::ops::extra::switch_off_set(&mut *t, eightbitdo_proto::switch_off::SwitchOff::after(1)).unwrap();
    assert_eq!(limit(), 599);
    let mut t = install(&[]);
    assert_eq!((runs(&mut *t), limit()), (json!("original"), 8999), "8BitDo's firmware does not look at it");
    assert_eq!(crate::ops::extra::switch_off_get(&mut *t).unwrap_err().code, "no_function");
    let mut t = install(&[&SWITCH_OFF]);
    let time = crate::ops::extra::switch_off_get(&mut *t).unwrap();
    assert_eq!((time, limit()), (json!({"minutes": 1, "stored": true}), 599), "it stayed there");
    // Every set, with the checksums that it really has.
    for functions in firmware::builds(CABLE, 110)
        .iter()
        .filter(|b| !b.has.is_outdated())
        .map(|b| b.has.functions)
        .filter(|f| **f != [&SWITCH_OFF])
    {
        assert_eq!(runs(&mut *install(functions)), if functions.is_empty() { "original" } else { "extended" });
        assert_eq!(limit(), if functions.contains(&&SWITCH_OFF) { 599 } else { 8999 }, "{functions:?}");
    }
    // Outside of the two banks and that sector.
    let (now, before) = (device.borrow(), Device::new(CABLE, file));
    for range in [0..0x5000, 0x56000..SETTINGS, SETTINGS + 0x1000..0x80000] {
        assert!(now.flash(range.clone()) == before.flash(range));
    }
}

fn files_in(dir: &std::ffi::OsStr) -> Vec<Vec<u8>> {
    let files = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    files.filter(|p| p.extension().is_some_and(|e| e == "dat")).map(|p| std::fs::read(p).unwrap()).collect()
}

fn vendors_1_10(files: &[Vec<u8>]) -> &[u8] {
    let is_right = |f: UpdateFile| (f.target(), f.version()) == (CABLE, 110);
    files.iter().find(|f| UpdateFile::parse(f).is_ok_and(is_right)).expect("controller 1.10")
}

/// The same from the real older versions of the functions, if somebody has those images: recognised by what is in the
/// flash, replaced without a flag, all settings kept, and the way back to the original.
#[test]
fn the_real_older_versions_are_replaced_and_their_settings_stay() {
    use crate::ops::{extra, firmware::compare};
    let Some(dir) = std::env::var_os("EIGHTBITDO4LINUX_FIRMWARE_DIR") else {
        eprintln!("skipped: EIGHTBITDO4LINUX_FIRMWARE_DIR is not set");
        return;
    };
    let files = files_in(&dir);
    let file = vendors_1_10(&files);
    let dirs = ["version-1", "version-2", "version-3"].map(|d| std::path::Path::new(&dir).join(d));
    let old: Vec<_> = dirs.iter().filter(|d| d.is_dir()).flat_map(|d| files_in(d.as_os_str())).collect();
    let mut seen = 0;
    for old in &old {
        let device = Rc::new(RefCell::new(Device::new(CABLE, old)));
        let open = || {
            let bus = &mut Sim(device.clone());
            let node = bus.nodes().remove(0);
            bus.open(&node).unwrap()
        };
        let runs = compare(&mut *open()).unwrap()["controller"].clone();
        // Some sets are the same in all versions.
        if runs["older"].as_array().unwrap().is_empty() {
            continue;
        }
        seen += 1;
        let has = |name: &str| runs["functions"].as_array().unwrap().contains(&json!(name));
        if has("switch-off") {
            extra::switch_off_set(&mut *open(), eightbitdo_proto::switch_off::SwitchOff::after(30)).unwrap();
        }
        if has("home-led") {
            extra::home_led_set(&mut *open(), eightbitdo_proto::home_led::HomeLed::new(40)).unwrap();
        }
        if has("rings") {
            let kind = eightbitdo_proto::rings::Kind::Comet;
            let want = extra::RingsWant { kind, speed: None, brightness: None, color: None, color2: None };
            extra::rings_set(&mut *open(), want, &mut None).unwrap();
        }
        let shown = || {
            let d = device.borrow();
            (d.limit(), d.home_led(), d.rings())
        };
        let before = shown();
        let functions: Vec<_> = modules::ALL.into_iter().filter(|m| has(m.name)).collect();
        for set in [&functions[..], &[]] {
            let new = UpdateFile::parse_with(file, set).unwrap();
            let want = Install { stock_led: Some(LedEffect::Custom), ..WANT };
            let sim = &mut Sim(device.clone());
            let r = install(sim, Ok(&new), &want, false, &started(), &mut |_, _, _| {}).unwrap();
            assert_eq!(r["state"], "installed", "{r}");
            let now = compare(&mut *open()).unwrap()["controller"].clone();
            if set.is_empty() {
                assert!(now["result"] == "original" && device.borrow().effect != 7, "{now}");
                assert_eq!(shown(), (8999, 2000, None));
                continue;
            }
            assert!(now["functions"] == runs["functions"] && now["older"] == json!([]), "{now}");
            if has("rings") {
                assert_eq!(device.borrow().effect, 4, "off for the installation");
                device.borrow_mut().effect = 7;
            }
            assert_eq!(shown(), before);
        }
    }
    eprintln!("{seen} images of older versions were there and replaced");
}

fn started() -> Gate {
    let gate = Gate::default();
    assert!(gate.start());
    gate
}
