//! GTK regression test: Apply failed after its values had reached the controller. Revert and Discard have to
//! write the stored ones back, or the controller keeps, and with the next save stores, what the user has
//! thrown away. That can fail too: then the app says so and lets the user try again, or leave.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_failed_apply_can_be_taken_back() {
    let mut app = App::start(None);
    fn mock(app: &App, what: &str) {
        app.request(vec!["mock".into(), what.into()]);
    }
    // (saved, commits)
    let flash = |app: &App| {
        let d = app.request(vec!["status".into()])["devices"][0].clone();
        (d["profiles"]["unsaved"] == false, d["mock_commits"].as_u64().unwrap())
    };
    let fail = |app: &App| {
        app.edit("vibration");
        mock(app, "tear");
        app.click("Apply");
        assert!(app.shows("Not saved: "));
        app.close_message(); // or the next one waits
    };
    let old = app.stored(0);
    app.open("Profile 1: GTA");
    let shown = app.slider("vibration");

    // Revert: refused, then broken off, then done.
    fail(&app);
    assert_ne!(app.stored(0), old, "the test needs a write that got there");
    for how in ["refuse", "tear"] {
        mock(&app, how);
        app.click("Revert");
        assert!(app.shows("Not undone: ") && !app.shows("Not saved: "));
        assert!(!flash(&app).0 && !app.shows("Your changes are undone."));
    }
    let before = flash(&app).1;
    app.click("Revert");
    assert!(app.shows("Your changes are undone.") && !app.shows("Not undone: "));
    assert_eq!((app.stored(0), flash(&app)), (old.clone(), (true, before + 1)));
    assert_eq!(app.slider("vibration"), shown);

    // The same on the page that saves by itself.
    app.section("lighting");
    mock(&app, "tear");
    let brightness = app.find::<gtk::Scale>(|s| s.adjustment().upper() == 255.0).expect("brightness");
    brightness.set_value(if brightness.value() > 100.0 { 40.0 } else { 200.0 });
    pump(1500);
    assert!(app.shows("Not saved: ") && app.stored(0) != old);
    app.close_message();
    app.click("Revert");
    assert_eq!((app.stored(0), flash(&app).0), (old.clone(), true));

    // Apply tried again in between: that read the controller, but what was stored before is still known.
    fail(&app);
    mock(&app, "refuse");
    app.click("Apply");
    app.close_message();
    app.click("Revert");
    assert_eq!((app.stored(0), flash(&app).0), (old.clone(), true));

    // Discard. While it does not work the user can stay, try again, or leave.
    fail(&app);
    app.back();
    mock(&app, "refuse");
    app.answer("discard");
    assert!(app.answer("cancel").contains("Your changes could not be undone"));
    assert_ne!(app.slider("vibration"), shown, "nothing was thrown away");
    app.back();
    mock(&app, "refuse");
    app.answer("discard");
    app.answer("again");
    assert!(app.shows("Macros on this computer"), "left");
    assert_eq!((app.stored(0), flash(&app).0), (old.clone(), true));

    app.open("Profile 1: GTA");
    fail(&app);
    app.back();
    mock(&app, "refuse");
    app.answer("discard");
    app.answer("leave");
    assert!(app.shows("Macros on this computer"), "left");
    assert!(!flash(&app).0 && app.shows("Not saved yet"), "the bar tells the truth");

    // Deleted elsewhere: there is nothing to go back to, and the page must not insist on it.
    app.open("Profile 2: Racing");
    fail(&app);
    app.request(eightbitdo4linux_app::commands::profile_delete(1));
    app.click("Revert");
    assert!(app.says("the profile has changed meanwhile"));
    app.close_message();
    app.back();
    assert!(app.dialogs().is_empty() && app.shows("Macros on this computer"), "left");

    // The controller goes: nobody can say that nothing was written.
    app.open("Profile 1: GTA");
    fail(&app);
    app.stop_daemon();
    pump(2500);
    assert!(app.says("before the last changes were saved. Check them."));
    assert!(!app.shows("were not written"));
    app.start_daemon();
}
