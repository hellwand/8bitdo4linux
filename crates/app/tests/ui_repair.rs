//! GTK test of repairing a controller from its boot mode, which the daemon does not list: the way there from the start
//! page, what is offered for what is in the controller, and how it ends.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;
#[path = "app/updater.rs"]
mod updater;

use adw::prelude::*;
use app::{App, find_in, pump};
use updater::{Test, serve};

const OPEN: &str = "Repair a controller that does not start\u{2026}";

/// The window that looks at the controller. The one that installs is [`Test::window`].
fn window() -> Option<gtk::Widget> {
    let all = gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<adw::Window>().ok());
    all.into_iter().find(|w| w.is_visible() && w.title().is_some_and(|t| t == "Repair")).map(|w| w.upcast())
}

fn shows(text: &str) -> bool {
    window().is_some_and(|w| find_in::<gtk::Label>(&w, |l| l.text().contains(text)).is_some())
}

fn button(label: &str) -> Option<gtk::Button> {
    find_in::<gtk::Button>(&window()?, |b| b.label().is_some_and(|l| l == label))
}

fn click(label: &str) {
    button(label).unwrap_or_else(|| panic!("no button {label}")).emit_clicked();
    pump(1500);
}

/// Can it be started, and can something be installed?
fn offers() -> (bool, bool) {
    let install = ["Install 1.10\u{2026}", "Install 1.09\u{2026}"].map(|l| button(l).is_some());
    assert_eq!(install[0], install[1]);
    (button("Start It").is_some(), install[0])
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_controller_in_its_boot_mode_is_repaired() {
    let server = serve();
    let mut t = Test(App::start_with(None, &[("MOCK_NO_DEVICES", "1")]));
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    t.mock(&["pause", "60"]);

    // Nothing is there yet. The daemon's text says how to get there.
    t.0.click(OPEN);
    assert!(
        shows("hold Home for about 12 seconds")
            && shows("tried once, on a controller that was not damaged")
            && offers() == (false, false)
    );
    click("Look at the Controller");
    assert!(
        shows("Not possible like this") && shows("no controller is in its bootloader") || shows("No controller is in")
    );
    assert_eq!(offers(), (false, false));

    // What can be started, and what only be replaced.
    for (what, text, offered) in [
        ("dongle", "This is a dongle", (false, false)),
        ("damaged", "is damaged, or not a known original", (false, true)),
        ("waiting", "nobody knows whether it is complete", (false, true)),
        ("original", "is 8BitDo's 1.10, and it is not damaged", (true, true)),
    ] {
        t.mock(&["boot", what]);
        click("Look Again");
        assert!(shows(text), "{what}");
        assert_eq!(offers(), offered, "{what}");
        assert_eq!(shows("1. Switch it off"), !offered.1, "only while it is of use: {what}");
        assert!(!shows("command"), "the app has none: {what}");
    }

    // LB and RB were still pressed: nothing is lost, and it goes on in the same window.
    t.mock(&["update", "bootloader"]);
    click("Start It");
    assert!(shows("still in its boot mode") && shows("Let go of LB and RB") && !shows("command"));

    // The daemon goes away meanwhile: the start may have been sent, so nobody may say that it was not.
    click("Look Again");
    t.mock(&["pause", "1000"]);
    button("Start It").unwrap().emit_clicked();
    pump(500);
    t.0.stop_daemon();
    pump(1500);
    assert!(shows("It is not known how this ended") && shows("Nothing was changed") && !shows("was not started"));
    t.0.start_daemon();
    pump(2500);
    t.mock(&["pause", "60"]);
    t.mock(&["boot", "original"]);
    click("Look Again");
    click("Start It");
    assert!(shows("The controller runs again") && offers() == (false, false));
    assert_eq!(t.installs(), 0);
    window().and_downcast::<gtk::Window>().unwrap().close();
    pump(300);

    // Installing: nothing before Install, and Cancel or a broken cable leave a way to go on.
    t.mock(&["boot", "damaged"]);
    t.0.click(OPEN);
    click("Look at the Controller");
    click("Install 1.10\u{2026}");
    assert!(window().is_none() && t.shows("Install firmware 1.10 on the controller?"));
    assert!(
        t.shows("tried once, on a controller that was not damaged")
            && t.shows("LB and RB")
            && t.button("Back Up\u{2026}").is_none()
    );
    assert!(server.asked.lock().unwrap().is_empty());
    t.click("Install");
    t.wait("Copying firmware 1.10 to the controller");
    // Closing is no way around the text that says not to start a damaged one.
    t.window().unwrap().close();
    t.wait("Do not start it without LB and RB");
    assert!(t.shows("Cancelled") && !t.shows("keeps its old firmware"));
    t.click("Try Again");
    t.wait("Copying");
    t.mock(&["boot", "off"]);
    t.wait("Nothing was installed");
    assert!(t.shows("the connection broke") && t.shows("Do not start it without LB and RB") && !t.shows("command"));
    t.click("Try Again");
    t.wait("Not possible like this");
    assert_eq!(t.installs(), 0);

    // The record may be half written: a restart could start the damaged firmware, so nothing may ask for one.
    t.mock(&["boot", "damaged"]);
    t.mock(&["update", "unclear"]);
    t.click("Check and Install");
    t.wait("It is not known whether the firmware will be installed");
    assert!(t.shows("Do not start it without LB and RB") && !t.shows("Restart the controller"));

    // Still in the boot mode after the installation: again, at once.
    t.mock(&["boot", "damaged"]);
    t.mock(&["update", "bootloader"]);
    t.click("Try Again");
    t.wait("Let go of LB and RB");
    assert!(!t.shows("command"));
    t.click("Try Again");
    t.wait("Done");
    assert_eq!(t.installs(), 3);
    assert_eq!(server.asked.lock().unwrap().len(), 2, "one download is enough");
    t.close();

    // Without a daemon there is nobody to do it.
    t.0.stop_daemon();
    pump(2500);
    assert!(t.0.shows("Daemon not running") && !t.0.shows(OPEN));
    t.0.start_daemon();
}
