//! A colour picker for LED colours, shown on the page: a colour wheel (hue around, saturation towards the
//! edge) and the vendor app's pure presets. The wheel picks full-brightness colours only: the
//! lights mix red, green and blue additively, and how bright they shine is the Brightness slider's
//! job (see `model::Lighting::brightness`). The text field shows and takes the light as it is sent, with
//! the brightness in it.

use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;

use gtk::prelude::*;

pub type Rgb = (u8, u8, u8);
type SetHook = Box<dyn Fn(Rgb, bool)>;
/// From a colour on the wheel to the light that is sent.
type Light = Box<dyn Fn(Rgb) -> Rgb>;
/// Takes a light that was typed.
type Take = Box<dyn Fn(&ColourPick, Rgb)>;

/// The colour in `#RRGGBB`, `RRGGBB`, `#RGB` or `RGB`.
pub fn parse_hex(text: &str) -> Option<Rgb> {
    let t = text.trim();
    let t = t.strip_prefix('#').unwrap_or(t);
    // Checked first: the number parser would also take a sign.
    if !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(t, 16).ok()?;
    let ch = |shift: u32| (n >> shift) as u8;
    match t.len() {
        6 => Some((ch(16), ch(8), ch(0))),
        3 => Some(((ch(8) & 15) * 17, (ch(4) & 15) * 17, (ch(0) & 15) * 17)),
        _ => None,
    }
}

pub fn hex((r, g, b): Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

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
    /// The wheel, the presets and the text field (the caller puts it on a card).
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
    entry: gtk::Entry,
    /// What the app has put into the field last.
    shown: RefCell<String>,
    /// The text from when the field got the focus, as long as it has it.
    begun: RefCell<Option<String>>,
    /// There is no single colour to show.
    blank: Cell<bool>,
    light: RefCell<Light>,
    take: RefCell<Take>,
}

impl ColourPick {
    pub fn new(name: &str, live: impl Fn() -> bool + 'static) -> Rc<ColourPick> {
        let wheel =
            gtk::DrawingArea::builder().content_width(SIZE).content_height(SIZE).halign(gtk::Align::Center).build();
        wheel.update_property(&[gtk::accessible::Property::Label(&format!("{name}: color wheel"))]);
        let panel = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        let entry = gtk::Entry::builder()
            .placeholder_text("#rrggbb")
            .width_chars(9)
            .max_width_chars(9)
            .halign(gtk::Align::Center)
            .margin_bottom(10)
            .css_classes(["numeric"])
            .build();
        entry.update_property(&[gtk::accessible::Property::Label(&format!("{name}: hex color"))]);
        let pick = Rc::new(ColourPick {
            panel,
            wheel,
            rgb: Cell::new((255, 255, 255)),
            preview: Cell::new(None),
            drag_start: Cell::new((0.0, 0.0)),
            on_set: RefCell::default(),
            live: Box::new(live),
            entry,
            shown: RefCell::default(),
            begun: RefCell::default(),
            blank: Cell::new(false),
            light: RefCell::new(Box::new(|c| c)),
            take: RefCell::new(Box::new(|p, c| p.set(c, true))),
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

        let presets = gtk::Box::builder().spacing(2).halign(gtk::Align::Center).css_classes(["presets"]).build();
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
        pick.panel.append(&pick.entry);

        // Enter leaves the field too, see `fields`. The text widget inside the entry has the focus. An event
        // controller would not do: it misses that a locked page takes the focus away, and then the next one.
        let inner = pick.entry.delegate().and_downcast::<gtk::Text>().expect("an entry has a text widget");
        let w = Rc::downgrade(&pick);
        inner.connect_state_flags_changed(move |t, before| {
            use gtk::StateFlags as F;
            let Some(p) = w.upgrade().filter(|_| t.is_sensitive()) else { return };
            if before.contains(F::INSENSITIVE) {
                p.go_on_typing(t);
                return;
            }
            match (before.contains(F::FOCUSED), t.state_flags().contains(F::FOCUSED)) {
                (false, true) => *p.begun.borrow_mut() = Some(p.entry.text().into()),
                (true, false) => p.take_text(),
                _ => {}
            }
        });
        let w = Rc::downgrade(&pick);
        pick.entry.connect_changed(move |e| {
            let Some(p) = w.upgrade() else { return };
            let wrong = parse_hex(&e.text()).is_none() && *e.text() != **p.shown.borrow();
            if wrong {
                e.add_css_class("error");
            } else {
                e.remove_css_class("error");
            }
            let state = if wrong { gtk::AccessibleInvalidState::True } else { gtk::AccessibleInvalidState::False };
            e.update_state(&[gtk::accessible::State::Invalid(state)]);
        });
        pick.show_text(false);
        pick
    }

    /// The light that a colour of the wheel gives, if that is another one, and what a typed light changes.
    /// `take` has to set the colour here too.
    pub fn connect_light(&self, light: impl Fn(Rgb) -> Rgb + 'static, take: impl Fn(&ColourPick, Rgb) + 'static) {
        *self.light.borrow_mut() = Box::new(light);
        *self.take.borrow_mut() = Box::new(take);
        self.show_text(false);
    }

    /// Call it when the light changes without the wheel.
    pub fn light_changed(&self) {
        self.show_text(false);
    }

    /// Leaves the field empty, for lights of different colours, until the user picks one.
    pub fn set_blank(&self, blank: bool) {
        self.blank.set(blank);
        self.show_text(false);
    }

    fn light(&self) -> Rgb {
        (self.light.borrow())(self.preview.get().unwrap_or(self.rgb.get()))
    }

    /// Text that is being typed stays, unless the user has picked something else since then.
    fn show_text(&self, picked: bool) {
        let typing = self.begun.borrow().is_some() && *self.entry.text() != **self.shown.borrow();
        if typing && !picked {
            return;
        }
        let text = if self.blank.get() { String::new() } else { hex(self.light()) };
        self.shown.replace(text.clone());
        if *self.entry.text() != *text {
            self.entry.set_text(&text);
        }
    }

    /// The page is usable again. If it was locked while the field had the focus, the text may be only half of
    /// what the user wants. So the user gets the focus and the text back, unless the focus is somewhere else by
    /// now or the field is out of sight: then the text is dropped.
    fn go_on_typing(&self, inner: &gtk::Text) {
        if self.begun.borrow().is_none() {
            return;
        }
        let (typed, at) = (self.entry.text(), self.entry.position());
        let edited = *typed != **self.shown.borrow();
        self.begun.take();
        self.show_text(true);
        // The focus comes back to the light of now, so that Escape has that to go back to.
        let free = self.entry.is_mapped() && self.entry.root().is_some_and(|r| r.focus().is_none());
        if free && inner.grab_focus_without_selecting() && self.begun.borrow().is_some() {
            if edited {
                self.entry.set_text(&typed);
            }
            self.entry.set_position(at);
        }
    }

    /// The field was left. Text that is the old one is no change, also if Escape has put it back.
    fn take_text(&self) {
        let text = self.entry.text();
        let old = self.begun.take().is_some_and(|b| b == *text) || *text == **self.shown.borrow();
        if let Some(c) = parse_hex(&text).filter(|_| !old)
            && (self.blank.get() || c != self.light())
        {
            (self.take.borrow())(self, c);
        }
        self.show_text(true);
    }

    fn show_preview(&self, x: f64, y: f64) {
        let c = f64::from(SIZE) / 2.0;
        let (dx, dy) = (x - c, y - c);
        let s = (dx.hypot(dy) / c).min(1.0);
        let h = (dy.atan2(dx) / (2.0 * PI)).rem_euclid(1.0);
        let rgb = hs_to_rgb(h, s);
        self.preview.set(Some(rgb));
        self.wheel.queue_draw();
        self.blank.set(false);
        self.show_text(true);
        if (self.live)() && rgb != self.rgb.get() {
            self.set(rgb, true);
        }
    }

    /// Sets the colour; `user` tells the change hook whether the user made the change.
    pub fn set(&self, rgb: Rgb, user: bool) {
        self.rgb.set(rgb);
        self.wheel.queue_draw();
        if user {
            self.blank.set(false);
        }
        self.show_text(user);
        self.on_set.borrow().iter().for_each(|f| f(rgb, user));
    }

    /// Lets the user pick, or greys the wheel, presets and text field out (other widgets on the panel stay).
    pub fn set_pickable(&self, on: bool) {
        self.entry.set_sensitive(on);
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

    /// Why: a value from another program is pasted as it is; a wrong guess at half a value would change
    /// the light.
    #[test]
    fn a_typed_color_is_read_in_every_usual_form_or_not_at_all() {
        for t in ["#1aB2c3", "1Ab2C3", " #1ab2c3\n"] {
            assert_eq!(parse_hex(t), Some((0x1a, 0xb2, 0xc3)), "{t}");
        }
        assert_eq!((parse_hex("#f0A"), parse_hex("f0a")), (Some((255, 0, 0xaa)), Some((255, 0, 0xaa))));
        for t in [
            "",
            "#",
            "#12",
            "#1234",
            "12345",
            "#1234567",
            "+12",
            "+12345",
            "##123",
            "red",
            "12 456",
            "\u{e9}\u{e9}\u{e9}",
        ] {
            assert_eq!(parse_hex(t), None, "{t}");
        }
        assert_eq!(hex((0, 0x0a, 0xff)), "#000aff");
        assert_eq!(parse_hex(&hex((1, 2, 3))), Some((1, 2, 3)));
    }
}
