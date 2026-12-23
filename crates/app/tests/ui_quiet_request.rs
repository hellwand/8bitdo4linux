//! GTK regression test: opening a profile makes it active, and that waits while the daemon saves
//! something. The page can be edited meanwhile, so Apply must not do nothing, and an edit that is put
//! back must not stay marked as unsaved.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use adw::prelude::*;
use eightbitdo_proto::profile::{Button, Output};
use eightbitdo4linux_app::{commands, model};

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_click_during_a_quiet_request_counts() {
    let app = App::start(None);
    let delay = |ms: &str| app.request(["mock", "delay", ms].map(str::to_owned).to_vec());
    let apply = || app.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == "Apply"));
    let y = model::button_short(Button::Y);
    let set = |text: &str| {
        let (row, all) = app.choices(y);
        row.set_selected(all.iter().position(|t| t == text).unwrap() as u32);
        pump(20);
    };

    delay("2500");
    let row = app.find::<adw::ActionRow>(|r| r.title() == "Profile 2: Racing").unwrap();
    ActionRowExt::activate(&row);
    pump(100);
    let old = app.chosen(y);
    set("B");
    let b = apply().expect("Apply");
    assert!(b.is_sensitive());
    b.emit_clicked();
    pump(700);
    assert_ne!(app.chosen(y), old);
    assert!(!apply().expect("Apply").is_sensitive(), "the click is on its way");
    pump(4000);
    assert_eq!(app.stored(1).map.get(Button::Y), Output::B);
    assert!(apply().is_none());

    app.request(commands::profile_activate(Some(0), false));
    pump(1000);
    delay("1500");
    let make_active = app.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == "Activate this profile"));
    make_active.expect("the banner").emit_clicked();
    pump(50);
    set("X");
    assert!(app.shows("Unsaved changes in Racing: Buttons"));
    set("B");
    pump(3500);
    assert!(apply().is_none() && !app.shows("Unsaved changes"));
}
