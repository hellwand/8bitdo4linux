//! The light of the two stick rings on the picture of the Lighting page: a still picture for the
//! effects that wait for the sticks, a turning one for Fire Ring. Each ring is a widget of its own on
//! top of the picture, and its light is painted once and then only turned, so a frame is cheap. The
//! rings turn only while they are visible and the desktop's animations are on.

use crate::art::{Art, Shape};
use eightbitdo_proto::profile::Button;
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use std::cell::{Cell, RefCell};
use std::f64::consts::TAU;
use std::rc::Rc;

/// The colors of a two-color lighting effect, as the wheels show them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StickLights {
    /// The part that moves.
    pub moving: (u8, u8, u8),
    pub background: (u8, u8, u8),
    /// 0..1
    pub brightness: f64,
    /// Fire Ring turns with this speed (1 to 15); other effects have none.
    pub speed: Option<u8>,
}

/// Seconds Fire Ring takes for one turn at speed 1 to 15, measured on a controller (firmware 1.10).
const TURN_S: [f64; 15] = [11.2, 5.6, 3.8, 2.9, 2.3, 1.9, 1.6, 1.4, 1.3, 1.2, 1.05, 1.0, 0.87, 0.80, 0.80];

/// Shortest time between two pictures, in microseconds: every second frame of a 60 Hz display.
const FRAME_US: i64 = 30_000;

/// Where the rings are (0..1 of a turn, clockwise) `elapsed_us` after they were at `from`.
fn turned(from: f64, elapsed_us: i64, speed: u8) -> f64 {
    let turn = TURN_S[usize::from(speed.clamp(1, 15)) - 1];
    (from + elapsed_us as f64 / 1e6 / turn).rem_euclid(1.0)
}

/// Whether the desktop asks for less motion. This setting is apart from the one that turns animations off,
/// and GTK has it since 4.22 only.
fn reduced_motion(settings: &gtk::Settings) -> bool {
    const NAME: &str = "gtk-interface-reduced-motion";
    settings.find_property(NAME).is_some_and(|_| {
        let value = settings.property_value(NAME);
        glib::EnumValue::from_value(&value).is_some_and(|(_, v)| v.nick() == "reduce")
    })
}

/// How much of the moving color (0..1) there is `degrees` from the top of a ring that has not turned.
fn share(degrees: f64, fire_ring: bool) -> f64 {
    if !fire_ring {
        // Four of the twelve lights of a ring.
        let from_top = (degrees + 180.0).rem_euclid(360.0) - 180.0;
        return if from_top.abs() < 60.0 { 1.0 } else { 0.0 };
    }
    // Measured on a controller: two opposite arcs, 75 degrees wide where both colors are equally
    // strong, with the same soft edge of 40 degrees in front and behind.
    let from_middle = ((degrees + 90.0).rem_euclid(180.0) - 90.0).abs();
    let t = ((75.0 / 2.0 - from_middle) / 40.0 + 0.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Width of the line of light and of the glow around it, in units of the picture.
const LINE: f64 = 10.0;
const GLOW: f64 = 20.0;

/// The light of a ring that has not turned, `px` pixels wide and high; `scale`: pixels per unit.
fn paint(l: &StickLights, r: f64, px: i32, scale: f64) -> Result<cairo::ImageSurface, cairo::Error> {
    const STEP: f64 = 3.0;
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, px, px)?;
    let cr = cairo::Context::new(&surface)?;
    cr.translate(f64::from(px) / 2.0, f64::from(px) / 2.0);
    cr.scale(scale, scale);
    for (width, alpha) in [(GLOW, 0.25), (LINE, 1.0)] {
        cr.push_group();
        cr.set_line_width(width);
        for i in 0..(360.0 / STEP) as u32 {
            let from = f64::from(i) * STEP;
            let m = share(from + STEP / 2.0, l.speed.is_some());
            let mix = |a: u8, b: u8| (f64::from(a) * m + f64::from(b) * (1.0 - m)) / 255.0;
            let (a, b) = (l.moving, l.background);
            cr.set_source_rgb(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2));
            // From the top, a little into the next piece so that no gap shows.
            let start = (from - 90.0).to_radians();
            cr.new_sub_path();
            cr.arc(0.0, 0.0, r, start, start + (STEP + 0.5).to_radians());
            cr.stroke()?;
        }
        cr.pop_group_to_source()?;
        // The eye sees half the light as much more than half as bright.
        cr.paint_with_alpha(alpha * l.brightness.powf(0.45))?;
    }
    drop(cr);
    Ok(surface)
}

/// Draws the painted light around (`cx`, `cy`), turned by `at`; `sf`: pixels per unit of `cr`.
fn show(cr: &cairo::Context, light: &cairo::ImageSurface, (cx, cy): (f64, f64), at: f64, sf: f64) {
    let half = f64::from(light.width()) / 2.0;
    cr.translate(cx, cy);
    cr.rotate(at * TAU);
    cr.scale(1.0 / sf, 1.0 / sf);
    let _ = cr.set_source_surface(light, -half, -half);
    let _ = cr.paint();
}

pub struct RingLights {
    /// One per stick.
    areas: Vec<gtk::DrawingArea>,
    lights: Cell<Option<StickLights>>,
    /// See [`turned`].
    at: Cell<f64>,
    /// Time of the last picture; `None` at the start.
    last: Cell<Option<i64>>,
    tick: RefCell<Option<gtk::TickCallbackId>>,
    /// Watches the desktop's settings while the picture is visible.
    setting: RefCell<Option<glib::SignalHandlerId>>,
    /// The painted light, what it was painted for, and its size.
    painted: RefCell<Option<(StickLights, i32, cairo::ImageSurface)>>,
}

impl RingLights {
    /// Puts the rings on top of the picture; the overlay has to take its place on the page.
    pub fn over(art: &Art) -> (gtk::Overlay, Rc<RingLights>) {
        let overlay = gtk::Overlay::builder().child(&art.area).build();
        // The circle around a stick, not the one of its key.
        let front = &crate::art::art_for("").front;
        let circles: Vec<(f64, f64, f64)> = (front.hotspots.iter())
            .filter(|h| !h.visual && matches!(h.button, Button::L3 | Button::R3))
            .filter_map(|h| if let Shape::Circle { cx, cy, r } = h.shape { Some((cx, cy, r)) } else { None })
            .collect();
        let areas: Vec<_> = circles
            .iter()
            .map(|_| {
                gtk::DrawingArea::builder().can_target(false).accessible_role(gtk::AccessibleRole::Presentation).build()
            })
            .collect();
        let this = Rc::new(RingLights {
            areas: areas.clone(),
            lights: Cell::new(None),
            at: Cell::new(0.0),
            last: Cell::new(None),
            tick: RefCell::default(),
            setting: RefCell::default(),
            painted: RefCell::default(),
        });
        for (area, (cx, cy, r)) in areas.iter().zip(circles.clone()) {
            let (w, art) = (Rc::downgrade(&this), art.clone());
            area.set_draw_func(move |area, cr, width, _| {
                let (Some(this), Some(b)) = (w.upgrade(), art.area.compute_bounds(area)) else { return };
                let (k, ox, oy) = art.transform();
                let centre = (f64::from(b.x()) + ox + cx * k, f64::from(b.y()) + oy + cy * k);
                this.draw(cr, centre, r, k, width, area.scale_factor());
            });
            overlay.add_overlay(area);
        }
        let (a, all) = (art.clone(), areas.clone());
        overlay.connect_get_child_position(move |overlay, child| {
            let i = all.iter().position(|a| child == a.upcast_ref::<gtk::Widget>())?;
            let ((cx, cy, r), b) = (circles[i], a.area.compute_bounds(overlay)?);
            let (k, ox, oy) = a.transform();
            let half = (r + GLOW / 2.0) * k + 1.0;
            let (x, y) = (f64::from(b.x()) + ox + cx * k - half, f64::from(b.y()) + oy + cy * k - half);
            let size = (2.0 * half).ceil() as i32 + 1;
            Some(gdk::Rectangle::new(x.floor() as i32, y.floor() as i32, size, size))
        });
        let w = Rc::downgrade(&this);
        areas[0].connect_map(move |area| {
            let Some(this) = w.upgrade() else { return };
            let w = Rc::downgrade(&this);
            // Any of them: two count, and an older GTK has only one of the two.
            let id = area.settings().connect_notify_local(None, move |_, _| {
                if let Some(this) = w.upgrade() {
                    this.start_or_stop();
                }
            });
            *this.setting.borrow_mut() = Some(id);
            this.start_or_stop();
        });
        let w = Rc::downgrade(&this);
        areas[0].connect_unmap(move |area| {
            let Some(this) = w.upgrade() else { return };
            if let Some(id) = this.setting.take() {
                area.settings().disconnect(id);
            }
            this.start_or_stop();
        });
        (overlay, this)
    }

    /// What the rings show; `None` leaves them dark.
    pub fn set(self: &Rc<Self>, lights: Option<StickLights>) {
        self.lights.set(lights);
        self.areas.iter().for_each(|a| a.queue_draw());
        self.start_or_stop();
    }

    fn start_or_stop(self: &Rc<Self>) {
        let area = &self.areas[0];
        let turns = self.lights.get().is_some_and(|l| l.speed.is_some());
        let still = !adw::is_animations_enabled(area) || reduced_motion(&area.settings());
        let run = turns && area.is_mapped() && !still;
        if !run {
            if let Some(id) = self.tick.take() {
                id.remove();
            }
        } else if self.tick.borrow().is_none() {
            self.last.set(None);
            let w = Rc::downgrade(self);
            let id = area.add_tick_callback(move |_, clock| {
                let Some(this) = w.upgrade() else { return glib::ControlFlow::Break };
                this.step(clock.frame_time());
                glib::ControlFlow::Continue
            });
            *self.tick.borrow_mut() = Some(id);
        }
    }

    fn step(&self, now: i64) {
        let Some(speed) = self.lights.get().and_then(|l| l.speed) else { return };
        let elapsed = now - self.last.get().unwrap_or(now);
        if self.last.get().is_some() && elapsed < FRAME_US {
            return;
        }
        // From where it is, so that a changed speed does not make it jump.
        self.at.set(turned(self.at.get(), elapsed, speed));
        self.last.set(Some(now));
        self.areas.iter().for_each(|a| a.queue_draw());
    }

    fn draw(&self, cr: &cairo::Context, centre: (f64, f64), r: f64, k: f64, width: i32, sf: i32) {
        let Some(l) = self.lights.get() else { return };
        let px = width * sf;
        // The speed changes nothing in the painted light.
        let key = StickLights { speed: l.speed.map(|_| 0), ..l };
        let mut painted = self.painted.borrow_mut();
        if !painted.as_ref().is_some_and(|(l, p, _)| (*l, *p) == (key, px)) {
            *painted = paint(&l, r, px, k * f64::from(sf)).ok().map(|s| (key, px, s));
        }
        if let Some((_, _, light)) = painted.as_ref() {
            show(cr, light, centre, if l.speed.is_some() { self.at.get() } else { 0.0 }, f64::from(sf));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Why: the preview is the only way to judge the speed of a profile that is not on the controller.
    #[test]
    fn one_turn_takes_as_long_as_on_the_controller() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        for (speed, seconds) in [(1, 11.2), (5, 2.3), (15, 0.80)] {
            let quarter = (seconds * 250_000.0) as i64;
            assert!(near(turned(0.0, quarter, speed), 0.25), "speed {speed}");
            assert!(near(turned(0.5, 3 * quarter, speed), 0.25), "goes on from where it is, speed {speed}");
        }
        assert!(TURN_S.windows(2).all(|w| w[0] >= w[1]), "a higher speed is never slower");
        // Nothing else may come from a file, but a wrong one must not crash the page.
        assert_eq!((turned(0.0, 100, 0), turned(0.0, 100, 99)), (turned(0.0, 100, 1), turned(0.0, 100, 15)));
    }

    #[test]
    fn fire_ring_has_two_soft_opposite_arcs() {
        for d in 0..360 {
            let d = f64::from(d);
            assert!((share(d, true) - share(d + 180.0, true)).abs() < 1e-9, "opposite arcs are alike");
            assert!((share(d, true) - share(-d, true)).abs() < 1e-9, "front and tail are alike");
        }
        assert_eq!((share(0.0, true), share(17.0, true)), (1.0, 1.0));
        assert!((share(37.5, true) - 0.5).abs() < 1e-9, "75 degrees wide where both colors are equal");
        assert!(share(30.0, true) < 1.0 && share(45.0, true) > 0.0, "soft");
        assert_eq!((share(58.0, true), share(90.0, true)), (0.0, 0.0));
    }

    #[test]
    fn other_effects_light_the_four_lights_at_the_top() {
        let lit: Vec<usize> = (0..12)
            .filter(|i| {
                let middle = crate::leds::segment_start(*i).to_degrees() + 15.0;
                share(middle + 90.0, false) == 1.0
            })
            .collect();
        assert_eq!(lit, [4, 5, 6, 7]);
    }

    /// The color at an angle from the top, clockwise, of a ring that was drawn like on the page.
    fn colour_at(at: f64, degrees: f64) -> (u8, u8, u8) {
        let l = StickLights { moving: (255, 0, 0), background: (0, 0, 255), brightness: 1.0, speed: Some(1) };
        let light = paint(&l, 40.0, 100, 1.0).unwrap();
        let mut out = cairo::ImageSurface::create(cairo::Format::ARgb32, 100, 100).unwrap();
        show(&cairo::Context::new(&out).unwrap(), &light, (50.0, 50.0), at, 1.0);
        let (s, c) = degrees.to_radians().sin_cos();
        let (x, y) = ((50.0 + 40.0 * s) as usize, (50.0 - 40.0 * c) as usize);
        let i = y * out.stride() as usize + x * 4;
        let d = out.data().unwrap();
        (d[i + 2], d[i + 1], d[i])
    }

    #[test]
    fn the_rings_turn_clockwise() {
        let (red, blue) = ((255, 0, 0), (0, 0, 255));
        assert_eq!((colour_at(0.0, 0.0), colour_at(0.0, 90.0)), (red, blue));
        // An eighth of a turn later the arc of the top is at the upper right.
        assert_eq!((colour_at(0.125, 45.0), colour_at(0.125, -45.0)), (red, blue));
    }
}
