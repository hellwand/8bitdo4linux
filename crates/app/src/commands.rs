//! Socket commands of docs/profile-protocol.md ("Proposed socket commands"): request builders and
//! reply parsers, GTK-free. Slots are 0-based on the wire; the UI shows them as 1..3.

use eightbitdo_proto::macros::{MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{Colour, GamepadMode, LedEffect, MacroBindings, Marker, Name, Slot};
use eightbitdo_proto::rings::{Kind, Percent, Rings};
use eightbitdo_proto::update::modules::Module;
use serde::Deserialize;
use serde_json::{Value, json};

pub use eightbitdo_proto::kept::Args;

fn args<const N: usize>(a: [&str; N]) -> Args {
    a.iter().map(|s| (*s).to_owned()).collect()
}

pub fn profile_list() -> Args {
    args(["profile", "list"])
}

/// Active slot; the daemon agent adds this next to the `profiles` summary in the state.
pub fn profile_active() -> Args {
    args(["profile", "active"])
}

pub fn profile_get(slot: usize) -> Args {
    vec!["profile".into(), "get".into(), slot.to_string()]
}

/// The whole configuration: reading one profile takes the controller just as long.
pub fn profile_get_all() -> Args {
    args(["profile", "get", "all"])
}

/// The reply to [`profile_get_all`]: the overview that `profile list` gives, and per slot the
/// profile, `None` for an empty one. The bytes of an empty slot can be anything (0xFF on a new
/// controller), so they are not looked at; a profile that cannot be read is no reason to refuse the others.
#[allow(clippy::type_complexity)]
pub fn parse_all(v: &Value) -> Result<(ProfileList, Vec<Result<Option<Slot>, String>>), String> {
    let slots = v.get("slots").and_then(Value::as_array).ok_or("reply to profile get all has no slots")?;
    let enabled = |v: &Value| Marker::deserialize(&v["marker"]).is_ok_and(|m| m.is_enabled());
    let (mut infos, mut all) = (Vec::new(), Vec::new());
    for (i, s) in slots.iter().enumerate() {
        let valid = enabled(s);
        let name = Name::deserialize(&s["name"]).ok().filter(|_| valid).and_then(|n| n.text());
        let count = |m: MacroBindings| (m.used().len(), m.incomplete().len());
        let (macros, incomplete) =
            MacroBindings::deserialize(&s["macros"]).ok().filter(|_| valid).map_or((0, 0), count);
        infos.push(json!({"slot": i, "valid": valid, "name": name, "macros": macros, "incomplete": incomplete}));
        let slot = valid.then(|| Slot::deserialize(s)).transpose();
        all.push(slot.map_err(|e| format!("unexpected profile: {e}")));
    }
    let list = json!({"gamepad_mode": v["gamepad_mode"], "cur_slot": v["cur_slot"], "slots": infos});
    Ok((ProfileList::deserialize(&list).map_err(|e| format!("unexpected profile list: {e}"))?, all))
}

/// Revision of the controller's content after a command (daemons up to 0.1.5 do not tell).
pub fn revision(v: &Value) -> Option<u64> {
    v.get("rev").and_then(Value::as_u64)
}

/// Did somebody else change the controller between the reply that told `known` and this one? Every
/// write raises the revision by one, unless there was nothing to write.
pub fn foreign_change(known: Option<u64>, reply: &Value) -> bool {
    let own = u64::from(reply.get("verified").is_some() && reply["plan"] != "empty");
    matches!((known, revision(reply)), (Some(k), Some(r)) if r != k + own)
}

pub fn profile_set(slot: usize, profile: &Slot) -> Args {
    vec!["profile".into(), "set".into(), slot.to_string(), serde_json::to_string(profile).expect("Slot serialises")]
}

/// Makes a saved slot (or none: the controller's default mapping) the active profile. With `persist`
/// the choice survives power-off, which costs a flash write.
pub fn profile_activate(slot: Option<usize>, persist: bool) -> Args {
    let mut a = args(["profile", "activate"]);
    a.push(slot.map_or_else(|| "none".into(), |s| s.to_string()));
    a.extend(persist.then(|| "--persist".to_owned()));
    a
}

pub fn profile_delete(slot: usize) -> Args {
    vec!["profile".into(), "delete".into(), slot.to_string()]
}

/// RFC 7386 merge patch applied to the slot by the daemon.
pub fn settings_set(slot: usize, patch: &Value) -> Args {
    vec!["settings".into(), "set".into(), slot.to_string(), patch.to_string()]
}

/// The same without saving it at once: the controller shows it, the daemon saves it after a pause.
pub fn live(mut settings_set: Args) -> Args {
    settings_set.push("--live".into());
    settings_set
}

/// Saves everything the controller holds.
pub fn settings_commit() -> Args {
    args(["settings", "commit"])
}

/// `profiles` of the state: does the controller show settings that it has not saved yet? `None` from
/// a daemon that saves every change at once (up to 0.1.5).
pub fn unsaved(summary: &Value) -> Option<bool> {
    summary.get("unsaved").and_then(Value::as_bool)
}

/// The same for the active slot: `Some(false)` if another one is active after the controller was switched
/// off, `Some(None)` if the daemon does not know. `None` from a daemon that does not tell.
pub fn active_saved(summary: &Value) -> Option<Option<bool>> {
    summary.get("active_saved").map(Value::as_bool)
}

pub fn led_get() -> Args {
    args(["settings", "led", "get"])
}

/// `dynamic|hotwheel|custom|off`; values without a name are sent as `off` (the device reads
/// anything but 2/3/4 as off).
pub fn led_set(effect: LedEffect) -> Args {
    let name = match effect {
        LedEffect::Dynamic => "dynamic",
        LedEffect::Hotwheel => "hotwheel",
        LedEffect::Custom => "custom",
        LedEffect::Off | LedEffect::Other(_) => "off",
    };
    args(["settings", "led", name])
}

pub fn macro_upload(up: &MacroUpload) -> Args {
    vec!["macro".into(), "upload".into(), serde_json::to_string(up).expect("MacroUpload serialises")]
}

pub fn macro_delete(slot: usize, index: usize) -> Args {
    vec!["macro".into(), "delete".into(), slot.to_string(), index.to_string()]
}

pub fn macro_read(slot: usize, index: usize) -> Args {
    vec!["macro".into(), "read".into(), slot.to_string(), index.to_string()]
}

/// `["rumble","hold","<left>","<right>"]`, motor strength 0..255: runs until it is not repeated any more.
/// `full`: as if the highest levels were saved, which they are not.
pub fn rumble_hold(left: u8, right: u8, full: bool) -> Args {
    let mut a = vec!["rumble".into(), "hold".into(), left.to_string(), right.to_string()];
    a.extend(full.then(|| "--full".into()));
    a
}

/// Factory reset of profiles, macros, motion and lighting (not the stick calibration).
pub fn reset() -> Args {
    args(["reset", "--confirm"])
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ResetResult {
    pub slots_cleared: u32,
    #[serde(default)]
    pub led: Option<String>,
    #[serde(default)]
    pub macros_erased: u32,
    #[serde(default)]
    pub motion: Option<String>,
    #[serde(default)]
    pub verified: bool,
}

pub fn parse_reset(v: &Value) -> Result<ResetResult, String> {
    ResetResult::deserialize(v).map_err(|e| format!("unexpected reset reply: {e}"))
}

/// What a calibration session covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalTarget {
    Both,
    Sticks,
    Triggers,
}

impl CalTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            CalTarget::Both => "both",
            CalTarget::Sticks => "sticks",
            CalTarget::Triggers => "triggers",
        }
    }
}

/// May take several seconds; progress events carry `stage` ("centering").
pub fn calibrate_start(t: CalTarget) -> Args {
    args(["calibrate", "start", t.as_str()])
}

pub fn calibrate_save() -> Args {
    args(["calibrate", "save"])
}

/// Ends the session without saving.
pub fn calibrate_abort() -> Args {
    args(["calibrate", "abort"])
}

/// `{"stage":"moving","target":"both"}`: true when the session is ready for movement.
pub fn parse_calibrate_started(v: &Value) -> Result<(), String> {
    match v.get("stage").and_then(Value::as_str) {
        Some("moving") => Ok(()),
        other => Err(format!("unexpected calibration stage {other:?}")),
    }
}

/// `{"saved":true,"target":"both"}`
pub fn parse_calibrate_saved(v: &Value) -> bool {
    v.get("saved").and_then(Value::as_bool).unwrap_or(false)
}

/// The versions of the firmware. Daemons up to 0.3.0 do not know it.
pub fn firmware() -> Args {
    args(["firmware"])
}

/// Compares the firmware with the original by reading it.
pub fn firmware_compare() -> Args {
    args(["firmware", "compare"])
}

/// The reply to both.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Firmware {
    pub controller: FirmwarePart,
    /// `None` over the cable.
    #[serde(default)]
    pub dongle: Option<FirmwarePart>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct FirmwarePart {
    /// `None` if it could not be read.
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub beta: bool,
    /// Only after [`firmware_compare`].
    #[serde(default)]
    pub result: Option<Comparison>,
    /// The names of the extra functions in it, for [`Comparison::Extended`].
    #[serde(default)]
    pub functions: Vec<String>,
    /// Those of them that are there in an older version than the one that can be installed.
    #[serde(default)]
    pub older: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Comparison {
    Original,
    /// The original with extra functions of this project.
    Extended,
    Modified,
    /// Nothing to compare this version with.
    Unknown,
    #[serde(other)]
    Failed,
}

pub fn parse_firmware(v: &Value) -> Result<Firmware, String> {
    Firmware::deserialize(v).map_err(|e| format!("unexpected firmware reply: {e}"))
}

/// Checks whether `file` can be installed and, with `confirm`, installs it. The daemon puts `functions` into it. The flags are the user's own words for it:
/// also the same or an older version, also in place of a firmware that is not 8BitDo's.
pub fn firmware_install(
    file: &[u8],
    functions: &[&Module],
    confirm: bool,
    same_or_older: bool,
    modified: bool,
) -> Args {
    let hex = file.iter().fold(String::with_capacity(2 * file.len()), |s, b| s + &format!("{b:02x}"));
    let mut a = vec!["firmware".to_owned(), "install".to_owned(), hex];
    a.extend(functions.iter().flat_map(|m| ["--with".to_owned(), m.name.to_owned()]));
    let flags = [(confirm, "--confirm"), (same_or_older, "--allow-same-or-older"), (modified, "--allow-modified")];
    a.extend(flags.iter().filter(|f| f.0).map(|f| f.1.to_owned()));
    a
}

/// Stops the installation, if that is still possible.
pub fn firmware_cancel() -> Args {
    args(["firmware", "cancel"])
}

/// The reply to [`firmware_install`]: the result of the checks, or how it ended.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct InstallReply {
    pub state: String,
    pub text: String,
    /// After the checks: it can be installed.
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Check {
    pub check: String,
    pub ok: bool,
    pub text: String,
}

pub fn parse_install(v: &Value) -> Result<InstallReply, String> {
    InstallReply::deserialize(v).map_err(|e| format!("unexpected reply to firmware install: {e}"))
}

/// Only with the extra function for it; it is not in the profiles.
pub fn switch_off_get() -> Args {
    args(["settings", "switch-off", "get"])
}

/// `Some(None)`: never. `None`: the standard, with nothing stored.
pub fn switch_off_set(minutes: Option<Option<u16>>) -> Args {
    match minutes {
        Some(m) => args(["settings", "switch-off", "set", &m.map_or_else(|| "never".to_owned(), |m| m.to_string())]),
        None => args(["settings", "switch-off", "default"]),
    }
}

/// The reply to both.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct SwitchOffTime {
    /// `None`: never. It has to be there, or an odd answer would be taken for that.
    #[serde(deserialize_with = "Option::deserialize")]
    pub minutes: Option<u16>,
}

pub fn parse_switch_off(v: &Value) -> Result<SwitchOffTime, String> {
    SwitchOffTime::deserialize(v).map_err(|e| format!("unexpected reply about the switch-off time: {e}"))
}

/// Only with the extra function for it, like [`rings_get`]; neither is in the profiles.
pub fn home_led_get() -> Args {
    args(["settings", "home-led", "get"])
}

/// 100 is the standard, with nothing stored.
pub fn home_led_set(percent: u8) -> Args {
    match percent {
        100 => args(["settings", "home-led", "default"]),
        p => args(["settings", "home-led", "set", &p.to_string()]),
    }
}

/// The reply to both: the brightness in percent.
pub fn parse_home_led(v: &Value) -> Result<u8, String> {
    let percent = v.get("percent").and_then(Value::as_u64).filter(|p| *p <= 100);
    percent.map(|p| p as u8).ok_or_else(|| format!("unexpected reply about the Home LED: {v}"))
}

pub fn rings_get() -> Args {
    args(["settings", "rings", "get"])
}

/// Stores it and switches it on.
pub fn rings_set(r: &Rings) -> Args {
    let (speed, brightness) = (r.speed.get().to_string(), r.brightness.get().to_string());
    let (color, color2) = (format!("{:06x}", r.color.0), format!("{:06x}", r.color2.0));
    let mut a = args(["settings", "rings", "set", r.kind.name(), "--speed", &speed, "--brightness", &brightness]);
    a.extend(args(["--color", &color, "--color2", &color2]));
    a
}

/// Brings back an effect of the controller itself. What is stored stays.
pub fn rings_off() -> Args {
    args(["settings", "rings", "off"])
}

#[derive(Debug, Clone, PartialEq)]
pub struct RingLight {
    /// `None` if nothing is stored, and in the reply to [`rings_off`].
    pub rings: Option<Rings>,
    /// The lighting effect of the controller. What the ring light shows with it: [`eightbitdo_proto::rings::shown`].
    pub led: LedEffect,
    /// What can be set, and the version of the function, 0 if the daemon does not say; only from [`rings_get`].
    pub effects: Vec<Kind>,
    pub version: u8,
}

/// The reply to [`rings_get`], [`rings_set`] and [`rings_off`].
pub fn parse_rings(v: &Value) -> Result<RingLight, String> {
    let bad = || format!("unexpected reply about the ring light: {v}");
    let percent = |k: &str| v[k].as_u64().and_then(|p| Percent::new(u8::try_from(p).ok()?));
    let colour = |k: &str| u32::from_str_radix(v[k].as_str()?, 16).ok().filter(|c| *c <= 0xFF_FFFF).map(Colour);
    let stored = || {
        let kind = Kind::by_name(v["effect"].as_str()?)?;
        let (speed, brightness) = (percent("speed")?, percent("brightness")?);
        Some(Rings { kind, speed, brightness, color: colour("color")?, color2: colour("color2")? })
    };
    let rings = if v["stored"] == true { Some(stored().ok_or_else(bad)?) } else { None };
    let led = v.get("led").and_then(|l| LedEffect::deserialize(l).ok()).ok_or_else(bad)?;
    // A newer daemon may know others.
    let names = v["effects"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let version = v["version"].as_u64().and_then(|v| u8::try_from(v).ok()).unwrap_or(0);
    Ok(RingLight { rings, led, effects: names.filter_map(Kind::by_name).collect(), version })
}

/// The optional `--device <id>` pair. The contract omits where it goes; assumption: appended.
/// Only used when more than one controller is connected.
pub fn with_device(mut a: Args, device: Option<&str>) -> Args {
    if let Some(d) = device {
        a.push("--device".into());
        a.push(d.to_owned());
    }
    a
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SlotInfo {
    pub slot: usize,
    pub valid: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub macros: u32,
    /// Macros whose saving broke off. Only known from [`parse_all`].
    #[serde(default)]
    pub incomplete: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ProfileList {
    pub gamepad_mode: GamepadMode,
    /// Slot active on the controller; 3 = none.
    pub cur_slot: u16,
    pub slots: Vec<SlotInfo>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WriteRange {
    pub offset: usize,
    pub len: usize,
}

/// Result of `profile set|delete` and `settings set`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WriteResult {
    pub plan: String,
    #[serde(default)]
    pub writes: Vec<WriteRange>,
    #[serde(default)]
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MacroUploaded {
    pub slot: usize,
    pub index: usize,
    pub steps: usize,
    #[serde(default)]
    pub verified: bool,
}

pub fn parse_profile_list(v: &Value) -> Result<ProfileList, String> {
    ProfileList::deserialize(v).map_err(|e| format!("unexpected reply to profile list: {e}"))
}

pub fn parse_profile_get(v: &Value) -> Result<Slot, String> {
    let p = v.get("profile").ok_or("reply to profile get has no profile")?;
    Slot::deserialize(p).map_err(|e| format!("unexpected reply to profile get: {e}"))
}

/// Did the daemon read something else back than it wrote? All writing commands report `verified`.
pub fn unconfirmed(v: &Value) -> bool {
    v.get("verified") == Some(&Value::Bool(false))
}

pub fn parse_write_result(v: &Value) -> Result<WriteResult, String> {
    WriteResult::deserialize(v).map_err(|e| format!("unexpected write reply: {e}"))
}

pub fn parse_macro_uploaded(v: &Value) -> Result<MacroUploaded, String> {
    MacroUploaded::deserialize(v).map_err(|e| format!("unexpected macro reply: {e}"))
}

pub fn parse_led(v: &Value) -> Result<LedEffect, String> {
    let e = v.get("effect").ok_or("reply to led get has no effect")?;
    LedEffect::deserialize(e).map_err(|e| format!("unexpected led effect: {e}"))
}

/// Tolerant: a bare number, or an object with `slot`, `active` or `cur_slot`.
pub fn parse_active(v: &Value) -> Option<u16> {
    let n = match v {
        Value::Number(_) => v.as_u64(),
        Value::Object(o) => ["slot", "active", "cur_slot"].iter().find_map(|k| o.get(*k).and_then(Value::as_u64)),
        _ => None,
    }?;
    u16::try_from(n).ok()
}

/// The steps of `macro read`.
pub fn parse_macro_steps(v: &Value) -> Result<Vec<MacroStep>, String> {
    let steps = v.get("steps").ok_or("reply to macro read has no steps")?;
    Vec::deserialize(steps).map_err(|e| format!("unexpected macro steps: {e}"))
}

/// Builds the upload request from a parsed file.
pub fn upload_request(
    slot: u8,
    index: u8,
    name: &str,
    trigger: eightbitdo_proto::profile::Output,
    file: MacroFile,
) -> MacroUpload {
    MacroUpload { slot, index, name: name.to_owned(), trigger, file }
}

/// RFC 7386 `{"sticks":{...}}` style helper: wraps one record patch.
pub fn patch(record: &str, fields: Value) -> Value {
    json!({ record: fields })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eightbitdo_proto::macros::MacroFile;
    use eightbitdo_proto::profile::{Config, Output};
    use eightbitdo_proto::update::modules::SWITCH_OFF;

    fn fixture() -> Config {
        Config::from_slice(include_bytes!("../../proto/tests/fixtures/img_17_R_972.bin")).unwrap()
    }

    #[test]
    fn simple_requests_have_the_contract_shapes() {
        assert_eq!(profile_list(), ["profile", "list"]);
        assert_eq!(profile_active(), ["profile", "active"]);
        assert_eq!(profile_get(2), ["profile", "get", "2"]);
        assert_eq!(profile_delete(1), ["profile", "delete", "1"]);
        assert_eq!(led_get(), ["settings", "led", "get"]);
        assert_eq!(macro_read(0, 3), ["macro", "read", "0", "3"]);
        assert_eq!(rumble_hold(255, 0, false), ["rumble", "hold", "255", "0"]);
        assert_eq!(rumble_hold(255, 0, true), ["rumble", "hold", "255", "0", "--full"]);
    }

    #[test]
    fn reset_request_and_reply() {
        assert_eq!(reset(), ["reset", "--confirm"]);
        let r =
            parse_reset(&json!({"slots_cleared":3,"led":"Dynamic","macros_erased":2,"motion":"off","verified":true}))
                .unwrap();
        assert_eq!((r.slots_cleared, r.macros_erased, r.verified), (3, 2, true));
        assert_eq!(r.led.as_deref(), Some("Dynamic"));
        assert!(parse_reset(&json!({})).is_err());
    }

    #[test]
    fn calibration_requests_and_replies() {
        assert_eq!(calibrate_start(CalTarget::Both), ["calibrate", "start", "both"]);
        assert_eq!(calibrate_start(CalTarget::Sticks), ["calibrate", "start", "sticks"]);
        assert_eq!(calibrate_start(CalTarget::Triggers), ["calibrate", "start", "triggers"]);
        assert_eq!(calibrate_save(), ["calibrate", "save"]);
        assert_eq!(calibrate_abort(), ["calibrate", "abort"]);
        assert!(parse_calibrate_started(&json!({"stage":"moving","target":"both"})).is_ok());
        assert!(parse_calibrate_started(&json!({"stage":"centering"})).is_err());
        assert!(parse_calibrate_saved(&json!({"saved":true,"target":"both"})));
        assert!(!parse_calibrate_saved(&json!({"saved":false})));
    }

    #[test]
    fn led_names_follow_the_contract() {
        assert_eq!(led_set(LedEffect::Dynamic), ["settings", "led", "dynamic"]);
        assert_eq!(led_set(LedEffect::Hotwheel), ["settings", "led", "hotwheel"]);
        assert_eq!(led_set(LedEffect::Custom), ["settings", "led", "custom"]);
        assert_eq!(led_set(LedEffect::Off), ["settings", "led", "off"]);
        assert_eq!(led_set(LedEffect::Other(9)), ["settings", "led", "off"]);
    }

    #[test]
    fn firmware_replies_parse() {
        assert_eq!((firmware(), firmware_compare()), (args(["firmware"]), args(["firmware", "compare"])));
        let v = json!({"controller": {"version": "1.10", "beta": false}, "dongle": {"version": null}});
        let f = parse_firmware(&v).unwrap();
        assert_eq!((f.controller.version.as_deref(), f.controller.result), (Some("1.10"), None));
        assert_eq!(f.dongle, Some(FirmwarePart::default()), "there, but its version could not be read");
        assert_eq!(parse_firmware(&json!({"controller": {}, "dongle": null})).unwrap().dongle, None);
        for (name, result) in [
            ("original", Comparison::Original),
            ("extended", Comparison::Extended),
            ("modified", Comparison::Modified),
            ("unknown", Comparison::Unknown),
            ("failed", Comparison::Failed),
            // Whatever a later daemon says: never "original".
            ("skipped", Comparison::Failed),
        ] {
            let v = json!({"controller": {"version": "1.10", "result": name}, "dongle": null});
            assert_eq!(parse_firmware(&v).unwrap().controller.result, Some(result));
        }
        assert!(parse_firmware(&json!({})).is_err());
    }

    /// Why: without a flag the daemon only checks or refuses, so each has to be there exactly when it is meant.
    #[test]
    fn install_asks_only_for_what_was_confirmed() {
        assert_eq!(firmware_install(&[0, 0xAB], &[], false, false, false), ["firmware", "install", "00ab"]);
        assert_eq!(firmware_install(&[], &[], true, false, false)[2..], ["", "--confirm"]);
        assert_eq!(firmware_install(&[], &[], true, true, false)[3..], ["--confirm", "--allow-same-or-older"]);
        assert_eq!(firmware_install(&[], &[], false, false, true)[3..], ["--allow-modified"]);
        let with = firmware_install(&[], &[&SWITCH_OFF], true, false, false);
        assert_eq!(with[3..], ["--with", "switch-off", "--confirm"]);
        let r =
            parse_install(&json!({"state": "checked", "text": "x", "checks": [{"check":"file","ok":true,"text":""}]}));
        assert!(!r.unwrap().ready, "not said means no");
        assert!(parse_install(&json!({"ready": true})).is_err());
    }

    /// Why: "never" is `null`, and an answer without the value must not look like it.
    #[test]
    fn the_switch_off_time_is_asked_set_and_read() {
        assert_eq!(switch_off_set(Some(Some(30)))[1..], ["switch-off", "set", "30"]);
        assert_eq!(switch_off_set(Some(None))[1..], ["switch-off", "set", "never"]);
        assert_eq!(switch_off_set(None)[1..], ["switch-off", "default"]);
        let minutes = |v| parse_switch_off(&v).map(|t| t.minutes);
        assert_eq!(minutes(json!({"minutes": 30, "stored": true})), Ok(Some(30)));
        assert_eq!(minutes(json!({"minutes": null, "stored": true})), Ok(None));
        assert!(minutes(json!({"stored": true})).is_err());
    }

    #[test]
    fn the_extra_lights_are_asked_set_and_read() {
        assert_eq!(home_led_set(0)[1..], ["home-led", "set", "0"]);
        assert_eq!(home_led_set(100)[1..], ["home-led", "default"]);
        assert_eq!(parse_home_led(&json!({"percent": 40, "stored": true})), Ok(40));
        assert!(parse_home_led(&json!({"percent": 101})).is_err() && parse_home_led(&json!({})).is_err());

        let comet = Rings::standard(Kind::Comet);
        let words = "rings set comet --speed 20 --brightness 100 --color ff6000 --color2 000010";
        assert_eq!(rings_set(&comet)[1..].join(" "), words);
        let mut v = json!({"on": true, "stored": true, "effect": "comet", "speed": 20, "brightness": 100,
            "color": "ff6000", "color2": "000010", "led": {"Other": 7}, "version": 4,
            "effects": ["rainbow", "comet", "a later one"]});
        let effects = vec![Kind::Rainbow, Kind::Comet];
        assert_eq!(
            parse_rings(&v),
            Ok(RingLight { rings: Some(comet), led: LedEffect::Other(7), effects, version: 4 })
        );
        // Shown as another one, the next click would overwrite it.
        v["effect"] = json!("a later one");
        assert!(parse_rings(&v).is_err());
        let off = parse_rings(&json!({"on": false, "led": "Dynamic"})).unwrap();
        assert_eq!((off.rings, off.led), (None, LedEffect::Dynamic));
    }

    #[test]
    fn device_pair_is_appended_only_when_asked() {
        assert_eq!(with_device(profile_list(), None), ["profile", "list"]);
        assert_eq!(with_device(profile_list(), Some("ABC")), ["profile", "list", "--device", "ABC"]);
    }

    #[test]
    fn settings_set_carries_the_merge_patch_as_one_json_argument() {
        let a = settings_set(0, &patch("sticks", json!({"left_start": 38})));
        assert_eq!(a[..3], ["settings", "set", "0"]);
        assert_eq!(a.len(), 4);
        assert_eq!(serde_json::from_str::<Value>(&a[3]).unwrap(), json!({"sticks": {"left_start": 38}}));
    }

    #[test]
    fn profile_set_json_is_the_slot_serde_form_and_round_trips() {
        let cfg = fixture();
        let a = profile_set(0, &cfg.slots[0]);
        assert_eq!(a[..3], ["profile", "set", "0"]);
        let back: Slot = serde_json::from_str(&a[3]).unwrap();
        assert_eq!(back, cfg.slots[0]);
        let v: Value = serde_json::from_str(&a[3]).unwrap();
        // contract: outputs are variant names, markers plain numbers, name a string
        assert!(v["map"]["outputs"][0].is_string() || v["map"]["outputs"][0].is_object());
        assert!(v["map"]["marker"].is_number());
        assert!(v["name"].is_string());
    }

    #[test]
    fn macro_upload_matches_the_contract_example() {
        let file = MacroFile {
            cycles: 1,
            interval_ms: 0,
            steps: MacroFile::parse_ini(include_bytes!("../../proto/tests/fixtures/jump.ini")).unwrap().steps,
        };
        let up = upload_request(0, 1, "jump", Output::P1, file);
        let a = macro_upload(&up);
        assert_eq!(a[..2], ["macro", "upload"]);
        let v: Value = serde_json::from_str(&a[2]).unwrap();
        assert_eq!(v["slot"], 0);
        assert_eq!(v["index"], 1);
        assert_eq!(v["name"], "jump");
        assert_eq!(v["trigger"], "P1");
        assert_eq!(v["file"]["cycles"], 1);
        assert_eq!(v["file"]["interval_ms"], 0);
        let s = &v["file"]["steps"][0];
        for k in ["ms", "keys", "trigger", "left_joy", "right_joy"] {
            assert!(s[k].is_number(), "{k}");
        }
        assert_eq!(serde_json::from_value::<MacroUpload>(v).unwrap(), up);
    }

    #[test]
    fn profile_list_reply_of_the_contract_parses() {
        let v = json!({"gamepad_mode":"Windows","cur_slot":0,"slots":[
            {"slot":0,"valid":true,"name":"GTA","macros":1},
            {"slot":1,"valid":false,"name":null,"macros":0}]});
        let l = parse_profile_list(&v).unwrap();
        assert_eq!(l.gamepad_mode, GamepadMode::Windows);
        assert_eq!(l.cur_slot, 0);
        assert_eq!(l.slots[0].name.as_deref(), Some("GTA"));
        assert!(!l.slots[1].valid);
        assert_eq!(l.slots[1].name, None);
    }

    #[test]
    fn profile_get_reply_parses_and_rejects_garbage() {
        let cfg = fixture();
        let v = json!({"slot":0,"profile":serde_json::to_value(&cfg.slots[0]).unwrap()});
        assert_eq!(parse_profile_get(&v).unwrap(), cfg.slots[0]);
        assert!(parse_profile_get(&json!({"slot":0})).is_err());
        assert!(parse_profile_get(&json!({"profile":{"x":1}})).is_err());
    }

    #[test]
    fn write_and_macro_replies_parse() {
        // Why: the reply to an LED effect has no `plan`; its failed read-back was shown as saved.
        assert!(unconfirmed(&json!({"effect":"Dynamic","verified":false})));
        assert!(!unconfirmed(&json!({"effect":"Dynamic","verified":true})));
        assert!(!unconfirmed(&json!({"effect":"Dynamic"})), "an older daemon that does not say");
        let w =
            parse_write_result(&json!({"plan":"partial","writes":[{"offset":228,"len":4}],"verified":true})).unwrap();
        assert_eq!(w.plan, "partial");
        assert_eq!(w.writes, [WriteRange { offset: 228, len: 4 }]);
        assert!(w.verified);
        let m = parse_macro_uploaded(&json!({"slot":0,"index":1,"steps":39,"verified":true})).unwrap();
        assert_eq!((m.slot, m.index, m.steps, m.verified), (0, 1, 39, true));
        let step = json!({"ms":50,"keys":4096,"trigger":0,"left_joy":32639,"right_joy":32639});
        assert_eq!(parse_macro_steps(&json!({"steps":[step]})).unwrap()[0].keys, 0x1000);
    }

    /// Why: the app does not read again after its own writes, so a change made by somebody else just
    /// before one of them must stand out in the reply, or the pages would never show it.
    #[test]
    fn a_change_by_somebody_else_shows_in_the_next_reply() {
        let write = |rev| json!({"plan":"partial","writes":[],"verified":true,"rev":rev});
        assert!(!foreign_change(Some(4), &write(5)), "only the own write");
        assert!(foreign_change(Some(4), &write(6)));
        assert!(!foreign_change(Some(4), &json!({"plan":"empty","writes":[],"verified":true,"rev":4})));
        assert!(foreign_change(Some(4), &json!({"plan":"empty","writes":[],"verified":true,"rev":5})));
        assert!(!foreign_change(Some(4), &json!({"effect":"Off","verified":true,"rev":5})), "effect set");
        assert!(foreign_change(Some(4), &json!({"effect":"Off","rev":5})), "effect only read");
        assert!(foreign_change(Some(4), &write(1)), "the daemon was restarted");
        assert!(!foreign_change(None, &write(1)), "nothing known yet");
        assert!(!foreign_change(Some(4), &json!({"plan":"partial","writes":[],"verified":true})), "older daemon");
    }

    /// Why: `profile get all` replaces `profile list`; both must tell the same, also about an empty
    /// slot, whose bytes can be anything.
    #[test]
    fn the_whole_configuration_gives_the_overview_and_the_profiles() {
        let mut cfg = fixture();
        cfg.slots[1] = Config::default().slots[1].clone();
        // One macro behind a deleted one: `total_cnt` is not the number of macros.
        cfg.slots[0].macros.records[1].max_steps = 5;
        cfg.slots[0].macros.tidy();
        let mut v = serde_json::to_value(&cfg).unwrap();
        v["slots"][1]["map"] = json!("garbage");
        v["slots"][2] = v["slots"][0].clone();
        v["slots"][2]["rumble"]["left"] = Value::Null; // a number the controller holds that is none
        v["rev"] = json!(3);
        let (list, slots) = parse_all(&v).unwrap();
        assert_eq!((list.gamepad_mode, list.cur_slot), (cfg.gamepad_mode, cfg.cur_slot));
        assert_eq!(slots[0], Ok(Some(cfg.slots[0].clone())));
        assert_eq!((list.slots[0].valid, list.slots[0].name.clone()), (true, cfg.slots[0].name.text()));
        assert_eq!(list.slots[0].macros, 1);
        assert!(!list.slots[1].valid && list.slots[1].name.is_none() && slots[1] == Ok(None));
        assert!(list.slots[2].valid && slots[2].is_err(), "one unreadable profile does not hide the others");
        assert!(parse_all(&json!({})).is_err());
    }

    #[test]
    fn led_reply_parses() {
        assert_eq!(parse_led(&json!({"effect":"Hotwheel"})).unwrap(), LedEffect::Hotwheel);
        assert!(parse_led(&json!({})).is_err());
    }

    #[test]
    fn active_slot_reply_is_read_tolerantly() {
        assert_eq!(parse_active(&json!(1)), Some(1));
        assert_eq!(parse_active(&json!({"slot":2})), Some(2));
        assert_eq!(parse_active(&json!({"active":0})), Some(0));
        assert_eq!(parse_active(&json!({"cur_slot":3})), Some(3));
        assert_eq!(parse_active(&json!("x")), None);
    }
}
