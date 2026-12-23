//! GTK regression test: on the Vibration page LT and RT of the controller, and the buttons of the page,
//! run the motors at the level of the sliders for as long as they are held, and nothing is
//! written for that. Motors that keep running, or run behind another page, would be a nuisance.
//!
//! Needs a display that gives the window the focus (`weston --backend=headless --fake-seat`) and the
//! mock daemon; otherwise run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo4linux_app::{
    client, commands,
    device::{DeviceView, Target},
    library, model,
};
use serde_json::{Value, json};
use std::process::{Child, Command};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Ends the mock daemon also when the test fails.
struct Mock(Child);

impl Drop for Mock {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        gtk::glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn widgets<T: IsA<gtk::Widget>>(w: &gtk::Widget, out: &mut Vec<T>) {
    if let Some(t) = w.downcast_ref::<T>()
        && w.is_mapped()
    {
        out.push(t.clone());
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        widgets(&w, out);
        c = w.next_sibling();
    }
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn motors_run_only_while_held_and_in_front() {
    let _mock = Mock(Command::new(std::env::var("MOCK").expect("MOCK")).spawn().unwrap());
    std::thread::sleep(Duration::from_secs(1));
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    let ask = |a: &[&str]| {
        let args: Vec<String> = a.iter().map(|s| (*s).to_owned()).collect();
        client::request(&path, 1, &args, &mut |_| {}).unwrap()
    };
    let hold = |lt: f64, rt: f64, keys: &[&str]| {
        let ev = json!({"event": "input", "device": "A1B2C3D4E5", "connected": true, "left": [0.0, 0.0],
            "right": [0.0, 0.0], "lt": lt, "rt": rt, "buttons": keys, "ms": 1});
        ask(&["mock", "input", &ev.to_string()]);
    };
    let full = || ask(&["mock", "rumble"])["full"].as_array().unwrap().last().cloned().unwrap();
    let holds = || serde_json::from_value::<Vec<[u8; 2]>>(ask(&["mock", "rumble"])["holds"].clone()).unwrap();
    hold(0.0, 0.0, &[]);
    // Saved: left 2 of 5, right 5 of 5, triggers not swapped.
    let patch = json!({"rumble": {"marker": 0x2020_0911, "left": 0.4, "right": 1.0}, "special": {"features": 0}});
    client::request(&path, 1, &commands::settings_set(0, &patch), &mut |_| {}).unwrap();

    adw::init().unwrap();
    let app = adw::Application::builder().application_id("test.vibration").build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    let win = adw::ApplicationWindow::builder().application(&app).default_width(1200).default_height(800).build();
    let dev: client::Device = serde_json::from_value(ask(&["status"])["devices"][0].clone()).unwrap();
    let (known, open) = (Rc::default(), Rc::new(|_, _| {}));
    let view = DeviceView::new(&win, path.clone(), Some(&dev), false, Target::Slot(0), known, open);
    let nav = adw::NavigationView::new();
    nav.push(&view.nav_page);
    win.set_content(Some(&nav));
    win.present();
    view.ctl.start();
    view.show("vibration");
    pump(2000);
    assert!(win.is_active(), "the test needs the focus");
    let stored: Value = ask(&["profile", "get", "all"]);
    let running = || {
        let mut l = Vec::<gtk::Label>::new();
        widgets(win.upcast_ref(), &mut l);
        l.iter().filter(|l| l.text() == "Running").count()
    };
    let mut scales = Vec::<gtk::Scale>::new();
    widgets(win.upcast_ref(), &mut scales);
    let [left, right] = scales.as_slice() else { panic!("two sliders") };
    assert_eq!((left.value(), right.value()), (2.0, 5.0));
    assert_eq!((holds().len(), running()), (0, 0), "nothing runs by itself");

    // LT: only the left motor, level 2 as saved, repeated but without a pile of requests.
    hold(1.0, 0.0, &[]);
    pump(1500);
    let h = holds();
    assert!(h.iter().all(|x| *x == [255, 0]), "{h:?}");
    assert!((4..=8).contains(&h.len()), "one request every 250 ms: {}", h.len());
    assert_eq!(running(), 1);
    // Moved while held, not saved: level 1 is half of the saved level 2.
    left.set_value(1.0);
    pump(300);
    assert_eq!(holds().last(), Some(&[128, 0]));
    left.set_value(0.0);
    pump(300);
    assert_eq!((holds().last(), running()), (Some(&[0, 0]), 0), "level 0 is no motion");
    // Above the saved level: the daemon has to lift it for as long as this runs, and only then.
    assert_eq!(full(), json!(false));
    left.set_value(4.0);
    pump(300);
    assert_eq!((holds().last(), full(), running()), (Some(&[204, 0]), json!(true), 1));
    left.set_value(2.0);
    pump(300);
    assert_eq!((holds().last(), full()), (Some(&[255, 0]), json!(false)));
    hold(1.0, 1.0, &[]);
    pump(300);
    assert_eq!((holds().last(), running()), (Some(&[255, 255]), 3));
    hold(0.0, 0.0, &[]);
    pump(300);
    let n = holds().len();
    assert_eq!((holds().last(), running()), (Some(&[0, 0]), 0), "stopped on release");
    pump(600);
    assert_eq!(holds().len(), n, "and silent afterwards");

    // A does nothing here: it is remapped too easily, and LT with RT already runs both motors.
    hold(0.0, 0.0, &["A"]);
    pump(400);
    assert_eq!((holds().len(), running()), (n, 0), "A runs no motor");
    hold(0.0, 0.0, &[]);

    // The page's own buttons.
    let mut buttons = Vec::<gtk::Button>::new();
    widgets(win.upcast_ref(), &mut buttons);
    buttons.retain(|b| b.label().as_deref() == Some("Hold"));
    assert_eq!(buttons.len(), 3);
    for (b, want) in buttons.iter().zip([[255, 0], [0, 255], [255, 255]]) {
        b.set_state_flags(gtk::StateFlags::ACTIVE, false);
        pump(300);
        assert_eq!(holds().last(), Some(&want));
        b.unset_state_flags(gtk::StateFlags::ACTIVE);
        pump(200);
        assert_eq!(holds().last(), Some(&[0, 0]));
    }

    // Another page, another window (calibration, macro editor), a running request: nothing runs.
    let stopped = |why: &str| {
        pump(500);
        let n = holds().len();
        pump(500);
        assert_eq!((holds().last(), holds().len()), (Some(&[0, 0]), n), "{why}");
    };
    let runs = || {
        pump(600);
        assert_eq!(holds().last(), Some(&[0, 255]), "back in front: runs again");
    };
    hold(0.0, 1.0, &[]);
    runs();
    view.show("motion");
    stopped("another page");
    view.show("vibration");
    runs();
    let dialog = gtk::Window::builder().transient_for(&win).modal(true).build();
    dialog.present();
    stopped("another window in front");
    dialog.close();
    runs();
    view.ctl.set_busy(true, "Writing");
    stopped("a write");
    view.ctl.set_busy(false, "");
    runs();
    // The page closes while a motor runs: nobody is left to stop it afterwards.
    view.ctl.close();
    pump(200);
    assert_eq!(holds().last(), Some(&[0, 0]), "stopped by closing the page");

    // A profile on this computer: its own levels, also above what the active profile has saved.
    let mut p = model::default_slot(0);
    (p.rumble.left, p.rumble.right) = (1.0, 0.2);
    let path_of_p = library::save(&library::dir(), &p, &Default::default(), "2026-12-01").unwrap();
    let entry = library::list(&library::dir()).0.into_iter().find(|e| e.path == path_of_p).unwrap();
    let file = Target::File(Box::new(entry));
    let open = Rc::new(|_, _| {});
    let view = DeviceView::new(&win, path.clone(), Some(&dev), false, file, view.ctl.known.clone(), open);
    win.set_content(Some(&view.nav_page));
    view.ctl.start();
    view.show("vibration");
    hold(1.0, 1.0, &[]);
    pump(1000);
    assert_eq!((holds().last(), full()), (Some(&[255, 51]), json!(true)), "level 5 of a saved 2, level 1");
    let mut l = Vec::<gtk::Label>::new();
    widgets(win.upcast_ref(), &mut l);
    assert!(l.iter().any(|l| l.text().contains("Nothing is saved on the controller")));
    let now: Value = ask(&["profile", "get", "all"]);
    // The controller goes away while a motor runs.
    ask(&["mock", "input", r#"{"event": "input", "device": "A1B2C3D4E5", "connected": false}"#]);
    stopped("no controller");
    assert_eq!(now, stored, "a test writes nothing");
}
