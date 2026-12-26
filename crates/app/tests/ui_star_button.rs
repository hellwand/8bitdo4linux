//! GTK test of the page Lighting with the star button of the ring light, which goes through all effects, so the page
//! has to follow the controller, and must not lose what the user is about to save.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use serde_json::{Value, json};

const ROW: &str = "Lighting effect for all profiles";
/// The group of the ring light has the name of the chosen effect.
const RINGS: [&str; 6] = ["Rainbow", "Comet", "Sparks", "Battery", "Sticks", "Ring light"];

fn ask(app: &App, args: &[&str]) -> Value {
    app.request(args.iter().map(|a| (*a).to_owned()).collect())
}

/// A press, and the time in which the page has to notice it.
fn star(app: &App) {
    ask(app, &["mock", "star"]);
    pump(2500);
}

fn group(app: &App) -> adw::PreferencesGroup {
    app.find::<adw::PreferencesGroup>(|g| RINGS.contains(&g.title().as_str())).expect("the ring light")
}

/// The settings of the ring light are there only with one of its effects.
fn has_group(app: &App) -> bool {
    app.find::<adw::PreferencesGroup>(|g| RINGS.contains(&g.title().as_str())).is_some()
}

fn save(app: &App) -> gtk::Button {
    let save = |b: &gtk::Button| b.label().is_some_and(|l| l == "Save" || l == "Switch On");
    find_in::<gtk::Button>(group(app).upcast_ref(), save).expect("its button")
}

fn speed(app: &App) -> gtk::Scale {
    // The Fire Ring has one too.
    let row = find_in::<adw::ActionRow>(group(app).upcast_ref(), |r| r.title() == "Speed").expect("the speed");
    find_in::<gtk::Scale>(row.upcast_ref(), |_| true).unwrap()
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_page_follows_the_star_button_and_keeps_what_is_not_saved() {
    let app = App::start(None);
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    ask(&app, &["mock", "firmware", "extended", "rings"]);
    ask(&app, &["mock", "unplug"]);
    pump(1500);
    ask(&app, &["mock", "plug"]);
    pump(2500);
    app.open("Profile 2: Racing");
    app.section("lighting");
    pump(3500);
    // Before one is saved it is the star button of 8BitDo: Fire Ring, Custom, Off, Dynamic.
    for name in ["Custom", "Off", "Dynamic"] {
        star(&app);
        assert_eq!(app.chosen(ROW), name);
    }
    app.choose(ROW, "Comet");
    assert!(app.shows("the star button on the controller goes through all effects") && app.shows("the lights breathe"));
    speed(&app).set_value(35.0);
    save(&app).emit_clicked();
    pump(2000);
    assert!(app.shows("The controller shows this effect."));

    // The same way with one stored: after "Off" come the five, and never "Off" for them.
    for name in ["Sparks", "Battery", "Sticks"] {
        star(&app);
        assert_eq!((app.chosen(ROW).as_str(), group(&app).title().as_str()), (name, name));
        assert!(app.shows("You chose it with the star button") && !save(&app).is_sensitive(), "{name}");
    }
    for name in ["Dynamic", "Fire Ring", "Custom", "Off"] {
        star(&app);
        assert_eq!((app.chosen(ROW).as_str(), has_group(&app)), (name, false));
        // The stored one can be switched on again from each of them. Only looked at, it does not stay.
        app.choose(ROW, "Comet");
        assert_eq!((save(&app).label().unwrap().as_str(), speed(&app).value()), ("Switch On", 35.0), "{name}");
        app.choose(ROW, name);
        pump(500);
    }
    star(&app);
    assert_eq!(app.chosen(ROW), "Rainbow");
    // Its own number counts as the stored one, with the speed of the user.
    star(&app);
    assert_eq!((app.chosen(ROW).as_str(), speed(&app).value()), ("Comet", 35.0));
    let rings = ask(&app, &["settings", "rings", "get"]);
    assert_eq!((&rings["effect"], &rings["speed"]), (&json!("comet"), &json!(35)), "following writes nothing");

    // Changes that are not saved stay on the page while the star button is pressed, and can still be saved.
    app.choose(ROW, "Sparks");
    speed(&app).set_value(77.0);
    for _ in 0..4 {
        star(&app);
        assert_eq!((app.chosen(ROW).as_str(), speed(&app).value()), ("Sparks", 77.0));
        assert!(save(&app).is_sensitive());
    }
    assert_eq!(ask(&app, &["settings", "led", "get"])["effect"], "Dynamic");
    assert!(app.shows("The controller does not show \u{201c}Sparks\u{201d} yet"));
    save(&app).emit_clicked();
    pump(2000);
    let rings = ask(&app, &["settings", "rings", "get"]);
    assert_eq!((&rings["shown"], &rings["speed"], &rings["led"]), (&json!("sparks"), &json!(77), &json!({"Other": 7})));

    // An effect of 8BitDo's can be chosen from every one of ours.
    star(&app);
    assert_eq!(app.chosen(ROW), "Battery");
    app.choose(ROW, "Off");
    pump(3000);
    assert_eq!(ask(&app, &["settings", "led", "get"])["effect"], "Off");

    // A number that nobody knows is neither "Off" nor the ring light.
    ask(&app, &["mock", "effect", "13"]);
    pump(2500);
    assert_eq!(app.chosen(ROW), "Unknown");
    assert!(app.shows("an effect that this app does not know") && !app.shows("The controller shows your changes too"));
    ask(&app, &["mock", "effect", "12"]);
    pump(2500);
    assert_eq!(app.chosen(ROW), "Sticks");
}
