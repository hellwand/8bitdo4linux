//! Macro steps as the editor shows them, and recording them from the live input. No GTK.
//!
//! A step holds a set of buttons, both triggers and both stick positions for a time. The codes are
//! the ones of the profile's output masks, for the triggers too (see [`MacroStep::trigger`]).

use crate::client::InputSample;
use crate::model;
use eightbitdo_proto::macros::{MAX_STEPS, MacroStep};
use eightbitdo_proto::profile::{Output, is_endless};

/// Both axes of a stick in the middle.
pub const CENTRE: u16 = 0x7F7F;

/// The buttons a step can hold down, in the order of the editor, with the name the daemon's live
/// input uses.
pub const KEYS: [(Output, &str); 14] = [
    (Output::A, "A"),
    (Output::B, "B"),
    (Output::X, "X"),
    (Output::Y, "Y"),
    (Output::Lb, "LB"),
    (Output::Rb, "RB"),
    (Output::L3, "L3"),
    (Output::R3, "R3"),
    (Output::Select, "Select"),
    (Output::Start, "Start"),
    (Output::Up, "Up"),
    (Output::Down, "Down"),
    (Output::Left, "Left"),
    (Output::Right, "Right"),
];

/// Stick positions the editor offers (X in the low byte, Y in the high byte, 0 = left and up).
pub const DIRECTIONS: [(u16, &str); 9] = [
    (CENTRE, "Centered"),
    (0x007F, "Up"),
    (0x00FF, "Up right"),
    (0x7FFF, "Right"),
    (0xFFFF, "Down right"),
    (0xFF7F, "Down"),
    (0xFF00, "Down left"),
    (0x7F00, "Left"),
    (0x0000, "Up left"),
];

/// Bit of a button in [`MacroStep::keys`].
pub fn key_bit(o: Output) -> u16 {
    (o.raw() & 0xFFFF) as u16
}

/// Key bits for the button names of a live input event; names without a macro code are left out.
pub fn keys_from_names<S: AsRef<str>>(names: &[S]) -> u16 {
    KEYS.iter().filter(|(_, n)| names.iter().any(|x| x.as_ref() == *n)).fold(0, |k, (o, _)| k | key_bit(*o))
}

pub fn idle_step(ms: u16) -> MacroStep {
    MacroStep { ms, keys: 0, trigger: 0, left_joy: CENTRE, right_joy: CENTRE }
}

/// Whether the controller presses LT and RT in this step.
pub fn triggers(s: &MacroStep) -> (bool, bool) {
    (s.keys & key_bit(Output::Lt) != 0, s.keys & key_bit(Output::Rt) != 0 || s.trigger >> 8 != 0)
}

/// Sets both as key bits: the analog field cannot press LT.
pub fn set_triggers(s: &mut MacroStep, lt: bool, rt: bool) {
    let bit = |on: bool, o: Output| if on { key_bit(o) } else { 0 };
    s.trigger = 0;
    s.keys = s.keys & !(key_bit(Output::Lt) | key_bit(Output::Rt)) | bit(lt, Output::Lt) | bit(rt, Output::Rt);
}

/// Position in [`DIRECTIONS`], or `None` for one in between (recorded by the vendor app).
pub fn direction_index(joy: u16) -> Option<usize> {
    DIRECTIONS.iter().position(|(d, _)| *d == joy)
}

/// What a step does: "A + LB, left stick up", or "Pause".
pub fn describe(s: &MacroStep) -> String {
    let mut held: Vec<&str> = KEYS.iter().filter(|(o, _)| s.keys & key_bit(*o) != 0).map(|(_, n)| *n).collect();
    let (lt, rt) = triggers(s);
    held.extend([(lt, "LT"), (rt, "RT")].iter().filter(|(v, _)| *v).map(|(_, n)| *n));
    let mut parts = Vec::new();
    if !held.is_empty() {
        parts.push(held.join(" + "));
    }
    for (joy, name) in [(s.left_joy, "left stick"), (s.right_joy, "right stick")] {
        if joy != CENTRE {
            let dir = direction_index(joy).map_or("moved".to_owned(), |i| DIRECTIONS[i].1.to_lowercase());
            parts.push(format!("{name} {dir}"));
        }
    }
    if parts.is_empty() {
        return "Pause".into();
    }
    let text = parts.join(", ");
    text[..1].to_uppercase() + &text[1..]
}

/// "1.25 s", for the length of a macro.
pub fn duration_text(steps: &[MacroStep]) -> String {
    let ms: u32 = steps.iter().map(|s| u32::from(s.ms)).sum();
    format!("{:.2} s", f64::from(ms) / 1000.0)
}

/// How often a macro plays per press.
pub fn repeats_text(cycles: u32) -> String {
    if is_endless(cycles) { "repeats without end".to_owned() } else { format!("repeats {cycles}\u{d7}") }
}

/// Other macros of the profile that the same button starts, by name. Any number of macros can be
/// without a start button (`Disabled`).
pub fn trigger_taken(slot: &eightbitdo_proto::profile::Slot, trigger: Output, own: Option<usize>) -> Option<String> {
    model::used_macros(slot)
        .into_iter()
        .find(|(i, r)| Some(*i) != own && r.key_map == trigger && trigger != Output::Disabled)
        .map(|(i, r)| model::macro_title(i, r))
}

/// Turns live samples into steps. Sticks count as pushed fully in one of eight directions beyond
/// half way, triggers as pressed beyond half way: every small change of an analog value would
/// otherwise be a step, and 200 of them are gone in seconds.
#[derive(Debug, Default)]
pub struct Recorder {
    steps: Vec<MacroStep>,
    /// What is held now, since when.
    now: Option<(MacroStep, u64)>,
}

fn direction([x, y]: [f64; 2]) -> u16 {
    if x.hypot(y) < 0.5 {
        return CENTRE;
    }
    // Eighths of a turn, clockwise from up; screen coordinates, y grows downwards.
    let i = (x.atan2(-y) / std::f64::consts::FRAC_PI_4).round().rem_euclid(8.0) as usize;
    DIRECTIONS[1 + i].0
}

impl Recorder {
    /// Adds a sample; false once the macro is full.
    pub fn feed(&mut self, s: &InputSample) -> bool {
        let mut held = idle_step(0);
        held.keys = s.keys;
        set_triggers(&mut held, s.lt > 0.5, s.rt > 0.5);
        (held.left_joy, held.right_joy) = (direction(s.left), direction(s.right));
        match self.now {
            // The recording starts with the first press.
            None if held == idle_step(0) => {}
            None => self.now = Some((held, s.ms)),
            Some((before, _)) if before == held => {}
            Some((before, since)) => {
                self.push(before, s.ms.saturating_sub(since));
                self.now = Some((held, s.ms));
            }
        }
        self.steps.len() < MAX_STEPS
    }

    fn push(&mut self, held: MacroStep, mut ms: u64) {
        while ms > 0 && self.steps.len() < MAX_STEPS {
            let part = ms.min(u64::from(u16::MAX));
            self.steps.push(MacroStep { ms: part as u16, ..held });
            ms -= part;
        }
    }

    /// The steps that are over.
    pub fn steps(&self) -> &[MacroStep] {
        &self.steps
    }

    /// What is held now, the step still running; `None` until the first press.
    pub fn held(&self) -> Option<MacroStep> {
        self.now.map(|(s, _)| s)
    }

    /// The recorded steps. Something still held gets a short step; a pause at the end is dropped.
    pub fn finish(mut self) -> Vec<MacroStep> {
        if let Some((held, _)) = self.now.take()
            && held != idle_step(0)
        {
            self.push(held, 100);
        }
        self.steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(ms: u64, names: &[&str], left: [f64; 2], rt: f64) -> InputSample {
        InputSample {
            left,
            right: [0.0, 0.0],
            lt: 0.0,
            rt,
            keys: keys_from_names(names),
            home: false,
            extra: [false; 4],
            ms,
        }
    }

    /// Why: measured on the controller; a wrong code presses another button in the game.
    #[test]
    fn names_from_the_pad_become_the_codes_of_the_same_buttons() {
        assert_eq!(keys_from_names(&["A"]), 0x2000);
        assert_eq!(keys_from_names(&["X", "Up"]), 0x10 | 0x200);
        assert_eq!(keys_from_names(&["Home"]), 0, "not available in macros");
        for (o, n) in KEYS {
            assert!(model::output_label(o).to_lowercase().contains(&n.to_lowercase()), "{n}");
        }
    }

    #[test]
    fn recording_keeps_the_times_and_drops_the_pauses_around_it() {
        let mut r = Recorder::default();
        let c = [0.0, 0.0];
        for s in [
            sample(1000, &[], c, 0.0),
            sample(3000, &["A"], c, 0.0),
            sample(3080, &["A"], [0.1, 0.0], 0.0), // drift, no step
            sample(3120, &[], c, 0.0),
            sample(3170, &["B"], c, 0.9),
            sample(3200, &[], c, 0.0),
        ] {
            assert!(r.feed(&s));
        }
        let steps = r.finish();
        let got: Vec<_> = steps.iter().map(|s| (s.ms, describe(s))).collect();
        assert_eq!(got, [(120, "A".into()), (50, "Pause".into()), (30, "B + RT".to_owned())]);
    }

    /// Why: the editor shows the steps while they are recorded. What the user saw must be what the
    /// macro then holds, also with a press too short to count and one too long for a single step.
    #[test]
    fn the_steps_shown_while_recording_are_the_recorded_ones() {
        let c = [0.0, 0.0];
        let samples = [
            sample(500, &[], c, 0.0),
            sample(1000, &["A"], c, 0.0),
            sample(1040, &["A", "B"], c, 0.0),
            sample(1100, &["B"], [1.0, 0.0], 0.0),
            sample(1100, &["X"], c, 0.0), // B lasted no time
            sample(1130, &[], c, 0.0),
            sample(1200, &["Y"], c, 0.0),
            sample(71_200, &[], c, 0.0),
            sample(71_300, &["Up"], c, 0.9),
        ];
        let mut r = Recorder::default();
        let mut shown = Vec::new();
        for s in &samples {
            assert!(r.feed(s));
            assert_eq!(r.steps()[..shown.len()], shown, "a step that is over never changes");
            shown = r.steps().to_vec();
            assert_eq!(r.held().is_some(), s.ms >= 1000, "nothing runs before the first press");
        }
        shown.push(MacroStep { ms: 100, ..r.held().unwrap() });
        let end = r.finish();
        assert_eq!(shown, end);
        let got: Vec<_> = end.iter().map(|s| (s.ms, describe(s))).collect();
        let want = [
            (40, "A"),
            (60, "A + B"),
            (30, "X"),
            (70, "Pause"),
            (65_535, "Y"),
            (4465, "Y"),
            (100, "Pause"),
            (100, "Up + RT"),
        ];
        assert_eq!(got, want.map(|(ms, t)| (ms, t.to_owned())));
    }

    #[test]
    fn sticks_are_recorded_in_eight_directions() {
        for ((x, y), want) in [
            ((0.0, -1.0), "Up"),
            ((0.7, -0.7), "Up right"),
            ((1.0, 0.1), "Right"),
            ((0.0, 1.0), "Down"),
            ((-1.0, 0.0), "Left"),
            ((-0.6, -0.6), "Up left"),
            ((0.2, 0.2), "Centered"),
        ] {
            let i = direction_index(direction([x, y])).unwrap();
            assert_eq!(DIRECTIONS[i].1, want, "{x} {y}");
        }
    }

    #[test]
    fn a_recording_ends_when_the_macro_is_full_and_splits_long_holds() {
        let mut r = Recorder::default();
        let names: [&[&str]; 2] = [&["A"], &[]];
        let mut ms = 0;
        while r.feed(&sample(ms, names[(ms / 10 % 2) as usize], [0.0, 0.0], 0.0)) {
            ms += 10;
            assert!(ms < 10_000);
        }
        assert_eq!(r.finish().len(), MAX_STEPS);

        let mut r = Recorder::default();
        r.feed(&sample(0, &["A"], [0.0, 0.0], 0.0));
        r.feed(&sample(70_000, &[], [0.0, 0.0], 0.0));
        assert_eq!(r.finish().iter().map(|s| u32::from(s.ms)).collect::<Vec<_>>(), [65535, 4465]);
    }

    /// Why: "repeats 4294967295x" is what the number of the vendor app would read as.
    #[test]
    fn a_macro_without_end_is_called_so() {
        assert_eq!([1, 255].map(repeats_text), ["repeats 1\u{d7}", "repeats 255\u{d7}"]);
        assert_eq!([0, 256, u32::MAX].map(repeats_text), ["repeats without end"; 3]);
    }

    #[test]
    fn a_step_is_described_by_what_it_holds() {
        let mut s = idle_step(100);
        assert_eq!(describe(&s), "Pause");
        s.left_joy = 0x7F00;
        assert_eq!(describe(&s), "Left stick left");
        s.left_joy = 0x5533;
        s.keys = key_bit(Output::Lt); // as stored outside X-input
        assert_eq!(describe(&s), "LT, left stick moved");
        assert_eq!(triggers(&s), (true, false));
        // Measured: the high byte of the analog field presses RT, the low byte nothing.
        assert_eq!(triggers(&MacroStep { trigger: 0xFF00, ..idle_step(1) }), (false, true));
        assert_eq!(triggers(&MacroStep { trigger: 0x00FF, ..idle_step(1) }), (false, false));
        set_triggers(&mut s, true, true);
        assert_eq!((s.keys, s.trigger), (0xC000, 0));
    }
}
