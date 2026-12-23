//! GTK regression test: the status bar is calm (#89). A short request changes nothing but its result,
//! nothing in the bar moves, and a long one shows its progress long enough to be read. An error and
//! "Not saved yet" still show at once, and "Saved" never before it is true.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use adw::prelude::*;
use std::time::{Duration, Instant};

/// What the user sees of the bar.
#[derive(Debug, Clone, PartialEq)]
struct Bar {
    text: String,
    line: bool,
    /// Is the page or a button of the bar grey?
    grey: bool,
    /// Height of the bar, and where the message starts and ends.
    place: (i32, i32, i32),
}

fn bar(app: &App) -> Bar {
    let label = app.find::<gtk::Label>(|l| {
        l.accessible_role() == gtk::AccessibleRole::Status && l.ancestor(gtk::Grid::static_type()).is_some()
    });
    let label = label.expect("the message");
    let message = label.ancestor(gtk::Stack::static_type()).unwrap();
    let grid = message.parent().unwrap();
    let x = message.compute_bounds(&grid).unwrap().x() as i32;
    let grey = |b: &gtk::Button| b.label().is_some_and(|l| l == "Apply" || l == "Activate") && !b.is_sensitive();
    Bar {
        text: label.text().into(),
        // Is it drawn? The theme shows nothing at 0, and mapped is also one without a height.
        line: app
            .find::<gtk::ProgressBar>(|p| {
                p.has_css_class("osd") && p.fraction() > 0.0 && p.first_child().is_some_and(|t| t.height() > 0)
            })
            .is_some(),
        grey: app.find(grey).is_some() || app.find::<gtk::Scale>(|s| !s.is_sensitive()).is_some(),
        place: (grid.height(), x, message.width()),
    }
}

/// Runs the app and appends each change of the bar.
fn watch(app: &App, ms: u64, seen: &mut Vec<(Instant, Bar)>) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        pump(1);
        let now = bar(app);
        if seen.last().is_none_or(|s| s.1 != now) {
            seen.push((Instant::now(), now));
        }
    }
}

fn texts(seen: &[(Instant, Bar)]) -> Vec<&str> {
    seen.iter().map(|s| s.1.text.as_str()).collect()
}

fn assert_calm(seen: &[(Instant, Bar)]) {
    assert!(seen.iter().all(|s| !s.1.line && !s.1.grey), "a short request shows: {seen:?}");
    assert!(seen.iter().all(|s| s.1.place == seen[0].1.place), "something moved: {seen:?}");
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn short_requests_change_nothing_but_the_result() {
    let app = App::start(Some("Fighting"));
    let settings = gtk::Settings::default().unwrap();
    // Without a cross-fade there is one text at a time to count.
    settings.set_gtk_enable_animations(false);
    pump(300);
    let button = |label: &str| app.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == label));
    let rev = || app.controller().1["rev"].as_u64().unwrap();

    // Activating a profile: the bar has nothing to say about it.
    let mut seen = Vec::new();
    for _ in 0..6 {
        button("Activate").expect("Activate").emit_clicked();
        watch(&app, 500, &mut seen);
    }
    assert_calm(&seen);
    let first = &seen[0].1.text;
    assert!(first.is_empty() && seen.len() == 1, "{seen:?}");

    // Apply, pressed twice: two changes each time, and one write.
    app.open("Profile 1: GTA");
    app.section("vibration");
    let (mut seen, before) = (Vec::new(), rev());
    for i in 0..6 {
        app.find::<gtk::Scale>(|_| true).unwrap().set_value(f64::from(1 + i % 2 * 2));
        watch(&app, 100, &mut seen);
        let apply = button("Apply").expect("Apply");
        apply.emit_clicked();
        apply.emit_clicked();
        button("Revert").expect("Revert").emit_clicked(); // too late, that is no way to stop it
        watch(&app, 800, &mut seen);
    }
    assert_calm(&seen);
    let once = ["Unsaved changes in GTA: Vibration", "Saved to GTA."];
    assert_eq!(texts(&seen), once.repeat(6));
    assert_eq!(rev() - before, 6, "a second click wrote again");
    watch(&app, 3000, &mut seen);
    assert_eq!(seen.last().unwrap().1.text, "", "the note goes away");

    // Lighting: "Saved" once, after the commit, however many writes there were.
    let brightness = || {
        app.section("lighting");
        app.find::<gtk::Scale>(|s| s.adjustment().upper() == 255.0).expect("brightness")
    };
    let slider = brightness();
    let mut seen = Vec::new();
    let mut lied = false;
    for i in 0..25 {
        slider.set_value(f64::from(40 + i));
        watch(&app, 150, &mut seen);
        lied |= i > 0 && seen.last().unwrap().1.text != "Not saved yet";
    }
    assert!(!lied, "{seen:?}");
    let commits = || app.request(vec!["status".into()])["devices"][0]["mock_commits"].as_u64().unwrap();
    let before = commits();
    while seen.last().unwrap().1.text == "Not saved yet" && seen[0].0.elapsed() < Duration::from_secs(12) {
        watch(&app, 20, &mut seen);
    }
    assert_eq!(commits(), before + 1, "called saved without a commit");
    watch(&app, 4000, &mut seen);
    assert_calm(&seen);
    assert_eq!(texts(&seen), ["Not saved yet", "Saved to the controller.", ""]);

    // The same for a profile on this computer, whose file is written each time.
    app.back();
    app.open("Fighting");
    let slider = brightness();
    let mut seen = Vec::new();
    for i in 0..5 {
        slider.set_value(f64::from(40 + i));
        watch(&app, 900, &mut seen);
    }
    watch(&app, 1500, &mut seen);
    assert_calm(&seen);
    assert_eq!(texts(&seen), ["Not saved yet", "Saved to Fighting on this computer."]);

    // A failed write: at once, with both buttons, and until it is dealt with. Here with the cross-fades.
    settings.set_gtk_enable_animations(true);
    app.back();
    app.open("Profile 1: GTA");
    app.section("vibration");
    let slider = app.find::<gtk::Scale>(|_| true).unwrap();
    slider.set_value(if slider.value() > 2.0 { 1.0 } else { 4.0 });
    pump(300);
    app.request(vec!["mock".into(), "tear".into()]);
    button("Apply").unwrap().emit_clicked();
    let mut seen = Vec::new();
    watch(&app, 1000, &mut seen);
    assert!(seen.last().unwrap().1.text.starts_with("Not saved: "), "{seen:?}");
    watch(&app, 5000, &mut seen);
    assert!(app.shows("Not saved: ") && button("Apply").is_some() && button("Revert").is_some());
    app.click("Apply");
    assert!(app.shows("Saved to GTA.") && !app.shows("Not saved: "));

    // In the smallest window the whole state can still be read, next to the buttons and without them.
    let info = || {
        let l = app.find::<gtk::Label>(|l| {
            l.text().contains("Battery\u{a0}") && l.ancestor(gtk::Grid::static_type()).is_some()
        });
        l.expect("the state")
    };
    app.win.set_default_size(360, 600);
    pump(1000);
    assert_eq!(app.win.width(), 360);
    assert!(!info().layout().is_ellipsized(), "{}", info().text());
    let height = bar(&app).place.0;
    let slider = app.find::<gtk::Scale>(|_| true).unwrap();
    slider.set_value(if slider.value() > 2.0 { 1.0 } else { 4.0 });
    pump(300);
    assert!(button("Apply").is_some() && !info().layout().is_ellipsized());
    assert_eq!(bar(&app).place.0, height, "the buttons change the height");
    app.click("Revert");
    app.win.set_default_size(1200, 800);
    pump(1000);

    // Five steps of 120 ms: long enough to show, and then to be read.
    app.back();
    app.section("maintenance");
    settings.set_gtk_enable_animations(false);
    button("Reset\u{2026}").expect("Reset").emit_clicked();
    pump(300);
    let mut seen = Vec::new();
    let start = Instant::now();
    app.dialogs()[0].response("go");
    watch(&app, 3500, &mut seen);
    let time = |f: &dyn Fn(&Bar) -> bool| {
        let from = seen.iter().position(|s| f(&s.1)).expect("progress");
        let to = from + seen[from..].iter().position(|s| !f(&s.1)).expect("it ends");
        (seen[from].0 - start, seen[to].0 - seen[from].0)
    };
    for f in [&|b: &Bar| b.line, &|b: &Bar| b.text == "Resetting the controller\u{2026}"] as [&dyn Fn(&Bar) -> bool; 2]
    {
        let (after, shown) = time(f);
        assert!(after >= Duration::from_millis(450), "too early: {after:?}");
        assert!(shown >= Duration::from_millis(900), "too short: {shown:?}");
    }
}
