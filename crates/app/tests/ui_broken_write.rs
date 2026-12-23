//! GTK regression test: a Lighting write that reached the controller but whose answer was lost. Apply
//! reads the controller again and finds nothing to change; it must still save, or the colour is gone
//! after power-off.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo4linux_app::{
    client,
    device::{DeviceView, Target},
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
fn apply_after_a_broken_off_write_saves_it() {
    let mut mock = Command::new(std::env::var("MOCK").expect("MOCK")).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    let request = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        client::request(&path, 1, &args, &mut |_| {}).unwrap()
    };
    let device = || request(&["status"])["devices"][0].clone();
    adw::init().unwrap();
    let app = adw::Application::builder().application_id("test.leave").build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    let win = adw::ApplicationWindow::builder().application(&app).default_width(1200).default_height(800).build();
    let dev: client::Device = serde_json::from_value(device()).unwrap();
    let (known, open) = (Rc::default(), Rc::new(|_, _| {}));
    let view = DeviceView::new(&win, path.clone(), Some(&dev), false, Target::Slot(0), known, open);
    let nav = adw::NavigationView::new();
    nav.push(&view.nav_page);
    win.set_content(Some(&nav));
    win.present();
    view.ctl.start();
    view.show("lighting");
    pump(2000);
    // As the window does with every state event.
    let tell = || {
        let d = device();
        view.update(Some(&serde_json::from_value(d.clone()).unwrap()), false);
        view.ctl.profiles_changed(Some(&d["profiles"]));
    };

    request(&["mock", "tear"]);
    find_scale(win.upcast_ref()).expect("brightness").set_value(40.0);
    pump(1500);
    tell();
    pump(100);
    let before = device();
    let offered = view.ctl.can_edit_action();
    view.ctl.apply();
    pump(2500);
    let after = device();
    mock.kill().unwrap();
    mock.wait().unwrap();
    let state = |d: &Value| (d["mock_commits"].clone(), d["profiles"]["unsaved"].clone());
    assert_eq!((state(&before), offered), ((json!(0), json!(true)), true), "the test needs a broken-off write");
    assert_eq!(state(&after), (json!(1), json!(false)), "saved by Apply");
    assert!(!view.ctl.any_dirty() && !view.ctl.known.forgets());
}
