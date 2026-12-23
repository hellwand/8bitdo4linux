//! GTK test: while a macro is recorded, its steps appear in the list as they happen, behind the
//! selected step, and the list follows them.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo_proto::macros::{MAX_STEPS, MacroFile, MacroStep};
use eightbitdo4linux_app::client::Device;
use eightbitdo4linux_app::device::{DeviceView, Target};
use eightbitdo4linux_app::macro_editor::{self, Draft};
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

fn find<T: IsA<gtk::Widget>>(w: &gtk::Widget, want: &dyn Fn(&T) -> bool) -> Option<T> {
    if let Some(t) = w.downcast_ref::<T>()
        && want(t)
    {
        return Some(t.clone());
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        if let Some(t) = find(&w, want) {
            return Some(t);
        }
        c = w.next_sibling();
    }
    None
}

fn rows(list: &gtk::ListBox) -> Vec<adw::ActionRow> {
    (0..).map_while(|i| list.row_at_index(i)).map(|r| r.downcast().unwrap()).collect()
}

fn texts(rows: &[adw::ActionRow]) -> Vec<(String, String)> {
    rows.iter().map(|r| (r.title().to_string(), r.subtitle().unwrap_or_default().to_string())).collect()
}

fn number(row: &adw::ActionRow) -> String {
    find::<gtk::Label>(row.upcast_ref(), &|l| l.has_css_class("numeric")).unwrap().text().to_string()
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn shows_the_steps_while_recording() {
    let mut mock = Command::new(std::env::var("MOCK").expect("MOCK"))
        .env("MOCK_STABLE", "1")
        .env("MOCK_TAPS", "100")
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    adw::init().unwrap();
    let app = adw::Application::builder().application_id("test.macrorecord").build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    let main = adw::ApplicationWindow::builder().application(&app).default_width(1100).default_height(800).build();
    let dev: Device = serde_json::from_value(serde_json::json!({"id": "A1B2C3D4E5", "model": "ultimate2",
        "name": "Test", "connection": "dongle"}))
    .unwrap();
    let (known, open) = (Rc::default(), Rc::new(|_, _| {}));
    let view = DeviceView::new(&main, path, Some(&dev), false, Target::Slot(0), known, open);
    main.present();
    view.ctl.start();
    pump(1500);
    // Two steps are there, the first is selected: the recording goes between them.
    let old = |ms| MacroStep { ms, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    let file = MacroFile { cycles: 1, interval_ms: 0, steps: vec![old(11), old(22)] };
    let win = macro_editor::open(&view.ctl, Draft { index: None, name: "Test".into(), trigger: None, file }).unwrap();
    pump(500);
    let list =
        find::<gtk::ListBox>(win.upcast_ref(), &|l| l.has_css_class("boxed-list") && l.row_at_index(1).is_some())
            .expect("the steps");
    let record = find::<gtk::ToggleButton>(win.upcast_ref(), &|b| b.label().is_some_and(|l| l == "Record")).unwrap();
    let says = |t: &str| find::<gtk::Label>(win.upcast_ref(), &|l| l.is_mapped() && l.text().starts_with(t)).is_some();

    record.set_active(true);
    pump(500);
    assert!(says("Waiting: "), "nothing was pressed yet");
    assert_eq!(rows(&list).len(), 2);
    record.set_active(false);
    assert!(says("Nothing was recorded"));
    assert!(rows(&list).len() == 2 && rows(&list)[0].is_sensitive(), "back to editing");

    record.set_active(true);
    pump(500);
    pump(2500);
    assert!(says("Recording: "));
    let live = rows(&list);
    let n = live.len();
    assert!(n > 20, "only {n} rows while recording");
    let shown = texts(&live);
    assert_eq!((shown[0].1.as_str(), shown[n - 1].1.as_str()), ("11 ms", "22 ms"), "the old steps around it");
    assert_eq!((number(&live[1]), number(&live[n - 1])), ("2".into(), n.to_string()));
    // The newest step is in view, far below the first screen.
    let scroll = list.ancestor(gtk::ScrolledWindow::static_type()).unwrap();
    let y = live[n - 3].compute_bounds(&scroll).unwrap().y();
    assert!(scroll.height() > 0 && y > 0.0 && y < scroll.height() as f32, "row at {y} of {}", scroll.height());

    let stop = record.compute_bounds(&win).unwrap();
    assert!(stop.y() > 0.0 && stop.y() < 200.0, "Stop scrolled away with the list");

    // Another second adds rows and leaves the ones that are there alone.
    pump(1000);
    let later = rows(&list);
    assert!(later.len() > n);
    assert!(live[..n - 1] == later[..n - 1], "the rows were built again");

    let shown = texts(&rows(&list));
    record.set_active(false);
    let end = texts(&rows(&list));
    // The newest one was still running; the rest is what was shown.
    let over = shown.len() - 2;
    assert_eq!(end[..over], shown[..over]);
    assert_eq!(end.last().unwrap().1, "22 ms");

    // Recording to the limit: it stops by itself, and the window stays responsive on the way.
    record.set_active(true);
    let (start, mut slowest) = (Instant::now(), Duration::ZERO);
    while record.is_active() && start.elapsed() < Duration::from_secs(20) {
        let t = Instant::now();
        gtk::glib::MainContext::default().iteration(false);
        if record.is_active() {
            slowest = slowest.max(t.elapsed());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    mock.kill().unwrap();
    mock.wait().unwrap();
    assert!(!record.is_active(), "still recording with {} rows", rows(&list).len());
    assert_eq!(rows(&list).len(), MAX_STEPS);
    println!("slowest turn of the main loop: {slowest:?}");
    assert!(slowest < Duration::from_millis(100), "the window stood still for {slowest:?}");
}
