//! "Try it" on the Vibration page: while LT (left motor) or RT (right motor) is held on the controller, or a
//! button here, the motors run at the level their slider shows, saved or not. Nothing is saved for that.
//!
//! The app repeats `rumble hold` while something is held; the daemon stops the motors when the
//! repeats stay away, so a crash of the app cannot leave them running. One request at a time: the next
//! one goes out when the last is answered, with what is wanted then.
//!
//! The controller multiplies every strength with the level stored in the active profile, so that is
//! taken out again (see [`strengths`]). A slider above it, or a motor saved as off, needs more: the
//! daemon then lends the controller the highest level while the motors run, and puts the saved one back.

use crate::client::{self, InputSample, InputWatch, JobMsg};
use crate::commands;
use crate::device::{Ctl, plain_row};
use crate::macro_steps;
use crate::model;
use adw::prelude::*;
use eightbitdo_proto::profile::{Button, Output, Slot, feature};
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// Spacing of the repeats; the daemon stops after 700 ms without one.
const REPEAT: Duration = Duration::from_millis(250);
/// A trigger counts as held above the first value until it falls below the second.
const PRESS: f64 = 0.25;
const RELEASE: f64 = 0.15;

/// The strength to send so that a motor runs like in a game with `level` (0..=5) saved: the
/// controller runs it at `sent * stored`, rounded down, where `stored` is the active profile's saved
/// value (1.0 without one). `None`: a level above the stored one cannot be reached.
fn strength(level: u8, stored: f32) -> Option<u8> {
    let want = 51 * level.min(5);
    (0..=u8::MAX).find(|n| (f32::from(*n) * stored) as u8 >= want)
}

/// What to send for the motors that `run`: their strengths, and whether the stored levels are too low
/// and have to be lifted for it.
fn strengths(run: [bool; 2], levels: [u8; 2], stored: [f32; 2]) -> ([u8; 2], bool) {
    let with = |stored: [f32; 2]| [0, 1].map(|i| if run[i] { strength(levels[i], stored[i]) } else { Some(0) });
    match with(stored) {
        [Some(l), Some(r)] => ([l, r], false),
        _ => (with([1.0; 2]).map(|s| s.unwrap_or(u8::MAX)), true),
    }
}

/// The value the controller multiplies with, per motor.
fn stored_strength(active: Option<&Slot>) -> [f32; 2] {
    active.filter(|s| s.rumble.marker.is_enabled()).map_or([1.0; 2], |s| [s.rumble.left, s.rumble.right])
}

/// What the live input reports while `b` is pressed: it shows the buttons after the active profile's
/// mapping. `None` if the press cannot be seen (disabled, a key the input does not have, a macro).
fn reported_as(active: Option<&Slot>, b: Button) -> Option<Output> {
    let plain = model::default_slot(0).map.get(b);
    let Some(p) = active else { return Some(plain) };
    if macro_steps::trigger_taken(p, plain, None).is_some() {
        return None;
    }
    let out = if p.map.marker.is_enabled() { p.map.get(b) } else { plain };
    let swapped = p.special.marker.is_enabled() && p.special.features & feature::SWAP_TRIGGERS != 0;
    match out {
        Output::Lt | Output::Rt => Some(if (out == Output::Lt) == swapped { Output::Rt } else { Output::Lt }),
        _ => macro_steps::KEYS.iter().any(|(o, _)| *o == out).then_some(out),
    }
}

/// LT and RT, as the live input shows them.
fn buttons(active: Option<&Slot>) -> [Option<Output>; 2] {
    [Button::Lt, Button::Rt].map(|b| reported_as(active, b))
}

/// Which motors the held buttons run. `was`: the triggers held before (LT, RT as reported).
fn motors(buttons: [Option<Output>; 2], s: &InputSample, was: &mut [bool; 2]) -> [bool; 2] {
    *was = [(s.lt, was[0]), (s.rt, was[1])].map(|(v, w)| v > if w { RELEASE } else { PRESS });
    buttons.map(|o| match o {
        Some(Output::Lt) => was[0],
        Some(Output::Rt) => was[1],
        Some(o) => s.keys & macro_steps::key_bit(o) != 0,
        None => false,
    })
}

/// What stands under a motor: how to run it, and why it may not run.
fn motor_text(button: &str, seen: bool, level: u8) -> String {
    let how = if seen {
        format!("Hold {button}, or the button here.")
    } else {
        format!("Hold the button here. {button} is changed in the active profile and cannot be used for the test.")
    };
    how + if level == 0 { " Off: this motor does not run." } else { "" }
}

/// What stands under "Both motors".
fn both_text(seen: [bool; 2]) -> &'static str {
    if seen == [true; 2] { "Hold LT and RT together, or the button here." } else { "Hold the button here." }
}

struct Row {
    row: adw::ActionRow,
    state: gtk::Label,
    /// The button of the row is held, with the mouse or a key.
    mouse: Cell<bool>,
}

pub struct VibrationTest {
    ctl: Weak<Ctl>,
    /// The level a slider shows, left and right.
    levels: Box<dyn Fn() -> [u8; 2]>,
    /// Left motor, right motor, both.
    rows: Vec<Row>,
    mapped: Cell<bool>,
    watch: RefCell<Option<InputWatch>>,
    /// Counts the subscriptions: samples of a closed one do not count.
    generation: Cell<u64>,
    sample: Cell<Option<InputSample>>,
    triggers: Cell<[bool; 2]>,
    /// The last strengths sent (see [`strengths`]), and whether the answer is still missing.
    sent: Cell<([u8; 2], bool)>,
    waiting: Cell<bool>,
    repeat: RefCell<Option<glib::SourceId>>,
    /// A request failed: no further ones until everything is released.
    failed: Cell<bool>,
}

impl VibrationTest {
    /// Adds the rows to `group`. `sliders` are the ones `levels` reads.
    pub fn build(
        ctl: &Rc<Ctl>,
        group: &adw::PreferencesGroup,
        sliders: [&gtk::Scale; 2],
        levels: impl Fn() -> [u8; 2] + 'static,
    ) {
        let texts = [
            ("Left motor", "Run the left motor"),
            ("Right motor", "Run the right motor"),
            ("Both motors", "Run both motors"),
        ];
        let t = Rc::new_cyclic(|me: &Weak<VibrationTest>| VibrationTest {
            ctl: Rc::downgrade(ctl),
            levels: Box::new(levels),
            rows: (0..3)
                .map(|i| {
                    let row = plain_row(texts[i].0, "");
                    let state = gtk::Label::builder().width_chars(8).css_classes(["accent"]).build();
                    row.add_suffix(&state);
                    row.add_suffix(&hold_button(texts[i].1, me, i));
                    group.add(&row);
                    Row { row, state, mouse: Cell::new(false) }
                })
                .collect(),
            mapped: Cell::new(false),
            watch: RefCell::new(None),
            generation: Cell::new(0),
            sample: Cell::new(None),
            triggers: Cell::new([false; 2]),
            sent: Cell::default(),
            waiting: Cell::new(false),
            repeat: RefCell::new(None),
            failed: Cell::new(false),
        });
        for (on, signal) in [(true, "map"), (false, "unmap")] {
            let w = Rc::downgrade(&t);
            group.connect_local(signal, false, move |_| {
                if let Some(t) = w.upgrade() {
                    t.mapped.set(on);
                    t.update();
                }
                None
            });
        }
        let w = Rc::downgrade(&t);
        ctl.window.connect_is_active_notify(move |_| {
            if let Some(t) = w.upgrade() {
                t.update();
            }
        });
        for s in sliders {
            let w = Rc::downgrade(&t);
            s.connect_value_changed(move |_| {
                // Later: while a page is filled its sliders pass through values nobody chose.
                let w = w.clone();
                glib::idle_add_local_once(move || {
                    if let Some(t) = w.upgrade() {
                        t.update();
                    }
                });
            });
        }
        let t1 = t.clone();
        ctl.chrome_listeners.borrow_mut().push(Box::new(move || t1.update()));
        ctl.listeners.borrow_mut().push(Box::new(move |_| t.update()));
    }

    fn active(&self) -> Option<Slot> {
        self.ctl.upgrade()?.known.active_profile()
    }

    /// The page is in front and the controller free. Another window of the app (calibration, macro
    /// editor) takes the focus from the main one, so nothing runs behind those either.
    fn in_front(&self) -> bool {
        self.mapped.get() && self.ctl.upgrade().is_some_and(|c| c.window.is_active() && c.connected.get())
    }

    /// The strengths both motors should have now.
    fn wanted(&self, active: Option<&Slot>) -> ([u8; 2], bool) {
        let mut triggers = self.triggers.get();
        let pad = self.sample.get().map_or([false; 2], |s| motors(buttons(active), &s, &mut triggers));
        self.triggers.set(triggers);
        let mouse = |i: usize| self.rows[i].mouse.get();
        let run = [pad[0] || mouse(0) || mouse(2), pad[1] || mouse(1) || mouse(2)];
        if run == [false; 2] {
            self.failed.set(false);
        }
        if self.failed.get() || !self.in_front() || self.ctl.upgrade().is_none_or(|c| c.busy.get()) {
            return ([0; 2], false);
        }
        strengths(run, (self.levels)(), stored_strength(active))
    }

    /// Brings the subscription, the texts and the motors in step with everything they depend on.
    fn update(self: &Rc<Self>) {
        let watching = self.watch.borrow().is_some();
        match (self.in_front(), watching) {
            (true, false) => self.subscribe(),
            (false, true) => self.unsubscribe(),
            _ => {}
        }
        let active = self.active();
        let want = self.wanted(active.as_ref());
        self.show(active.as_ref(), want.0);
        if want != self.sent.get() {
            self.send(want);
        }
    }

    fn show(&self, active: Option<&Slot>, want: [u8; 2]) {
        let (levels, seen) = ((self.levels)(), buttons(active).map(|b| b.is_some()));
        for (i, button) in ["LT", "RT"].into_iter().enumerate() {
            self.rows[i].row.set_subtitle(&motor_text(button, seen[i], levels[i]));
        }
        self.rows[2].row.set_subtitle(both_text(seen));
        let on = [want[0] > 0, want[1] > 0, want[0] > 0 && want[1] > 0];
        for (r, on) in self.rows.iter().zip(on) {
            r.state.set_text(if on { "Running" } else { "" });
        }
    }

    /// Sends `want` unless a request is under way; its answer looks again at what is wanted.
    fn send(self: &Rc<Self>, want: ([u8; 2], bool)) {
        if self.waiting.get() {
            return;
        }
        if let Some(id) = self.repeat.borrow_mut().take() {
            id.remove();
        }
        let Some(ctl) = self.ctl.upgrade() else { return };
        self.waiting.set(true);
        self.sent.set(want);
        let cmd =
            commands::with_device(commands::rumble_hold(want.0[0], want.0[1], want.1), ctl.device_arg().as_deref());
        let rx = client::spawn_job(ctl.path.clone(), vec![cmd], true);
        // Kept until the answer, also if the page closes meanwhile: the motors still have to be stopped.
        let t = self.clone();
        glib::spawn_future_local(async move {
            let mut res = None;
            while let Ok(m) = rx.recv().await {
                if let JobMsg::Done(mut r) = m {
                    res = r.pop();
                }
            }
            t.waiting.set(false);
            // A failed stop is no news: the daemon stops the motors by itself.
            if let (Some(Err(e)), true) = (&res, want.0 != [0; 2]) {
                t.failed.set(true);
                if matches!(e.code(), Some("bad_args" | "unknown_command")) {
                    ctl.toast("The running daemon is too old for this test. Update and restart it.");
                } else {
                    ctl.toast_error(e);
                }
            }
            t.update();
            if !t.waiting.get() && t.sent.get().0 != [0; 2] {
                let w = Rc::downgrade(&t);
                *t.repeat.borrow_mut() = Some(glib::timeout_add_local_once(REPEAT, move || {
                    if let Some(t) = w.upgrade() {
                        t.repeat.borrow_mut().take();
                        t.send(t.wanted(t.active().as_ref()));
                    }
                }));
            }
        });
    }

    fn subscribe(self: &Rc<Self>) {
        let Some(ctl) = self.ctl.upgrade() else { return };
        let Ok((watch, rx)) = client::watch_input(&ctl.path, ctl.device_arg().as_deref()) else { return };
        *self.watch.borrow_mut() = Some(watch);
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            loop {
                let s = rx.recv().await;
                let Some(t) = w.upgrade().filter(|t| t.generation.get() == generation) else { return };
                t.sample.set(s.ok().flatten());
                t.update();
                if s.is_err() {
                    return; // the stream ended; the page has to come to the front again
                }
            }
        });
    }

    fn unsubscribe(&self) {
        self.generation.set(self.generation.get() + 1);
        self.watch.borrow_mut().take();
        self.sample.set(None);
        self.triggers.set([false; 2]);
    }
}

/// A button that counts as held for as long as the mouse or Space or Enter holds it down.
fn hold_button(name: &str, test: &Weak<VibrationTest>, i: usize) -> gtk::Button {
    let btn = gtk::Button::builder().label("Hold").valign(gtk::Align::Center).build();
    btn.update_property(&[gtk::accessible::Property::Label(name)]);
    let w = test.clone();
    let hold = Rc::new(move |on: bool| {
        if let Some(t) = w.upgrade()
            && t.rows[i].mouse.replace(on) != on
        {
            t.update();
        }
    });
    let h = hold.clone();
    btn.connect_state_flags_changed(move |b, _| h(b.state_flags().contains(gtk::StateFlags::ACTIVE)));
    let keys = gtk::EventControllerKey::new();
    // Before the button itself, which would only click.
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let is_key = |k| matches!(k, gtk::gdk::Key::space | gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter);
    // The state flag also covers the keys: it is what shows the button pressed.
    keys.connect_key_pressed(move |c, k, _, _| {
        if !is_key(k) {
            return glib::Propagation::Proceed;
        }
        if let Some(b) = c.widget() {
            b.set_state_flags(gtk::StateFlags::ACTIVE, false);
        }
        glib::Propagation::Stop
    });
    keys.connect_key_released(move |c, k, _, _| {
        if let Some(b) = c.widget().filter(|_| is_key(k)) {
            b.unset_state_flags(gtk::StateFlags::ACTIVE);
        }
    });
    btn.add_controller(keys);
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(|c| {
        if let Some(b) = c.widget() {
            b.unset_state_flags(gtk::StateFlags::ACTIVE);
        }
    });
    btn.add_controller(focus);
    btn
}

#[cfg(test)]
mod tests {
    use super::*;
    use eightbitdo_proto::profile::{Marker, Rumble};

    fn sample(lt: f64, rt: f64, keys: &[&str]) -> InputSample {
        InputSample { lt, rt, keys: macro_steps::keys_from_names(keys), ..Default::default() }
    }

    /// Why: with a saved level of 2, sending the slider's plain value would run the motor at 2/5 of
    /// it, and the test would feel weaker than the same level in a game after saving.
    #[test]
    fn the_stored_level_is_taken_out_of_the_strength() {
        for stored in 1..=5u8 {
            let s = Rumble::level_to_value(stored);
            for level in 0..=stored {
                let n = strength(level, s).unwrap();
                assert_eq!((f32::from(n) * s) as u8, 51 * level, "level {level}, stored {stored}");
            }
            for level in stored + 1..=5 {
                assert_eq!(strength(level, s), None);
            }
        }
        assert_eq!((0..=5).filter_map(|l| strength(l, 1.0)).collect::<Vec<_>>(), [0, 51, 102, 153, 204, 255]);
        assert_eq!(strength(0, 0.0), Some(0));
    }

    /// Why: a level above the saved one, and a motor saved as off, are what somebody wants to try
    /// first. But writes to the controller are only made for a motor that needs them.
    #[test]
    fn the_stored_levels_are_lifted_only_for_a_motor_that_needs_it() {
        let stored = [0.4, 0.0];
        assert_eq!(strengths([true, false], [2, 5], stored), ([255, 0], false));
        assert_eq!(strengths([true, false], [4, 5], stored), ([204, 0], true));
        assert_eq!(strengths([true, true], [1, 3], stored), ([51, 153], true), "both without the stored levels");
        assert_eq!(strengths([false, true], [2, 0], stored), ([0, 0], false), "off is off");
        assert_eq!(strengths([false, false], [5, 5], stored), ([0, 0], false));
    }

    /// Without an enabled record the controller multiplies with 1, whatever the record holds.
    #[test]
    fn only_an_enabled_record_scales() {
        let mut s = model::default_slot(0);
        (s.rumble.left, s.rumble.right) = (0.2, 0.4);
        assert_eq!(stored_strength(Some(&s)), [0.2, 0.4]);
        s.rumble.marker = Marker::NOT_ENABLED;
        assert_eq!(stored_strength(Some(&s)), [1.0; 2]);
        assert_eq!(stored_strength(None), [1.0; 2]);
    }

    #[test]
    fn lt_and_rt_run_one_motor_each_and_together_both() {
        let b = buttons(None);
        let run = |s: InputSample| motors(b, &s, &mut [false; 2]);
        assert_eq!(run(sample(1.0, 0.0, &[])), [true, false]);
        assert_eq!(run(sample(0.0, 1.0, &[])), [false, true]);
        assert_eq!(run(sample(1.0, 1.0, &[])), [true, true]);
        assert_eq!(run(sample(0.0, 0.0, &["A", "B", "LB"])), [false, false], "no other button counts");
    }

    /// A finger resting at the threshold must not chop the vibration.
    #[test]
    fn a_trigger_is_released_later_than_it_is_pressed() {
        let mut was = [false; 2];
        let mut left = |v| motors(buttons(None), &sample(v, 0.0, &[]), &mut was)[0];
        assert_eq!([0.2, 0.3, 0.2, 0.1, 0.2].map(&mut left), [false, true, true, false, false]);
    }

    /// The live input shows the buttons after the mapping; the test is about the ones on the case.
    #[test]
    fn remapped_buttons_are_followed_and_unseen_ones_reported() {
        let mut p = model::default_slot(0);
        assert_eq!(buttons(Some(&p)), [Some(Output::Lt), Some(Output::Rt)]);
        p.map.set(Button::Rt, Output::Disabled);
        p.map.set(Button::Lt, Output::Rb);
        let b = buttons(Some(&p));
        assert_eq!(b, [Some(Output::Rb), None]);
        assert_eq!(motors(b, &sample(0.0, 0.0, &["RB"]), &mut [false; 2]), [true, false]);
        assert!(motor_text("RT", false, 1).contains("RT is changed in the active profile"));

        let mut p = model::default_slot(0);
        p.special.marker = Marker::ENABLED;
        p.special.features |= feature::SWAP_TRIGGERS;
        assert_eq!(buttons(Some(&p)), [Some(Output::Rt), Some(Output::Lt)]);
    }

    #[test]
    fn the_page_says_how_to_run_a_motor_and_when_it_does_not() {
        assert!(motor_text("LT", true, 0).contains("does not run"));
        assert_eq!(motor_text("LT", true, 2), "Hold LT, or the button here.");
        assert!(both_text([true; 2]).contains("LT and RT together"));
        assert!(!both_text([true, false]).contains("RT"), "holding both cannot work then");
    }
}
