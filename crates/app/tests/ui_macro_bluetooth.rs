//! GTK test: with the switch of the controller at BT its macros are out of reach. A profile is then
//! saved and put on the controller without them, and the app says so.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::Output;
use eightbitdo4linux_app::{commands, library};

#[test]
#[ignore = "needs a display and the mock daemon"]
fn at_bt_a_profile_goes_without_its_macros() {
    let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    let file = MacroFile { cycles: 1, interval_ms: 0, steps: vec![step] };
    let app = App::start_with(None, &[("MOCK_BT", "1")]);
    let (mut slot, mut steps) = (app.stored(0), library::Steps::default());
    let up = MacroUpload { slot: 0, index: 0, name: "Jump".into(), trigger: Output::P1, file };
    library::add_macro(&mut slot, &mut steps, &up).unwrap();
    app.request(commands::profile_set(0, &slot));
    pump(2000);

    app.more("Profile 1: GTA", 0, 1);
    assert!(app.shows("without its macros. Macros can only be read and saved while the switch"));
    let e = library::list(&library::dir()).0.remove(0);
    assert!(e.slot.macros.used().is_empty());

    library::write(&library::Entry { slot, steps, ..e }).unwrap();
    app.open("Profile 2: Racing");
    app.back();
    app.open("GTA");
    app.put(2);
    pump(500);
    let question = app.answer("go");
    assert!(question.contains("without its macros"), "{question}");
    let s = app.stored(2);
    assert_eq!(s.name.text().as_deref(), Some("GTA"));
    assert!(s.macros.used().is_empty() && s.macros.incomplete().is_empty(), "nothing is left half done");
}
