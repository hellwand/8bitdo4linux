//! GTK regression test: after a disconnect the calibration says "Reconnect the controller and start
//! again", and that works.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};

#[test]
#[ignore = "needs a display and the mock daemon"]
fn calibration_can_be_tried_again_after_a_disconnect() {
    let mut app = App::start_with(None, &[("MOCK_FULL_INPUT", "1")]);
    app.section("maintenance");
    app.click("Calibrate\u{2026}");
    let is = |w: &gtk::Widget| {
        w.downcast_ref::<adw::Window>().is_some_and(|w| w.title().is_some_and(|t| t == "Calibration"))
    };
    let win = gtk::Window::list_toplevels().into_iter().find(is).expect("the wizard");
    let says = |t: &str| find_in::<gtk::Label>(&win, |l| l.text().contains(t)).is_some();
    let start = |app: &App| {
        app.click_in(&win, "Continue");
        app.click_in(&win, "Start");
        pump(4000);
    };
    start(&app);
    assert!(says("The full range was reached."));
    app.stop_daemon();
    pump(2500);
    assert!(says("The controller disconnected"));
    app.click_in(&win, "Try again");
    start(&app);
    assert!(says("The controller is not connected."));

    app.start_daemon();
    pump(6000);
    app.click_in(&win, "Try again");
    start(&app);
    assert!(says("The full range was reached."));
    app.click_in(&win, "Save calibration");
    pump(500);
    assert!(says("Calibration saved"));
}
