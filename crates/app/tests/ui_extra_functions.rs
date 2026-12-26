//! GTK test of the extra functions on the page Firmware: what is offered when, that the user is told what it is before
//! anything is sent, putting one in and taking it out again, and the way out if it goes wrong.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;
#[path = "app/updater.rs"]
mod updater;

use adw::prelude::*;
use app::{App, find_in, pump};
use updater::{Test, serve};

impl Test {
    fn switch(&self) -> adw::SwitchRow {
        self.0.find::<adw::SwitchRow>(|r| r.title() == "Switch-off time").expect("the function")
    }

    /// The button of the group, if there is one, and whether it can be pressed.
    fn step(&self) -> Option<(String, bool)> {
        let row = self.0.find::<adw::ActionRow>(|r| r.title() == "Installation").expect("the group");
        find_in::<gtk::Button>(row.upcast_ref(), |_| true).map(|b| (b.label().unwrap().into(), b.is_sensitive()))
    }

    fn press(&self) {
        let row = self.0.find::<adw::ActionRow>(|r| r.title() == "Installation").unwrap();
        find_in::<gtk::Button>(row.upcast_ref(), |_| true).unwrap().emit_clicked();
        pump(2000);
    }

    fn compare(&self) {
        self.0.section("firmware");
        assert_eq!(self.step(), Some(("Compare".into(), true)), "not known what is in it now");
        self.press();
    }

    /// Whether the controller can be told its time, as the page Maintenance sees it.
    fn has_the_time(&self) -> bool {
        self.0.section("maintenance");
        pump(1000);
        self.0.shows("Switch off after")
    }
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn an_extra_function_goes_in_and_out_and_nothing_is_kept_quiet() {
    let server = serve();
    let t = Test(App::start(None));
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    t.mock(&["pause", "60"]);
    t.mock(&["cable"]);
    t.mock(&["version", "1.09"]);
    pump(1500);
    let install = || Some(("Install\u{2026}".to_owned(), true));

    // Only for 1.10, and only if it is known what is in it.
    t.0.section("firmware");
    pump(500);
    assert!(
        t.0.shows("Over 2.4 GHz only version 1 of these was tried: Home LED, ring light")
            && t.0.shows("not 8BitDo's firmware any more")
    );
    assert!(t.0.shows("Needs 8BitDo's firmware 1.10") && t.step().is_none() && !t.switch().is_sensitive());
    t.mock(&["version", "1.10"]);
    pump(1500);
    assert!(!t.switch().is_sensitive());
    assert!(!t.has_the_time());
    t.compare();
    assert!(t.switch().is_sensitive() && !t.switch().is_active());
    assert!(!t.step().unwrap().1, "nothing to do");

    // The window says what it is before anything is loaded or sent.
    t.switch().set_active(true);
    pump(100);
    assert!(t.0.shows("Installs 8BitDo's 1.10 with extra functions: switch-off time") && t.step() == install());
    t.press();
    for text in [
        "Install firmware 1.10 on the controller with extra functions: switch-off time?",
        "installed on one controller and works with the cable, over 2.4 GHz and over Bluetooth",
        "not 8BitDo's firmware any more",
        "LB and RB",
        "put into it on this computer",
    ] {
        assert!(t.shows(text), "{text}: {:?}", t.texts());
    }
    assert!(!t.shows("not changed") && !t.shows("only in an emulator"));
    t.click("Cancel");
    pump(300);
    assert!(server.asked.lock().unwrap().is_empty() && t.installs() == 0);
    assert!(t.switch().is_active(), "still what the user wants");

    // The controller can be back before anybody saw it go. The page must not go on with what it knew before.
    t.press();
    t.mock(&["update", "quick"]);
    t.click("Install");
    t.wait("Done");
    assert!(t.shows("choose the switch-off time on the page Maintenance"));
    t.close();
    assert_eq!(t.0.request(vec!["firmware".into(), "compare".into()])["controller"]["result"], "extended");
    assert!(t.has_the_time());
    // "Install 1.10 again" sounds as if the function stayed. Not compared, the app cannot name it, but must say it.
    t.choose("Controller", 0);
    assert!(t.shows("If the controller has extra functions, this takes them out"), "{:?}", t.texts());
    t.click("Cancel");
    pump(300);
    t.compare();
    assert!(t.0.shows("8BitDo's 1.10 with extra functions: switch-off time") && t.switch().is_active());
    assert!(!t.0.shows("Differs") && !t.0.shows("Matches the original 1.10"));

    // Out again: 8BitDo's own file, and no word about something modified.
    t.switch().set_active(false);
    pump(100);
    assert!(t.0.shows("without extra functions") && t.step() == install());
    t.press();
    assert!(t.shows("takes out the switch-off time") && t.shows("not changed") && !t.shows("only version 1 of these"));
    t.mock(&["update", "quick"]);
    t.click("Install");
    t.wait("Done");
    assert!(!t.shows("page Maintenance") && t.installs() == 2);
    t.close();
    assert!(!t.has_the_time());
    t.compare();
    assert!(t.0.shows("Matches the original 1.10") && !t.switch().is_active());

    // There in an older version: the newer one can be installed, though it is the same function.
    t.mock(&["firmware", "older", "home-led"]);
    pump(500);
    let compare = t.0.find::<adw::ActionRow>(|r| r.title() == "Compare with the original").unwrap();
    find_in::<gtk::Button>(compare.upcast_ref(), |_| true).unwrap().emit_clicked();
    pump(2000);
    assert!(t.0.shows("with extra functions: Home LED (older version)"));
    assert!(t.0.shows("Installs the newer version of: Home LED") && t.step() == install());
    t.press();
    t.mock(&["update", "quick"]);
    t.click("Install");
    t.wait("Done");
    assert!(t.shows("on its page Lighting") && !t.shows("page Maintenance"));
    t.close();
    let now = t.0.request(vec!["firmware".into(), "compare".into()])["controller"].clone();
    assert!(now["functions"][0] == "home-led" && now["older"][0].is_null(), "{now}");
    t.compare();
    assert!(!t.step().unwrap().1 && !t.0.shows("(older version)"));
    t.mock(&["firmware", "original"]);
    find_in::<gtk::Button>(compare.upcast_ref(), |_| true).unwrap().emit_clicked();
    pump(2000);

    // It went wrong: what is installed then is the original, whatever was wanted before.
    t.switch().set_active(true);
    t.press();
    t.mock(&["update", "damaged"]);
    t.click("Install");
    t.wait("The firmware is damaged");
    t.click("Install Again");
    t.wait("Done");
    assert_eq!(t.0.request(vec!["firmware".into(), "compare".into()])["controller"]["result"], "original");
    assert!(!t.shows("page Maintenance"));
    t.close();
}
