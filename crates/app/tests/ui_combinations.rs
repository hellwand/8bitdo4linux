//! GTK test: a button that presses several outputs at once shows them, and keeps them when something
//! else on the page is changed, on the controller and on this computer.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};
use eightbitdo_proto::profile::{Button, Output};
use eightbitdo4linux_app::{commands, library, model};

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_combination_is_shown_and_kept() {
    let app = App::start(None);
    let (two, odd) = (Output::Other(0x3000), Output::Other(0x8000_2000));
    let mut s = app.stored(0);
    s.map.set(Button::P1, two);
    s.map.set(Button::P2, odd);
    app.request(commands::settings_set(0, &model::buttons_patch(&s.map.outputs, &s.macros)));
    library::save(&library::dir(), &model::copy_without_macros(&s), &Default::default(), "2026-12-23").unwrap();
    pump(2000);

    app.open("Profile 1: GTA");
    app.section("buttons");
    let shown = || (app.chosen("P1 (right paddle)"), app.chosen("P2 (left paddle)"));
    let want = ("A + B".to_owned(), "A + Unknown (0x80000000)".to_owned());
    assert_eq!(shown(), want);
    let (row, _) = app.choices("P1 (right paddle)");
    assert_eq!(row.tooltip_text().unwrap(), "Set to A + B. Factory setting: Disabled");
    app.choose("Y", "X");
    assert_eq!(shown(), want);
    app.click("Apply");
    let map = app.stored(0).map;
    assert_eq!([Button::Y, Button::P1, Button::P2].map(|b| map.get(b)), [Output::X, two, odd]);
    app.back();

    app.open("GTA");
    app.section("buttons");
    assert_eq!(shown(), want);
    app.choose("Y", "X");
    app.click("Apply");
    pump(1000);
    let map = library::list(&library::dir()).0[0].slot.map;
    assert_eq!([Button::Y, Button::P1, Button::P2].map(|b| map.get(b)), [Output::X, two, odd]);
}
