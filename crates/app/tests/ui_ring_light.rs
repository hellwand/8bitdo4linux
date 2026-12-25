//! GTK test of the page Lighting with the ring light of the extra function on, which is only set on the command line. It
//! was shown as "Off", so "Off" could not be chosen, and it must not go out because somebody looks at the page.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};
use serde_json::{Value, json};

const ROW: &str = "Lighting effect for all profiles";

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
    assert!(app.choices(ROW).1.iter().all(|c| c != "Ring light"), "nobody can choose it here");
    app.back();

    // Now somebody switches it on, on the command line.
    app.request(["settings", "rings", "set", "comet"].map(str::to_owned).into());
    app.open("Profile 2: Racing");
    app.section("lighting");
    pump(3000); // reading it again can come behind the question for the extra functions
    assert_eq!(app.chosen(ROW), "Ring light");
    assert!(app.shows("Any other effect switches it off"));
    pump(8000);
    assert_eq!(led(&app), json!({"Other": 7}), "looking at the page writes nothing");

    app.choose(ROW, "Off");
    pump(8000);
    assert_eq!(led(&app), "Off");
    assert!(app.chosen(ROW) == "Off" && app.choices(ROW).1.iter().all(|c| c != "Ring light"));
}
