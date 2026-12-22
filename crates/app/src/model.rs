//! Labels, value conversions and settings patches of the editing pages. GTK-free.

use eightbitdo_proto::profile::{
    BUTTON_COUNT, Button, ENABLE_FLAG, GamepadMode, LedEffect, MotionMethod, MotionTarget, NOT_ENABLE_FLAG, Output,
    Slot, feature,
};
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
        Button::L3 => "Left stick click (L3)",
        Button::R3 => "Right stick click (R3)",
        Button::Select => "Select / View",
        Button::Start => "Start / Menu",
        Button::Share => "Share",
        Button::Home => "Home",
        Button::Up => "D-pad up",
        Button::Down => "D-pad down",
        Button::Left => "D-pad left",
        Button::Right => "D-pad right",
        Button::P1 => "Right back paddle (P1)",
        Button::P2 => "Left back paddle (P2)",
        Button::P3 => "Extra button L4 (P3)",
        Button::P4 => "Extra button R4 (P4)",
    }
}

/// What a button can be set to, in the order of the combo box. Outputs of unknown firmware
/// behaviour (Swap, Bluetooth connect) are not offered; they still display if already set.
pub const OUTPUT_CHOICES: &[(Output, &str)] = &[
    (Output::A, "A"),
    (Output::B, "B"),
    (Output::X, "X"),
    (Output::Y, "Y"),
    (Output::Lb, "Left bumper (LB)"),
    (Output::Rb, "Right bumper (RB)"),
    (Output::Lt, "Left trigger (LT)"),
    (Output::Rt, "Right trigger (RT)"),
    (Output::L3, "Left stick click (L3)"),
    (Output::R3, "Right stick click (R3)"),
    (Output::Select, "Select / View"),
    (Output::Start, "Start / Menu"),
    (Output::Share, "Share"),
    (Output::Home, "Home"),
    (Output::Up, "D-pad up"),
    (Output::Down, "D-pad down"),
    (Output::Left, "D-pad left"),
    (Output::Right, "D-pad right"),
    (Output::P1, "Back paddle P1"),
    (Output::P2, "Back paddle P2"),
    (Output::P3, "Extra button P3"),
    (Output::P4, "Extra button P4"),
    (Output::Screenshot, "Screenshot"),
    (Output::TurboSingle, "Turbo (single)"),
    (Output::TurboAuto, "Turbo (auto-repeat)"),
    (Output::LeftStickUp, "Left stick up"),
    (Output::LeftStickDown, "Left stick down"),
    (Output::LeftStickLeft, "Left stick left"),
    (Output::LeftStickRight, "Left stick right"),
    (Output::RightStickUp, "Right stick up"),
    (Output::RightStickDown, "Right stick down"),
    (Output::RightStickLeft, "Right stick left"),
    (Output::RightStickRight, "Right stick right"),
    (Output::Disabled, "Nothing (disabled)"),
];

/// Buttons that may start a macro or enable motion control (the vendor app's list).
pub const TRIGGER_CHOICES: &[(Output, &str)] = &[
    (Output::A, "A"),
    (Output::B, "B"),
    (Output::X, "X"),
    (Output::Y, "Y"),
    (Output::Up, "D-pad up"),
    (Output::Down, "D-pad down"),
    (Output::Left, "D-pad left"),
    (Output::Right, "D-pad right"),
    (Output::P1, "Back paddle P1"),
    (Output::P2, "Back paddle P2"),
    (Output::P3, "Extra button P3"),
    (Output::P4, "Extra button P4"),
    (Output::Lb, "Left bumper (LB)"),
    (Output::Lt, "Left trigger (LT)"),
    (Output::L3, "Left stick click (L3)"),
    (Output::Rb, "Right bumper (RB)"),
    (Output::Rt, "Right trigger (RT)"),
    (Output::R3, "Right stick click (R3)"),
    (Output::Select, "Select / View"),
    (Output::Start, "Start / Menu"),
];

/// Label of any output, including values without a name.
pub fn output_label(o: Output) -> String {
    for (c, l) in OUTPUT_CHOICES {
        if *c == o {
            return (*l).to_owned();
        }
    }
    match o {
        Output::Swap => "Swap (unverified)".into(),
        Output::BtCon => "Bluetooth connect (unverified)".into(),
        other => format!("Unknown (0x{:X})", other.raw()),
    }
}

/// Factory mapping of an input. The vendor app's reset table maps the four face buttons crosswise
/// (A -> output B ...), the rest to themselves. [?] unverified on hardware, see the proto docs.
pub fn default_output(b: Button) -> Output {
    match b {
        Button::A => Output::B,
        Button::B => Output::A,
        Button::X => Output::Y,
        Button::Y => Output::X,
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
        Button::P1 => Output::P1,
        Button::P2 => Output::P2,
        Button::P3 => Output::P3,
        Button::P4 => Output::P4,
    }
}

pub fn mode_label(m: GamepadMode) -> &'static str {
    match m {
        GamepadMode::Switch => "Nintendo Switch",
        GamepadMode::Android => "Android (D-input)",
        GamepadMode::Windows => "Windows (X-input)",
        GamepadMode::Other(_) => "Unknown mode",
    }
}

/// Dropdown entry of a slot: "1: GTA", "2: Empty".
pub fn slot_title(index: usize, name: Option<&str>, valid: bool) -> String {
    match (valid, name) {
        (true, Some(n)) if !n.is_empty() => format!("{}: {n}", index + 1),
        (true, _) => format!("{}: Unnamed", index + 1),
        (false, _) => format!("{}: Empty", index + 1),
    }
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
    (LedEffect::Dynamic, "Dynamic", "Colours follow the controller state."),
    (LedEffect::Hotwheel, "Fire Ring", "An animated ring of light."),
    (LedEffect::Custom, "Custom", "One colour of your choice."),
    (LedEffect::Off, "Off", "No lighting."),
];

pub const TARGET_CHOICES: &[(MotionTarget, &str)] =
    &[(MotionTarget::Off, "Off"), (MotionTarget::RightStick, "Right stick"), (MotionTarget::LeftStick, "Left stick")];

pub const METHOD_CHOICES: &[(MotionMethod, &str)] =
    &[(MotionMethod::None, "Not set"), (MotionMethod::Hold, "Hold the button"), (MotionMethod::Toggle, "Press to toggle")];

fn enabled() -> u32 {
    ENABLE_FLAG
}

pub fn outputs_patch(outputs: &[Output; BUTTON_COUNT]) -> Value {
    json!({"map": {"marker": enabled(), "outputs": outputs}})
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
    if start > end {
        Err(format!("{what}: the dead zone cannot be larger than the outer limit."))
    } else {
        Ok(())
    }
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

pub fn custom_colour_patch(rgb: (u8, u8, u8)) -> Value {
    let c = eightbitdo_proto::profile::Colour::from_rgb(rgb.0, rgb.1, rgb.2).0;
    json!({"single": {"marker": enabled(), "colours": vec![c; eightbitdo_proto::profile::LED_COUNT]}})
}

/// A copy of `src` for another slot: everything but the macro bindings (their step data lives in
/// flash blocks per slot and is not copied by `profile set`).
pub fn copy_without_macros(src: &Slot) -> Slot {
    let mut s = src.clone();
    s.macros.total_cnt = 0;
    for r in &mut s.macros.records {
        r.max_steps = 0;
        r.offset = 0;
        r.key_map = Output::Disabled;
        r.cycles_num = 0;
        r.interval_ms = 0;
    }
    s
}

/// Macros of a slot that are in use.
pub fn used_macros(s: &Slot) -> Vec<(usize, &eightbitdo_proto::profile::MacroRecord)> {
    if !s.macros.marker.is_enabled() {
        return Vec::new();
    }
    s.macros.records.iter().enumerate().filter(|(_, r)| r.max_steps > 0 && r.max_steps != 0xFFFF).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eightbitdo_proto::profile::Config;

    fn slot0() -> Slot {
        Config::from_slice(include_bytes!("../../proto/tests/fixtures/img_17_R_972.bin")).unwrap().slots[0].clone()
    }

    #[test]
    fn every_button_and_choice_has_a_label_and_the_lists_have_no_duplicates() {
        for b in Button::ALL {
            assert!(!button_label(b).is_empty());
        }
        for list in [OUTPUT_CHOICES, TRIGGER_CHOICES] {
            for (i, (o, _)) in list.iter().enumerate() {
                assert!(list[i + 1..].iter().all(|(p, _)| p != o), "duplicate {o:?}");
            }
        }
        for (o, _) in TRIGGER_CHOICES {
            assert!(OUTPUT_CHOICES.iter().any(|(p, _)| p == o), "{o:?} not mappable");
        }
    }

    #[test]
    fn unknown_outputs_still_get_a_label() {
        assert_eq!(output_label(Output::Other(0x1234_0000)), "Unknown (0x12340000)");
        assert_eq!(output_label(Output::A), "A");
    }

    #[test]
    fn default_table_is_a_permutation_of_the_inputs() {
        let mut seen: Vec<_> = Button::ALL.iter().map(|b| default_output(*b)).collect();
        seen.sort_by_key(|o| o.raw());
        seen.dedup();
        assert_eq!(seen.len(), BUTTON_COUNT);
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
            outputs_patch(&outs),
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
            custom_colour_patch((1, 2, 3)),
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

    #[test]
    fn slot_titles() {
        assert_eq!(slot_title(0, Some("GTA"), true), "1: GTA");
        assert_eq!(slot_title(1, None, false), "2: Empty");
        assert_eq!(slot_title(2, Some(""), true), "3: Unnamed");
    }
}
