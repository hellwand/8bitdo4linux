use adw::prelude::*;
use eightbitdo4linux_app::ui;

use eightbitdo4linux_app::menu::APP_ID;

fn main() -> gtk::glib::ExitCode {
    // Every window's Wayland app id: dialogs and windows outside the application (About, Shortcuts,
    // calibration) otherwise carry the binary name, and window-manager rules for the app miss them.
    gtk::glib::set_prgname(Some(APP_ID));
    gtk::glib::set_application_name("8BitDo4Linux");
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(ui::activate);
    app.run()
}
