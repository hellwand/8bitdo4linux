//! GTK regression test: losing the daemon while a controller's page is open must not crash when
//! animations are off (libadwaita then emits `hidden` inside the pop).
//!
//! Needs a display and the mock daemon, so it is ignored by default:
//! `cargo build -p eightbitdo4linux-app --example mock_daemon`, then under weston
//! `MOCK=target/debug/examples/mock_daemon EIGHTBITDO4LINUX_SOCKET=/some/dir/s.sock \
//!  cargo test -p eightbitdo4linux-app --test ui_unplug -- --ignored`

use adw::prelude::*;
use std::cell::{Cell, RefCell};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

#[test]
#[ignore = "needs a display and the mock daemon"]
fn daemon_loss_with_an_open_page_does_not_crash() {
    let mock = Command::new(std::env::var("MOCK").expect("MOCK")).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let mock = RefCell::new(Some(mock));
    let survived = Rc::new(Cell::new(false));
    let app = adw::Application::builder()
        .application_id("io.github.hellwand.EightBitDo4Linux.Test")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let done = survived.clone();
    app.connect_activate(move |app| {
        gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
        eightbitdo4linux_app::ui::activate(app);
        let mut m = mock.borrow_mut().take().unwrap();
        gtk::glib::timeout_add_local_once(Duration::from_secs(3), move || {
            m.kill().unwrap();
            m.wait().unwrap();
        });
        let (app, done) = (app.clone(), done.clone());
        gtk::glib::timeout_add_local_once(Duration::from_secs(6), move || {
            done.set(true);
            app.active_window().unwrap().destroy();
            app.quit();
        });
    });
    app.run_with_args::<&str>(&[]);
    assert!(survived.get());
}
