//! GTK regression test: "Delete" in the macro dialog must delete the macro the dialog was opened
//! for, also if the profile button on the controller was pressed meanwhile.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::Output;
use eightbitdo4linux_app::{client, commands, ui};
use std::process::Command;
use std::time::{Duration, Instant};

fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        gtk::glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn find_button(w: &gtk::Widget, tip: &str) -> Option<gtk::Button> {
    if let Some(b) = w.downcast_ref::<gtk::Button>()
        && b.tooltip_text().is_some_and(|t| t == tip)
    {
        return Some(b.clone());
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        if let Some(b) = find_button(&w, tip) {
            return Some(b);
        }
        c = w.next_sibling();
    }
    None
}

fn find_row(w: &gtk::Widget, title: &str) -> Option<adw::ActionRow> {
    if let Some(r) = w.downcast_ref::<adw::ActionRow>()
        && r.title() == title
    {
        return Some(r.clone());
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        if let Some(r) = find_row(&w, title) {
            return Some(r);
        }
        c = w.next_sibling();
    }
    None
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn deletes_the_macro_the_dialog_was_opened_for() {
    let mut mock = Command::new(std::env::var("MOCK").expect("MOCK")).env("MOCK_STABLE", "1").spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    let req = |a: Vec<String>| client::request(&path, 1, &a, &mut |_| {}).unwrap();
    let macros = |slot| commands::parse_profile_get(&req(commands::profile_get(slot))).unwrap().macros.used().len();
    let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    for slot in 0..2 {
        let file = MacroFile { cycles: 1, interval_ms: 0, steps: vec![step] };
        let up = MacroUpload { slot, index: 1, name: "Jump".into(), trigger: Output::P1, file };
        req(commands::macro_upload(&up));
    }
    req(commands::profile_activate(Some(0), true));

    adw::init().unwrap();
    let app = adw::Application::builder().application_id("test.macrodelete").build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    ui::activate(&app);
    pump(3000);
    let win = app.windows().into_iter().next().expect("main window");
    find_row(win.upcast_ref(), "Profile 1: GTA").map(|r| ActionRowExt::activate(&r)).expect("a profile");
    pump(2000);
    find_button(win.upcast_ref(), "Delete the macro").expect("a macro row").emit_clicked();
    pump(300);
    let dialog = gtk::Window::list_toplevels()
        .into_iter()
        .find_map(|w| w.downcast::<adw::MessageDialog>().ok())
        .expect("confirmation");
    req(commands::profile_activate(Some(1), true));
    pump(2000);
    dialog.response("go");
    pump(3000);
    let left = (macros(0), macros(1));
    mock.kill().unwrap();
    mock.wait().unwrap();
    assert_eq!(left, (0, 1), "macros left in profile 1 and 2");
}
