use adw::prelude::*;
use eightbitdo4linux_app::ui;

use eightbitdo4linux_app::menu::APP_ID;

fn main() -> gtk::glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(ui::activate);
    app.run()
}
