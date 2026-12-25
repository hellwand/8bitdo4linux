//! GTK test of the switch-off time on the page Maintenance: it is there only with the function, shows what the
//! controller has, warns when the controller could switch off meanwhile, and never shows a time that does not count.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use serde_json::{Value, json};

const ROW: &str = "Switch off after";

fn mock(app: &App, args: &[&str]) {
    app.request(["mock"].iter().chain(args).map(|a| (*a).to_owned()).collect());
}

/// The controller goes and comes back, as after an installation, and its page Maintenance is opened.
fn again(app: &App) {
    mock(app, &["unplug"]);
    pump(1500);
    mock(app, &["plug"]);
    pump(2500);
    app.section("maintenance");
    pump(1000);
}

/// Leaves the page and opens it again, on the same connection.
fn reopen(app: &App) {
    app.section("overview");
    app.section("maintenance");
    pump(1000);
}

/// `null` is never, 15 without a stored one too.
fn stored(app: &App) -> Value {
    app.request(["settings", "switch-off", "get"].map(str::to_owned).into())["minutes"].clone()
}

fn choose(app: &App, text: &str) {
    app.choose(ROW, text);
    pump(1000);
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_switch_off_time_is_shown_and_set_only_as_it_is() {
    let mut app = App::start(None);
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    let list = |app: &App| app.find::<adw::ComboRow>(|r| r.title() == ROW).is_some();
    app.section("maintenance");
    pump(1000);
    assert!(!app.shows(ROW) && !app.shows("Switch-off time"), "8BitDo's own firmware cannot do it");

    // Asked once per connection: it reads the whole firmware, for a function that most controllers do not have.
    mock(&app, &["firmware", "extended"]);
    reopen(&app);
    assert!(!app.shows(ROW));

    // If it could not be asked, that is no reason to show something; the next time the page is opened it is there.
    mock(&app, &["switch-off", "fail"]);
    again(&app);
    assert!(!app.shows(ROW));
    reopen(&app);
    assert_eq!(app.chosen(ROW), "15 min (standard)");
    assert!(app.shows("An extra function of this project") && app.shows("A backup does not have it"));

    // At once, without Apply. Nobody was idle for longer than 15 minutes, so there is nothing to warn of. It takes
    // seconds, and the page takes no clicks meanwhile: it says why.
    mock(&app, &["delay", "2000"]);
    choose(&app, "30 min");
    assert!(app.shows("Saving the switch-off time"));
    pump(2000);
    assert!(app.dialogs().is_empty() && app.shows("Switch-off time set: 30 minutes"));
    assert_eq!(stored(&app), json!(30));

    // A shorter one: the controller may be idle for longer already. Without a yes nothing is sent, nor shown.
    choose(&app, "5 min");
    assert_eq!(stored(&app), json!(30));
    let text = app.answer("cancel");
    assert!(text.contains("Press a button first") && text.contains("for 5 minutes already"), "{text}");
    assert_eq!((app.chosen(ROW).as_str(), stored(&app)), ("30 min", json!(30)));
    choose(&app, "5 min");
    app.answer("go");
    assert_eq!((app.chosen(ROW).as_str(), stored(&app)), ("5 min", json!(5)));

    choose(&app, "Never");
    assert!(app.dialogs().is_empty() && app.shows("Uses up the battery"));
    assert_eq!(stored(&app), Value::Null);
    // A longer one than now needs the warning too: 15 minutes count while it is saved.
    choose(&app, "60 min");
    assert!(app.answer("go").contains("for 15 minutes already"));
    assert!(!app.shows("Uses up the battery"));

    // It fails, and the old time is gone too. The list must not show the old one, nor the one that was chosen.
    mock(&app, &["switch-off", "lose"]);
    choose(&app, "90 min");
    app.answer("go");
    let d = app.dialogs();
    assert!(d.len() == 1 && d[0].body().contains("No time is stored now"));
    d[0].close();
    assert_eq!((app.chosen(ROW).as_str(), stored(&app)), ("15 min (standard)", json!(15)));

    // Changed on the command line. With the old time in the list the standard could not be chosen, as it would be
    // chosen already, and the warning would be missing.
    app.request(["settings", "switch-off", "set", "never"].map(str::to_owned).into());
    reopen(&app);
    assert_eq!(app.chosen(ROW), "Never");
    choose(&app, "15 min (standard)");
    assert!(app.answer("go").contains("for 15 minutes already"));
    assert_eq!(stored(&app), json!(15));
    // To something that the list does not have.
    app.request(["settings", "switch-off", "set", "37"].map(str::to_owned).into());
    reopen(&app);
    assert_eq!(app.chosen(ROW), "37 min");

    // With the cable the controller does not count.
    mock(&app, &["cable"]);
    again(&app);
    choose(&app, "10 min");
    assert!(app.dialogs().is_empty() && stored(&app) == json!(10));
    choose(&app, "15 min (standard)");
    assert!(app.dialogs().is_empty() && stored(&app) == json!(15));

    // Something else in its place: no list that could overwrite it, but the reason.
    mock(&app, &["switch-off", "foreign"]);
    again(&app);
    assert!(app.shows("did not write") && !list(&app));
    mock(&app, &["switch-off", ""]);
    let row = app.find::<adw::ActionRow>(|r| r.title() == ROW).unwrap();
    find_in::<gtk::Button>(row.upcast_ref(), |b| b.label().is_some_and(|l| l == "Read Again")).unwrap().emit_clicked();
    pump(1000);
    assert!(list(&app));

    // An older daemon does not know the command.
    app.stop_daemon();
    app.env = &[("MOCK_NO_FIRMWARE", "1")];
    app.start_daemon();
    pump(5500);
    app.section("maintenance");
    pump(1000);
    assert!(app.shows("Calibrate sticks and triggers") && !app.shows(ROW));
}
