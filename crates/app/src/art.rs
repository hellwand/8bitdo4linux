//! Original vector illustration of an Ultimate-2-style pad (front and back), drawn with cairo from
//! a geometry table. The table is the single place that knows where each input sits: hit
//! testing, keyboard navigation and drawing all read it. Another model gets its own table
//! (see [`art_for`]). Colours come from the widget's foreground colour, so light and dark
//! themes both work.

use eightbitdo_proto::profile::Button;
use gtk::cairo;
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::OnceLock;

pub const WIDTH: f64 = 400.0;
pub const HEIGHT: f64 = 250.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Circle { cx: f64, cy: f64, r: f64 },
    Rect { x: f64, y: f64, w: f64, h: f64, r: f64 },
}

impl Shape {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        match *self {
            Shape::Circle { cx, cy, r } => (px - cx).hypot(py - cy) <= r,
            Shape::Rect { x, y, w, h, .. } => px >= x && px <= x + w && py >= y && py <= y + h,
        }
    }
    pub fn centre(&self) -> (f64, f64) {
        match *self {
            Shape::Circle { cx, cy, .. } => (cx, cy),
            Shape::Rect { x, y, w, h, .. } => (x + w / 2.0, y + h / 2.0),
        }
    }
    pub fn bbox(&self) -> (f64, f64, f64, f64) {
        match *self {
            Shape::Circle { cx, cy, r } => (cx - r, cy - r, 2.0 * r, 2.0 * r),
            Shape::Rect { x, y, w, h, .. } => (x, y, w, h),
        }
    }
    fn mirrored(&self) -> Shape {
        match *self {
            Shape::Circle { cx, cy, r } => Shape::Circle { cx: WIDTH - cx, cy, r },
            Shape::Rect { x, y, w, h, r } => Shape::Rect { x: WIDTH - x - w, y, w, h, r },
        }
    }
    fn path(&self, cr: &cairo::Context) {
        match *self {
            Shape::Circle { cx, cy, r } => {
                cr.new_sub_path();
                cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
            }
            Shape::Rect { x, y, w, h, r } => {
                let r = r.min(w / 2.0).min(h / 2.0);
                cr.new_sub_path();
                cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
                cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
                cr.arc(x + r, y + h - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
                cr.arc(x + r, y + r, r, std::f64::consts::PI, 3.0 * std::f64::consts::FRAC_PI_2);
                cr.close_path();
            }
        }
    }
}

/// A clickable input.
#[derive(Debug, Clone, Copy)]
pub struct Hotspot {
    pub button: Button,
    pub shape: Shape,
    /// Short text inside the shape.
    pub label: &'static str,
}

/// Parts of the body outline; unioned by drawing the outline pass first.
#[derive(Debug, Clone, Copy)]
pub enum Body {
    Rect(Shape),
    /// Thick line with round caps (the grips).
    Capsule { x1: f64, y1: f64, x2: f64, y2: f64, width: f64 },
}

/// Non-interactive details.
#[derive(Debug, Clone, Copy)]
pub enum Decor {
    /// Ring around a stick or the D-pad centre.
    Well(Shape),
    /// Small filled detail (LED, port).
    Fill(Shape),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    Front,
    Back,
}

#[derive(Debug, Clone)]
pub struct ViewArt {
    pub body: Vec<Body>,
    pub decor: Vec<Decor>,
    pub hotspots: Vec<Hotspot>,
}

#[derive(Debug, Clone)]
pub struct ControllerArt {
    pub front: ViewArt,
    pub back: ViewArt,
}

impl ControllerArt {
    pub fn view(&self, v: View) -> &ViewArt {
        match v {
            View::Front => &self.front,
            View::Back => &self.back,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

impl ViewArt {
    pub fn hit(&self, x: f64, y: f64) -> Option<Button> {
        // Later entries are drawn on top; small shapes come last.
        self.hotspots.iter().rev().find(|h| h.shape.contains(x, y)).map(|h| h.button)
    }

    pub fn spot(&self, b: Button) -> Option<&Hotspot> {
        self.hotspots.iter().find(|h| h.button == b)
    }

    /// Nearest hotspot in a direction, for arrow-key navigation.
    pub fn neighbour(&self, from: Button, dir: Dir) -> Option<Button> {
        let (fx, fy) = self.spot(from)?.shape.centre();
        self.hotspots
            .iter()
            .filter(|h| h.button != from)
            .filter_map(|h| {
                let (cx, cy) = h.shape.centre();
                let (dx, dy) = (cx - fx, cy - fy);
                let (along, across) = match dir {
                    Dir::Left => (-dx, dy.abs()),
                    Dir::Right => (dx, dy.abs()),
                    Dir::Up => (-dy, dx.abs()),
                    Dir::Down => (dy, dx.abs()),
                };
                // Within a 60 degree cone around the direction.
                (along > 1.0 && across <= along * 1.7).then_some((h.button, along + across * 2.0))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(b, _)| b)
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64, r: f64) -> Shape {
    Shape::Rect { x, y, w, h, r }
}
fn circle(cx: f64, cy: f64, r: f64) -> Shape {
    Shape::Circle { cx, cy, r }
}
fn hs(button: Button, shape: Shape, label: &'static str) -> Hotspot {
    Hotspot { button, shape, label }
}

fn ultimate2() -> ControllerArt {
    let body = vec![
        Body::Rect(rect(75.0, 62.0, 250.0, 105.0, 42.0)),
        Body::Capsule { x1: 112.0, y1: 120.0, x2: 82.0, y2: 200.0, width: 74.0 },
        Body::Capsule { x1: 288.0, y1: 120.0, x2: 318.0, y2: 200.0, width: 74.0 },
    ];
    let front = ViewArt {
        body: body.clone(),
        decor: vec![
            Decor::Well(circle(125.0, 104.0, 31.0)),
            Decor::Well(circle(240.0, 160.0, 31.0)),
            Decor::Fill(circle(160.0, 158.0, 6.0)),
            Decor::Fill(circle(200.0, 150.0, 4.0)),
            Decor::Fill(rect(186.0, 58.0, 28.0, 5.0, 2.5)),
        ],
        hotspots: vec![
            hs(Button::Lt, rect(82.0, 16.0, 64.0, 18.0, 7.0), "LT"),
            hs(Button::Rt, rect(254.0, 16.0, 64.0, 18.0, 7.0), "RT"),
            hs(Button::Lb, rect(78.0, 38.0, 72.0, 17.0, 7.0), "LB"),
            hs(Button::Rb, rect(250.0, 38.0, 72.0, 17.0, 7.0), "RB"),
            hs(Button::L3, circle(125.0, 104.0, 23.0), "L3"),
            hs(Button::R3, circle(240.0, 160.0, 23.0), "R3"),
            hs(Button::Up, rect(152.0, 132.0, 16.0, 22.0, 4.0), ""),
            hs(Button::Down, rect(152.0, 162.0, 16.0, 22.0, 4.0), ""),
            hs(Button::Left, rect(134.0, 150.0, 22.0, 16.0, 4.0), ""),
            hs(Button::Right, rect(164.0, 150.0, 22.0, 16.0, 4.0), ""),
            hs(Button::Y, circle(278.0, 80.0, 12.0), "Y"),
            hs(Button::A, circle(278.0, 126.0, 12.0), "A"),
            hs(Button::X, circle(255.0, 103.0, 12.0), "X"),
            hs(Button::B, circle(301.0, 103.0, 12.0), "B"),
            hs(Button::Select, circle(178.0, 104.0, 8.0), ""),
            hs(Button::Start, circle(222.0, 104.0, 8.0), ""),
            hs(Button::Home, circle(200.0, 82.0, 11.0), "H"),
            hs(Button::Share, rect(190.0, 120.0, 20.0, 11.0, 5.0), ""),
            hs(Button::P3, rect(65.0, 148.0, 15.0, 34.0, 7.0), "L4"),
            hs(Button::P4, rect(320.0, 148.0, 15.0, 34.0, 7.0), "R4"),
        ],
    };
    let back = ViewArt {
        body,
        decor: vec![
            Decor::Fill(rect(186.0, 58.0, 28.0, 5.0, 2.5)),
            Decor::Well(circle(200.0, 118.0, 20.0)),
            Decor::Fill(circle(200.0, 118.0, 5.0)),
        ],
        // Seen from behind, the physical right side is on the left of the picture.
        hotspots: [
            hs(Button::Lt, rect(82.0, 16.0, 64.0, 18.0, 7.0), "LT"),
            hs(Button::Rt, rect(254.0, 16.0, 64.0, 18.0, 7.0), "RT"),
            hs(Button::Lb, rect(78.0, 38.0, 72.0, 17.0, 7.0), "LB"),
            hs(Button::Rb, rect(250.0, 38.0, 72.0, 17.0, 7.0), "RB"),
        ]
        .into_iter()
        .map(|h| Hotspot { shape: h.shape.mirrored(), ..h })
        .chain([
            // P1 = right paddle (picture left), P2 = left paddle (picture right).
            hs(Button::P1, rect(84.0, 100.0, 24.0, 84.0, 11.0), "P1"),
            hs(Button::P2, rect(292.0, 100.0, 24.0, 84.0, 11.0), "P2"),
        ])
        .collect(),
    };
    ControllerArt { front, back }
}

/// Drawing for a model key of the daemon state. Only the Ultimate 2 exists; others fall back to it.
pub fn art_for(_model: &str) -> &'static ControllerArt {
    static ART: OnceLock<ControllerArt> = OnceLock::new();
    ART.get_or_init(ultimate2)
}

struct ArtState {
    art: &'static ControllerArt,
    view: View,
    interactive: bool,
    hover: Option<Button>,
    selected: Option<Button>,
    changed: HashSet<Button>,
    highlight: Vec<Button>,
    on_select: Option<Rc<dyn Fn(Button)>>,
}

/// The illustration as a widget.
#[derive(Clone)]
pub struct Art {
    pub area: gtk::DrawingArea,
    st: Rc<RefCell<ArtState>>,
}

fn rgba(c: &gtk::gdk::RGBA, a: f64) -> (f64, f64, f64, f64) {
    (f64::from(c.red()), f64::from(c.green()), f64::from(c.blue()), a)
}

impl Art {
    pub fn new(model: &str, interactive: bool) -> Art {
        let area = gtk::DrawingArea::builder().hexpand(true).content_width(300).content_height(190).build();
        let st = Rc::new(RefCell::new(ArtState {
            art: art_for(model),
            view: View::Front,
            interactive,
            hover: None,
            selected: None,
            changed: HashSet::new(),
            highlight: Vec::new(),
            on_select: None,
        }));
        let art = Art { area, st };
        art.area.update_property(&[gtk::accessible::Property::Label("Controller illustration")]);
        {
            let st = art.st.clone();
            art.area.set_draw_func(move |area, cr, w, h| draw(area, cr, w, h, &st.borrow()));
        }
        if interactive {
            art.area.set_focusable(true);
            art.area.set_can_focus(true);
            let motion = gtk::EventControllerMotion::new();
            {
                let art = art.clone();
                motion.connect_motion(move |_, x, y| {
                    let hit = art.hit_at(x, y);
                    let changed = art.st.borrow().hover != hit;
                    if changed {
                        art.st.borrow_mut().hover = hit;
                        art.area.set_cursor_from_name(hit.map(|_| "pointer"));
                        art.area.queue_draw();
                    }
                });
            }
            {
                let art = art.clone();
                motion.connect_leave(move |_| {
                    art.st.borrow_mut().hover = None;
                    art.area.queue_draw();
                });
            }
            art.area.add_controller(motion);
            let click = gtk::GestureClick::new();
            {
                let art = art.clone();
                click.connect_pressed(move |_, _, x, y| {
                    art.area.grab_focus();
                    if let Some(b) = art.hit_at(x, y) {
                        art.select(b);
                    }
                });
            }
            art.area.add_controller(click);
            let keys = gtk::EventControllerKey::new();
            {
                let art = art.clone();
                keys.connect_key_pressed(move |_, key, _, _| {
                    let dir = match key {
                        gtk::gdk::Key::Left => Dir::Left,
                        gtk::gdk::Key::Right => Dir::Right,
                        gtk::gdk::Key::Up => Dir::Up,
                        gtk::gdk::Key::Down => Dir::Down,
                        _ => return glib::Propagation::Proceed,
                    };
                    let (view, cur, art_ref) = {
                        let s = art.st.borrow();
                        (s.view, s.selected, s.art)
                    };
                    let v = art_ref.view(view);
                    let next = match cur.filter(|c| v.spot(*c).is_some()) {
                        Some(c) => v.neighbour(c, dir),
                        None => v.hotspots.first().map(|h| h.button),
                    };
                    if let Some(n) = next {
                        art.select(n);
                    }
                    glib::Propagation::Stop
                });
            }
            art.area.add_controller(keys);
        }
        art
    }

    fn view_art(&self) -> (&'static ControllerArt, View) {
        let s = self.st.borrow();
        (s.art, s.view)
    }

    fn transform(&self) -> (f64, f64, f64) {
        let (w, h) = (f64::from(self.area.width()), f64::from(self.area.height()));
        let s = (w / WIDTH).min(h / HEIGHT);
        (s, (w - WIDTH * s) / 2.0, (h - HEIGHT * s) / 2.0)
    }

    fn hit_at(&self, x: f64, y: f64) -> Option<Button> {
        let (s, ox, oy) = self.transform();
        if s <= 0.0 {
            return None;
        }
        let (art, view) = self.view_art();
        art.view(view).hit((x - ox) / s, (y - oy) / s)
    }

    /// Selects an input and calls the selection callback.
    pub fn select(&self, b: Button) {
        let cb = {
            let mut s = self.st.borrow_mut();
            s.selected = Some(b);
            s.on_select.clone()
        };
        self.area.queue_draw();
        if let Some(cb) = cb {
            cb(b);
        }
    }

    pub fn connect_selected(&self, f: impl Fn(Button) + 'static) {
        self.st.borrow_mut().on_select = Some(Rc::new(f));
    }

    pub fn set_view(&self, v: View) {
        self.st.borrow_mut().view = v;
        self.area.queue_draw();
    }

    /// Sets the selection without calling the callback.
    pub fn set_selected(&self, b: Option<Button>) {
        self.st.borrow_mut().selected = b;
        self.area.queue_draw();
    }

    /// Inputs drawn with a marker (remapped away from the default).
    pub fn set_changed(&self, set: HashSet<Button>) {
        self.st.borrow_mut().changed = set;
        self.area.queue_draw();
    }

    /// Inputs a page wants to point at (for example the sticks on the stick page).
    pub fn set_highlight(&self, list: &[Button]) {
        self.st.borrow_mut().highlight = list.to_vec();
        self.area.queue_draw();
    }
}

fn draw(area: &gtk::DrawingArea, cr: &cairo::Context, w: i32, h: i32, st: &ArtState) {
    let fg = area.color();
    let dark = adw::StyleManager::default().is_dark();
    let accent = if dark { (0.47, 0.68, 0.93) } else { (0.21, 0.52, 0.89) };
    let (w, h) = (f64::from(w), f64::from(h));
    let s = (w / WIDTH).min(h / HEIGHT);
    cr.translate((w - WIDTH * s) / 2.0, (h - HEIGHT * s) / 2.0);
    cr.scale(s, s);
    let v = st.art.view(st.view);

    // Body: outline pass, then fill, so overlapping parts form one silhouette.
    let outline_w = 3.0;
    let body_path = |cr: &cairo::Context, grow: f64| {
        for b in &v.body {
            match *b {
                Body::Rect(sh) => {
                    let (x, y, bw, bh) = sh.bbox();
                    let r = if let Shape::Rect { r, .. } = sh { r } else { 0.0 };
                    Shape::Rect { x: x - grow, y: y - grow, w: bw + 2.0 * grow, h: bh + 2.0 * grow, r: r + grow }.path(cr);
                }
                Body::Capsule { x1, y1, x2, y2, width } => {
                    cr.new_sub_path();
                    let r = width / 2.0 + grow;
                    let (dx, dy) = (x2 - x1, y2 - y1);
                    let a = dy.atan2(dx);
                    cr.arc(x1, y1, r, a + std::f64::consts::FRAC_PI_2, a + 3.0 * std::f64::consts::FRAC_PI_2);
                    cr.arc(x2, y2, r, a - std::f64::consts::FRAC_PI_2, a + std::f64::consts::FRAC_PI_2);
                    cr.close_path();
                }
            }
        }
    };
    let (r, g, b, a) = rgba(&fg, 0.45);
    cr.set_source_rgba(r, g, b, a);
    body_path(cr, outline_w / 2.0);
    cr.set_fill_rule(cairo::FillRule::Winding);
    let _ = cr.fill();
    // Opaque base so the outline does not shine through, then the tinted body.
    let bg = if dark { (0.2, 0.2, 0.21) } else { (0.97, 0.97, 0.97) };
    cr.set_source_rgb(bg.0, bg.1, bg.2);
    body_path(cr, -outline_w / 2.0);
    let _ = cr.fill();
    let (r, g, b, a) = rgba(&fg, 0.07);
    cr.set_source_rgba(r, g, b, a);
    body_path(cr, -outline_w / 2.0);
    let _ = cr.fill();

    for d in &v.decor {
        match *d {
            Decor::Well(sh) => {
                let (r, g, b, a) = rgba(&fg, 0.25);
                cr.set_source_rgba(r, g, b, a);
                cr.set_line_width(2.0);
                sh.path(cr);
                let _ = cr.stroke();
            }
            Decor::Fill(sh) => {
                let (r, g, b, a) = rgba(&fg, 0.25);
                cr.set_source_rgba(r, g, b, a);
                sh.path(cr);
                let _ = cr.fill();
            }
        }
    }

    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    for hsp in &v.hotspots {
        let selected = st.selected == Some(hsp.button);
        let hover = st.interactive && st.hover == Some(hsp.button);
        let lit = st.highlight.contains(&hsp.button);
        // Base
        let base = if selected {
            (accent.0, accent.1, accent.2, 1.0)
        } else if lit {
            (accent.0, accent.1, accent.2, 0.55)
        } else if hover {
            (accent.0, accent.1, accent.2, 0.4)
        } else {
            rgba(&fg, 0.16)
        };
        cr.set_source_rgba(base.0, base.1, base.2, base.3);
        hsp.shape.path(cr);
        let _ = cr.fill_preserve();
        let edge = if selected || lit || hover { (accent.0, accent.1, accent.2, 1.0) } else { rgba(&fg, 0.5) };
        cr.set_source_rgba(edge.0, edge.1, edge.2, edge.3);
        cr.set_line_width(1.5);
        let _ = cr.stroke();

        if !hsp.label.is_empty() {
            let (bx, by, bw, bh) = hsp.shape.bbox();
            let size = if hsp.label.len() > 1 { 9.0 } else { 11.0 };
            cr.set_font_size(size);
            if let Ok(ext) = cr.text_extents(hsp.label) {
                if selected {
                    cr.set_source_rgb(1.0, 1.0, 1.0);
                } else {
                    let (r, g, b, a) = rgba(&fg, 0.85);
                    cr.set_source_rgba(r, g, b, a);
                }
                cr.move_to(bx + bw / 2.0 - ext.width() / 2.0 - ext.x_bearing(), by + bh / 2.0 - ext.height() / 2.0 - ext.y_bearing());
                let _ = cr.show_text(hsp.label);
            }
        }
        if st.changed.contains(&hsp.button) {
            let (bx, by, bw, _) = hsp.shape.bbox();
            cr.set_source_rgb(0.96, 0.62, 0.07);
            cr.new_sub_path();
            cr.arc(bx + bw - 1.0, by + 1.0, 4.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(bg.0, bg.1, bg.2, 1.0);
            cr.set_line_width(1.2);
            let _ = cr.stroke();
        }
    }

    if st.interactive && area.has_focus() && st.selected.is_none() {
        let (r, g, b, a) = rgba(&fg, 0.4);
        cr.set_source_rgba(r, g, b, a);
        cr.set_line_width(2.0);
        cr.rectangle(1.0, 1.0, WIDTH - 2.0, HEIGHT - 2.0);
        let _ = cr.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_button_has_a_hotspot_in_some_view() {
        let art = art_for("ultimate2");
        for b in Button::ALL {
            assert!(
                art.front.spot(b).is_some() || art.back.spot(b).is_some(),
                "{b:?} has no hotspot"
            );
        }
    }

    #[test]
    fn hotspots_are_inside_the_canvas_and_do_not_overlap() {
        let art = art_for("ultimate2");
        for v in [&art.front, &art.back] {
            for (i, a) in v.hotspots.iter().enumerate() {
                let (x, y, w, h) = a.shape.bbox();
                assert!(x >= 0.0 && y >= 0.0 && x + w <= WIDTH && y + h <= HEIGHT, "{:?} outside", a.button);
                let (cx, cy) = a.shape.centre();
                for b in &v.hotspots[i + 1..] {
                    assert!(!b.shape.contains(cx, cy), "{:?} covers the centre of {:?}", b.button, a.button);
                    let (bx, by) = b.shape.centre();
                    assert!(!a.shape.contains(bx, by), "{:?} covers the centre of {:?}", a.button, b.button);
                }
            }
        }
    }

    #[test]
    fn clicking_the_centre_hits_the_button() {
        let art = art_for("ultimate2");
        for v in [&art.front, &art.back] {
            for h in &v.hotspots {
                let (x, y) = h.shape.centre();
                assert_eq!(v.hit(x, y), Some(h.button));
            }
            assert_eq!(v.hit(1.0, 1.0), None);
        }
    }

    #[test]
    fn back_view_mirrors_the_shoulders_and_puts_right_paddle_on_the_left() {
        let art = art_for("ultimate2");
        let lb_front = art.front.spot(Button::Lb).unwrap().shape.centre().0;
        let lb_back = art.back.spot(Button::Lb).unwrap().shape.centre().0;
        assert!((lb_front + lb_back - WIDTH).abs() < 1e-9);
        assert!(art.back.spot(Button::P1).unwrap().shape.centre().0 < WIDTH / 2.0);
        assert!(art.back.spot(Button::P2).unwrap().shape.centre().0 > WIDTH / 2.0);
    }

    #[test]
    fn arrow_navigation_follows_the_layout() {
        let v = &art_for("ultimate2").front;
        assert_eq!(v.neighbour(Button::A, Dir::Up), Some(Button::Y));
        assert!(v.neighbour(Button::A, Dir::Left).is_some());
        assert_eq!(v.neighbour(Button::Up, Dir::Down), Some(Button::Down));
        assert_eq!(v.neighbour(Button::Lb, Dir::Up), Some(Button::Lt));
        // Every hotspot can be reached from the first by arrows (no dead islands).
        let mut seen = HashSet::from([v.hotspots[0].button]);
        let mut todo = vec![v.hotspots[0].button];
        while let Some(b) = todo.pop() {
            for d in [Dir::Left, Dir::Right, Dir::Up, Dir::Down] {
                if let Some(n) = v.neighbour(b, d)
                    && seen.insert(n)
                {
                    todo.push(n);
                }
            }
        }
        let missing: Vec<_> = v.hotspots.iter().filter(|h| !seen.contains(&h.button)).map(|h| h.button).collect();
        assert!(missing.is_empty(), "unreachable by arrows: {missing:?}");
    }
}
