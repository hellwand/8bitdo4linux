//! Calibration wizard for sticks and triggers (`calibrate start|save|abort`).
//!
//! Steps: intro with warning and target, "put the controller down", centering (daemon measures the
//! resting position), movement with a 120 s countdown and the covered range drawn live (from
//! `input watch`, drawn as it arrives), result. Closing the window at any point before the result
//! aborts the session on the daemon, also while the resting position is still being measured.

use crate::client::{self, InputSample, InputWatch, JobMsg, Progress, RpcError};
use crate::commands::{self, CalTarget};
use crate::device::Ctl;
use crate::live;
use adw::prelude::*;
use gtk::glib;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Session limit enforced by the daemon.
const LIMIT: Duration = Duration::from_secs(120);

/// A stick or trigger counts as "at the edge" from here (of the range the stream reports).
const EDGE: f64 = 0.9;
/// Angular resolution of the drawn stick range.
const SECTORS: usize = 24;
/// Without a single sample after this long the live view is given up and Save is not gated.
const NO_FEED_AFTER: Duration = Duration::from_secs(5);

/// The daemon session of this wizard, as far as the wizard knows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Session {
    Idle,
    /// `calibrate start` is sent and not answered yet (the resting position is measured, up to 15 s).
    Starting,
    Open,
}

/// What to do with the reply to `calibrate start`.
#[derive(Debug, PartialEq)]
enum StartReply {
    /// Show the next step or the error.
    Proceed,
    /// The window was closed meanwhile but the daemon opened the session: end it.
    AbortOrphan,
    Ignore,
}

impl Session {
    /// The window closes: the session to keep and whether `calibrate abort` must be sent.
    fn closing(self) -> (Session, bool) {
        (Session::Idle, self != Session::Idle)
    }

    fn start_replied(self, ok: bool) -> (Session, StartReply) {
        match (self, ok) {
            (Session::Starting, true) => (Session::Open, StartReply::Proceed),
            (Session::Starting, false) => (Session::Idle, StartReply::Proceed),
            (Session::Idle, true) => (Session::Idle, StartReply::AbortOrphan),
            (s, _) => (s, StartReply::Ignore),
        }
    }
}

/// What the movement so far covered, from the stream of positions.
#[derive(Debug, Default)]
struct Coverage {
    /// Furthest radius per angular sector, per stick (0 left, 1 right).
    sectors: [[f64; SECTORS]; 2],
    stick_max: [f64; 2],
    trigger_max: [f64; 2],
    /// At least one position arrived.
    seen: bool,
    /// No positions arrive at all: nothing to gate Save on.
    feed_unavailable: bool,
}

impl Coverage {
    /// After [`NO_FEED_AFTER`] without a position: true the first time it gives up.
    fn give_up_feed(&mut self) -> bool {
        let first = !self.seen && !self.feed_unavailable;
        self.feed_unavailable |= first;
        first
    }

    fn feed(&mut self, s: &InputSample) {
        self.seen = true;
        for (i, p) in [s.left, s.right].into_iter().enumerate() {
            let r = p[0].hypot(p[1]);
            if !r.is_finite() {
                continue;
            }
            // Diagonals report nearly full travel on both axes (radius up to 1.41): the stick's
            // range is the unit disc, anything beyond is the edge.
            let r = r.min(1.0);
            self.stick_max[i] = self.stick_max[i].max(r);
            let k = ((p[1].atan2(p[0]) + std::f64::consts::PI) / std::f64::consts::TAU * SECTORS as f64) as usize;
            let k = k.min(SECTORS - 1);
            self.sectors[i][k] = self.sectors[i][k].max(r);
        }
        for (i, v) in [s.lt, s.rt].into_iter().enumerate() {
            if v.is_finite() {
                self.trigger_max[i] = self.trigger_max[i].max(v);
            }
        }
    }

    /// What still has to reach the edge for the chosen target.
    fn missing(&self, t: CalTarget) -> Vec<&'static str> {
        let mut m = Vec::new();
        if t != CalTarget::Triggers {
            for (i, n) in ["left stick", "right stick"].into_iter().enumerate() {
                if self.stick_max[i] < EDGE {
                    m.push(n);
                }
            }
        }
        if t != CalTarget::Sticks {
            for (i, n) in ["left trigger", "right trigger"].into_iter().enumerate() {
                if self.trigger_max[i] < EDGE {
                    m.push(n);
                }
            }
        }
        m
    }

    /// Why: saving after no or little movement would store a calibration from nothing.
    fn can_save(&self, t: CalTarget) -> bool {
        self.feed_unavailable || self.missing(t).is_empty()
    }
}

struct Wizard {
    /// The page of the controller; another one after it was gone and came back.
    ctl: RefCell<Rc<Ctl>>,
    stack: gtk::Stack,
    target: Cell<CalTarget>,
    /// A session is open (or being opened) on the daemon and must be aborted if the window closes.
    session: Cell<Session>,
    deadline: Cell<Option<Instant>>,
    countdown: gtk::Label,
    centering: adw::StatusPage,
    moving: adw::StatusPage,
    cov: RefCell<Coverage>,
    sample: Cell<Option<InputSample>>,
    /// Circles of both sticks, bars of both triggers.
    areas: Vec<gtk::DrawingArea>,
    stick_row: gtk::Box,
    trigger_box: gtk::Grid,
    progress: gtk::Label,
    /// Why the last Save failed; shown instead of the progress until the next try.
    save_error: RefCell<Option<String>>,
    watch: RefCell<Option<InputWatch>>,
    started: Cell<Option<Instant>>,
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
    open_at(ctl, None);
}

/// Like [`open`]; `step` jumps ahead, for the screenshot helper: "moving", "moving-partial" and
/// "moving-full" (the last two with a fed-in coverage).
pub fn open_at(ctl: &Rc<Ctl>, step: Option<&str>) -> adw::Window {
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::SlideLeft).build();
    let win = adw::Window::builder()
        .transient_for(&ctl.window)
        .modal(true)
        .title("Calibration")
        .default_width(560)
        .default_height(640)
        .build();
    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    let cancel = gtk::Button::builder().label("Cancel").build();
    header.pack_start(&cancel);
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    win.set_content(Some(&toolbar));

    let sticks_area = || gtk::DrawingArea::builder().content_width(170).content_height(170).hexpand(true).build();
    let bar_area = || gtk::DrawingArea::builder().content_height(14).hexpand(true).valign(gtk::Align::Center).build();
    let areas = vec![sticks_area(), sticks_area(), bar_area(), bar_area()];
    let stick_row = gtk::Box::builder().spacing(12).homogeneous(true).build();
    let trigger_box = gtk::Grid::builder().column_spacing(12).row_spacing(10).width_request(300).build();
    for (i, name) in ["Left stick", "Right stick"].into_iter().enumerate() {
        let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
        col.append(&areas[i]);
        col.append(&gtk::Label::builder().label(name).css_classes(["caption-heading"]).build());
        stick_row.append(&col);
    }
    for (i, name) in ["LT", "RT"].into_iter().enumerate() {
        trigger_box.attach(
            &gtk::Label::builder().label(name).css_classes(["caption-heading"]).build(),
            0,
            i as i32,
            1,
            1,
        );
        trigger_box.attach(&areas[2 + i], 1, i as i32, 1, 1);
    }
    let w = Rc::new(Wizard {
        ctl: RefCell::new(ctl.clone()),
        stack: stack.clone(),
        target: Cell::new(CalTarget::Both),
        session: Cell::new(Session::Idle),
        deadline: Cell::new(None),
        countdown: gtk::Label::builder()
            .css_classes(["dim-label"])
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build(),
        centering: adw::StatusPage::new(),
        moving: adw::StatusPage::new(),
        cov: RefCell::new(Coverage::default()),
        sample: Cell::new(None),
        areas,
        stick_row,
        trigger_box,
        progress: gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).build(),
        save_error: RefCell::new(None),
        watch: RefCell::new(None),
        started: Cell::new(None),
        result: adw::StatusPage::new(),
        result_retry: button("Try again", false),
        save_btn: button("Save calibration", true),
    });
    for (i, a) in w.areas.iter().enumerate() {
        let wk = Rc::downgrade(&w);
        a.set_draw_func(move |a, cr, wd, ht| {
            let Some(w) = wk.upgrade() else { return };
            w.draw(i, a, cr, f64::from(wd), f64::from(ht));
        });
    }

    // 1. Intro
    let intro = adw::StatusPage::builder()
        .icon_name("input-gaming-symbolic")
        .title("Calibrate sticks and triggers")
        .description(esc("This replaces the factory calibration stored in the controller. \
             It can always be redone if the result is worse. \
             Only continue if a stick drifts or a trigger does not reach 100%.\n\n\
             You can also calibrate on the controller: hold LB + RB + View + Menu for 8 seconds."))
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
    intro.set_child(Some(&row_box(&[list.upcast_ref(), go.upcast_ref()])));
    stack.add_named(&intro, Some("intro"));

    // 2. Prepare
    let prepare = adw::StatusPage::builder()
        .icon_name("input-gaming-symbolic")
        .title("Put the controller down")
        .description("Place it on a flat surface and do not touch the sticks or triggers. The resting position is measured first.")
        .build();
    let start = button("Start", true);
    prepare.set_child(Some(&row_box(&[start.upcast_ref()])));
    stack.add_named(&prepare, Some("prepare"));

    // 3. Centering
    w.centering.set_title("Measuring the resting position");
    w.centering.set_description(Some("Do not touch the controller."));
    w.centering.set_child(Some(&gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build()));
    stack.add_named(&w.centering, Some("centering"));

    // 4. Movement
    w.moving.set_title("Move the sticks and triggers");
    w.moving.set_child(Some(&row_box(&[
        w.stick_row.upcast_ref(),
        w.trigger_box.upcast_ref(),
        w.progress.upcast_ref(),
        w.countdown.upcast_ref(),
        w.save_btn.upcast_ref(),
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
    for b in [&cancel, &close] {
        let win = win.clone();
        b.connect_clicked(move |_| win.close());
    }
    {
        // The result step has its own Close.
        let c = cancel.clone();
        stack.connect_visible_child_name_notify(move |s| {
            c.set_visible(s.visible_child_name().as_deref() != Some("result"))
        });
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
    if let Some(step) = step.filter(|s| s.starts_with("moving")) {
        w.begin();
        // Test-only: feed a coverage into the drawing instead of a controller's stream.
        let w = w.clone();
        let step = step.to_owned();
        glib::timeout_add_local_once(Duration::from_millis(1800), move || w.feed_demo(&step));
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
        let ctl = self.ctl.borrow().clone();
        let dev = ctl.device_arg();
        let cmds = cmds.into_iter().map(|c| commands::with_device(c, dev.as_deref())).collect();
        let rx = client::spawn_job(ctl.path.clone(), cmds, true);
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
        let now = self.ctl.borrow().now();
        let Some(ctl) = now else {
            return self.show_message(
                "dialog-error-symbolic",
                "Calibration did not start",
                "The controller is not connected. Connect it, then try again.",
                true,
            );
        };
        *self.ctl.borrow_mut() = ctl.clone();
        // Marked before the reply: closing the window now must still end the session.
        self.session.set(Session::Starting);
        self.stack.set_visible_child_name("centering");
        // Its page may just have opened: a session would make the reading fail.
        let w = self.clone();
        ctl.when_idle(move |_| {
            if w.session.get() == Session::Starting {
                w.send_start();
            }
        });
    }

    fn send_start(self: &Rc<Self>) {
        let t = self.target.get();
        let c = self.centering.clone();
        self.job(
            vec![commands::calibrate_start(t)],
            move |p| {
                if p.stage.as_deref() == Some("centering") {
                    c.set_description(Some("Measuring the resting position. Do not touch the controller."));
                }
            },
            move |w, res| {
                let res = res.and_then(|v| commands::parse_calibrate_started(&v).map_err(RpcError::Transport));
                let (next, what) = w.session.get().start_replied(res.is_ok());
                w.session.set(next);
                match (what, res) {
                    (StartReply::Proceed, Ok(())) => w.show_moving(t),
                    (StartReply::Proceed, Err(e)) => w.show_error(&e),
                    // Closed while measuring: the daemon opened the session after the abort.
                    (StartReply::AbortOrphan, _) => w.job(vec![commands::calibrate_abort()], |_| {}, |_, _| {}),
                    (StartReply::Ignore, _) => {}
                }
            },
        );
    }

    fn show_moving(self: &Rc<Self>, t: CalTarget) {
        *self.cov.borrow_mut() = Coverage::default();
        self.sample.set(None);
        self.save_error.borrow_mut().take();
        self.started.set(Some(Instant::now()));
        self.moving.set_description(Some(&esc(movement_text(t))));
        self.stick_row.set_visible(t != CalTarget::Triggers);
        self.trigger_box.set_visible(t != CalTarget::Sticks);
        self.deadline.set(Some(Instant::now() + LIMIT));
        self.countdown.set_text(&countdown_text(LIMIT));
        self.refresh_progress();
        self.stack.set_visible_child_name("moving");
        self.watch_input();
        let w = Rc::downgrade(self);
        // Ends by itself once `deadline` is cleared (stop_timer) or the wizard is gone.
        glib::timeout_add_seconds_local(1, move || {
            let Some(w) = w.upgrade() else { return glib::ControlFlow::Break };
            w.on_tick()
        });
    }

    /// Subscribes to the positions for the drawing. They are drawn as they arrive: during
    /// calibration the controller may report unusual values.
    fn watch_input(self: &Rc<Self>) {
        let ctl = self.ctl.borrow().clone();
        let Ok((watch, rx)) = client::watch_input(&ctl.path, ctl.device_arg().as_deref()) else { return };
        *self.watch.borrow_mut() = Some(watch);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(s) = rx.recv().await {
                let Some(w) = w.upgrade() else { return };
                // A closed subscription (stop_timer) must not feed a later one.
                if w.watch.borrow().is_none() {
                    return;
                }
                w.take_sample(s);
            }
        });
    }

    fn take_sample(&self, s: Option<InputSample>) {
        if let Some(s) = s {
            self.cov.borrow_mut().feed(&s);
        }
        self.sample.set(s);
        self.areas.iter().for_each(|a| a.queue_draw());
        self.refresh_progress();
    }

    /// Progress text and Save: enabled only once what is calibrated reached the edge.
    fn refresh_progress(&self) {
        let t = self.target.get();
        let cov = self.cov.borrow();
        let open = self.session.get() == Session::Open;
        self.save_btn.set_sensitive(open && cov.can_save(t));
        let text = if let Some(e) = self.save_error.borrow().as_ref() {
            e.clone()
        } else if cov.feed_unavailable {
            "The live view is not available. Move everything fully, then choose Save.".to_owned()
        } else {
            let m = cov.missing(t);
            if m.is_empty() {
                "The full range was reached. Choose Save.".to_owned()
            } else {
                format!("Still to move all the way: {}.", m.join(", "))
            }
        };
        self.progress.set_text(&text);
    }

    /// One drawing area: 0 and 1 the sticks' circles, 2 and 3 the trigger bars.
    fn draw(&self, i: usize, area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: f64, h: f64) {
        let cov = self.cov.borrow();
        if i >= 2 {
            let v = self.sample.get().map(|s| if i == 2 { s.lt } else { s.rt });
            // Marks: the furthest press so far and the end.
            live::draw_bar_marks(area, cr, w, h, v, Some((cov.trigger_max[i - 2].min(1.0), 1.0)), None);
            return;
        }
        let Some(d) = live::stick_frame(area, cr, w, h) else { return };
        // The edge to reach, then the covered range per angular sector.
        live::circle(cr, &d, d.r * EDGE);
        cr.set_dash(&[4.0, 3.0], 0.0);
        cr.set_line_width(1.5);
        cr.set_source_rgba(d.fg.0, d.fg.1, d.fg.2, 0.55);
        let _ = cr.stroke();
        cr.set_dash(&[], 0.0);
        let at = |k: usize| {
            let a = (k as f64 + 0.5) / SECTORS as f64 * std::f64::consts::TAU - std::f64::consts::PI;
            let r = cov.sectors[i][k] * d.r;
            (d.cx + r * a.cos(), d.cy + r * a.sin())
        };
        if cov.stick_max[i] > 0.0 {
            for k in 0..SECTORS {
                let (x, y) = at(k);
                if k == 0 { cr.move_to(x, y) } else { cr.line_to(x, y) }
            }
            cr.close_path();
            cr.set_source_rgba(d.accent.0, d.accent.1, d.accent.2, 0.25);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(d.accent.0, d.accent.1, d.accent.2, 0.9);
            cr.set_line_width(1.5);
            let _ = cr.stroke();
        }
        if let Some(s) = self.sample.get() {
            live::stick_dot(cr, &d, if i == 0 { s.left } else { s.right });
        }
    }

    /// Screenshot helper: pretends the sticks and triggers moved.
    fn feed_demo(&self, step: &str) {
        let full = step == "moving-full";
        let turns = if full { SECTORS } else { SECTORS / 3 };
        for k in 0..turns {
            let a = (k as f64 + 0.5) / SECTORS as f64 * std::f64::consts::TAU;
            let r = if full { 1.0 } else { 0.6 };
            let s = InputSample {
                left: [r * a.cos(), r * a.sin()],
                right: [r * 0.9 * a.cos(), r * 0.9 * a.sin()],
                lt: if full { 1.0 } else { 0.4 },
                rt: if full { 0.95 } else { 0.0 },
                ..Default::default()
            };
            self.cov.borrow_mut().feed(&s);
            self.sample.set(Some(s));
        }
        self.areas.iter().for_each(|a| a.queue_draw());
        self.refresh_progress();
    }

    fn on_tick(self: &Rc<Self>) -> glib::ControlFlow {
        let Some(deadline) = self.deadline.get() else { return glib::ControlFlow::Break };
        if !self.ctl.borrow().connected.get() {
            self.stop_timer();
            self.session.set(Session::Idle);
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
                let silent = self.started.get().is_some_and(|t| t.elapsed() >= NO_FEED_AFTER);
                if silent && self.cov.borrow_mut().give_up_feed() {
                    self.refresh_progress();
                }
                glib::ControlFlow::Continue
            }
            _ => {
                self.stop_timer();
                self.session.set(Session::Idle);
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
        self.watch.borrow_mut().take();
    }

    fn save(self: &Rc<Self>) {
        self.save_btn.set_sensitive(false);
        self.save_error.borrow_mut().take();
        self.job(
            vec![commands::calibrate_save()],
            |_| {},
            |w, res| {
                match res {
                    Ok(v) if commands::parse_calibrate_saved(&v) => {
                        w.stop_timer();
                        w.session.set(Session::Idle);
                        let what = target_name(w.target.get());
                        w.show_message(
                            "object-select-symbolic",
                            "Calibration saved",
                            &format!("The {what} use the new calibration."),
                            false,
                        );
                        w.ctl.borrow().toast("Calibration saved.");
                    }
                    Ok(_) => {
                        w.stop_timer();
                        w.session.set(Session::Idle);
                        w.show_message(
                            "dialog-error-symbolic",
                            "Calibration not saved",
                            "The controller did not confirm saving. Try again.",
                            true,
                        );
                    }
                    Err(e) => {
                        // Shown in the wizard, not as a toast behind it that outlives it. The
                        // session may still be open (for example a timeout of the reply): Save
                        // stays available, and countdown and live view keep running.
                        *w.save_error.borrow_mut() = Some(format!("Not saved: {}", e.message()));
                        w.refresh_progress();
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
        let (next, abort) = self.session.get().closing();
        self.session.set(next);
        if abort {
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
    fn movement_text_names_only_what_is_calibrated() {
        assert!(movement_text(CalTarget::Triggers).contains("triggers"));
        assert!(!movement_text(CalTarget::Sticks).contains("triggers"));
    }

    fn sample(left: [f64; 2], right: [f64; 2], lt: f64, rt: f64) -> InputSample {
        InputSample { left, right, lt, rt, ..Default::default() }
    }

    /// Seen on the hardware: in the diagonals both axes report nearly 1.0, a radius of 1.41,
    /// and the drawn coverage spilled out of the stick's circle. The edge is the unit disc.
    #[test]
    fn coverage_stays_on_the_sticks_disc() {
        let mut c = Coverage::default();
        c.feed(&InputSample { left: [0.98, 0.98], right: [-1.0, -1.0], ..Default::default() });
        assert!(c.stick_max.iter().all(|m| *m <= 1.0), "{:?}", c.stick_max);
        assert!(c.sectors.iter().flatten().all(|r| *r <= 1.0));
    }

    /// Why: saving after no or little movement would store a calibration made from nothing.
    #[test]
    fn save_needs_both_sticks_and_both_triggers_at_the_edge() {
        let mut c = Coverage::default();
        assert!(!c.can_save(CalTarget::Both));
        c.feed(&sample([0.95, 0.0], [0.5, 0.0], 1.0, 1.0));
        assert_eq!(c.missing(CalTarget::Both), ["right stick"]);
        c.feed(&sample([0.0, 0.0], [0.0, -0.92], 0.0, 0.0));
        assert!(c.can_save(CalTarget::Both), "the furthest value counts, not the last one");
        // The edge is the furthest reach in any direction, also diagonally (0.7 / 0.7 is 0.99).
        let mut d = Coverage::default();
        d.feed(&sample([0.7, 0.7], [0.0, 0.0], 0.0, 0.0));
        assert_eq!(d.missing(CalTarget::Sticks), ["right stick"]);
    }

    #[test]
    fn only_the_calibrated_part_gates_save() {
        let mut c = Coverage::default();
        c.feed(&sample([1.0, 0.0], [0.0, 1.0], 0.2, 0.0));
        assert!(c.can_save(CalTarget::Sticks));
        assert!(!c.can_save(CalTarget::Triggers));
        assert_eq!(c.missing(CalTarget::Both), ["left trigger", "right trigger"]);
    }

    /// Unusual values (NaN, far out of range) must neither panic nor count as "reached" wrongly.
    #[test]
    fn odd_values_are_tolerated() {
        let mut c = Coverage::default();
        c.feed(&sample([f64::NAN, 0.0], [5.0, 5.0], f64::NAN, 0.0));
        assert_eq!(c.stick_max[0], 0.0);
        assert_eq!(c.stick_max[1], 1.0, "far out of range counts as the edge");
        assert_eq!(c.missing(CalTarget::Triggers), ["left trigger", "right trigger"]);
    }

    /// Without any stream the wizard must not make Save impossible, but only after it gave up.
    #[test]
    fn save_is_not_blocked_forever_without_a_stream() {
        let mut c = Coverage::default();
        assert!(!c.can_save(CalTarget::Both));
        assert!(c.give_up_feed());
        assert!(c.can_save(CalTarget::Both));
        let mut c = Coverage::default();
        c.feed(&sample([0.0; 2], [0.0; 2], 0.0, 0.0));
        assert!(!c.give_up_feed(), "a stream that delivers must keep gating");
    }

    /// Why: closing during "Measuring the resting position" used to leave the session open on the
    /// daemon for up to 120 s.
    #[test]
    fn closing_while_starting_aborts_and_a_late_reply_is_not_followed() {
        let (s, abort) = Session::Starting.closing();
        assert_eq!((s, abort), (Session::Idle, true));
        // The daemon answers after all: the session exists there, so it is ended, not shown.
        assert_eq!(s.start_replied(true), (Session::Idle, StartReply::AbortOrphan));
        assert_eq!(s.start_replied(false), (Session::Idle, StartReply::Ignore));
        // Normal course.
        assert_eq!(Session::Starting.start_replied(true), (Session::Open, StartReply::Proceed));
        assert_eq!(Session::Starting.start_replied(false), (Session::Idle, StartReply::Proceed));
        assert_eq!(Session::Open.closing(), (Session::Idle, true));
        assert_eq!(Session::Idle.closing(), (Session::Idle, false));
    }
}
