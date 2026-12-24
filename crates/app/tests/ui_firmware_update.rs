//! GTK test of installing a firmware from the page Firmware, against the mock daemon and a server in this test: the
//! course, everything that can go wrong, and when it can be cancelled or closed. No file of the vendor is needed.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;
#[path = "../../proto/src/update/synthetic.rs"]
mod synthetic;

use adw::prelude::*;
use app::{App, find_in, pump};
use eightbitdo_proto::firmware::Target;
use eightbitdo_proto::update::{Known, sha256};
use eightbitdo4linux_app::versions::{TEST_FILES, TEST_SERVER};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Server {
    asked: Mutex<Vec<String>>,
    /// Sends something else than the file.
    wrong_file: AtomicBool,
    slow: AtomicBool,
}

const FILES: [(u16, u16, Target); 3] =
    [(0x6012, 109, Target::ControllerOnCable), (0x6012, 110, Target::ControllerOnCable), (0x6013, 106, Target::Dongle)];

fn serve() -> Arc<Server> {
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

struct Test(App);

impl Test {
    fn mock(&self, args: &[&str]) -> Value {
        self.0.request(["mock"].iter().chain(args).map(|a| (*a).to_owned()).collect())
    }

    fn window(&self) -> Option<adw::Window> {
        let all = gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<adw::Window>().ok());
        all.into_iter().find(|w| w.is_visible() && w.title().is_some_and(|t| t == "Firmware"))
    }

    fn shows(&self, text: &str) -> bool {
        self.window().is_some_and(|w| find_in::<gtk::Label>(w.upcast_ref(), |l| l.text().contains(text)).is_some())
    }

    fn wait(&self, text: &str) {
        for _ in 0..300 {
            if self.shows(text) {
                return;
            }
            pump(50);
        }
        panic!("never shows {text}, but {:?}", self.texts());
    }

    fn texts(&self) -> Vec<gtk::glib::GString> {
        let there = std::cell::RefCell::new(Vec::new());
        find_in::<gtk::Label>(self.window().expect("the window").upcast_ref(), |l| {
            there.borrow_mut().push(l.text());
            false
        });
        there.take()
    }

    fn button(&self, label: &str) -> Option<gtk::Button> {
        let w = self.window()?;
        find_in::<gtk::Button>(w.upcast_ref(), |b| b.label().is_some_and(|l| l == label))
    }

    fn can(&self, label: &str) -> bool {
        self.button(label).unwrap_or_else(|| panic!("no button {label}")).is_sensitive()
    }

    fn click(&self, label: &str) {
        self.button(label).unwrap_or_else(|| panic!("no button {label}")).emit_clicked();
        pump(50);
    }

    /// Opens the window from the menu of a part.
    fn choose(&self, part: &str, entry: usize) {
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

    fn installs(&self) -> u64 {
        self.mock(&["installs"]).as_u64().unwrap()
    }

    fn close(&self) {
        self.click("Close");
        pump(500);
        assert!(self.window().is_none());
    }
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn a_firmware_is_installed_and_every_way_out_is_clear() {
    let server = serve();
    let mut t = Test(App::start(None));
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    t.mock(&["pause", "60"]);
    dongle(&t);
    server.asked.lock().unwrap().clear();
    t.mock(&["version", "1.09"]);
    pump(1500);
    t.0.section("firmware");
    pump(500);

    // Offered only after the check, and only for the part that has a newer one.
    let update = || t.0.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == "Update\u{2026}"));
    assert!(update().is_none());
    t.0.click("Check");
    assert!(t.0.shows("1.10 available") && t.0.shows("Up to date"));
    update().expect("Update").emit_clicked();
    pump(500);
    for text in ["1.10 instead of 1.09", "support.8bitdo.com", "Connect the controller with its USB cable", "LB and RB"]
    {
        assert!(t.shows(text), "{text}");
    }
    assert!(!t.shows("not tried on a real"), "a controller was updated with it");
    assert_eq!(server.asked.lock().unwrap().len(), 2, "nothing is downloaded before Install");

    // The backup of the page Maintenance, over this window. An installation meanwhile would break it off and go on
    // without it.
    t.mock(&["delay", "1500"]);
    t.click("Back Up\u{2026}");
    assert!(t.shows("Backing up") && !t.can("Install") && !t.can("Back Up\u{2026}"));
    pump(2500);
    assert!(!t.can("Install"), "not before the file is saved");
    let file = std::path::PathBuf::from(std::env::var("XDG_DATA_HOME").unwrap()).join("before.json");
    app::choose_file(&file);
    assert!(t.shows("Backup saved.") && file.exists() && t.can("Install") && t.can("Back Up\u{2026}"));
    // One that fails must not block the installation for ever, or look like a backup.
    t.0.stop_daemon();
    t.click("Back Up\u{2026}");
    pump(1000);
    assert!(t.shows("No backup was saved.") && t.can("Install"));
    t.0.dialogs().iter().for_each(|d| d.close());
    t.0.start_daemon();
    t.mock(&["pause", "60"]);
    t.mock(&["version", "1.09"]);
    pump(6000);

    // Another file than the known one never gets to the daemon.
    server.wrong_file.store(true, Relaxed);
    t.click("Install");
    t.wait("The firmware was not downloaded");
    assert!(t.shows("is not the one that this app knows"));
    server.wrong_file.store(false, Relaxed);

    // Over the dongle it is not possible. With the cable it goes on from there, without another download.
    t.click("Try Again");
    t.wait("Not possible like this");
    assert!(t.shows("No controller found: connect exactly one with a USB cable"));
    let asked = server.asked.lock().unwrap().len();
    t.mock(&["cable"]);
    t.click("Check and Install");
    t.wait("Copying firmware 1.10 to the controller");
    assert!(t.button("Cancel").is_some_and(|b| b.is_sensitive()));

    // From here on there is no way out: no Cancel, and neither window closes.
    t.wait("Installing firmware 1.10");
    assert!(t.button("Cancel").is_none() && t.shows("Nothing can stop it now"));
    let w = t.window().unwrap();
    assert!(!w.is_deletable());
    w.close();
    t.0.win.close();
    pump(300);
    assert!(t.window().is_some() && t.0.win.is_visible());
    // The controller restarts; its page goes, the window stays.
    t.wait("The controller restarts");
    t.wait("Firmware 1.10 is installed");
    assert!(t.shows("Try both sticks, the triggers and the lights") && w.is_deletable());
    assert_eq!((t.installs(), server.asked.lock().unwrap().len()), (1, asked));
    assert!(server.asked.lock().unwrap().iter().all(|l| l.contains("/firmware/select?") || l.starts_with("GET /")));
    t.close();
    t.0.section("firmware");
    pump(1000);
    assert!(t.0.shows("1.10") && !t.0.shows("1.09"));

    // The same again and an older one are in the menu, and said to be that.
    t.choose("Controller", 0);
    assert!(t.shows("1.10 again") && t.shows("Leave the controller connected"));
    t.click("Cancel");
    pump(300);
    assert!(t.window().is_none());
    t.choose("Controller", 1);
    assert!(t.shows("1.09, which is older than the installed 1.10"));

    // Cancel during the download: nothing of it counts later.
    server.slow.store(true, Relaxed);
    t.click("Install");
    t.wait("Downloading");
    t.click("Cancel");
    assert!(t.shows("Cancelled"));
    pump(2000);
    assert!(t.shows("Cancelled"), "the late file changes nothing");
    server.slow.store(false, Relaxed);

    // Cancel during the checks, and while it copies. A cancel that the daemon could not use yet is sent again.
    t.click("Try Again");
    t.wait("Checking the controller");
    t.click("Cancel");
    t.wait("The controller keeps its old firmware");
    t.mock(&["early"]);
    t.click("Try Again");
    t.wait("Copying");
    t.click("Cancel");
    assert!(t.button("Cancel").is_none_or(|b| !b.is_sensitive()));
    t.wait("The controller keeps its old firmware");

    // Closing means the same, and the window goes when the daemon has stopped.
    t.click("Try Again");
    t.wait("Copying");
    t.window().unwrap().close();
    pump(1500);
    assert!(t.window().is_none() && t.installs() == 1);
    assert_eq!(t.0.request(vec!["firmware".into()])["controller"]["version"], "1.10");

    // The cable is pulled while it copies.
    t.choose("Controller", 1);
    t.click("Install");
    t.wait("Copying");
    t.mock(&["unplug"]);
    t.wait("Nothing was installed");
    assert!(t.shows("the connection broke") && t.button("Try Again").is_some());
    t.mock(&["plug"]);
    pump(1500);

    // Modified firmware is replaced only after a word of its own.
    t.mock(&["firmware", "modified"]);
    t.click("Try Again");
    t.wait("is not a known original of 8BitDo");
    assert_eq!(t.installs(), 1);
    t.click("Replace It");
    t.wait("Copying");
    t.click("Cancel");
    t.wait("which is not a known original");
    // And that goes wrong too: the way out is one click away.
    t.mock(&["update", "damaged"]);
    t.click("Try Again");
    t.wait("The firmware is damaged");
    assert!(t.shows("do not switch it off"));
    // Until something better is installed, nothing may send the user away: the controller may not start again.
    let warned = || {
        t.wait("Do not switch off the controller");
        assert!(t.shows("The firmware is still damaged") && !t.shows("old firmware"), "{:?}", t.texts());
    };
    t.click("Install Again");
    t.wait("Copying");
    assert!(t.shows("still damaged, and stays so if you cancel") && !t.shows("old firmware"));
    t.click("Cancel");
    warned();
    // Closing is no way around this text.
    t.click("Try Again");
    t.wait("Copying");
    t.window().unwrap().close();
    warned();
    t.click("Try Again");
    t.wait("Copying");
    t.mock(&["unplug"]);
    warned();
    t.click("Try Again");
    warned();
    assert!(t.shows("No controller found"));
    t.mock(&["plug"]);
    pump(1500);
    t.click("Check and Install");
    t.wait("Firmware 1.09 is installed");
    t.close();

    for (state, title) in [("bootloader", "The controller did not start"), ("unknown", "did not come back yet")] {
        pump(1500);
        t.choose("Controller", 1);
        t.mock(&["update", state]);
        t.click("Install");
        t.wait(title);
        assert!(t.button("Try Again").is_none(), "it may still install: {state}");
        assert!(t.shows("hold LB and RB"), "the first page with the way back is gone: {state}");
        t.close();
        t.mock(&["plug"]);
    }

    // The main window closes too, but not before the daemon has stopped.
    pump(1500);
    t.choose("Controller", 1);
    let before = t.installs();
    t.mock(&["update", "die"]);
    t.click("Install");
    t.wait("It is not known how this ended");
    assert!(t.shows("The installation had begun"), "never that nothing happened");
    assert!(t.shows("hold LB and RB"));
    t.close();
    t.0.stop_daemon();
    t.0.start_daemon();
    t.mock(&["cable"]);
    pump(5500);
    t.choose("Controller", 1);
    t.click("Install");
    t.wait("Copying");
    t.0.win.close();
    assert!(t.0.win.is_visible() && t.shows("Cancelling"));
    pump(1500);
    assert!(!t.0.win.is_visible() && t.window().is_none());
    assert!(before > 0 && t.installs() == 0);
}

/// Its controller has to be off, so the page that the window was opened from is gone.
fn dongle(t: &Test) {
    t.mock(&["version", "dongle", "1.04"]);
    t.choose("Dongle", 0);
    assert!(t.shows("1.06 instead of 1.04") && t.shows("switch the controller off"));
    assert!(t.shows("No way is known to repair a dongle") && !t.shows("LB and RB"));
    assert!(t.shows("not tried on a real dongle"), "it must not look like something proven");
    t.click("Install");
    t.wait("A controller is connected to the dongle: switch it off");
    assert_eq!(t.installs(), 0);
    t.mock(&["unplug"]);
    pump(1000);
    assert!(t.0.shows("Switch on your controller"));
    t.click("Check and Install");
    t.wait("Copying firmware 1.06 to the dongle");
    // Switched on too early.
    t.mock(&["plug"]);
    t.wait("a controller was switched on");
    t.mock(&["unplug"]);
    t.click("Try Again");
    t.wait("Firmware 1.06 is installed");
    assert!(t.shows("You can switch the controller on again") && t.installs() == 1);
    t.close();
    t.mock(&["plug"]);
    pump(1500);
}
