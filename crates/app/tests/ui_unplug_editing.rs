//! GTK regression test: without the controller a profile on this computer can still be edited, so
//! it stays open with its unsaved edits when the controller goes; a profile on the controller cannot
//! be saved any more and closes.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use eightbitdo4linux_app::library;

#[test]
#[ignore = "needs a display and the mock daemon"]
fn losing_the_controller_closes_only_profiles_that_are_on_it() {
    let mut app = App::start(Some("Fighting"));
    let before = library::list(&library::dir()).0.remove(0).slot;
    app.open("Fighting");
    let edit = app.edit("vibration");
    app.stop_daemon();
    pump(2500);
    assert!(app.shows("Unsaved changes in Fighting: Vibration"));
    assert_eq!(app.slider("vibration"), edit);
    app.click("Apply");
    assert_ne!(library::list(&library::dir()).0.remove(0).slot.rumble, before.rumble, "saved without a controller");

    // The controller comes back below the open profile.
    app.start_daemon();
    pump(6000);
    assert!(app.shows("Fighting"));
    app.back();
    assert!(app.shows("On the controller"));

    app.open("Profile 1: GTA");
    app.edit("vibration");
    app.stop_daemon();
    pump(2500);
    assert!(app.shows("Unsaved changes were not written"));
    assert!(!app.shows("Unsaved changes in GTA"));
    // What is on this computer can be opened from here.
    app.open("Fighting");
    app.start_daemon(); // for the end of the test
}
