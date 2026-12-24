//! `8bitdo4linux backup` and `restore` against the mock daemon.

#[path = "../../app/examples/mock_daemon.rs"]
#[allow(dead_code)]
mod mock;

use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{ENDLESS, Output, STOP_ENDLESS};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::Command;

struct Controller {
    dir: PathBuf,
}

impl Drop for Controller {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Controller {
    fn new(name: &str) -> Controller {
        let dir = std::env::temp_dir().join(format!("8bd-backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let l = UnixListener::bind(dir.join("s.sock")).unwrap();
        std::thread::spawn(move || mock::run(l));
        let c = Controller { dir };
        c.ask(&["mock", "pause", "0"]);
        c
    }

    fn ask(&self, args: &[&str]) -> Value {
        let mut s = UnixStream::connect(self.dir.join("s.sock")).unwrap();
        writeln!(s, "{}", json!({"id": 1, "args": args})).unwrap();
        let answers = BufReader::new(s).lines().map(|l| serde_json::from_str::<Value>(&l.unwrap()).unwrap());
        let v = answers.into_iter().find(|v| v.get("ok").is_some()).unwrap();
        assert_eq!(v["ok"], true, "{args:?}: {v}");
        v["result"].clone()
    }

    fn upload(&self, slot: u8, index: u8, n: usize) {
        let step = MacroStep { ms: 50 + n as u16, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
        let file = MacroFile { cycles: 0, interval_ms: 7, steps: vec![step; n] };
        let up = MacroUpload { slot, index, name: format!("m{n}"), trigger: Output::P1, file };
        self.ask(&["macro", "upload", &serde_json::to_string(&up).unwrap()]);
    }

    /// Runs the command line in the folder of the test: success, and what it says.
    fn run(&self, args: &[&str]) -> (bool, String) {
        // The mock daemon gets a second controller after some seconds.
        self.run_exactly(&[args, &["--device", "A1B2C3D4E5"]].concat())
    }

    fn run_exactly(&self, args: &[&str]) -> (bool, String) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_8bitdo4linux"));
        c.current_dir(&self.dir).env("XDG_DATA_HOME", self.dir.join("data"));
        let o = c.arg("--socket").arg("s.sock").args(args).output().unwrap();
        let text = [o.stdout, o.stderr].concat();
        (o.status.success(), String::from_utf8(text).unwrap())
    }

    fn ok(&self, args: &[&str]) -> String {
        let (ok, text) = self.run(args);
        assert!(ok, "{args:?}: {text}");
        text
    }

    fn refused(&self, args: &[&str], says: &str) -> String {
        let (ok, text) = self.run(args);
        assert!(!ok && text.contains(says), "{args:?}: {text}");
        text
    }

    /// Everything a backup should have, without the times and counters.
    fn contents(&self) -> Value {
        let file = self.dir.join("now.json");
        let _ = std::fs::remove_file(&file);
        self.ok(&["backup", "now.json"]);
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        v["saved"].take();
        v
    }

    fn copies(&self) -> Vec<PathBuf> {
        let dir = std::fs::read_dir(self.dir.join("data/8bitdo4linux/backups"));
        dir.map_or_else(|_| vec![], |d| d.map(|e| e.unwrap().path()).collect())
    }

    /// Other profiles, another active one, another effect.
    fn change_everything(&self) {
        let mut racing = self.ask(&["profile", "get", "1"])["profile"].clone();
        racing["macros"]["marker"] = json!(0);
        self.ask(&["profile", "set", "2", &racing.to_string()]);
        self.ask(&["settings", "set", "0", r#"{"name":"Other","sticks":{"left_start":44}}"#]);
        self.upload(0, 0, 9);
        self.upload(0, 3, 8);
        self.ask(&["profile", "delete", "1"]);
        self.ask(&["settings", "led", "off"]);
        self.ask(&["profile", "activate", "2"]);
    }
}

#[test]
fn everything_comes_back_from_the_file() {
    let c = Controller::new("roundtrip");
    c.upload(0, 0, 3);
    c.upload(0, 2, 5);
    c.upload(1, 1, 200);
    let text = c.ok(&["backup", "all.json"]);
    assert!(text.contains("not in the file: pairings, calibration"), "{text}");
    let before = c.contents();
    let files = || std::fs::read_dir(&c.dir).unwrap().count();
    let (count, bytes) = (files(), std::fs::read(c.dir.join("all.json")).unwrap());
    c.refused(&["backup", "all.json"], "exists already");
    assert_eq!((files(), std::fs::read(c.dir.join("all.json")).unwrap()), (count, bytes), "nothing is left behind");

    c.change_everything();
    let changed = c.contents();
    // Neither a look nor a forgotten --confirm writes anything.
    let state = c.ask(&["status"])["devices"][0]["profiles"].clone();
    let list = c.ok(&["restore", "all.json", "--dry-run"]);
    for line in [
        r#"slot 0: "Other" with 3 macros is replaced by "GTA" with 2 macros"#,
        r#"slot 1: (empty) is replaced by "Racing" with 1 macro"#,
        r#"slot 2: "Racing" is replaced by (empty)"#,
        "active: slot 2 -> slot 0",
        "LED effect: Off -> Hotwheel",
    ] {
        assert!(list.contains(line), "{line}: {list}");
    }
    c.refused(&["restore", "all.json"], "add --confirm");
    assert_eq!(c.ask(&["status"])["devices"][0]["profiles"], state);
    assert!(c.copies().is_empty());

    c.ok(&["restore", "all.json", "--confirm"]);
    assert_eq!(c.contents(), before);
    assert_eq!(c.ask(&["status"])["devices"][0]["profiles"]["active_saved"], true);

    // What was replaced can be restored in the same way; what is there already needs no copy.
    let copy = c.copies().remove(0);
    c.ok(&["restore", copy.to_str().unwrap(), "--confirm", "--no-copy"]);
    assert_eq!(c.contents(), changed);
    let text = c.ok(&["restore", copy.to_str().unwrap(), "--confirm"]);
    assert!(text.contains("slot 0: \"Other\" with 3 macros stays as it is"), "{text}");
    assert_eq!(c.copies().len(), 1);
}

/// Whichever command does not get through: the text names what is done and what is not, and the same
/// command again repairs it.
#[test]
fn an_interrupted_restore_says_what_is_done_and_can_be_repeated() {
    let c = Controller::new("interrupted");
    c.upload(0, 0, 3);
    c.upload(0, 2, 5);
    c.ok(&["backup", "all.json"]);
    let before = c.contents();
    let restore = ["restore", "all.json", "--confirm", "--no-copy"];
    let mut done = 0;
    for n in 0.. {
        c.change_everything();
        c.ask(&["mock", "cut", &n.to_string()]);
        let (ok, text) = c.run(&restore);
        c.ask(&["mock", "cut", "off"]);
        if ok {
            done = n;
            break;
        }
        // None; slot 0 twice, two macros; slot 1 twice; slot 2 deleted; the effect; the active one.
        let (slots, broken) = match n {
            0 => ("slot 0, 1, 2: still as before", None),
            // The first command for a slot was refused: it can also have got through halfway.
            1 => ("slot 0: empty, or still as before\n  slot 1, 2: still as before", None),
            2..5 => ("slot 1, 2: still as before", Some(0)),
            5 => ("slot 0: restored\n  slot 1: empty, or still as before", None),
            6 => ("slot 0: restored", Some(1)),
            7 => ("slot 0, 1: restored\n  slot 2: empty, or still as before", None),
            _ => ("slot 0, 1, 2: restored", None),
        };
        assert!(text.contains(slots) && text.contains("again to repair it"), "{n}: {text}");
        assert_eq!(text.contains("NOT complete"), broken.is_some(), "{n}: {text}");
        if let Some(b) = broken {
            assert!(text.contains(&format!("slot {b}: NOT complete")), "{n}: {text}");
            let p = c.ask(&["profile", "get", "all"]);
            let macros = &p["slots"][b]["macros"]["records"];
            // Empty, or a macro without steps where its steps are missing.
            let empty = p["slots"][b]["marker"] != 0x2020_0911;
            let has = |i: usize| macros[i]["max_steps"] != 0;
            match (b, n) {
                (0, 3) => assert!(!empty && !has(0) && !has(2) && macros[0]["cycles_num"] == ENDLESS, "{n}: {macros}"),
                (0, 4) => assert!(!empty && has(0) && !has(2) && macros[2]["cycles_num"] == ENDLESS, "{n}: {macros}"),
                (0, 2) | (1, 6) => assert!(empty, "{n}"),
                _ => {}
            }
        }
        c.ok(&restore);
        assert_eq!(c.contents(), before, "{n}");
    }
    assert_eq!(done, 10);
}

#[test]
fn bluetooth_leaves_the_macros_out_and_says_so() {
    let c = Controller::new("bluetooth");
    c.upload(0, 0, 3);
    c.upload(0, 2, 5);
    c.upload(1, 1, 4);
    c.ok(&["backup", "radio.json"]);
    c.ask(&["mock", "switch"]);
    let text = c.ok(&["backup", "bt.json"]);
    assert!(text.contains(r#"macro "m3" of slot 0 is NOT in the file"#) && text.contains("at 2.4G"), "{text}");

    // Macros that no copy can have are named before anything is written.
    c.ask(&["settings", "set", "0", r#"{"sticks":{"left_start":44}}"#]);
    let text = c.refused(&["restore", "bt.json"], "add --confirm");
    let reason = "macros can only be read and saved while";
    assert!(text.contains("    its macros \"m3\", \"m5\" will be lost and cannot be copied\n"), "{text}");
    assert!(text.contains("    without the macros \"m3\", \"m5\" (not in the backup)\n"), "{text}");
    assert_eq!(text.matches(reason).count(), 1, "{text}");
    // Slot 1 keeps its macro.
    assert!(!text.contains("\"m4\"") && text.contains("LED effect: Hotwheel stays\n"), "{text}");
    // The profiles there are others than the backup is of.
    c.ask(&["profile", "delete", "0"]);
    let rev = || c.ask(&["status"])["devices"][0]["profiles"]["rev"].clone();
    let now = rev();
    let text = c.refused(&["restore", "radio.json", "--confirm"], "--other-store");
    // Each slot names its macros in one line; the reason is the same for all and comes once.
    assert!(text.contains("    without the macros \"m3\", \"m5\"\n"), "{text}");
    assert_eq!(text.matches(reason).count(), 1, "{text}");
    assert_eq!(rev(), now);
    c.ask(&["profile", "delete", "1"]);
    // Why: "restored and verified" alone reads as if the macros were there too. Also when nothing is left to do.
    for first in [true, false] {
        let text = c.ok(&["restore", "radio.json", "--confirm", "--other-store"]);
        assert!(text.contains("restored without 3 macros (named above); the rest is verified"), "{text}");
        assert_eq!(text.contains("slot 0: \"GTA\" stays as it is\n    without the macros"), !first, "{text}");
    }
    let p = c.ask(&["profile", "get", "0"])["profile"].clone();
    assert_eq!((&p["name"], &p["macros"]["total_cnt"]), (&json!("GTA"), &json!(0)), "no macro is left half done");

    // The one from here says what it lacks, also later at 2.4G.
    let text = c.ok(&["restore", "bt.json", "--dry-run"]);
    assert!(!text.contains("switch"), "{text}");
    c.ask(&["mock", "switch"]);
    let text = c.ok(&["restore", "bt.json", "--dry-run"]);
    assert!(text.contains("for Bluetooth, but the switch on the controller is at the one for 2.4 GHz"), "{text}");
}

/// Why: a macro without end that is playing goes on in the steps that a restore writes or erases.
#[test]
fn a_restore_asks_to_stop_a_macro_without_end() {
    let c = Controller::new("endless");
    c.upload(0, 0, 3);
    c.ok(&["backup", "all.json"]);
    let asks = || c.ok(&["restore", "all.json", "--dry-run"]).contains(STOP_ENDLESS);
    assert!(!asks(), "no profile is written");
    // Whichever profile is written, and also at BT, where the macros cannot be read.
    c.ask(&["settings", "set", "1", r#"{"sticks":{"left_start":44}}"#]);
    assert!(asks());
    c.ask(&["mock", "switch"]);
    assert!(asks());
    c.ask(&["mock", "switch"]);
    c.ask(&["profile", "delete", "0"]);
    assert!(!asks(), "only the backup has such a macro");
}

/// Why: another controller can take the place of the only one at any time. What is left of the restore must
/// not go to it: it was neither compared nor saved.
#[test]
fn without_device_everything_goes_to_the_controller_that_was_found_first() {
    let c = Controller::new("device");
    c.upload(0, 0, 3);
    c.ok(&["backup", "all.json"]);
    let before = c.contents();
    c.change_everything();
    c.ask(&["mock", "several"]);
    for args in [&["backup", "other.json"][..], &["restore", "all.json", "--confirm"]] {
        let (ok, text) = c.run_exactly(args);
        assert!(ok, "{args:?}: {text}");
    }
    assert_eq!(c.contents(), before);
}

/// Why: an empty file under the name that was asked for looks like a backup, and trying again is refused.
#[test]
fn a_backup_that_is_killed_while_writing_does_not_take_the_name() {
    let c = Controller::new("killed");
    // More than 1 KiB in one file ends the process.
    let limited = r#"ulimit -c 0; ulimit -f 1; exec "$0" --socket s.sock backup all.json --device A1B2C3D4E5"#;
    let mut sh = Command::new("bash");
    let o = sh.args(["-c", limited, env!("CARGO_BIN_EXE_8bitdo4linux")]).current_dir(&c.dir).output().unwrap();
    assert_eq!(std::os::unix::process::ExitStatusExt::signal(&o.status), Some(nix::libc::SIGXFSZ), "{o:?}");
    assert!(!c.dir.join("all.json").exists());
    c.ok(&["backup", "all.json"]);
    c.ok(&["restore", "all.json", "--dry-run"]);
}

#[test]
fn nothing_is_written_from_a_bad_file_or_without_the_copy() {
    let c = Controller::new("bad");
    c.ok(&["backup", "all.json"]);
    let text = std::fs::read_to_string(c.dir.join("all.json")).unwrap();
    std::fs::write(c.dir.join("half.json"), &text[..text.len() / 2]).unwrap();
    std::fs::write(c.dir.join("new.json"), text.replace("\"version\": 1", "\"version\": 2")).unwrap();
    c.change_everything();
    let rev = || c.ask(&["status"])["devices"][0]["profiles"]["rev"].clone();
    let before = rev();
    c.refused(&["restore", "half.json", "--confirm"], "damaged");
    c.refused(&["restore", "new.json", "--confirm"], "newer version");
    c.refused(&["restore", "none.json", "--confirm"], "none.json");
    std::fs::write(c.dir.join("data"), "in the way").unwrap();
    c.refused(&["restore", "all.json", "--confirm"], "nothing changed, because no copy");
    assert_eq!(rev(), before);
    // A folder that is not there, and a link to nowhere.
    c.refused(&["backup", "no/all.json"], "no/all.json");
    std::os::unix::fs::symlink("elsewhere.json", c.dir.join("link.json")).unwrap();
    c.refused(&["backup", "link.json"], "exists already");
    assert!(!c.dir.join("elsewhere.json").exists());
}
