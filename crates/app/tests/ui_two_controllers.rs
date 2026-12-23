//! GTK regression test: after a restart of the daemon all controllers come back at once. A profile on
//! this computer that stayed open gets the one it was opened with, or it could never be put on it.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use adw::prelude::*;

#[test]
#[ignore = "needs a display and the mock daemon"]
fn an_open_profile_finds_its_controller_among_two() {
    let mut app = App::start_with(Some("Fighting"), &[("MOCK_SECOND_DEVICE", "1")]);
    app.open("8BitDo Ultimate 2 Wireless"); // the first of the two
    app.open("Fighting");
    assert!(app.put_button().is_sensitive());
    app.stop_daemon();
    pump(2500);
    assert!(!app.put_button().is_sensitive());
    app.start_daemon();
    pump(6000);
    assert!(app.shows("Fighting"));
    assert!(app.put_button().is_sensitive());
}
