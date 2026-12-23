//! GTK test: the switch that swaps the left stick and the D-pad. It does not go together with swapped
//! sticks or an inverted left stick, but only a click switches anything off: a profile that has both, and
//! bits that the app does not know, stay as they are.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};
use eightbitdo_proto::profile::feature::*;
use eightbitdo4linux_app::{commands, model};

const DPAD: &str = "Swap left stick and D-pad";
const STICKS: &str = "Swap left and right stick";

#[test]
#[ignore = "needs a display and the mock daemon"]
fn stick_and_dpad_are_swapped_without_touching_the_rest() {
    let app = App::start(None);
    let kept = VIBRATION | 0x4000_0000 | INVERT_RIGHT_X;
    app.request(commands::settings_set(0, &model::special_patch(kept | STICK_AS_DPAD | SWAP_STICKS)));
    pump(2000);
    let row = |title: &str| app.find::<adw::SwitchRow>(|r| r.title() == title).unwrap_or_else(|| panic!("{title}"));
    let switch = |title: &str| {
        row(title).set_active(true);
        pump(200);
    };
    let features = || app.stored(0).special.features;

    app.open("Profile 1: GTA");
    app.section("sticks");
    assert!(row(DPAD).is_active() && row(STICKS).is_active(), "shown as stored");
    assert!(!app.shows("Unsaved changes"));
    app.edit("sticks");
    app.click("Apply");
    assert_eq!(features(), kept | STICK_AS_DPAD | SWAP_STICKS, "another setting changes neither");

    row(DPAD).set_active(false);
    row(STICKS).set_active(false);
    // The first switch with this title is the one of the left stick.
    switch("Invert horizontal");
    switch("Invert vertical");
    switch(STICKS);
    switch(DPAD);
    app.click("Apply");
    assert_eq!(features(), kept | STICK_AS_DPAD);
    for (title, bit) in
        [("Invert horizontal", INVERT_LEFT_X), ("Invert vertical", INVERT_LEFT_Y), (STICKS, SWAP_STICKS)]
    {
        switch(DPAD);
        switch(title);
        app.click("Apply");
        assert_eq!(features(), kept | bit, "{title}");
    }
}
