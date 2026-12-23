//! GTK test of the fields for text and numbers (#87): a click elsewhere or Enter takes the value and
//! leaves the field, Escape brings the old value back, and a window with such a field stays open.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};
use gtk::gdk::Key;

/// The controller of a kind that watches the window.
fn watcher<T: IsA<gtk::EventController> + IsA<gtk::glib::Object>>(win: &gtk::Window) -> T {
    let all = win.observe_controllers();
    let mine = |c: &gtk::EventController| c.name().is_some_and(|n| n == "leave-field");
    let mut all = (0..all.n_items()).filter_map(|i| all.item(i).and_downcast::<gtk::EventController>()).filter(mine);
    all.find_map(|c| c.downcast::<T>().ok()).expect("the window is watched")
}

fn press(win: &gtk::Window, key: Key) -> bool {
    let args: [&dyn ToValue; 3] =
        [&gtk::glib::translate::IntoGlib::into_glib(key), &0u32, &gtk::gdk::ModifierType::empty()];
    let stopped = watcher::<gtk::EventControllerKey>(win).emit_by_name::<bool>("key-pressed", &args);
    pump(100);
    stopped
}

/// A click on a widget, `x` from its left edge and in the middle of its height.
fn click(win: &gtk::Window, on: &impl IsA<gtk::Widget>, x: f32) {
    let b = on.compute_bounds(win).unwrap();
    let (x, y) = (f64::from(b.x() + x), f64::from(b.y() + b.height() / 2.0));
    watcher::<gtk::GestureClick>(win).emit_by_name::<()>("pressed", &[&1i32, &x, &y]);
    pump(100);
}

fn find<T: IsA<gtk::Widget>>(w: &gtk::Widget, ok: &dyn Fn(&T) -> bool) -> Option<T> {
    if let Some(t) = w.downcast_ref::<T>().filter(|t| ok(t)) {
        return Some(t.clone());
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        if let Some(t) = find(&w, ok) {
            return Some(t);
        }
        c = w.next_sibling();
    }
    None
}

/// Puts the cursor into the field of a row and types `new` over what is there.
fn typed(row: &impl IsA<gtk::Widget>, new: &str) -> gtk::Text {
    let t: gtk::Text = find(row.upcast_ref(), &|_| true).unwrap();
    assert!(t.grab_focus());
    pump(100);
    t.set_text(new);
    t
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_field_is_left_with_a_click_enter_or_escape() {
    let app = App::start(None);
    app.open("Profile 1: GTA");
    app.section("macros");
    app.click("Create\u{2026}");
    let top = |title: &str| {
        let mut all = gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok());
        all.find(|w| w.is_visible() && w.title().is_some_and(|t| t == title))
    };
    let win = top("New macro").expect("the editor");
    find::<gtk::Button>(win.upcast_ref(), &|b| b.label().is_some_and(|l| l == "Add step")).unwrap().emit_clicked();
    pump(300);
    let row = |t: &'static str| find::<adw::SpinRow>(win.upcast_ref(), &|r| r.title() == t).unwrap();
    let (length, repeat) = (row("Length"), row("Repeat"));
    let name: adw::EntryRow = find(win.upcast_ref(), &|r: &adw::EntryRow| r.title() == "Name").unwrap();
    let focus = || GtkWindowExt::focus(&win);
    let title = find::<gtk::Label>(win.upcast_ref(), &|l| l.text() == "Selected step").unwrap();

    typed(&length, "250");
    assert_ne!(length.value(), 250.0, "not taken while typing");
    click(&win, &length, 20.0);
    assert!(focus().is_some_and(|f| f.is::<gtk::Text>()), "its own row does not leave it");
    click(&win, &title, 5.0);
    assert_eq!((length.value(), focus()), (250.0, None));

    typed(&repeat, "7");
    assert!(press(&win, Key::Return));
    assert_eq!((repeat.value(), focus()), (7.0, None));
    // Tab goes on from there.
    assert!(!press(&win, Key::Tab));
    assert!(focus().is_some_and(|f| f.is_ancestor(&repeat)));

    typed(&repeat, "9");
    assert!(press(&win, Key::Escape));
    assert_eq!((repeat.value(), focus()), (7.0, None));
    typed(&name, "Jump");
    press(&win, Key::Return);
    typed(&name, "Something else");
    press(&win, Key::Escape);
    assert_eq!((name.text().as_str(), focus()), ("Jump", None));
    assert!(win.is_visible(), "Escape in a field does not close the editor");
    assert!(!press(&win, Key::Escape), "without a field the key is not ours");
    win.destroy();

    // The dialog with one field: Enter and Escape answer it, as before.
    app.back();
    let more = app.find::<gtk::MenuButton>(|b| b.tooltip_text().is_some_and(|t| t == "More")).expect("a menu");
    more.popup();
    pump(300);
    more.activate_action("menu.a0-0", None).unwrap();
    pump(300);
    let d = app.dialogs().pop().expect("the rename dialog");
    let entry = find::<gtk::Entry>(d.upcast_ref(), &|_| true).unwrap();
    typed(&entry, "Other");
    assert!(!press(d.upcast_ref(), Key::Return) && !press(d.upcast_ref(), Key::Escape));
    assert_eq!(entry.text(), "Other");
}
