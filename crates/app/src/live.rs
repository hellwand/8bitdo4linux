//! Live view of the Sticks & Triggers page (#17): per stick a circle with the current position as
//! a dot and the dead zone and outer limit as rings, per trigger a bar with its start and end
//! marks. The solid rings and marks are the ACTIVE profile's saved values (what the dot follows);
//! the sliders' values are drawn dashed as "pending" only where they differ (unsaved or another
//! profile). Positions come from the daemon's `input watch`, subscribed only while one of these
//! widgets is mapped (page visible, window shown). They are what games see: the controller applies
//! the ACTIVE profile's dead zone and outer limit in firmware, so the caption names that profile and
//! says so when another one is being edited.
//!
//! The pictures of the Buttons page (#99) and the Overview (#147) light up what is held in the same
//! way: the result of the active profile's mapping, which is all that the controller reports.

use crate::art::{ACCENT_DARK, ACCENT_LIGHT, Art, Pressed};
use crate::client::{self, InputSample, InputWatch};
use crate::device::Ctl;
use crate::macro_steps::key_bit;
use crate::model;
use adw::prelude::*;
use eightbitdo_proto::profile::{Button, Slot};
use gtk::{cairo, glib};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub struct Live(Rc<State>);

/// The picture that lights up, and what turns it to a button that it does not show.
type Picture = (Art, Box<dyn Fn(Button)>);

struct State {
    ctl: Weak<Ctl>,
    /// Latest position; `None` while not subscribed or the controller is not connected.
    sample: Cell<Option<InputSample>>,
    areas: RefCell<Vec<gtk::DrawingArea>>,
    captions: RefCell<Vec<(gtk::Label, Caption)>>,
    picture: RefCell<Option<Picture>>,
    mapped: Cell<u32>,
    watch: RefCell<Option<InputWatch>>,
    /// Counts subscriptions, so a closed one cannot overwrite the samples of its successor.
    generation: Cell<u64>,
}

/// Which profile the controller uses, as far as the app knows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Active<'a> {
    /// The profile list is not read yet.
    Unknown,
    /// "No profile": the controller's built-in factory settings.
    None,
    Slot(&'a str),
}

/// Its text: live or not, the active profile, whether that is the edited one, unsaved changes.
type Caption = fn(bool, Active, bool, bool) -> String;

/// The caption under each live view: whose settings the dot reflects. `dirty`: the edited profile
/// has unsaved changes (they reach the controller only with Apply).
fn caption(live: bool, active: Active, editing_active: bool, dirty: bool) -> String {
    let text = match (live, active) {
        (false, _) => return "No live input from the controller.".into(),
        (true, Active::Unknown) => "Live, as games see it with the active profile.".into(),
        (true, Active::None) => {
            "Live, as games see it with the factory default (no profile active), not the profile you are editing."
                .into()
        }
        (true, Active::Slot(a)) if editing_active => format!("Live, as games see it with {a}, the active profile."),
        (true, Active::Slot(a)) => {
            format!("Live, as games see it with the active profile, {a}, not the one you are editing.")
        }
    };
    if dirty && editing_active {
        format!("{text} It shows the saved settings until you apply your changes.")
    } else {
        text
    }
}

/// The caption under the picture of the Buttons page.
fn pressed_caption(live: bool, active: Active, editing_active: bool, dirty: bool) -> String {
    if !live {
        return "No live input from the controller.".into();
    }
    let which = match active {
        _ if editing_active && dirty => " Your changes count once they are applied.".into(),
        Active::Slot(a) if !editing_active => format!(" This is {a}, the active profile, not the one you are editing."),
        Active::None => " No profile is active, so this is the factory default.".into(),
        _ => String::new(),
    };
    format!(
        "Press a button on the controller: what it acts as lights up, not the button itself. Share and disabled buttons stay dark.{which}"
    )
}

/// The caption under the picture of the Motion page. The controller reports the stick only, not what moved it.
fn motion_caption(live: bool, active: Active, editing_active: bool, dirty: bool) -> String {
    if !live {
        return "No live input from the controller.".into();
    }
    let which = match active {
        _ if editing_active && dirty => " Your changes count once they are applied.".into(),
        Active::Slot(a) if !editing_active => format!(" This is {a}, the active profile, not the one you are editing."),
        Active::None => " No profile is active, so motion control is off.".into(),
        _ => String::new(),
    };
    format!(
        "Use the activation button and tilt the controller: the stick moves here as games see it, also when you move it by hand.{which}"
    )
}

/// The caption under the picture of the Overview. No profile is edited there.
fn overview_caption(live: bool, active: Active, _: bool, _: bool) -> String {
    if !live {
        return "No live input from the controller.".into();
    }
    let which = match active {
        Active::Slot(a) => format!("This is the mapping of {a}, the active profile."),
        Active::None => "No profile is active, so this is the factory default.".into(),
        Active::Unknown => "This is the mapping of the active profile.".into(),
    };
    format!(
        "Press a button on the controller: what it acts as lights up, not the button itself. P1, P2, L4 and R4 \
         show up as what they are mapped to. Share and disabled buttons stay dark. {which}"
    )
}

/// The caption under the picture of a controller in D-input mode.
fn dinput_caption(live: bool, _: Active, _: bool, _: bool) -> String {
    if !live {
        return "No live input from the controller.".into();
    }
    "Press a button on the controller: what it acts as lights up. P1, P2, L4 and R4 light up only while \
     their function is \"Disabled\"."
        .into()
}

/// Less than this is a trigger or a stick at rest.
const REST: f64 = 0.05;

/// What a sample lights up in the picture. The controller names functions, not keys: each lights the
/// button that has it by default. Share is missing: the daemon knows no input event for it.
fn pressed(s: &InputSample) -> Pressed {
    let amount = |b: Button| match b {
        Button::Lt => s.lt,
        Button::Rt => s.rt,
        Button::Home => f64::from(u8::from(s.home)),
        Button::P1 => f64::from(u8::from(s.extra[0])),
        Button::P2 => f64::from(u8::from(s.extra[1])),
        Button::P3 => f64::from(u8::from(s.extra[2])),
        Button::P4 => f64::from(u8::from(s.extra[3])),
        b => f64::from(u8::from(s.keys & key_bit(model::default_output(b)) != 0)),
    };
    Pressed {
        buttons: Button::ALL.into_iter().map(|b| (b, amount(b).min(1.0))).filter(|(_, a)| *a > REST).collect(),
        sticks: [s.left, s.right].map(|[x, y]| (x.hypot(y) > REST).then_some([x, y])),
    }
}

/// Smallest live circle (px); it grows with the width of its column up to [`MAX_CIRCLE`].
const MIN_CIRCLE: i32 = 110;
const MAX_CIRCLE: i32 = 300;

fn circle_height(width: i32) -> i32 {
    (width * 2 / 3).clamp(MIN_CIRCLE, MAX_CIRCLE)
}

/// How far a slider is along its range (0..1): the radius of a ring, the place of a mark.
fn frac(s: &gtk::Scale) -> f64 {
    let a = s.adjustment();
    if a.upper() > a.lower() { (s.value() - a.lower()) / (a.upper() - a.lower()) } else { 0.0 }
}

/// The value pairs (dead zone, outer limit; 0..1 of the range) a ring or a trigger bar shows.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rings {
    /// The active profile's saved values; `None` when the controller's values are not known
    /// (no profile active, list not read).
    saved: Option<(f64, f64)>,
    /// The sliders' values, drawn dashed; `None` when they equal `saved`.
    pending: Option<(f64, f64)>,
}

/// Why: the dot is what the controller does NOW (saved values of the active profile); a ring that
/// follows the sliders would promise a range the dot does not obey. Pending is drawn only when it
/// differs, so an untouched page shows one ring, not two on top of each other.
/// Of a pending pair only the values that differ from the saved ones are drawn.
fn differing(saved: Option<(f64, f64)>, pending: (f64, f64)) -> [Option<f64>; 2] {
    let d = |s: Option<f64>, p: f64| if s.is_some_and(|s| (s - p).abs() < 1e-6) { None } else { Some(p) };
    [d(saved.map(|s| s.0), pending.0), d(saved.map(|s| s.1), pending.1)]
}

fn ring_plan(saved: Option<(f64, f64)>, edited: (f64, f64)) -> Rings {
    const SAME: f64 = 1e-6;
    let same = |s: (f64, f64)| (s.0 - edited.0).abs() < SAME && (s.1 - edited.1).abs() < SAME;
    Rings { saved, pending: if saved.is_some_and(same) { None } else { Some(edited) } }
}

impl Live {
    pub fn new(ctl: &Rc<Ctl>) -> Live {
        let st = Rc::new(State {
            ctl: Rc::downgrade(ctl),
            sample: Cell::new(None),
            areas: RefCell::new(Vec::new()),
            captions: RefCell::new(Vec::new()),
            picture: RefCell::new(None),
            mapped: Cell::new(0),
            watch: RefCell::new(None),
            generation: Cell::new(0),
        });
        // The device page owns the state through this listener; the widgets only hold weak refs.
        let keep = st.clone();
        ctl.listeners.borrow_mut().push(Box::new(move |_| {
            keep.areas.borrow().iter().for_each(|a| a.queue_draw());
            keep.update_captions();
            // The controller came back while the page is open.
            if keep.mapped.get() > 0 && keep.watch.borrow().is_none() {
                keep.subscribe();
            }
        }));
        let w = Rc::downgrade(&st);
        ctl.chrome_listeners.borrow_mut().push(Box::new(move || {
            if let Some(st) = w.upgrade() {
                st.update_captions();
            }
        }));
        Live(st)
    }

    /// The circle of one stick, as the first row of its group.
    pub fn stick(&self, dead: &gtk::Scale, limit: &gtk::Scale, right: bool) -> adw::PreferencesRow {
        // The circle grows with its column: an area as high as two thirds of the width.
        let area =
            gtk::DrawingArea::builder().content_width(MIN_CIRCLE).content_height(MIN_CIRCLE).hexpand(true).build();
        area.connect_resize(|a, w, _| {
            let h = circle_height(w);
            if h != a.content_height() {
                // Not during the allocation that reported the width.
                let a = a.clone();
                glib::idle_add_local_once(move || a.set_content_height(h));
            }
        });
        let (d, l, w) = (dead.clone(), limit.clone(), Rc::downgrade(&self.0));
        area.set_draw_func(move |a, cr, wd, ht| {
            let pos = w.upgrade().and_then(|st| st.sample.get()).map(|s| if right { s.right } else { s.left });
            let saved = w.upgrade().and_then(|st| {
                st.saved_ranges(|p| {
                    if right {
                        (p.sticks.right_start, p.sticks.right_end)
                    } else {
                        (p.sticks.left_start, p.sticks.left_end)
                    }
                })
            });
            let saved = saved.map(|(s, e)| (s / d.adjustment().upper(), e / l.adjustment().upper()));
            draw_stick(a, cr, f64::from(wd), f64::from(ht), pos, ring_plan(saved, (frac(&d), frac(&l))));
        });
        self.follow(&[dead, limit], &area);
        self.row(&area, if right { "Live position of the right stick" } else { "Live position of the left stick" })
    }

    /// The bars of both triggers, from the sliders [LT start, LT end, RT start, RT end].
    pub fn triggers(&self, scales: [&gtk::Scale; 4]) -> adw::PreferencesRow {
        let grid = gtk::Grid::builder().column_spacing(12).row_spacing(10).build();
        for (i, name) in ["LT", "RT"].into_iter().enumerate() {
            let area = gtk::DrawingArea::builder().content_height(14).hexpand(true).valign(gtk::Align::Center).build();
            let (s, e, w) = (scales[2 * i].clone(), scales[2 * i + 1].clone(), Rc::downgrade(&self.0));
            area.set_draw_func(move |a, cr, wd, ht| {
                let v = w.upgrade().and_then(|st| st.sample.get()).map(|x| if i == 0 { x.lt } else { x.rt });
                let saved = w.upgrade().and_then(|st| {
                    st.saved_ranges(|p| {
                        if i == 0 {
                            (p.triggers.lt_start, p.triggers.lt_end)
                        } else {
                            (p.triggers.rt_start, p.triggers.rt_end)
                        }
                    })
                });
                let saved = saved.map(|(a, b)| (a / s.adjustment().upper(), b / e.adjustment().upper()));
                draw_bar(a, cr, f64::from(wd), f64::from(ht), v, ring_plan(saved, (frac(&s), frac(&e))));
            });
            self.follow(&[scales[2 * i], scales[2 * i + 1]], &area);
            grid.attach(&gtk::Label::builder().label(name).css_classes(["caption-heading"]).build(), 0, i as i32, 1, 1);
            grid.attach(&area, 1, i as i32, 1, 1);
        }
        self.row(&grid, "Live position of the triggers")
    }

    /// Redraws `area` when a slider moves; subscribes while it is mapped.
    fn follow(&self, scales: &[&gtk::Scale], area: &gtk::DrawingArea) {
        for s in scales {
            let a = area.clone();
            s.connect_value_changed(move |_| a.queue_draw());
        }
        self.while_mapped(area);
        self.0.areas.borrow_mut().push(area.clone());
    }

    /// Lights up in `art` what is held while it is visible; `turn` gets a pressed button that its view
    /// does not have.
    pub fn picture(&self, art: &Art, turn: impl Fn(Button) + 'static) {
        self.while_mapped(&art.area);
        *self.0.picture.borrow_mut() = Some((art.clone(), Box::new(turn)));
    }

    fn while_mapped(&self, area: &gtk::DrawingArea) {
        let w = Rc::downgrade(&self.0);
        area.connect_map(move |_| {
            if let Some(st) = w.upgrade() {
                st.mapped.set(st.mapped.get() + 1);
                if st.mapped.get() == 1 {
                    st.subscribe();
                }
            }
        });
        let w = Rc::downgrade(&self.0);
        area.connect_unmap(move |_| {
            if let Some(st) = w.upgrade() {
                st.mapped.set(st.mapped.get().saturating_sub(1));
                if st.mapped.get() == 0 {
                    st.unsubscribe();
                }
            }
        });
    }

    fn row(&self, child: &impl IsA<gtk::Widget>, label: &str) -> adw::PreferencesRow {
        let bin =
            adw::Bin::builder().margin_top(8).margin_bottom(8).margin_start(12).margin_end(12).child(child).build();
        let row = adw::PreferencesRow::builder().activatable(false).selectable(false).child(&bin).build();
        row.upcast_ref::<gtk::Widget>().update_property(&[gtk::accessible::Property::Label(label)]);
        row
    }

    /// The one caption of the page: whose settings the live views reflect.
    pub fn caption(&self) -> gtk::Widget {
        let label = gtk::Label::builder().wrap(true).xalign(0.0).hexpand(true).css_classes(["dim-label"]).build();
        let line = gtk::Box::builder().spacing(12).build();
        line.append(&gtk::Image::from_icon_name("find-location-symbolic"));
        line.append(&label);
        self.caption_in(label, caption);
        line.upcast()
    }

    /// The caption of [`Live::picture`].
    pub fn picture_caption(&self, label: &gtk::Label) {
        self.caption_in(label.clone(), pressed_caption);
    }

    pub fn motion_caption(&self, label: &gtk::Label) {
        self.caption_in(label.clone(), motion_caption);
    }

    pub fn overview_caption(&self, label: &gtk::Label) {
        self.caption_in(label.clone(), overview_caption);
    }

    pub fn dinput_caption(&self, label: &gtk::Label) {
        self.caption_in(label.clone(), dinput_caption);
    }

    fn caption_in(&self, label: gtk::Label, text: Caption) {
        self.0.captions.borrow_mut().push((label, text));
        self.0.update_captions();
    }
}

impl State {
    fn subscribe(self: &Rc<Self>) {
        let Some(ctl) = self.ctl.upgrade().filter(|c| c.connected.get() || c.dinput.get()) else { return };
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let Ok((watch, rx)) = client::watch_input(&ctl.path, ctl.device_arg().as_deref()) else { return };
        *self.watch.borrow_mut() = Some(watch);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(s) = rx.recv().await {
                match w.upgrade() {
                    Some(st) if st.generation.get() == generation => st.show(s),
                    _ => return,
                }
            }
            if let Some(st) = w.upgrade().filter(|st| st.generation.get() == generation) {
                st.watch.borrow_mut().take();
                st.show(None);
            }
        });
    }

    /// (dead zone, outer limit) as the controller has them now: the active profile's saved values.
    /// `None` with no profile or before the list is read.
    fn saved_ranges(&self, pick: impl Fn(&Slot) -> (u8, u8)) -> Option<(f64, f64)> {
        let (s, e) = pick(&self.ctl.upgrade()?.known.active_profile()?);
        Some((f64::from(s), f64::from(e)))
    }

    fn unsubscribe(&self) {
        self.generation.set(self.generation.get() + 1);
        self.watch.borrow_mut().take();
        self.show(None);
    }

    fn show(&self, s: Option<InputSample>) {
        let changed = self.sample.get().is_some() != s.is_some();
        self.sample.set(s);
        self.areas.borrow().iter().for_each(|a| a.queue_draw());
        if let Some((art, turn)) = self.picture.borrow().as_ref()
            && let Some(b) = art.set_pressed(s.as_ref().map(pressed).unwrap_or_default())
        {
            turn(b);
        }
        if changed {
            self.update_captions();
        }
    }

    fn update_captions(&self) {
        let Some(ctl) = self.ctl.upgrade() else { return };
        let title = ctl.active_name().unwrap_or_default();
        let active = match (ctl.known.active(), title.is_empty()) {
            (_, true) => Active::Unknown,
            (None, _) => Active::None,
            (Some(_), _) => Active::Slot(&title),
        };
        let editing_active = ctl.known.active() == Some(ctl.slot());
        for (label, text) in self.captions.borrow().iter() {
            label.set_text(&text(self.sample.get().is_some(), active, editing_active, ctl.any_dirty()));
        }
    }
}

fn rgba(cr: &cairo::Context, c: (f64, f64, f64), a: f64) {
    cr.set_source_rgba(c.0, c.1, c.2, a);
}

fn colours(area: &gtk::DrawingArea) -> ((f64, f64, f64), (f64, f64, f64)) {
    let fg = area.color();
    let dark = adw::StyleManager::default().is_dark();
    ((f64::from(fg.red()), f64::from(fg.green()), f64::from(fg.blue())), if dark { ACCENT_DARK } else { ACCENT_LIGHT })
}

/// Where a stick circle is drawn: centre, radius and the two colours.
#[derive(Clone, Copy)]
pub(crate) struct Disc {
    pub cx: f64,
    pub cy: f64,
    pub r: f64,
    pub fg: (f64, f64, f64),
    pub accent: (f64, f64, f64),
}

/// Gate circle and crosshair; `None` if the area is too small to draw.
pub(crate) fn stick_frame(area: &gtk::DrawingArea, cr: &cairo::Context, w: f64, h: f64) -> Option<Disc> {
    let (fg, accent) = colours(area);
    let r = w.min(h) / 2.0 - 8.0;
    if r <= 0.0 {
        return None;
    }
    let d = Disc { cx: w / 2.0, cy: h / 2.0, r, fg, accent };
    circle(cr, &d, r);
    rgba(cr, fg, 0.05);
    let _ = cr.fill_preserve();
    rgba(cr, fg, 0.35);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    cr.move_to(d.cx - r, d.cy);
    cr.line_to(d.cx + r, d.cy);
    cr.move_to(d.cx, d.cy - r);
    cr.line_to(d.cx, d.cy + r);
    rgba(cr, fg, 0.12);
    let _ = cr.stroke();
    Some(d)
}

pub(crate) fn circle(cr: &cairo::Context, d: &Disc, rad: f64) {
    cr.new_sub_path();
    cr.arc(d.cx, d.cy, rad, 0.0, std::f64::consts::TAU);
}

/// The position dot (`x`, `y` in -1..1 of the radius).
pub(crate) fn stick_dot(cr: &cairo::Context, d: &Disc, [x, y]: [f64; 2]) {
    // Diagonals report up to 1.41: keep the dot on the stick's disc.
    let k = x.hypot(y).max(1.0);
    let (x, y) = (x / k, y / k);
    cr.new_sub_path();
    cr.arc(d.cx + x * d.r, d.cy + y * d.r, 6.0, 0.0, std::f64::consts::TAU);
    rgba(cr, d.accent, 1.0);
    let _ = cr.fill_preserve();
    let bg = if adw::StyleManager::default().is_dark() { 0.15 } else { 1.0 };
    cr.set_source_rgb(bg, bg, bg);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
}

/// Saved rings solid (outer limit as a line, dead zone as a disc), pending rings dashed in the
/// accent colour on top, then the position dot.
fn draw_stick(area: &gtk::DrawingArea, cr: &cairo::Context, w: f64, h: f64, pos: Option<[f64; 2]>, rings: Rings) {
    let Some(d) = stick_frame(area, cr, w, h) else { return };
    if let Some((dead, limit)) = rings.saved {
        circle(cr, &d, d.r * limit);
        rgba(cr, d.fg, 0.55);
        cr.set_line_width(1.5);
        let _ = cr.stroke();
        circle(cr, &d, d.r * dead);
        rgba(cr, d.fg, 0.10);
        let _ = cr.fill_preserve();
        rgba(cr, d.fg, 0.55);
        let _ = cr.stroke();
    }
    if let Some((dead, limit)) = rings.pending {
        cr.set_dash(&[4.0, 3.0], 0.0);
        cr.set_line_width(1.5);
        rgba(cr, d.accent, 0.9);
        for rad in differing(rings.saved, (dead, limit)).into_iter().flatten() {
            circle(cr, &d, d.r * rad);
            let _ = cr.stroke();
        }
        cr.set_dash(&[], 0.0);
    }
    if let Some(p) = pos {
        stick_dot(cr, &d, p);
    }
}

/// Track, fill up to the value, saved marks solid, pending marks dashed in the accent colour.
pub(crate) fn draw_bar_marks(
    area: &gtk::DrawingArea,
    cr: &cairo::Context,
    w: f64,
    h: f64,
    v: Option<f64>,
    saved: Option<(f64, f64)>,
    pending: Option<(f64, f64)>,
) {
    let (fg, accent) = colours(area);
    let rad = h / 2.0;
    let pill = |x1: f64| {
        cr.new_sub_path();
        cr.arc(rad, rad, rad, std::f64::consts::FRAC_PI_2, 3.0 * std::f64::consts::FRAC_PI_2);
        cr.arc(x1.max(2.0 * rad) - rad, rad, rad, -std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2);
        cr.close_path();
    };
    pill(w);
    rgba(cr, fg, 0.10);
    let _ = cr.fill();
    if let Some(v) = v.filter(|v| *v > 0.0) {
        pill(w * v);
        rgba(cr, accent, 1.0);
        let _ = cr.fill();
    }
    let lines = |m: (f64, f64)| {
        for m in [m.0, m.1] {
            let x = (w * m).clamp(1.0, w - 1.0);
            cr.move_to(x, 0.0);
            cr.line_to(x, h);
        }
    };
    cr.set_line_width(2.0);
    if let Some(m) = saved {
        lines(m);
        rgba(cr, fg, 0.7);
        let _ = cr.stroke();
    }
    if let Some(m) = pending {
        for v in differing(saved, m).into_iter().flatten() {
            let x = (w * v).clamp(1.0, w - 1.0);
            cr.move_to(x, 0.0);
            cr.line_to(x, h);
        }
        cr.set_dash(&[3.0, 2.0], 0.0);
        rgba(cr, accent, 0.9);
        let _ = cr.stroke();
        cr.set_dash(&[], 0.0);
    }
}

fn draw_bar(area: &gtk::DrawingArea, cr: &cairo::Context, w: f64, h: f64, v: Option<f64>, rings: Rings) {
    draw_bar_marks(area, cr, w, h, v, rings.saved, rings.pending);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dot shows the firmware's output with the ACTIVE profile; when another profile is being
    /// edited the caption must say so, or a user tunes the wrong slot by what he sees.
    #[test]
    fn caption_names_the_active_profile_and_warns_when_editing_another() {
        let same = caption(true, Active::Slot("Profile 1: GTA"), true, false);
        assert_eq!(same, "Live, as games see it with Profile 1: GTA, the active profile.");
        let other = caption(true, Active::Slot("Profile 1: GTA"), false, false);
        assert!(other.contains("Profile 1: GTA") && other.contains("not the one you are editing"));
        assert_eq!(caption(false, Active::Slot("Profile 1"), true, false), "No live input from the controller.");
    }

    /// "No profile" cannot be edited: the dot then shows the factory settings, never the edited slot.
    #[test]
    fn caption_for_no_profile_names_the_factory_default() {
        let t = caption(true, Active::None, false, false);
        assert!(t.contains("factory default") && t.contains("not the profile you are editing"));
    }

    /// Unsaved slider values are not on the controller yet; the dot must not be read as showing them.
    #[test]
    fn caption_says_the_live_view_shows_saved_values_while_edits_are_unsaved() {
        let t = caption(true, Active::Slot("Profile 1"), true, true);
        assert!(t.contains("saved settings until you apply"));
        // Editing another profile: the dot never shows it, saved or not; no extra sentence.
        assert!(!caption(true, Active::Slot("Profile 1"), false, true).contains("apply"));
    }

    /// Why: the controller names functions. A key that lights up although it was not reported, or a Home that
    /// is lost because macros have no code for it, would show the wrong button.
    #[test]
    fn a_reported_function_lights_the_button_that_has_it_by_default() {
        let event = |s: &str| {
            let line = format!(r#"{{"event":"input","device":"A","connected":true,{s}}}"#);
            match client::parse_line(&line).unwrap() {
                client::Frame::Input(Some(s)) => pressed(&s),
                f => panic!("{f:?}"),
            }
        };
        let rest = r#""left":[0.0,0.01],"right":[0.0,0.0],"lt":0.0,"rt":0.004"#;
        assert_eq!(event(&format!(r#"{rest},"buttons":[]"#)), Pressed::default());
        let all = [
            ("A", Button::A),
            ("B", Button::B),
            ("X", Button::X),
            ("Y", Button::Y),
            ("LB", Button::Lb),
            ("RB", Button::Rb),
            ("Select", Button::Select),
            ("Start", Button::Start),
            ("Home", Button::Home),
            ("L3", Button::L3),
            ("R3", Button::R3),
            ("Up", Button::Up),
            ("Down", Button::Down),
            ("Left", Button::Left),
            ("Right", Button::Right),
            // Only in D-input mode. P1 is the right paddle.
            ("P1", Button::P1),
            ("P2", Button::P2),
            ("L4", Button::P3),
            ("R4", Button::P4),
        ];
        for (name, b) in all {
            assert_eq!(event(&format!(r#"{rest},"buttons":["{name}"]"#)).buttons, [(b, 1.0)], "{name}");
        }
        let p = event(r#""left":[0.0,-1.0],"right":[0.0,0.0],"lt":0.4,"rt":1.0,"buttons":[]"#);
        assert_eq!((p.buttons, p.sticks), (vec![(Button::Lt, 0.4), (Button::Rt, 1.0)], [Some([0.0, -1.0]), None]));
    }

    /// What lights up belongs to the active profile as it is saved: anyone who tries out another mapping
    /// has to know.
    #[test]
    fn the_picture_says_whose_mapping_it_shows() {
        let (a, other) = (Active::Slot("Profile 1: GTA"), "Profile 1: GTA, the active profile, not the one");
        let same = pressed_caption(true, a, true, false);
        assert!(same.contains("what it acts as") && !same.contains("Profile 1"));
        assert!(same.contains("Share"), "it is not reported: dark must not look like disabled");
        assert!(pressed_caption(true, a, true, true).contains("once they are applied"));
        assert!(pressed_caption(true, a, false, true).contains(other));
        assert!(pressed_caption(true, Active::None, false, false).contains("factory default"));
        assert_eq!(pressed_caption(false, a, true, false), "No live input from the controller.");
    }

    /// On the Overview nothing is edited: a text about "the one you are editing" would send the user looking
    /// for it. Whose mapping it is still has to be said, or a paddle that lights up A looks broken.
    #[test]
    fn the_overview_names_the_active_profile_and_no_edited_one() {
        for (active, which) in [
            (Active::Slot("Profile 1: GTA"), "Profile 1: GTA, the active profile"),
            (Active::None, "factory default"),
            (Active::Unknown, "the active profile"),
        ] {
            let t = overview_caption(true, active, false, false);
            assert!(t.contains(which) && t.contains("P1, P2, L4 and R4") && !t.contains("edit"), "{t}");
        }
        assert_eq!(overview_caption(false, Active::None, false, false), "No live input from the controller.");
    }

    /// The dot follows the saved values; a ring that follows the sliders would promise a range the
    /// dot does not obey. Pending rings appear only where the sliders differ from what is saved.
    #[test]
    fn pending_ring_only_where_edit_differs_from_saved() {
        let r = ring_plan(Some((0.1, 0.9)), (0.1, 0.9));
        assert_eq!((r.saved, r.pending), (Some((0.1, 0.9)), None));
        let r = ring_plan(Some((0.1, 0.9)), (0.2, 0.9));
        assert_eq!((r.saved, r.pending), (Some((0.1, 0.9)), Some((0.2, 0.9))));
        // No profile active: nothing is known to be saved, the edit is only a pending value.
        let r = ring_plan(None, (0.1, 0.9));
        assert_eq!((r.saved, r.pending), (None, Some((0.1, 0.9))));
    }

    /// A pair differing in one value must not draw the other one dashed on top of its solid ring.
    #[test]
    fn only_the_differing_value_is_drawn_pending() {
        assert_eq!(differing(Some((0.1, 0.9)), (0.1, 0.8)), [None, Some(0.8)]);
        assert_eq!(differing(Some((0.1, 0.9)), (0.2, 0.8)), [Some(0.2), Some(0.8)]);
        assert_eq!(differing(None, (0.1, 0.9)), [Some(0.1), Some(0.9)]);
    }
}
