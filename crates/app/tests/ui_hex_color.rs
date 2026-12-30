//! GTK test of the text field for a color (#149): the controller gets exactly the value that was typed, the other lights
//! keep theirs, and nothing is written while the user is still typing.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};
use eightbitdo_proto::profile::Slot;
use eightbitdo4linux_app::{commands, library, model::Lighting, wheel::hex};
use gtk::gdk::Key;
use serde_json::json;
use std::cell::Cell;

const EFFECT: &str = "Lighting effect for all profiles";

/// The visible field number `n`.
fn field(app: &App, n: usize) -> gtk::Entry {
    let at = Cell::new(0);
    let is = |e: &gtk::Entry| e.placeholder_text().is_some_and(|t| t == "#rrggbb") && at.replace(at.get() + 1) == n;
    app.find::<gtk::Entry>(is).unwrap_or_else(|| panic!("no field {n}"))
}

fn shown(app: &App, n: usize) -> String {
    field(app, n).text().into()
}

/// Puts the cursor into a field and types over what is there.
fn typing(app: &App, n: usize, text: &str) -> gtk::Entry {
    let e = field(app, n);
    assert!(e.grab_focus());
    pump(50);
    e.set_text(text);
    pump(50);
    e
}

fn press(app: &App, key: Key) {
    let all = app.win.observe_controllers();
    let mut keys = (0..all.n_items()).filter_map(|i| all.item(i).and_downcast::<gtk::EventControllerKey>());
    let keys = keys.find(|c| c.name().is_some_and(|n| n == "leave-field")).expect("the window is watched");
    let args: [&dyn ToValue; 3] =
        [&gtk::glib::translate::IntoGlib::into_glib(key), &0u32, &gtk::gdk::ModifierType::empty()];
    assert!(keys.emit_by_name::<bool>("key-pressed", &args));
    pump(100);
}

/// Types a color, leaves the field with Enter and waits for the write.
fn enter(app: &App, n: usize, text: &str) {
    typing(app, n, text);
    press(app, Key::Return);
    pump(1500);
}

fn slider(app: &App) -> gtk::Scale {
    app.find::<gtk::Scale>(|s| s.adjustment().upper() == 255.0).expect("brightness")
}

fn wheel(app: &App) -> gtk::GestureDrag {
    let drag = |w: &gtk::DrawingArea| {
        let all = w.observe_controllers();
        (0..all.n_items()).find_map(|i| all.item(i)?.downcast::<gtk::GestureDrag>().ok())
    };
    drag(&app.find(|w| drag(w).is_some()).expect("a wheel")).unwrap()
}

/// Types into the first field while somebody else changes the profile; the page is locked when this returns,
/// because reading it again takes long.
fn lock_while_typing(app: &App, text: &str, other: &Lighting) -> gtk::Entry {
    let e = typing(app, 0, text);
    e.set_position(3);
    app.request(commands::settings_set(1, &eightbitdo4linux_app::model::lighting_patch(other)));
    app.request(["mock", "delay", "2500"].map(str::to_owned).to_vec());
    for _ in 0..40 {
        pump(50);
        if !e.is_sensitive() {
            return e;
        }
    }
    panic!("the page is not locked");
}

fn locked_while_typing(app: &App, text: &str, other: &Lighting) -> gtk::Entry {
    let e = lock_while_typing(app, text, other);
    pump(4000);
    assert!(e.is_sensitive());
    e
}

fn has_cursor(app: &App, e: &gtk::Entry) -> bool {
    GtkWindowExt::focus(&app.win).is_some_and(|f| f.is_ancestor(e))
}

fn lights(app: &App) -> Lighting {
    Lighting::of(&app.stored(1))
}

fn file() -> Slot {
    library::list(&library::dir()).0.remove(0).slot
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_controller_gets_exactly_the_typed_color() {
    let app = App::start(Some("Fighting"));
    app.request(["mock", "firmware", "extended", "rings"].map(str::to_owned).to_vec());
    app.open("Profile 2: Racing");
    app.section("lighting");
    pump(2500);
    app.choose(EFFECT, "Fire Ring");
    pump(2500);
    let l = lights(&app);
    assert_eq!([shown(&app, 0), shown(&app, 1)], [hex(l.hotwheel.0), hex(l.hotwheel.1)], "with the brightness");

    // Looking into the field, a value that is none, and Escape change nothing.
    let before = app.controller();
    typing(&app, 0, &hex(l.hotwheel.0));
    press(&app, Key::Return);
    let e = typing(&app, 0, "#12345");
    assert!(e.has_css_class("error"));
    pump(2000);
    assert_eq!(e.text(), "#12345");
    press(&app, Key::Return);
    assert_eq!((shown(&app, 0), e.has_css_class("error")), (hex(l.hotwheel.0), false));
    typing(&app, 0, "#123456");
    pump(2000);
    assert_eq!(app.controller(), before, "not while typing");
    press(&app, Key::Escape);
    pump(2000);
    assert_eq!((app.controller(), shown(&app, 0)), (before, hex(l.hotwheel.0)));

    // Darker than the slider: only this color changes.
    slider(&app).set_value(100.0);
    pump(1500);
    let l = lights(&app);
    assert_eq!([shown(&app, 0), shown(&app, 1)], [hex(l.hotwheel.0), hex(l.hotwheel.1)], "follows the slider");
    enter(&app, 0, "0A141e");
    let l = Lighting { hotwheel: ((10, 20, 30), l.hotwheel.1), ..l };
    assert_eq!((lights(&app), slider(&app).value()), (l, 100.0));
    assert_eq!(shown(&app, 0), "#0a141e");
    // Brighter: the slider goes up to it, and the other lights stay. Clicking elsewhere takes it too.
    typing(&app, 1, "#c8640b");
    GtkWindowExt::set_focus(&app.win, gtk::Widget::NONE);
    pump(1500);
    let l = Lighting { hotwheel: (l.hotwheel.0, (200, 100, 11)), ..l };
    assert_eq!((lights(&app), slider(&app).value()), (l, 200.0));
    enter(&app, 1, "#000");
    let l = Lighting { hotwheel: (l.hotwheel.0, (0, 0, 0)), ..l };
    assert_eq!((lights(&app), slider(&app).value()), (l, 200.0));

    // Somebody else changes the profile meanwhile: the text stays, and the new values are there afterwards.
    let e = typing(&app, 0, "#1234");
    let mut other = Lighting { hotwheel: ((40, 50, 60), (1, 2, 3)), ..l };
    other.single[3] = (9, 8, 7); // for the lights below
    app.request(commands::settings_set(1, &eightbitdo4linux_app::model::lighting_patch(&other)));
    pump(3000);
    assert_eq!((e.text().as_str(), shown(&app, 1).as_str()), ("#1234", "#010203"));
    press(&app, Key::Return);
    assert_eq!((shown(&app, 0).as_str(), lights(&app)), ("#28323c", other));

    // Reading that takes so long that the page is locked: the user goes on typing afterwards.
    let e = locked_while_typing(&app, "#1234", &Lighting { hotwheel: ((41, 50, 60), (1, 2, 3)), ..other });
    assert!(has_cursor(&app, &e) && e.has_css_class("error"));
    assert_eq!((e.text().as_str(), e.position()), ("#1234", 3));
    press(&app, Key::Escape);
    pump(1500);
    let l = lights(&app);
    assert_eq!((shown(&app, 0).as_str(), l.hotwheel.0), ("#29323c", (41, 50, 60)), "Escape writes nothing");
    let e = locked_while_typing(&app, "#123456", &other);
    assert_eq!((e.text().as_str(), lights(&app)), ("#123456", other), "not sent by the lock");
    press(&app, Key::Return);
    pump(1500);
    let l = Lighting { hotwheel: ((0x12, 0x34, 0x56), other.hotwheel.1), ..other };
    assert_eq!((shown(&app, 0).as_str(), lights(&app)), ("#123456", l));
    // Gone to another page meanwhile: the field shows the light again, and follows it.
    let e = field(&app, 0);
    lock_while_typing(&app, "#654321", &other);
    app.section("sticks");
    pump(3000);
    app.section("lighting");
    assert_eq!((e.text().as_str(), lights(&app)), ("#28323c", other));
    slider(&app).set_value(100.0);
    pump(1500);
    assert_eq!(shown(&app, 0), hex(lights(&app).hotwheel.0), "follows the slider");
    slider(&app).set_value(200.0);
    pump(1500);

    // The field follows the wheel while it is dragged.
    let (drag, red) = (wheel(&app), slider(&app).value() as u8);
    drag.emit_by_name::<()>("drag-begin", &[&82.0, &82.0]);
    drag.emit_by_name::<()>("drag-update", &[&82.0, &0.0]);
    pump(50);
    assert_eq!(shown(&app, 0), hex((red, 0, 0)));
    drag.emit_by_name::<()>("drag-end", &[&82.0, &0.0]);
    pump(1500);
    assert_eq!(lights(&app).hotwheel.0, (red, 0, 0));

    // Custom: all selected lights get it, also if the first one has it already.
    app.choose(EFFECT, "Custom");
    pump(2500);
    assert!(!field(&app, 0).is_sensitive() && shown(&app, 0).is_empty(), "no light is selected");
    app.click("Select all");
    let l = lights(&app);
    assert!(l.single.iter().any(|c| *c != l.single[0]), "the test needs different lights");
    assert!(field(&app, 0).is_sensitive() && shown(&app, 0).is_empty(), "no one color");
    enter(&app, 0, &hex(l.single[0]));
    let l = Lighting { single: [l.single[0]; 24], ..l };
    assert_eq!((lights(&app), shown(&app, 0)), (l, hex(l.single[0])));
    enter(&app, 0, "#fe0102");
    assert_eq!(lights(&app), Lighting { single: [(254, 1, 2); 24], ..l });

    // The ring light has the same values as on the command line, and is sent only with its button.
    app.choose(EFFECT, "Comet");
    enter(&app, 0, "#123456");
    enter(&app, 1, "#0a0b0c");
    let rings = || app.request(["settings", "rings", "get"].map(str::to_owned).to_vec());
    assert_eq!(rings()["stored"], json!(false));
    app.click("Switch On");
    assert_eq!((&rings()["color"], &rings()["color2"]), (&json!("123456"), &json!("0a0b0c")));
    enter(&app, 1, "#000000");
    app.click("Save");
    assert_eq!((&rings()["color"], &rings()["color2"]), (&json!("123456"), &json!("000000")));
    slider(&app).set_value(16.0);
    pump(200);
    assert_eq!(shown(&app, 1), "#101010", "the background slider counts for the second color");

    // A profile on this computer.
    app.back();
    app.open("Fighting");
    app.section("lighting");
    app.choose("Effect to preview", "Dynamic");
    let (controller, l) = (app.controller(), Lighting::of(&file()));
    enter(&app, 1, "#e10203");
    pump(1500);
    assert_eq!(Lighting::of(&file()), Lighting { dynamic: (l.dynamic.0, (225, 2, 3)), ..l });
    assert_eq!(app.controller(), controller);
}
