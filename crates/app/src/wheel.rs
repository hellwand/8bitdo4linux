//! A colour picker for LED colours, shown on the page: a colour wheel (hue around, saturation towards the
//! edge) and the vendor app's pure presets. The wheel picks full-brightness colours only: the
//! lights mix red, green and blue additively, and how bright they shine is the Brightness slider's
//! job (see `model::Lighting::brightness`).

use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;

use gtk::prelude::*;

pub type Rgb = (u8, u8, u8);
type SetHook = Box<dyn Fn(Rgb, bool)>;

/// Hue (0..1, 0 = red) and saturation (0..1) at full brightness to RGB.
pub fn hs_to_rgb(h: f64, s: f64) -> Rgb {
    let s = s.clamp(0.0, 1.0);
    let h6 = h.rem_euclid(1.0) * 6.0;
    let f = h6 - h6.floor();
    let (p, q, t) = (1.0 - s, 1.0 - s * f, 1.0 - s * (1.0 - f));
    let (r, g, b) = match h6.floor() as u8 {
        0 => (1.0, t, p),
        1 => (q, 1.0, p),
        2 => (p, 1.0, t),
        3 => (p, q, 1.0),
        4 => (t, p, 1.0),
        _ => (1.0, p, q),
    };
    let to8 = |v: f64| (v * 255.0).round() as u8;
    (to8(r), to8(g), to8(b))
}

/// Hue and saturation of a colour (its brightness is ignored).
pub fn rgb_to_hs((r, g, b): Rgb) -> (f64, f64) {
    let (r, g, b) = (f64::from(r), f64::from(g), f64::from(b));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max <= 0.0 || max == min {
        return (0.0, 0.0);
    }
    let d = max - min;
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, d / max)
}

const SIZE: i32 = 164;

pub struct ColourPick {
    /// The wheel and the presets (the caller puts it on a card).
    pub panel: gtk::Box,
    wheel: gtk::DrawingArea,
    rgb: Cell<Rgb>,
    /// Shown while dragging; the colour of the last movement is always reported on release.
    preview: Cell<Option<Rgb>>,
    drag_start: Cell<(f64, f64)>,
    /// Called on every change; `true` when the user made it.
    on_set: RefCell<Vec<SetHook>>,
    /// Whether to report every movement of a drag too.
    live: Box<dyn Fn() -> bool>,
}

impl ColourPick {
    pub fn new(name: &str, live: impl Fn() -> bool + 'static) -> Rc<ColourPick> {
        let wheel =
            gtk::DrawingArea::builder().content_width(SIZE).content_height(SIZE).halign(gtk::Align::Center).build();
        wheel.update_property(&[gtk::accessible::Property::Label(&format!("{name}: color wheel"))]);
        let panel = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        let pick = Rc::new(ColourPick {
            panel,
            wheel,
            rgb: Cell::new((255, 255, 255)),
            preview: Cell::new(None),
            drag_start: Cell::new((0.0, 0.0)),
            on_set: RefCell::default(),
            live: Box::new(live),
        });

        let image = wheel_image();
        let w = Rc::downgrade(&pick);
        pick.wheel.set_draw_func(move |area, cr, _, _| {
            let Some(p) = w.upgrade() else { return };
            // Custom drawing does not fade with the widget: dim it by hand while insensitive.
            if !area.is_sensitive() {
                cr.push_group();
            }
            if let Some(img) = &image {
                let _ = cr.set_source_surface(img, 0.0, 0.0);
                let _ = cr.paint();
            }
            let (h, s) = rgb_to_hs(p.preview.get().unwrap_or(p.rgb.get()));
            // Drawn a little further in at the rim, or the edge of the picture would cut it off.
            let (x, y) = point_of(h, s.min(1.0 - 9.0 / (f64::from(SIZE) / 2.0)));
            cr.arc(x, y, 7.0, 0.0, 2.0 * PI);
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.set_line_width(3.0);
            let _ = cr.stroke_preserve();
            cr.set_source_rgb(0.0, 0.0, 0.0);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
            if !area.is_sensitive() {
                let _ = cr.pop_group_to_source();
                let _ = cr.paint_with_alpha(0.35);
            }
        });

        let drag = gtk::GestureDrag::new();
        let w = Rc::downgrade(&pick);
        drag.connect_drag_begin(move |_, x, y| {
            if let Some(p) = w.upgrade() {
                p.drag_start.set((x, y));
                p.show_preview(x, y);
            }
        });
        let w = Rc::downgrade(&pick);
        drag.connect_drag_update(move |_, dx, dy| {
            if let Some(p) = w.upgrade() {
                let (x, y) = p.drag_start.get();
                p.show_preview(x + dx, y + dy);
            }
        });
        let w = Rc::downgrade(&pick);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(p) = w.upgrade()
                && let Some(c) = p.preview.take()
            {
                p.set(c, true);
            }
        });
        pick.wheel.add_controller(drag);

        let presets = gtk::Box::builder()
            .spacing(2)
            .halign(gtk::Align::Center)
            .margin_bottom(10)
            .css_classes(["presets"])
            .build();
        for (rgb, name) in crate::model::LED_PRESETS {
            let dot = gtk::DrawingArea::builder().content_width(16).content_height(16).build();
            dot.set_draw_func(move |_, cr, w, h| {
                let (w, h) = (f64::from(w), f64::from(h));
                cr.arc(w / 2.0, h / 2.0, w.min(h) / 2.0, 0.0, 2.0 * PI);
                cr.set_source_rgb(f64::from(rgb.0) / 255.0, f64::from(rgb.1) / 255.0, f64::from(rgb.2) / 255.0);
                let _ = cr.fill();
            });
            let b = gtk::Button::builder()
                .child(&dot)
                .css_classes(["flat", "circular", "swatch"])
                .tooltip_text(name)
                .build();
            b.update_property(&[gtk::accessible::Property::Label(name)]);
            let w = Rc::downgrade(&pick);
            b.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    p.set(rgb, true);
                }
            });
            presets.append(&b);
        }
        pick.wheel.set_margin_top(14);
        pick.panel.append(&pick.wheel);
        pick.panel.append(&presets);
        pick
    }

    fn show_preview(&self, x: f64, y: f64) {
        let c = f64::from(SIZE) / 2.0;
        let (dx, dy) = (x - c, y - c);
        let s = (dx.hypot(dy) / c).min(1.0);
        let h = (dy.atan2(dx) / (2.0 * PI)).rem_euclid(1.0);
        let rgb = hs_to_rgb(h, s);
        self.preview.set(Some(rgb));
        self.wheel.queue_draw();
        if (self.live)() && rgb != self.rgb.get() {
            self.set(rgb, true);
        }
    }

    /// Sets the colour; `user` tells the change hook whether the user made the change.
    pub fn set(&self, rgb: Rgb, user: bool) {
        self.rgb.set(rgb);
        self.wheel.queue_draw();
        self.on_set.borrow().iter().for_each(|f| f(rgb, user));
    }

    /// Lets the user pick, or greys the wheel and presets out (other widgets on the panel stay).
    pub fn set_pickable(&self, on: bool) {
        let mut c = self.panel.first_child();
        while let Some(w) = c {
            if w == self.wheel.clone().upcast::<gtk::Widget>() || w.has_css_class("presets") {
                w.set_sensitive(on);
            }
            c = w.next_sibling();
        }
    }

    pub fn rgb(&self) -> Rgb {
        self.rgb.get()
    }

    pub fn connect_set(&self, f: impl Fn(Rgb, bool) + 'static) {
        self.on_set.borrow_mut().push(Box::new(f));
    }
}

/// Wheel position of a hue and saturation (hue 0 = red on the right, turning clockwise on screen).
fn point_of(h: f64, s: f64) -> (f64, f64) {
    let c = f64::from(SIZE) / 2.0;
    let a = h * 2.0 * PI;
    (c + a.cos() * s * (c - 1.0), c + a.sin() * s * (c - 1.0))
}

fn wheel_image() -> Option<gtk::cairo::ImageSurface> {
    let mut img = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, SIZE, SIZE).ok()?;
    let stride = img.stride() as usize;
    {
        let mut data = img.data().ok()?;
        let c = f64::from(SIZE) / 2.0;
        for y in 0..SIZE as usize {
            for x in 0..SIZE as usize {
                let (dx, dy) = (x as f64 + 0.5 - c, y as f64 + 0.5 - c);
                let d = dx.hypot(dy) / c;
                // Soft edge over one pixel; premultiplied BGRA.
                let alpha = (c * (1.0 - d) + 0.5).clamp(0.0, 1.0);
                let (r, g, b) = hs_to_rgb(dy.atan2(dx) / (2.0 * PI), d.min(1.0));
                let pm = |v: u8| (f64::from(v) * alpha).round() as u8;
                let o = y * stride + x * 4;
                data[o] = pm(b);
                data[o + 1] = pm(g);
                data[o + 2] = pm(r);
                data[o + 3] = (alpha * 255.0).round() as u8;
            }
        }
    }
    Some(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wheel must give back the colour a profile holds (at full brightness), or opening and
    /// closing the picker would change a light without the user picking anything.
    #[test]
    fn full_brightness_colours_survive_the_wheel() {
        for (rgb, _) in crate::model::LED_PRESETS {
            let (h, s) = rgb_to_hs(rgb);
            assert_eq!(hs_to_rgb(h, s), rgb);
        }
        assert_eq!(hs_to_rgb(0.0, 0.0), (255, 255, 255), "the centre is white");
        assert_eq!(rgb_to_hs((0, 0, 0)), (0.0, 0.0));
    }
}
