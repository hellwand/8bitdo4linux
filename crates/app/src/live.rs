//! Live view of the Sticks & Triggers page (#17): per stick a circle with the current position as
//! a dot and the page's dead zone and outer limit as rings, per trigger a bar with its start and end
//! marks. Positions come from the daemon's `input watch`, subscribed only while one of these
//! widgets is mapped (page visible, window shown). They are what games see: the controller applies
//! the ACTIVE profile's dead zone and outer limit in firmware, so the caption names that profile and
//! says so when another one is being edited.

use crate::art::{ACCENT_DARK, ACCENT_LIGHT};
use crate::client::{self, InputSample, InputWatch};
use crate::device::Ctl;
use crate::model;
use adw::prelude::*;
use gtk::{cairo, glib};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub struct Live(Rc<State>);

struct State {
    ctl: Weak<Ctl>,
    /// Latest position; `None` while not subscribed or the controller is not connected.
    sample: Cell<Option<InputSample>>,
    areas: RefCell<Vec<gtk::DrawingArea>>,
    captions: RefCell<Vec<gtk::Label>>,
    mapped: Cell<u32>,
    watch: RefCell<Option<InputWatch>>,
    /// Counts subscriptions, so a closed one cannot overwrite the samples of its successor.
    generation: Cell<u64>,
}

/// The caption under each live view: whose settings the dot reflects.
fn caption(live: bool, active: Option<&str>, editing_active: bool) -> String {
    match (live, active) {
        (false, _) => "No live input from the controller.".into(),
        (true, None) => "Live, as games see it with the active profile.".into(),
        (true, Some(a)) if editing_active => format!("Live, as games see it with {a}, the active profile."),
        (true, Some(a)) => format!("Live, as games see it with the active profile, {a}, not the one you are editing."),
    }
}

/// How far a slider is along its range (0..1): the radius of a ring, the place of a mark.
fn frac(s: &gtk::Scale) -> f64 {
    let a = s.adjustment();
    if a.upper() > a.lower() { (s.value() - a.lower()) / (a.upper() - a.lower()) } else { 0.0 }
}

impl Live {
    pub fn new(ctl: &Rc<Ctl>) -> Live {
        let st = Rc::new(State {
            ctl: Rc::downgrade(ctl),
            sample: Cell::new(None),
            areas: RefCell::new(Vec::new()),
            captions: RefCell::new(Vec::new()),
            mapped: Cell::new(0),
            watch: RefCell::new(None),
            generation: Cell::new(0),
        });
        // The device page owns the state through this listener; the widgets only hold weak refs.
        let keep = st.clone();
        ctl.listeners.borrow_mut().push(Box::new(move |_| keep.update_captions()));
        Live(st)
    }

    /// The circle of one stick, as the first row of its group.
    pub fn stick(&self, dead: &gtk::Scale, limit: &gtk::Scale, right: bool) -> adw::PreferencesRow {
        let area =
            gtk::DrawingArea::builder().content_width(160).content_height(160).halign(gtk::Align::Center).build();
        let (d, l, w) = (dead.clone(), limit.clone(), Rc::downgrade(&self.0));
        area.set_draw_func(move |a, cr, wd, ht| {
            let pos = w.upgrade().and_then(|st| st.sample.get()).map(|s| if right { s.right } else { s.left });
            draw_stick(a, cr, f64::from(wd), f64::from(ht), pos, frac(&d), frac(&l));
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
                draw_bar(a, cr, f64::from(wd), f64::from(ht), v, frac(&s), frac(&e));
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
        self.0.areas.borrow_mut().push(area.clone());
    }

    fn row(&self, child: &impl IsA<gtk::Widget>, label: &str) -> adw::PreferencesRow {
        let caption = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["caption", "dim-label"])
            .build();
        let col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(12)
            .margin_bottom(10)
            .margin_start(12)
            .margin_end(12)
            .build();
        col.append(child);
        col.append(&caption);
        self.0.captions.borrow_mut().push(caption);
        self.0.update_captions();
        let row = adw::PreferencesRow::builder().activatable(false).selectable(false).child(&col).build();
        row.upcast_ref::<gtk::Widget>().update_property(&[gtk::accessible::Property::Label(label)]);
        row
    }
}

impl State {
    fn subscribe(self: &Rc<Self>) {
        let Some(ctl) = self.ctl.upgrade() else { return };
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
                st.show(None);
            }
        });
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
        if changed {
            self.update_captions();
        }
    }

    fn update_captions(&self) {
        let Some(ctl) = self.ctl.upgrade() else { return };
        let (active, editing_active) = match ctl.list.borrow().as_ref() {
            None => (None, false),
            Some(l) if l.cur_slot < 3 => {
                let i = usize::from(l.cur_slot);
                let name = l.slots.get(i).and_then(|s| s.name.as_deref());
                (Some(model::slot_title(i, name, true)), i == ctl.slot.get())
            }
            Some(_) => (Some("no profile (factory defaults)".to_owned()), false),
        };
        let text = caption(self.sample.get().is_some(), active.as_deref(), editing_active);
        self.captions.borrow().iter().for_each(|c| c.set_text(&text));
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

/// Gate circle, crosshair, outer-limit ring (dashed), dead-zone disc, position dot.
fn draw_stick(
    area: &gtk::DrawingArea,
    cr: &cairo::Context,
    w: f64,
    h: f64,
    pos: Option<[f64; 2]>,
    dead: f64,
    limit: f64,
) {
    let (fg, accent) = colours(area);
    let r = w.min(h) / 2.0 - 8.0;
    if r <= 0.0 {
        return;
    }
    let (cx, cy) = (w / 2.0, h / 2.0);
    let circle = |rad: f64| {
        cr.new_sub_path();
        cr.arc(cx, cy, rad, 0.0, std::f64::consts::TAU);
    };
    circle(r);
    rgba(cr, fg, 0.05);
    let _ = cr.fill_preserve();
    rgba(cr, fg, 0.35);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    cr.move_to(cx - r, cy);
    cr.line_to(cx + r, cy);
    cr.move_to(cx, cy - r);
    cr.line_to(cx, cy + r);
    rgba(cr, fg, 0.12);
    let _ = cr.stroke();

    circle(r * limit);
    cr.set_dash(&[4.0, 3.0], 0.0);
    rgba(cr, fg, 0.55);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
    cr.set_dash(&[], 0.0);
    circle(r * dead);
    rgba(cr, fg, 0.10);
    let _ = cr.fill_preserve();
    rgba(cr, fg, 0.55);
    let _ = cr.stroke();

    if let Some([x, y]) = pos {
        cr.new_sub_path();
        cr.arc(cx + x * r, cy + y * r, 6.0, 0.0, std::f64::consts::TAU);
        rgba(cr, accent, 1.0);
        let _ = cr.fill_preserve();
        let bg = if adw::StyleManager::default().is_dark() { 0.15 } else { 1.0 };
        cr.set_source_rgb(bg, bg, bg);
        cr.set_line_width(1.5);
        let _ = cr.stroke();
    }
}

/// Track, fill up to the value, marks at start and end.
fn draw_bar(area: &gtk::DrawingArea, cr: &cairo::Context, w: f64, h: f64, v: Option<f64>, start: f64, end: f64) {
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
    for m in [start, end] {
        let x = (w * m).clamp(1.0, w - 1.0);
        cr.move_to(x, 0.0);
        cr.line_to(x, h);
    }
    rgba(cr, fg, 0.7);
    cr.set_line_width(2.0);
    let _ = cr.stroke();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dot shows the firmware's output with the ACTIVE profile; when another profile is being
    /// edited the caption must say so, or a user tunes the wrong slot by what he sees.
    #[test]
    fn caption_names_the_active_profile_and_warns_when_editing_another() {
        let same = caption(true, Some("Profile 1: GTA"), true);
        assert!(same.contains("Profile 1: GTA") && !same.contains("not the one"));
        let other = caption(true, Some("Profile 1: GTA"), false);
        assert!(other.contains("Profile 1: GTA") && other.contains("not the one you are editing"));
        assert_eq!(caption(false, Some("Profile 1"), true), "No live input from the controller.");
    }
}
