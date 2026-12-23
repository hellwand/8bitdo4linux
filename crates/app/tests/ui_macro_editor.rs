//! GTK regression test: the macro editor keeps what is there. An endless macro stays endless, an
//! incomplete one keeps its place, and a recording is not thrown away without a question.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::Output;
use eightbitdo4linux_app::commands;

#[test]
#[ignore = "needs a display and the mock daemon"]
fn nothing_is_changed_or_lost_unsaid() {
    let app = App::start_with(None, &[("MOCK_TAPS", "100")]);
    let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    let up = |index, name: &str, trigger, cycles| {
        let file = MacroFile { cycles, interval_ms: 0, steps: vec![step] };
        commands::macro_upload(&MacroUpload { slot: 0, index, name: name.into(), trigger, file })
    };
    app.request(up(0, "Endless", Output::P1, 0));
    app.request(["mock", "break", "0"].map(str::to_owned).to_vec());
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    let broken = eightbitdo4linux_app::client::request(&path, 1, &up(1, "Dash", Output::P2, 3), &mut |_| {});
    assert!(broken.is_err());
    pump(2000);
    app.open("Profile 1: GTA");
    app.section("macros");
    let name = |e: &gtk::Widget, text: &str| {
        find_in::<adw::EntryRow>(e, |r| r.title() == "Name").unwrap().set_text(text);
    };

    let row = app.find::<adw::ActionRow>(|r| r.title() == "Endless").unwrap();
    assert!(row.subtitle().unwrap().ends_with("repeats without end"));
    let edit = |b: &gtk::Button| b.is_ancestor(&row) && b.tooltip_text().is_some_and(|t| t == "Edit the macro");
    app.find::<gtk::Button>(edit).unwrap().emit_clicked();
    pump(1000);
    let e = app.editor();
    let repeat = find_in::<adw::SpinRow>(&e, |r| r.title() == "Repeat").unwrap();
    let endless = find_in::<adw::SwitchRow>(&e, |_| true).unwrap();
    assert!(endless.is_active() && !repeat.is_sensitive());
    assert!(endless.subtitle().unwrap().contains("stop it before you save"), "it may be playing");
    name(&e, "Still endless");
    app.click_in(&e, "Save");
    pump(3000);
    let record = app.stored(0).macros.records[0];
    assert_eq!((record.name.text().as_deref(), record.cycles_num), (Some("Still endless"), 0));

    app.click("Create\u{2026}");
    let e = app.editor();
    name(&e, "Punch");
    app.click_in(&e, "Add step");
    app.click_in(&e, "Save");
    pump(3000);
    let m = app.stored(0).macros;
    let left: Vec<_> = m.incomplete().iter().map(|(i, r)| (*i, r.name.text().unwrap())).collect();
    assert_eq!(left, [(1, "Dash".to_owned())], "it can still be written again");
    assert_eq!(m.records[2].name.text().as_deref(), Some("Punch"));

    // Recorded, but not stopped yet.
    app.click("Create\u{2026}");
    let e = app.editor();
    find_in::<gtk::ToggleButton>(&e, |b| b.label().is_some_and(|l| l == "Record")).unwrap().set_active(true);
    pump(2500);
    let close = || e.downcast_ref::<gtk::Window>().unwrap().close();
    close();
    pump(300);
    assert!(e.is_visible() && app.dialogs().len() == 1);
    assert!(app.answer("cancel").contains("Discard this macro?"));
    assert!(e.is_visible());
    close();
    pump(300);
    app.answer("discard");
    assert!(!e.is_visible());
}
