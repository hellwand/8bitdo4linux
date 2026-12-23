//! GTK test: without a controller the app says what to do instead of showing empty lists; what is on this
//! computer has a page of its own. A controller opens from every page, and Back always leads to a page that
//! fits what is connected.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use adw::prelude::*;

const HINT: &str = "Switch on your controller";
const LISTS: [&str; 2] = ["Only on this computer", "Macros on this computer"];

/// The Back button of the page that is shown.
fn back(app: &App) {
    let icon = |b: &gtk::Button| b.icon_name().is_some_and(|i| i == "go-previous-symbolic");
    let back = app.find::<gtk::Button>(icon).or_else(|| {
        let image = app.find::<gtk::Image>(|i| i.icon_name().is_some_and(|i| i == "go-previous-symbolic"))?;
        image.ancestor(gtk::Button::static_type()).and_downcast()
    });
    back.expect("Back").emit_clicked();
    pump(1000);
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_start_page_leads_everywhere() {
    let mut app = App::start_with(Some("Fighting"), &[("MOCK_NO_DEVICES", "1")]);
    let lists = |app: &App| LISTS.map(|l| app.shows(l));
    let restart = |app: &mut App, env| {
        app.stop_daemon();
        app.env = env;
        app.start_daemon();
        pump(6000);
    };
    assert!(app.shows(HINT) && app.shows("8BitDo4Linux") && !app.shows("Controllers"));
    assert_eq!(lists(&app), [false; 2]);
    app.click("Profiles and macros");
    assert!(lists(&app) == [true; 2] && !app.shows(HINT));
    back(&app);
    assert!(lists(&app) == [false; 2] && app.shows(HINT));

    // A controller opens over the page, which has no use any more: Back leads to the list of controllers.
    app.click("Profiles and macros");
    restart(&mut app, &[]);
    assert!(app.shows("On the controller"));
    back(&app);
    assert!(app.shows("Controllers") && app.shows("8BitDo Ultimate 2 Wireless"));
    assert_eq!(lists(&app), [false; 2]);

    // The daemon is missing: how to start it, and the way to the page stays.
    app.stop_daemon();
    pump(2500);
    assert!(app.shows("Daemon not running") && app.shows("sudo systemctl enable --now 8bitdo4linux.service"));
    assert_eq!(lists(&app), [false; 2]);
    app.click("Profiles and macros");
    assert_eq!(lists(&app), [true; 2]);
    // Several controllers at once: the user has to choose, so the list is shown.
    app.env = &[("MOCK_SECOND_DEVICE", "1")];
    app.start_daemon();
    pump(6000);
    assert!(app.shows("Controllers") && lists(&app) == [false; 2]);
    restart(&mut app, &[("MOCK_NO_DEVICES", "1")]);
    assert!(app.shows(HINT) && !app.shows("sudo"));

    // The controller comes below an open profile, which keeps its edits.
    app.click("Profiles and macros");
    app.open("Fighting");
    let edit = app.edit("vibration");
    restart(&mut app, &[]);
    assert_eq!(app.slider("vibration"), edit);
    assert!(app.put_button().is_sensitive());
    app.click("Apply");
    app.back();
    assert!(app.shows("On the controller"));

    // It goes while the profile is open: the profile was chosen in a list, and Back leads to one.
    app.open("Fighting");
    restart(&mut app, &[("MOCK_NO_DEVICES", "1")]);
    app.back();
    assert_eq!(lists(&app), [true; 2]);
    assert!(app.find::<adw::ActionRow>(|r| r.title() == "Fighting").is_some());
    back(&app);
    assert!(app.shows(HINT));
}
