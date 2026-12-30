//! GTK regression test: choosing another lighting effect must not move the list of the effects, or the next one would
//! have to be looked for again. The effect Custom shows two rings in place of the picture.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};

const LED: &str = "Lighting effect for all profiles";

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_list_of_the_effects_stays_where_it_is() {
    let app = App::start(None);
    let ask = |line: &str| app.request(line.split(' ').map(str::to_owned).collect());
    ask("mock firmware extended switch-off home-led rings");
    app.open("Profile 2: Racing");
    app.section("lighting");
    pump(3000);
    // Slow enough to see the page while the controller does not have the effect yet, too.
    ask("mock delay 400");
    let place = || {
        let row = app.find::<adw::ComboRow>(|r| r.title() == LED).expect("the list of the effects");
        row.compute_bounds(&app.win).unwrap().y()
    };
    let before = place();
    for effect in ["Custom", "Dynamic", "Custom", "Sparks", "Custom", "Fire Ring", "Off"] {
        app.choose(LED, effect);
        for _ in 0..12 {
            pump(100);
            assert_eq!(place(), before, "with {effect}");
        }
        assert_eq!(app.shows("Click a light to select it"), effect == "Custom");
        assert!(app.shows("The controller "), "the text about the lights, with {effect}");
    }
}
