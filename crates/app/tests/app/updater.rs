//! The window that installs a firmware, and a server in the test in place of 8BitDo's.

use crate::app::{App, find_in, pump};
use adw::prelude::*;
use eightbitdo_proto::firmware::Target;
use eightbitdo_proto::update::{Known, sha256};
use eightbitdo4linux_app::versions::{TEST_FILES, TEST_SERVER};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[path = "../../../proto/src/update/synthetic.rs"]
mod synthetic;

#[derive(Default)]
pub struct Server {
    pub asked: Mutex<Vec<String>>,
    /// Sends something else than the file.
    pub wrong_file: AtomicBool,
    pub slow: AtomicBool,
}

const FILES: [(u16, u16, Target); 3] =
    [(0x6012, 109, Target::ControllerOnCable), (0x6012, 110, Target::ControllerOnCable), (0x6013, 106, Target::Dongle)];

pub fn serve() -> Arc<Server> {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    TEST_SERVER.set(base.clone()).unwrap();
    let known =
        |(pid, version, target)| Known { target, version, sha256: sha256(&synthetic::file(pid, version, 1)).leak() };
    assert!(TEST_FILES.set(FILES.map(known).into()).is_ok());
    let server = Arc::new(Server::default());
    let s = server.clone();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut b = [0; 4096];
            let n = c.read(&mut b).unwrap_or(0);
            let line = String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or_default().to_owned();
            let file = FILES.iter().find(|(pid, v, _)| line.starts_with(&format!("GET /{pid}-{v}.dat ")));
            let body = match file {
                Some((pid, v, _)) => {
                    if s.slow.load(Relaxed) {
                        std::thread::sleep(Duration::from_millis(1500));
                    }
                    synthetic::file(*pid, *v, if s.wrong_file.load(Relaxed) { 2 } else { 1 })
                }
                None => {
                    let (t, pid) = if line.contains("firmware_type=94&") { (94, 0x6012) } else { (95, 0x6013) };
                    let items = FILES.iter().filter(|f| f.0 == pid).map(|(_, v, _)| {
                        json!({"firmware_type": t, "file_version": format!("{}.{:02}", v / 100, v % 100), "beta": 0,
                            "fileURL": format!("{base}/{pid}-{v}.dat")})
                    });
                    json!({"code": 200, "data": items.collect::<Vec<_>>()}).to_string().into_bytes()
                }
            };
            s.asked.lock().unwrap().push(line);
            let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = c.write_all(&body);
        }
    });
    server
}

pub struct Test(pub App);

#[allow(dead_code)] // each test file uses its part
impl Test {
    pub fn mock(&self, args: &[&str]) -> Value {
        self.0.request(["mock"].iter().chain(args).map(|a| (*a).to_owned()).collect())
    }

    pub fn window(&self) -> Option<adw::Window> {
        let all = gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<adw::Window>().ok());
        all.into_iter().find(|w| w.is_visible() && w.title().is_some_and(|t| t == "Firmware"))
    }

    pub fn shows(&self, text: &str) -> bool {
        self.window().is_some_and(|w| find_in::<gtk::Label>(w.upcast_ref(), |l| l.text().contains(text)).is_some())
    }

    pub fn wait(&self, text: &str) {
        for _ in 0..300 {
            if self.shows(text) {
                return;
            }
            pump(50);
        }
        panic!("never shows {text}, but {:?}", self.texts());
    }

    pub fn texts(&self) -> Vec<gtk::glib::GString> {
        let there = std::cell::RefCell::new(Vec::new());
        find_in::<gtk::Label>(self.window().expect("the window").upcast_ref(), |l| {
            there.borrow_mut().push(l.text());
            false
        });
        there.take()
    }

    pub fn button(&self, label: &str) -> Option<gtk::Button> {
        let w = self.window()?;
        find_in::<gtk::Button>(w.upcast_ref(), |b| b.label().is_some_and(|l| l == label))
    }

    pub fn can(&self, label: &str) -> bool {
        self.button(label).unwrap_or_else(|| panic!("no button {label}")).is_sensitive()
    }

    pub fn click(&self, label: &str) {
        self.button(label).unwrap_or_else(|| panic!("no button {label}")).emit_clicked();
        pump(50);
    }

    /// Opens the window from the menu of a part.
    pub fn choose(&self, part: &str, entry: usize) {
        self.0.section("firmware");
        pump(500);
        let row = self.0.find::<adw::ActionRow>(|r| {
            r.title() == "Installed version"
                && r.ancestor(adw::PreferencesGroup::static_type())
                    .and_downcast::<adw::PreferencesGroup>()
                    .is_some_and(|g| g.title() == part)
        });
        let more = find_in::<gtk::MenuButton>(row.expect("a part").upcast_ref(), |_| true).expect("More");
        more.popup();
        more.activate_action(&format!("menu.a0-{entry}"), None).unwrap();
        more.popdown();
        pump(500);
    }

    pub fn installs(&self) -> u64 {
        self.mock(&["installs"]).as_u64().unwrap()
    }

    pub fn close(&self) {
        self.click("Close");
        pump(500);
        assert!(self.window().is_none());
    }
}
