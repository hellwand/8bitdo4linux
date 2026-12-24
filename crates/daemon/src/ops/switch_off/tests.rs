//! Against the simulated controller, over the cable and over the dongle, with every fault at every packet.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use eightbitdo_proto::update::modules;

use super::super::firmware::tests::Fake;
use super::super::update::Bus;
use super::super::update::sim::{Device, Fault, Sim, TIME};
use super::super::update::tests::{extended, made_up};
use super::*;

const CABLE: Target = Target::ControllerOnCable;

fn minutes(m: u16) -> Option<SwitchOff> {
    Some(SwitchOff::after(m).unwrap())
}

/// The first bytes of the sector with this value in it.
fn record(limit: u16) -> [u8; 8] {
    let [a, b] = limit.to_le_bytes();
    [b'O', b'F', b'F', b'1', a, b, !a, !b]
}

type Shared = Rc<RefCell<Device>>;

/// A controller with the function, that holds `limit`.
fn controller(over_dongle: bool, limit: Option<u16>) -> Shared {
    let mut d = Device::new(CABLE, &extended().0);
    (d.original, d.functions, d.behind_dongle) = (Some(110), &modules::ALL, over_dongle);
    if let Some(limit) = limit {
        d.put(TIME, &record(limit));
    }
    Rc::new(RefCell::new(d))
}

fn open(d: &Shared) -> Box<dyn Transport> {
    let bus = &mut Sim(d.clone());
    let node = bus.nodes().remove(0);
    bus.open(&node).unwrap()
}

/// Were only reading commands sent?
fn only_read(d: &Shared) -> bool {
    d.borrow().got.iter().all(|g| matches!(g, (4, 0x00 | 0x21) | (5 | 6, 0x05 | 0xC3)))
}

/// The dongle has a flash of its own and answers on channel 5: asked there, every value would seem to be missing.
#[test]
fn a_value_is_stored_and_read_back_over_cable_and_dongle() {
    for over_dongle in [false, true] {
        let d = &controller(over_dongle, None);
        assert_eq!(get(&mut *open(d)).unwrap(), json!({"minutes": 15, "stored": false}));
        assert_eq!(d.borrow().limit(), 8999);
        let steps = [
            (minutes(30), json!({"minutes": 30, "stored": true}), 17999),
            (minutes(1), json!({"minutes": 1, "stored": true}), 599),
            (minutes(109), json!({"minutes": 109, "stored": true}), 65399),
            (Some(SwitchOff::NEVER), json!({"minutes": null, "stored": true}), 65535),
            (None, json!({"minutes": 15, "stored": false}), 8999),
        ];
        for (want, result, limit) in steps {
            assert_eq!(set(&mut *open(d), want), Ok(result.clone()));
            assert_eq!(get(&mut *open(d)), Ok(result), "over the dongle: {over_dongle}");
            assert_eq!(d.borrow().limit(), limit, "what the firmware makes of it");
            assert!(d.borrow().only_the_time_changed());
        }
    }
}

/// Every write wears the flash, and between erase and write the controller has another time.
#[test]
fn a_value_that_is_there_already_is_not_written_again() {
    for (limit, want) in [(Some(17999), minutes(30)), (Some(65535), Some(SwitchOff::NEVER)), (None, None)] {
        let d = &controller(false, limit);
        set(&mut *open(d), want).unwrap();
        assert!(only_read(d));
    }
}

/// Without the function the firmware ignores the value, and the user would wait for something that never comes. Another
/// firmware may even use the place.
#[test]
fn nothing_is_written_without_the_function() {
    let make = |file: &[u8], original| {
        let mut d = Device::new(CABLE, file);
        d.original = original;
        Rc::new(RefCell::new(d))
    };
    let devices = [
        ("the original", make(&made_up(CABLE, 110).0, Some(110))),
        ("another version", make(&made_up(CABLE, 109).0, Some(109))),
        // With marker, code and call, but the checksums are not the ones of our build.
        ("something that looks like ours", make(&extended().0, None)),
    ];
    for (what, d) in &devices {
        for over_dongle in [false, true] {
            d.borrow_mut().behind_dongle = over_dongle;
            assert_eq!(get(&mut *open(d)).unwrap_err().code, "no_function", "{what}");
            assert_eq!(set(&mut *open(d), minutes(30)).unwrap_err().code, "no_function", "{what}");
            assert!(only_read(d) && d.borrow().others_are_untouched(), "{what}");
        }
    }
    let mut beta = Fake::new(CABLE.pid());
    (beta.extended, beta.beta) = (true, true);
    assert_eq!(get(&mut beta).unwrap_err().code, "no_function", "a beta of 1.10 is not 1.10");
}

/// Safety: nobody knows what it is, and the erase takes the whole sector.
#[test]
fn what_is_not_ours_is_never_erased() {
    let own = [&record(17999)[..], &[0xFF; 24]].concat();
    type Parts = Vec<(usize, Vec<u8>)>;
    let cases: [(&str, Parts); 6] = [
        ("other data", vec![(0, vec![1, 2, 3])]),
        ("a write that was cut off", vec![(0, record(17999)[..5].to_vec())]),
        ("something behind an empty start", vec![(0x20, vec![0])]),
        ("the last byte", vec![(0xFFF, vec![0xFE])]),
        ("something behind our value", vec![(0, own.clone()), (0x800, vec![7])]),
        ("something in our 32 bytes", vec![(0, own), (31, vec![0])]),
    ];
    for (what, parts) in cases {
        for (over_dongle, want) in [(false, minutes(5)), (true, minutes(5)), (false, None), (false, minutes(30))] {
            let d = &controller(over_dongle, None);
            for (at, data) in &parts {
                d.borrow_mut().put(TIME + at, data);
            }
            let before = d.borrow().flash(TIME..TIME + 0x1000).to_vec();
            let e = set(&mut *open(d), want).unwrap_err();
            assert_eq!(e.code, "foreign_value", "a client can tell it from a controller without the function");
            assert!(e.msg.contains("did not write") && e.msg.contains("Nothing was changed"), "{what}: {}", e.msg);
            assert!(only_read(d) && d.borrow().flash(TIME..TIME + 0x1000) == before, "{what}");
        }
    }
}

/// Whatever goes wrong whenever: only this sector is touched, the controller has the old time, the new one or the
/// standard, and what the user is told is true.
#[test]
fn no_fault_at_any_packet_leaves_another_time_or_a_wrong_answer() {
    let mut ends = BTreeMap::<&str, usize>::new();
    let wants = [(minutes(1), 599), (Some(SwitchOff::NEVER), 65535), (None, 8999)];
    for (over_dongle, old) in [(false, None), (false, Some(17999)), (true, None), (true, Some(17999))] {
        for (want, new) in wants {
            let packets = {
                let d = &controller(over_dongle, old);
                set(&mut *open(d), want).unwrap();
                d.borrow().got.len()
            };
            for (n, fault) in (0..packets).flat_map(|n| Fault::ALL.map(|f| (n, f))) {
                let d = &controller(over_dongle, old);
                d.borrow_mut().fails_at(n, fault);
                let r = set(&mut *open(d), want);
                let what = format!("{fault:?} at {n} of {packets}, {old:?} to {new}, dongle: {over_dongle}: {r:?}");
                let written = d.borrow().got.iter().any(|g| matches!(g, (4, 0x03 | 0x04)));
                // Its power may be gone: what counts is what it does when it is on again.
                d.borrow_mut().power_on();
                let (limit, before) = (d.borrow().limit(), u32::from(old.unwrap_or(8999)));
                assert!(d.borrow().only_the_time_changed(), "{what}");
                let end = match &r {
                    Ok(_) => {
                        assert_eq!(limit, new, "{what}");
                        "done"
                    }
                    Err(e) if e.msg.contains("still counts") => {
                        assert_eq!(limit, before, "{what}");
                        "old"
                    }
                    Err(e) if e.msg.contains("No time is stored now") => {
                        assert_eq!(limit, 8999, "{what}");
                        "standard"
                    }
                    Err(e) if e.msg.contains("could not be read back") => {
                        assert!([before, new, 8999].contains(&limit), "{what}");
                        assert!(written && e.msg.contains("15 minutes"), "{what}");
                        "not known"
                    }
                    Err(_) => {
                        assert!(!written && limit == before, "{what}: something was changed, and nobody says so");
                        "nothing done"
                    }
                };
                *ends.entry(end).or_default() += 1;
                // One lost answer to a question is asked for again.
                let small = matches!(fault, Fault::LostReply | Fault::LostRequest | Fault::LateReply);
                let command = d.borrow().got[n];
                if small && !matches!(command, (4, 0x03 | 0x04)) {
                    assert_eq!(end, "done", "{what}");
                }
                // The next try works, unless the power went in the middle of the write, or the flash is worn out.
                let again = set(&mut *open(d), want);
                if again.is_err() {
                    let no_hope = [Fault::PowerLoss { half: true }, Fault::BadWrite { always: true }].contains(&fault);
                    assert!(no_hope && command == (4, 0x03), "{what}: {again:?}");
                    assert_eq!(d.borrow().limit(), 8999, "{what}");
                } else {
                    assert_eq!(d.borrow().limit(), new, "{what}");
                }
            }
        }
    }
    for end in ["done", "old", "standard", "not known", "nothing done"] {
        assert!(ends.contains_key(end), "no fault ended as {end}: {ends:?}");
    }
}

/// The controller acknowledges an erase that it did not do. Written over the old value, both would be lost.
#[test]
fn nothing_is_written_over_a_value_that_was_not_erased() {
    let d = &controller(false, Some(17999));
    d.borrow_mut().ignores_erase = true;
    let e = set(&mut *open(d), minutes(60)).unwrap_err();
    assert!(e.msg.contains("did not erase") && e.msg.contains("still counts"), "{}", e.msg);
    assert!(d.borrow().got.iter().all(|g| *g != (4, 0x03)) && d.borrow().limit() == 17999);
}

/// Over the dongle, a controller that was not used for a while goes off when the new time counts, or before that, when
/// the old one is erased and 15 minutes count. Then the new time never arrives, so the user must hear that it may be
/// lost, and a cause that is true: "longer than the new time" is not, for 60 minutes or never.
#[test]
fn a_controller_that_switches_itself_off_is_explained() {
    let never = Some(SwitchOff::NEVER);
    // The old limit, the new time, for how long it was not used, and what is stored after that.
    let cases = [
        (Some(65535), minutes(60), 12000, 8999),
        (Some(35999), never, 12000, 8999),
        (Some(65535), minutes(5), 12000, 8999),
        (Some(65535), None, 12000, 8999),
        (None, minutes(5), 6000, 2999),
    ];
    for (old, want, unused, limit) in cases {
        let d = &controller(true, old);
        d.borrow_mut().unused = unused;
        let msg = set(&mut *open(d), want).unwrap_err().msg;
        assert_eq!(d.borrow().limit(), limit, "{msg}");
        assert!(msg.contains("more than 15 minutes, which count while") && msg.contains("may be lost"), "{msg}");
        assert_eq!(msg.contains("5 min, the new time"), want == minutes(5), "{msg}");
        // What the message says to do.
        d.borrow_mut().power_on();
        set(&mut *open(d), want).unwrap();
    }
    // On the cable it stays on.
    let d = &controller(false, None);
    set(&mut *open(d), minutes(1)).unwrap();
    let write = d.borrow().got.iter().position(|g| *g == (4, 0x03)).unwrap();
    let d = &controller(false, None);
    d.borrow_mut().fails_at(write + 1, Fault::Silent);
    let msg = set(&mut *open(d), minutes(1)).unwrap_err().msg;
    assert!(msg.contains("could not be read back") && !msg.contains("switched itself off"), "{msg}");
}
