//! GTK regression test: after Apply the pages take over what was written instead of reading the
//! controller again, and still show what somebody else changed in the meantime.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo_proto::profile::Slot;
use eightbitdo4linux_app::{
    client, commands,
    device::{DeviceView, Target},
    model,
};
use serde_json::{Value, json};
use std::cell::Cell;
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

fn find_scale(w: &gtk::Widget) -> Option<gtk::Scale> {
    if let Some(s) = w.downcast_ref::<gtk::Scale>()
        && s.is_mapped()
    {
        return Some(s.clone());
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        if let Some(s) = find_scale(&w) {
            return Some(s);
        }
        c = w.next_sibling();
    }
    None
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn apply_adopts_its_own_write_and_notices_others() {
    let mut mock = Command::new(std::env::var("MOCK").expect("MOCK")).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    let state = client::request(&path, 1, &["status".into()], &mut |_| {}).unwrap();
    adw::init().unwrap();
    let app = adw::Application::builder().application_id("test.leave").build();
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
    view.ctl.start();
    let request = |args: commands::Args| client::request(&path, 1, &args, &mut |_| {}).unwrap();
    let stored = || serde_json::from_value::<Slot>(request(commands::profile_get(0))["profile"].clone()).unwrap();
    let rename = |name: &str| request(commands::settings_set(0, &model::name_patch(name)));
    let ctl = view.ctl.clone();
    let shown = || ctl.profile.borrow().clone().unwrap();
    let title = || ctl.known.list.borrow().as_ref().unwrap().slots[0].name.clone().unwrap();
    pump(2000);
    // How often the app went busy: a write is one time, reading again would be another.
    let (runs, was) = (Rc::new(Cell::new(0)), Cell::new(false));
    let (r, c) = (runs.clone(), Rc::downgrade(&ctl));
    ctl.chrome_listeners.borrow_mut().push(Box::new(move || {
        let busy = c.upgrade().is_some_and(|c| c.busy.get());
        r.set(r.get() + u32::from(busy && !was.replace(busy)));
        was.set(busy);
    }));
    let change = |section| {
        view.show(section);
        pump(400);
        let s = find_scale(win.upcast_ref()).expect("a slider");
        let v = s.value();
        s.set_value(if v > 2.0 { v - 1.0 } else { v + 1.0 });
        pump(100);
        (s, v)
    };

    // Own write: no reading, and the edits of another page stay.
    change("sticks");
    let before = stored();
    let (slider, old) = change("vibration");
    ctl.apply();
    pump(1500);
    assert_eq!(runs.get(), 1, "Apply only writes");
    assert_ne!(stored(), before, "written");
    assert_eq!(shown(), stored());
    let dirty = |key| ctl.edit_pages.borrow().iter().any(|p| p.key == key && p.dirty.get());
    assert_eq!((dirty("vibration"), dirty("sticks")), (false, true));
    // The written value is the stored one now.
    let new = slider.value();
    slider.set_value(old);
    pump(100);
    let moved = dirty("vibration");
    slider.set_value(new);
    pump(100);
    assert_eq!((moved, dirty("vibration")), (true, false), "unsaved after moving, after moving back");

    // Somebody renames the profile, and the app writes before any event tells it.
    rename("Other");
    change("vibration");
    ctl.apply();
    pump(1500);
    assert_eq!((title().as_str(), shown() == stored()), ("Other", true), "the rename shows");
    assert_eq!((dirty("vibration"), dirty("sticks")), (false, true));

    // An event that comes while there are unsaved edits is caught up with after Revert.
    rename("Third");
    let state = request(vec!["status".into()]);
    view.ctl.profiles_changed(Some(&state["devices"][0]["profiles"]));
    pump(500);
    assert_eq!((title().as_str(), dirty("sticks")), ("Other", true), "the edits are kept");
    view.show("sticks");
    ctl.revert();
    pump(1500);
    assert_eq!((title().as_str(), view.has_unsaved()), ("Third", false));

    // The command line changes other fields of two pages with unsaved edits. Applying one of them
    // must keep that, and the other page must know it too: also when its edit is put back.
    let tell = || {
        view.ctl.profiles_changed(Some(&request(vec!["status".into()])["devices"][0]["profiles"]));
        pump(300);
    };
    let (stick, old) = change("sticks");
    change("vibration");
    let before = stored();
    request(commands::settings_set(
        0,
        &json!({"rumble": {"right": 0.0}, "sticks": {"right_end": 99}, "special": {"features": 1}}),
    ));
    tell();
    let theirs = stored();
    assert_ne!((theirs.rumble.right, theirs.sticks.right_end), (before.rumble.right, before.sticks.right_end));
    ctl.apply();
    pump(2500);
    let after = stored();
    assert_ne!(after.rumble.left, before.rumble.left, "the edit is written");
    assert_eq!(after.rumble.right, theirs.rumble.right, "the change made elsewhere stays");
    assert_eq!((dirty("vibration"), dirty("sticks")), (false, true));
    stick.set_value(old);
    pump(200);
    assert!(!dirty("sticks"), "put back");
    change("sticks");
    ctl.apply();
    pump(1500);
    let last = stored();
    assert_ne!(last.sticks, theirs.sticks, "the edit is written");
    assert_eq!((last.sticks.right_end, last.special), (theirs.sticks.right_end, theirs.special));
    mock.kill().unwrap();
    mock.wait().unwrap();
}
