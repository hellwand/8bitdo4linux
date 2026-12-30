//! GTK test: before a profile on the controller is lost, a copy with its macros is kept on this
//! computer (#85). Without the copy nothing is lost either.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::Output;
use eightbitdo4linux_app::{commands, library};

/// Names and number of macros with steps.
fn kept() -> Vec<(String, usize)> {
    let all = library::list(&library::dir()).0;
    all.iter().map(|e| (e.name(), e.steps.iter().filter(|s| !s.is_empty()).count())).collect()
}

fn switch(app: &App) -> adw::SwitchRow {
    let d = app.dialogs().remove(0);
    find_in::<adw::SwitchRow>(d.upcast_ref(), |_| true).expect("the switch")
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn what_is_lost_is_kept_first() {
    let app = App::start(None);
    let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    let file = MacroFile { cycles: 1, interval_ms: 0, steps: vec![step] };
    for index in 0..2 {
        let up = MacroUpload { slot: 0, index, name: "Jump".into(), trigger: Output::Disabled, file: file.clone() };
        app.request(commands::macro_upload(&up));
    }
    pump(2000);

    // The second macro cannot be read: the profile stays.
    app.request(["mock", "break", "1"].map(str::to_owned).to_vec());
    let slots = || app.controller().0["slots"].clone();
    let filled = || {
        let (list, _) = commands::parse_all(&app.controller().0).unwrap();
        list.slots.iter().filter(|s| s.valid).count()
    };
    let before = slots();
    app.more("Profile 1: GTA", 1, 0);
    assert!(switch(&app).is_active());
    assert!(switch(&app).subtitle().is_some_and(|s| s.contains("With the macros")));
    app.answer("go");
    let text = app.answer("close");
    assert!(text.starts_with("Nothing was changed The copy could not be saved."), "{text}");
    assert_eq!((slots(), kept()), (before.clone(), vec![]));

    // The folder cannot be written: the same.
    let folder = library::dir();
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    std::fs::write(&folder, "in the way").unwrap();
    app.more("Profile 1: GTA", 1, 0);
    app.answer("go");
    let text = app.answer("close");
    assert!(text.starts_with("Nothing was changed The copy could not be saved."), "{text}");
    assert_eq!(slots(), before);
    std::fs::remove_file(&folder).unwrap();

    // Copying over a profile. An empty slot has nothing to keep.
    app.more("Profile 1: GTA", 0, 2);
    assert!(switch(&app).is_visible());
    let combo = find_in::<adw::ComboRow>(app.dialogs()[0].upcast_ref(), |_| true).unwrap();
    combo.set_selected(1);
    let d = app.dialogs().remove(0);
    pump(200);
    assert!(find_in::<adw::SwitchRow>(d.upcast_ref(), |_| true).is_none());
    combo.set_selected(0);
    app.answer("copy");
    assert_eq!(kept(), [("Racing".to_owned(), 0)]);
    assert_eq!(app.stored(1).name.text().as_deref(), Some("GTA"));

    // Put back, twice: the copy of what was there is kept once.
    let racing = library::list(&folder).0.remove(0);
    for _ in 0..2 {
        app.request(commands::profile_set(1, &app.stored(1)));
        app.open("Racing");
        app.put(0);
        pump(500);
        app.answer("go");
        pump(2000);
        assert_eq!(app.stored(0).name, racing.slot.name);
        assert_eq!(kept(), [("GTA".to_owned(), 2), ("Racing".to_owned(), 0)]);
        app.back();
    }

    // Reset keeps every profile, but not those that are there already; not if it is switched off.
    let gta = library::list(&folder).0.remove(0);
    std::fs::remove_file(gta.path).unwrap();
    app.section("maintenance");
    app.click("Reset\u{2026}");
    app.answer("go");
    pump(1000);
    assert_eq!(filled(), 0);
    assert_eq!(kept(), [("GTA".to_owned(), 0), ("Racing".to_owned(), 0)]);
    app.request(commands::profile_set(0, &racing.slot));
    std::fs::remove_file(racing.path).unwrap();
    pump(1500);
    app.click("Reset\u{2026}");
    switch(&app).set_active(false);
    app.answer("go");
    assert_eq!(filled(), 0);
    assert_eq!(kept(), [("GTA".to_owned(), 0)]);

    // Deleting one starts as it was left the last time; a canceled question does not count. Reset always starts with the
    // copies: there it is about all profiles.
    for (first, then, answer, kept_copies) in
        [(true, false, "cancel", 1), (true, false, "go", 1), (false, true, "go", 2), (true, true, "cancel", 2)]
    {
        app.request(commands::profile_set(0, &racing.slot));
        pump(1500);
        app.section("profiles");
        app.more("Profile 1: Racing", 1, 0);
        assert_eq!(switch(&app).is_active(), first);
        switch(&app).set_active(then);
        app.answer(answer);
        pump(1000);
        assert_eq!(kept().len(), kept_copies);
        app.section("maintenance");
        app.click("Reset\u{2026}");
        assert!(filled() == 0 || switch(&app).is_active());
        app.answer("cancel");
    }
}
