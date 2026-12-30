//! Labels, value conversions and settings patches of the editing pages. GTK-free.

use eightbitdo_proto::profile::{
    BUTTON_COUNT, Button, ENABLE_FLAG, LedEffect, MacroBindings, MacroRecord, MotionMethod, MotionTarget,
    NOT_ENABLE_FLAG, Name, Output, Slot, feature,
};
use eightbitdo_proto::rings;
use serde_json::{Value, json};

/// Human name of a physical input.
pub fn button_label(b: Button) -> &'static str {
    match b {
        Button::A => "A",
        Button::B => "B",
        Button::X => "X",
        Button::Y => "Y",
        Button::Lb => "Left bumper (LB)",
        Button::Rb => "Right bumper (RB)",
        Button::Lt => "Left trigger (LT)",
        Button::Rt => "Right trigger (RT)",
        Button::L3 => "L3 click",
        Button::R3 => "R3 click",
        Button::Select => "Select / View",
        Button::Start => "Start / Menu",
        Button::Share => "Share",
        Button::Home => "Home",
        Button::Up => "D-pad up",
        Button::Down => "D-pad down",
        Button::Left => "D-pad left",
        Button::Right => "D-pad right",
        Button::P1 => "P1 (right paddle)",
        Button::P2 => "P2 (left paddle)",
        Button::P3 => "L4 (P3)",
        Button::P4 => "R4 (P4)",
    }
}

/// What a button can be set to, in the order of the combo box (labels: [`output_label`]). Outputs
/// of unknown firmware behaviour (Swap, Bluetooth connect) are not offered; they still display if
/// already set.
pub const OUTPUT_CHOICES: &[Output] = &[
    Output::A,
    Output::B,
    Output::X,
    Output::Y,
    Output::Lb,
    Output::Rb,
    Output::Lt,
    Output::Rt,
    Output::L3,
    Output::R3,
    Output::Select,
    Output::Start,
    Output::Share,
    Output::Home,
    Output::Up,
    Output::Down,
    Output::Left,
    Output::Right,
    Output::P1,
    Output::P2,
    Output::P3,
    Output::P4,
    Output::Screenshot,
    Output::TurboSingle,
    Output::TurboAuto,
    Output::LeftStickUp,
    Output::LeftStickDown,
    Output::LeftStickLeft,
    Output::LeftStickRight,
    Output::RightStickUp,
    Output::RightStickDown,
    Output::RightStickLeft,
    Output::RightStickRight,
    Output::Disabled,
];

/// What a button can press together with others, in the order of the dialog. Left out are outputs that the
/// controller sends in no combination, or that silence the whole button ([`Output::parts`], from the code of
/// firmware 1.10), and P1 to R4, which games in X-input never see.
pub const COMBINABLE: &[Output] = &[
    Output::A,
    Output::B,
    Output::X,
    Output::Y,
    Output::Lb,
    Output::Rb,
    Output::Lt,
    Output::Rt,
    Output::L3,
    Output::R3,
    Output::Select,
    Output::Start,
    Output::Up,
    Output::Down,
    Output::Left,
    Output::Right,
    Output::Home,
];

/// What the dialog for several buttons shows for a button that is set to `now`, with what is pressed.
/// A combination keeps everything it has, also what is not offered; another function that cannot be
/// combined is no start for one.
pub fn combination(now: Output) -> Vec<(Output, bool)> {
    let parts = now.parts();
    let start: &[Output] = if parts.len() > 1 || COMBINABLE.contains(&parts[0]) { &parts } else { &[] };
    let more = start.iter().filter(|o| !COMBINABLE.contains(o));
    COMBINABLE.iter().chain(more).map(|o| (*o, start.contains(o))).collect()
}

/// Outputs that silence the whole button, also in a combination. From the code of firmware 1.10.
const SILENCING: &[Output] = &[Output::Share, Output::TurboAuto, Output::Swap, Output::LeftStickRight];

/// What the dialog for several buttons says about the parts of a combination that it does not offer.
pub fn not_offered_note(parts: &[Output]) -> String {
    let silencing: Vec<String> = parts.iter().filter(|o| SILENCING.contains(o)).map(|o| part_label(*o)).collect();
    let set = "Set by another program.";
    if silencing.is_empty() {
        return set.to_owned();
    }
    format!("{set} The button does nothing while this is selected: {}.", silencing.join(", "))
}

/// Buttons that may start a macro or enable motion control (the vendor app's list).
pub const TRIGGER_CHOICES: &[Output] = &[
    Output::A,
    Output::B,
    Output::X,
    Output::Y,
    Output::Up,
    Output::Down,
    Output::Left,
    Output::Right,
    Output::P1,
    Output::P2,
    Output::P3,
    Output::P4,
    Output::Lb,
    Output::Lt,
    Output::L3,
    Output::Rb,
    Output::Rt,
    Output::R3,
    Output::Select,
    Output::Start,
];

/// Label of any output, including combinations ("A + B") and values without a name.
///
/// The codes mean what their names say (measured on the controller: code `A`, 0x2000, comes out as
/// A). The vendor app's table for deleted profiles has them crossed; do not follow it.
pub fn output_label(o: Output) -> String {
    match o {
        Output::A => "A".into(),
        Output::B => "B".into(),
        Output::X => "X".into(),
        Output::Y => "Y".into(),
        Output::Lb => "Left bumper (LB)".into(),
        Output::Rb => "Right bumper (RB)".into(),
        Output::Lt => "Left trigger (LT)".into(),
        Output::Rt => "Right trigger (RT)".into(),
        Output::L3 => "L3 click".into(),
        Output::R3 => "R3 click".into(),
        Output::Select => "Select / View".into(),
        Output::Start => "Start / Menu".into(),
        Output::Share => "Share".into(),
        Output::Home => "Home".into(),
        Output::Up => "D-pad up".into(),
        Output::Down => "D-pad down".into(),
        Output::Left => "D-pad left".into(),
        Output::Right => "D-pad right".into(),
        Output::P1 => "P1 (right paddle)".into(),
        Output::P2 => "P2 (left paddle)".into(),
        Output::P3 => "L4 (P3)".into(),
        Output::P4 => "R4 (P4)".into(),
        Output::Screenshot => "Screenshot".into(),
        Output::TurboSingle => "Turbo (single)".into(),
        Output::TurboAuto => "Turbo (auto-repeat)".into(),
        Output::LeftStickUp => "Left stick up".into(),
        Output::LeftStickDown => "Left stick down".into(),
        Output::LeftStickLeft => "Left stick left".into(),
        Output::LeftStickRight => "Left stick right".into(),
        Output::RightStickUp => "Right stick up".into(),
        Output::RightStickDown => "Right stick down".into(),
        Output::RightStickLeft => "Right stick left".into(),
        Output::RightStickRight => "Right stick right".into(),
        Output::Disabled => "Disabled".into(),
        Output::Swap => "Swap (unverified)".into(),
        Output::BtCon => "Bluetooth connect (unverified)".into(),
        Output::Other(v) => match o.parts()[..] {
            [Output::Other(_)] => format!("Unknown (0x{v:X})"),
            [one] => output_label(one),
            ref parts => parts.iter().map(|p| part_label(*p)).collect::<Vec<_>>().join(" + "),
        },
    }
}

/// Name of an output in a combination: a list has little room for it.
pub fn part_label(o: Output) -> String {
    let short = match o {
        Output::Lb => "LB",
        Output::Rb => "RB",
        Output::Lt => "LT",
        Output::Rt => "RT",
        Output::L3 => "L3",
        Output::R3 => "R3",
        Output::Select => "Select",
        Output::Start => "Start",
        Output::Up => "Up",
        Output::Down => "Down",
        Output::Left => "Left",
        Output::Right => "Right",
        Output::P1 => "P1",
        Output::P2 => "P2",
        Output::P3 => "L4",
        Output::P4 => "R4",
        _ => return output_label(o),
    };
    short.to_owned()
}

pub fn output_labels(list: &[Output]) -> Vec<String> {
    list.iter().map(|o| output_label(*o)).collect()
}

/// Short name of an input for lists.
pub fn button_short(b: Button) -> &'static str {
    match b {
        Button::A => "A",
        Button::B => "B",
        Button::X => "X",
        Button::Y => "Y",
        Button::Lb => "LB",
        Button::Rb => "RB",
        Button::Lt => "LT",
        Button::Rt => "RT",
        Button::L3 => "L3 click",
        Button::R3 => "R3 click",
        Button::Select => "Select / View",
        Button::Start => "Start / Menu",
        Button::Share => "Share",
        Button::Home => "Home",
        Button::Up => "Up",
        Button::Down => "Down",
        Button::Left => "Left",
        Button::Right => "Right",
        Button::P1 => "P1 (right paddle)",
        Button::P2 => "P2 (left paddle)",
        Button::P3 => "L4 (P3)",
        Button::P4 => "R4 (P4)",
    }
}

/// What the Buttons picture tells a screen reader: the selected input and what it acts as.
pub fn selection_description(sel: Option<(Button, Output)>) -> String {
    match sel {
        Some((b, o)) => format!("Selected: {}, acts as {}", button_short(b), output_label(o)),
        None => "No button selected. Use the arrow keys to choose one.".into(),
    }
}

/// Groups of the button list: title and members.
pub const BUTTON_GROUPS: &[(&str, &[Button])] = &[
    ("Face buttons", &[Button::A, Button::B, Button::X, Button::Y]),
    ("Shoulders and triggers", &[Button::Lb, Button::Rb, Button::Lt, Button::Rt]),
    ("Sticks", &[Button::L3, Button::R3]),
    ("D-pad", &[Button::Up, Button::Down, Button::Left, Button::Right]),
    ("System", &[Button::Select, Button::Start, Button::Share, Button::Home]),
    ("Extra buttons", &[Button::P1, Button::P2, Button::P3, Button::P4]),
];

/// Factory mapping of an input: every button is itself, and the extra buttons (P1..P4) do nothing
/// (seen on a factory-fresh controller; on the hardware, with no profile active, P1, P2, L4 and R4
/// send no input at all).
pub fn default_output(b: Button) -> Output {
    match b {
        Button::A => Output::A,
        Button::B => Output::B,
        Button::X => Output::X,
        Button::Y => Output::Y,
        Button::Lb => Output::Lb,
        Button::Rb => Output::Rb,
        Button::Lt => Output::Lt,
        Button::Rt => Output::Rt,
        Button::L3 => Output::L3,
        Button::R3 => Output::R3,
        Button::Select => Output::Select,
        Button::Start => Output::Start,
        Button::Share => Output::Share,
        Button::Home => Output::Home,
        Button::Up => Output::Up,
        Button::Down => Output::Down,
        Button::Left => Output::Left,
        Button::Right => Output::Right,
        Button::P1 => Output::Disabled,
        Button::P2 => Output::Disabled,
        Button::P3 => Output::Disabled,
        Button::P4 => Output::Disabled,
    }
}

/// The code of the button itself, whatever it is mapped to: what starts a macro.
pub fn own_code(b: Button) -> Output {
    match b {
        Button::P1 => Output::P1,
        Button::P2 => Output::P2,
        Button::P3 => Output::P3,
        Button::P4 => Output::P4,
        b => default_output(b),
    }
}

/// The macro bindings the Buttons page edits, tidied up: a button can be left in an unused record (a
/// macro deleted elsewhere while its button was edited), and versions up to 0.1.5 wrote a `total_cnt`
/// that left macros out.
pub fn bindings(s: &Slot) -> MacroBindings {
    let mut m = s.macros;
    m.tidy();
    m
}

/// The macro that pressing `b` plays; it replaces what the button is mapped to.
pub fn macro_on(m: &MacroBindings, b: Button) -> Option<usize> {
    m.used().into_iter().find(|(_, r)| r.key_map == own_code(b)).map(|(i, _)| i)
}

/// Makes `b` start macro `index`, or none. A button starts one macro and a macro has one start
/// button: what was bound before stays as a macro without a start button.
pub fn bind_macro(m: &mut MacroBindings, b: Button, index: Option<usize>) {
    let code = own_code(b);
    m.records.iter_mut().filter(|r| r.key_map == code).for_each(|r| r.key_map = Output::Disabled);
    if let Some(i) = index {
        m.records[i].key_map = code;
    }
}

/// The places in a profile for new macros with these names, or `None` if there is no room for all. One
/// whose saving broke off is written again in its old place.
pub fn places(m: &MacroBindings, names: &[&str]) -> Option<Vec<usize>> {
    let (used, incomplete) = (m.used(), m.incomplete());
    let free = |i: &usize| !used.iter().chain(&incomplete).any(|(u, _)| u == i);
    let mut out: Vec<usize> = Vec::new();
    for name in names {
        let again = incomplete.iter().filter(|(_, r)| r.name.text().as_deref() == Some(name)).map(|(i, _)| *i);
        let at = again.chain((0..m.records.len()).filter(free)).find(|i| !out.contains(i))?;
        out.push(at);
    }
    Some(out)
}

/// Name of a macro, or "Macro N".
pub fn macro_title(index: usize, r: &MacroRecord) -> String {
    r.name.text().filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Macro {}", index + 1))
}

/// What "no profile active" is called everywhere: the controller then runs its factory settings.
pub const NO_PROFILE: &str = "Factory default";

/// The name somebody gave a profile. "Profile 1" is none, in any slot: it only tells where the profile was
/// set up, and a copy of it in slot 2 would read "Profile 2: Profile 1".
fn given_name(name: Option<&str>) -> Option<&str> {
    name.filter(|n| {
        !n.trim().is_empty() && !(1..=eightbitdo_proto::profile::SLOT_COUNT).any(|i| *n == format!("Profile {i}"))
    })
}

/// Only the name of the profile in a slot: "GTA", or "Profile 1" if it has none.
pub fn slot_name(index: usize, name: Option<&str>) -> String {
    given_name(name).map_or_else(|| format!("Profile {}", index + 1), str::to_owned)
}

/// Name of a profile slot: "Profile 1: GTA", "Profile 3 (empty)" (not set up). One name for an
/// empty slot, so the lists, dialogs and the status bar agree.
pub fn slot_title(index: usize, name: Option<&str>, valid: bool) -> String {
    match (valid, given_name(name)) {
        (true, Some(n)) => format!("Profile {}: {n}", index + 1),
        (true, _) => format!("Profile {}", index + 1),
        (false, _) => format!("Profile {} (empty)", index + 1),
    }
}

/// The profile a slot starts from when nothing is stored there: factory mapping, stick and trigger
/// ranges, strength, motion off, the app's default lighting colours. Named "Profile N".
pub fn default_slot(index: usize) -> Slot {
    use eightbitdo_proto::profile::{Colour, Config, LED_COUNT, Marker, MotionMethod, MotionTarget};
    let mut s = Config::default().slots[0].clone();
    s.marker = Marker::ENABLED;
    s.name = Name::new(&format!("Profile {}", index + 1)).expect("short");
    s.rumble = eightbitdo_proto::profile::Rumble { marker: Marker::ENABLED, left: 1.0, right: 1.0 };
    s.sticks = eightbitdo_proto::profile::Sticks {
        marker: Marker::ENABLED,
        left_start: 17,
        left_end: 128,
        right_start: 17,
        right_end: 128,
    };
    s.triggers = eightbitdo_proto::profile::Triggers {
        marker: Marker::ENABLED,
        lt_start: 0,
        lt_end: 255,
        rt_start: 0,
        rt_end: 255,
    };
    s.special = eightbitdo_proto::profile::Special { marker: Marker::ENABLED, features: 0 };
    s.map = eightbitdo_proto::profile::ButtonMap {
        marker: Marker::ENABLED,
        outputs: std::array::from_fn(|i| default_output(Button::ALL[i])),
    };
    s.macros.marker = Marker::ENABLED;
    s.macros.total_cnt = 0;
    s.macros.records.fill(MacroRecord::UNUSED);
    s.x_rumble = eightbitdo_proto::profile::XRumble {
        marker: Marker::ENABLED,
        left_start: 1,
        left_end: 100,
        right_start: 1,
        right_end: 100,
    };
    s.motion = eightbitdo_proto::profile::Motion {
        marker: Marker::NOT_ENABLED,
        button: Output::Disabled,
        method: MotionMethod::None,
        sensitivity: 10,
        dead_zone: 40,
        target: MotionTarget::Off,
    };
    s.dynamic = eightbitdo_proto::profile::Dynamic {
        marker: Marker::ENABLED,
        colour: Colour(0x260032),
        background: Colour(0x084E50),
    };
    s.hotwheel = eightbitdo_proto::profile::Hotwheel {
        marker: Marker::ENABLED,
        colour: Colour(0xCC6200),
        background: Colour(0xCC0000),
        speed: 7,
    };
    s.single = eightbitdo_proto::profile::Single { marker: Marker::ENABLED, colours: [Colour(0x7E3200); LED_COUNT] };
    s
}

/// Whether a slider value (shown rounded) differs from the factory value: what the orange dot and
/// the reset button of a setting row go by. The factory values are those of [`default_slot`].
pub fn scale_differs(v: f64, factory: u8) -> bool {
    v.round() as u8 != factory
}

/// The factory level of the vibration sliders (0..=5).
pub fn factory_level(strength: f32) -> u8 {
    eightbitdo_proto::profile::Rumble::value_to_level(strength)
}

/// RFC 7386 merge patch of JSON values (arrays and scalars replace).
pub fn merge_patch(base: &mut Value, patch: &Value) {
    match patch {
        Value::Object(p) => {
            if !base.is_object() {
                *base = json!({});
            }
            let b = base.as_object_mut().expect("object");
            for (k, v) in p {
                if v.is_null() {
                    b.remove(k);
                } else {
                    merge_patch(b.entry(k.clone()).or_insert(Value::Null), v);
                }
            }
        }
        other => *base = other.clone(),
    }
}

/// Puts what was changed from `base` to `mine` into `theirs` and keeps the rest of it: single
/// buttons and lights of a list, single bits of the feature word.
pub fn merge_edits(base: &Value, mine: &Value, theirs: &mut Value) {
    match (base, mine, theirs) {
        (Value::Object(b), Value::Object(m), Value::Object(t)) => {
            for (k, t) in t.iter_mut() {
                let (Some(b), Some(m)) = (b.get(k), m.get(k)) else { continue };
                match (b.as_u64(), m.as_u64(), t.as_u64()) {
                    (Some(b), Some(m), Some(old)) if k == "features" => *t = json!(old & !(b ^ m) | m & (b ^ m)),
                    _ => merge_edits(b, m, t),
                }
            }
        }
        (Value::Array(b), Value::Array(m), Value::Array(t)) if b.len() == m.len() && m.len() == t.len() => {
            b.iter().zip(m).zip(t).for_each(|((b, m), t)| merge_edits(b, m, t));
        }
        (b, m, t) if b != m => *t = m.clone(),
        _ => {}
    }
}

/// After [`merge_edits`]: a button chosen for a macro here is taken from a macro that got it
/// elsewhere meanwhile, as in [`bind_macro`]. The merge looks at one macro at a time. `now`: what the
/// controller has. A macro that is deleted or incomplete there gets no button.
pub fn keep_chosen_buttons(
    base: &MacroBindings,
    mine: &MacroBindings,
    now: &MacroBindings,
    merged: &mut MacroBindings,
) {
    for (r, now) in merged.records.iter_mut().zip(&now.records).filter(|(_, now)| !now.is_used()) {
        *r = *now;
    }
    for i in 0..merged.records.len() {
        let r = merged.records[i];
        if mine.records[i].key_map != base.records[i].key_map && r.key_map != Output::Disabled && r.is_used() {
            let others = merged.records.iter_mut().enumerate().filter(|(j, o)| *j != i && o.key_map == r.key_map);
            others.for_each(|(_, o)| o.key_map = Output::Disabled);
        }
    }
}

/// Before [`merge_edits`], when the macro editor has just saved macro `index`: the start button it
/// got there (`now`) is the later choice, so the unsaved one (`mine`) is dropped, and also that of
/// another macro for the same button. Returns that other macro.
pub fn keep_saved_button(
    base: &MacroBindings,
    mine: &mut MacroBindings,
    now: &MacroBindings,
    index: usize,
) -> Option<usize> {
    let (old, saved) = (base.records[index], now.records[index].key_map);
    if old.is_used() && old.key_map == saved {
        return None; // not chosen there, only kept
    }
    mine.records[index].key_map = old.key_map;
    let same = |i: &usize| *i != index && saved != Output::Disabled && mine.records[*i].key_map == saved;
    let other = (0..mine.records.len()).filter(same).find(|i| base.records[*i].key_map != saved)?;
    mine.records[other].key_map = base.records[other].key_map;
    Some(other)
}

/// Stick range 0..=128 as percent.
pub fn stick_percent(raw: f64) -> f64 {
    (raw * 100.0 / 128.0).round()
}

/// Trigger range 0..=255 as percent.
pub fn trigger_percent(raw: f64) -> f64 {
    (raw * 100.0 / 255.0).round()
}

pub const LED_CHOICES: &[(LedEffect, &str, &str)] = &[
    (LedEffect::Dynamic, "Dynamic", "Colors follow the controller state."),
    (LedEffect::Hotwheel, "Fire Ring", "An animated ring of light."),
    (LedEffect::Custom, "Custom", "Your own color for every light."),
    (LedEffect::Off, "Off", "No lighting."),
];

/// Title and hint for effects that are not offered: one of the extra function "ring light" while it is not known which one,
/// and any that we do not know.
pub const RING_LIGHT: (&str, &str) = ("Ring light", "Any other effect switches it off.");
/// The same if the controller cannot show it.
pub const RING_LIGHT_DARK: (&str, &str) = ("Ring light (dark)", "Choose another effect.");
/// The hint is short, or a narrow window cuts the title off.
pub const UNKNOWN_EFFECT: (&str, &str) = ("Unknown", "Not offered here.");

/// Title and hint of an effect.
pub fn about_effect(led: LedEffect) -> (&'static str, &'static str) {
    let offered = LED_CHOICES.iter().find(|c| c.0 == led).map(|c| (c.1, c.2));
    offered.unwrap_or(if rings::is_ours(led) { RING_LIGHT } else { UNKNOWN_EFFECT })
}

/// What "Steers" offers. "Off" is a real stored value too, but no choice: the switch covers it.
pub const TARGET_CHOICES: &[(MotionTarget, &str)] =
    &[(MotionTarget::RightStick, "Right stick"), (MotionTarget::LeftStick, "Left stick")];

/// Why a macro name cannot be used (the upload button stays disabled, the entry shows it), `None` if valid.
pub fn macro_name_error(text: &str) -> Option<&'static str> {
    if text.trim().is_empty() {
        Some("Give the macro a name.")
    } else if Name::new(text).is_err() {
        Some("The name is too long: at most 16 characters.")
    } else {
        None
    }
}

/// A dead zone cannot go above its outer limit and the limit not below the dead zone: the slider
/// stops there, so the state that Apply would reject cannot be entered.
pub fn clamp_dead_zone(v: f64, limit: f64) -> f64 {
    v.min(limit)
}

pub fn clamp_outer_limit(v: f64, dead_zone: f64) -> f64 {
    v.max(dead_zone)
}

pub const METHOD_CHOICES: &[(MotionMethod, &str)] = &[
    (MotionMethod::None, "Not set"),
    (MotionMethod::Hold, "Hold the button"),
    (MotionMethod::Toggle, "Press to toggle"),
];

fn enabled() -> u32 {
    ENABLE_FLAG
}

/// The Buttons page: the mapping and what starts the macros, in one patch and so in one write.
pub fn buttons_patch(outputs: &[Output; BUTTON_COUNT], macros: &MacroBindings) -> Value {
    let mut p = json!({"map": {"marker": enabled(), "outputs": outputs}});
    if macros.marker.is_enabled() {
        p["macros"] = json!(macros);
    }
    p
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StickRanges {
    pub left_start: u8,
    pub left_end: u8,
    pub right_start: u8,
    pub right_end: u8,
}

/// Dead zone must not exceed the outer limit.
pub fn check_ranges(what: &str, start: u8, end: u8) -> Result<(), String> {
    if start > end { Err(format!("{what}: the dead zone cannot be larger than the outer limit.")) } else { Ok(()) }
}

pub fn sticks_patch(r: StickRanges) -> Value {
    json!({"sticks": {"marker": enabled(), "left_start": r.left_start, "left_end": r.left_end,
        "right_start": r.right_start, "right_end": r.right_end}})
}

pub fn triggers_patch(r: StickRanges) -> Value {
    json!({"triggers": {"marker": enabled(), "lt_start": r.left_start, "lt_end": r.left_end,
        "rt_start": r.right_start, "rt_end": r.right_end}})
}

/// New feature word: only the given bits change, every other bit (also unknown ones) is kept.
pub fn features_with(current: u32, changes: &[(u32, bool)]) -> u32 {
    changes.iter().fold(current, |f, (mask, on)| if *on { f | mask } else { f & !mask })
}

pub fn special_patch(features: u32) -> Value {
    json!({"special": {"marker": enabled(), "features": features}})
}

pub const SWAP_BITS: (u32, u32) = (feature::SWAP_STICKS, feature::SWAP_TRIGGERS);

pub fn rumble_patch(left_level: u8, right_level: u8) -> Value {
    use eightbitdo_proto::profile::Rumble;
    json!({"rumble": {"marker": enabled(),
        "left": Rumble::level_to_value(left_level), "right": Rumble::level_to_value(right_level)}})
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSettings {
    pub on: bool,
    pub target: MotionTarget,
    pub method: MotionMethod,
    pub button: Output,
    pub sensitivity: u8,
    pub dead_zone: u8,
}

pub fn motion_patch(m: MotionSettings) -> Value {
    json!({"motion": {"marker": if m.on { enabled() } else { NOT_ENABLE_FLAG }, "button": m.button,
        "method": m.method, "sensitivity": m.sensitivity, "dead_zone": m.dead_zone, "target": m.target}})
}

pub fn name_patch(name: &str) -> Value {
    json!({"name": name})
}

/// The vendor app's colour presets: pure LED colours.
pub const LED_PRESETS: [((u8, u8, u8), &str); 7] = [
    ((0xFF, 0x00, 0x00), "Red"),
    ((0x8B, 0x00, 0xFF), "Violet"),
    ((0x00, 0x00, 0xFF), "Blue"),
    ((0x00, 0x7F, 0xFF), "Azure"),
    ((0x00, 0xFF, 0x00), "Green"),
    ((0xFF, 0xFF, 0x00), "Yellow"),
    ((0xFF, 0xA5, 0x00), "Orange"),
];

/// The lighting colours of one profile (the effect itself is controller-wide, see #66).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lighting {
    /// Dynamic: the colour that follows input, and the background.
    pub dynamic: ((u8, u8, u8), (u8, u8, u8)),
    /// Fire Ring: ring colour and background.
    pub hotwheel: ((u8, u8, u8), (u8, u8, u8)),
    /// Fire Ring speed, 1..=15.
    pub speed: u8,
    /// Custom: every light (0..12 left ring, 12..24 right ring).
    pub single: [(u8, u8, u8); eightbitdo_proto::profile::LED_COUNT],
}

impl Lighting {
    /// The brightest channel of all colours, 0..=255. The firmware has no brightness setting: the
    /// vendor app's "Dark … Light" slider only darkens the colours it writes, and so does ours.
    pub fn brightness(&self) -> u8 {
        let all = [self.dynamic.0, self.dynamic.1, self.hotwheel.0, self.hotwheel.1].into_iter().chain(self.single);
        all.map(|(r, g, b)| r.max(g).max(b)).max().unwrap_or(0)
    }

    /// Every colour times `num / den` (rounded); the speed stays.
    pub fn scaled(&self, num: u8, den: u8) -> Lighting {
        let den = u32::from(den.max(1));
        let ch = |v: u8| ((u32::from(v) * u32::from(num) + den / 2) / den).min(255) as u8;
        let c = |(r, g, b): (u8, u8, u8)| (ch(r), ch(g), ch(b));
        Lighting {
            dynamic: (c(self.dynamic.0), c(self.dynamic.1)),
            hotwheel: (c(self.hotwheel.0), c(self.hotwheel.1)),
            speed: self.speed,
            single: self.single.map(c),
        }
    }

    /// For these wheel colours at brightness `v`: what they and the brightness have to be so that the light
    /// `c` is possible too, if it is brighter than `v`. The light of the others stays exactly the same.
    pub fn room_for(&self, v: u8, c: (u8, u8, u8)) -> Option<(Lighting, u8)> {
        let top = c.0.max(c.1).max(c.2);
        (top > v).then(|| (self.scaled(v, 255).scaled(255, top), top))
    }

    pub fn of(s: &Slot) -> Lighting {
        Lighting {
            dynamic: (s.dynamic.colour.rgb(), s.dynamic.background.rgb()),
            hotwheel: (s.hotwheel.colour.rgb(), s.hotwheel.background.rgb()),
            speed: s.hotwheel.speed.clamp(1, 15),
            single: s.single.colours.map(|c| c.rgb()),
        }
    }
}

/// The effect among those of [`LED_CHOICES`]; codes that are not in it appear as Off.
pub fn shown_effect(led: Option<LedEffect>) -> LedEffect {
    led.filter(|l| LED_CHOICES.iter().any(|(e, _, _)| e == l)).unwrap_or(LedEffect::Off)
}

/// What a colour wheel (full-brightness colours) shows for the factory colour `f` at brightness
/// `v`. Above the factory brightness the wheel colour is darker, so the light keeps its colour.
pub fn factory_on_wheel((r, g, b): (u8, u8, u8), v: u8, factory_v: u8) -> (u8, u8, u8) {
    let den = u32::from(v.max(factory_v).max(1));
    let ch = |c: u8| ((u32::from(c) * 255 + den / 2) / den).min(255) as u8;
    (ch(r), ch(g), ch(b))
}

/// The light of a wheel colour at brightness `v`, as [`Lighting::scaled`] sends it.
pub fn dimmed(c: (u8, u8, u8), v: u8) -> (u8, u8, u8) {
    let dim = |c: u8| ((u16::from(c) * u16::from(v) + 127) / 255) as u8;
    (dim(c.0), dim(c.1), dim(c.2))
}

/// The wheel colour that gives exactly the light `c` at brightness `v`, which must not be below its
/// brightest channel, see [`Lighting::room_for`].
pub fn typed_on_wheel(c: (u8, u8, u8), v: u8) -> (u8, u8, u8) {
    factory_on_wheel(c, v, 0)
}

/// Do two wheel colours give different light at brightness `v`? One step per channel is rounding.
pub fn wheel_differs(a: (u8, u8, u8), b: (u8, u8, u8), v: u8) -> bool {
    let dim = |c: u8| (i32::from(c) * i32::from(v) + 127) / 255;
    [(a.0, b.0), (a.1, b.1), (a.2, b.2)].iter().any(|(x, y)| (dim(*x) - dim(*y)).abs() > 1)
}

/// The slider value for `l`: all colours black means "nothing chosen yet", not "0 %", or the first
/// colour picked would stay invisible.
pub fn brightness_shown(l: &Lighting) -> u8 {
    match l.brightness() {
        0 => 255,
        v => v,
    }
}

/// The patch for the edited colours, or `None` if they are those of `loaded`: changing only the
/// controller-wide effect must not write the profile (on an empty slot that would create one).
pub fn lighting_change(loaded: &Slot, l: &Lighting) -> Option<Value> {
    (Lighting::of(loaded) != *l).then(|| lighting_patch(l))
}

/// All three colour records of a profile in one merge patch (the daemon writes only what changed).
pub fn lighting_patch(l: &Lighting) -> Value {
    use eightbitdo_proto::profile::Colour;
    let c = |rgb: (u8, u8, u8)| Colour::from_rgb(rgb.0, rgb.1, rgb.2).0;
    json!({
        "dynamic": {"marker": enabled(), "colour": c(l.dynamic.0), "background": c(l.dynamic.1)},
        "hotwheel": {"marker": enabled(), "colour": c(l.hotwheel.0), "background": c(l.hotwheel.1),
            "speed": l.speed.clamp(1, 15)},
        "single": {"marker": enabled(), "colours": l.single.iter().map(|rgb| c(*rgb)).collect::<Vec<_>>()},
    })
}

pub use eightbitdo_proto::kept::copy_without_macros;

/// Macros of a slot that are in use.
pub fn used_macros(s: &Slot) -> Vec<(usize, &MacroRecord)> {
    s.macros.used()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eightbitdo_proto::profile::Config;

    fn slot0() -> Slot {
        Config::from_slice(include_bytes!("../../proto/tests/fixtures/img_17_R_972.bin")).unwrap().slots[0].clone()
    }

    /// Why: the face buttons were once crossed here (A was written as B). Profiles made by the app
    /// then swapped A with B and X with Y in games. The codes were measured on the controller.
    #[test]
    fn face_buttons_are_not_crossed() {
        for (b, code) in [(Button::A, 0x2000), (Button::B, 0x1000), (Button::X, 0x10), (Button::Y, 0x20)] {
            assert_eq!(default_output(b).raw(), code);
            assert_eq!(output_label(default_output(b)), button_short(b));
        }
    }

    /// A screen reader hears the same names the list shows.
    #[test]
    fn selection_description_uses_the_shown_labels() {
        assert_eq!(selection_description(Some((Button::B, default_output(Button::B)))), "Selected: B, acts as B");
        assert_eq!(selection_description(Some((Button::B, Output::A))), "Selected: B, acts as A");
        assert!(selection_description(None).starts_with("No button selected"));
    }

    #[test]
    fn every_button_and_choice_has_a_label_and_the_lists_have_no_duplicates() {
        for b in Button::ALL {
            assert!(!button_label(b).is_empty() && !button_short(b).is_empty());
        }
        for list in [OUTPUT_CHOICES, TRIGGER_CHOICES] {
            for (i, o) in list.iter().enumerate() {
                assert!(list[i + 1..].iter().all(|p| p != o), "duplicate {o:?}");
            }
            let labels = output_labels(list);
            for (i, l) in labels.iter().enumerate() {
                assert!(!labels[i + 1..].contains(l), "label {l} twice");
            }
        }
        for o in TRIGGER_CHOICES {
            assert!(OUTPUT_CHOICES.contains(o), "{o:?} not mappable");
        }
    }

    #[test]
    fn button_groups_cover_every_button_once() {
        let all: Vec<Button> = BUTTON_GROUPS.iter().flat_map(|(_, b)| b.iter().copied()).collect();
        assert_eq!(all.len(), BUTTON_COUNT);
        for b in Button::ALL {
            assert_eq!(all.iter().filter(|x| **x == b).count(), 1, "{b:?}");
        }
    }

    #[test]
    fn factory_mapping_reads_as_identity_for_every_button() {
        // The point of the display translation: no row says "A acts as B" at the factory setting.
        assert_eq!(output_label(default_output(Button::A)), "A");
        assert_eq!(output_label(default_output(Button::B)), "B");
        assert_eq!(output_label(default_output(Button::X)), "X");
        assert_eq!(output_label(default_output(Button::Y)), "Y");
    }

    #[test]
    fn unknown_outputs_still_get_a_label() {
        assert_eq!(output_label(Output::Other(0x8000_0000)), "Unknown (0x80000000)");
    }

    /// Why: "Unknown" hid what the button does; a part without a name must not be hidden either.
    #[test]
    fn a_combination_names_everything_the_button_presses() {
        assert_eq!(output_label(Output::Other(0x3000)), "A + B");
        assert_eq!(output_label(Output::Other(0x4240)), "LT + Up + Right");
        assert_eq!(output_label(Output::Other(0x8000_2000)), "A + Unknown (0x80000000)");
        assert_eq!(output_label(Output::Other(0x2000)), "A", "a plain value written as a number");
    }

    /// Why: Share, Turbo or a stick direction would silence the button, so they must not be offered; but
    /// what a combination of another program has must be seen and kept.
    #[test]
    fn the_dialog_offers_what_works_and_hides_nothing() {
        assert_eq!(COMBINABLE.iter().fold(0, |all, o| all | o.raw()), 0x2_FFFF);
        let pressed =
            |now| -> Vec<Output> { combination(now).into_iter().filter(|(_, on)| *on).map(|(o, _)| o).collect() };
        assert_eq!(pressed(Output::A), [Output::A]);
        for none in [Output::Disabled, Output::Share, Output::P1, Output::Other(0x8000_0000)] {
            assert_eq!((pressed(none), combination(none).len()), (vec![], COMBINABLE.len()), "{none:?}");
        }
        for raw in [0x3000, 0x1_2000, 0x8000_2000, 0x0800_2001] {
            assert_eq!(pressed(Output::Other(raw)).iter().fold(0, |all, o| all | o.raw()), raw, "{raw:#x}");
        }
    }

    /// Why: with Share in it the button is dead. Who adds A to such a combination has to be told.
    #[test]
    fn the_dialog_says_what_silences_the_button() {
        let note = |raw| not_offered_note(&Output::Other(raw).parts());
        assert_eq!(note(0x8000_2000), "Set by another program.");
        assert!(note(0x1_2000).ends_with("does nothing while this is selected: Share."), "{}", note(0x1_2000));
        // A right stick direction in a combination is Swap and a button.
        assert!(
            note(0x0901_2001).ends_with(": Share, Turbo (auto-repeat), Swap (unverified)."),
            "{}",
            note(0x0901_2001)
        );
        assert!(note(0x1000_2000).ends_with(": Left stick right."));
    }

    /// Why: files, scripts and other versions of the daemon and the app use this form.
    #[test]
    fn a_combination_is_stored_as_a_number() {
        let v = json!({"Other": 0x3000});
        assert_eq!(json!(Output::from_raw(0x3000)), v);
        assert_eq!(serde_json::from_value::<Output>(v).unwrap(), Output::Other(0x3000));
    }

    #[test]
    fn default_table_maps_the_inputs_one_to_one_and_leaves_extra_buttons_unassigned() {
        let mut seen: Vec<_> = Button::ALL
            .iter()
            .filter(|b| !matches!(b, Button::P1 | Button::P2 | Button::P3 | Button::P4))
            .map(|b| default_output(*b))
            .collect();
        seen.sort_by_key(|o| o.raw());
        seen.dedup();
        assert_eq!(seen.len(), BUTTON_COUNT - 4);
        // Why: the extra buttons are unassigned at the factory; showing them as "changed" would be a lie.
        for b in [Button::P1, Button::P2, Button::P3, Button::P4] {
            assert_eq!(default_output(b), Output::Disabled);
        }
    }

    #[test]
    fn percent_conversion_covers_the_full_range() {
        assert_eq!(stick_percent(0.0), 0.0);
        assert_eq!(stick_percent(128.0), 100.0);
        assert_eq!(stick_percent(17.0), 13.0);
        assert_eq!(trigger_percent(255.0), 100.0);
        assert_eq!(trigger_percent(77.0), 30.0);
    }

    #[test]
    fn feature_changes_keep_unknown_bits() {
        let f = 0x8000 | 0x10000 | feature::INVERT_LEFT_X;
        let n = features_with(f, &[(feature::INVERT_LEFT_X, false), (feature::SWAP_TRIGGERS, true)]);
        assert_eq!(n, 0x8000 | 0x10000 | feature::SWAP_TRIGGERS);
    }

    #[test]
    fn patches_have_the_slot_json_field_names() {
        // The patch is merged into the Slot JSON, so every key must exist there.
        let slot = serde_json::to_value(slot0()).unwrap();
        let mut outs = slot0().map.outputs;
        outs[0] = Output::Disabled;
        let patches = [
            buttons_patch(&outs, &bindings(&default_slot(0))),
            sticks_patch(StickRanges { left_start: 1, left_end: 2, right_start: 3, right_end: 4 }),
            triggers_patch(StickRanges { left_start: 1, left_end: 2, right_start: 3, right_end: 4 }),
            special_patch(9),
            rumble_patch(5, 0),
            motion_patch(MotionSettings {
                on: true,
                target: MotionTarget::RightStick,
                method: MotionMethod::Hold,
                button: Output::Rt,
                sensitivity: 4,
                dead_zone: 20,
            }),
            name_patch("x"),
            lighting_patch(&Lighting::of(&default_slot(0))),
        ];
        for p in patches {
            for (rec, fields) in p.as_object().unwrap() {
                assert!(slot.get(rec).is_some(), "no record {rec}");
                if let Some(f) = fields.as_object() {
                    for k in f.keys() {
                        assert!(slot[rec].get(k).is_some(), "no field {rec}.{k}");
                    }
                }
            }
        }
    }

    #[test]
    fn applied_patch_deserialises_back_into_a_slot() {
        // Merge by hand as the daemon would and check the typed result.
        let mut v = serde_json::to_value(slot0()).unwrap();
        let p = rumble_patch(5, 1);
        v["rumble"]["left"] = p["rumble"]["left"].clone();
        v["rumble"]["right"] = p["rumble"]["right"].clone();
        let s: Slot = serde_json::from_value(v).unwrap();
        assert_eq!(eightbitdo_proto::profile::Rumble::value_to_level(s.rumble.left), 5);
        assert_eq!(eightbitdo_proto::profile::Rumble::value_to_level(s.rumble.right), 1);
    }

    #[test]
    fn motion_off_writes_the_not_enabled_marker() {
        let m = MotionSettings {
            on: false,
            target: MotionTarget::Off,
            method: MotionMethod::None,
            button: Output::Disabled,
            sensitivity: 10,
            dead_zone: 40,
        };
        assert_eq!(motion_patch(m)["motion"]["marker"], NOT_ENABLE_FLAG);
        assert_eq!(motion_patch(MotionSettings { on: true, ..m })["motion"]["marker"], ENABLE_FLAG);
    }

    #[test]
    fn range_check_rejects_inverted_ranges_only() {
        assert!(check_ranges("x", 10, 10).is_ok());
        assert!(check_ranges("x", 11, 10).is_err());
    }

    #[test]
    fn copy_drops_macro_bindings_but_keeps_the_rest() {
        let mut s = slot0();
        s.macros.total_cnt = 2;
        s.macros.records[0].max_steps = 5;
        s.macros.records[0].key_map = Output::P1;
        let c = copy_without_macros(&s);
        assert_eq!(c.macros.total_cnt, 0);
        assert!(used_macros(&c).is_empty());
        assert_eq!(c.map, s.map);
        assert_eq!(c.name, s.name);
    }

    /// Why: a macro whose saving broke off in Apply is still chosen on the page. Trying again must not
    /// take a second place, or find none.
    #[test]
    fn new_macros_go_to_free_places_or_where_they_broke_off() {
        let mut m = default_slot(0).macros;
        let used = MacroRecord { max_steps: 5, ..MacroRecord::UNUSED };
        m.records[1] = used;
        assert_eq!(places(&m, &["a", "b"]), Some(vec![0, 2]));
        m.records[2] = MacroRecord { name: Name::new("b").unwrap(), ..used }.hidden();
        assert_eq!(places(&m, &["a", "b"]), Some(vec![0, 2]));
        assert_eq!(places(&m, &["a", "c"]), Some(vec![0, 3]));
        assert_eq!(places(&m, &["b", "a", "c", "d"]), None);
    }

    #[test]
    fn an_empty_slot_and_no_profile_have_one_name_each() {
        // The lists, dialogs and the status bar must agree, or one thing reads as three.
        assert_eq!(slot_title(2, None, false), "Profile 3 (empty)");
        assert_eq!(NO_PROFILE, "Factory default");
    }

    #[test]
    fn paddles_are_named_alike_in_the_list_the_values_and_the_picture() {
        // The back picture is lettered P1/P2, so the list and the dropdowns must say P1/P2 too.
        for (b, o, name) in [(Button::P1, Output::P1, "P1"), (Button::P2, Output::P2, "P2")] {
            assert!(button_short(b).starts_with(name), "{}", button_short(b));
            assert_eq!(button_short(b), output_label(o));
        }
    }

    #[test]
    fn labels_fit_a_dropdown_beside_its_title() {
        // At 1200x800 a row has room for about 20 characters of value next to its title; longer
        // ones ellipsized ("Left stick clic...") or wrapped the title.
        for o in OUTPUT_CHOICES {
            assert!(output_label(*o).chars().count() <= 20, "{}", output_label(*o));
        }
        for b in Button::ALL {
            assert!(button_short(b).chars().count() <= 20, "{}", button_short(b));
        }
    }

    #[test]
    fn slot_titles() {
        assert_eq!(slot_title(0, Some("GTA"), true), "Profile 1: GTA");
        assert_eq!(slot_title(1, None, false), "Profile 2 (empty)");
        assert_eq!(slot_title(2, Some(""), true), "Profile 3");
        assert_eq!(slot_title(0, Some("Profile 1"), true), "Profile 1", "no \"Profile 1: Profile 1\"");
        // A copy in another slot brings the default name along.
        assert_eq!(slot_title(1, Some("Profile 1"), true), "Profile 2");
        assert_eq!(slot_name(1, Some("Profile 1")), "Profile 2");
        assert_eq!(slot_title(1, Some("Profile 10"), true), "Profile 2: Profile 10", "that is a name");
    }

    /// The dot says "this is not what the controller ships with": a slider one step off the factory
    /// value is marked, one resting on it (even if the float is a hair off) is not, and putting the
    /// factory value back clears the mark.
    #[test]
    fn slider_is_marked_only_when_it_differs_from_the_factory_value() {
        let f = default_slot(0);
        for v in [f.sticks.left_start, f.sticks.left_end, f.triggers.lt_end, f.motion.sensitivity, f.motion.dead_zone] {
            assert!(!scale_differs(f64::from(v), v), "at factory");
            assert!(!scale_differs(f64::from(v) + 0.3, v), "a hair off is still the factory value");
            assert!(scale_differs(f64::from(v) - 1.0, v), "one step off");
        }
        assert!(scale_differs(f64::from(f.sticks.left_start) + 5.0, f.sticks.left_start));
    }

    /// Reset writes these values into the widgets, so every one must be reachable there: inside the
    /// slider range and not rounded to something else.
    #[test]
    fn factory_values_fit_the_sliders_they_reset() {
        let f = default_slot(0);
        assert!((17..=128).contains(&f.sticks.left_start) && f.sticks.left_start < f.sticks.left_end);
        assert_eq!((f.triggers.lt_start, f.triggers.lt_end), (0, 255));
        assert_eq!(factory_level(f.rumble.left), 5, "full strength at the factory");
        assert_eq!(factory_level(f.rumble.right), 5);
        assert!((1..=10).contains(&f.motion.sensitivity) && f.motion.dead_zone <= 100);
        assert!(!f.motion.marker.is_enabled(), "motion control is off at the factory");
        assert!(METHOD_CHOICES.iter().any(|c| c.0 == f.motion.method), "the factory method is selectable");
        assert_eq!(f.special.features, 0, "no inversion or swap at the factory");
    }

    #[test]
    fn default_slot_is_a_complete_valid_profile_named_after_the_slot() {
        let s = default_slot(1);
        assert!(s.marker.is_enabled() && s.map.marker.is_enabled() && s.sticks.marker.is_enabled());
        assert_eq!(s.name.text().as_deref(), Some("Profile 2"));
        assert_eq!(s.map.get(Button::A), Output::A);
        assert_eq!(s.sticks.left_end, 128);
        assert_eq!(s.triggers.lt_end, 255);
        assert!(!s.motion.enabled());
        assert!(used_macros(&s).is_empty());
        // survives the JSON the daemon receives
        let back: Slot = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn merge_patch_follows_rfc_7386() {
        let mut v = json!({"a": {"b": 1, "c": [1, 2]}, "d": 4});
        merge_patch(&mut v, &json!({"a": {"b": 9, "c": [3]}, "d": null, "e": 5}));
        assert_eq!(v, json!({"a": {"b": 9, "c": [3]}, "e": 5}));
        // patching a default slot then re-reading it as a Slot
        let mut s = serde_json::to_value(default_slot(0)).unwrap();
        merge_patch(&mut s, &rumble_patch(2, 3));
        let s: Slot = serde_json::from_value(s).unwrap();
        assert_eq!(eightbitdo_proto::profile::Rumble::value_to_level(s.rumble.left), 2);
    }

    /// Why: a page sends all of its fields; the ones that were not edited must be those of the
    /// controller, or saving undoes what the command line changed meanwhile.
    #[test]
    fn edits_move_onto_a_profile_changed_elsewhere() {
        let base = slot0();
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        mine.rumble.left = 0.0;
        theirs.rumble.left = 0.25;
        theirs.rumble.right = 0.5;
        mine.map.outputs[0] = Output::P1;
        theirs.map.outputs[1] = Output::P1;
        mine.special.features = base.special.features ^ feature::SWAP_STICKS;
        theirs.special.features = base.special.features ^ feature::INVERT_LEFT_X;
        let v = |s: &Slot| serde_json::to_value(s).unwrap();
        let mut merged = v(&theirs);
        merge_edits(&v(&base), &v(&mine), &mut merged);
        let mut want = theirs;
        want.rumble.left = 0.0;
        want.map.outputs[0] = Output::P1;
        want.special.features ^= feature::SWAP_STICKS;
        assert_eq!(serde_json::from_value::<Slot>(merged).unwrap(), want);
    }

    /// A profile with "Jump" (macro 0) on P1 and "Run" (macro 1) without a start button.
    fn with_macros() -> Slot {
        let mut s = default_slot(0);
        for (i, name, key) in [(0, "Jump", Output::P1), (1, "Run", Output::Disabled)] {
            let r = &mut s.macros.records[i];
            (r.name, r.max_steps, r.key_map) = (Name::new(name).unwrap(), 3, key);
        }
        s.macros.total_cnt = 2;
        s
    }

    /// Why: a button that starts two macros plays only one of them, and a macro has room for one
    /// button. The macro that loses its button must stay, with its steps.
    #[test]
    fn a_button_starts_one_macro_and_a_macro_has_one_button() {
        let mut m = bindings(&with_macros());
        bind_macro(&mut m, Button::X, Some(0));
        assert_eq!((macro_on(&m, Button::X), macro_on(&m, Button::P1)), (Some(0), None), "moved");
        bind_macro(&mut m, Button::X, Some(1));
        assert_eq!(macro_on(&m, Button::X), Some(1), "replaced");
        bind_macro(&mut m, Button::X, None);
        assert_eq!(macro_on(&m, Button::X), None, "taken off");
        assert_eq!(m.used().len(), 2, "both macros are kept");
        assert_eq!(m.total_cnt, 2, "the firmware only looks at this many records");
        // A profile of an earlier version, with the first macro deleted: any Apply here repairs it.
        let mut old = with_macros();
        (old.macros.records[0].max_steps, old.macros.total_cnt) = (0, 1);
        assert_eq!(bindings(&old).total_cnt, 2);
        // Two macros without a button are not in each other's way.
        assert!(Button::ALL.iter().all(|b| macro_on(&m, *b).is_none()));
    }

    /// Why: Apply sends all start buttons. The ones changed by somebody else must survive it, and a
    /// macro deleted there must not leave its new button dead.
    #[test]
    fn a_moved_macro_moves_onto_a_profile_changed_elsewhere() {
        let v = |s: &Slot| serde_json::to_value(s).unwrap();
        let base = with_macros();
        let mut mine = base.clone();
        bind_macro(&mut mine.macros, Button::X, Some(0));
        let mut theirs = base.clone();
        bind_macro(&mut theirs.macros, Button::Y, Some(1));
        let mut merged = v(&theirs);
        merge_edits(&v(&base), &v(&mine), &mut merged);
        let m = bindings(&serde_json::from_value(merged).unwrap());
        assert_eq!((macro_on(&m, Button::X), macro_on(&m, Button::Y)), (Some(0), Some(1)));

        let mut theirs = base.clone();
        theirs.macros.records[0] = default_slot(0).macros.records[0];
        let mut merged = v(&theirs);
        merge_edits(&v(&base), &v(&mine), &mut merged);
        let m = bindings(&serde_json::from_value(merged).unwrap());
        assert_eq!(m.records[0].key_map, Output::Disabled);
    }

    /// Why: a button that starts two macros plays only one. The choice made here must win, whatever
    /// the order of the macros, but a macro deleted elsewhere must not take the button from another.
    #[test]
    fn a_button_given_to_another_macro_elsewhere_still_starts_one() {
        let v = |s: &Slot| serde_json::to_value(s).unwrap();
        let base = with_macros();
        let merge = |mine: usize, theirs: &Slot| {
            let mut m = base.clone();
            bind_macro(&mut m.macros, Button::X, Some(mine));
            let mut merged = v(theirs);
            merge_edits(&v(&base), &v(&m), &mut merged);
            let mut merged: Slot = serde_json::from_value(merged).unwrap();
            keep_chosen_buttons(&base.macros, &m.macros, &theirs.macros, &mut merged.macros);
            let m = bindings(&merged);
            (m.records[0].key_map, m.records[1].key_map)
        };
        for (mine, want) in [(0, (Output::X, Output::Disabled)), (1, (Output::Disabled, Output::X))] {
            let mut theirs = base.clone();
            bind_macro(&mut theirs.macros, Button::X, Some(1 - mine));
            assert_eq!(merge(mine, &theirs), want);
        }
        let mut theirs = base.clone();
        theirs.macros.records[0] = default_slot(0).macros.records[0];
        bind_macro(&mut theirs.macros, Button::X, Some(1));
        assert_eq!(merge(0, &theirs), (Output::Disabled, Output::X));
        // Deleted there, it must not come back as an incomplete one either, and one whose saving broke off
        // stays that: a button on it would do nothing.
        for (left, incomplete) in [(MacroRecord::UNUSED, 0), (base.macros.records[0].hidden(), 1)] {
            let mut m = base.clone();
            bind_macro(&mut m.macros, Button::X, Some(0));
            let mut theirs = base.clone();
            theirs.macros.records[0] = left;
            let mut merged = v(&theirs);
            merge_edits(&v(&base), &v(&m), &mut merged);
            let mut merged: Slot = serde_json::from_value(merged).unwrap();
            keep_chosen_buttons(&base.macros, &m.macros, &theirs.macros, &mut merged.macros);
            let m = bindings(&merged);
            assert_eq!((m.records[0], m.incomplete().len()), (left, incomplete));
        }
    }

    /// Why: a start button saved in the macro editor is the user's last word. Older unsaved choices on
    /// the Buttons page took it away again, without a message.
    #[test]
    fn a_start_button_saved_in_the_editor_beats_older_unsaved_ones() {
        let base = with_macros().macros;
        let mut mine = base;
        bind_macro(&mut mine, Button::X, Some(0));
        // The other macro got X in the editor.
        let (mut m, mut now) = (mine, base);
        now.records[1].key_map = Output::X;
        assert_eq!(keep_saved_button(&base, &mut m, &now, 1), Some(0));
        assert_eq!(m, base);
        // The same macro got another button there.
        let (mut m, mut now) = (mine, base);
        now.records[0].key_map = Output::P3;
        assert_eq!(keep_saved_button(&base, &mut m, &now, 0), None);
        assert_eq!(m, base);
        // Only its steps were edited: the unsaved choice still counts.
        let mut m = mine;
        assert_eq!(keep_saved_button(&base, &mut m, &base, 0), None);
        assert_eq!(m, mine);
    }

    /// Why: both sliders stop at each other, or Apply could only complain afterwards.
    #[test]
    fn dead_zone_and_outer_limit_stop_at_each_other() {
        assert_eq!(clamp_dead_zone(80.0, 60.0), 60.0);
        assert_eq!(clamp_dead_zone(20.0, 60.0), 20.0);
        assert_eq!(clamp_outer_limit(10.0, 30.0), 30.0);
        assert_eq!(clamp_outer_limit(90.0, 30.0), 90.0);
        // Equal is valid (check_ranges accepts it).
        assert!(check_ranges("x", clamp_dead_zone(60.0, 60.0) as u8, 60).is_ok());
    }

    /// Why: an empty or too long name used to close the dialog on Upload and lose the chosen file.
    #[test]
    fn macro_name_is_checked_before_upload() {
        assert!(macro_name_error("Combo").is_none());
        assert!(macro_name_error("  ").is_some());
        assert!(macro_name_error(&"x".repeat(17)).is_some());
        assert!(macro_name_error(&"x".repeat(16)).is_none());
    }

    /// What the page loads is what it writes back: a profile's colours survive a load and save
    /// unchanged, so applying another page's edit never recolours the lights.
    #[test]
    fn lighting_round_trips_through_the_patch() {
        let mut slot = default_slot(0);
        slot.single.colours[5] = eightbitdo_proto::profile::Colour::from_rgb(1, 2, 3);
        slot.hotwheel.speed = 4;
        let l = Lighting::of(&slot);
        let p = lighting_patch(&l);
        assert_eq!(p["single"]["colours"][5], 0x010203);
        assert_eq!(p["hotwheel"]["speed"], 4);
        assert_eq!(p["dynamic"]["background"], slot.dynamic.background.0);
        let mut fast = l;
        fast.speed = 99;
        assert_eq!(lighting_patch(&fast)["hotwheel"]["speed"], 15, "speed stays in the firmware's range");
    }

    /// The slider shows 1 to 15; a stored value outside must not count as an edit.
    #[test]
    fn an_odd_stored_speed_is_no_edit() {
        let mut s = default_slot(0);
        s.hotwheel.speed = 0;
        assert_eq!(lighting_change(&s, &Lighting::of(&s)), None);
        assert_eq!(Lighting::of(&s).speed, 1);
    }

    #[test]
    fn an_effect_change_alone_writes_no_profile() {
        let slot = default_slot(1);
        let mut l = Lighting::of(&slot);
        assert_eq!(lighting_change(&slot, &l), None);
        l.speed = 1;
        assert!(lighting_change(&slot, &l).is_some());
    }

    #[test]
    fn black_lights_do_not_hide_the_next_colour() {
        let black = Lighting::of(&default_slot(0)).scaled(0, 255);
        assert_eq!(brightness_shown(&black), 255);
        assert_eq!(brightness_shown(&black.scaled(255, 255)), 255);
        assert_eq!(brightness_shown(&Lighting::of(&default_slot(0))), 0xCC);
    }

    /// The page shows full-brightness colours plus a brightness and writes them back combined: a
    /// load and save without changes must give the exact same colours, or every Apply would drift.
    #[test]
    fn brightness_split_round_trips_exactly() {
        let mut l = Lighting::of(&default_slot(0));
        l.single[3] = (1, 2, 3);
        l.single[4] = (0, 0, 0);
        for v in [1u8, 2, 50, 126, 204, 255] {
            let dim = l.scaled(v, 255);
            let b = dim.brightness();
            assert_eq!(dim.scaled(255, b).scaled(b, 255), dim, "brightness {v}");
        }
        assert_eq!(Lighting::of(&default_slot(0)).brightness(), 0xCC, "factory colours top out at 80 %");
    }

    /// Why: the user types the value that the controller has to get, not one near it, and no light that
    /// was not touched may change.
    #[test]
    fn a_typed_colour_is_sent_exactly_and_leaves_the_other_lights() {
        let mut wheels = Lighting::of(&default_slot(0));
        wheels.dynamic = ((255, 165, 0), (139, 0, 255));
        wheels.hotwheel = ((255, 255, 255), (0, 0, 0));
        for (i, c) in wheels.single.iter_mut().enumerate() {
            *c = (255, (i * 11) as u8, 255 - i as u8);
        }
        for v in 1..=255u8 {
            let light = wheels.scaled(v, 255);
            for x in 0..=255u8 {
                let c = (x, x / 3, x.saturating_sub(1));
                let (mut on, now) = wheels.room_for(v, c).unwrap_or((wheels, v));
                assert_eq!(now, v.max(x), "the slider only goes up, and only as far as needed");
                assert_eq!(on.scaled(now, 255), light, "{c:?} at {v}: the others");
                on.single[5] = typed_on_wheel(c, now);
                assert_eq!(on.scaled(now, 255).single[5], c, "at {v}");
                assert_eq!(dimmed(on.single[5], now), c, "the field shows what is sent");
            }
        }
    }

    /// The wheels hold full-brightness colours, the factory colours are at 80 %: compared as they
    /// are, an untouched profile was marked as changed and the reset made it darker.
    #[test]
    fn factory_colours_on_the_wheel_are_not_marked_and_reset_to_themselves() {
        let f = Lighting::of(&default_slot(0));
        let fv = f.brightness();
        let raw = f.dynamic.0;
        let on = factory_on_wheel(raw, fv, fv);
        assert_eq!(on, f.scaled(255, fv).dynamic.0, "as the page shows it");
        assert!(!wheel_differs(on, factory_on_wheel(raw, fv, fv), fv));
        let back = Lighting { dynamic: (on, on), ..f }.scaled(fv, 255);
        assert_eq!(back.dynamic.0, raw, "written back as the factory colour");
        // A brighter light elsewhere in the profile raises the slider; this colour did not change.
        assert_eq!(factory_on_wheel(raw, 255, fv), raw);
        assert!(wheel_differs((255, 0, 0), on, fv));
    }
}
