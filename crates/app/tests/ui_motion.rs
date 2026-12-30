//! GTK regression test: the Motion page shows a stored value that it does not offer as it is, and does not
//! change it with another setting. Switching motion control on and off again changes nothing.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use eightbitdo_proto::profile::{MotionMethod, MotionTarget, Output};
use eightbitdo4linux_app::commands;
use eightbitdo4linux_app::model::{MotionSettings, motion_patch};

#[test]
#[ignore = "needs a display and the mock daemon"]
fn only_what_the_user_changes_is_written() {
    let app = App::start(None);
    let store = |slot, on, button| {
        let method = MotionMethod::Hold;
        let m = MotionSettings { on, target: MotionTarget::Off, method, button, sensitivity: 5, dead_zone: 40 };
        app.request(commands::settings_set(slot, &motion_patch(m)));
    };
    store(0, true, Output::Share);
    store(1, false, Output::Disabled);
    pump(2000);
    let switch = |on: bool| {
        app.find::<adw::SwitchRow>(|_| true).expect("the switch").set_active(on);
        pump(300);
    };
    let shown = || (app.chosen("Steers"), app.chosen("Activation button"));
    let is = |a: &str, b: &str| (a.to_owned(), b.to_owned());

    app.open("Profile 1: GTA");
    app.section("motion");
    assert_eq!(shown(), is("Off", "Share"));
    // The picture shows how the stick moves, and the controller is only asked for that while the page is open.
    let watching = || app.request(["mock", "watching"].map(str::to_owned).to_vec());
    assert!(app.shows("tilt the controller: the stick moves here"));
    assert_eq!(watching(), 1);
    switch(false);
    switch(true);
    assert_eq!(shown(), is("Off", "Share"));
    assert!(!app.shows("Unsaved changes"));
    app.edit("motion");
    app.click("Apply");
    let m = app.stored(0).motion;
    assert_eq!((m.enabled(), m.target, m.button), (true, MotionTarget::Off, Output::Share));
    assert_ne!(m.sensitivity, 5);
    app.back();
    pump(500);
    assert_eq!(watching(), 0);

    app.open("Profile 2: Racing");
    app.section("motion");
    assert_eq!(shown(), is("Off", "No button"));
    switch(true);
    assert_eq!(shown(), is("Right stick", "A"), "motion control needs both");
    assert!(app.shows("Unsaved changes"));
    switch(false);
    assert_eq!(shown(), is("Off", "No button"));
    assert!(!app.shows("Unsaved changes"));
    switch(true);
    app.choose("Steers", "Left stick");
    app.click("Apply");
    let m = app.stored(1).motion;
    assert_eq!((m.enabled(), m.target, m.button), (true, MotionTarget::LeftStick, Output::A));
}
