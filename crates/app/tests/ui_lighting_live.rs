//! GTK regression test: the Lighting page saves by itself while you work on it. A save must not take
//! the focus or lock the page (that ended every drag), and a change made during a save must reach
//! the controller too. All of it wears the flash once, and the page says when it is saved.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo4linux_app::{client, commands, device::DeviceView};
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

fn has_text(w: &gtk::Widget, text: &str) -> bool {
    if w.downcast_ref::<gtk::Label>().is_some_and(|l| l.is_mapped() && l.text().contains(text)) {
        return true;
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        if has_text(&w, text) {
            return true;
        }
        c = w.next_sibling();
    }
    false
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
    // Counted by the app's own signal: two writes can follow each other within one pass of the loop.
    let (saves, was) = (Rc::new(Cell::new(0)), Cell::new(false));
    let (n, c) = (saves.clone(), Rc::downgrade(&view.ctl));
    view.ctl.chrome_listeners.borrow_mut().push(Box::new(move || {
        let busy = c.upgrade().is_some_and(|c| c.busy.get());
        n.set(n.get() + u32::from(busy && !was.replace(busy)));
        was.set(busy);
    }));
    let (mut changed, mut back, mut kept) = (false, false, true);
    // The window passes on every changed summary of the state, also those about the app's own saves.
    let summary = || {
        let s = client::request(&path, 1, &["status".into()], &mut |_| {}).unwrap();
        s["devices"][0]["profiles"].clone()
    };
    // As the window does with every state event.
    let tell = |view: &DeviceView| {
        let s = client::request(&path, 1, &["status".into()], &mut |_| {}).unwrap();
        view.update(&serde_json::from_value(s["devices"][0].clone()).unwrap(), false);
    };
    let commits = || {
        let s = client::request(&path, 1, &["status".into()], &mut |_| {}).unwrap();
        s["devices"][0]["mock_commits"].as_u64().unwrap()
    };
    let mut texts: Vec<&str> = Vec::new();
    let (mut seen, mut asked) = (summary(), Instant::now());
    scale.set_value(40.0);
    let end = Instant::now() + Duration::from_secs(6);
    while Instant::now() < end {
        pump(5);
        if asked.elapsed() > Duration::from_millis(150) {
            asked = Instant::now();
            let now = summary();
            if now != seen {
                tell(&view);
                view.profiles_changed(Some(&now));
                seen = now;
            }
        }
        if view.ctl.busy.get() && !changed {
            changed = true;
            scale.set_value(200.0); // while the first save runs
        }
        // Moved and put back: nothing to write, and no reason to read everything and lock the page.
        if !back && end - Instant::now() < Duration::from_secs(1) {
            back = true;
            scale.set_value(100.0);
            scale.set_value(200.0);
        }
        kept &= focused() && scale.is_sensitive();
        for t in ["not saved yet", "Saved to the controller."] {
            if texts.last() != Some(&t) && has_text(win.upcast_ref(), t) {
                texts.push(t);
            }
        }
    }
    let (commits, saves) = (commits(), saves.get());
    let stored = get(0);
    assert_ne!(seen["rev"], json!(1), "the test needs events about the saves");

    // The link changes before the commit, so quickly that the window never sees the controller gone:
    // the daemon starts over without a summary. That change is lost, not saved.
    scale.set_value(60.0);
    pump(1000);
    tell(&view);
    assert!(view.ctl.forgets() && !view.ctl.busy.get(), "the test needs a change that is not saved yet");
    let state = client::request(&path, 1, &["status".into()], &mut |_| {}).unwrap();
    let mut anew = state["devices"][0].clone();
    anew["profiles"] = Value::Null;
    view.update(&serde_json::from_value(anew).unwrap(), false);
    view.profiles_changed(None);
    pump(1500);
    let mut read = state["devices"][0].clone();
    read["profiles"]["unsaved"] = json!(false);
    view.update(&serde_json::from_value(read).unwrap(), false);
    pump(300);
    let says = |t| has_text(win.upcast_ref(), t);
    let (lost, saved) = (says("before the last changes were saved"), says("Saved to the controller."));
    mock.kill().unwrap();
    mock.wait().unwrap();
    assert!(lost && !saved, "a lost change is called saved: {lost} {saved}");
    assert!(kept, "the slider lost the focus or was locked");
    assert_eq!(saves, 2, "one write per change and no reading in between");
    assert_eq!(commits, 1, "one flash commit for both");
    assert_eq!(texts, ["not saved yet", "Saved to the controller."], "says honestly when it is saved");
    let shown = serde_json::from_value(stored.clone()).unwrap();
    assert_ne!(stored, before);
    assert_eq!(eightbitdo4linux_app::model::Lighting::of(&shown).brightness(), 200, "the later change arrived");
    assert!(!view.has_unsaved());
}
