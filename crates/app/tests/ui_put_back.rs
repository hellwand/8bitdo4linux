//! GTK regression test: Apply or Revert failed after its values had reached the controller, and the user goes
//! on with Apply. That reads the controller first, and must not take the values of the failed write for
//! somebody else's change: what the page shows is what the user wants saved.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};

#[test]
#[ignore = "needs a display and the mock daemon"]
fn apply_after_a_failed_write_saves_what_the_page_shows() {
    let app = App::start(None);
    let mock = |what: &str| {
        app.request(vec!["mock".into(), what.into()]);
    };
    let fail = |how: &str| {
        mock(how);
        app.click("Apply");
        assert!(app.shows("Not saved: "));
        app.close_message(); // or the next one waits
    };
    let set = |value| {
        app.find::<gtk::Scale>(|_| true).expect("a slider").set_value(value);
        pump(200);
    };
    let apply = |shown: f64| {
        app.click("Apply");
        assert_eq!(app.slider("vibration"), shown);
        assert!(app.shows("Saved to "));
        let state = app.request(vec!["status".into()]);
        assert_eq!(state["devices"][0]["profiles"]["unsaved"], false);
    };
    let old = app.stored(0);
    app.open("Profile 1: GTA");
    let shown = app.slider("vibration");

    // The user puts the old value back by hand.
    let edited = app.edit("vibration");
    fail("tear");
    let new = app.stored(0);
    assert_ne!(new, old, "the test needs a write that got there");
    set(shown);
    apply(shown);
    assert_eq!(app.stored(0), old);

    // Revert fails but gets there, after another try has read the controller: the page still shows the edit.
    set(edited);
    fail("tear");
    fail("refuse");
    mock("tear");
    app.click("Revert");
    assert!(app.shows("Not undone: "));
    assert_eq!(app.stored(0), old, "the test needs a Revert that got there");
    apply(edited);
    assert_eq!(app.stored(0), new);
}
