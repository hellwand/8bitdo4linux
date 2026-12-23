//! GTK regression test: editing a profile that is only on this computer must never write to the
//! controller, whatever is changed; only "Put on controller" does.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use app::{App, pump};

use adw::prelude::*;
use eightbitdo_proto::profile::Slot;
use eightbitdo4linux_app::{commands, library, model};
use std::os::unix::fs::PermissionsExt;

fn file() -> Slot {
    library::list(&library::dir()).0.remove(0).slot
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_profile_on_this_computer_never_writes_to_the_controller() {
    let app = App::start(Some("Fighting"));
    let (controller, before) = (app.controller(), file());
    app.open("Fighting");
    assert!(app.shows("Only on this computer"));

    app.edit("vibration");
    app.click("Apply");
    assert_ne!(file().rumble, before.rumble, "saved to the file");
    assert!(app.shows("Saved to Fighting on this computer."));
    app.edit("sticks");
    app.back();
    app.answer("apply");
    assert_ne!(file().sticks, before.sticks);

    // Lighting: the effect is only a preview here, the colors and the brightness belong to the file.
    app.open("Fighting");
    let saved = file();
    app.section("lighting");
    let effect = app.find::<adw::ComboRow>(|r| r.title() == "Effect to preview").expect("the preview");
    effect.set_selected(if effect.selected() == 0 { 1 } else { 0 });
    pump(2000);
    assert_eq!(file(), saved, "the effect is no part of the profile");
    effect.set_selected(2); // Custom shows no picture, but these are no lights of the controller either
    pump(300);
    assert!(app.shows("Preview only."));
    let s = app.find::<gtk::Scale>(|s| s.adjustment().upper() == 255.0).expect("brightness");
    s.set_value(40.0);
    pump(2200);
    assert_ne!(file(), saved, "the brightness is");
    // The picture follows a drag on a color wheel, not only its end; nobody else could show the color.
    effect.set_selected(0);
    pump(1000);
    let drag = |w: &gtk::DrawingArea| {
        let all = w.observe_controllers();
        (0..all.n_items()).find_map(|i| all.item(i)?.downcast::<gtk::GestureDrag>().ok())
    };
    let wheel = drag(&app.find(|w| drag(w).is_some()).expect("a wheel")).unwrap();
    let colors = |s: Slot| (s.dynamic, s.hotwheel);
    let before = colors(file());
    wheel.emit_by_name::<()>("drag-begin", &[&82.0, &82.0]);
    wheel.emit_by_name::<()>("drag-update", &[&-80.0, &0.0]);
    pump(2200);
    assert_ne!(colors(file()), before, "still held");
    wheel.emit_by_name::<()>("drag-end", &[&-80.0, &0.0]);
    pump(2200);

    // A failed save after the user went to another page: the bar there says so until it is dealt with.
    app.section("lighting");
    let access = |mode| std::fs::set_permissions(library::dir(), std::fs::Permissions::from_mode(mode)).unwrap();
    access(0o500);
    let s = app.find::<gtk::Scale>(|s| s.adjustment().upper() == 255.0).expect("brightness");
    s.set_value(90.0);
    app.section("motion");
    assert!(app.shows("Not saved yet"));
    pump(7000); // longer than the toast
    access(0o700); // before anything can fail: the folder is used again
    assert!(app.shows("Lighting not saved: Cannot save the profile"));
    app.section("lighting");
    assert!(app.shows("Not saved: Cannot save the profile"));
    app.click("Apply");
    assert!(app.shows("Saved to Fighting on this computer.") && !app.shows("ot saved: "));

    assert_eq!(app.controller(), controller, "the controller was not written");

    // Putting it on the controller: unsaved edits first go to the file, a used slot asks before it is
    // replaced, and then that slot's profile is open on the same page.
    let edit = app.edit("sticks");
    let racing = app.stored(1);
    app.put(1);
    pump(3000);
    let question = app.answer("cancel");
    assert!(question.contains("Replace \"Profile 2: Racing\"?"), "{question}");
    assert_eq!(app.stored(1), racing);
    assert_ne!(file().sticks, saved.sticks, "the edit is saved to the file");
    // Replace is about what the question named, not about what came into the slot meanwhile.
    app.put(1);
    pump(500);
    app.request(commands::settings_set(1, &model::name_patch("Other")));
    pump(1500);
    app.answer("go");
    assert_eq!(app.stored(1).name.text().as_deref(), Some("Other"));
    assert!(app.shows("This slot has changed meanwhile."));
    pump(2000);
    app.put(2);
    pump(2500);
    assert!(app.shows("\"Fighting\" is now profile 3."), "on the page that replaced the one it was chosen on");
    assert_eq!(app.stored(2).sticks, file().sticks);
    assert!(app.shows("Profile 3 on the controller \u{b7} Active"));
    assert_eq!(app.find::<gtk::Scale>(|_| true).map(|s| s.value()), Some(edit), "on the same page");
    app.back();
    assert!(app.shows("On the controller"));
}
