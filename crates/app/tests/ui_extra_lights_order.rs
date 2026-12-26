//! GTK regression test: the ring light and 8BitDo's lighting effects replace each other. The later click counts, also if
//! an effect from before it is not written yet or could not be written, and the page shows what the controller has, also
//! after Revert and after a change from the command line. What is not saved does not get lost by looking around.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use serde_json::{Value, json};

const LED: &str = "Lighting effect for all profiles";
/// The group of the ring light has the name of the chosen effect.
const RINGS: [&str; 6] = ["Rainbow", "Comet", "Sparks", "Battery", "Sticks", "Ring light"];

fn ask(app: &App, line: &str) -> Value {
    app.request(line.split(' ').map(str::to_owned).collect())
}

fn group(app: &App, title: &str) -> adw::PreferencesGroup {
    let is = |t: &str| t == title || title == "Ring light" && RINGS.contains(&t);
    app.find::<adw::PreferencesGroup>(|g| is(&g.title())).unwrap_or_else(|| panic!("no group {title}"))
}

fn shows(app: &App, title: &str, text: &str) -> bool {
    find_in::<gtk::Label>(group(app, title).upcast_ref(), |l| l.text().contains(text)).is_some()
}

fn press(app: &App, title: &str, label: &str) {
    let b = find_in::<gtk::Button>(group(app, title).upcast_ref(), |b| b.label().is_some_and(|l| l == label));
    let b = b.unwrap_or_else(|| panic!("no button {label}"));
    assert!(b.is_sensitive(), "{label}");
    b.emit_clicked();
}

fn slider(app: &App, title: &str, row: &str) -> gtk::Scale {
    let row = find_in::<adw::ActionRow>(group(app, title).upcast_ref(), |r| r.title() == row).expect("a row");
    find_in::<gtk::Scale>(row.upcast_ref(), |_| true).expect("a slider")
}

fn open(app: &App) {
    app.open("Profile 2: Racing");
    app.section("lighting");
}

/// The controller shows the ring light, and the whole page says so.
fn is_on(app: &App) -> bool {
    ask(app, "settings rings get")["on"] == true
        && RINGS[..5].contains(&app.chosen(LED).as_str())
        && shows(app, "Ring light", "The controller shows this effect")
        && app.shows("The controller shows the ring light")
}

/// The choice of an effect that does not get to the controller.
fn fail(app: &App, effect: &str) {
    ask(app, "mock cut 0");
    app.choose(LED, effect);
    pump(1500);
    assert!(app.shows("Not saved: "));
    app.close_message();
    ask(app, "mock cut off");
}

fn has_revert(app: &App) -> bool {
    app.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == "Revert")).is_some()
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_later_choice_of_a_light_counts_and_is_shown() {
    let app = App::start(None);
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    ask(&app, "mock firmware extended switch-off home-led rings");
    open(&app);
    pump(4000);

    // An effect of 8BitDo's is chosen while the values are read, so it waits. The ring light is the later click.
    app.back();
    ask(&app, "mock delay 2500");
    open(&app);
    app.choose(LED, "Dynamic");
    let brightness = app.find::<gtk::Scale>(|s| s.adjustment().upper() == 255.0).expect("brightness");
    brightness.set_value(if brightness.value() > 100.0 { 40.0 } else { 200.0 });
    let before = app.stored(1);
    app.choose(LED, "Comet");
    press(&app, "Ring light", "Switch On");
    pump(7000);
    assert!(is_on(&app), "the older choice was written after it");
    assert_ne!(app.stored(1), before, "the brightness is no choice of an effect: it is still saved");

    // It cannot be replaced, and Revert has to leave it on: 8BitDo's "off" would make the rings dark.
    fail(&app, "Dynamic");
    app.click("Revert");
    pump(2000);
    assert!(is_on(&app));

    // An effect of 8BitDo's is the later choice, also while the ring light is on.
    app.choose(LED, "Fire Ring");
    pump(1500);
    assert_eq!(
        (ask(&app, "settings led get")["effect"].clone(), app.chosen(LED)),
        (json!("Hotwheel"), "Fire Ring".into())
    );

    // Back to the ring light while one of 8BitDo's is being written: that write cannot be stopped, but the choice after it
    // must not get lost.
    app.choose(LED, "Comet");
    press(&app, "Ring light", "Switch On");
    pump(3000);
    assert!(is_on(&app));
    ask(&app, "mock delay 3000");
    app.choose(LED, "Fire Ring");
    pump(2500);
    app.choose(LED, "Comet");
    pump(6000);
    assert_eq!((ask(&app, "settings led get")["effect"].clone(), app.chosen(LED)), (json!("Hotwheel"), "Comet".into()));
    assert!(shows(&app, "Ring light", "Not on the controller yet"));
    press(&app, "Ring light", "Switch On");
    pump(3000);
    assert!(is_on(&app));
    // It was no choice that stays: the page follows the star button again.
    ask(&app, "mock effect 10");
    pump(2500);
    assert_eq!(app.chosen(LED), "Sparks");
    ask(&app, "mock effect 7");
    pump(2500);

    // Saved with the ring light on all the time, after a failed choice: that one is over too.
    fail(&app, "Dynamic");
    app.choose(LED, "Comet");
    slider(&app, "Ring light", "Speed").set_value(66.0);
    press(&app, "Ring light", "Save");
    pump(3000);
    assert!(is_on(&app) && !has_revert(&app) && !app.shows("Not saved"));
    app.choose(LED, "Fire Ring");
    pump(1500);

    // Switched on after a failed choice: that is over, and nothing is left to be taken back.
    fail(&app, "Dynamic");
    assert!(has_revert(&app));
    app.choose(LED, "Comet");
    press(&app, "Ring light", "Switch On");
    pump(3000);
    assert!(is_on(&app) && !has_revert(&app) && !app.shows("Not saved"));
    // The same if the one from before was chosen again after the failure.
    app.choose(LED, "Fire Ring");
    pump(1500);
    fail(&app, "Dynamic");
    app.choose(LED, "Fire Ring");
    app.choose(LED, "Comet");
    press(&app, "Ring light", "Switch On");
    pump(3000);
    assert!(is_on(&app) && !has_revert(&app));

    // A failed choice, and then an effect of the ring light that is only chosen: Revert takes the failed one back, and
    // neither it nor Apply writes one of 8BitDo's in place of the other.
    app.choose(LED, "Fire Ring");
    pump(1500);
    for button in ["Revert", "Apply"] {
        fail(&app, "Dynamic");
        app.choose(LED, "Sparks");
        app.click(button);
        pump(1500);
        assert_eq!((ask(&app, "settings led get")["effect"].clone(), has_revert(&app)), (json!("Hotwheel"), false));
        assert!(app.chosen(LED) == "Sparks" && shows(&app, "Ring light", "Not on the controller yet"), "{button}");
    }
    app.choose(LED, "Fire Ring");
    pump(1500);
    assert_eq!(
        (ask(&app, "settings led get")["effect"].clone(), app.chosen(LED)),
        (json!("Hotwheel"), "Fire Ring".into())
    );

    // The command line, while the page is open and the light is on already.
    ask(&app, "settings rings set comet");
    pump(4000);
    ask(&app, "settings rings set sparks --brightness 10");
    ask(&app, "settings home-led set 20");
    pump(4000);
    assert!(is_on(&app) && app.chosen(LED) == "Sparks");
    assert_eq!(slider(&app, "Ring light", "Brightness").value(), 10.0);
    assert_eq!(slider(&app, "Home LED", "Brightness").value(), 20.0);

    // Another effect is only looked at; what was set before is still there, and not saved.
    app.choose(LED, "Comet");
    slider(&app, "Ring light", "Speed").set_value(77.0);
    app.choose(LED, "Sparks");
    assert!(shows(&app, "Ring light", "The controller shows this effect"));
    app.choose(LED, "Comet");
    assert_eq!(slider(&app, "Ring light", "Speed").value(), 77.0);
    assert!(shows(&app, "Ring light", "Not on the controller yet"));
    // Once it is saved, the controller has the last word again.
    press(&app, "Ring light", "Save");
    pump(2000);
    ask(&app, "settings rings set comet --speed 5");
    pump(4000);
    app.choose(LED, "Sparks");
    app.choose(LED, "Comet");
    assert_eq!(slider(&app, "Ring light", "Speed").value(), 5.0);

    // The time was set on Maintenance since it was read here: while it is read again the question has to come.
    app.back();
    app.section("maintenance");
    pump(2000);
    app.choose("Switch off after", "60 min");
    pump(2500);
    assert_eq!(ask(&app, "settings switch-off get")["minutes"], 60);
    app.section("profiles");
    ask(&app, "mock delay 2500");
    open(&app);
    slider(&app, "Home LED", "Brightness").set_value(33.0);
    press(&app, "Home LED", "Save");
    pump(500);
    assert_eq!(app.dialogs().len(), 1, "it could switch off and lose the values");
}
