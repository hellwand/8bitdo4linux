//! A colour button for LED colours: it opens a colour wheel (hue around, saturation towards the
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

const SIZE: i32 = 200;

pub struct ColourPick {
    pub button: gtk::MenuButton,
    swatch: gtk::DrawingArea,
    wheel: gtk::DrawingArea,
    rgb: Cell<Rgb>,
    /// Shown while dragging, committed on release.
    preview: Cell<Option<Rgb>>,
    drag_start: Cell<(f64, f64)>,
    /// Called on every change; `true` when the user made it.
    on_set: RefCell<Option<SetHook>>,
}

impl ColourPick {
    pub fn new(name: &str) -> Rc<ColourPick> {
        let swatch = gtk::DrawingArea::builder().content_width(36).content_height(20).build();
        let button = gtk::MenuButton::builder().child(&swatch).valign(gtk::Align::Center).tooltip_text(name).build();
        button.update_property(&[gtk::accessible::Property::Label(name)]);
        let wheel = gtk::DrawingArea::builder().content_width(SIZE).content_height(SIZE).build();
        wheel.update_property(&[gtk::accessible::Property::Label("Color wheel")]);
        let pick = Rc::new(ColourPick {
            button,
            swatch,
            wheel,
            rgb: Cell::new((255, 255, 255)),
            preview: Cell::new(None),
            drag_start: Cell::new((0.0, 0.0)),
            on_set: RefCell::new(None),
        });

        let w = Rc::downgrade(&pick);
        pick.swatch.set_draw_func(move |_, cr, width, height| {
            let Some(p) = w.upgrade() else { return };
            let (r, g, b) = p.preview.get().unwrap_or(p.rgb.get());
            rounded(cr, 0.5, 0.5, f64::from(width) - 1.0, f64::from(height) - 1.0, 4.0);
            cr.set_source_rgb(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(0.5, 0.5, 0.5, 0.5);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        });

        let image = wheel_image();
        let w = Rc::downgrade(&pick);
        pick.wheel.set_draw_func(move |_, cr, _, _| {
            let Some(p) = w.upgrade() else { return };
            if let Some(img) = &image {
                let _ = cr.set_source_surface(img, 0.0, 0.0);
                let _ = cr.paint();
            }
            let (h, s) = rgb_to_hs(p.preview.get().unwrap_or(p.rgb.get()));
            let (x, y) = point_of(h, s);
            cr.arc(x, y, 7.0, 0.0, 2.0 * PI);
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.set_line_width(3.0);
            let _ = cr.stroke_preserve();
            cr.set_source_rgb(0.0, 0.0, 0.0);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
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

        let presets = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).build();
        for (rgb, name) in crate::model::LED_PRESETS {
            let dot = gtk::DrawingArea::builder().content_width(18).content_height(18).build();
            dot.set_draw_func(move |_, cr, w, h| {
                let (w, h) = (f64::from(w), f64::from(h));
                cr.arc(w / 2.0, h / 2.0, w.min(h) / 2.0, 0.0, 2.0 * PI);
                cr.set_source_rgb(f64::from(rgb.0) / 255.0, f64::from(rgb.1) / 255.0, f64::from(rgb.2) / 255.0);
                let _ = cr.fill();
            });
            let b = gtk::Button::builder().child(&dot).css_classes(["flat", "circular"]).tooltip_text(name).build();
            b.update_property(&[gtk::accessible::Property::Label(name)]);
            let w = Rc::downgrade(&pick);
            b.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    p.set(rgb, true);
                }
            });
            presets.append(&b);
        }
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(8)
            .margin_end(8)
            .build();
        content.append(&pick.wheel);
        content.append(&gtk::Label::builder().label("Pure colors").css_classes(["caption", "dim-label"]).build());
        content.append(&presets);
        pick.button.set_popover(Some(&gtk::Popover::builder().child(&content).build()));
        pick
    }

    fn show_preview(&self, x: f64, y: f64) {
        let c = f64::from(SIZE) / 2.0;
        let (dx, dy) = (x - c, y - c);
        let s = (dx.hypot(dy) / c).min(1.0);
        let h = (dy.atan2(dx) / (2.0 * PI)).rem_euclid(1.0);
        self.preview.set(Some(hs_to_rgb(h, s)));
        self.wheel.queue_draw();
        self.swatch.queue_draw();
    }

    /// Sets the colour; `user` tells the change hook whether the user made the change.
    pub fn set(&self, rgb: Rgb, user: bool) {
        self.rgb.set(rgb);
        self.wheel.queue_draw();
        self.swatch.queue_draw();
        if let Some(f) = self.on_set.borrow().as_ref() {
            f(rgb, user);
        }
    }

    pub fn rgb(&self) -> Rgb {
        self.rgb.get()
    }

    pub fn connect_set(&self, f: impl Fn(Rgb, bool) + 'static) {
        *self.on_set.borrow_mut() = Some(Box::new(f));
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

fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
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
