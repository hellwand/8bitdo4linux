//! GTK regression test: the profile button on the controller may switch the profile while another
//! one is being edited. The page keeps its profile and its edits, says so, and writes to its slot.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use eightbitdo4linux_app::commands;

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_switch_on_the_controller_leaves_the_edited_profile_alone() {
    let app = App::start(None);
    let active = || commands::parse_active(&app.request(commands::profile_active()));
    // Opening makes it active: its lights show and its buttons can be tried at once.
    app.open("Profile 2: Racing");
    assert_eq!(active(), Some(1));
    app.back();
    assert_eq!(active(), Some(1), "leaving does not switch back");
    app.open("Profile 1: GTA");
    assert_eq!(active(), Some(0));
    assert!(!app.shows("The controller switched"));

    let (gta, racing) = (app.stored(0), app.stored(1));
    let edit = app.edit("vibration");
    app.request(commands::profile_activate(Some(1), false));
    pump(1500);
    assert!(app.shows("The controller switched to Profile 2: Racing. You are still editing GTA."));
    assert_eq!(app.slider("vibration"), edit, "the edit is still there");
    assert!(app.shows("Unsaved changes in GTA: Vibration"));

    app.click("Apply");
    assert_ne!(app.stored(0).rumble, gta.rumble, "written to the profile that was edited");
    assert_eq!(app.stored(1), racing, "not to the active one");
    assert_eq!(active(), Some(1), "saving does not switch either");

    // The way back does not need the edits to be saved first.
    let edit = app.edit("sticks");
    app.click("Make GTA active");
    assert_eq!(active(), Some(0));
    assert!(!app.shows("The controller switched"));
    assert_eq!(app.slider("sticks"), edit);
    assert!(app.shows("Unsaved changes in GTA"));
}
