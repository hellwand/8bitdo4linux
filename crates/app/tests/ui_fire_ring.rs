//! GTK test of the moving Fire Ring on the Lighting page: it turns also for a profile that is only on
//! this computer, and costs nothing as soon as it cannot be seen or must not move.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use adw::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

/// The window's frames in one second, after whatever else moves has come to rest.
fn frames(app: &App) -> u32 {
    pump(1500);
    let clock = app.win.frame_clock().expect("a frame clock");
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    let id = clock.connect_update(move |_| n2.set(n2.get() + 1));
    pump(1000);
    clock.disconnect(id);
    n.get()
}

/// Sets the newer of the two desktop settings; `false` if this GTK does not have it (before 4.22).
fn set_reduced_motion(settings: &gtk::Settings, nick: &str) -> bool {
    let Some(p) = settings.find_property("gtk-interface-reduced-motion") else { return false };
    let value = gtk::glib::EnumClass::with_type(p.value_type()).unwrap().to_value_by_nick(nick).unwrap();
    settings.set_property_from_value(p.name(), &value);
    true
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_ring_turns_only_while_it_is_seen() {
    let app = App::start(Some("Fighting"));
    let settings = gtk::Settings::default().unwrap();
    settings.set_gtk_enable_animations(true);
    app.open("Fighting");
    app.section("lighting");
    let effect = |name| app.choose("Effect to preview", name);

    effect("Dynamic");
    let dynamic = frames(&app);
    effect("Fire Ring");
    let turning = frames(&app);
    settings.set_gtk_enable_animations(false);
    let reduced = frames(&app);
    settings.set_gtk_enable_animations(true);
    let again = frames(&app);
    let has_newer = set_reduced_motion(&settings, "reduce");
    let reduced_newer = if has_newer { frames(&app) } else { 0 };
    set_reduced_motion(&settings, "no-preference");
    let again_newer = frames(&app);
    app.section("vibration");
    let other_page = frames(&app);
    app.section("lighting");
    let back = frames(&app);
    app.win.set_visible(false);
    let hidden = frames(&app);
    app.win.set_visible(true);
    let shown = frames(&app);
    app.back();
    let closed = frames(&app);

    let run = [turning, again, again_newer, back, shown];
    let rest = [dynamic, reduced, reduced_newer, other_page, hidden, closed];
    assert!(run.iter().all(|n| *n > 20), "turns: {run:?}");
    assert!(
        rest.iter().all(|n| *n < 5),
        "rests: {rest:?} (Dynamic, no animations, reduced motion, other page, hidden, closed)"
    );
    if !has_newer {
        eprintln!("NOT tested: this GTK has no setting for reduced motion");
    }
}
