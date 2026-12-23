//! GTK regression test: a flash write takes seconds, and a request that is made meanwhile is dropped.
//! So nothing that makes one can be clicked until it is done.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use adw::prelude::*;

#[test]
#[ignore = "needs a display and the mock daemon"]
fn nothing_can_be_clicked_while_the_flash_is_written() {
    let app = App::start_with(Some("Fighting"), &[("MOCK_SLOW_MS", "2500")]);
    let button = |label: &str| {
        let b = app.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == label));
        b.unwrap_or_else(|| panic!("no button {label}"))
    };
    assert!(button("Set up").is_sensitive());
    app.click("Activate");
    assert!(!button("Set up").is_sensitive(), "the active profile is being saved");
    pump(2500);
    assert!(button("Set up").is_sensitive());

    // A second choice would write the slot again, over the profile that is open by then.
    app.open("Fighting");
    assert!(app.put_button().is_sensitive());
    app.put(2);
    pump(800);
    assert!(app.shows("Only on this computer"), "still writing");
    assert!(!app.put_button().is_sensitive());
    pump(18000);
    assert!(app.shows("Profile 3 on the controller"));
}
