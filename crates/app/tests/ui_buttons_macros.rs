//! GTK test of the macros on the Buttons page: a macro is chosen like any other function, leaves its
//! old button at once, goes out with the mapping in one write and comes back with Revert. A macro
//! that lost its button is kept, also when the editor saves it.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{Button, Output, Slot};
use eightbitdo4linux_app::{
    art::View,
    client, commands,
    device::{DeviceView, Target},
    model,
};
use serde_json::{Value, json};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        gtk::glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn find<T: IsA<gtk::Widget>>(w: &gtk::Widget, ok: &dyn Fn(&T) -> bool) -> Option<T> {
    if let Some(t) = w.downcast_ref::<T>()
        && ok(t)
    {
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

fn shown(row: &adw::ComboRow) -> String {
    row.selected_item().and_downcast::<gtk::StringObject>().unwrap().string().into()
}

/// What follows the pointer over a widget.
fn motion(w: &impl IsA<gtk::Widget>) -> gtk::EventControllerMotion {
    let all = w.observe_controllers();
    (0..all.n_items()).find_map(|i| all.item(i).and_downcast()).expect("follows the pointer")
}

fn choose(row: &adw::ComboRow, text: &str) {
    let m = row.model().unwrap();
    let at = (0..m.n_items()).find(|i| m.item(*i).and_downcast::<gtk::StringObject>().unwrap().string() == text);
    row.set_selected(at.unwrap_or_else(|| panic!("{text:?} is not offered")));
    pump(200);
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_macro_is_chosen_like_a_function_and_kept_without_a_button() {
    let mut mock = Command::new(std::env::var("MOCK").expect("MOCK")).env("MOCK_STABLE", "1").spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    let req = |a: Vec<String>| client::request(&path, 1, &a, &mut |_| {}).unwrap();
    let stored = || -> (Slot, u64) {
        let v = req(commands::profile_get(0));
        (commands::parse_profile_get(&v).unwrap(), v["rev"].as_u64().unwrap())
    };
    let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    for (index, name, trigger) in [(0, "Jump", Output::P1), (1, "Run", Output::P2)] {
        let file = MacroFile { cycles: 1, interval_ms: 0, steps: vec![step] };
        req(commands::macro_upload(&MacroUpload { slot: 0, index, name: name.into(), trigger, file }));
    }
    let state = req(vec!["status".into()]);

    adw::init().unwrap();
    let app = adw::Application::builder().application_id("test.buttonsmacros").build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    let win = adw::ApplicationWindow::builder().application(&app).default_width(1200).default_height(800).build();
    let dev: client::Device = serde_json::from_value::<Value>(state)
        .and_then(|s| serde_json::from_value(s.get("devices").and_then(|d| d.get(0)).cloned().unwrap_or(json!({}))))
        .unwrap();
    let (known, open) = (Rc::default(), Rc::new(|_, _| {}));
    let view = DeviceView::new(&win, path.clone(), Some(&dev), false, Target::Slot(0), known, open);
    let nav = adw::NavigationView::new();
    nav.push(&view.nav_page);
    win.set_content(Some(&nav));
    win.present();
    let title = find::<gtk::Label>(win.upcast_ref(), &|l| l.has_css_class("title-1")).unwrap();
    assert_eq!(title.text(), "Profile 1", "the heading is not empty while (or if never) the profile is read");
    view.ctl.start();
    view.show("buttons");
    pump(2000);
    let row = |b| find::<adw::ComboRow>(win.upcast_ref(), &|r| r.title() == model::button_short(b)).unwrap();
    let (x, p1, share) = (row(Button::X), row(Button::P1), row(Button::Share));
    let (before, rev) = stored();
    let mapped = model::output_label(before.map.get(Button::P1));

    assert_eq!((shown(&p1).as_str(), p1.is_sensitive()), ("\"Jump\"", true));
    assert_eq!(share.model().unwrap().n_items() as usize, model::OUTPUT_CHOICES.len(), "Share starts no macro");

    // Pointing at the row marks the button on the drawing, and the other way round. A greyed-out row
    // would not be found under the pointer.
    let art = view.ctl.buttons_art.borrow().as_ref().unwrap().0.clone();
    let b = p1.compute_bounds(&win).unwrap();
    let under = win.pick(f64::from(b.x() + 20.0), f64::from(b.y() + b.height() / 2.0), gtk::PickFlags::DEFAULT);
    assert!(under.is_some_and(|w| w.is_ancestor(&p1)), "the row gets the pointer");
    motion(&p1).emit_by_name::<()>("enter", &[&20.0, &10.0]);
    assert_eq!(art.hovered(), Some(Button::P1));
    motion(&p1).emit_by_name::<()>("leave", &[]);
    assert_eq!(art.hovered(), None);
    // The drawing shows the back now, where P1 is.
    let (w, h) = (art.area.width(), art.area.height());
    let mut spots = (0..h).step_by(4).flat_map(|y| (0..w).step_by(4).map(move |x| (x, y)));
    let found = spots.any(|(x, y)| {
        motion(&art.area).emit_by_name::<()>("motion", &[&f64::from(x), &f64::from(y)]);
        art.hovered() == Some(Button::P1)
    });
    assert!(found && p1.has_css_class("button-hover") && !x.has_css_class("button-hover"));
    motion(&art.area).emit_by_name::<()>("leave", &[]);
    assert!(!p1.has_css_class("button-hover"));

    // With a button selected, the drawing goes back to it once the pointer has left the list, but
    // not on the way from row to row.
    art.select(Button::X);
    assert_eq!(art.view(), View::Front);
    let p2 = row(Button::P2);
    motion(&p1).emit_by_name::<()>("enter", &[&20.0, &10.0]);
    motion(&p1).emit_by_name::<()>("leave", &[]);
    pump(20);
    assert_eq!(art.view(), View::Back, "no flicker");
    motion(&p2).emit_by_name::<()>("enter", &[&20.0, &10.0]);
    pump(400);
    assert_eq!(art.view(), View::Back, "the pointer is on P2");
    motion(&p2).emit_by_name::<()>("leave", &[]);
    pump(400);
    assert!(art.view() == View::Front && x.has_css_class("button-selected"));
    art.deselect();

    // The macro leaves its button at once, and Revert gives it back.
    choose(&x, "\"Jump\"");
    assert_eq!((shown(&x), shown(&p1)), ("\"Jump\"".into(), mapped.clone()));
    assert!(view.has_unsaved());
    view.ctl.revert();
    pump(200);
    assert_eq!((shown(&p1).as_str(), view.has_unsaved()), ("\"Jump\"", false));
    // Choosing it back by hand is no change either.
    choose(&x, "\"Jump\"");
    choose(&p1, "\"Jump\"");
    assert!(!view.has_unsaved(), "everything is as stored");

    // Mapping and start button are one write: every write wears the controller's flash.
    choose(&x, "\"Jump\"");
    choose(&row(Button::Y), "B");
    view.ctl.apply();
    pump(2000);
    let (s, now) = stored();
    assert_eq!(now, rev + 1, "one write");
    assert_eq!((s.macros.records[0].key_map, s.map.get(Button::Y)), (Output::X, Output::B));
    assert!(!view.has_unsaved());

    // A function takes the macro off; it stays, can be edited, and is still offered.
    choose(&x, "A");
    view.ctl.apply();
    pump(2000);
    let kept = |s: &Slot| (s.macros.records[0].key_map, s.macros.records[0].max_steps, s.macros.total_cnt);
    assert_eq!(kept(&stored().0), (Output::Disabled, 1, 2));
    view.show("macros");
    pump(300);
    let tip = |t: &'static str| move |b: &gtk::Button| b.tooltip_text().is_some_and(|x| x == t);
    find::<gtk::Button>(win.upcast_ref(), &tip("Edit the macro")).unwrap().emit_clicked();
    pump(1500);
    let editor = || {
        let is = |w: &adw::Window| w.is_visible() && w.title().is_some_and(|t| t == "Edit macro");
        let mut all = gtk::Window::list_toplevels().into_iter();
        all.find(|w| w.downcast_ref().is_some_and(is)).expect("the editor")
    };
    let window = editor();
    assert_eq!(shown(&find(&window, &|r: &adw::ComboRow| r.title() == "Starts with").unwrap()), "No button");
    let save: gtk::Button = find(&window, &|b: &gtk::Button| b.label().is_some_and(|l| l == "Save")).unwrap();
    assert!(save.is_sensitive());
    save.emit_clicked();
    pump(4000);
    assert_eq!(kept(&stored().0), (Output::Disabled, 1, 2));
    choose(&p1, "\"Jump\"");
    // The orange dot of a macro button leads back to the factory function.
    find::<gtk::Button>(p1.upcast_ref(), &tip("Reset to factory setting")).unwrap().emit_clicked();
    pump(200);
    assert_eq!(shown(&p1), "Disabled");

    // Another program gives the button to another macro before Apply: it still starts one, the chosen one.
    view.show("buttons");
    choose(&x, "\"Jump\"");
    let mut other = stored().0;
    model::bind_macro(&mut other.macros, Button::X, Some(1));
    req(commands::settings_set(0, &model::buttons_patch(&other.map.outputs, &other.macros)));
    view.ctl.profiles_changed(Some(&req(vec!["status".into()])["devices"][0]["profiles"]));
    pump(300);
    view.ctl.apply();
    pump(2000);
    let m = stored().0.macros;
    assert_eq!((m.records[0].key_map, m.records[1].key_map), (Output::X, Output::Disabled));

    // A start button saved in the macro editor is a later choice than one not applied yet.
    choose(&p1, "\"Run\"");
    find::<gtk::Button>(x.upcast_ref(), &tip("Reset to factory setting")).unwrap().emit_clicked();
    choose(&row(Button::Y), "Y");
    view.show("macros");
    pump(300);
    find::<gtk::Button>(win.upcast_ref(), &tip("Edit the macro")).unwrap().emit_clicked();
    pump(1500);
    let editor = editor();
    choose(&find(&editor, &|r: &adw::ComboRow| r.title() == "Starts with").unwrap(), &model::output_label(Output::P1));
    find::<gtk::Button>(&editor, &|b| b.label().is_some_and(|l| l == "Save")).unwrap().emit_clicked();
    pump(4000);
    assert!(view.has_unsaved(), "the other edits are kept");
    assert_eq!((shown(&p1).as_str(), shown(&row(Button::Y)).as_str()), ("\"Jump\"", "Y"));
    view.show("buttons");
    view.ctl.apply();
    pump(2000);
    let s = stored().0;
    assert_eq!((s.macros.records[0].key_map, s.map.get(Button::Y)), (Output::P1, Output::Y));
    mock.kill().unwrap();
    mock.wait().unwrap();
}
