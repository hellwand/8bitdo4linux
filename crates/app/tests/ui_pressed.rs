//! GTK test of the pressed buttons on the drawing of the Buttons page: they light up while the page is
//! visible and only then the daemon is asked for them, nothing stays lit, and it is always the opened
//! controller that shows.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo_proto::profile::Button;
use eightbitdo4linux_app::{
    art::{Art, Pressed, View},
    client,
    device::{DeviceView, Target},
    library, model,
};
use serde_json::json;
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

fn shows(w: &gtk::Widget, text: &str) -> bool {
    if w.downcast_ref::<gtk::Label>().is_some_and(|l| l.is_mapped() && l.text().contains(text)) {
        return true;
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        if shows(&w, text) {
            return true;
        }
        c = w.next_sibling();
    }
    false
}

fn drawing(v: &DeviceView) -> (Art, Vec<gtk::ToggleButton>) {
    v.ctl.buttons_art.borrow().clone().unwrap()
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn pressed_buttons_light_up_while_the_page_is_visible() {
    let mut mock = Command::new(std::env::var("MOCK").expect("MOCK"))
        .envs([("MOCK_STABLE", "1"), ("MOCK_SECOND_DEVICE", "1")])
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    let req = |a: &[&str]| {
        let args: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        client::request(&path, 1, &args, &mut |_| {}).unwrap()
    };
    let hold = |lt: f64, left: [f64; 2], buttons: &[&str]| {
        let e = json!({"event": "input", "device": "A", "connected": true, "left": left, "right": [0.0, 0.0],
            "lt": lt, "rt": 0.0, "buttons": buttons});
        req(&["mock", "input", &e.to_string()]);
        pump(200);
    };
    let watching = || req(&["mock", "watching"]).as_u64().unwrap();
    let state = req(&["status"]);
    let devices: Vec<client::Device> = serde_json::from_value(state["devices"].clone()).unwrap();

    adw::init().unwrap();
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false); // a cross-fade shows two pages
    let app = adw::Application::builder().application_id("test.pressed").build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    let win = adw::ApplicationWindow::builder().application(&app).default_width(1200).default_height(800).build();
    let open = |dev: &client::Device, target| {
        let v = DeviceView::new(&win, path.clone(), Some(dev), true, target, Rc::default(), Rc::new(|_, _| {}));
        let nav = adw::NavigationView::new();
        nav.push(&v.nav_page);
        win.set_content(Some(&nav));
        win.present();
        v.ctl.start();
        v.show("buttons");
        pump(1500);
        v
    };

    let none = Pressed::default();
    hold(0.0, [0.0, 0.0], &[]);
    let view = open(&devices[0], Target::Slot(0));
    let (art, toggles) = drawing(&view);
    assert_eq!((art.pressed(), watching()), (none.clone(), 1));
    assert!(shows(win.upcast_ref(), "what it acts as lights up"), "the limit is explained");

    hold(0.0, [0.0, -1.0], &["A", "Home"]);
    let p = art.pressed();
    assert_eq!((p.buttons, p.sticks), (vec![(Button::A, 1.0), (Button::Home, 1.0)], [Some([0.0, -1.0]), None]));
    assert_eq!(art.view(), View::Front);

    // The triggers are only on the back. A button that is selected stays in view.
    hold(0.4, [0.0, 0.0], &[]);
    assert_eq!((art.pressed().buttons, art.view()), (vec![(Button::Lt, 0.4)], View::Back));
    assert!(toggles[1].is_active(), "the switch above the drawing follows");
    hold(0.0, [0.0, 0.0], &["A"]);
    assert_eq!(art.view(), View::Front);
    // A stick is never quite still: it must not take the user off the view that he chose.
    // Moved on purpose, it counts like a button.
    toggles[2].set_active(true);
    for (x, view) in [(0.04, View::Top), (0.055, View::Top), (0.3, View::Top), (1.0, View::Front)] {
        hold(0.0, [x, 0.0], &[]);
        assert_eq!((art.pressed().sticks[0].is_some(), art.view()), (x > 0.05, view), "stick at {x}");
    }
    hold(0.0, [0.0, 0.0], &[]);
    toggles[0].set_active(true);
    art.select(Button::X);
    hold(0.4, [0.0, 0.0], &[]);
    assert_eq!((art.pressed().buttons, art.view()), (vec![(Button::Lt, 0.4)], View::Front));
    art.deselect();

    // The line under the picture must not make its card wider than the picture is.
    let card = std::iter::successors(art.area.parent(), |w| w.parent()).find(|w| w.has_css_class("card")).unwrap();
    win.set_default_size(900, 800);
    pump(500);
    assert_eq!((win.width(), card.width()), (900, 400), "medium layout");
    win.set_default_size(1200, 800);
    pump(500);

    // The controller is gone while a button is held.
    req(&["mock", "input", r#"{"event":"input","device":"A","connected":false}"#]);
    pump(200);
    assert_eq!(art.pressed(), none, "nothing stays lit");
    assert!(shows(win.upcast_ref(), "No live input from the controller."));
    hold(0.0, [0.0, 0.0], &["B"]);
    assert_eq!(art.pressed().buttons, [(Button::B, 1.0)], "it is back");

    // Nothing is asked for a page that cannot be seen.
    view.show("macros");
    pump(500);
    assert_eq!((art.pressed(), watching()), (none.clone(), 0), "another page");
    view.show("buttons");
    pump(500);
    assert_eq!((art.pressed().buttons.len(), watching()), (1, 1));
    win.set_visible(false);
    pump(500);
    assert_eq!((art.pressed(), watching()), (none.clone(), 0), "hidden window");

    // The other controller: the held button is not one of its own.
    let second = open(&devices[1], Target::Slot(0));
    assert_eq!(drawing(&second).0.pressed(), none, "the second controller");

    // The controller never uses a profile that is only on this computer.
    library::save(&library::dir(), &model::default_slot(0), &Default::default(), "2026-12-01").unwrap();
    let entry = library::list(&library::dir()).0.remove(0);
    let file = open(&devices[0], Target::File(Box::new(entry)));
    assert_eq!((drawing(&file).0.pressed(), watching()), (none, 0), "a profile on this computer");
    assert!(!shows(win.upcast_ref(), "lights up"));

    // The daemon ends while a button is held.
    let view = open(&devices[0], Target::Slot(0));
    let lit = drawing(&view).0.pressed().buttons.len();
    mock.kill().unwrap();
    mock.wait().unwrap();
    pump(500);
    assert_eq!((lit, drawing(&view).0.pressed()), (1, Pressed::default()), "the daemon is gone");
}
