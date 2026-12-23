//! GTK test of the macros on this computer: they are kept from a profile, added to one on its Macros and
//! Buttons pages, and go with a profile between the controller and the computer. A profile whose macros
//! did not all reach the controller says so.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{Button, Output};
use eightbitdo4linux_app::{commands, library, model};

fn file(ms: u16) -> MacroFile {
    let step = MacroStep { ms, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    MacroFile { cycles: 1, interval_ms: 0, steps: vec![step; 3] }
}

/// The names in the library.
fn kept() -> Vec<String> {
    library::macros(&library::macro_dir()).0.into_iter().map(|m| m.name).collect()
}

fn fighting() -> library::Entry {
    library::list(&library::dir()).0.into_iter().find(|e| e.name() == "Fighting").unwrap()
}

/// Name, start button and length of each macro in a slot, as the controller plays it.
fn macros(app: &App, slot: usize) -> Vec<(String, Output, u16)> {
    let s = app.stored(slot);
    let all = s.macros.used().into_iter();
    all.map(|(i, r)| {
        let steps = commands::parse_macro_steps(&app.request(commands::macro_read(slot, i))).unwrap();
        (r.name.text().unwrap(), r.key_map, steps[0].ms)
    })
    .collect()
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn macros_go_between_the_computer_and_profiles() {
    let app = App::start(Some("Fighting"));
    for (name, ms) in [("Combo", 10), ("Dash", 20), ("Extra", 30), ("Four", 40)] {
        library::save_macro(&library::macro_dir(), name, &file(ms)).unwrap();
    }
    let jump = MacroUpload { slot: 0, index: 0, name: "Jump".into(), trigger: Output::P1, file: file(50) };
    app.request(commands::macro_upload(&jump));
    pump(2000);

    // Kept from the profile, with its steps; once, however often.
    app.open("Profile 1: GTA");
    app.section("macros");
    app.more("Jump", 0, 0);
    app.more("Jump", 0, 0);
    assert_eq!(kept(), ["Combo", "Dash", "Extra", "Four", "Jump"]);
    assert_eq!(library::macros(&library::macro_dir()).0[4].file, file(50));

    // The Buttons page offers those that the profile does not have yet.
    app.section("buttons");
    let (x, p1, p2) = (model::button_short(Button::X), model::button_short(Button::P1), "P2 (left paddle)");
    let (row, all) = app.choices(x);
    let tail = &all[model::OUTPUT_CHOICES.len()..];
    assert_eq!(
        tail,
        ["Macros", "\"Jump\"", "Macros on this computer", "\"Combo\"", "\"Dash\"", "\"Extra\"", "\"Four\""]
    );
    row.set_selected(model::OUTPUT_CHOICES.len() as u32 + 2);
    pump(200);
    assert_eq!(app.chosen(x), "X", "a heading cannot be chosen");
    app.choose(x, "\"Combo\"");
    app.choose(p1, "\"Dash\"");
    assert_eq!((app.chosen(x).as_str(), app.chosen(p1).as_str()), ("\"Combo\"", "\"Dash\""));
    app.choose(p2, "\"Dash\"");
    assert_eq!(app.chosen(p1), model::output_label(app.stored(0).map.get(Button::P1)), "it has one start button");
    app.choose("Y", "\"Extra\"");
    app.choose("B", "\"Four\"");
    assert!(app.says("This profile already has four macros."));
    assert_eq!(app.chosen("B"), "B");
    app.choose("Y", "Y");
    assert_eq!(macros(&app, 0).len(), 1, "nothing before Apply");
    app.click("Apply");
    pump(3000);
    let now = [("Jump", Output::Disabled, 50), ("Combo", Output::X, 10), ("Dash", Output::P2, 20)];
    assert_eq!(macros(&app, 0), now.map(|(n, o, ms)| (n.to_owned(), o, ms)));
    assert_eq!((app.chosen(x).as_str(), app.chosen(p2).as_str()), ("\"Combo\"", "\"Dash\""));
    assert!(app.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == "Apply")).is_none(), "all is saved");
    app.choose("Y", "\"Extra\"");
    app.click("Revert");
    assert_eq!(app.chosen("Y"), "Y");

    // Copying a macro breaks off: it is still chosen, and the next Apply writes it in its old place.
    app.choose("Y", "\"Extra\"");
    app.request(["mock", "break", "0"].map(str::to_owned).to_vec());
    app.click("Apply");
    pump(1500);
    assert_eq!(app.stored(0).macros.incomplete().len(), 1);
    app.close_message();
    assert_eq!(app.chosen("Y"), "\"Extra\"");
    app.click("Apply");
    pump(4000);
    assert_eq!(macros(&app, 0)[3], ("Extra".to_owned(), Output::Y, 30));
    app.back();

    // A profile on this computer: the same pages, and nothing goes to the controller.
    let (controller, before) = (app.controller(), fighting());
    assert!(before.slot.macros.used().is_empty());
    app.open("Fighting");
    app.section("macros");
    app.click("Add to profile\u{2026}");
    let save = |b: &gtk::Button| b.label().is_some_and(|l| l == "Save");
    find_in::<gtk::Button>(&app.editor(), save).unwrap().emit_clicked();
    pump(500);
    app.section("buttons");
    app.choose("Y", "\"Dash\"");
    app.click("Apply");
    let e = fighting();
    let records: Vec<_> = e.slot.macros.used().into_iter().map(|(_, r)| (r.name.text().unwrap(), r.key_map)).collect();
    assert_eq!(records, [("Combo".to_owned(), Output::P1), ("Dash".to_owned(), Output::Y)]);
    assert_eq!([&e.steps[0], &e.steps[1]], [&file(10).steps, &file(20).steps]);
    assert_eq!(app.controller(), controller);

    // Put on the controller: a break-off must not look like the whole profile.
    app.request(["mock", "break", "0"].map(str::to_owned).to_vec());
    app.put(2);
    pump(5000);
    let text = app.answer("close");
    assert!(text.contains("not all of its macros could be saved"), "{text}");
    assert_eq!((app.stored(2).macros.used().len(), app.stored(2).macros.incomplete().len()), (0, 2));
    app.back();
    assert!(app.shows("2 macros are incomplete"));
    app.open("Fighting");
    app.put(2);
    pump(500);
    app.answer("go");
    pump(4000);
    assert!(app.shows("Profile 3 on the controller \u{b7} Active"));
    let all = [("Combo".to_owned(), Output::P1, 10), ("Dash".to_owned(), Output::Y, 20)];
    assert_eq!(macros(&app, 2), all);

    // And back: a profile saved from the controller has the steps too.
    std::fs::remove_file(e.path).unwrap();
    app.back();
    app.more("Profile 3: Fighting", 0, 1);
    pump(2000);
    assert_eq!(fighting().steps, e.steps);
    assert_eq!(fighting().slot.macros.used(), e.slot.macros.used());
}
