//! GTK test of the page Lighting with the ring light of the extra function on, which is only set on the command line. It
//! was shown as "Off", so "Off" could not be chosen, and it must not go out because somebody looks at the page, nor when
//! the list gets its effects a moment later.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, find_in, pump};
use serde_json::{Value, json};

const ROW: &str = "Lighting effect for all profiles";

/// The effect can be read in a narrow window too, also beside the scroll bar.
fn is_not_cut_off(app: &App) {
    for width in [360, 380] {
        app.win.set_default_size(width, 800);
        pump(500);
        assert_eq!(app.win.width(), width, "the window can be this narrow");
        let row = app.find::<adw::ComboRow>(|r| r.title() == ROW).unwrap();
        let cut = find_in::<gtk::Label>(row.upcast_ref(), |l| l.layout().is_ellipsized());
        assert!(cut.is_none(), "{} is cut off at {width}", cut.unwrap().text());
    }
    app.win.set_default_size(1200, 800);
    pump(500);
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_ring_light_is_shown_and_only_switched_off_on_purpose() {
    let app = App::start(None);
    app.request(["mock", "firmware", "extended", "rings"].map(str::to_owned).into());
    let led =
        |app: &App| -> Value { app.request(["settings", "led", "get"].map(str::to_owned).into())["effect"].clone() };
    app.open("Profile 2: Racing");
    app.section("lighting");
    assert_eq!(app.chosen(ROW), "Fire Ring");
    assert!(app.choices(ROW).1.iter().all(|c| c != "Ring light"), "nobody can choose that");
    app.back();

    // Now somebody switches it on, on the command line.
    app.request(["settings", "rings", "set", "comet"].map(str::to_owned).into());
    app.open("Profile 2: Racing");
    app.section("lighting");
    pump(3000); // reading it again can come behind the question for the extra functions
    assert_eq!(app.chosen(ROW), "Comet");
    is_not_cut_off(&app);
    pump(8000);
    assert_eq!(led(&app), json!({"Other": 7}), "looking at the page writes nothing");

    // Until it is known which one it is, there is an entry for it, and that has not more to say.
    app.back();
    app.request(["mock", "unplug"].map(str::to_owned).into());
    pump(1500);
    app.request(["mock", "plug"].map(str::to_owned).into());
    pump(2500);
    app.request(["mock", "delay", "1500"].map(str::to_owned).into());
    app.open("Profile 2: Racing");
    app.section("lighting");
    assert_eq!(app.choices(ROW).1, ["Dynamic", "Fire Ring", "Custom", "Off", "Ring light"]);
    assert_eq!(app.chosen(ROW), "Ring light");
    assert!(app.shows("Any other effect switches it off"));
    is_not_cut_off(&app);
    pump(8000);
    let all = ["Dynamic", "Fire Ring", "Custom", "Rainbow", "Comet", "Sparks", "Battery", "Sticks", "Off"];
    assert_eq!((app.chosen(ROW).as_str(), app.choices(ROW).1), ("Comet", all.map(str::to_owned).into()));
    assert_eq!(led(&app), json!({"Other": 7}), "other entries in the list are no choice of the user");
    app.request(["mock", "delay", "0"].map(str::to_owned).into());

    app.choose(ROW, "Off");
    pump(8000);
    assert_eq!(led(&app), "Off");
    assert!(app.chosen(ROW) == "Off" && app.choices(ROW).1.iter().all(|c| c != "Ring light"));
    for effect in ["Dynamic", "Fire Ring", "Custom", "Off"] {
        app.choose(ROW, effect);
        is_not_cut_off(&app);
    }
}
