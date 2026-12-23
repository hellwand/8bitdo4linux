//! GTK regression test: "Delete" in the macro dialog must delete the macro the dialog was opened
//! for, also if the profile button on the controller was pressed meanwhile.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::Output;
use eightbitdo4linux_app::commands;

#[test]
#[ignore = "needs a display and the mock daemon"]
fn deletes_the_macro_the_dialog_was_opened_for() {
    let app = App::start(None);
    let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    for slot in 0..2 {
        let file = MacroFile { cycles: 1, interval_ms: 0, steps: vec![step] };
        let up = MacroUpload { slot, index: 1, name: "Jump".into(), trigger: Output::P1, file };
        app.request(commands::macro_upload(&up));
    }
    app.request(commands::profile_activate(Some(0), true));
    pump(2000);
    app.open("Profile 1: GTA");
    app.section("macros");
    app.more("Jump", 1, 0);
    app.request(commands::profile_activate(Some(1), true));
    pump(2000);
    app.answer("go");
    let left = [0, 1].map(|slot| app.stored(slot).macros.used().len());
    assert_eq!(left, [0, 1], "macros left in profile 1 and 2");
}
