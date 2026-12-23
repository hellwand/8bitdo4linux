//! GTK regression test: leaving a profile with unsaved edits on several pages asks once, and Apply
//! writes all of them. Asking per page, or writing only one, loses edits.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};

#[test]
#[ignore = "needs a display and the mock daemon"]
fn leaving_asks_once_and_apply_writes_every_page() {
    let app = App::start(None);
    app.open("Profile 1: GTA");
    let before = app.stored(0);
    app.edit("sticks");
    let edit = app.edit("vibration");

    app.back();
    let text = app.answer("cancel");
    assert!(text.contains("GTA") && text.contains("Sticks & Triggers and Vibration"), "{text}");
    assert_eq!((app.slider("vibration"), app.stored(0) == before), (edit, true), "still open, nothing written");

    app.back();
    app.answer("apply");
    let after = app.stored(0);
    assert_ne!((&after.sticks, &after.rumble), (&before.sticks, &before.rumble));
    assert!(after.sticks != before.sticks && after.rumble != before.rumble, "both pages");
    assert!(app.shows("On the controller"), "back at the profiles");

    app.open("Profile 1: GTA");
    app.edit("sticks");
    app.edit("vibration");
    app.back();
    app.answer("discard");
    assert_eq!(app.stored(0), after, "nothing written");
    assert!(app.shows("On the controller"));

    // Nothing unsaved: no question. The same dialog also guards closing the window.
    app.open("Profile 1: GTA");
    app.back();
    assert!(app.dialogs().is_empty() && app.shows("On the controller"));
    app.open("Profile 1: GTA");
    app.edit("vibration");
    app.win.close();
    pump(500);
    app.answer("cancel");
    assert!(app.shows("Unsaved changes in GTA: Vibration"), "the window stays");
}
