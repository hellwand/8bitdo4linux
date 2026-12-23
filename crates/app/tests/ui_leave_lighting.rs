//! GTK regression test: the Lighting page saves by itself, so switching the profile right after a
//! change must write that change to the old profile and move on, without a "Discard?" dialog. With
//! edits on another page too, the dialog waits for that write: the profile could not be read during it.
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

fn find_scale(w: &gtk::Widget, upper: Option<f64>) -> Option<gtk::Scale> {
    if let Some(s) = w.downcast_ref::<gtk::Scale>()
        && s.is_mapped()
        && upper.is_none_or(|u| s.adjustment().upper() == u)
    {
        return Some(s.clone());
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        if let Some(s) = find_scale(&w, upper) {
            return Some(s);
        }
        c = w.next_sibling();
    }
    None
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn switching_the_profile_saves_a_fresh_lighting_change() {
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
    let (before0, before1) = (get(0), get(1));

    let brightness = || find_scale(win.upcast_ref(), Some(255.0)).expect("brightness");
    brightness().set_value(40.0);
    pump(50);
    view.ctl.select_slot(1);
    let dialog = gtk::Window::list_toplevels().iter().any(|w| w.is::<adw::MessageDialog>());
    pump(3000);
    let after = (get(0) != before0, get(1) == before1, view.ctl.slot.get());

    view.show("vibration");
    pump(500);
    let motor = find_scale(win.upcast_ref(), None).expect("a motor slider");
    motor.set_value(if motor.value() > 2.0 { 1.0 } else { 5.0 });
    view.show("lighting");
    pump(500);
    brightness().set_value(90.0);
    let end = Instant::now() + Duration::from_secs(2);
    while !view.ctl.busy.get() && Instant::now() < end {
        pump(2);
    }
    assert!(view.ctl.busy.get(), "the test needs a running write");
    view.ctl.select_slot(0);
    let asked = || gtk::Window::list_toplevels().into_iter().find_map(|w| w.downcast::<adw::MessageDialog>().ok());
    let end = Instant::now() + Duration::from_secs(5);
    while asked().is_none() && Instant::now() < end {
        pump(2);
    }
    asked().expect("the other page's edits are asked about").response("discard");
    pump(3000);
    let level =
        |slot| eightbitdo4linux_app::model::Lighting::of(&serde_json::from_value(get(slot)).unwrap()).brightness();
    let shown = (view.ctl.slot.get(), brightness().value(), level(0), level(1));
    mock.kill().unwrap();
    mock.wait().unwrap();
    assert!(!dialog, "asked about a page that saves by itself");
    assert_eq!(after, (true, true, 1), "written to the old profile only, then switched");
    assert_eq!(shown, (0, 40.0, 40, 90), "the pages show the profile named in the header");
}
