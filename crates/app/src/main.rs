use adw::prelude::*;
use eightbitdo4linux_app::ui;

const APP_ID: &str = "io.github.hellwand.EightBitDo4Linux";

fn main() -> gtk::glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(ui::activate);
    app.run()
}
