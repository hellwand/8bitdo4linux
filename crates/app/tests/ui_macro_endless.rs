//! GTK test: a macro that repeats without end stays one, with the number it had, when it is edited, also
//! after saving it broke off.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, choose_file, find_in, pump};
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{ENDLESS, Output, is_endless};
use eightbitdo4linux_app::commands;

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_macro_without_end_stays_one() {
    let app = App::start(Some("Desk"));
    let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    let up = |index, name: &str, trigger, cycles| {
        let file = MacroFile { cycles, interval_ms: 0, steps: vec![step] };
        commands::macro_upload(&MacroUpload { slot: 0, index, name: name.into(), trigger, file })
    };
    let macros = [("Zero", Output::P1, 0), ("Vendor", Output::P2, u32::MAX)];
    for (i, (name, trigger, cycles)) in (0..).zip(macros) {
        app.request(up(i, name, trigger, cycles));
    }
    app.request(["mock", "break", "0"].map(str::to_owned).to_vec());
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    let broken = eightbitdo4linux_app::client::request(&path, 1, &up(2, "Broken", Output::P3, 0), &mut |_| {});
    assert!(broken.is_err());
    pump(2000);
    app.open("Profile 1: GTA");
    app.section("macros");

    let edit = |name: &str, tip: &str| {
        let row = app.find::<adw::ActionRow>(|r| r.title() == name).unwrap();
        let is = |b: &gtk::Button| b.is_ancestor(&row) && b.tooltip_text().is_some_and(|t| t == tip);
        app.find::<gtk::Button>(is).unwrap().emit_clicked();
        pump(1000);
        (app.editor(), row.subtitle().unwrap())
    };
    for (i, (name, _, cycles)) in macros.into_iter().enumerate() {
        let (e, subtitle) = edit(name, "Edit the macro");
        assert!(subtitle.ends_with("repeats without end"), "{subtitle}");
        find_in::<adw::EntryRow>(&e, |r| r.title() == "Name").unwrap().set_text("Changed");
        app.click_in(&e, "Save");
        pump(3000);
        let r = app.stored(0).macros.records[i];
        assert_eq!((r.name.text().as_deref(), r.cycles_num), (Some("Changed"), cycles), "{name}");
    }

    let (e, _) = edit("Broken", "Write the macro again");
    app.click_in(&e, "Add step");
    app.click_in(&e, "Save");
    pump(3000);
    let r = app.stored(0).macros.records[2];
    assert!(r.is_used() && is_endless(r.cycles_num), "{r:?}");

    // Switched off and on in the editor.
    let set = |name: &str, on: bool| {
        let (e, _) = edit(name, "Edit the macro");
        find_in::<adw::SwitchRow>(&e, |_| true).unwrap().set_active(on);
        let repeat = find_in::<adw::SpinRow>(&e, |r| r.title() == "Repeat").unwrap();
        assert_eq!(repeat.is_sensitive(), !on);
        if !on {
            repeat.set_value(3.0);
        }
        app.click_in(&e, "Save");
        pump(3000);
        let r = app.stored(0).macros.records[2];
        (r.cycles_num, r.interval_ms)
    };
    assert_eq!(set("Broken", false), (3, 0));
    assert_eq!(set("Broken", true), (ENDLESS, 30), "with a pause, so that games see the release");

    // It may be playing when its profile is lost. Putting another one there erases the steps under it, and
    // erased steps hold every button down.
    let hint = "If it is playing now, press its button again to stop it first.";
    app.back();
    let delete = |title: &str| {
        app.more(title, 1, 0);
        app.answer("cancel")
    };
    assert!(delete("Profile 1: GTA").contains(hint));
    assert!(!delete("Profile 2: Racing").contains(hint), "it has no such macro");
    app.open("Desk");
    for (slot, asks) in [(0, true), (1, false)] {
        app.put(slot);
        pump(500);
        let text = app.answer("cancel");
        assert_eq!((text.starts_with("Replace"), text.contains(hint)), (true, asks), "{text}");
    }
    app.back();
    app.section("maintenance");
    app.click("Reset\u{2026}");
    assert!(app.answer("cancel").contains(hint));

    // Restoring a backup pauses it, and writes the steps under it.
    let file = std::env::temp_dir().join(format!("8bd-ui-endless-{}.json", std::process::id()));
    app.click("Back Up\u{2026}");
    choose_file(&file);
    let restore = || {
        pump(1500);
        app.click("Restore\u{2026}");
        choose_file(&file);
        let text = app.answer("cancel");
        assert!(text.starts_with("Restore this backup?"), "{text}");
        text.contains(hint)
    };
    assert!(!restore(), "no profile is written");
    app.request(commands::settings_set(1, &serde_json::json!({"sticks": {"left_start": 44}})));
    assert!(restore(), "also if it is in another profile than the one that is written");
    app.request(["mock", "switch"].map(str::to_owned).to_vec());
    assert!(restore(), "also at BT, where the macros cannot be read");
    app.request(["mock", "switch"].map(str::to_owned).to_vec());
    app.request(commands::profile_delete(0));
    assert!(!restore(), "only the backup has such a macro");
    std::fs::remove_file(&file).unwrap();
}
