//! Against the simulated controller, over the cable and over the dongle, with every fault at every packet.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use eightbitdo_proto::update::modules;

use super::super::firmware::tests::Fake;
use super::super::update::Bus;
use super::super::update::sim::{Device, Fault, SETTINGS, Sim};
use super::super::update::tests::{TIME_ONLY, extended, made_up, older, with_functions};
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

/// A controller with the switch-off time alone, that holds `limit`, as the first build with it left it there.
fn controller(over_dongle: bool, limit: Option<u16>) -> Shared {
    let mut d = Device::new(CABLE, &extended().0);
    (d.original, d.functions, d.behind_dongle) = (Some(110), &TIME_ONLY, over_dongle);
    if let Some(limit) = limit {
        d.put(SETTINGS, &record(limit));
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
        assert_eq!(switch_off_get(&mut *open(d)).unwrap(), json!({"minutes": 15, "stored": false}));
        assert_eq!(d.borrow().limit(), 8999);
        let steps = [
            (minutes(30), json!({"minutes": 30, "stored": true}), 17999),
            (minutes(1), json!({"minutes": 1, "stored": true}), 599),
            (minutes(109), json!({"minutes": 109, "stored": true}), 65399),
            (Some(SwitchOff::NEVER), json!({"minutes": null, "stored": true}), 65535),
            (None, json!({"minutes": 15, "stored": false}), 8999),
        ];
        for (want, result, limit) in steps {
            assert_eq!(switch_off_set(&mut *open(d), want), Ok(result.clone()));
            assert_eq!(switch_off_get(&mut *open(d)), Ok(result), "over the dongle: {over_dongle}");
            assert_eq!(d.borrow().limit(), limit, "what the firmware makes of it");
            assert!(d.borrow().only_the_settings_changed());
        }
    }
}

/// Every write wears the flash, and between erase and write the controller has another time.
#[test]
fn a_value_that_is_there_already_is_not_written_again() {
    for (limit, want) in [(Some(17999), minutes(30)), (Some(65535), Some(SwitchOff::NEVER)), (None, None)] {
        let d = &controller(false, limit);
        switch_off_set(&mut *open(d), want).unwrap();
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
            assert_eq!(switch_off_get(&mut *open(d)).unwrap_err().code, "no_function", "{what}");
            assert_eq!(switch_off_set(&mut *open(d), minutes(30)).unwrap_err().code, "no_function", "{what}");
            assert!(only_read(d) && d.borrow().others_are_untouched(), "{what}");
        }
    }
    let mut beta = Fake::new(CABLE.pid());
    (beta.extended, beta.beta) = (true, true);
    assert_eq!(switch_off_get(&mut beta).unwrap_err().code, "no_function", "a beta of 1.10 is not 1.10");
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
                d.borrow_mut().put(SETTINGS + at, data);
            }
            let before = d.borrow().flash(SETTINGS..SETTINGS + 0x1000).to_vec();
            let e = switch_off_set(&mut *open(d), want).unwrap_err();
            assert_eq!(e.code, "foreign_value", "a client can tell it from a controller without the function");
            assert!(e.msg.contains("did not write") && e.msg.contains("Nothing was changed"), "{what}: {}", e.msg);
            assert!(only_read(d) && d.borrow().flash(SETTINGS..SETTINGS + 0x1000) == before, "{what}");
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
                switch_off_set(&mut *open(d), want).unwrap();
                d.borrow().got.len()
            };
            for (n, fault) in (0..packets).flat_map(|n| Fault::ALL.map(|f| (n, f))) {
                let d = &controller(over_dongle, old);
                d.borrow_mut().fails_at(n, fault);
                let r = switch_off_set(&mut *open(d), want);
                let what = format!("{fault:?} at {n} of {packets}, {old:?} to {new}, dongle: {over_dongle}: {r:?}");
                let written = d.borrow().got.iter().any(|g| matches!(g, (4, 0x03 | 0x04)));
                // Its power may be gone: what counts is what it does when it is on again.
                d.borrow_mut().power_on();
                let (limit, before) = (d.borrow().limit(), u32::from(old.unwrap_or(8999)));
                assert!(d.borrow().only_the_settings_changed(), "{what}");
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
                let again = switch_off_set(&mut *open(d), want);
                if again.is_err() {
                    let no_hope = [Fault::PowerLoss { half: true }, Fault::BadWrite { always: true }].contains(&fault);
                    assert!(no_hope && command == (4, 0x03), "{what}: {again:?}");
                    assert_eq!(d.borrow().limit(), 8999, "{what}");
                    if fault == (Fault::PowerLoss { half: true }) {
                        assert_eq!(repair(&mut *open(d), true).unwrap()["repaired"], true, "{what}");
                        switch_off_set(&mut *open(d), want).unwrap();
                        assert_eq!(d.borrow().limit(), new, "{what}");
                    }
                } else {
                    assert_eq!(d.borrow().limit(), new, "{what}");
                }
            }
        }
    }
    // Everything else is repaired. "old" needs a controller that does not erase at all, see below.
    for end in ["done", "standard", "not known", "nothing done"] {
        assert!(ends.contains_key(end), "no fault ended as {end}: {ends:?}");
    }
}

/// The controller acknowledges an erase that it did not do. Written over the old value, both would be lost.
#[test]
fn nothing_is_written_over_a_value_that_was_not_erased() {
    let d = &controller(false, Some(17999));
    d.borrow_mut().ignores_erase = true;
    let e = switch_off_set(&mut *open(d), minutes(60)).unwrap_err();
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
        let msg = switch_off_set(&mut *open(d), want).unwrap_err().msg;
        assert_eq!(d.borrow().limit(), limit, "{msg}");
        assert!(msg.contains("more than 15 minutes, which count while") && msg.contains("may be lost"), "{msg}");
        assert_eq!(msg.contains("5 min, the new time"), want == minutes(5), "{msg}");
        // What the message says to do.
        d.borrow_mut().power_on();
        switch_off_set(&mut *open(d), want).unwrap();
    }
    // On the cable it stays on.
    let d = &controller(false, None);
    switch_off_set(&mut *open(d), minutes(1)).unwrap();
    let write = d.borrow().got.iter().position(|g| *g == (4, 0x03)).unwrap();
    let d = &controller(false, None);
    d.borrow_mut().fails_at(write + 1, Fault::Silent);
    let msg = switch_off_set(&mut *open(d), minutes(1)).unwrap_err().msg;
    assert!(msg.contains("could not be read back") && !msg.contains("switched itself off"), "{msg}");
}

fn percent_of(p: u8) -> Option<HomeLed> {
    Some(HomeLed::new(p).unwrap())
}

fn rings(kind: Kind) -> RingsWant {
    RingsWant { kind, speed: None, brightness: None, color: None, color2: None }
}

/// Without a look at what was there before.
fn switch_on(t: &mut dyn Transport, want: RingsWant) -> Result<Outcome, OpError> {
    rings_set(t, want, &mut None)
}

/// The record of the rainbow as its function wants it, and what is drawn then.
const RAINBOW: [u8; 10] = [1, 26, 255, 0, 255, 255, 255, 0, 0, 0];

/// A controller with all functions. `full`: 30 minutes, 40 %, and the rainbow, which is on.
fn with_all(over_dongle: bool, full: bool) -> Shared {
    let mut d = Device::new(CABLE, &with_functions(&modules::ALL).0);
    (d.original, d.functions, d.behind_dongle) = (Some(110), &modules::ALL, over_dongle);
    if full {
        d.put(SETTINGS, &record(17999));
        d.put(SETTINGS + 0x20, b"HOME\x20\x03\xDF\xFC");
        let check = !RAINBOW.iter().map(|&b| u16::from(b)).sum::<u16>();
        d.put(SETTINGS + 0xE0, &[&b"RNG1"[..], &RAINBOW, &check.to_le_bytes()].concat());
        d.effect = 7;
        assert_eq!(shown(&d), (17999, 800, Some(RAINBOW.to_vec())));
    }
    Rc::new(RefCell::new(d))
}

/// What the functions make of their records.
fn shown(d: &Device) -> (u32, u32, Option<Vec<u8>>) {
    (d.limit(), d.home_led(), d.rings())
}

/// They share a sector that is only erased as a whole.
#[test]
fn a_change_of_one_value_keeps_the_others() {
    for over_dongle in [false, true] {
        let d = &with_all(over_dongle, true);
        let rainbow = || Some(RAINBOW.to_vec());
        assert_eq!(home_led_get(&mut *open(d)).unwrap(), json!({"percent": 40, "stored": true}));
        assert_eq!(home_led_set(&mut *open(d), percent_of(0)).unwrap(), json!({"percent": 0, "stored": true}));
        assert_eq!(shown(&d.borrow()), (17999, 0, rainbow()));
        switch_off_set(&mut *open(d), Some(SwitchOff::NEVER)).unwrap();
        assert_eq!(shown(&d.borrow()), (65535, 0, rainbow()));
        assert_eq!(home_led_set(&mut *open(d), None).unwrap(), json!({"percent": 100, "stored": false}));
        assert_eq!(shown(&d.borrow()), (65535, 2000, rainbow()));
        switch_off_set(&mut *open(d), None).unwrap();
        assert_eq!(shown(&d.borrow()), (8999, 2000, rainbow()));
        switch_on(&mut *open(d), rings(Kind::Battery)).unwrap();
        assert_eq!(shown(&d.borrow()).2.unwrap()[0], 4);
        assert!(d.borrow().only_the_settings_changed());
        assert_eq!(d.borrow().effect_writes, 1, "only for the ring light");
    }
}

/// An erase would put the values of the others at risk for nothing.
#[test]
fn a_value_goes_into_its_empty_place_without_an_erase_if_there_are_others() {
    let d = &with_all(false, false);
    let erases = || d.borrow().got.iter().filter(|g| **g == (4, 0x04)).count();
    switch_off_set(&mut *open(d), minutes(30)).unwrap();
    let first = erases();
    home_led_set(&mut *open(d), percent_of(40)).unwrap();
    switch_on(&mut *open(d), rings(Kind::Rainbow)).unwrap();
    assert_eq!((first, erases()), (1, 1));
    assert_eq!(shown(&d.borrow()), (17999, 800, Some(RAINBOW.to_vec())));
}

/// The controller of the first build with the time has only that one in the sector. It is the same layout.
#[test]
fn the_time_of_the_first_build_stays_when_functions_are_added() {
    let d = &with_all(true, false);
    d.borrow_mut().put(SETTINGS, &record(35999));
    assert_eq!(switch_off_get(&mut *open(d)).unwrap(), json!({"minutes": 60, "stored": true}));
    home_led_set(&mut *open(d), percent_of(10)).unwrap();
    switch_on(&mut *open(d), rings(Kind::Comet)).unwrap();
    home_led_set(&mut *open(d), percent_of(20)).unwrap();
    let (limit, light, drawn) = shown(&d.borrow());
    assert_eq!((limit, light, drawn.unwrap()[0]), (35999, 400, 2));
}

/// As [`with_all`] with everything set, with the functions as `release` had them.
fn with_older(over_dongle: bool, release: u8) -> Shared {
    let settings = with_all(over_dongle, true).borrow().flash(SETTINGS..SETTINGS + 0x1000).to_vec();
    let mut d = Device::new(CABLE, &older(&modules::ALL, release));
    d.put(SETTINGS, &settings);
    (d.original, d.functions, d.release) = (Some(110), &modules::ALL, release);
    (d.behind_dongle, d.effect) = (over_dongle, 7);
    Rc::new(RefCell::new(d))
}

/// Version 1 of the ring light sends nothing for an effect that it does not know: the rings would keep the last picture.
#[test]
fn a_new_effect_is_refused_by_the_older_ring_light() {
    for over_dongle in [false, true] {
        let d = &with_older(over_dongle, 1);
        let get = rings_get(&mut *open(d)).unwrap().result;
        assert_eq!(get["effects"], json!(["rainbow", "comet", "sparks", "battery"]));
        let e = switch_on(&mut *open(d), rings(Kind::Sticks)).unwrap_err();
        assert!(e.code == "older_function" && e.msg.contains("Nothing was changed"), "{}", e.msg);
        assert!(only_read_or_asked(d) && shown(&d.borrow()).2 == Some(RAINBOW.to_vec()));
        // The rest works as before.
        home_led_set(&mut *open(d), percent_of(10)).unwrap();
        switch_on(&mut *open(d), rings(Kind::Battery)).unwrap();
        assert_eq!(shown(&d.borrow()).2.unwrap()[0], 4);

        let d = &with_all(over_dongle, true);
        switch_on(&mut *open(d), rings(Kind::Sticks)).unwrap();
        assert_eq!(shown(&d.borrow()).2.unwrap(), [5, 38, 255, 0, 0xC0, 0x40, 0xFF, 0, 0, 0x10]);
    }
}

/// A function is not there because another one is.
#[test]
fn each_function_is_needed_for_its_own_value() {
    let d = &controller(false, Some(17999));
    d.borrow_mut().effect = 7;
    let errors = [
        home_led_get(&mut *open(d)).unwrap_err(),
        home_led_set(&mut *open(d), percent_of(5)).unwrap_err(),
        rings_get(&mut *open(d)).unwrap_err(),
        switch_on(&mut *open(d), rings(Kind::Comet)).unwrap_err(),
    ];
    assert!(errors.iter().all(|e| e.code == "no_function") && only_read_or_asked(d));
    assert!(errors[0].msg.contains("Home LED") && errors[2].msg.contains("ring light"));
    // The way back from dark rings has to work without the function.
    let out = rings_off(&mut *open(d), None).unwrap();
    assert_eq!((out.result, d.borrow().effect), (json!({"on": false, "led": "Dynamic"}), 2));
}

/// As [`only_read`], also for the lighting effect.
fn only_read_or_asked(d: &Shared) -> bool {
    d.borrow().got.iter().all(|g| matches!(g, (4, 0x00 | 0x21 | 0x41) | (5 | 6, 0x05 | 0xC3)))
}

/// Safety: the erase takes the places of all functions, so one of them is enough to refuse every change.
#[test]
fn something_foreign_in_any_place_blocks_every_change() {
    for (at, data) in
        [(0, &b"OFF"[..]), (0x20, b"HOME\x20\x03"), (0x40, b"x"), (0xE0, b"RNG1"), (0xE4, b"\x06"), (0xFFF, b"\0")]
    {
        let d = &with_all(false, true);
        d.borrow_mut().put(SETTINGS + at, data);
        // A bit that is 0 already changes nothing: make sure that something is different.
        d.borrow_mut().put(SETTINGS + at + usize::from(at < 0xE0) * 4, &[0x11]);
        let before = d.borrow().flash(SETTINGS..SETTINGS + 0x1000).to_vec();
        let (time, light) = (switch_off_set(&mut *open(d), None), home_led_set(&mut *open(d), percent_of(40)));
        let ring = switch_on(&mut *open(d), rings(Kind::Rainbow));
        for (m, e) in [(0, time.unwrap_err()), (0x20, light.unwrap_err()), (0xE0, ring.unwrap_err())] {
            assert_eq!(e.code, "foreign_value", "{at:#x}");
            // Which value counts now is only certain if it could be read.
            let own = (m..m + 0x20).contains(&at);
            assert_eq!(e.msg.contains("from before still counts"), !own, "{at:#x}: {}", e.msg);
        }
        assert!(only_read_or_asked(d) && d.borrow().flash(SETTINGS..SETTINGS + 0x1000) == before, "{at:#x}");
    }
}

/// The effect is a write in the second chip, which wears it. Before version 3 with its star button nobody else changes it,
/// so it is not sent again for a new colour, nor to switch off what is off.
#[test]
fn an_older_ring_light_is_switched_on_once() {
    for (over_dongle, release) in [(false, 1), (true, 1), (false, 2), (true, 2)] {
        let d = &with_older(over_dongle, release);
        let get = rings_get(&mut *open(d)).unwrap().result;
        assert_eq!((&get["version"], &get["shown"]), (&json!(release), &json!("rainbow")));
        switch_on(&mut *open(d), rings(Kind::Battery)).unwrap();
        assert_eq!(d.borrow().effect_writes, 0);
        d.borrow_mut().effect = 2;
        assert_eq!(rings_off(&mut *open(d), Some(LedEffect::Custom)).unwrap().result["led"], "Dynamic");
        assert_eq!(d.borrow().effect_writes, 0, "it was off");
        switch_on(&mut *open(d), rings(Kind::Battery)).unwrap();
        assert_eq!((d.borrow().effect, d.borrow().effect_writes), (7, 1));
        // Another firmware can have left a number that these do not draw. It is still not an effect of the controller.
        d.borrow_mut().effect = 9;
        let get = rings_get(&mut *open(d)).unwrap().result;
        assert_eq!((&get["on"], &get["shown"]), (&json!(false), &json!(null)));
        rings_off(&mut *open(d), None).unwrap();
        assert_eq!(d.borrow().effect, 2);
    }
}

/// Version 3 is on a controller too. Its rings have other standard colours for the sparks, so the program must not name
/// or store those of version 4 for it. The rest is the same.
#[test]
fn the_standard_of_the_sparks_is_the_one_of_the_ring_light_that_is_there() {
    let sparks = [
        (3, "40c0ff", "080008", [3, 77, 204, 0, 0xC0, 0x40, 0xFF, 0, 8, 8]),
        (4, "ffe0a0", "080200", [3, 77, 204, 0, 0xE0, 0xFF, 0xA0, 2, 8, 0]),
    ];
    for (version, color, color2, drawn) in sparks {
        for over_dongle in [false, true] {
            let d = &with_older(over_dongle, version);
            assert_eq!(rings_get(&mut *open(d)).unwrap().result["version"], version);
            let r = switch_on(&mut *open(d), rings(Kind::Sparks)).unwrap().result;
            assert_eq!((&r["speed"], &r["color"], &r["color2"]), (&json!(30), &json!(color), &json!(color2)));
            assert_eq!((d.borrow().rings().unwrap(), d.borrow().effect_writes), (drawn.to_vec(), 1));
            // What the star button shows with another record is the same, with the brightness of that one.
            let dim = RingsWant { brightness: Percent::new(80), ..rings(Kind::Comet) };
            switch_on(&mut *open(d), dim).unwrap();
            d.borrow_mut().effect = 10;
            assert_eq!(d.borrow().rings().unwrap(), drawn);
        }
    }
}

/// The star button chooses an effect without the record. The user sees which one, and changing or switching off works
/// from there as from the stored one.
#[test]
fn an_effect_of_the_star_button_is_shown_and_can_be_left() {
    for over_dongle in [false, true] {
        for (n, name) in [(8, "rainbow"), (9, "comet"), (10, "sparks"), (11, "battery"), (12, "sticks")] {
            let d = &with_all(over_dongle, true);
            d.borrow_mut().effect = n;
            let get = rings_get(&mut *open(d)).unwrap().result;
            assert_eq!((&get["on"], &get["shown"], &get["effect"]), (&json!(true), &json!(name), &json!("rainbow")));
            assert_eq!(d.borrow().rings().unwrap()[0], n - 7);
            // It is no effect of the controller to go back to later.
            let mut stock = Some(LedEffect::Custom);
            rings_set(&mut *open(d), rings(Kind::Comet), &mut stock).unwrap();
            assert_eq!((d.borrow().effect, stock), (7, Some(LedEffect::Custom)));
            d.borrow_mut().effect = n;
            assert_eq!(rings_off(&mut *open(d), stock).unwrap().result, json!({"on": false, "led": "Custom"}));
            assert_eq!(d.borrow().effect, 4);
        }
        // A number that nobody knows is neither ours nor off.
        let d = &with_all(over_dongle, true);
        d.borrow_mut().effect = 13;
        let get = rings_get(&mut *open(d)).unwrap().result;
        assert_eq!((&get["on"], &get["led"]), (&json!(false), &json!({"Other": 13})));
    }
}

/// The second chip hears of the star button up to 3 s later. What the user does in the program after the press has to win,
/// also if the controller already seems to have the wanted effect.
#[test]
fn a_command_wins_against_a_star_press_that_is_still_on_its_way() {
    fn led(t: &mut dyn Transport, e: LedEffect) -> Result<Outcome, OpError> {
        super::super::run(&super::super::Op::LedSet(e), None, t, &mut |_, _, _| {})
    }
    let changes: [(Change, u8, u8); 6] = [
        (|t| switch_on(t, rings(Kind::Rainbow)), 7, 7),
        (|t| switch_on(t, rings(Kind::Comet)), 2, 7),
        (|t| rings_off(t, Some(LedEffect::Custom)), 9, 4),
        (|t| rings_off(t, Some(LedEffect::Custom)), 6, 6),
        (|t| led(t, LedEffect::Hotwheel), 3, 3),
        (|t| led(t, LedEffect::Off), 12, 6),
    ];
    for (i, (change, before, after)) in changes.into_iter().enumerate() {
        for (over_dongle, later) in [(false, 1500), (false, 3000), (true, 3000)] {
            let d = &with_all(over_dongle, true);
            d.borrow_mut().effect = before;
            d.borrow_mut().press_star(10, Duration::from_millis(later));
            change(&mut *open(d)).unwrap();
            d.borrow_mut().wait(Duration::from_secs(5));
            assert_eq!((d.borrow().effect, d.borrow().effect_writes), (after, 1), "{i}, {later} ms");
        }
    }
}

/// A command that comes while the second chip saves is acknowledged and lost, so it is sent once more. An answer that is
/// only late must not cost another write.
#[test]
fn a_lost_effect_is_sent_once_more_and_a_late_answer_is_waited_for() {
    let sent = |d: &Shared| d.borrow().got.iter().filter(|g| **g == (4, 0x40)).count();
    let d = &with_all(false, true);
    d.borrow_mut().effect = 2;
    d.borrow_mut().lost_effects = 1;
    switch_on(&mut *open(d), rings(Kind::Comet)).unwrap();
    assert_eq!((d.borrow().effect, sent(d)), (7, 2));

    let d = &with_all(false, true);
    d.borrow_mut().lost_effects = 2;
    assert!(rings_off(&mut *open(d), None).unwrap_err().msg.contains("did not switch the ring light off"));
    assert_eq!(sent(d), 2, "not for ever");

    let d = &with_all(false, true);
    d.borrow_mut().saves_effect_for = Duration::from_millis(900);
    assert_eq!(rings_off(&mut *open(d), Some(LedEffect::Custom)).unwrap().result["led"], "Custom");
    assert_eq!((d.borrow().effect, sent(d)), (4, 1));

    // Already the wanted one, but only because the second chip is still saving what the star button chose.
    let d = &with_all(false, true);
    d.borrow_mut().effect = 2;
    d.borrow_mut().saves_effect_for = Duration::from_millis(500);
    d.borrow_mut().lost_effects = 1;
    d.borrow_mut().press_star(8, Duration::ZERO);
    assert_eq!(rings_off(&mut *open(d), None).unwrap().result["led"], "Dynamic");
    assert_eq!((d.borrow().effect, sent(d)), (2, 2));
}

/// Every command for the effect is sent, for only that beats a star press on its way (see above).
#[test]
fn the_ring_light_is_switched_on_and_off_to_what_was_there() {
    let effects = ["rainbow", "comet", "sparks", "battery", "sticks"];
    for over_dongle in [false, true] {
        let d = &with_all(over_dongle, false);
        d.borrow_mut().effect = 4;
        assert_eq!(
            rings_get(&mut *open(d)).unwrap().result,
            json!({"on": false, "stored": false, "led": "Custom", "version": 4, "effects": effects})
        );
        let mut stock = None;
        let out = rings_set(&mut *open(d), rings(Kind::Comet), &mut stock).unwrap();
        let mut want = json!({"on": true, "shown": "comet", "stored": true, "effect": "comet", "speed": 20, "brightness": 100,
            "color": "ff6000", "color2": "000010", "led": {"Other": 7}});
        assert_eq!((&out.result, out.led, stock), (&want, Some(rings::EFFECT), Some(LedEffect::Custom)));
        (want["version"], want["effects"]) = (json!(4), json!(effects));
        assert_eq!(rings_get(&mut *open(d)).unwrap().result, want);
        assert_eq!(d.borrow().rings().unwrap(), [2, 51, 255, 0, 0x60, 0xFF, 0, 0, 0, 0x10]);
        // What is left out stays, but only for the same effect: the colors of the comet are no level of a battery.
        let slow = RingsWant { speed: Percent::new(5), ..rings(Kind::Comet) };
        rings_set(&mut *open(d), slow, &mut stock).unwrap();
        assert_eq!(stock, Some(LedEffect::Custom), "ours is nothing to go back to");
        let blue = RingsWant { color: Some(Colour(0xFF)), ..rings(Kind::Comet) };
        let r = switch_on(&mut *open(d), blue).unwrap().result;
        assert_eq!((&r["speed"], &r["color"], &r["color2"]), (&json!(5), &json!("0000ff"), &json!("000010")));
        let r = switch_on(&mut *open(d), rings(Kind::Battery)).unwrap().result;
        assert_eq!((&r["speed"], &r["color"]), (&json!(15), &json!("00ff20")));
        assert_eq!(d.borrow().effect_writes, 4);

        // Another effect: only `set` switches it on again, and reading does not.
        d.borrow_mut().effect = 2;
        assert_eq!(rings_get(&mut *open(d)).unwrap().result["on"], false);
        assert_eq!(rings_off(&mut *open(d), Some(LedEffect::Custom)).unwrap().result["led"], "Dynamic");
        assert_eq!((d.borrow().effect, d.borrow().effect_writes), (2, 5), "it was off");
        switch_on(&mut *open(d), rings(Kind::Battery)).unwrap();
        let off = rings_off(&mut *open(d), Some(LedEffect::Custom)).unwrap();
        assert_eq!((off.result, d.borrow().effect), (json!({"on": false, "led": "Custom"}), 4));
        assert_eq!(rings_get(&mut *open(d)).unwrap().result["effect"], "battery", "still stored");
    }
}

#[test]
fn a_ring_light_that_does_not_come_on_is_not_called_on() {
    let d = &with_all(false, false);
    d.borrow_mut().keeps_effect = true;
    let e = switch_on(&mut *open(d), rings(Kind::Comet)).unwrap_err();
    assert!(e.msg.contains("is stored") && e.msg.contains("did not switch it on"), "{}", e.msg);
    assert_eq!(d.borrow().effect_writes, 2, "it can have been lost, but not for ever");
    d.borrow_mut().effect = 7;
    assert!(rings_off(&mut *open(d), None).unwrap_err().msg.contains("did not switch the ring light off"));
}

type Change = fn(&mut dyn Transport) -> Result<Outcome, OpError>;

/// Whatever goes wrong whenever: only this sector is touched, no function ever has a value that nobody chose, and what the
/// user is told about this value and about those of the others is true.
#[test]
fn no_fault_at_any_packet_loses_another_value_without_a_word() {
    let changes: [(&Module, Change); 5] = [
        (&SWITCH_OFF, |t| switch_off_set(t, minutes(5)).map(|result| Outcome { result, ..Outcome::default() })),
        (&HOME_LED, |t| home_led_set(t, percent_of(10)).map(|result| Outcome { result, ..Outcome::default() })),
        (&HOME_LED, |t| home_led_set(t, None).map(|result| Outcome { result, ..Outcome::default() })),
        (&RINGS, |t| switch_on(t, rings(Kind::Sparks))),
        (&RINGS, |t| rings_off(t, None)),
    ];
    let mut ends = BTreeMap::<&str, usize>::new();
    for (over_dongle, full) in [(false, false), (false, true), (true, true)] {
        for (m, change) in changes {
            let make = || {
                let d = with_all(over_dongle, true);
                if !full {
                    // Its own place is empty: the write without an erase.
                    let at = SETTINGS + [0, 0x20, 0xE0][ALL.iter().position(|a| *a == m).unwrap()];
                    d.borrow_mut().put(at, &[0xFF; 32]);
                    d.borrow_mut().effect = 3;
                }
                d
            };
            // The records themselves, for the rings are only shown with their effect.
            let records = |d: &Shared| {
                let at = |o: usize| d.borrow().flash(SETTINGS + o..SETTINGS + o + 32).to_vec();
                [at(0), at(0x20), at(0xE0)]
            };
            let own = ALL.iter().position(|a| *a == m).unwrap();
            let (old, (new, packets)) = (records(&make()), {
                let d = make();
                change(&mut *open(&d)).unwrap();
                (records(&d), d.borrow().got.len())
            });
            for (n, fault) in (0..packets).flat_map(|n| Fault::ALL.map(|f| (n, f))) {
                let d = &make();
                d.borrow_mut().fails_at(n, fault);
                let r = change(&mut *open(d));
                let what =
                    format!("{fault:?} at {n} of {packets}, {}, dongle: {over_dongle}, full: {full}: {r:?}", m.name);
                let written = d.borrow().got.iter().any(|g| matches!(g, (4, 0x03 | 0x04)));
                d.borrow_mut().power_on();
                assert!(d.borrow().only_the_settings_changed(), "{what}");
                let now = records(d);
                let whole = |i: usize| now[i] == old[i] || now[i] == new[i];
                let kept = (0..3).filter(|i| *i != own).all(|i| now[i] == old[i]);
                let command = d.borrow().got[n];
                // Read as its code does it: what is not whole counts as nothing.
                let (limit, light, _) = shown(&d.borrow());
                assert!([17999, 2999, 8999].contains(&limit) && [800, 200, 2000].contains(&light), "{what}");
                let end = match &r {
                    Ok(_) => {
                        assert!(now == new, "{what}");
                        let (effect, writes) = (d.borrow().effect, d.borrow().effect_writes);
                        assert_eq!(effect == 7, if *m == RINGS { !new.eq(&old) } else { full }, "{what}");
                        assert!(writes <= 1 || command == (4, 0x40), "{what}: {writes} writes");
                        "done"
                    }
                    Err(e) if e.msg.contains("are as before") => {
                        assert_eq!(e.msg.contains("not changed as wanted"), now[own] != new[own], "{what}");
                        assert!(kept && whole(own) || kept && now[own] == [0xFF; 32], "{what}");
                        "others kept"
                    }
                    Err(e) if e.msg.contains("To store them again") => {
                        assert_eq!(e.msg.contains("not changed as wanted"), now[own] != new[own], "{what}");
                        for (i, name) in
                            ["switch-off set 30", "home-led set 40", "rings set rainbow"].iter().enumerate()
                        {
                            let lost = i != own && now[i] != old[i];
                            assert_eq!(e.msg.contains(name), lost, "{what}");
                        }
                        "others lost"
                    }
                    Err(e) if e.msg.contains("could not be read back") => {
                        assert!(written && e.msg.contains("may be lost too"), "{what}");
                        "not known"
                    }
                    Err(e) if e.msg.contains("ring light is stored") => {
                        assert!(now == new, "{what}");
                        "not on"
                    }
                    Err(_) => {
                        assert!(!written && now == old, "{what}: something was changed, and nobody says so");
                        "nothing done"
                    }
                };
                *ends.entry(end).or_default() += 1;
                // One answer that is lost, or one bad write, must not cost anything.
                let small = [Fault::LostReply, Fault::LostRequest, Fault::LateReply, Fault::BadWrite { always: false }];
                if small.contains(&fault) {
                    assert_eq!(end, "done", "{what}");
                }
            }
        }
    }
    for end in ["done", "others kept", "others lost", "not known", "not on", "nothing done"] {
        assert!(ends.contains_key(end), "no fault ended as {end}: {ends:?}");
    }
}

/// Over the dongle all values are gone if the controller switches itself off between erase and write. Then the user has
/// to know them, for nobody else does.
#[test]
fn what_may_be_lost_with_a_controller_that_goes_off_is_named() {
    let d = &with_all(true, true);
    d.borrow_mut().unused = 12000;
    let msg = home_led_set(&mut *open(d), percent_of(10)).unwrap_err().msg;
    assert_eq!(shown(&d.borrow()).0, 8999, "erased");
    for part in
        ["may be lost too", "switch-off set 30", "rings set rainbow --speed 10 --brightness 100", "press a button"]
    {
        assert!(msg.contains(part), "{part}: {msg}");
    }
}

/// The packet with which `change` writes its last record.
fn last_write(over_dongle: bool, change: Change) -> usize {
    let d = &with_all(over_dongle, true);
    change(&mut *open(d)).unwrap();
    d.borrow().got.iter().rposition(|g| *g == (4, 0x03)).unwrap()
}

/// All values share one place, so one write that is cut off would lock those of all functions for good.
#[test]
fn a_write_that_was_cut_off_can_be_repaired() {
    let new_time: Change = |t| {
        switch_off_set(t, minutes(5))?;
        Ok(Outcome::default())
    };
    for over_dongle in [false, true] {
        let d = &with_all(over_dongle, true);
        d.borrow_mut().fails_at(last_write(over_dongle, new_time), Fault::PowerLoss { half: true });
        new_time(&mut *open(d)).unwrap_err();
        d.borrow_mut().power_on();
        assert_eq!(shown(&d.borrow()), (2999, 800, None), "the ring light was the last one");
        for e in [
            switch_off_set(&mut *open(d), None).unwrap_err(),
            home_led_set(&mut *open(d), None).unwrap_err(),
            switch_on(&mut *open(d), rings(Kind::Comet)).unwrap_err(),
            rings_get(&mut *open(d)).unwrap_err(),
        ] {
            assert!(e.code == "foreign_value" && e.msg.contains("settings extra repair"), "{}", e.msg);
        }
        // Looking changes nothing.
        let mut want = json!({"damaged": true, "repaired": false, "lost": ["rings"],
            "kept": ["switch-off set 5", "home-led set 40"]});
        d.borrow_mut().got.clear();
        assert_eq!(repair(&mut *open(d), false).unwrap(), want);
        assert!(only_read(d));
        want["repaired"] = json!(true);
        assert_eq!(repair(&mut *open(d), true).unwrap(), want);
        assert_eq!(shown(&d.borrow()), (2999, 800, None));
        assert!(d.borrow().only_the_settings_changed());
        // Once is enough, and a second time does not wear the flash.
        d.borrow_mut().got.clear();
        let again = repair(&mut *open(d), true).unwrap();
        assert!(again["damaged"] == false && again["repaired"] == false && only_read(d), "{again}");
        switch_on(&mut *open(d), rings(Kind::Comet)).unwrap();
        assert_eq!(shown(&d.borrow()).2.unwrap()[0], 2);
    }
}

/// It is the only thing that erases what is not ours, so it needs the same certainty about what runs.
#[test]
fn nothing_is_repaired_without_an_extra_function() {
    let mut d = Device::new(CABLE, &made_up(CABLE, 110).0);
    d.original = Some(110);
    d.put(SETTINGS, b"x");
    let d = &Rc::new(RefCell::new(d));
    assert_eq!(repair(&mut *open(d), true).unwrap_err().code, "no_function");
    assert!(only_read(d));
}

/// Whatever goes wrong whenever: no value is lost without a word, "repaired" is true, and the same command goes on.
#[test]
fn no_fault_at_any_packet_of_a_repair_loses_a_value_without_a_word() {
    // In the place of a function, and next to all of them, where every value is still right.
    for (over_dongle, at) in [(false, 0xE0), (true, 0xE0), (false, 0x800)] {
        let make = || {
            let d = with_all(over_dongle, true);
            d.borrow_mut().put(SETTINGS + at, b"cut off");
            d
        };
        let values = |d: &Shared| (d.borrow().limit(), d.borrow().home_led());
        let packets = {
            let d = &make();
            repair(&mut *open(d), true).unwrap();
            d.borrow().got.len()
        };
        for (n, fault) in (0..packets).flat_map(|n| Fault::ALL.map(|f| (n, f))) {
            let d = &make();
            d.borrow_mut().fails_at(n, fault);
            let r = repair(&mut *open(d), true);
            let what = format!("{fault:?} at {n} of {packets}, {at:#x}, dongle: {over_dongle}: {r:?}");
            d.borrow_mut().power_on();
            assert!(d.borrow().only_the_settings_changed(), "{what}");
            let left = d.borrow().flash(SETTINGS + at..SETTINGS + at + 7) == b"cut off";
            match &r {
                Ok(_) => assert!(!left && values(d) == (17999, 800), "{what}"),
                Err(e) if e.msg.contains("To store them again") => {
                    assert!(e.msg.contains("switch-off set 30") && e.msg.contains("home-led set 40"), "{what}");
                }
                Err(_) => assert_eq!(values(d), (17999, 800), "{what}"),
            }
            if fault != (Fault::BadWrite { always: true }) {
                repair(&mut *open(d), true).unwrap_or_else(|e| panic!("{what}, then again: {e:?}"));
                assert_eq!(repair(&mut *open(d), false).unwrap()["damaged"], false, "{what}");
                switch_off_set(&mut *open(d), minutes(30)).unwrap();
            }
        }
    }
}

/// If the link breaks behind the command, the ring light is on, and nobody can ask for the effect from before any more.
#[test]
fn the_effect_from_before_is_known_also_if_the_link_breaks() {
    let make = || {
        let d = with_all(false, false);
        d.borrow_mut().effect = 4;
        d
    };
    let d = &make();
    switch_on(&mut *open(d), rings(Kind::Comet)).unwrap();
    let on = d.borrow().got.iter().position(|g| *g == (4, 0x40)).unwrap();
    for (n, fault) in [(on, Fault::Unplugged { done: true }), (on + 1, Fault::Silent)] {
        let (d, mut stock) = (&make(), None);
        d.borrow_mut().fails_at(n, fault);
        rings_set(&mut *open(d), rings(Kind::Comet), &mut stock).unwrap_err();
        assert_eq!((d.borrow().effect, stock), (7, Some(LedEffect::Custom)));
        // Trying it again, as the message says, finds the ring light on.
        d.borrow_mut().power_on();
        rings_set(&mut *open(d), rings(Kind::Comet), &mut stock).unwrap();
        rings_off(&mut *open(d), stock).unwrap();
        assert_eq!(d.borrow().effect, 4);
    }
}
