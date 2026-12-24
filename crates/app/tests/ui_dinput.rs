//! GTK test of a controller in D-input mode: its page has what works there and says how to get to the settings,
//! no command is sent to it, and switching between the modes brings the right pages.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};
use serde_json::json;

const BANNER: &str = "D-input mode has no settings.";

fn mock(app: &App, what: &str) {
    app.request(vec!["mock".into(), what.into()]);
    pump(2500);
}

fn sections(app: &App) -> Vec<&'static str> {
    let has = |k: &&str| app.find::<gtk::ListBoxRow>(|r| r.widget_name() == *k).is_some();
    ["overview", "profiles", "firmware", "maintenance"].into_iter().filter(has).collect()
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_controller_in_dinput_mode_shows_what_works_and_gets_no_commands() {
    let app = App::start_with(Some("Racing"), &[("MOCK_DINPUT", "1")]);
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    let refused = || app.request(vec!["mock".into(), "refused".into()]);
    let hold = |buttons: &[&str]| {
        let e = json!({"event": "input", "device": "A", "connected": true, "left": [0.0, 0.0], "right": [0.0, 0.0],
            "lt": 0.0, "rt": 0.0, "buttons": buttons});
        app.request(vec!["mock".into(), "input".into(), e.to_string()]);
        pump(300);
    };
    let view = |name: &str| {
        let toggle = |b: &gtk::ToggleButton| b.label().is_some_and(|l| l == name);
        app.find::<gtk::ToggleButton>(toggle).expect("the views").is_active()
    };

    // Name, mode, connection, battery, and why there is no more.
    for text in ["Ultimate 2 Wireless", "2.4 GHz dongle, D-input mode", "%", BANNER, "press Home alone"] {
        assert!(app.shows(text), "{text}");
    }
    assert!(!app.shows("Firmware") && !app.shows("Reading") && !app.shows("Retry"));
    assert_eq!(sections(&app), ["overview", "profiles"]);
    // The picture turns to a button that only this mode reports.
    for (button, place) in [("L4", "Top"), ("P1", "Back"), ("A", "Front"), ("R4", "Top"), ("P2", "Back")] {
        hold(&[button]);
        assert!(view(place), "{button}");
        hold(&[]);
    }

    // The profiles on this computer stay, and cannot be put on the controller.
    app.section("profiles");
    assert!(app.shows("Racing") && app.shows(BANNER) && !app.shows("On the controller"));
    app.open("Racing");
    let put = app.put_button();
    assert!(!put.is_sensitive() && put.tooltip_text().unwrap().contains("D-input"));
    app.section("vibration");
    assert!(app.shows("cannot be tried in D-input mode"));
    assert_eq!(refused(), 0, "nothing was sent");

    // On again with Home alone: the open profile stays, and the page below it has the settings.
    mock(&app, "xinput");
    assert!(app.put_button().is_sensitive() && !app.shows(BANNER));
    app.back();
    assert_eq!(sections(&app), ["overview", "profiles", "firmware", "maintenance"]);
    assert!(app.shows("On the controller") && !app.shows(BANNER));

    // And back, with a profile of the controller open, once directly and once away in between.
    for away in [false, true] {
        app.open("Profile 1: GTA");
        assert!(!app.shows(BANNER));
        if away {
            mock(&app, "unplug");
            assert!(app.shows("Switch on your controller"));
        }
        mock(&app, "dinput");
        if away {
            mock(&app, "plug");
        }
        assert!(app.shows(BANNER), "away: {away}");
        assert_eq!(sections(&app), ["overview", "profiles"]);
        mock(&app, "xinput");
        assert_eq!(sections(&app).len(), 4);
        assert!(app.shows("On the controller"));
    }
    assert_eq!(refused(), 0, "nothing was sent");
}
