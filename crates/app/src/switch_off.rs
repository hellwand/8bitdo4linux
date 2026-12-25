//! Maintenance page: the time after which the controller switches itself off, if its firmware has the extra function
//! for it. What that needs, and what a failure leaves behind, is in the daemon.
//!
//! It is here and not on the overview, because the question whether the function is there reads checksums of the whole
//! firmware. That takes a second or two and keeps the dongle awake, so it must not happen at every start of the app.
//! Where the function is, it is asked each time the page is opened: the time can be changed on the command line too.

use crate::client::{self, JobMsg, RpcError};
use crate::commands::{self, SwitchOffTime};
use crate::device::{Ctl, plain_row};
use crate::firmware_update::sentence;
use crate::pages::{combo_row, confirm_dialog, group, problem_dialog};
use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// In minutes, `None` for never.
type Time = Option<u16>;

/// The time without the function, or if none is stored. It also counts while another one is saved.
const STANDARD: u16 = 15;
/// What is offered. The controller can have another one from the command line.
const STEPS: [u16; 8] = [5, 10, STANDARD, 20, 30, 45, 60, 90];

struct Section {
    ctl: Weak<Ctl>,
    group: adw::PreferencesGroup,
    row: adw::ComboRow,
    /// Instead of `row` if it is not known which time the controller has.
    problem: adw::ActionRow,
    again: gtk::Button,
    /// The entries of `row`.
    times: RefCell<Vec<Time>>,
    now: Cell<Time>,
    /// The controller has the function: from now on a failure is shown.
    there: Cell<bool>,
    /// The controller does not have it. Only another firmware changes that, so it is not asked again until then.
    lacks: Cell<bool>,
    /// `row` is being filled, not used.
    filling: Cell<bool>,
}

/// The entries, with `now` if it is another one.
fn times(now: Time) -> Vec<Time> {
    let mut all: Vec<Time> = STEPS.map(Some).to_vec();
    if now.is_some() && !all.contains(&now) {
        all.push(now);
        all.sort();
    }
    all.push(None);
    all
}

fn minutes(n: u16) -> String {
    if n == 1 { "1 minute".to_owned() } else { format!("{n} minutes") }
}

/// Short, or a narrow window cuts it off.
fn label(time: Time) -> String {
    match time {
        Some(STANDARD) => format!("{STANDARD} min (standard)"),
        Some(n) => format!("{n} min"),
        None => "Never".to_owned(),
    }
}

fn hint(time: Time) -> &'static str {
    match time {
        Some(_) => "Without a button pressed",
        None => {
            "Uses up the battery: the controller stays on until that is empty, you switch it off with Home, or the link is \
             lost."
        }
    }
}

/// Which time may already be over while `new` is saved in place of `now`: a controller that is still on was idle for
/// less than `now`. While it is saved the standard counts, so a longer `new` does not help.
pub fn may_be_over(now: Time, new: Time) -> Option<u16> {
    let counts = new.unwrap_or(STANDARD).min(STANDARD);
    now.is_none_or(|now| now > counts).then_some(counts)
}

/// What to do before something is saved if [`may_be_over`]. `lost`: what can be lost, `button`: the one that goes on.
pub fn press_first(over: u16, lost: &str, button: &str) -> String {
    format!(
        "If no button was pressed for {} already, the controller switches off while this is saved, and {lost} can be \
         lost. So press any button on the controller now, and then \u{201c}{button}\u{201d}. With the USB cable it stays \
         on.",
        minutes(over)
    )
}

/// The group, hidden until the controller says that it has the function. It is asked when `page` is opened.
pub fn section(ctl: &Rc<Ctl>) -> (adw::PreferencesGroup, impl Fn() + 'static) {
    let g = group(
        "Switch-off time",
        "An extra function of this project. One time for all profiles, 2.4 GHz and \
         Bluetooth; with the cable the controller stays on. A backup does not have it, and a reset keeps it.",
    );
    g.set_visible(false);
    let row = combo_row("Switch off after", hint(Some(STANDARD)), &[]);
    let problem = plain_row("Switch off after", "");
    let again = gtk::Button::builder().label("Read Again").valign(gtk::Align::Center).build();
    problem.add_suffix(&again);
    g.add(&row);
    g.add(&problem);
    let s = Rc::new(Section {
        ctl: Rc::downgrade(ctl),
        group: g.clone(),
        row: row.clone(),
        problem,
        again: again.clone(),
        times: RefCell::default(),
        now: Cell::default(),
        there: Cell::default(),
        lacks: Cell::default(),
        filling: Cell::default(),
    });
    let w = Rc::downgrade(&s);
    again.connect_clicked(move |_| {
        if let Some(s) = w.upgrade() {
            s.ask();
        }
    });
    // Another firmware: nothing of before is true any more.
    let w = Rc::downgrade(&s);
    ctl.firmware_listeners.borrow_mut().push(Box::new(move || {
        if let Some(s) = w.upgrade() {
            s.hide();
            s.lacks.set(false);
        }
    }));
    let w = Rc::downgrade(&s);
    row.connect_selected_notify(move |_| {
        if let Some(s) = w.upgrade().filter(|s| !s.filling.get()) {
            s.chosen();
        }
    });
    (g, move || {
        if !s.lacks.get() {
            s.ask();
        }
    })
}

impl Section {
    fn hide(&self) {
        self.there.set(false);
        self.group.set_visible(false);
    }

    fn show(&self, now: Time) {
        self.there.set(true);
        self.now.set(now);
        let all = times(now);
        self.filling.set(true);
        let labels: Vec<String> = all.iter().map(|t| label(*t)).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        if *self.times.borrow() != all {
            self.row.set_model(Some(&gtk::StringList::new(&labels)));
        }
        self.row.set_selected(all.iter().position(|t| *t == now).unwrap_or_default() as u32);
        self.row.set_subtitle(hint(now));
        *self.times.borrow_mut() = all;
        self.filling.set(false);
        self.row.set_visible(true);
        self.problem.set_visible(false);
        self.group.set_visible(true);
    }

    fn show_problem(&self, text: &str, reading: bool) {
        self.problem.set_subtitle(&sentence(text));
        self.again.set_sensitive(!reading);
        self.problem.set_visible(true);
        self.row.set_visible(false);
        self.group.set_visible(true);
    }

    /// Not with [`Ctl::run`]: that would keep the page from taking clicks, for a function that most controllers do not
    /// have.
    fn ask(self: &Rc<Self>) {
        let Some(ctl) = self.ctl.upgrade().filter(|c| c.connected.get()) else { return };
        if self.there.get() {
            self.show_problem("Reading the time", true);
        }
        let cmd = commands::with_device(commands::switch_off_get(), ctl.device_arg().as_deref());
        let rx = client::spawn_job(ctl.path.clone(), vec![cmd], true);
        let s = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                let (JobMsg::Done(mut r), Some(s)) = (msg, s.upgrade()) else { continue };
                let gone = || Err(RpcError::Transport("no reply".into()));
                s.answered(parse(r.pop().unwrap_or_else(gone)));
            }
        });
    }

    fn answered(&self, r: Result<SwitchOffTime, RpcError>) {
        match r {
            Ok(t) => self.show(t.minutes),
            Err(e) => match e.code() {
                // The last two: an older daemon.
                Some("no_function" | "unknown_command" | "bad_args") => {
                    self.lacks.set(true);
                    self.hide();
                }
                Some("foreign_value") => {
                    self.there.set(true);
                    self.show_problem(&e.message(), false);
                }
                _ if self.there.get() => self.show_problem(&e.message(), false),
                // Perhaps it does not have the function. Again when the page is opened the next time.
                _ => {}
            },
        }
    }

    fn chosen(self: &Rc<Self>) {
        let (Some(ctl), now) = (self.ctl.upgrade(), self.now.get()) else { return };
        let Some(new) = self.times.borrow().get(self.row.selected() as usize).copied().filter(|t| *t != now) else {
            return;
        };
        // USB power keeps the controller from counting.
        let Some(over) = may_be_over(now, new).filter(|_| !ctl.on_cable.get()) else { return self.set(&ctl, new) };
        let text = press_first(over, "the new time", "Set Time");
        let (s, c) = (self.clone(), ctl.clone());
        let d = confirm_dialog(&ctl.window, "Press a button first", &text, "Set Time", false, move || s.set(&c, new));
        let s = self.clone();
        d.connect_response(None, move |_, r| {
            if r != "go" {
                s.show(s.now.get());
            }
        });
    }

    fn set(self: &Rc<Self>, ctl: &Rc<Ctl>, new: Time) {
        let s = self.clone();
        ctl.when_idle(move |c| {
            if !c.connected.get() {
                return; // this page is gone too
            }
            let cmd = commands::switch_off_set(if new == Some(STANDARD) { None } else { Some(new) });
            c.run("Saving the switch-off time", vec![cmd], true, move |c, mut res| {
                let gone = || Err(RpcError::Transport("no reply".into()));
                match parse(res.pop().unwrap_or_else(gone)) {
                    Ok(t) => {
                        s.show(t.minutes);
                        let time = t.minutes.map_or_else(|| "never".to_owned(), minutes);
                        c.toast(&format!("Switch-off time set: {time}."));
                    }
                    // Which time counts now is not what the list shows.
                    Err(e) => {
                        problem_dialog(&c.window, "The switch-off time was not set", &sentence(&e.message()));
                        s.ask();
                    }
                }
            });
        });
    }
}

fn parse(r: Result<serde_json::Value, RpcError>) -> Result<SwitchOffTime, RpcError> {
    r.and_then(|v| commands::parse_switch_off(&v).map_err(RpcError::Transport))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eightbitdo_proto::switch_off::SwitchOff;

    /// Why: a time that is in the controller but not in the list would be shown as another one, and the next
    /// click would change it.
    #[test]
    fn every_time_that_can_be_stored_is_in_the_list() {
        for now in (1..=SwitchOff::MAX_MINUTES).map(Some).chain([None]) {
            let all = times(now);
            assert_eq!(all.iter().filter(|t| **t == now).count(), 1, "{now:?}");
            assert!(all.last() == Some(&None) && all[..all.len() - 1].is_sorted(), "{now:?}");
        }
        assert!(STEPS.iter().all(|m| SwitchOff::after(*m).is_some()), "the daemon takes them all");
        assert_eq!([label(Some(1)), label(Some(15)), label(None)], ["1 min", "15 min (standard)", "Never"]);
        assert!(hint(None).contains("battery"));
    }

    /// Why: without the warning the controller goes off in the user's hand and the time is lost; one that comes always
    /// is not read.
    #[test]
    fn the_warning_comes_if_the_controller_can_have_been_idle_for_longer() {
        for (now, new, over) in [
            (Some(15), Some(5), Some(5)),
            (Some(30), Some(5), Some(5)),
            // 15 minutes count between the old and the new time.
            (Some(30), Some(60), Some(15)),
            (Some(60), None, Some(15)),
            (None, Some(90), Some(15)),
            (Some(30), Some(15), Some(15)),
            // Still on, so it was not idle for that long.
            (Some(15), Some(30), None),
            (Some(15), None, None),
            (Some(5), Some(10), None),
        ] {
            assert_eq!(may_be_over(now, new), over, "{now:?} to {new:?}");
        }
    }
}
