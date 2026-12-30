//! GTK regression test: opening a profile makes it active only until the controller is switched off. The
//! list says so and offers to keep it, or the choice would be lost without a word.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use adw::prelude::*;

const UNTIL_OFF: &str = "Active until the controller is switched off";

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_profile_that_is_active_for_now_can_be_kept() {
    let app = App::start(None);
    let commits = || app.request(vec!["status".into()])["devices"][0]["mock_commits"].as_u64().unwrap();
    let says = |title: &str| {
        let row = app.find::<adw::ActionRow>(|r| r.title() == title).expect("a profile");
        row.subtitle().unwrap().to_string()
    };
    let (gta, racing) = ("Profile 1: GTA", "Profile 2: Racing");
    assert!(says(gta).starts_with("Active on the controller"));

    app.open(racing);
    app.back();
    assert!(says(racing).starts_with(UNTIL_OFF));
    let before = commits();
    app.click("Make permanent");
    assert_eq!(commits(), before + 1, "saved to the flash");
    assert!(says(racing).starts_with("Active on the controller"));
    assert!(!app.shows("Make permanent"));

    // Another one was only looked at: the one that is kept needs nothing.
    app.open(gta);
    app.back();
    assert!(says(gta).starts_with(UNTIL_OFF));
    app.open(racing);
    app.back();
    assert!(says(racing).starts_with("Active on the controller"));

    // Every save keeps the active profile too.
    app.open(gta);
    app.edit("vibration");
    app.click("Apply");
    pump(1000);
    app.back();
    assert!(says(gta).starts_with("Active on the controller"));

    // Read again because of a change elsewhere: that saves nothing.
    app.open(racing);
    app.back();
    assert!(says(racing).starts_with(UNTIL_OFF));
    app.request(["settings", "led", "off"].map(str::to_owned).to_vec());
    pump(2500);
    assert!(says(racing).starts_with(UNTIL_OFF) && app.shows("Make permanent"));

    // The one in the flash is active again, whoever chose it.
    app.request(eightbitdo4linux_app::commands::profile_activate(Some(0), false));
    pump(1500);
    assert!(!app.shows(UNTIL_OFF) && !app.shows("Make permanent"));

    // A daemon that cannot know says neither, but it can be saved.
    app.request(["mock", "restart"].map(str::to_owned).to_vec());
    pump(1500);
    assert!(says(gta).starts_with("Active on the controller"));
    app.click("Make permanent");
    assert!(!app.shows("Make permanent"));
}
