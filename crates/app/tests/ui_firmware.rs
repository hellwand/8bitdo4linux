//! GTK test of the Firmware page: versions, the comparison with the original, the check for a newer version
//! against a server in this test, and what happens when something is missing or goes away meanwhile.
//!
//! Needs a display and the mock daemon; run it like `ui_unplug`.

mod app;

use adw::prelude::*;
use app::{App, pump};
use eightbitdo4linux_app::versions::TEST_SERVER;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Answers every request with the list for its type, after a pause. `fail`: with an error instead.
#[derive(Default)]
struct Server {
    asked: AtomicU64,
    pause: AtomicU64,
    fail: Mutex<bool>,
}

fn list(firmware_type: u32, versions: &[&str]) -> Value {
    let item = |v: &&str| {
        json!({"created_at": "2026-12-01", "firmware_type": firmware_type, "file_version": v, "beta": 0,
            "readme_en": format!("1. <b>Fixed</b> & new in {v}."), "something_new": [1]})
    };
    json!({"code": 200, "message": "", "data": versions.iter().map(item).collect::<Vec<_>>()})
}

fn serve() -> Arc<Server> {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    TEST_SERVER.set(format!("http://{}", l.local_addr().unwrap())).unwrap();
    let server = Arc::new(Server::default());
    let s = server.clone();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut b = [0; 4096];
            let n = c.read(&mut b).unwrap_or(0);
            s.asked.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(s.pause.load(Ordering::Relaxed)));
            let body = if String::from_utf8_lossy(&b[..n]).contains("firmware_type=94&") {
                list(94, &["1.09", "1.11", "1.10"])
            } else {
                list(95, &["1.06", "1.04"])
            };
            let status = if *s.fail.lock().unwrap() { "503 Busy" } else { "200 OK" };
            let body = body.to_string();
            let _ = write!(c, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    server
}

#[test]
#[ignore = "needs a display and the mock daemon"]
fn the_firmware_page_tells_versions_original_and_newer_ones() {
    let server = serve();
    let asked = || server.asked.load(Ordering::Relaxed);
    let mut app = App::start(None);
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    let mock = |app: &App, args: &[&str]| {
        app.request(["mock"].iter().chain(args).map(|a| (*a).to_owned()).collect());
        pump(2000);
    };

    // Nothing is asked before the button is pressed, and the page says who will be.
    app.section("firmware");
    pump(500);
    for text in ["Dongle", "1.10", "1.06", "Not compared yet", "Not checked yet", "Asks support.8bitdo.com"] {
        assert!(app.shows(text), "{text}");
    }

    app.click("Compare");
    assert!(app.shows("Matches the original 1.10") && app.shows("Matches the original 1.06"));
    mock(&app, &["firmware", "modified"]);
    app.click("Compare");
    assert!(app.shows("Differs from the original 1.10") && app.shows("Matches the original 1.06"));
    assert_eq!(asked(), 0, "nothing was asked on the internet");

    // The state gets the version only after the comparison: the result stays.
    mock(&app, &["version", "unknown"]);
    assert!(app.shows("Unknown") && !app.shows("1.10") && !app.shows("the original 1"));
    app.click("Compare");
    mock(&app, &["version", "known"]);
    assert!(app.shows("Differs from the original 1.10") && app.shows("Matches the original 1.06"));

    // The text of the server is text, not markup.
    app.click("Check");
    assert!(app.shows("1.11 available") && app.shows("Up to date"));
    assert!(app.shows("Release notes of 1.11 (2026-12-01)") && app.shows("1. <b>Fixed</b> & new in 1.11."));
    assert!(app.shows("Release notes of 1.06"));
    assert_eq!(asked(), 2, "one list each");
    // Newer than the app: there is no file that it could tell from another one.
    let update = |app: &App| app.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == "Update\u{2026}")).is_some();
    assert!(app.shows("does not know it yet") && !update(&app));
    assert!(app.shows("Differs from the original 1.10"), "that is still known");

    // A failed check leaves no old result.
    *server.fail.lock().unwrap() = true;
    app.click("Check");
    assert!(app.shows("answered with an error (503)") && !app.shows("1.11 available") && app.shows("Not checked yet"));
    *server.fail.lock().unwrap() = false;

    // The controller goes while the server is still asked.
    server.pause.store(1500, Ordering::Relaxed);
    app.click("Check");
    mock(&app, &["unplug"]);
    pump(2500);
    assert!(app.shows("Switch on your controller"));

    // Back on the cable: no dongle, and what was found out before is not claimed again.
    server.pause.store(0, Ordering::Relaxed);
    mock(&app, &["cable"]);
    mock(&app, &["plug"]);
    app.section("firmware");
    pump(500);
    assert!(app.shows("1.10") && app.shows("Not compared yet") && !app.shows("Dongle") && !app.shows("1.06"));
    app.click("Compare");
    assert!(app.shows("Differs from the original 1.10") && !app.shows("1.06"));
    app.click("Check");
    assert!(app.shows("1.11 available") && !app.shows("1.06"));

    // The daemon goes during the comparison.
    let compare = app.find::<gtk::Button>(|b| b.label().is_some_and(|l| l == "Compare")).unwrap();
    compare.emit_clicked();
    pump(200);
    app.stop_daemon();
    pump(2000);
    assert!(app.shows("Daemon not running"));

    // One that does not know the command: the version from its state, and nothing that cannot work.
    app.env = &[("MOCK_NO_FIRMWARE", "1")];
    app.start_daemon();
    pump(5500);
    app.section("firmware");
    pump(500);
    assert!(app.shows("1.10") && app.shows("Dongle") && app.shows("Unknown"));
    assert!(!app.shows("Compare") && !app.shows("Original firmware"));
    assert!(app.find::<gtk::MenuButton>(|b| b.tooltip_text().is_some_and(|t| t == "More")).is_none());
    app.click("Check");
    assert!(app.shows("1.11 available") && app.shows("The newest is 1.06"));
}
