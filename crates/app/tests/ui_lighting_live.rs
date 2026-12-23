//! GTK regression test: the Lighting page saves by itself while you work on it. A save must not take
//! the focus or lock the page (that ended every drag), and a change made during a save must reach
//! the controller too.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo4linux_app::{client, commands, device::DeviceView};
use serde_json::{Value, json};
use std::process::Command;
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
        && s.adjustment().upper() == 255.0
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
fn saving_neither_takes_the_focus_nor_drops_later_changes() {
    let mut mock = Command::new(std::env::var("MOCK").expect("MOCK")).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    // Only the profile: the reply also carries the revision, which every write raises.
    let get = |slot| client::request(&path, 1, &commands::profile_get(slot), &mut |_| {}).unwrap()["profile"].clone();
    let state = client::request(&path, 1, &["status".into()], &mut |_| {}).unwrap();
    adw::init().unwrap();
    let app = adw::Application::builder().application_id("test.leave").build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    let win = adw::ApplicationWindow::builder().application(&app).default_width(1200).default_height(800).build();
    let dev: client::Device = serde_json::from_value::<Value>(state)
        .and_then(|s| serde_json::from_value(s.get("devices").and_then(|d| d.get(0)).cloned().unwrap_or(json!({}))))
        .unwrap();
    let view = DeviceView::new(&win, path.clone(), &dev, false);
    let nav = adw::NavigationView::new();
    nav.push(&view.nav_page);
    win.set_content(Some(&nav));
    win.present();
    view.show("lighting");
    pump(2000);
    let before = get(0);

    let scale = find_scale(win.upcast_ref()).expect("brightness");
    scale.grab_focus();
    let focused = || gtk::prelude::GtkWindowExt::focus(&win).is_some_and(|f| f == *scale.upcast_ref::<gtk::Widget>());
    assert!(focused(), "the test needs the focus on the slider");
    let (mut saves, mut was_busy, mut kept) = (0, false, true);
    // The window passes on every changed summary of the state, also those about the app's own saves.
    let summary = || {
        let s = client::request(&path, 1, &["status".into()], &mut |_| {}).unwrap();
        s["devices"][0]["profiles"].clone()
    };
    let (mut seen, mut asked) = (summary(), Instant::now());
    scale.set_value(40.0);
    let end = Instant::now() + Duration::from_secs(6);
    while Instant::now() < end {
        pump(5);
        if asked.elapsed() > Duration::from_millis(150) {
            asked = Instant::now();
            let now = summary();
            if now != seen {
                view.profiles_changed(Some(&now));
                seen = now;
            }
        }
        let busy = view.ctl.busy.get();
        if busy && !was_busy {
            saves += 1;
            if saves == 1 {
                scale.set_value(200.0); // while the first save runs
            }
        }
        was_busy = busy;
        kept &= focused() && scale.is_sensitive();
    }
    let stored = get(0);
    assert_ne!(seen["rev"], json!(1), "the test needs events about the saves");
    mock.kill().unwrap();
    mock.wait().unwrap();
    assert!(kept, "the slider lost the focus or was locked");
    assert_eq!(saves, 2, "one save per change and no reading in between");
    let shown = serde_json::from_value(stored.clone()).unwrap();
    assert_ne!(stored, before);
    assert_eq!(eightbitdo4linux_app::model::Lighting::of(&shown).brightness(), 200, "the later change arrived");
    assert!(!view.has_unsaved());
}
