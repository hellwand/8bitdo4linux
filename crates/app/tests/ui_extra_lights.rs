//! GTK test of the extra functions "ring light" and "Home LED" on the page Lighting: there only if the controller has
//! them, sent only with their own button, and shown as the controller has them.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use serde_json::{Value, json};

const EFFECT: &str = "Lighting effect for all profiles";
/// The group of the ring light has the name of the chosen effect.
const RINGS: [&str; 6] = ["Rainbow", "Comet", "Sparks", "Battery", "Sticks", "Ring light"];
const ALL: [&str; 3] = ["switch-off", "home-led", "rings"];

fn ask(app: &App, args: &[&str]) -> Value {
    app.request(args.iter().map(|a| (*a).to_owned()).collect())
}

fn mock(app: &App, args: &[&str]) {
    ask(app, &[&["mock"], args].concat());
}

/// The group of a function, if it is shown.
fn group(app: &App, title: &str) -> Option<adw::PreferencesGroup> {
    let is = |t: &str| t == title || title == "Ring light" && RINGS.contains(&t);
    app.find::<adw::PreferencesGroup>(|g| is(&g.title()))
}

fn shows(app: &App, title: &str, text: &str) -> bool {
    let g = group(app, title).unwrap_or_else(|| panic!("no group {title}"));
    find_in::<gtk::Label>(g.upcast_ref(), |l| l.text().contains(text)).is_some()
}

fn button(app: &App, title: &str, label: &str) -> Option<gtk::Button> {
    let g = group(app, title).unwrap_or_else(|| panic!("no group {title}"));
    find_in::<gtk::Button>(g.upcast_ref(), |b| b.label().is_some_and(|l| l == label))
}

fn press(app: &App, title: &str, label: &str) {
    let b = button(app, title, label).unwrap_or_else(|| panic!("no button {label}"));
    assert!(b.is_sensitive(), "{label}");
    b.emit_clicked();
    pump(1500);
}

fn slider(app: &App, title: &str, row: &str) -> Option<gtk::Scale> {
    let row = find_in::<adw::ActionRow>(group(app, title)?.upcast_ref(), |r| r.title() == row)?;
    find_in::<gtk::Scale>(row.upcast_ref(), |_| true)
}

fn move_to(app: &App, title: &str, row: &str, value: f64) {
    slider(app, title, row).unwrap_or_else(|| panic!("no slider {row}")).set_value(value);
    pump(200);
}

/// Opens the page Lighting of a profile anew.
fn reopen(app: &App) {
    app.back();
    app.open("Profile 2: Racing");
    app.section("lighting");
    pump(2500);
}

fn led(app: &App) -> Value {
    ask(app, &["settings", "led", "get"])["effect"].clone()
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_extra_lights_are_there_only_with_their_function_and_sent_only_on_purpose() {
    let mut app = App::start(None);
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    app.open("Profile 2: Racing");
    app.section("lighting");
    pump(2500);
    let none = |app: &App| group(app, "Ring light").is_none() && group(app, "Home LED").is_none();
    assert!(none(&app), "8BitDo's own firmware cannot do it");

    // Which functions there are is asked once per connection: another firmware restarts the controller.
    mock(&app, &["firmware", "extended", "home-led"]);
    reopen(&app);
    assert!(none(&app));
    let reconnect = |app: &App| {
        mock(app, &["unplug"]);
        pump(1500);
        mock(app, &["plug"]);
        pump(2500);
        app.open("Profile 2: Racing");
        app.section("lighting");
        pump(3500);
    };
    reconnect(&app);
    assert!(group(&app, "Home LED").is_some() && group(&app, "Ring light").is_none());
    assert!(!app.shows("There is a newer"));

    // Nothing is sent before its button is pressed.
    let home = |app: &App| ask(app, &["settings", "home-led", "get"]);
    assert!(shows(&app, "Home LED", "Even at 0% the LED glows a little") && shows(&app, "Home LED", "100%"));
    assert!(!button(&app, "Home LED", "Save").unwrap().is_sensitive());
    move_to(&app, "Home LED", "Brightness", 0.0);
    pump(3000);
    assert_eq!(home(&app), json!({"percent": 100, "stored": false, "rev": home(&app)["rev"]}));
    assert!(shows(&app, "Home LED", "Not saved yet"));
    press(&app, "Home LED", "Save");
    assert_eq!(home(&app)["percent"], 0);
    assert!(shows(&app, "Home LED", "Saved") && app.shows("Home LED set to 0%"));
    move_to(&app, "Home LED", "Brightness", 100.0);
    press(&app, "Home LED", "Save");
    assert_eq!(home(&app)["stored"], false, "as with 8BitDo's firmware");

    mock(&app, &["firmware", "extended", ALL[0], ALL[1], ALL[2]]);
    reconnect(&app);
    let rings = |app: &App| ask(app, &["settings", "rings", "get"]);
    let choices = app.choices(EFFECT).1;
    let all = ["Dynamic", "Fire Ring", "Custom", "Rainbow", "Comet", "Sparks", "Battery", "Sticks", "Off"];
    assert_eq!(choices, all, "all effects are in one list (#116)");
    assert!(group(&app, "Ring light").is_none(), "settings of an effect that is not chosen");
    app.choose(EFFECT, "Rainbow");
    assert!(shows(&app, "Ring light", "not 8BitDo's") && shows(&app, "Ring light", "Switch On"));
    // Each effect has what counts for it.
    for (effect, speed, colours) in [
        ("Rainbow", true, false),
        ("Comet", true, true),
        ("Sparks", true, true),
        ("Battery", false, true),
        ("Sticks", false, true),
    ] {
        app.choose(EFFECT, effect);
        assert_eq!(slider(&app, "Ring light", "Speed").is_some(), speed, "{effect}");
        assert_eq!(slider(&app, "Ring light", "Background").is_some(), colours, "{effect}");
        assert!(slider(&app, "Ring light", "Brightness").is_some());
        assert_eq!(group(&app, "Ring light").unwrap().title(), effect);
    }
    // Sparks come by themselves, and their speed is how many there are.
    app.choose(EFFECT, "Sparks");
    for text in ["Short flashes at random places", "Flash", "How many flashes"] {
        assert!(app.shows(text), "{text}");
    }
    assert!(!app.shows("button starts") && !shows(&app, "Ring light", "Wave"));
    app.choose(EFFECT, "Comet");
    assert!(!shows(&app, "Ring light", "How many flashes"));
    // In a narrow window too, everything can be read.
    app.win.set_default_size(380, 800);
    for effect in ["Rainbow", "Comet", "Sparks", "Battery", "Sticks"] {
        app.choose(EFFECT, effect);
        pump(500);
        let y = |g: &str| group(&app, g).unwrap().compute_bounds(&app.win).unwrap().y();
        assert!(y("Ring light") < y("Home LED"), "the settings of the effect come first");
        for g in ["Ring light", "Home LED", "Whole controller"] {
            let cut = |l: &gtk::Label| l.layout().is_ellipsized();
            let cut = find_in::<gtk::Label>(group(&app, g).unwrap().upcast_ref(), cut);
            assert!(cut.is_none(), "{effect}: {} is cut off", cut.unwrap().text());
        }
    }
    app.win.set_default_size(1200, 800);
    pump(500);
    app.choose(EFFECT, "Comet");
    move_to(&app, "Ring light", "Speed", 35.0);
    pump(3000);
    // It takes a write to the flash, so the choice alone sends nothing, and the page says that the controller has another
    // one. It is no change of the page either, which would write itself.
    assert_eq!((rings(&app)["stored"].clone(), led(&app)), (json!(false), json!("Hotwheel")), "nothing is sent yet");
    assert!(shows(&app, "Ring light", "Not on the controller yet") && shows(&app, "Ring light", "Fire Ring"));
    assert!(app.shows("The controller does not show \u{201c}Comet\u{201d} yet") && !app.shows("Not saved yet"));
    // The effect that is still on: nothing to write, and the choice is gone.
    let writes = |app: &App| ask(app, &["status"])["devices"][0]["mock_commits"].clone();
    let before = (writes(&app), app.controller());
    app.choose(EFFECT, "Fire Ring");
    pump(3000);
    assert_eq!((writes(&app), app.controller(), led(&app)), (before.0, before.1, json!("Hotwheel")));
    assert!(group(&app, "Ring light").is_none() && !app.shows("does not show"));
    app.choose(EFFECT, "Comet");
    assert_eq!(slider(&app, "Ring light", "Speed").unwrap().value(), 35.0, "what was set is still there");
    let profile = app.stored(1);
    press(&app, "Ring light", "Switch On");
    let v = rings(&app);
    assert_eq!((&v["on"], &v["effect"], &v["speed"]), (&json!(true), &json!("comet"), &json!(35)));
    assert_eq!((&v["color"], &v["color2"]), (&json!("ff6000"), &json!("000010")), "colors nobody has touched");
    assert!(shows(&app, "Ring light", "The controller shows this effect"));
    assert!(!button(&app, "Ring light", "Save").unwrap().is_sensitive());
    assert_eq!(app.chosen(EFFECT), "Comet");
    assert!(app.shows("The controller shows the ring light"));

    // A color for a background that is off has to be seen.
    move_to(&app, "Ring light", "Background", 0.0);
    let wheels = group(&app, "Ring light").unwrap();
    let red = std::cell::Cell::new(0);
    let second = |b: &gtk::Button| b.tooltip_text().is_some_and(|t| t == "Red") && red.replace(red.get() + 1) == 1;
    find_in::<gtk::Button>(wheels.upcast_ref(), second).expect("the presets of the background").emit_clicked();
    pump(200);
    assert!(shows(&app, "Ring light", "Not saved yet"));
    // Looking at another page, or somebody who sets something else, does not take away what is not saved.
    app.section("motion");
    app.section("lighting");
    pump(2500);
    assert!(shows(&app, "Ring light", "Not saved yet"));
    press(&app, "Ring light", "Save");
    assert_eq!(rings(&app)["color2"], "200000");

    // An effect of 8BitDo's switches it off, and the settings stay for the next time.
    for effect in ["Dynamic", "Off"] {
        app.choose(EFFECT, effect);
        pump(3000);
        assert_eq!((led(&app), rings(&app)["stored"].clone()), (json!(effect), json!(true)));
        assert_eq!((app.chosen(EFFECT).as_str(), group(&app, "Ring light")), (effect, None));
        app.choose(EFFECT, "Comet");
        assert_eq!(slider(&app, "Ring light", "Speed").unwrap().value(), 35.0);
        press(&app, "Ring light", "Switch On");
        assert_eq!(led(&app), json!({"Other": 7}));
    }
    assert_eq!(app.stored(1), profile, "none of it is in the profile");

    // Set on the command line, while the page is open.
    ask(&app, &["settings", "rings", "set", "battery", "--color", "123456"]);
    pump(5000);
    assert_eq!(app.chosen(EFFECT), "Battery");
    assert!(shows(&app, "Ring light", "The controller shows this effect"));

    // It fails, and the old one is gone too: that must not look like saved.
    mock(&app, &["lights", "lose"]);
    app.choose(EFFECT, "Sparks");
    press(&app, "Ring light", "Save");
    let d = app.dialogs();
    assert!(d.len() == 1 && d[0].body().contains("No ring light is stored now"));
    d[0].close();
    pump(3000);
    assert!(app.chosen(EFFECT) == "Sparks" && shows(&app, "Ring light", "Not on the controller yet"));
    press(&app, "Ring light", "Switch On");
    assert_eq!(rings(&app)["effect"], "sparks");

    // Another switch-off time than 15 minutes counts while something is saved.
    ask(&app, &["settings", "switch-off", "set", "60"]);
    reopen(&app);
    move_to(&app, "Home LED", "Brightness", 30.0);
    press(&app, "Home LED", "Save");
    assert!(app.answer("cancel").contains("for 15 minutes already"));
    assert_eq!(home(&app)["percent"], 100);
    press(&app, "Home LED", "Save");
    app.answer("go");
    assert_eq!(home(&app)["percent"], 30);

    // Something else in its place: no settings that could overwrite it, but the reason.
    mock(&app, &["lights", "foreign"]);
    reopen(&app);
    assert!(shows(&app, "Ring light", "did not write") && slider(&app, "Home LED", "Brightness").is_none());
    assert!(button(&app, "Ring light", "Save").is_none());
    mock(&app, &["lights", ""]);
    press(&app, "Ring light", "Read Again");
    pump(2000);
    assert_eq!(app.chosen(EFFECT), "Sparks");
    assert!(slider(&app, "Home LED", "Brightness").is_some());

    // An older version: without the effect that it does not have, and with the way to the new one.
    mock(&app, &["firmware", "older", ALL[0], ALL[1], ALL[2]]);
    reconnect(&app);
    let older = ["Dynamic", "Fire Ring", "Custom", "Rainbow", "Comet", "Sparks", "Battery", "Off"];
    assert_eq!(app.choices(EFFECT).1, older);
    let newer = |app: &App| shows(app, "Whole controller", "There is a newer ring light");
    assert!(newer(&app) && shows(&app, "Home LED", "page Firmware"));
    assert!(!shows(&app, "Ring light", "star button"), "only the new one has it");

    // Version 3 has the star button, but its sparks are waves, with other standard colors. What the page says and saves has
    // to be what those rings do.
    mock(&app, &["firmware", "older-3", ALL[0], ALL[1], ALL[2]]);
    reconnect(&app);
    assert!(shows(&app, "Ring light", "star button") && newer(&app));
    assert!(!shows(&app, "Home LED", "page Firmware"), "that one is the newest");
    app.choose(EFFECT, "Dynamic");
    pump(2500);
    assert!(group(&app, "Ring light").is_none() && newer(&app), "it has nothing to do with the effect that is on");
    app.choose(EFFECT, "Battery");
    app.choose(EFFECT, "Sparks");
    assert!(app.shows("Each button starts a wave") && shows(&app, "Ring light", "Wave"));
    assert!(!shows(&app, "Ring light", "flashes") && !shows(&app, "Ring light", "Flash"));
    ask(&app, &["settings", "rings", "set", "comet"]);
    pump(5000);
    app.choose(EFFECT, "Sparks");
    press(&app, "Ring light", "Save");
    app.answer("go"); // the switch-off time is still another one
    let v = rings(&app);
    assert_eq!((&v["version"], &v["color"], &v["color2"]), (&json!(3), &json!("40c0ff"), &json!("080008")));

    // A profile on this computer has nothing of the controller, and an older daemon does not know the commands.
    app.stop_daemon();
    app.env = &[("MOCK_NO_FIRMWARE", "1")];
    app.start_daemon();
    pump(5500);
    app.open("Profile 2: Racing");
    app.section("lighting");
    pump(2500);
    assert!(app.shows("Lighting effect for all profiles") && none(&app));
}
