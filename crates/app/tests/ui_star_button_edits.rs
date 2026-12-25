//! GTK test of the page Lighting with version 3 of the ring light, while somebody changes a setting and presses the star
//! button in between: what is changed stays, and what is not changed must never be called unsaved.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use serde_json::Value;

const ROW: &str = "Lighting effect for all profiles";
const EFFECT: &str = "Extra effect";
const ON: &str = "The controller shows this effect";

fn ask(app: &App, args: &[&str]) -> Value {
    app.request(args.iter().map(|a| (*a).to_owned()).collect())
}

/// The star button was pressed until the controller has this effect, and the page had time to notice it.
fn star(app: &App, effect: &str) {
    ask(app, &["mock", "effect", effect]);
    pump(2500);
}

fn group(app: &App) -> gtk::Widget {
    app.find::<adw::PreferencesGroup>(|g| g.title() == "Ring light").expect("the ring light").upcast()
}

fn shows(app: &App, text: &str) -> bool {
    find_in::<gtk::Label>(&group(app), |l| l.text().contains(text)).is_some()
}

fn button(app: &App, label: &str) -> Option<gtk::Button> {
    find_in::<gtk::Button>(&group(app), |b| b.label().is_some_and(|l| l == label))
}

fn press(app: &App, label: &str) {
    button(app, label).unwrap_or_else(|| panic!("no button {label}")).emit_clicked();
    pump(2000);
}

fn slider(app: &App, title: &str) -> gtk::Scale {
    let row = find_in::<adw::ActionRow>(&group(app), |r| r.title() == title).expect("the row");
    find_in::<gtk::Scale>(row.upcast_ref(), |_| true).expect("its slider")
}

/// Opens the page with another firmware in the controller.
fn with_firmware(app: &App, firmware: &[&str]) {
    ask(app, &[&["mock", "firmware"], firmware].concat());
    ask(app, &["mock", "unplug"]);
    pump(1500);
    ask(app, &["mock", "plug"]);
    pump(2500);
    app.open("Profile 2: Racing");
    app.section("lighting");
    pump(3500);
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn what_is_not_changed_is_never_called_unsaved() {
    let app = App::start(None);
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    with_firmware(&app, &["extended", "rings"]);
    app.choose(EFFECT, "Comet");
    slider(&app, "Speed").set_value(35.0);
    press(&app, "Switch On");
    assert!(shows(&app, ON));

    // A change that is taken back is none: the page goes on following the controller.
    slider(&app, "Speed").set_value(50.0);
    star(&app, "10");
    assert_eq!((app.chosen(EFFECT).as_str(), slider(&app, "Speed").value()), ("Comet", 50.0), "not saved, so kept");
    slider(&app, "Speed").set_value(35.0);
    pump(300);
    assert_eq!(app.chosen(EFFECT), "Comet", "not while the slider is still being moved");
    pump(1500);
    assert!(app.chosen(EFFECT) == "Sparks" && shows(&app, ON));
    star(&app, "11");
    assert!(app.chosen(EFFECT) == "Battery" && shows(&app, ON));

    // Only looked at in the list, then reached with the star button, with the brightness that the controller gives it.
    star(&app, "7");
    app.choose(EFFECT, "Battery");
    star(&app, "10");
    assert_eq!(app.chosen(EFFECT), "Battery", "the choice stays");
    star(&app, "11");
    assert!(app.chosen(EFFECT) == "Battery" && shows(&app, ON) && !button(&app, "Save").unwrap().is_sensitive());
    star(&app, "12");
    assert!(app.chosen(EFFECT) == "Sticks" && shows(&app, ON));

    // There is one record: who saves another effect has to know that the own one goes.
    let lost = "Saving also replaces your settings for Comet";
    assert!(!shows(&app, lost), "nothing is about to be saved");
    slider(&app, "Brightness").set_value(50.0);
    pump(200);
    assert!(shows(&app, lost));
    press(&app, "Save");
    star(&app, "9");
    assert_eq!((app.chosen(EFFECT).as_str(), slider(&app, "Speed").value()), ("Comet", 20.0));
    slider(&app, "Speed").set_value(60.0);
    pump(200);
    assert!(shows(&app, "Not saved yet") && !shows(&app, "also replaces"), "Sticks has nothing of its own to lose");
    press(&app, "Save");

    // An error is not covered up with old values.
    ask(&app, &["mock", "lights", "foreign"]);
    app.section("motion");
    pump(500);
    app.section("lighting");
    pump(2500);
    for effect in ["10", "11"] {
        assert!(shows(&app, "The setting could not be read") && button(&app, "Read Again").is_some());
        star(&app, effect);
    }
    ask(&app, &["mock", "lights", ""]);
    press(&app, "Read Again");
    assert!(app.chosen(EFFECT) == "Battery" && shows(&app, ON));

    // An effect that the older version cannot show: the lights are dark, and nothing is unsaved.
    star(&app, "10");
    with_firmware(&app, &["older", "rings"]);
    assert!(shows(&app, "The lights are dark") && !shows(&app, "Not saved yet"));
    assert!(button(&app, "Switch On").unwrap().is_sensitive() && button(&app, "Switch Off").is_some());
    assert!(app.shows("a ring light that it cannot show"));
    press(&app, "Switch On");
    assert!(shows(&app, ON) && app.shows("The controller shows the ring light"));

    // The same without the function.
    star(&app, "10");
    with_firmware(&app, &["original"]);
    assert_eq!(app.chosen(ROW), "Ring light");
    assert!(app.shows("The lights are dark now") && app.shows("a ring light that it cannot show"));
    assert!(!app.shows("The controller shows the ring light"));

    // The name of an unknown one can be read in a narrow window.
    star(&app, "13");
    app.win.set_default_size(360, 800);
    pump(1000);
    let row = app.find::<adw::ComboRow>(|r| r.title() == ROW).unwrap();
    let name = find_in::<gtk::Label>(row.upcast_ref(), |l| l.text() == "Unknown").expect("its name");
    assert!(!name.layout().is_ellipsized());
}
