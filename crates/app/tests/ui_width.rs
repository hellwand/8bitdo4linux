//! GTK test: no page is cut off at the right, whatever the width of the window. The pages scroll only
//! up and down, so what does not fit into the width could not be reached.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo4linux_app::{
    client,
    device::{DeviceView, Target},
};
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

/// Where the visible group with this title is in the window.
fn place(win: &gtk::Widget, title: &str) -> (f32, f32) {
    fn find(w: &gtk::Widget, title: &str) -> Option<gtk::Widget> {
        if w.is_mapped() && w.downcast_ref::<adw::PreferencesGroup>().is_some_and(|g| g.title() == title) {
            return Some(w.clone());
        }
        let mut c = w.first_child();
        while let Some(w) = c {
            if let Some(g) = find(&w, title) {
                return Some(g);
            }
            c = w.next_sibling();
        }
        None
    }
    let b = find(win, title).unwrap_or_else(|| panic!("no group {title}")).compute_bounds(win).unwrap();
    (b.x(), b.y())
}

/// By how much the content of the visible pages needs more width than they have. `adw::BreakpointBin` cuts
/// off what is too wide and gives only a warning.
fn overflow(w: &gtk::Widget) -> i32 {
    let mut most = 0;
    if let Some(b) = w.downcast_ref::<adw::BreakpointBin>().filter(|b| b.is_mapped()) {
        most = b.child().unwrap().measure(gtk::Orientation::Horizontal, -1).0 - b.width();
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        most = most.max(overflow(&w));
        c = w.next_sibling();
    }
    most
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn no_page_is_cut_off_at_any_width() {
    let mut mock = Command::new(std::env::var("MOCK").expect("MOCK")).env("MOCK_STABLE", "1").spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    // With everything that a page can have.
    for args in ["mock firmware older switch-off home-led rings", "settings rings set comet", "settings led hotwheel"] {
        let args: Vec<_> = args.split(' ').map(str::to_owned).collect();
        client::request(&path, 1, &args, &mut |_| {}).unwrap();
    }
    let state = client::request(&path, 1, &["status".to_owned()], &mut |_| {}).unwrap();
    let devices: Vec<client::Device> = serde_json::from_value(state["devices"].clone()).unwrap();

    adw::init().unwrap();
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    let app = adw::Application::builder().application_id("test.width").build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    let win = adw::ApplicationWindow::builder().application(&app).default_width(1200).default_height(800).build();
    let mut cut = Vec::new();
    for (target, pages) in [
        (Target::Slot(0), &["buttons", "sticks", "vibration", "macros", "lighting", "motion"][..]),
        (Target::Controller, &["profiles", "overview", "firmware", "maintenance"][..]),
    ] {
        let view =
            DeviceView::new(&win, path.clone(), Some(&devices[0]), true, target, Rc::default(), Rc::new(|_, _| {}));
        let nav = adw::NavigationView::new();
        nav.push(&view.nav_page);
        win.set_content(Some(&nav));
        win.present();
        view.ctl.start();
        pump(1500);
        for page in pages {
            view.show(page);
            pump(if *page == "lighting" { 3000 } else { 0 }); // which extra functions there are
            for width in (360..=1400).step_by(20) {
                win.set_default_size(width, 800);
                pump(60);
                let by = overflow(win.upcast_ref());
                if by > 0 {
                    cut.push(format!("{page} at {width}: {by} px"));
                }
            }
            // The Home LED is for the whole controller, like the effect: below it, so that the page stays short. In a
            // narrow window it must not come between the effect and its settings.
            if *page == "lighting" {
                for (width, beside) in [(1400, true), (400, false), (1400, true)] {
                    win.set_default_size(width, 800);
                    pump(300);
                    let [effect, colors, home] =
                        ["Whole controller", "Colors", "Home LED"].map(|t| place(win.upcast_ref(), t));
                    assert_eq!((home.0 == effect.0, home.0 < colors.0), (true, beside), "at {width}");
                    assert!(home.1 > effect.1 && (beside || home.1 > colors.1), "at {width}");
                }
            }
        }
    }
    let _ = mock.kill();
    let _ = mock.wait();
    assert!(cut.is_empty(), "cut off: {cut:#?}");
}
