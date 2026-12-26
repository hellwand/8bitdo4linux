//! The settings of the controller's extra functions (see [`eightbitdo_proto::extra`]).
//!
//! The controller acknowledges erases and writes that it did not do, and does not check where they go. So nothing is
//! sent unless the running firmware is recognised by all its checksums and the whole sector is empty or has values of
//! ours, and only what is read back counts. All functions share one sector: to change a value that is there, those of
//! all are erased and written again. Between erase and write each function does what 8BitDo's firmware does. For the
//! switch-off time these are 15 minutes: over the dongle, a controller that was not used for longer switches off right
//! then, and nothing of it arrives.

use eightbitdo_proto::commands;
use eightbitdo_proto::extra::{self, Sector, Setting, Stored};
use eightbitdo_proto::firmware::{Target, parse_checksum, parse_read};
use eightbitdo_proto::home_led::HomeLed;
use eightbitdo_proto::profile::{Colour, LedEffect};
use eightbitdo_proto::rings::{self, Kind, Percent, Rings, STAR_SINCE};
use eightbitdo_proto::switch_off::SwitchOff;
use eightbitdo_proto::ultimate2::parse_status;
use eightbitdo_proto::update::Record;
use eightbitdo_proto::update::modules::{ALL, Contents, HOME_LED, Module, RINGS, SWITCH_OFF};
use serde_json::{Value, json};

use super::firmware::{Runs, ask, attached, runs};
use super::{OpError, Outcome, Transport, execute, read_led, set_led};

/// What a message calls the value of `m`, and what is true without one.
fn words(m: &Module) -> (&'static str, &'static str) {
    if *m == SWITCH_OFF {
        ("time", "the controller switches off after its standard time, 15 minutes")
    } else if *m == HOME_LED {
        ("brightness", "the Home LED is as with 8BitDo's firmware")
    } else {
        ("ring light", "the function for the ring light shows nothing new")
    }
}

/// The command that stores `s`, from `settings` on.
fn arguments(s: Setting) -> String {
    let rest = match s {
        Setting::SwitchOff(t) => t.minutes().map_or("set never".to_owned(), |m| format!("set {m}")),
        Setting::HomeLed(v) => format!("set {}", v.percent()),
        Setting::Rings(r) => format!(
            "set {} --speed {} --brightness {} --color {} --color2 {}",
            r.kind.name(),
            r.speed.get(),
            r.brightness.get(),
            hex(r.color),
            hex(r.color2)
        ),
    };
    format!("{} {rest}", s.module().name)
}

/// The commands that store all of it.
fn commands_for(all: Sector) -> String {
    all.settings().map(|s| format!("8bitdo4linux settings {}", arguments(s))).collect::<Vec<_>>().join("; ")
}

fn hex(c: Colour) -> String {
    format!("{:06x}", c.0)
}

/// Is the controller behind the dongle, and what is in its firmware? An error if that does not have `m`, or with `None`
/// no extra function.
fn find(t: &mut dyn Transport, m: Option<&Module>) -> Result<(bool, Contents), OpError> {
    let here = attached(t)?;
    let over_dongle = here.pid == Target::Dongle.pid();
    let (target, version, beta) = if over_dongle {
        let s = parse_status(&ask(t, commands::status())?).ok_or_else(|| OpError::device("unreadable status"))?;
        (Target::ControllerOverDongle, s.firmware, s.beta)
    } else {
        (Target::ControllerOnCable, here.firmware, here.beta)
    };
    match runs(t, target, version) {
        Ok(Runs::Known(has)) if !beta && m.map_or(!has.functions.is_empty(), |m| has.functions.contains(&m)) => {
            Ok((over_dongle, has))
        }
        Ok(_) => Err(OpError {
            code: "no_function",
            msg: format!(
                "the firmware in the controller is not 8BitDo's 1.10 with {}, so this cannot be set. How to install it: \
                 8bitdo4linux firmware install --help",
                m.map_or("an extra function".to_owned(), |m| format!("the extra function \"{}\"", m.title))
            ),
        }),
        Err(e) => Err(e),
    }
}

fn stored(t: &mut dyn Transport, over_dongle: bool, m: &Module) -> Result<Stored, OpError> {
    let reply = ask(t, extra::read(m, over_dongle))?;
    let data = parse_read(&reply).ok_or_else(|| OpError::device("the controller refused to read the value"))?;
    Ok(Stored::parse(m, data))
}

fn all_stored(t: &mut dyn Transport, over_dongle: bool) -> Result<Sector, OpError> {
    let mut sector = Sector::EMPTY;
    for m in ALL {
        sector = sector.with(m, stored(t, over_dongle, m)?);
    }
    Ok(sector)
}

fn sums(t: &mut dyn Transport, over_dongle: bool) -> Result<(u16, u32), OpError> {
    let reply = ask(t, extra::checksum(over_dongle))?;
    parse_checksum(&reply).ok_or_else(|| OpError::device("the controller refused to read the place of the values"))
}

/// `own`: what the place of `m` holds.
fn not_ours(m: &Module, own: Stored) -> OpError {
    let (noun, standard) = words(m);
    let others =
        || "next to the settings of the extra functions, where only they may be, the controller holds".to_owned();
    let (place, counts) = match own {
        Stored::Other => {
            (format!("the place for the {} in the controller holds", m.title), format!("Most likely {standard}"))
        }
        Stored::Nothing => (others(), format!("No {noun} is stored, so {standard}")),
        Stored::Value(_) => (others(), format!("The {noun} from before still counts")),
    };
    OpError {
        code: "foreign_value",
        msg: format!(
            "{place} something that this tool did not write, or a write of it that was cut off. Nothing was changed. {counts}. \
             As long as it is there, no setting of the extra functions can be changed. \"8bitdo4linux settings extra repair\" \
             shows what can be kept, and with --confirm it erases the rest"
        ),
    }
}

/// Erases all, and writes `want`. Never into a sector that was not read as empty.
fn replace(t: &mut dyn Transport, over_dongle: bool, want: Sector) -> Result<(), OpError> {
    send(t, extra::erase())?;
    if Some(sums(t, over_dongle)?) != Sector::EMPTY.sums() {
        return Err(OpError::device("the controller did not erase the old values"));
    }
    want.settings().try_for_each(|s| send(t, extra::write(s)))
}

fn send(t: &mut dyn Transport, r: commands::Request) -> Result<(), OpError> {
    execute(t, &[r], "write", &mut |_, _, _| {}).map(|_| ())
}

/// Stores what `want` makes of the value of `m`, and leaves those of the others as they are. With `None` nothing is
/// stored, which is the standard. Returns what is stored then.
fn store(
    t: &mut dyn Transport,
    over_dongle: bool,
    m: &Module,
    want: impl Fn(Stored) -> Option<Setting>,
) -> Result<Stored, OpError> {
    let old = all_stored(t, over_dongle).map_err(nothing_changed)?;
    if old.sums() != Some(sums(t, over_dongle).map_err(nothing_changed)?) {
        return Err(not_ours(m, old.of(m)));
    }
    let wanted = want(old.of(m)).map_or(Stored::Nothing, Stored::Value);
    let new = old.with(m, wanted);
    if new == old {
        return Ok(wanted);
    }
    // Into its empty place, if there are others that an erase would take. With none it is erased: the last erase may
    // have been cut off, and cells that only look empty are not reliable.
    let done = match wanted {
        Stored::Value(s) if old.of(m) == Stored::Nothing && old != Sector::EMPTY => send(t, extra::write(s)),
        _ => replace(t, over_dongle, new),
    };
    let now = settle(t, over_dongle, new);
    if now == Ok(new) {
        return Ok(wanted); // also if only an answer was lost
    }
    let why = done.err().map_or_else(not_held, |e| e.msg);
    let is = what_counts(m, (old, new), &now, over_dongle);
    let what = match now {
        // Only something of the others is missing.
        Ok(now) if now.of(m) == wanted => format!("the {} was changed, but not everything worked", m.title),
        _ => format!("the {} was not changed as wanted", m.title),
    };
    Err(OpError::device(format!("{what}: {why}. {is}")))
}

fn nothing_changed(e: OpError) -> OpError {
    OpError { msg: format!("nothing was changed: {}", e.msg), ..e }
}

fn not_held() -> String {
    "the controller does not hold what was written".to_owned()
}

/// Reads what is there after `new` was written, and repairs what can be repaired.
fn settle(t: &mut dyn Transport, over_dongle: bool, new: Sector) -> Result<Sector, OpError> {
    let mut now = all_stored(t, over_dongle);
    // Once more: one lost answer must not cost the values of the others.
    if matches!(now, Ok(n) if n != new) {
        _ = replace(t, over_dongle, new);
        now = all_stored(t, over_dongle);
    }
    // What was cut off is our own write. Left there, everything would be refused from now on.
    if let Ok(n) = now
        && n.only_ours() != n
    {
        let whole = ALL.iter().zip(n.0).filter(|(_, s)| *s != Stored::Other);
        let rest = whole.fold(Sector::EMPTY, |rest, (m, _)| rest.with(m, new.of(m)));
        _ = replace(t, over_dongle, rest);
        now = all_stored(t, over_dongle);
    }
    now
}

/// The way out if something is in the sector that is not ours, mostly a write of ours that was cut off: nothing else may
/// erase it. Keeps every value that is whole. Without `confirm` it only says what it would do.
pub fn repair(t: &mut dyn Transport, confirm: bool) -> Result<Value, OpError> {
    let (over_dongle, _) = find(t, None)?;
    let old = all_stored(t, over_dongle).map_err(nothing_changed)?;
    let damaged = old.sums() != Some(sums(t, over_dongle).map_err(nothing_changed)?);
    let keep = old.only_ours();
    let result = json!({
        "damaged": damaged,
        "repaired": damaged && confirm,
        "kept": keep.settings().map(arguments).collect::<Vec<_>>(),
        "lost": ALL.iter().filter(|m| old.of(m) == Stored::Other).map(|m| m.name).collect::<Vec<_>>(),
    });
    if !damaged || !confirm {
        return Ok(result);
    }
    let done = replace(t, over_dongle, keep);
    let now = settle(t, over_dongle, keep);
    // The values can be right with something else still next to them.
    if now == Ok(keep) && sums(t, over_dongle).is_ok_and(|s| Some(s) == keep.sums()) {
        return Ok(result);
    }
    let why = done.err().map_or_else(not_held, |e| e.msg);
    let values = match now {
        _ if keep == Sector::EMPTY => String::new(),
        Ok(now) if now == keep => ". The settings that could be kept are as before".to_owned(),
        _ => format!(". Settings may be lost. To store them again after the repair: {}", commands_for(keep)),
    };
    let button = if over_dongle { "press a button on the controller, or use the cable, and " } else { "" };
    Err(OpError::device(format!(
        "the settings of the extra functions could not be repaired: {why}{values}. To try it again, {button}give the same \
         command"
    )))
}

/// What the user has to know after a change from `old` to `new` that ended with `now`.
fn what_counts(m: &Module, (old, new): (Sector, Sector), now: &Result<Sector, OpError>, over_dongle: bool) -> String {
    let (noun, standard) = words(m);
    let others = old.with(m, Stored::Nothing);
    if let Ok(now) = now {
        let own = match now.of(m) {
            Stored::Value(_) if now.of(m) == new.of(m) => format!("The new {noun} counts"),
            Stored::Value(_) => format!("The {noun} from before still counts"),
            Stored::Nothing if new.of(m) == Stored::Nothing => {
                format!("No {noun} is stored now, as it should be: {standard}")
            }
            _ => format!("No {noun} is stored now: {standard}. Try it again"),
        };
        let lost = ALL
            .iter()
            .fold(others, |rest, m| if now.of(m) == others.of(m) { rest.with(m, Stored::Nothing) } else { rest });
        return if lost != Sector::EMPTY {
            format!("{own}. Settings of other functions are lost. To store them again: {}", commands_for(lost))
        } else if others != Sector::EMPTY {
            format!("{own}. The settings of the other functions are as before")
        } else {
            own
        };
    }
    let look = format!("8bitdo4linux settings {} get", m.name);
    let mut text = format!(
        "It could not be read back which {noun} is stored now; without a complete one {standard}. Look with \"{look}\""
    );
    if others != Sector::EMPTY {
        text += &format!(". The settings of the other functions may be lost too; they were: {}", commands_for(others));
    }
    if over_dongle && [old, new].iter().any(|s| s.of(&SWITCH_OFF) != Stored::Nothing) {
        let minutes = match new.of(&SWITCH_OFF) {
            Stored::Value(Setting::SwitchOff(t)) if *m == SWITCH_OFF => t.minutes().filter(|m| *m < 15),
            _ => None,
        };
        let new = minutes.map_or(String::new(), |m| format!("{m} min, the new time, or for more than "));
        text += &format!(
            ". If the controller switched itself off just now, it had not been used for more than {new}15 minutes, which \
             count while something is saved. Then the new {noun} may be lost: switch the controller on, press a button \
             and set it again at once, or use the cable"
        );
    }
    text
}

fn get(t: &mut dyn Transport, m: &Module) -> Result<(Stored, Contents), OpError> {
    let (over_dongle, has) = find(t, Some(m))?;
    match stored(t, over_dongle, m)? {
        Stored::Other => Err(not_ours(m, Stored::Other)),
        s => Ok((s, has)),
    }
}

/// `minutes` is `null` for never. `stored` is `false` if it is only the standard.
fn time(s: Stored) -> Value {
    match s {
        Stored::Value(Setting::SwitchOff(t)) => json!({"minutes": t.minutes(), "stored": true}),
        _ => json!({"minutes": 15, "stored": false}),
    }
}

pub fn switch_off_get(t: &mut dyn Transport) -> Result<Value, OpError> {
    get(t, &SWITCH_OFF).map(|(s, _)| time(s))
}

pub fn switch_off_set(t: &mut dyn Transport, want: Option<SwitchOff>) -> Result<Value, OpError> {
    let (over_dongle, _) = find(t, Some(&SWITCH_OFF))?;
    store(t, over_dongle, &SWITCH_OFF, |_| want.map(Setting::SwitchOff)).map(time)
}

fn percent(s: Stored) -> Value {
    match s {
        Stored::Value(Setting::HomeLed(v)) => json!({"percent": v.percent(), "stored": true}),
        _ => json!({"percent": 100, "stored": false}),
    }
}

pub fn home_led_get(t: &mut dyn Transport) -> Result<Value, OpError> {
    get(t, &HOME_LED).map(|(s, _)| percent(s))
}

pub fn home_led_set(t: &mut dyn Transport, want: Option<HomeLed>) -> Result<Value, OpError> {
    let (over_dongle, _) = find(t, Some(&HOME_LED))?;
    store(t, over_dongle, &HOME_LED, |_| want.map(Setting::HomeLed)).map(percent)
}

/// `settings rings set`. What is left out stays as it is stored for the same effect, or is the standard of this one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RingsWant {
    pub kind: Kind,
    pub speed: Option<Percent>,
    pub brightness: Option<Percent>,
    pub color: Option<Colour>,
    pub color2: Option<Colour>,
}

impl RingsWant {
    /// `version` is the one of the function.
    fn over(self, stored: Stored, version: u8) -> Rings {
        let base = match stored {
            Stored::Value(Setting::Rings(r)) if r.kind == self.kind => r,
            _ => Rings::standard_in(version, self.kind),
        };
        Rings {
            kind: self.kind,
            speed: self.speed.unwrap_or(base.speed),
            brightness: self.brightness.unwrap_or(base.brightness),
            color: self.color.unwrap_or(base.color),
            color2: self.color2.unwrap_or(base.color2),
        }
    }
}

/// `on`: the function draws. `shown`: which effect, which is another one than the stored if the star button chose it.
/// `led` is the lighting effect of the controller, `version` the one of the function.
fn ring_light(s: Stored, led: LedEffect, version: u8) -> Outcome {
    let result = match s {
        Stored::Value(Setting::Rings(r)) => {
            let shown = rings::shown(led, Some(r), version).map(|s| s.kind.name());
            json!({
                "on": shown.is_some(), "shown": shown, "stored": true, "effect": r.kind.name(), "speed": r.speed.get(),
                "brightness": r.brightness.get(), "color": hex(r.color), "color2": hex(r.color2), "led": led,
            })
        }
        _ => json!({"on": false, "stored": false, "led": led}),
    };
    Outcome { result, led: Some(led), ..Outcome::default() }
}

pub fn rings_get(t: &mut dyn Transport) -> Result<Outcome, OpError> {
    let (stored, has) = get(t, &RINGS)?;
    let version = has.version(&RINGS);
    let mut o = ring_light(stored, read_led(t, &mut |_, _, _| {})?, version);
    o.result["version"] = json!(version);
    o.result["effects"] = Kind::shown_by(version).iter().map(|k| k.name()).collect();
    Ok(o)
}

/// An update that waits may be a firmware without the function, and then the rings would be dark after the next restart.
fn no_update_waits(t: &mut dyn Transport, over_dongle: bool) -> Result<(), OpError> {
    let [a, b] = Record::read(if over_dongle { Target::ControllerOverDongle } else { Target::ControllerOnCable });
    let (a, b) = (ask(t, a)?, ask(t, b)?);
    let record = parse_read(&a).zip(parse_read(&b)).and_then(|(a, b)| Record::parse([a, b]));
    match record.map(|r| r.is_waiting()) {
        Some(false) => Ok(()),
        Some(true) => Err(OpError {
            code: "device_busy",
            msg:
                "a firmware is waiting in the controller and is installed when it restarts. Do that first: unplug the \
                  cable, hold Home until the controller is off, switch it on again and leave it alone for a minute"
                    .to_owned(),
        }),
        None => Err(OpError::device("the controller refused to say whether an update is waiting in it")),
    }
}

/// First the record, then the lighting effect with which it is shown. The one from before is in `stock` before that, for if
/// the link breaks then, nobody can ask for it any more.
///
/// The effect is a write in the second chip, so with an older version it is only set if it is another one. With the star
/// button (since version 3) that is not known: the second chip hears of a press up to 3 s later, and until then only this
/// command makes the controller forget it.
pub fn rings_set(t: &mut dyn Transport, want: RingsWant, stock: &mut Option<LedEffect>) -> Result<Outcome, OpError> {
    let (over_dongle, has) = find(t, Some(&RINGS))?;
    let version = has.version(&RINGS);
    if !Kind::shown_by(version).contains(&want.kind) {
        return Err(OpError {
            code: "older_function",
            msg: format!(
                "the ring light in the controller is an older version, which does not have the effect \"{}\". Nothing was \
                 changed. Install the extra functions again to get the new one: 8bitdo4linux firmware install --help",
                want.kind.name()
            ),
        });
    }
    no_update_waits(t, over_dongle).map_err(nothing_changed)?;
    let stored = store(t, over_dongle, &RINGS, |old| Some(Setting::Rings(want.over(old, version))))?;
    let off = |e: OpError| OpError {
        msg: format!(
            "the ring light is stored in the controller, but it is not known whether it is switched on: {}. Try it again",
            e.msg
        ),
        ..e
    };
    let before = read_led(t, &mut |_, _, _| {}).map_err(off)?;
    if before == rings::EFFECT && version < STAR_SINCE {
        return Ok(ring_light(stored, before, version));
    }
    if !rings::is_ours(before) {
        *stock = Some(before);
    }
    let now = set_led(t, rings::EFFECT, &mut |_, _, _| {}).map_err(off)?;
    if now != rings::EFFECT {
        return Err(OpError::device(
            "the ring light is stored in the controller, but the controller did not switch it on. It shows its own lights",
        ));
    }
    Ok(ring_light(stored, now, version))
}

/// Back to `stock`, a lighting effect of the controller itself. Works with every firmware, for the effect can be left
/// behind without the function, and then the rings are dark.
pub fn rings_off(t: &mut dyn Transport, stock: Option<LedEffect>) -> Result<Outcome, OpError> {
    let (mut led, was_on) = leave_rings(t, stock, false)?;
    if !was_on {
        match find(t, Some(&RINGS)) {
            Ok((_, has)) if has.version(&RINGS) >= STAR_SINCE => (led, _) = leave_rings(t, Some(led), true)?,
            Err(e) if e.code != "no_function" => return Err(e),
            _ => {}
        }
    }
    Ok(Outcome { result: json!({"on": false, "led": led}), led: Some(led), ..Outcome::default() })
}

/// The lighting effect that the controller has now, never ours, and whether the ring light was on. If not, nothing is
/// written, unless the function has the `star` button: a press that the second chip has not heard of yet would switch it
/// on right after this. The same effect again makes the controller forget it, see [`rings_set`].
pub(super) fn leave_rings(
    t: &mut dyn Transport,
    stock: Option<LedEffect>,
    star: bool,
) -> Result<(LedEffect, bool), OpError> {
    let led = read_led(t, &mut |_, _, _| {})?;
    let was_on = rings::is_ours(led);
    if !was_on && !star {
        return Ok((led, false));
    }
    let now = set_led(t, if was_on { stock.unwrap_or(LedEffect::Dynamic) } else { led }, &mut |_, _, _| {})?;
    if rings::is_ours(now) {
        return Err(OpError::device("the controller did not switch the ring light off"));
    }
    Ok((now, was_on))
}

#[cfg(test)]
mod tests;
