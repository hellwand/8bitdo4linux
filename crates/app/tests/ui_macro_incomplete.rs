//! GTK regression test: a macro whose saving broke off is shown as incomplete, and can be written again
//! or deleted. Without that, only a missing macro would tell about it.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

use adw::prelude::*;
use eightbitdo_proto::macros::{self, MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{Config, Output};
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

fn find<T: IsA<gtk::Widget>>(w: &gtk::Widget, hit: &dyn Fn(&T) -> bool) -> Option<T> {
    if let Some(t) = w.downcast_ref::<T>()
        && hit(t)
    {
        return Some(t.clone());
    }
    let mut c = w.first_child();
    while let Some(w) = c {
        if let Some(t) = find(&w, hit) {
            return Some(t);
        }
        c = w.next_sibling();
    }
    None
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn an_interrupted_macro_can_be_written_again_or_deleted() {
    let mut mock = Command::new(std::env::var("MOCK").expect("MOCK")).env("MOCK_STABLE", "1").spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let path = std::path::PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
    let req = |a: Vec<String>| client::request(&path, 1, &a, &mut |_| {}).unwrap();
    let slot = || commands::parse_profile_get(&req(commands::profile_get(0))).unwrap();
    let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
    let file = MacroFile { cycles: 4, interval_ms: 0, steps: vec![step] };
    let up = MacroUpload { slot: 0, index: 1, name: "Jump".into(), trigger: Output::P1, file };
    let mut config = Config::default();
    config.gamepad_mode = eightbitdo_proto::profile::GamepadMode::Windows;
    config.slots[0] = slot();
    let hidden = macros::upload_plan(&config, &up).unwrap().hidden;
    req(commands::profile_set(0, &hidden.slots[0]));
    req(commands::profile_activate(Some(0), true));

    adw::init().unwrap();
    let app = adw::Application::builder().application_id("test.macroincomplete").build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    ui::activate(&app);
    pump(3000);
    let win = app.windows().into_iter().next().expect("main window");
    let row = find(win.upcast_ref(), &|r: &adw::ActionRow| r.title() == "Profile 1: GTA").expect("a profile");
    ActionRowExt::activate(&row);
    pump(2000);
    let button = |tip: &str| {
        find(win.upcast_ref(), &|b: &gtk::Button| b.tooltip_text().is_some_and(|t| t == tip))
            .unwrap_or_else(|| panic!("no button {tip}"))
    };
    button("Write the macro again").emit_clicked();
    pump(500);
    let editor = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<adw::Window>().ok())
        .find(|w| w.title().is_some_and(|t| t == "Edit macro"))
        .expect("the editor");
    let name = find(editor.upcast_ref(), &|e: &adw::EntryRow| e.title() == "Name").expect("the name");
    let text = name.text();
    editor.destroy();
    pump(300);
    button("Delete the incomplete macro").emit_clicked();
    pump(300);
    let dialog = gtk::Window::list_toplevels()
        .into_iter()
        .find_map(|w| w.downcast::<adw::MessageDialog>().ok())
        .expect("confirmation");
    dialog.response("go");
    pump(3000);
    let left = slot().macros.incomplete().len();
    mock.kill().unwrap();
    mock.wait().unwrap();
    assert_eq!((text.as_str(), left), ("Jump", 0));
}
