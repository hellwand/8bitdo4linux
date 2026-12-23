//! GTK regression test: the controller took a write but holds something else. With edits on two pages
//! the second write must not hide that: the values are read again, and the warning is still there
//! after the profile has closed.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::App;

#[test]
#[ignore = "needs a display and the mock daemon"]
fn an_unconfirmed_write_is_read_again_and_said_after_leaving() {
    let app = App::start_with(None, &[("MOCK_UNVERIFIED", "1")]);
    app.open("Profile 1: GTA");
    let sticks = app.slider("sticks");
    app.edit("sticks");
    let vibration = app.edit("vibration");
    app.back();
    app.answer("apply");
    assert!(app.shows("On the controller"), "back at the profiles");
    assert!(app.shows("did not confirm every value"));
    app.open("Profile 1: GTA");
    assert_eq!((app.slider("sticks"), app.slider("vibration")), (sticks, vibration), "what it really holds");
}
