//! GTK test of the picture on the Overview in X-input mode: it lights up what the active profile makes of the
//! pressed buttons and says which profile that is, and the daemon is asked for them only while the page is visible.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use eightbitdo_proto::profile::Button;
use eightbitdo4linux_app::{
    art::{Pressed, View},
    client, commands,
    device::{DeviceView, Target},
};
use serde_json::json;
use std::rc::Rc;

const CAPTION: &str = "what it acts as lights up";

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_overview_shows_pressed_buttons_only_while_it_is_visible() {
    let app = App::start_with(None, &[("MOCK_SECOND_DEVICE", "1")]);
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false); // a cross-fade shows two pages
    let mock = |args: &[&str]| app.request(["mock"].iter().chain(args).map(|a| (*a).to_owned()).collect());
    let watching = || mock(&["watching"]).as_u64().unwrap();
    let hold = |lt: f64, left: [f64; 2], buttons: &[&str]| {
        let e = json!({"event": "input", "device": "A", "connected": true, "left": left, "right": [0.0, 0.0],
            "lt": lt, "rt": 0.0, "buttons": buttons});
        mock(&["input", &e.to_string()]);
        pump(200);
    };
    hold(0.0, [0.0, 0.0], &[]);

    // The page exists from the start, but another one is shown.
    app.open("8BitDo Ultimate 2 Wireless"); // the first of the two
    assert!(app.shows("On the controller"));
    assert_eq!(watching(), 0, "asked while the page Profiles is shown");
    app.section("overview");
    assert_eq!(watching(), 1);
    assert!(app.shows(CAPTION) && app.shows("P1, P2, L4 and R4 show up as what they are mapped to"));
    assert!(!app.shows("editing"), "no profile is edited here");

    // Another program or the profile button switches: the text names the new one.
    for (slot, name) in [(Some(1), "Profile 2"), (None, "No profile is active"), (Some(0), "Profile 1: GTA")] {
        app.request(commands::profile_activate(slot, false));
        pump(1500);
        let caption = app.find::<gtk::Label>(|l| l.text().contains(CAPTION)).unwrap().text();
        assert!(caption.contains(name), "{slot:?}: {caption}");
    }

    // In a narrow window the list of pages covers the page.
    app.win.set_default_size(400, 800);
    pump(500);
    let split = app.find::<adw::NavigationSplitView>(|_| true).unwrap();
    assert!(split.is_collapsed());
    for (content, n) in [(false, 0), (true, 1)] {
        split.set_show_content(content);
        pump(500);
        assert_eq!((app.shows(CAPTION), watching()), (content, n), "narrow, page shown: {content}");
    }
    app.win.set_default_size(1200, 800);
    pump(500);

    // A page above it, another page, and the controller switched off.
    app.section("profiles");
    assert_eq!(watching(), 0, "another page");
    app.open("Profile 1: GTA");
    assert_eq!(watching(), 1, "the page Buttons has its own");
    app.back();
    assert_eq!(watching(), 0);
    app.section("overview");
    assert_eq!(watching(), 1);
    mock(&["unplug"]);
    pump(2500);
    assert!(app.shows("Switch on your controller"));
    assert_eq!(watching(), 0, "no controller");
    mock(&["plug"]);
    pump(2500);

    // What lights up, on a page of its own.
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    let state = app.request(vec!["status".into()]);
    let devices: Vec<client::Device> = serde_json::from_value(state["devices"].clone()).unwrap();
    let win = adw::ApplicationWindow::builder().default_width(1200).default_height(800).build();
    let open = |dev: &client::Device| {
        let v =
            DeviceView::new(&win, path.clone(), Some(dev), true, Target::Controller, Rc::default(), Rc::new(|_, _| {}));
        let nav = adw::NavigationView::new();
        nav.push(&v.nav_page);
        win.set_content(Some(&nav));
        win.present();
        v.ctl.start();
        v.show("overview");
        pump(1500);
        let art = v.ctl.arts.borrow()[0].clone();
        (v, art)
    };
    let none = Pressed::default();
    let (view, art) = open(&devices[0]);
    let toggle = |name: &str| {
        find_in::<gtk::ToggleButton>(win.upcast_ref(), |b| b.label().is_some_and(|l| l == name)).expect("the views")
    };
    assert_eq!((art.pressed(), watching()), (none.clone(), 1));
    hold(0.0, [0.0, -1.0], &["A", "Home"]);
    let p = art.pressed();
    assert_eq!((p.buttons, p.sticks), (vec![(Button::A, 1.0), (Button::Home, 1.0)], [Some([0.0, -1.0]), None]));

    // It turns to a trigger, which is only on the back, and back to A. The switch follows and still works.
    hold(0.4, [0.0, 0.0], &[]);
    assert_eq!((art.pressed().buttons, art.view()), (vec![(Button::Lt, 0.4)], View::Back));
    assert!(toggle("Back").is_active());
    hold(0.0, [0.0, 0.0], &["A"]);
    assert_eq!(art.view(), View::Front);
    toggle("Back").set_active(true);
    pump(200);
    assert_eq!(art.view(), View::Back, "a button that is still held does not undo the user's choice");

    // The controller is gone while A is held.
    mock(&["input", r#"{"event":"input","device":"A","connected":false}"#]);
    pump(200);
    assert_eq!(art.pressed(), none, "nothing stays lit");
    assert!(find_in::<gtk::Label>(win.upcast_ref(), |l| l.text() == "No live input from the controller.").is_some());
    hold(0.0, [0.0, 0.0], &["B"]);
    assert_eq!(art.pressed().buttons, [(Button::B, 1.0)], "it is back");

    view.show("profiles");
    pump(500);
    assert_eq!((art.pressed(), watching()), (none.clone(), 0), "another page");
    view.show("overview");
    pump(500);
    assert_eq!((art.pressed().buttons.len(), watching()), (1, 1));

    // The other controller: the held button is not one of its own.
    let (second, other) = open(&devices[1]);
    assert_eq!((other.pressed(), art.pressed(), watching()), (none.clone(), none.clone(), 0), "the second controller");
    second.ctl.close();

    let (_view, art) = open(&devices[0]);
    assert_eq!((art.pressed().buttons.len(), watching()), (1, 1));
    win.close();
    pump(500);
    assert_eq!((art.pressed(), watching()), (none, 0), "closed window");
}
