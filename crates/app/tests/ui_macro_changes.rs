//! GTK test: a macro of this computer is chosen on the Buttons page, and before Apply the profile or the
//! macro changes. Apply copies the macro as it is then, and a full profile can be made to work again.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::Output;
use eightbitdo4linux_app::{commands, library};

fn file(ms: u16) -> MacroFile {
    let step = MacroStep { ms, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    MacroFile { cycles: 1, interval_ms: 0, steps: vec![step; 3] }
}

fn change(name: &str, ms: u16) {
    let m = library::macros(&library::macro_dir()).0.into_iter().find(|m| m.name == name).unwrap();
    library::change_macro(&m, name, &file(ms)).unwrap();
}

/// Name, start button and length of each macro in the first slot.
fn macros(app: &App) -> Vec<(String, Output, u16)> {
    let s = app.stored(0);
    let all = s.macros.used().into_iter();
    all.map(|(i, r)| {
        let steps = commands::parse_macro_steps(&app.request(commands::macro_read(0, i))).unwrap();
        (r.name.text().unwrap(), r.key_map, steps[0].ms)
    })
    .collect()
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_chosen_macro_follows_what_changes_before_apply() {
    let app = App::start(Some("Fighting"));
    for (name, ms) in [("Combo", 10), ("Dash", 20), ("Four", 40)] {
        library::save_macro(&library::macro_dir(), name, &file(ms)).unwrap();
    }
    let upload = |index: u8, name: &str| {
        let file = MacroFile { cycles: 2, ..file(50) }; // not one of this computer
        let up = MacroUpload { slot: 0, index, name: name.into(), trigger: Output::Disabled, file };
        app.request(commands::macro_upload(&up));
    };
    let delete = |index: usize| app.request(commands::macro_delete(0, index));
    (0..3).for_each(|i| upload(i, "Old"));
    pump(2000);
    app.open("Profile 1: GTA");
    app.section("buttons");

    // The profile gets full, and a macro is deleted as the message says.
    app.choose("Y", "\"Combo\"");
    app.choose("B", "A");
    upload(3, "Four");
    pump(1500);
    app.click("Apply");
    assert!(app.says("This profile already has four macros. Delete one first."));
    delete(0);
    pump(1500);
    app.click("Apply");
    pump(3000);
    assert_eq!(macros(&app)[0], ("Combo".to_owned(), Output::Y, 10));
    assert_eq!(app.stored(0).map.get(eightbitdo_proto::profile::Button::B), Output::A, "the other edits are kept");

    // The macro is edited after it was chosen, then another one is deleted.
    delete(1);
    delete(2);
    pump(1500);
    app.choose("X", "\"Dash\"");
    change("Dash", 99);
    app.click("Apply");
    pump(3000);
    assert_eq!(macros(&app)[1], ("Dash".to_owned(), Output::X, 99));
    let before = app.chosen("A");
    app.choose("A", "\"Four\"");
    let four = library::macro_dir().join("Four.ini");
    std::fs::remove_file(&four).unwrap();
    app.click("Apply");
    assert!(app.says("Choose again for A: \"Four\" is not on this computer any more."));
    app.choose("A", &before);
    pump(500);
    assert!(app.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == "Apply")).is_none(), "nothing is left");

    // The message names the macro as it is in the list: "Four" is another one.
    library::save_macro(&library::macro_dir(), "Four", &file(40)).unwrap();
    app.section("macros");
    app.more("Four", 0, 0);
    assert!(app.says("Saved \"Four-2\" to this computer."));
    app.back();

    // Only the steps differ from the copy in the profile: the new version can be chosen.
    app.open("Fighting");
    app.section("buttons");
    app.choose("X", "\"Dash\"");
    app.click("Apply");
    let offers = || app.choices("X").1.iter().filter(|t| *t == "\"Dash\"").count();
    assert_eq!(offers(), 1);
    app.section("macros");
    change("Dash", 30);
    app.section("buttons");
    assert_eq!(offers(), 2);
}
