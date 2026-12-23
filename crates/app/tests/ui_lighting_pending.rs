//! GTK regression test: opening a profile and trying out its lighting costs no flash write until the
//! one that follows by itself, which also stores that this profile is active. Leaving it does not
//! hold that up, and the page of a profile on this computer has no part in it.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use adw::prelude::*;
use serde_json::json;

fn brightness(app: &App) -> gtk::Scale {
    app.section("lighting");
    app.find::<gtk::Scale>(|s| s.adjustment().upper() == 255.0).expect("brightness")
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn lighting_of_a_closed_profile_is_still_saved_once() {
    let app = App::start(Some("Fighting"));
    let state = || {
        let d = app.request(vec!["status".into()])["devices"][0].clone();
        (d["profiles"]["active"].clone(), d["profiles"]["unsaved"].clone(), d["mock_commits"].clone())
    };
    assert_eq!(state(), (json!(0), json!(false), json!(0)));
    app.open("Profile 2: Racing");
    assert_eq!(state(), (json!(1), json!(false), json!(0)), "active, without a flash write");

    brightness(&app).set_value(40.0);
    pump(500);
    assert!(app.shows("On the controller, but not saved yet"));
    app.back();
    assert!(app.dialogs().is_empty());
    assert!(app.shows("not saved yet"), "the controller's page says it too");

    // Its own lighting goes to its file only, and it says nothing about the controller's.
    app.open("Fighting");
    let slots = || [0, 1].map(|i| app.stored(i));
    let controller = slots();
    brightness(&app).set_value(90.0);
    pump(800);
    assert!(!app.shows("not saved yet"));
    assert!(app.shows("Saved to Fighting on this computer."));
    assert_eq!(slots(), controller);
    pump(5000);
    assert_eq!(state(), (json!(1), json!(false), json!(1)), "saved once, with the switch");
    assert!(!app.shows("Saved to the controller."));
}
