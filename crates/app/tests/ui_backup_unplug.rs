//! GTK test: the controller goes away while a backup is restored (#100). What was not completed stays on the
//! screen, a question does not.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, choose_file, pump};
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::Output;
use eightbitdo4linux_app::commands;

fn mock(app: &App, args: &[&str]) {
    app.request(args.iter().map(|a| a.to_string()).collect());
}

fn upload(app: &App, n: usize) {
    let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    let file = MacroFile { cycles: 1, interval_ms: 0, steps: vec![step; n] };
    app.request(commands::macro_upload(&MacroUpload {
        slot: 0,
        index: 0,
        name: "Jump".into(),
        trigger: Output::P1,
        file,
    }));
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_controller_that_goes_away_does_not_take_the_report_with_it() {
    let app = App::start_with(None, &[("MOCK_SLOW_MS", "20")]);
    let file = std::env::temp_dir().join(format!("8bd-ui-backup-unplug-{}.json", std::process::id()));
    upload(&app, 3);
    pump(1500);
    app.section("maintenance");
    app.click("Back Up\u{2026}");
    choose_file(&file);
    upload(&app, 7);
    pump(1500);

    // The controller goes away: the question goes too, but not the report of what it broke off.
    app.click("Restore\u{2026}");
    choose_file(&file);
    mock(&app, &["mock", "unplug"]);
    pump(2000);
    assert!(app.dialogs().is_empty());
    mock(&app, &["mock", "plug"]);
    pump(3000);
    app.section("maintenance");
    app.click("Restore\u{2026}");
    choose_file(&file);
    mock(&app, &["mock", "cut", "3"]);
    mock(&app, &["mock", "unplug", "cut"]);
    app.dialogs()[0].response("go");
    app.dialogs()[0].close();
    pump(4000);
    assert!(app.shows("Switch on your controller"));
    let text = app.answer("close");
    assert!(text.contains("Not complete: empty, or with incomplete macros: profile 1\n"), "{text}");
    mock(&app, &["mock", "cut", "off"]);
    mock(&app, &["mock", "plug"]);
    pump(3000);

    // It goes away while the file is chosen. If it is back by then, it goes on.
    for (back, says) in
        [(false, "Nothing was changed The controller is not connected."), (true, "Restore this backup?")]
    {
        app.section("maintenance");
        app.click("Restore\u{2026}");
        mock(&app, &["mock", "unplug"]);
        pump(1500);
        if back {
            mock(&app, &["mock", "plug"]);
            pump(1500);
        }
        choose_file(&file);
        let text = app.answer(if back { "cancel" } else { "close" });
        assert!(text.starts_with(says), "{text}");
        mock(&app, &["mock", "plug"]);
        pump(3000);
    }
    std::fs::remove_file(&file).unwrap();
}
