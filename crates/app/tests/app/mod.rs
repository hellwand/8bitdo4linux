//! The whole app against the mock daemon, for the tests that go through the window like a user.

use adw::prelude::*;
use eightbitdo_proto::profile::Slot;
use eightbitdo4linux_app::{client, commands, library, model, ui};
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

pub fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        gtk::glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub struct App {
    pub win: gtk::Window,
    mock: Child,
    path: PathBuf,
    env: &'static [(&'static str, &'static str)],
}

impl Drop for App {
    fn drop(&mut self) {
        self.stop_daemon();
    }
}

#[allow(dead_code)] // each test file uses its part
impl App {
    /// Starts the daemon and the app; `file` is a profile that is only on this computer.
    pub fn start(file: Option<&str>) -> App {
        Self::start_with(file, &[])
    }

    /// [`App::start`] with settings for the mock daemon.
    pub fn start_with(file: Option<&str>, env: &'static [(&'static str, &'static str)]) -> App {
        if let Some(name) = file {
            let mut s = model::default_slot(0);
            s.name = eightbitdo_proto::profile::Name::new(name).unwrap();
            library::save(&library::dir(), &s, "2026-12-01").unwrap();
        }
        let mock = Self::daemon(env);
        let path = PathBuf::from(std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap());
        adw::init().unwrap();
        let app = adw::Application::builder().application_id("test.app").build();
        app.register(gtk::gio::Cancellable::NONE).unwrap();
        ui::activate(&app);
        pump(3000);
        let win = app.windows().into_iter().next().expect("main window");
        App { win, mock, path, env }
    }

    fn daemon(env: &[(&str, &str)]) -> Child {
        let mut mock = Command::new(std::env::var("MOCK").expect("MOCK"));
        let mock = mock.env("MOCK_STABLE", "1").envs(env.iter().copied()).spawn().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        mock
    }

    pub fn stop_daemon(&mut self) {
        self.mock.kill().unwrap();
        self.mock.wait().unwrap();
    }

    pub fn start_daemon(&mut self) {
        self.mock = Self::daemon(self.env);
    }

    pub fn request(&self, args: commands::Args) -> Value {
        client::request(&self.path, 1, &args, &mut |_| {}).unwrap()
    }

    /// What the controller holds in a slot.
    pub fn stored(&self, slot: usize) -> Slot {
        commands::parse_profile_get(&self.request(commands::profile_get(slot))).unwrap()
    }

    /// Everything the controller holds, with the count of the writes.
    pub fn controller(&self) -> (Value, Value) {
        let state = self.request(vec!["status".into()]);
        (self.request(commands::profile_get_all()), state["devices"][0]["profiles"].clone())
    }

    /// The first visible widget of a kind for which `f` is true.
    pub fn find<T: IsA<gtk::Widget>>(&self, f: impl Fn(&T) -> bool) -> Option<T> {
        fn walk<T: IsA<gtk::Widget>>(w: &gtk::Widget, f: &dyn Fn(&T) -> bool) -> Option<T> {
            if let Some(t) = w.downcast_ref::<T>()
                && w.is_mapped()
                && f(t)
            {
                return Some(t.clone());
            }
            let mut c = w.first_child();
            while let Some(w) = c {
                if let Some(t) = walk(&w, f) {
                    return Some(t);
                }
                c = w.next_sibling();
            }
            None
        }
        walk(self.win.upcast_ref(), &f)
    }

    pub fn shows(&self, text: &str) -> bool {
        self.find::<gtk::Label>(|l| l.text().contains(text)).is_some()
    }

    /// Opens a profile with a click on its row.
    pub fn open(&self, title: &str) {
        let row = self.find::<adw::ActionRow>(|r| r.title() == title).unwrap_or_else(|| panic!("no row {title}"));
        assert!(row.is_activatable(), "{title} can be opened");
        ActionRowExt::activate(&row);
        pump(1500);
    }

    /// Selects a page in the sidebar.
    pub fn section(&self, key: &str) {
        let row = self.find::<gtk::ListBoxRow>(|r| r.widget_name() == key).unwrap_or_else(|| panic!("no page {key}"));
        row.parent().and_downcast::<gtk::ListBox>().unwrap().select_row(Some(&row));
        pump(400);
    }

    /// Moves the first slider of a page.
    pub fn edit(&self, key: &str) -> f64 {
        self.section(key);
        let s = self.find::<gtk::Scale>(|_| true).expect("a slider");
        let new = if s.value() > 2.0 { s.value() - 1.0 } else { s.value() + 1.0 };
        s.set_value(new);
        pump(200);
        new
    }

    pub fn slider(&self, key: &str) -> f64 {
        self.section(key);
        self.find::<gtk::Scale>(|_| true).expect("a slider").value()
    }

    pub fn click(&self, label: &str) {
        let b = self.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == label));
        b.unwrap_or_else(|| panic!("no button {label}")).emit_clicked();
        pump(1500);
    }

    /// The button "Put on controller" of the opened profile.
    pub fn put_button(&self) -> gtk::MenuButton {
        let b = self.find::<gtk::MenuButton>(|b| b.label().is_some_and(|l| l == "Put on controller"));
        b.expect("Put on controller")
    }

    /// Chooses a slot in its menu.
    pub fn put(&self, slot: usize) {
        let b = self.put_button();
        b.popup();
        b.activate_action(&format!("menu.a0-{slot}"), None).unwrap();
        b.popdown();
    }

    pub fn back(&self) {
        let b = self.find::<gtk::Button>(|b| b.tooltip_text().is_some_and(|t| t == "Back to profiles"));
        b.expect("Back").emit_clicked();
        pump(800);
    }

    /// The open dialogs.
    pub fn dialogs(&self) -> Vec<adw::MessageDialog> {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::MessageDialog>().ok())
            .filter(|d| d.is_visible())
            .collect()
    }

    /// The question about unsaved edits: there must be exactly one.
    pub fn answer(&self, response: &str) -> String {
        let d = self.dialogs();
        assert_eq!(d.len(), 1, "one dialog");
        let text = format!("{} {}", d[0].heading().unwrap_or_default(), d[0].body());
        d[0].response(response);
        d[0].close();
        pump(3000);
        text
    }
}
