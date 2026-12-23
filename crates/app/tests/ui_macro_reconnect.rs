//! GTK regression test: the macro editor stays open when the controller goes. Once it is back, Save
//! writes to its profile, also with a second controller there; if that profile is not the same any more,
//! nothing is written, and the steps can be kept on this computer.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use eightbitdo_proto::profile::Name;
use eightbitdo4linux_app::{commands, library, model};

fn says(win: &gtk::Widget, text: &str) -> bool {
    find_in::<gtk::Label>(win, |l| l.text().contains(text)).is_some()
}

/// A new macro with one step.
fn new_macro(app: &App, name: &str) -> gtk::Widget {
    app.section("macros");
    app.click("Create\u{2026}");
    let e = app.editor();
    find_in::<adw::EntryRow>(&e, |r| r.title() == "Name").unwrap().set_text(name);
    app.click_in(&e, "Add step");
    e
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_editor_follows_its_controller() {
    let mut app = App::start_with(None, &[("MOCK_SECOND_DEVICE", "1")]);
    let names = |app: &App, slot| {
        let s = app.stored(slot);
        s.macros.used().iter().map(|(_, r)| r.name.text().unwrap()).collect::<Vec<_>>()
    };
    app.open("8BitDo Ultimate 2 Wireless"); // the first of the two
    app.open("Profile 1: GTA");
    let e = new_macro(&app, "Jump");
    app.stop_daemon();
    pump(2500);
    app.click_in(&e, "Save");
    assert!(says(&e, "Not saved: the controller is not connected."));
    app.start_daemon();
    pump(6000);
    // Breaks off: what it left there is no reason to refuse the next attempt, nor the one after that, when
    // another name was chosen and nothing was written.
    app.request(["mock", "break", "0"].map(str::to_owned).to_vec());
    app.click_in(&e, "Save");
    pump(2500);
    assert!(says(&e, "Not saved: ") && app.stored(0).macros.incomplete().len() == 1);
    let name = find_in::<adw::EntryRow>(&e, |r| r.title() == "Name").unwrap();
    name.set_text("Leap");
    app.request(["mock", "refuse"].map(str::to_owned).to_vec());
    app.click_in(&e, "Save");
    pump(2500);
    assert!(says(&e, "try again in 5 s"));
    name.set_text("Jump");
    app.click_in(&e, "Save");
    pump(3000);
    assert!(!e.is_visible(), "saved");
    assert_eq!((names(&app, 0), app.stored(0).macros.incomplete().len()), (vec!["Jump".to_owned()], 0));
    let row = app.find::<adw::ActionRow>(|r| r.title() == "Profile 1: GTA").expect("the controller's page");
    assert!(row.subtitle().unwrap().ends_with("1 macro"));

    // Another profile is in its place when the controller is back.
    app.open("Profile 2: Racing");
    let e = new_macro(&app, "Dash");
    app.stop_daemon();
    pump(2500);
    app.start_daemon();
    let mut other = model::default_slot(1);
    other.name = Name::new("Other").unwrap();
    app.request(commands::profile_set(1, &other));
    pump(6000);
    app.click_in(&e, "Save");
    pump(2500);
    assert!(says(&e, "the profile on the controller is not the same any more"));
    assert!((0..2).all(|n| !names(&app, n).contains(&"Dash".into())));
    app.click_in(&e, "Save to this computer");
    assert!(!e.is_visible());
    let listed = |title: &str| app.find::<adw::ActionRow>(|r| r.title() == title).is_some();
    assert!(listed("Dash") && !listed("No macros yet"), "the list behind the window");
    let kept = library::macros(&library::macro_dir()).0;
    assert_eq!(kept.iter().map(|m| (m.name.as_str(), m.file.steps.len())).collect::<Vec<_>>(), [("Dash", 1)]);
}
