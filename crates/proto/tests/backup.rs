//! The backup file: what comes back from it, and what must never get from a file to the controller.

use eightbitdo_proto::backup::{Backup, MAX_LEN, Restore, Store, utc};
use eightbitdo_proto::kept::{Contents, Kept, Reading, Steps, add_macro, copy_without_macros};
use eightbitdo_proto::macros::{MAX_STEPS, MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{Colour, Config, GamepadMode, LedEffect, Marker, Name, Output, Slot};
use serde_json::{Value, json};
use std::time::{Duration, UNIX_EPOCH};

const IMG_17: &[u8] = include_bytes!("fixtures/img_17_R_972.bin");

fn profile(name: &str, macros: &[(u8, usize)]) -> Kept {
    let mut slot = copy_without_macros(&Config::from_slice(IMG_17).unwrap().slots[0]);
    (slot.marker, slot.name) = (Marker::ENABLED, Name::new(name).unwrap());
    let mut k = Kept { slot, steps: Steps::default(), missing: vec![] };
    for (index, n) in macros {
        let step = MacroStep { ms: 65535, keys: 0xFFFF, trigger: 65535, left_joy: 0x7F7F, right_joy: 0x7F7F };
        let file = MacroFile { cycles: u32::MAX, interval_ms: u32::MAX, steps: vec![step; *n] };
        let up = MacroUpload { slot: 0, index: *index, name: format!("m{index}"), trigger: Output::P1, file };
        add_macro(&mut k.slot, &mut k.steps, &up).unwrap();
    }
    k
}

fn backup(mode: GamepadMode, slots: [Option<Kept>; 3]) -> Backup {
    let active = slots.iter().position(Option::is_some);
    let c = Contents { mode, active, slots };
    let time = UNIX_EPOCH + Duration::from_secs(1_798_000_000);
    Backup::new(c, &json!({"effect": "Custom"}), "ultimate2", Some("1.10"), time).unwrap()
}

fn sample() -> Backup {
    backup(GamepadMode::Windows, [Some(profile("GTA", &[(1, 3), (3, 1)])), None, Some(profile("Race", &[]))])
}

#[test]
fn a_backup_comes_back_unchanged_and_tells_nothing_about_the_controller() {
    let b = sample();
    b.check().unwrap();
    assert_eq!(Backup::parse(b.to_text().as_bytes()), Ok(b.clone()));
    let v: Value = serde_json::from_str(&b.to_text()).unwrap();
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    // Anything that is added here must not identify somebody's controller.
    assert_eq!(keys(&v), ["active", "controller", "format", "led", "saved", "slots", "tool", "version"]);
    assert_eq!(keys(&v["controller"]), ["firmware", "model", "store"]);
    assert_eq!(v["slots"][1], Value::Null);
    // The profile part names no macros: given to `profile set`, it cannot start steps that are not there.
    assert_eq!(v["slots"][0]["profile"]["macros"]["total_cnt"], 0);
}

/// The limit keeps a wrong file from filling the memory; it must not refuse a real one.
#[test]
fn the_fullest_controller_fits_and_longer_files_are_not_read() {
    let full = || Some(profile("ÄÖÜäöü§§ÄÖÜäöü§§", &[0, 1, 2, 3].map(|i| (i, MAX_STEPS))));
    let text = backup(GamepadMode::Windows, [full(), full(), full()]).to_text();
    assert!(text.len() < MAX_LEN / 2, "{}", text.len());
    assert!(Backup::read(text.as_bytes()).is_ok());
    // Would never end.
    assert!(Backup::read(std::io::repeat(b' ')).unwrap_err().contains("too large"));
}

#[test]
fn a_truncated_file_is_refused_at_every_length() {
    let text = sample().to_text();
    let end = text.trim_end().len();
    for n in (0..end).step_by(7).chain(end - 40..end) {
        assert!(Backup::parse(&text.as_bytes()[..n]).is_err(), "{n} bytes");
    }
}

/// Each of these would reach the controller, or silently restore something else than the file seems to say.
#[test]
fn edited_files_are_refused() {
    let good: Value = serde_json::from_str(&sample().to_text()).unwrap();
    let refused = |what: &str, says: &str, edit: &dyn Fn(&mut Value)| {
        let mut v = good.clone();
        edit(&mut v);
        assert_ne!(v, good, "{what}");
        let e = Backup::parse(v.to_string().as_bytes()).expect_err(what);
        assert!(e.contains(says), "{what}: {e}");
    };
    let p = |v: &mut Value, record: &str, key: &str, new: Value| v["slots"][0]["profile"][record][key] = new;
    refused("another file", "no backup", &|v| v["format"] = json!("8bitdo4linux-profile"));
    refused("newer", "newer version", &|v| {
        v["version"] = json!(2);
        v["slots"] = json!("whatever that will be");
    });
    refused("no version", "no valid version", &|v| v["version"] = Value::Null);
    refused("two slots", "damaged", &|v| _ = v["slots"].as_array_mut().unwrap().pop());
    refused("four slots", "damaged", &|v| v["slots"].as_array_mut().unwrap().push(Value::Null));
    refused("active left out", "active", &|v| _ = v.as_object_mut().unwrap().remove("active"));
    refused("a misspelled field", "unknown field", &|v| v["activ"] = json!(0));
    refused("misspelled inside", "sticks.left_strat", &|v| p(v, "sticks", "left_strat", json!(9)));
    refused("one more in a macro", "file.repeat", &|v| v["slots"][0]["macros"][0]["file"]["repeat"] = json!(2));
    refused("one more in a step", "steps.1.wait", &|v| {
        v["slots"][0]["macros"][0]["file"]["steps"][1]["wait"] = json!(2);
    });
    refused("no name", "profile.name", &|v| _ = v["slots"][0]["profile"].as_object_mut().unwrap().remove("name"));
    refused("an empty slot active", "active profile", &|v| v["active"] = json!(1));
    refused("slot 7 active", "active profile", &|v| v["active"] = json!(7));
    refused("effect", "lighting effect", &|v| v["led"] = json!({"Other": 9}));
    refused("text", "no plain text", &|v| v["saved"] = json!("\u{1b}[2J"));
    refused("name", "16 UTF-16", &|v| v["slots"][0]["profile"]["name"] = json!("seventeen letters"));
    refused("stick", "stick range", &|v| p(v, "sticks", "left_end", json!(129)));
    refused("stick", "stick range", &|v| p(v, "sticks", "right_start", json!(128)));
    refused("stick", "damaged", &|v| p(v, "sticks", "right_start", json!(-1)));
    refused("trigger", "trigger range", &|v| {
        p(v, "triggers", "lt_start", json!(9));
        p(v, "triggers", "lt_end", json!(8));
    });
    refused("vibration", "vibration level", &|v| p(v, "rumble", "left", json!(5.0)));
    refused("vibration", "vibration range", &|v| p(v, "x_rumble", "left_end", json!(101)));
    refused("vibration", "vibration range", &|v| {
        p(v, "x_rumble", "right_start", json!(9));
        p(v, "x_rumble", "right_end", json!(8));
    });
    refused("motion", "motion", &|v| {
        p(v, "motion", "marker", json!(Marker::ENABLED));
        p(v, "motion", "sensitivity", json!(11));
    });
    refused("speed", "lighting speed", &|v| p(v, "hotwheel", "speed", json!(16)));
    refused("color", "color", &|v| p(v, "hotwheel", "colour", json!(0x0100_0000)));
    refused("marker", "marker", &|v| p(v, "sticks", "marker", json!(5)));
    refused("disabled profile", "marker", &|v| v["slots"][0]["profile"]["marker"] = json!(0));
    // Macros: the records of the profile, their steps and their places have to match.
    refused("records", "without their steps", &|v| {
        p(v, "macros", "records", json!(profile("GTA", &[(1, 3)]).slot.macros.records));
    });
    let m = |v: &mut Value, key: &str, new: Value| v["slots"][0]["macros"][0][key] = new;
    refused("no steps", "0 steps", &|v| v["slots"][0]["macros"][0]["file"]["steps"] = json!([]));
    refused("201 steps", "201 steps", &|v| {
        let step = v["slots"][0]["macros"][0]["file"]["steps"][0].clone();
        v["slots"][0]["macros"][0]["file"]["steps"] = json!(vec![step; MAX_STEPS + 1]);
    });
    refused("place", "macro 4", &|v| m(v, "index", json!(4)));
    refused("same place", "two in the same place", &|v| m(v, "index", json!(3)));
    refused("macro name", "16 UTF-16", &|v| m(v, "name", json!("seventeen letters")));
    refused("start button", "start button", &|v| m(v, "trigger", json!({"Other": 0x3000})));
    refused("five macros", "at most four", &|v| {
        let one = v["slots"][0]["macros"][0].clone();
        v["slots"][0]["macros"] = json!(vec![one; 5]);
    });
}

/// Numbers typed by hand look different from those the program writes, and a profile need not have a name.
#[test]
fn an_edited_file_can_be_restored() {
    let mut v: Value = serde_json::from_str(&sample().to_text()).unwrap();
    let p = &mut v["slots"][0]["profile"];
    (p["rumble"]["left"], p["rumble"]["right"], p["name"]) = (json!(0.4), json!(1), Value::Null);
    let b = Backup::parse(v.to_string().as_bytes()).unwrap();
    let s = &b.slots[0].as_ref().unwrap().slot;
    assert_eq!((s.rumble.left, s.rumble.right, s.name), (0.4, 1.0, Name::BLANK));
}

/// What a profile does not use can hold anything on a real controller (0xFF where nothing was written). A
/// backup of it has to be possible.
#[test]
fn records_that_are_switched_off_can_hold_anything() {
    let mut k = profile("Old", &[]);
    k.slot.motion = Config::default().slots[0].motion;
    k.slot.hotwheel = Config::default().slots[0].hotwheel;
    k.slot.single.marker = Marker::NOT_ENABLED;
    k.slot.single.colours[3] = Colour(0xFFFF_FFFF);
    let b = backup(GamepadMode::Windows, [Some(k), None, None]);
    b.check().unwrap();
    assert_eq!(Backup::parse(b.to_text().as_bytes()), Ok(b));
}

/// The same for vibration levels: 0xFF there is no number, and JSON has none for it.
#[test]
fn vibration_levels_that_were_never_written_do_not_block_a_backup() {
    let mut c = Config::from_slice(IMG_17).unwrap();
    c.slots[0].rumble = Config::default().slots[0].rumble;
    let read = |c: &Config| Reading::start(&serde_json::to_value(c).unwrap(), None).map(|r| r.finish(&[]).unwrap());
    let b = backup(GamepadMode::Windows, read(&c).unwrap().slots);
    b.check().unwrap();
    assert_eq!(Backup::parse(b.to_text().as_bytes()), Ok(b.clone()));
    assert_eq!(Restore::new(&b, &b).unwrap().changed, [false; 3]);
    // In use they are an error that says where, and what helps.
    (c.slots[0].rumble.marker, c.slots[0].name) = (Marker::ENABLED, Name::new("GTA").unwrap());
    let e = read(&c).unwrap_err();
    assert!(e.contains("\"GTA\"") && e.contains("Delete it"), "{e}");
}

fn short(r: &Restore) -> Vec<String> {
    r.commands()
        .iter()
        .map(|c| match c[1].as_str() {
            "set" => {
                let s: Slot = serde_json::from_str(&c[3]).unwrap();
                let incomplete = s.macros.incomplete().len();
                assert!(s.macros.used().is_empty(), "nothing plays before its steps are there");
                format!("set {} {} {incomplete}", c[2], if s.marker.is_enabled() { "used" } else { "empty" })
            }
            "upload" => {
                let u: MacroUpload = serde_json::from_str(&c[2]).unwrap();
                format!("upload {} {}", u.slot, u.index)
            }
            _ => c[1..].join(" "),
        })
        .collect()
}

/// The slot is empty until its settings are there, and its macros show as incomplete until their steps are.
#[test]
fn a_profile_never_looks_finished_before_it_is() {
    let file = sample();
    let mut now = backup(GamepadMode::Windows, [None, Some(profile("Old", &[(0, 1)])), file.slots[2].clone()]);
    now.led = LedEffect::Off;
    let r = Restore::new(&now, &file).unwrap();
    assert_eq!(r.changed, [true, true, false]);
    let want = [
        "activate none",
        "set 0 empty 2",
        "set 0 used 2",
        "upload 0 1",
        "upload 0 3",
        "delete 1",
        "led custom",
        "activate 0 --persist",
    ];
    assert_eq!(short(&r), want);

    let (yes, no) = (json!({"verified": true}), json!({"verified": false}));
    let after = |n: usize, last: Option<&Value>| {
        let mut replies = vec![Some(&yes); n];
        replies.push(last);
        let o = r.outcome(&replies);
        (o.done, o.unsure, o.broken, o.untouched, o.complete)
    };
    assert_eq!(after(0, None), (vec![], vec![], vec![], vec![0, 1], false));
    // The first command for a slot may have been refused, or have emptied it already.
    assert_eq!(after(1, None), (vec![], vec![0], vec![], vec![1], false));
    for n in 2..5 {
        assert_eq!(after(n, None), (vec![], vec![], vec![0], vec![1], false), "{n}");
    }
    assert_eq!(after(5, None), (vec![0], vec![1], vec![], vec![], false));
    assert_eq!(after(7, None), (vec![0, 1], vec![], vec![], vec![], false));
    assert_eq!(after(7, Some(&yes)), (vec![0, 1], vec![], vec![], vec![], true));
    assert_eq!(after(7, Some(&no)), (vec![0, 1], vec![], vec![], vec![], false));
}

/// Restoring again after an interruption writes only what is missing: no flash writes for the rest.
#[test]
fn what_is_there_already_is_not_written() {
    let file = sample();
    let same = Restore::new(&file, &file).unwrap();
    assert_eq!(short(&same), ["activate 0 --persist"]);
    // All but one macro got there.
    let mut now = file.clone();
    let k = now.slots[0].as_mut().unwrap();
    k.slot.macros.records[3] = eightbitdo_proto::profile::MacroRecord::UNUSED;
    k.slot.macros.tidy();
    k.steps[3].clear();
    k.missing = vec!["m3".into()];
    assert_eq!(Restore::new(&now, &file).unwrap().changed, [true, false, false]);
    // Other steps, but the same records.
    let mut now = file.clone();
    now.slots[0].as_mut().unwrap().steps[1][2].ms -= 1;
    assert_eq!(Restore::new(&now, &file).unwrap().changed, [true, false, false]);
}

/// With the switch at BT the macros are left alone, and the user is told which are left out.
#[test]
fn at_bt_profiles_are_restored_without_macros() {
    let file = sample();
    let now = backup(GamepadMode::Android, [None, None, None]);
    let r = Restore::new(&now, &file).unwrap();
    assert_eq!(short(&r)[..3], ["activate none", "set 0 empty 0", "set 0 used 0"]);
    assert!(!short(&r).iter().any(|c| c.starts_with("upload")));
    assert_eq!(r.left_out[0], ["m1", "m3"]);
    // Again, when they are there.
    let mut now = now;
    now.slots = file
        .slots
        .clone()
        .map(|s| s.map(|k| Kept { slot: copy_without_macros(&k.slot), steps: Steps::default(), missing: vec![] }));
    let r = Restore::new(&now, &file).unwrap();
    assert_eq!((r.changed, r.left_out_count()), ([false; 3], 2), "they are still not there");
    // Those of the profiles that go away are lost: they are in no copy.
    let mut now = file.clone();
    now.store = Store::Bluetooth;
    for k in now.slots.iter_mut().flatten() {
        k.missing = k.slot.macros.used().iter().map(|(_, r)| r.name.text().unwrap()).collect();
        (k.slot, k.steps) = (copy_without_macros(&k.slot), Steps::default());
    }
    assert_eq!(Restore::new(&now, &file).unwrap().lost, [vec!["m1", "m3"], vec![], vec![]]);
    let same = Restore::new(&now, &now).unwrap();
    assert_eq!((same.changed, same.lost), ([false; 3], [const { Vec::new() }; 3]), "they stay");
    assert_eq!(same.left_out, [const { Vec::<String>::new() }; 3], "nor are they left out");
    let other = Backup { model: "pro3".into(), ..file.clone() };
    assert!(Restore::new(&now, &other).is_err(), "another model has other settings");
}

/// With the switch at 2.4G a missing macro is one whose saving broke off: neither the controller nor the file has
/// its steps, so a restore that leaves the slot alone must not say that all is there.
#[test]
fn an_incomplete_macro_is_left_out_also_when_its_slot_stays() {
    let mut now = sample();
    now.slots[0].as_mut().unwrap().missing = vec!["broken".into()];
    // A file made at BT names it too.
    for store in [Store::Radio, Store::Bluetooth] {
        let file = Backup { store, ..now.clone() };
        let r = Restore::new(&now, &file).unwrap();
        assert_eq!((r.changed, r.left_out_count()), ([false; 3], 1), "{store:?}");
        assert_eq!(r.left_out[0], ["broken"]);
    }
}

/// Macros that cannot be read are named, and one from a changed controller is not mixed in.
#[test]
fn reading_names_every_macro_it_leaves_out() {
    let mut c = Config::from_slice(IMG_17).unwrap();
    c.slots[0] = profile("GTA", &[(0, 2), (1, 2)]).slot;
    c.slots[0].macros.records[1] = c.slots[0].macros.records[1].hidden();
    c.slots[1] = Config::default().slots[1].clone(); // never written: its bytes are no profile
    c.slots[2].marker = Marker::DELETED;
    let reply = |mode| {
        let mut v = serde_json::to_value(&c).unwrap();
        v["gamepad_mode"] = json!(mode);
        v["rev"] = json!(4);
        v
    };
    let missing = |c: &Contents| c.slots[0].as_ref().unwrap().missing.clone();
    let r = Reading::start(&reply(GamepadMode::Windows), None).unwrap();
    assert_eq!(r.commands(), [["macro", "read", "0", "0"].map(str::to_owned).to_vec()]);
    let steps = profile("GTA", &[(0, 2)]).steps[0].clone();
    let done = r.finish(&[json!({"steps": steps, "rev": 4})]).unwrap();
    assert_eq!(missing(&done), ["m1"]);
    assert_eq!((&done.slots[1], &done.slots[2]), (&None, &None));
    let r = Reading::start(&reply(GamepadMode::Windows), None).unwrap();
    assert!(r.finish(&[json!({"steps": steps, "rev": 5})]).unwrap_err().contains("changed meanwhile"));

    let r = Reading::start(&reply(GamepadMode::Android), None).unwrap();
    assert!(r.commands().is_empty());
    let b = backup(GamepadMode::Android, r.finish(&[]).unwrap().slots);
    assert_eq!((b.store, b.missing()), (Store::Bluetooth, vec![(0, "m0"), (0, "m1")]));
    assert_eq!(Backup::parse(b.to_text().as_bytes()).unwrap().missing().len(), 2);
}

/// Why: a ring light that is on was called "Off", and a restore that has to switch it off sent nothing and said that all
/// was done. The file cannot have it: a controller without the extra function would stay dark.
#[test]
fn restoring_any_effect_switches_the_ring_light_off() {
    let mut file = sample();
    let mut now = file.clone();
    // The star button chooses one of 8 to 12.
    for ours in 7..=12 {
        now.led = LedEffect::Other(ours);
        for (led, name) in [(LedEffect::Off, "led off"), (LedEffect::Custom, "led custom")] {
            file.led = led;
            assert_eq!(short(&Restore::new(&now, &file).unwrap()), [name, "activate 0 --persist"]);
        }
        assert_eq!(Backup::parse(now.to_text().as_bytes()).unwrap().led, LedEffect::Off);
        let c = Contents { mode: GamepadMode::Windows, active: None, slots: [None, None, None] };
        let read = Backup::new(c, &json!({"effect": {"Other": ours}}), "ultimate2", None, UNIX_EPOCH).unwrap();
        assert_eq!(read.led, now.led);
    }
}

#[test]
fn dates() {
    for (secs, text) in [
        (0, "1970-01-01 00:00 UTC"),
        (951_782_399, "2000-02-28 23:59 UTC"),
        (951_782_400, "2000-02-29 00:00 UTC"),
        (1_798_761_599, "2026-12-31 23:59 UTC"),
        (1_798_761_600, "2027-01-01 00:00 UTC"),
        (4_107_542_400, "2100-03-01 00:00 UTC"),
    ] {
        assert_eq!(utc(UNIX_EPOCH + Duration::from_secs(secs)), text);
    }
}
