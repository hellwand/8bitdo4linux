//! GTK test: an extra button gets several outputs in a dialog, which starts with what is there and
//! changes nothing before it is answered. Only P1, P2, L4 and R4 offer that.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use eightbitdo_proto::profile::{Button, Output};
use eightbitdo4linux_app::{commands, model};

const P1: &str = "P1 (right paddle)";
const SEVERAL: &str = "Several buttons\u{2026}";

#[test]
#[ignore = "needs a display and the mock daemon"]
fn an_extra_button_can_press_several() {
    let app = App::start(None);
    let mut s = app.stored(0);
    s.map.set(Button::P1, Output::Disabled);
    s.map.set(Button::P2, Output::Other(0x8000_3000));
    s.map.set(Button::P3, Output::Other(0x2005_3000));
    app.request(commands::settings_set(0, &model::buttons_patch(&s.map.outputs, &s.macros)));
    pump(2000);
    app.open("Profile 1: GTA");
    app.section("buttons");
    for (title, offered) in [("A", false), (P1, true), ("P2 (left paddle)", true), ("L4 (P3)", true), ("R4 (P4)", true)]
    {
        assert_eq!(app.choices(title).1.iter().any(|c| c == SEVERAL), offered, "{title}");
    }

    let dialog = || app.dialogs().remove(0);
    let toggle = |label: &str| {
        let is = |b: &gtk::ToggleButton| b.label().is_some_and(|l| l == label);
        find_in(dialog().upcast_ref(), is).unwrap_or_else(|| panic!("no {label}"))
    };
    app.choose(P1, SEVERAL);
    pump(500);
    assert_eq!(app.chosen(P1), "Disabled", "nothing is chosen yet");
    assert!(!dialog().is_response_enabled("set"));
    toggle("A").set_active(true);
    toggle("B").set_active(true);
    // In logical pixels, the least it can be made.
    let width = || dialog().measure(gtk::Orientation::Horizontal, -1).0;
    let says = |text: &str| find_in(dialog().upcast_ref(), |l: &gtk::Label| l.text().contains(text)).is_some();
    let narrow = width();
    assert!(!says("another program"));
    app.answer("cancel");
    assert!(app.chosen(P1) == "Disabled" && !app.shows("Unsaved changes"));

    app.choose(P1, SEVERAL);
    pump(500);
    toggle("A").set_active(true);
    toggle("LT").set_active(true);
    app.answer("set");
    assert_eq!(app.chosen(P1), "A + LT");
    // Again from what it has now, and a combination of another program keeps what is not known.
    app.choose(P1, SEVERAL);
    pump(500);
    toggle("LT").set_active(false);
    toggle("Up").set_active(true);
    app.answer("set");
    app.choose("P2 (left paddle)", SEVERAL);
    pump(500);
    assert!(toggle("Unknown (0x80000000)").is_active());
    assert!(width() <= narrow, "{} fits where {narrow} does", width());
    assert!(says("Set by another program.") && !says("does nothing"));
    toggle("X").set_active(true);
    app.answer("set");
    app.choose("L4 (P3)", SEVERAL);
    pump(500);
    assert!(width() <= narrow, "{} fits where {narrow} does", width());
    assert!(toggle("Share").is_active() && says("The button does nothing while this is selected: Share."));
    app.answer("cancel");
    app.click("Apply");
    let map = app.stored(0).map;
    assert_eq!([Button::P1, Button::P2].map(|b| map.get(b).raw()), [0x2200, 0x8000_3010]);
    assert_eq!((app.chosen(P1), app.shows("Unsaved changes")), ("A + Up".to_owned(), false));

    // One button alone is the plain function.
    app.choose(P1, SEVERAL);
    pump(500);
    toggle("Up").set_active(false);
    app.answer("set");
    assert_eq!(app.chosen(P1), "A");
}
