//! GTK regression test: while a connected controller cannot be read, the profiles on this computer can be
//! opened and edited. Only what needs the controller waits, above all writing over an unknown slot.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use adw::prelude::*;
use eightbitdo4linux_app::commands;
use serde_json::json;

#[test]
#[ignore = "needs a display and the mock daemon"]
fn local_profiles_do_not_need_a_readable_controller() {
    let app = App::start(Some("Fighting"));
    let usable = |label: &str| {
        app.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == label)).map(|b| b.is_sensitive()).unwrap()
    };
    assert!(usable("Set up") && app.put_button().is_sensitive());
    // Changed by another program, which then calibrates: reading it again fails.
    app.request(commands::settings_set(0, &json!({"hotwheel": {"speed": 9}})));
    app.request(["calibrate", "start", "both"].map(str::to_owned).to_vec());
    pump(2000);
    assert!(app.shows("Retry"));
    assert!(!usable("Set up") && !app.put_button().is_sensitive());
    assert!(usable("Import\u{2026}"));
    app.section("maintenance");
    assert!(!usable("Reset\u{2026}"));
    app.section("profiles");

    app.open("Fighting");
    assert!(!app.put_button().is_sensitive());
    app.edit("vibration");
    app.click("Apply");
    assert!(app.shows("Saved to Fighting on this computer."));
    app.back();
    assert!(app.shows("Retry"));

    app.request(["calibrate", "abort"].map(str::to_owned).to_vec());
    app.click("Retry");
    assert!(!app.shows("Retry"));
    assert!(usable("Set up") && app.put_button().is_sensitive());
    app.section("maintenance");
    assert!(usable("Reset\u{2026}"));
}
