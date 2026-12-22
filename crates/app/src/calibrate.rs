//! Calibration wizard for sticks and triggers (`calibrate start|save|abort`).
//!
//! Steps: intro with warning and target, "put the controller down", centering (daemon measures the
//! resting position), movement with a 120 s countdown, result. Closing the window at any point
//! before the result aborts the session on the daemon.

use crate::art::Art;
use crate::client::{self, JobMsg, Progress, RpcError};
use crate::commands::{self, CalTarget};
use crate::device::Ctl;
use adw::prelude::*;
use eightbitdo_proto::profile::Button;
use gtk::glib;
use serde_json::Value;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Session limit enforced by the daemon.
const LIMIT: Duration = Duration::from_secs(120);

struct Wizard {
    ctl: Rc<Ctl>,
    stack: gtk::Stack,
    target: Cell<CalTarget>,
    /// A session is open on the daemon and must be aborted if the window closes.
    session: Cell<bool>,
    deadline: Cell<Option<Instant>>,
    countdown: gtk::Label,
    centering: adw::StatusPage,
    moving: adw::StatusPage,
    moving_art: Art,
    result: adw::StatusPage,
    result_retry: gtk::Button,
    save_btn: gtk::Button,
}

pub fn target_name(t: CalTarget) -> &'static str {
    match t {
        CalTarget::Both => "sticks and triggers",
        CalTarget::Sticks => "sticks",
        CalTarget::Triggers => "triggers",
    }
}

/// Inputs to point at on the illustration.
pub fn highlight(t: CalTarget) -> &'static [Button] {
    match t {
        CalTarget::Both => &[Button::L3, Button::R3, Button::Lt, Button::Rt],
        CalTarget::Sticks => &[Button::L3, Button::R3],
        CalTarget::Triggers => &[Button::Lt, Button::Rt],
    }
}

pub fn movement_text(t: CalTarget) -> &'static str {
    match t {
        CalTarget::Both => {
            "Rotate both sticks fully along their edge several times and press both triggers all the way down. Then choose Save."
        }
        CalTarget::Sticks => "Rotate both sticks fully along their edge several times. Then choose Save.",
        CalTarget::Triggers => {
            "Press both triggers all the way down and release them, several times. Then choose Save."
        }
    }
}

pub fn countdown_text(left: Duration) -> String {
    let s = left.as_secs();
    format!("Time left: {}:{:02}. The session ends by itself after 2 minutes and nothing is saved.", s / 60, s % 60)
}

fn esc(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

fn button(label: &str, suggested: bool) -> gtk::Button {
    let b = gtk::Button::builder().label(label).halign(gtk::Align::Center).build();
    b.add_css_class("pill");
    if suggested {
        b.add_css_class("suggested-action");
    }
    b
}

fn row_box(children: &[&gtk::Widget]) -> gtk::Box {
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).halign(gtk::Align::Center).build();
    for c in children {
        b.append(*c);
    }
    b
}

/// Opens the wizard as a modal window over the main window.
pub fn open(ctl: &Rc<Ctl>) {
    if ctl.any_dirty() {
        ctl.toast("Apply or revert your unsaved changes first.");
        return;
    }
    open_at(ctl, None);
}

/// Like [`open`]; `step` ("moving") jumps ahead, for the screenshot helper.
pub fn open_at(ctl: &Rc<Ctl>, step: Option<&str>) -> adw::Window {
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::SlideLeft).build();
    let win = adw::Window::builder()
        .transient_for(&ctl.window)
        .modal(true)
        .title("Calibrate sticks and triggers")
        .default_width(560)
        .default_height(640)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&stack));
    win.set_content(Some(&toolbar));

    let moving_art = Art::new(&ctl.model, false);
    moving_art.area.set_content_height(190);
    moving_art.area.set_content_width(260);
    let w = Rc::new(Wizard {
        ctl: ctl.clone(),
        stack: stack.clone(),
        target: Cell::new(CalTarget::Both),
        session: Cell::new(false),
        deadline: Cell::new(None),
        countdown: gtk::Label::builder()
            .css_classes(["dim-label"])
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build(),
        centering: adw::StatusPage::new(),
        moving: adw::StatusPage::new(),
        moving_art,
        result: adw::StatusPage::new(),
        result_retry: button("Try again", false),
        save_btn: button("Save calibration", true),
    });

    // 1. Intro
    let intro = adw::StatusPage::builder()
        .icon_name("dialog-warning-symbolic")
        .title("Calibrate sticks and triggers")
        .description(esc("Calibration replaces the factory calibration stored in the controller. \
             If the result is worse, calibrate again: it can always be redone. \
             Only continue if a stick drifts or a trigger does not reach 100 %.\n\n\
             You can also calibrate on the controller itself: hold LB + RB + View + Menu for more than 7 seconds."))
        .build();
    let choose = adw::ComboRow::builder()
        .title("What to calibrate")
        .use_markup(false)
        .model(&gtk::StringList::new(&["Sticks and triggers", "Sticks only", "Triggers only"]))
        .build();
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .width_request(320)
        .build();
    list.append(&choose);
    let go = button("Continue", true);
    let cancel = button("Cancel", false);
    intro.set_child(Some(&row_box(&[list.upcast_ref(), go.upcast_ref(), cancel.upcast_ref()])));
    stack.add_named(&intro, Some("intro"));

    // 2. Prepare
    let prepare = adw::StatusPage::builder()
        .icon_name("input-gaming-symbolic")
        .title("Put the controller down")
        .description("Place it on a flat surface and do not touch the sticks or triggers. The resting position is measured first.")
        .build();
    let start = button("Start", true);
    let cancel2 = button("Cancel", false);
    prepare.set_child(Some(&row_box(&[start.upcast_ref(), cancel2.upcast_ref()])));
    stack.add_named(&prepare, Some("prepare"));

    // 3. Centering
    w.centering.set_title("Measuring the resting position");
    w.centering.set_description(Some("Do not touch the controller."));
    w.centering.set_child(Some(&gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build()));
    stack.add_named(&w.centering, Some("centering"));

    // 4. Movement
    let cancel3 = button("Cancel", false);
    w.moving.set_title("Move the sticks and triggers");
    w.moving.set_child(Some(&row_box(&[
        w.moving_art.area.upcast_ref(),
        w.countdown.upcast_ref(),
        w.save_btn.upcast_ref(),
        cancel3.upcast_ref(),
    ])));
    stack.add_named(&w.moving, Some("moving"));

    // 5. Result
    let close = button("Close", true);
    w.result.set_child(Some(&row_box(&[close.upcast_ref(), w.result_retry.upcast_ref()])));
    stack.add_named(&w.result, Some("result"));

    // Wiring
    {
        let w = w.clone();
        choose.connect_selected_notify(move |c| {
            w.target.set(match c.selected() {
                1 => CalTarget::Sticks,
                2 => CalTarget::Triggers,
                _ => CalTarget::Both,
            });
        });
    }
    {
        let s = stack.clone();
        go.connect_clicked(move |_| s.set_visible_child_name("prepare"));
    }
    for b in [&cancel, &cancel2, &cancel3, &close] {
        let win = win.clone();
        b.connect_clicked(move |_| win.close());
    }
    {
        let w = w.clone();
        start.connect_clicked(move |_| w.begin());
    }
    {
        let w = w.clone();
        w.save_btn.clone().connect_clicked(move |_| w.save());
    }
    {
        let (w2, s) = (w.clone(), stack.clone());
        w.result_retry.connect_clicked(move |_| {
            w2.result_retry.set_visible(false);
            s.set_visible_child_name("intro");
        });
    }
    {
        let w = w.clone();
        win.connect_close_request(move |_| {
            w.finish_session();
            glib::Propagation::Proceed
        });
    }
    win.present();
    if step == Some("moving") {
        w.begin();
    }
    win
}

impl Wizard {
    fn job(
        self: &Rc<Self>,
        cmds: Vec<commands::Args>,
        progress: impl Fn(&Progress) + 'static,
        then: impl FnOnce(&Rc<Wizard>, Result<Value, RpcError>) + 'static,
    ) {
        let dev = self.ctl.device_arg();
        let cmds = cmds.into_iter().map(|c| commands::with_device(c, dev.as_deref())).collect();
        let rx = client::spawn_job(self.ctl.path.clone(), cmds, true);
        let w = self.clone();
        glib::spawn_future_local(async move {
            let mut then = Some(then);
            while let Ok(msg) = rx.recv().await {
                match msg {
                    JobMsg::Progress(p) => progress(&p),
                    JobMsg::Done(mut r) => {
                        if let Some(t) = then.take() {
                            let first =
                                if r.is_empty() { Err(RpcError::Transport("no reply".into())) } else { r.remove(0) };
                            t(&w, first);
                        }
                        return;
                    }
                }
            }
        });
    }

    fn begin(self: &Rc<Self>) {
        let t = self.target.get();
        self.stack.set_visible_child_name("centering");
        let c = self.centering.clone();
        self.job(
            vec![commands::calibrate_start(t)],
            move |p| {
                if p.stage.as_deref() == Some("centering") {
                    c.set_description(Some("Measuring the resting position. Do not touch the controller."));
                }
            },
            move |w, res| match res.and_then(|v| commands::parse_calibrate_started(&v).map_err(RpcError::Transport)) {
                Ok(()) => w.show_moving(t),
                Err(e) => w.show_error(&e),
            },
        );
    }

    fn show_moving(self: &Rc<Self>, t: CalTarget) {
        self.session.set(true);
        self.moving.set_description(Some(&esc(movement_text(t))));
        self.moving_art.set_highlight(highlight(t));
        self.deadline.set(Some(Instant::now() + LIMIT));
        self.countdown.set_text(&countdown_text(LIMIT));
        self.save_btn.set_sensitive(true);
        self.stack.set_visible_child_name("moving");
        let w = Rc::downgrade(self);
        // Ends by itself once `deadline` is cleared (stop_timer) or the wizard is gone.
        glib::timeout_add_seconds_local(1, move || {
            let Some(w) = w.upgrade() else { return glib::ControlFlow::Break };
            w.on_tick()
        });
    }

    fn on_tick(self: &Rc<Self>) -> glib::ControlFlow {
        let Some(deadline) = self.deadline.get() else { return glib::ControlFlow::Break };
        if self.ctl.gone.get() {
            self.stop_timer();
            self.session.set(false);
            self.show_message(
                "dialog-error-symbolic",
                "The controller disconnected",
                "Nothing was saved. Reconnect the controller and start again.",
                true,
            );
            return glib::ControlFlow::Break;
        }
        match deadline.checked_duration_since(Instant::now()) {
            Some(left) if !left.is_zero() => {
                self.countdown.set_text(&countdown_text(left));
                glib::ControlFlow::Continue
            }
            _ => {
                self.stop_timer();
                self.session.set(false);
                self.show_message(
                    "dialog-warning-symbolic",
                    "The calibration timed out",
                    "The controller ended the session after 2 minutes. Nothing was saved.",
                    true,
                );
                glib::ControlFlow::Break
            }
        }
    }

    fn stop_timer(&self) {
        self.deadline.set(None);
    }

    fn save(self: &Rc<Self>) {
        self.save_btn.set_sensitive(false);
        self.job(
            vec![commands::calibrate_save()],
            |_| {},
            |w, res| {
                w.stop_timer();
                match res {
                    Ok(v) if commands::parse_calibrate_saved(&v) => {
                        w.session.set(false);
                        let what = target_name(w.target.get());
                        w.show_message(
                            "object-select-symbolic",
                            "Calibration saved",
                            &format!("The {what} use the new calibration."),
                            false,
                        );
                        w.ctl.toast("Calibration saved.");
                    }
                    Ok(_) => {
                        w.session.set(false);
                        w.show_message(
                            "dialog-error-symbolic",
                            "Calibration not saved",
                            "The controller did not confirm saving. Try again.",
                            true,
                        );
                    }
                    Err(e) => {
                        // The session may still be open (for example a timeout of the reply): offer Save again.
                        w.save_btn.set_sensitive(true);
                        w.ctl.toast_error(&e);
                    }
                }
            },
        );
    }

    fn show_error(self: &Rc<Self>, e: &RpcError) {
        let text = match e.code() {
            Some("device_busy") => {
                "The controller is busy, or another program is calibrating it. Close the other program and try again."
                    .to_owned()
            }
            Some("no_device") => {
                "The controller is not reachable. Wake it up or reconnect it, then try again.".to_owned()
            }
            _ => e.message(),
        };
        self.show_message("dialog-error-symbolic", "Calibration did not start", &text, true);
    }

    fn show_message(&self, icon: &str, title: &str, text: &str, retry: bool) {
        self.result.set_icon_name(Some(icon));
        self.result.set_title(&esc(title));
        self.result.set_description(Some(&esc(text)));
        self.result_retry.set_visible(retry);
        self.stack.set_visible_child_name("result");
    }

    /// Window closing: end an open session on the daemon without saving.
    fn finish_session(self: &Rc<Self>) {
        self.stop_timer();
        if self.session.replace(false) {
            self.job(vec![commands::calibrate_abort()], |_| {}, |_, _| {});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_shows_minutes_and_seconds() {
        assert!(countdown_text(Duration::from_secs(120)).starts_with("Time left: 2:00."));
        assert!(countdown_text(Duration::from_secs(65)).starts_with("Time left: 1:05."));
        assert!(countdown_text(Duration::from_secs(9)).starts_with("Time left: 0:09."));
    }

    #[test]
    fn illustration_points_at_what_is_calibrated() {
        assert_eq!(highlight(CalTarget::Sticks), [Button::L3, Button::R3]);
        assert_eq!(highlight(CalTarget::Triggers), [Button::Lt, Button::Rt]);
        assert_eq!(highlight(CalTarget::Both).len(), 4);
        assert!(movement_text(CalTarget::Triggers).contains("triggers"));
        assert!(!movement_text(CalTarget::Sticks).contains("triggers"));
    }
}
