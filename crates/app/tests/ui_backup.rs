//! GTK test: the whole controller goes into one file and comes back from it (#100). The question before
//! says what is replaced, what is lost is kept, and what could not be written is named.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use eightbitdo_proto::backup::Backup;
use eightbitdo_proto::kept::copy_without_macros;
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{LedEffect, MacroRecord, Output, Slot};
use eightbitdo4linux_app::{commands, library};
use std::path::{Path, PathBuf};

fn mock(app: &App, args: &[&str]) {
    app.request(args.iter().map(|a| a.to_string()).collect());
}

fn upload(app: &App, slot: u8, index: u8, n: usize) {
    let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    let file = MacroFile { cycles: 1, interval_ms: 0, steps: vec![step; n] };
    let name = format!("Jump {n}");
    app.request(commands::macro_upload(&MacroUpload { slot, index, name, trigger: Output::P1, file }));
}

/// Chooses a file in the window that asks for one.
#[allow(deprecated)]
fn choose(path: &Path) {
    pump(1000);
    let all = gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::FileChooserDialog>().ok());
    let d = all.into_iter().find(|d| d.is_visible()).expect("a window to choose a file");
    if d.action() == gtk::FileChooserAction::Save {
        d.set_current_folder(Some(&gtk::gio::File::for_path(path.parent().unwrap()))).unwrap();
        d.set_current_name(path.file_name().unwrap().to_str().unwrap());
    } else {
        d.set_file(&gtk::gio::File::for_path(path)).unwrap();
    }
    pump(1000);
    d.response(gtk::ResponseType::Accept);
    pump(2500);
}

/// The rows of the open question: title and text.
fn rows(app: &App) -> Vec<String> {
    let out = std::cell::RefCell::new(Vec::new());
    let d = app.dialogs().remove(0);
    let _ = find_in::<adw::ActionRow>(d.upcast_ref(), |r| {
        out.borrow_mut().push(format!("{}: {}", r.title(), r.subtitle().unwrap_or_default()));
        false
    });
    out.into_inner()
}

/// The settings of a slot, and its macros with their steps. What is left in unused places does not count.
fn profile(app: &App, slot: usize) -> (Slot, Vec<(usize, MacroRecord)>) {
    let s = app.stored(slot);
    let used = s.macros.used().into_iter().map(|(i, r)| (i, *r)).collect();
    (copy_without_macros(&s), used)
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_whole_controller_is_saved_and_restored() {
    let app = App::start_with(None, &[("MOCK_SLOW_MS", "20")]);
    let file: PathBuf = std::env::temp_dir().join(format!("8bd-ui-backup-{}.json", std::process::id()));
    upload(&app, 0, 0, 3);
    upload(&app, 0, 2, 4);
    pump(1500);
    app.section("maintenance");
    app.click("Back Up\u{2026}");
    choose(&file);
    assert!(app.says("Backup saved."));
    let b = Backup::read(std::fs::File::open(&file).unwrap()).unwrap();
    assert_eq!((b.active, b.firmware.as_deref(), b.missing().len()), (Some(0), Some("1.10"), 0));
    let steps = b.slots[0].as_ref().unwrap().steps.each_ref().map(Vec::len);
    assert_eq!(steps, [3, 0, 4, 0]);
    let before = [profile(&app, 0), profile(&app, 1)];

    // Something else is on the controller.
    let other = app.stored(1);
    app.request(commands::profile_set(2, &other));
    app.request(commands::profile_delete(1));
    upload(&app, 0, 0, 7);
    app.request(commands::profile_activate(None, false));
    app.request(commands::led_set(LedEffect::Off));
    pump(2500);
    app.click("Restore\u{2026}");
    choose(&file);
    let want = [
        "Profile 1: \"GTA\" with 2 macros is replaced by \"GTA\" with 2 macros",
        "Profile 2: Empty now, gets \"Racing\"",
        "Profile 3: \"Racing\" is deleted: this place is empty in the backup",
        "Active profile: Profile 1: GTA (now: Factory default)",
        "Lighting effect: Fire Ring (now: Off)",
        "Keep the replaced profiles on this computer: ",
    ];
    assert_eq!(rows(&app), want);
    // Saying no changes nothing; neither does a controller that changed after the question.
    let now = app.controller();
    app.answer("cancel");
    assert_eq!(app.controller(), now);
    app.click("Restore\u{2026}");
    choose(&file);
    app.request(commands::settings_set(0, &serde_json::json!({"sticks": {"left_start": 50}})));
    let now = app.controller();
    app.answer("go");
    let text = app.answer("close");
    assert!(text.starts_with("Nothing was changed The controller has changed meanwhile."), "{text}");
    assert_eq!(app.controller(), now);
    assert!(library::list(&library::dir()).0.is_empty(), "no copy of what is not lost");

    // The first profile is refused: nobody knows whether some of it got through.
    app.click("Restore\u{2026}");
    choose(&file);
    mock(&app, &["mock", "cut", "1"]);
    app.answer("go");
    let text = app.answer("close");
    assert!(text.contains("\nEmpty, or still as before: profile 1\nStill as before: profile 2, profile 3\n"), "{text}");
    mock(&app, &["mock", "cut", "off"]);
    pump(1500);

    // It breaks off at the second macro of the first profile.
    app.click("Restore\u{2026}");
    choose(&file);
    mock(&app, &["mock", "cut", "4"]);
    app.answer("go");
    let text = app.answer("close");
    assert!(text.starts_with("The backup is not completely restored Restore the same backup again"), "{text}");
    assert!(text.contains("Not complete: empty, or with incomplete macros: profile 1\n"), "{text}");
    assert!(text.contains("Still as before: profile 2, profile 3\n"), "{text}");
    let kept: Vec<_> = library::list(&library::dir()).0;
    assert_eq!(kept.iter().map(|e| e.name()).collect::<Vec<_>>(), ["GTA", "Racing"]);
    assert_eq!(kept[0].steps.each_ref().map(Vec::len), [7, 0, 4, 0]);
    assert_eq!(app.stored(0).macros.incomplete().len(), 1);

    // Again: all of it is there, and stays after switching off.
    mock(&app, &["mock", "cut", "off"]);
    pump(1500);
    app.click("Restore\u{2026}");
    choose(&file);
    app.answer("go");
    assert!(app.says("Backup restored."));
    assert_eq!([profile(&app, 0), profile(&app, 1)], before);
    assert_eq!(app.controller().0["cur_slot"], 0);
    assert!(!app.stored(2).marker.is_enabled());
    assert_eq!((&app.controller().1["active_saved"], &app.controller().1["led"]), (&true.into(), &"Hotwheel".into()));

    // With the switch at BT: said before the file is saved, and before it is restored.
    mock(&app, &["mock", "switch"]);
    app.click("Back Up\u{2026}");
    let text = app.answer("cancel");
    assert!(text.contains("Profile 1: Jump 3\nProfile 1: Jump 4") && text.contains("at 2.4G"), "{text}");
    // The macros of the profile that goes away cannot be copied: said before it does.
    app.request(commands::settings_set(0, &serde_json::json!({"sticks": {"left_start": 50}})));
    pump(1500);
    app.click("Restore\u{2026}");
    choose(&file);
    let lost = "\nThese macros will be lost and cannot be copied: Jump 3, Jump 4\n";
    assert!(rows(&app)[0].contains(lost), "{:?}", rows(&app)[0]);
    app.answer("cancel");
    app.request(commands::profile_delete(0));
    pump(1500);
    app.click("Restore\u{2026}");
    choose(&file);
    assert_eq!(rows(&app)[0], "Profile 1: Empty now, gets \"GTA\" with 2 macros\nWithout these macros: Jump 3, Jump 4");
    let text = app.answer("cancel");
    assert!(text.contains("the switch on the controller is at the position for Bluetooth"), "{text}");
    assert!(text.contains("The macros would be left out."), "{text}");

    // A damaged file.
    let text = std::fs::read(&file).unwrap();
    std::fs::write(&file, &text[..text.len() / 2]).unwrap();
    app.click("Restore\u{2026}");
    choose(&file);
    let text = app.answer("close");
    assert!(text.starts_with("This file cannot be restored"), "{text}");
    std::fs::remove_file(&file).unwrap();
}
