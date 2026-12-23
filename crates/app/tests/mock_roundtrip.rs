//! Every contract command against the example mock daemon (same process, real socket): the
//! client request builders, the reply parsers and the mock's argument validation together.

#[path = "../examples/mock_daemon.rs"]
#[allow(dead_code)]
mod mock;

use eightbitdo_proto::macros::MacroFile;
use eightbitdo_proto::profile::{GamepadMode, LedEffect, MotionTarget, Output, Slot};
use eightbitdo4linux_app::client::{self, JobMsg, Progress, RpcError};
use eightbitdo4linux_app::commands as c;
use eightbitdo4linux_app::model;
use serde_json::{Value, json};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

struct Server {
    path: PathBuf,
}

impl Server {
    fn start() -> Server {
        let dir = std::env::temp_dir().join(format!(
            "8bd-mock-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.sock");
        let l = UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || mock::run(l));
        Server { path }
    }
    fn call(&self, args: c::Args) -> Result<Value, RpcError> {
        client::request(&self.path, NEXT.fetch_add(1, Ordering::Relaxed), &args, &mut |_| {})
    }
    fn ok(&self, args: c::Args) -> Value {
        self.call(args).unwrap_or_else(|e| panic!("{e:?}"))
    }
    fn code(&self, args: c::Args) -> String {
        match self.call(args) {
            Err(RpcError::Remote(e)) => e.code.unwrap_or_default(),
            other => panic!("expected an error, got {other:?}"),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.path.parent().unwrap());
    }
}

fn jump() -> MacroFile {
    MacroFile::parse_ini(include_bytes!("../../proto/tests/fixtures/jump.ini")).unwrap()
}

/// Trying out settings is no flash commit each; any save takes them along.
#[test]
fn live_settings_are_committed_with_the_next_save() {
    let s = Server::start();
    let device = || s.ok(vec!["status".into()])["devices"][0].clone();
    let set = |speed: u8| c::settings_set(0, &json!({"hotwheel": {"speed": speed}}));
    for n in [2, 3] {
        assert_eq!(s.ok(c::live(set(n)))["saved"], false);
    }
    assert_eq!((c::unsaved(&device()["profiles"]), &device()["mock_commits"]), (Some(true), &json!(0)));
    let r = s.ok(set(3));
    assert_eq!((&r["plan"], &r["saved"]), (&json!("empty"), &json!(true)));
    assert_eq!((c::unsaved(&device()["profiles"]), &device()["mock_commits"]), (Some(false), &json!(1)));
}

#[test]
fn list_get_active_and_led() {
    let s = Server::start();
    let l = c::parse_profile_list(&s.ok(c::profile_list())).unwrap();
    assert_eq!(l.gamepad_mode, GamepadMode::Windows);
    assert!(l.slots[0].valid && l.slots[1].valid && !l.slots[2].valid);
    assert_eq!(l.slots[1].name.as_deref(), Some("Racing"));
    assert_eq!(c::parse_active(&s.ok(c::profile_active())), Some(0));
    let p = c::parse_profile_get(&s.ok(c::profile_get(1))).unwrap();
    assert_eq!(p.name.text().as_deref(), Some("Racing"));
    assert_eq!(c::parse_led(&s.ok(c::led_get())).unwrap(), LedEffect::Hotwheel);
    s.ok(c::led_set(LedEffect::Custom));
    assert_eq!(c::parse_led(&s.ok(c::led_get())).unwrap(), LedEffect::Custom);
}

#[test]
fn settings_patches_of_every_page_apply_and_read_back() {
    let s = Server::start();
    let mut outs = c::parse_profile_get(&s.ok(c::profile_get(0))).unwrap().map.outputs;
    outs[0] = Output::TurboAuto;
    let w = c::parse_write_result(
        &s.ok(c::settings_set(0, &model::buttons_patch(&outs, &model::bindings(&model::default_slot(0))))),
    )
    .unwrap();
    assert_eq!(w.plan, "partial");
    assert!(w.verified);
    assert!(!w.writes.is_empty());
    let mut patch =
        model::sticks_patch(model::StickRanges { left_start: 30, left_end: 120, right_start: 5, right_end: 128 });
    patch.as_object_mut().unwrap().extend(model::special_patch(0x81).as_object().unwrap().clone());
    s.ok(c::settings_set(0, &patch));
    s.ok(c::settings_set(0, &model::rumble_patch(3, 5)));
    s.ok(c::settings_set(0, &model::name_patch("Renamed")));
    let mut light = model::Lighting::of(&model::default_slot(0));
    light.single = [(10, 20, 30); eightbitdo_proto::profile::LED_COUNT];
    s.ok(c::settings_set(0, &model::lighting_patch(&light)));
    s.ok(c::settings_set(
        0,
        &model::motion_patch(model::MotionSettings {
            on: true,
            target: MotionTarget::LeftStick,
            method: eightbitdo_proto::profile::MotionMethod::Toggle,
            button: Output::Lt,
            sensitivity: 3,
            dead_zone: 55,
        }),
    ));
    let p: Slot = c::parse_profile_get(&s.ok(c::profile_get(0))).unwrap();
    assert_eq!(p.map.outputs[0], Output::TurboAuto);
    assert_eq!((p.sticks.left_start, p.sticks.left_end, p.sticks.right_start), (30, 120, 5));
    assert_eq!(p.special.features, 0x81);
    assert_eq!(eightbitdo_proto::profile::Rumble::value_to_level(p.rumble.left), 3);
    assert_eq!(p.name.text().as_deref(), Some("Renamed"));
    assert_eq!(p.single.colours[23].rgb(), (10, 20, 30));
    assert_eq!((p.motion.sensitivity, p.motion.dead_zone, p.motion.target), (3, 55, MotionTarget::LeftStick));
    // Setting the same thing again changes nothing.
    let w = c::parse_write_result(&s.ok(c::settings_set(0, &model::name_patch("Renamed")))).unwrap();
    assert_eq!(w.plan, "empty");
}

#[test]
fn bad_arguments_are_refused_like_the_contract_says() {
    let s = Server::start();
    assert_eq!(s.code(c::profile_get(3)), "bad_args");
    assert_eq!(s.code(vec!["profile".into(), "get".into(), "x".into()]), "bad_args");
    assert_eq!(s.code(c::settings_set(0, &json!({"sticks": {"left_start": 200}}))), "bad_args");
    assert_eq!(s.code(c::settings_set(0, &json!({"sticks": {"left_start": 100, "left_end": 50}}))), "bad_args");
    assert_eq!(s.code(c::settings_set(0, &json!({"motion": {"sensitivity": 11}}))), "bad_args");
    assert_eq!(s.code(c::settings_set(0, &json!({"nonsense": 1}))), "bad_args");
    assert_eq!(s.code(c::settings_set(2, &model::name_patch("x"))), "bad_args"); // empty slot
    assert_eq!(s.code(c::settings_set(0, &model::name_patch("this name is much too long"))), "bad_args");
    assert_eq!(s.code(vec!["settings".into(), "led".into(), "rainbow".into()]), "bad_args");
    assert_eq!(s.code(vec!["rumble".into(), "hold".into(), "300".into(), "0".into()]), "bad_args");
    assert_eq!(s.code(vec!["rumble".into(), "test".into(), "300".into(), "1".into(), "10".into()]), "bad_args");
    assert_eq!(s.code(vec!["nothing".into()]), "unknown_command");
    assert_eq!(s.code(c::with_device(c::profile_list(), Some("NOPE"))), "no_device");
    assert!(s.call(c::with_device(c::profile_list(), Some("A1B2C3D4E5"))).is_ok());
}

#[test]
fn copy_delete_and_rumble() {
    let s = Server::start();
    let src = c::parse_profile_get(&s.ok(c::profile_get(0))).unwrap();
    let copy = model::copy_without_macros(&src);
    s.ok(c::profile_set(2, &copy));
    let l = c::parse_profile_list(&s.ok(c::profile_list())).unwrap();
    assert!(l.slots[2].valid);
    s.ok(c::profile_delete(2));
    let l = c::parse_profile_list(&s.ok(c::profile_list())).unwrap();
    assert!(!l.slots[2].valid);
    assert_eq!(l.slots[2].name, None);
    s.ok(c::rumble_hold(128, 0, true));
}

#[test]
fn macro_upload_and_read_with_progress() {
    let s = Server::start();
    let up = c::upload_request(0, 1, "jump", Output::P1, jump());
    let mut events: Vec<Progress> = Vec::new();
    let v = client::request(&s.path, 77, &c::macro_upload(&up), &mut |p| events.push(p)).unwrap();
    let m = c::parse_macro_uploaded(&v).unwrap();
    assert_eq!((m.slot, m.index, m.steps, m.verified), (0, 1, up.file.steps.len(), true));
    assert!(events.len() >= 2 && events.iter().all(|p| p.id == Some(77)));
    assert_eq!(events.last().unwrap().fraction().map(|f| f > 0.0), Some(true));
    let l = c::parse_profile_list(&s.ok(c::profile_list())).unwrap();
    assert_eq!(l.slots[0].macros, 1);
    let p = c::parse_profile_get(&s.ok(c::profile_get(0))).unwrap();
    let used = model::used_macros(&p);
    assert_eq!(used.len(), 1);
    assert_eq!((used[0].0, used[0].1.key_map), (1, Output::P1));
    assert_eq!(c::parse_macro_steps(&s.ok(c::macro_read(0, 1))).unwrap().len(), up.file.steps.len());
    // contract violations
    let mut bad = up.clone();
    bad.index = 4;
    assert_eq!(s.code(c::macro_upload(&bad)), "bad_args");
    let mut bad = up.clone();
    bad.file.steps.clear();
    assert_eq!(s.code(c::macro_upload(&bad)), "bad_args");
    let mut bad = up.clone();
    bad.name = "x".repeat(17);
    assert_eq!(s.code(c::macro_upload(&bad)), "bad_args");
    let mut bad = up;
    bad.trigger = Output::Home;
    assert_eq!(s.code(c::macro_upload(&bad)), "bad_args");
}

#[test]
fn job_runs_commands_in_order_and_stops_on_error() {
    let s = Server::start();
    let rx = client::spawn_job(s.path.clone(), vec![c::profile_list(), c::profile_get(9), c::led_get()], true);
    let results = loop {
        if let JobMsg::Done(r) = rx.recv_blocking().unwrap() {
            break r;
        }
    };
    assert_eq!(results.len(), 2);
    assert!(results[0].is_ok() && results[1].is_err());
    let rx = client::spawn_job(s.path.clone(), vec![c::profile_get(9), c::led_get()], false);
    let results = loop {
        if let JobMsg::Done(r) = rx.recv_blocking().unwrap() {
            break r;
        }
    };
    assert_eq!(results.len(), 2);
    assert!(results[1].is_ok());
}

#[test]
fn state_event_carries_the_profile_summary() {
    let s = Server::start();
    let st = s.ok(vec!["status".into()]);
    let d = &st["devices"][0];
    assert!(d["profiles"]["names"].is_array() && d["profiles"]["active"].is_number());
}

#[test]
fn calibration_session_blocks_other_commands_and_ends_on_save_or_abort() {
    let s = Server::start();
    let mut stages = Vec::new();
    let v =
        client::request(&s.path, 5, &c::calibrate_start(c::CalTarget::Both), &mut |p| stages.push(p.stage)).unwrap();
    assert!(c::parse_calibrate_started(&v).is_ok());
    assert_eq!(stages, [Some("centering".to_string())]);
    let st = s.ok(vec!["status".into()]);
    assert_eq!(st["devices"][0]["calibration"]["target"], "both");
    assert!(st["devices"][0]["calibration"]["since"].is_number());
    assert_eq!(s.code(c::profile_list()), "device_busy");
    assert_eq!(s.code(c::calibrate_start(c::CalTarget::Sticks)), "device_busy");
    assert!(c::parse_calibrate_saved(&s.ok(c::calibrate_save())));
    assert!(s.call(c::profile_list()).is_ok());
    assert!(s.ok(vec!["status".into()])["devices"][0]["calibration"].is_null());
    // abort ends the session without saving; save afterwards is refused
    s.ok(c::calibrate_start(c::CalTarget::Triggers));
    s.ok(c::calibrate_abort());
    assert_eq!(s.code(c::calibrate_save()), "bad_args");
    assert_eq!(s.code(vec!["calibrate".into(), "start".into(), "everything".into()]), "bad_args");
}

#[test]
fn reset_clears_everything_but_needs_the_confirm_flag() {
    let s = Server::start();
    s.ok(c::macro_upload(&c::upload_request(0, 0, "m", Output::P1, jump())));
    assert_eq!(s.code(vec!["reset".into()]), "bad_args");
    let mut events = 0;
    let v = client::request(&s.path, 9, &c::reset(), &mut |_| events += 1).unwrap();
    let r = c::parse_reset(&v).unwrap();
    assert_eq!((r.slots_cleared, r.macros_erased, r.verified), (3, 1, true));
    assert!(events >= 3);
    let l = c::parse_profile_list(&s.ok(c::profile_list())).unwrap();
    assert!(l.slots.iter().all(|s| !s.valid));
    assert_eq!(c::parse_led(&s.ok(c::led_get())).unwrap(), LedEffect::Dynamic);
}

#[test]
fn empty_slot_is_created_from_the_factory_default_with_the_edit_merged_in() {
    // Why: a fresh controller has no profile. The app must not lock its pages; the first Apply
    // creates "Profile N" from the default (the daemon refuses `settings set` on an empty slot).
    let s = Server::start();
    s.ok(c::profile_delete(1));
    assert_eq!(s.code(c::settings_set(1, &model::rumble_patch(2, 3))), "bad_args");

    let mut v = serde_json::to_value(model::default_slot(1)).unwrap();
    model::merge_patch(&mut v, &model::rumble_patch(2, 3));
    let slot: Slot = serde_json::from_value(v).unwrap();
    s.ok(c::profile_set(1, &slot));

    let l = c::parse_profile_list(&s.ok(c::profile_list())).unwrap();
    assert!(l.slots[1].valid);
    assert_eq!(l.slots[1].name.as_deref(), Some("Profile 2"));
    let got = c::parse_profile_get(&s.ok(c::profile_get(1))).unwrap();
    assert_eq!(got.map.get(eightbitdo_proto::profile::Button::A), Output::A, "factory mapping");
    assert_eq!(eightbitdo_proto::profile::Rumble::value_to_level(got.rumble.right), 3);
}

#[test]
fn activate_switches_the_active_profile_and_refuses_an_empty_slot() {
    // Why: the app's Activate buttons and the LED of the picture follow `profile active` and the
    // state summary; an empty slot cannot be activated, "none" is a legitimate state (slot 3).
    let s = Server::start();
    let r = s.ok(c::profile_activate(Some(1), true));
    assert_eq!((r["active"].as_u64(), r["persisted"].as_bool()), (Some(1), Some(true)));
    assert_eq!(c::parse_active(&s.ok(c::profile_active())), Some(1));
    assert_eq!(s.code(c::profile_activate(Some(2), true)), "bad_args");
    // Opening a profile activates it too, but must not cost a flash write each time.
    let r = s.ok(c::profile_activate(Some(0), false));
    assert_eq!((r["active"].as_u64(), r["persisted"].as_bool()), (Some(0), Some(false)));
    let r = s.ok(c::profile_activate(None, true));
    assert!(r["active"].is_null());
    assert_eq!(c::parse_profile_list(&s.ok(c::profile_list())).unwrap().cur_slot, 3);
}

/// The live stick view gets samples on the scale the daemon promises while it is subscribed;
/// dropping the watch closes its connection, which is how the app unsubscribes (the stream and
/// its receiver end). An unknown controller ends the stream without a sample.
#[test]
fn input_watch_streams_samples_until_dropped() {
    let s = Server::start();
    let (w, rx) = client::watch_input(&s.path, None).unwrap();
    let a = rx.recv_blocking().unwrap().expect("connected");
    assert!(a.left.iter().chain(&a.right).all(|v| (-1.0..=1.0).contains(v)));
    assert!((0.0..=1.0).contains(&a.lt) && (0.0..=1.0).contains(&a.rt));
    let b = rx.recv_blocking().unwrap().expect("connected");
    assert_ne!(a, b, "the synthetic stick moves");
    drop(w);
    let closed = |rx: &async_channel::Receiver<_>| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            match rx.try_recv() {
                Err(async_channel::TryRecvError::Closed) => return true,
                _ if std::time::Instant::now() > deadline => return false,
                Ok(_) => {}
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        }
    };
    assert!(closed(&rx), "the stream ends with the dropped watch");
    let (_w, rx) = client::watch_input(&s.path, Some("NOPE")).unwrap();
    assert!(closed(&rx), "no_device ends the stream");
}

/// The library flow of the Profiles page (#68): a slot saved to the library, its slot overwritten,
/// and the saved profile put into an empty slot comes back with the same settings and name.
#[test]
fn library_profile_survives_and_goes_into_another_slot() {
    use eightbitdo4linux_app::library;
    let s = Server::start();
    let dir = s.path.parent().unwrap().join("library");
    let racing = c::parse_profile_get(&s.ok(c::profile_get(1))).unwrap();
    library::save(&dir, &racing, &Default::default(), "2026-12-23").unwrap();
    s.ok(c::profile_delete(1));
    let entry = library::list(&dir).0.remove(0);
    assert_eq!(entry.name(), "Racing");
    for cmd in library::put_commands(&entry, 2, true) {
        s.ok(cmd);
    }
    let l = c::parse_profile_list(&s.ok(c::profile_list())).unwrap();
    assert!(l.slots[2].valid && !l.slots[1].valid);
    assert_eq!(l.slots[2].name.as_deref(), Some("Racing"));
    let back = c::parse_profile_get(&s.ok(c::profile_get(2))).unwrap();
    assert_eq!(back.map, racing.map);
    assert_eq!(back.single, racing.single);
    assert_eq!(back.macros, model::copy_without_macros(&racing).macros);
}
