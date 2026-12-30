//! The two stick rings of the Custom lighting effect: 12 lights each, drawn as ring segments that
//! can be clicked to select them (Ctrl+click adds or removes one).
//!
//! Layout measured on the hardware (webcam, one light at a time): light 0 of a ring sits at the
//! bottom, between 6 and 7 o'clock seen from above, and the indices go clockwise, 30° each. Lights
//! 12..23 are the right ring in the same layout, so light `i` and `i + 12` sit at the same place.

use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;

use gtk::prelude::*;

pub const PER_RING: usize = 12;
pub const COUNT: usize = 2 * PER_RING;

/// Start angle of light `i` of a ring in screen coordinates (0 = right, clockwise): light 0 starts
/// at the bottom (90°).
pub fn segment_start(i: usize) -> f64 {
    PI / 2.0 + (i % PER_RING) as f64 * (2.0 * PI / PER_RING as f64)
}

/// The light index of an angle (screen coordinates, any range) on a ring.
pub fn segment_at(angle: f64) -> usize {
    let a = (angle - PI / 2.0).rem_euclid(2.0 * PI);
    ((a / (2.0 * PI / PER_RING as f64)).floor() as usize).min(PER_RING - 1)
}

/// The light at the same place on the other ring.
pub fn mirror(i: usize) -> usize {
    (i + PER_RING) % COUNT
}

/// `colours` with `rgb` at every selected light (and, with `sync`, at its twin on the other ring).
pub fn paint(colours: &mut [(u8, u8, u8); COUNT], selected: &[bool; COUNT], rgb: (u8, u8, u8), sync: bool) {
    for i in (0..COUNT).filter(|i| selected[*i]) {
        colours[i] = rgb;
        if sync {
            colours[mirror(i)] = rgb;
        }
    }
}

/// Copies one ring onto the other (`left_to_right`: lights 0..12 onto 12..24).
pub fn copy_ring(colours: &mut [(u8, u8, u8); COUNT], left_to_right: bool) {
    for i in 0..PER_RING {
        if left_to_right {
            colours[i + PER_RING] = colours[i];
        } else {
            colours[i] = colours[i + PER_RING];
        }
    }
}

pub struct Rings {
    pub area: gtk::DrawingArea,
    colours: RefCell<[(u8, u8, u8); COUNT]>,
    selected: RefCell<[bool; COUNT]>,
    pub sync: Cell<bool>,
    on_select: RefCell<Option<Box<dyn Fn()>>>,
}

const RADIUS: f64 = 48.0;
const BAND: f64 = 16.0;
const GAP: f64 = 0.06;

impl Rings {
    pub fn new() -> Rc<Rings> {
        let area = gtk::DrawingArea::builder()
            .content_width(2 * (2 * (RADIUS + BAND) as i32) + 40)
            .content_height(2 * (RADIUS + BAND) as i32 + 8)
            .halign(gtk::Align::Center)
            .tooltip_text("Click a light to select it; Ctrl+click adds or removes one")
            .build();
        area.update_property(&[gtk::accessible::Property::Label(
            "Lights of the left and right stick ring; use Select all and the color button",
        )]);
        let r = Rc::new(Rings {
            area,
            colours: RefCell::new([(0, 0, 0); COUNT]),
            selected: RefCell::new([false; COUNT]),
            sync: Cell::new(false),
            on_select: RefCell::new(None),
        });
        {
            let w = Rc::downgrade(&r);
            r.area.set_draw_func(move |_, cr, width, height| {
                if let Some(r) = w.upgrade() {
                    r.draw(cr, f64::from(width), f64::from(height));
                }
            });
        }
        let click = gtk::GestureClick::new();
        {
            let w = Rc::downgrade(&r);
            click.connect_pressed(move |g, _, x, y| {
                let Some(r) = w.upgrade() else { return };
                let add = g.current_event_state().contains(gtk::gdk::ModifierType::CONTROL_MASK);
                r.click(x, y, add);
            });
        }
        r.area.add_controller(click);
        r
    }

    /// Ring centres for the current size.
    fn centres(&self, width: f64, height: f64) -> [(f64, f64); 2] {
        let dx = RADIUS + BAND + 20.0;
        [(width / 2.0 - dx, height / 2.0), (width / 2.0 + dx, height / 2.0)]
    }

    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        let (w, h) = (f64::from(self.area.width()), f64::from(self.area.height()));
        self.centres(w, h).iter().enumerate().find_map(|(ring, (cx, cy))| {
            let (dx, dy) = (x - cx, y - cy);
            let d = dx.hypot(dy);
            (RADIUS - BAND..=RADIUS + BAND).contains(&d).then(|| ring * PER_RING + segment_at(dy.atan2(dx)))
        })
    }

    fn click(&self, x: f64, y: f64, add: bool) {
        let hit = self.hit(x, y);
        {
            let mut sel = self.selected.borrow_mut();
            match (hit, add) {
                (Some(i), true) => sel[i] = !sel[i],
                (Some(i), false) => {
                    *sel = [false; COUNT];
                    sel[i] = true;
                }
                (None, false) => *sel = [false; COUNT],
                (None, true) => return,
            }
        }
        self.area.queue_draw();
        self.notify_select();
    }

    fn notify_select(&self) {
        if let Some(f) = self.on_select.borrow().as_ref() {
            f();
        }
    }

    pub fn connect_selected(&self, f: impl Fn() + 'static) {
        *self.on_select.borrow_mut() = Some(Box::new(f));
    }

    pub fn select_all(&self) {
        *self.selected.borrow_mut() = [true; COUNT];
        self.area.queue_draw();
        self.notify_select();
    }

    /// The colour of the first selected light, if any is selected.
    pub fn selected_colour(&self) -> Option<(u8, u8, u8)> {
        let sel = self.selected.borrow();
        (0..COUNT).find(|i| sel[*i]).map(|i| self.colours.borrow()[i])
    }

    /// Do the selected lights have different colours?
    pub fn is_mixed(&self) -> bool {
        let (first, sel, all) = (self.selected_colour(), self.selected.borrow(), self.colours());
        (0..COUNT).any(|i| sel[i] && Some(all[i]) != first)
    }

    pub fn any_selected(&self) -> bool {
        self.selected.borrow().iter().any(|s| *s)
    }

    pub fn colours(&self) -> [(u8, u8, u8); COUNT] {
        *self.colours.borrow()
    }

    pub fn set_colours(&self, c: [(u8, u8, u8); COUNT]) {
        *self.colours.borrow_mut() = c;
        self.area.queue_draw();
        self.notify_select(); // the selected light may have another colour now
    }

    /// Paints the selection; true if anything changed.
    pub fn paint(&self, rgb: (u8, u8, u8)) -> bool {
        let before = self.colours();
        paint(&mut self.colours.borrow_mut(), &self.selected.borrow(), rgb, self.sync.get());
        self.area.queue_draw();
        before != self.colours()
    }

    pub fn copy_ring(&self, left_to_right: bool) -> bool {
        let before = self.colours();
        copy_ring(&mut self.colours.borrow_mut(), left_to_right);
        self.area.queue_draw();
        self.notify_select();
        before != self.colours()
    }

    fn draw(&self, cr: &gtk::cairo::Context, width: f64, height: f64) {
        let dark = adw::StyleManager::default().is_dark();
        let accent = if dark { crate::art::ACCENT_DARK } else { crate::art::ACCENT_LIGHT };
        let (colours, sel) = (self.colours(), *self.selected.borrow());
        let step = 2.0 * PI / PER_RING as f64;
        for (ring, (cx, cy)) in self.centres(width, height).iter().enumerate() {
            for j in 0..PER_RING {
                let i = ring * PER_RING + j;
                let a0 = segment_start(j) + GAP;
                let a1 = segment_start(j) + step - GAP;
                let (r, g, b) = colours[i];
                cr.new_path();
                cr.arc(*cx, *cy, RADIUS, a0, a1);
                cr.set_line_width(BAND);
                cr.set_source_rgb(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0);
                let _ = cr.stroke();
                // An off (black) light still shows its place.
                if (r, g, b) == (0, 0, 0) {
                    cr.arc(*cx, *cy, RADIUS, a0, a1);
                    cr.set_line_width(1.0);
                    let (v, o) = if dark { (1.0, 0.35) } else { (0.0, 0.25) };
                    cr.set_source_rgba(v, v, v, o);
                    let _ = cr.stroke();
                }
                if sel[i] {
                    cr.new_path();
                    cr.arc(*cx, *cy, RADIUS + BAND / 2.0 + 3.0, a0, a1);
                    cr.set_line_width(3.0);
                    cr.set_source_rgb(accent.0, accent.1, accent.2);
                    let _ = cr.stroke();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The picture must put each light where it is on the controller (measured: light 0 at the
    /// bottom, clockwise), or clicking a segment colours another light.
    #[test]
    fn angles_map_back_to_their_light() {
        for i in 0..PER_RING {
            let mid = segment_start(i) + PI / PER_RING as f64;
            assert_eq!(segment_at(mid), i);
            assert_eq!(segment_at(mid + 2.0 * PI), i, "any turn");
        }
        // Screen coordinates: bottom (90°) is light 0, left (180°) is light 3, top is 6, right is 9.
        assert_eq!(segment_at(PI / 2.0 + 0.01), 0);
        assert_eq!(segment_at(PI + 0.01), 3);
        assert_eq!(segment_at(-PI / 2.0 + 0.01), 6);
        assert_eq!(segment_at(0.01), 9);
    }

    /// Sync paints the same place on the other ring (i <-> i+12), as the vendor app does.
    #[test]
    fn sync_paints_the_twin_and_copy_overwrites_one_ring() {
        let mut c = [(0, 0, 0); COUNT];
        let mut sel = [false; COUNT];
        sel[2] = true;
        paint(&mut c, &sel, (255, 0, 0), false);
        assert_eq!((c[2], c[14]), ((255, 0, 0), (0, 0, 0)));
        paint(&mut c, &sel, (0, 255, 0), true);
        assert_eq!((c[2], c[14]), ((0, 255, 0), (0, 255, 0)));
        c[20] = (1, 2, 3);
        copy_ring(&mut c, true);
        assert_eq!(c[20], c[8], "right ring now equals the left one");
        assert_eq!(mirror(14), 2);
    }
}
