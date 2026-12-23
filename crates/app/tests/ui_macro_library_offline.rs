//! GTK test: the macros on this computer, and those of a profile on it, need no controller.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use eightbitdo4linux_app::library;

fn names() -> Vec<String> {
    library::macros(&library::macro_dir()).0.into_iter().map(|m| m.name).collect()
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn macros_are_made_and_used_without_a_controller() {
    let app = App::start_with(Some("Fighting"), &[("MOCK_NO_DEVICES", "1")]);
    let press = |w: &gtk::Widget, label: &str| {
        find_in::<gtk::Button>(w, |b| b.label().is_some_and(|l| l == label)).expect(label).emit_clicked();
        pump(500);
    };
    let make = |button: &str, name: &str| {
        app.click(button);
        let editor = app.editor();
        find_in::<adw::EntryRow>(&editor, |e| e.title() == "Name").unwrap().set_text(name);
        press(&editor, "Add step");
        let button = find_in::<adw::ComboRow>(&editor, |r| r.title() == "Starts with").is_some();
        press(&editor, "Save");
        button
    };
    app.click("Profiles and macros");
    assert!(!make("New\u{2026}", "Jump"), "the start button belongs to a profile");
    assert_eq!(names(), ["Jump"]);
    assert!(app.shows("1 step"));

    let edit = |b: &gtk::Button| b.tooltip_text().is_some_and(|t| t == "Edit the macro on this computer");
    app.find::<gtk::Button>(edit).unwrap().emit_clicked();
    pump(300);
    press(&app.editor(), "Add step");
    find_in::<adw::EntryRow>(&app.editor(), |e| e.title() == "Name").unwrap().set_text("High jump");
    press(&app.editor(), "Save");
    let all = library::macros(&library::macro_dir()).0;
    assert_eq!((all.len(), all[0].name.as_str(), all[0].file.steps.len()), (1, "High jump", 2));

    app.open("Fighting");
    app.section("macros");
    assert!(make("Create\u{2026}", "Run"));
    app.more("Run", 0, 0);
    assert_eq!(names(), ["High jump", "Run"]);
    app.more("Run", 1, 0);
    app.answer("go");
    let e = library::list(&library::dir()).0.remove(0);
    assert!(e.slot.macros.used().is_empty() && e.steps.iter().all(Vec::is_empty));
}
