//! The controller illustration: original SVG artwork in three views (front, back, top) with a
//! hit-test table. `data/art/hotspots.json` (written by `data/art/gen.py` together with the SVGs)
//! is the single place that knows where each input sits; hit testing, keyboard navigation and the
//! selection ring all read it. The artwork is rasterised with librsvg through gdk-pixbuf at the
//! size it is shown, once per size and theme. Selection, hover, "changed" dots and highlights
//! are drawn on top of the picture, so the art itself never changes.

use eightbitdo_proto::profile::Button;
use gtk::cairo;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Circle { cx: f64, cy: f64, r: f64 },
    Rect { x: f64, y: f64, w: f64, h: f64 },
    Polygon(Vec<(f64, f64)>),
}

impl Shape {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        match self {
            Shape::Circle { cx, cy, r } => (px - cx).hypot(py - cy) <= *r,
            Shape::Rect { x, y, w, h } => px >= *x && px <= x + w && py >= *y && py <= y + h,
            Shape::Polygon(p) => {
                // Even-odd ray casting.
                let mut inside = false;
                let mut j = p.len().wrapping_sub(1);
                for i in 0..p.len() {
                    let ((xi, yi), (xj, yj)) = (p[i], p[j]);
                    if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
                        inside = !inside;
                    }
                    j = i;
                }
                inside
            }
        }
    }

    pub fn bbox(&self) -> (f64, f64, f64, f64) {
        match self {
            Shape::Circle { cx, cy, r } => (cx - r, cy - r, 2.0 * r, 2.0 * r),
            Shape::Rect { x, y, w, h } => (*x, *y, *w, *h),
            Shape::Polygon(p) => {
                let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                for (x, y) in p {
                    x0 = x0.min(*x);
                    y0 = y0.min(*y);
                    x1 = x1.max(*x);
                    y1 = y1.max(*y);
                }
                (x0, y0, x1 - x0, y1 - y0)
            }
        }
    }

    pub fn centre(&self) -> (f64, f64) {
        let (x, y, w, h) = self.bbox();
        (x + w / 2.0, y + h / 2.0)
    }

    fn path(&self, cr: &cairo::Context) {
        match self {
            Shape::Circle { cx, cy, r } => {
                cr.new_sub_path();
                cr.arc(*cx, *cy, *r, 0.0, std::f64::consts::TAU);
            }
            Shape::Rect { x, y, w, h } => cr.rectangle(*x, *y, *w, *h),
            Shape::Polygon(p) => {
                cr.new_sub_path();
                for (i, (x, y)) in p.iter().enumerate() {
                    if i == 0 {
                        cr.move_to(*x, *y);
                    } else {
                        cr.line_to(*x, *y);
                    }
                }
                cr.close_path();
            }
        }
    }
}

/// A clickable input.
#[derive(Debug, Clone)]
pub struct Hotspot {
    pub button: Button,
    pub shape: Shape,
    /// The shape the selection ring follows (the key itself, not the ring around a stick).
    pub visual: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    Front,
    Back,
    Top,
}

impl View {
    #[cfg(test)]
    fn name(self) -> &'static str {
        match self {
            View::Front => "front",
            View::Back => "back",
            View::Top => "top",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ViewArt {
    pub size: (f64, f64),
    /// In paint order; hit testing runs backwards.
    pub hotspots: Vec<Hotspot>,
}

#[derive(Debug, Clone)]
pub struct ControllerArt {
    pub front: ViewArt,
    pub back: ViewArt,
    pub top: ViewArt,
}

impl ControllerArt {
    pub fn view(&self, v: View) -> &ViewArt {
        match v {
            View::Front => &self.front,
            View::Back => &self.back,
            View::Top => &self.top,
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
        self.hotspots.iter().rev().find(|h| h.shape.contains(x, y)).map(|h| h.button)
    }

    /// The shape that stands for a button in this view.
    pub fn spot(&self, b: Button) -> Option<&Hotspot> {
        self.hotspots.iter().find(|h| h.button == b && h.visual)
    }

    /// Nearest button in a direction, for arrow-key navigation.
    pub fn neighbour(&self, from: Button, dir: Dir) -> Option<Button> {
        let (fx, fy) = self.spot(from)?.shape.centre();
        self.hotspots
            .iter()
            .filter(|h| h.visual && h.button != from)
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

/// What is held on the controller, as the picture shows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pressed {
    /// Each with how far it is pressed: 1 for a button, up to 1 for a trigger.
    pub buttons: Vec<(Button, f64)>,
    /// Where the left and the right stick point (-1..1 per axis, y down); `None` in the middle.
    pub sticks: [Option<[f64; 2]>; 2],
}

/// How far a stick is moved on purpose. It is never quite still, and less than this must not take the user
/// off the view that they chose.
const STICK_USED: f64 = 0.5;

/// The button to turn the picture to: one that was pressed just now, or the stick that was moved, if `view`
/// shows none of those.
fn turn_to(before: &Pressed, now: &Pressed, view: &ViewArt) -> Option<Button> {
    let held = |b: &Button| before.buttons.iter().any(|(was, _)| was == b);
    let used = |p: &Pressed, i: usize| p.sticks[i].is_some_and(|[x, y]| x.hypot(y) >= STICK_USED);
    let moved = [Button::L3, Button::R3].into_iter().enumerate().filter(|(i, _)| used(now, *i) && !used(before, *i));
    let new: Vec<_> = now.buttons.iter().map(|(b, _)| *b).filter(|b| !held(b)).chain(moved.map(|(_, b)| b)).collect();
    if new.iter().any(|b| view.spot(*b).is_some()) { None } else { new.first().copied() }
}

/// How a selection was made. The Buttons page moves the keyboard focus to the list for a click or
/// Enter, but not for the arrow keys: they must keep stepping through the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Pointer,
    Arrow,
    Enter,
}

/// What a key does in the picture; `None`: not ours (focus navigation goes on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyAction {
    Move(Dir),
    Enter,
    Clear,
}

fn key_action(key: gtk::gdk::Key, has_selection: bool) -> Option<KeyAction> {
    use gtk::gdk::Key;
    Some(match key {
        Key::Left => KeyAction::Move(Dir::Left),
        Key::Right => KeyAction::Move(Dir::Right),
        Key::Up => KeyAction::Move(Dir::Up),
        Key::Down => KeyAction::Move(Dir::Down),
        Key::Return | Key::KP_Enter | Key::space if has_selection => KeyAction::Enter,
        Key::Escape if has_selection => KeyAction::Clear,
        _ => return None,
    })
}

/// Selection after a click: the selected button again, or an empty spot (`None`), deselects.
pub fn after_click(current: Option<Button>, hit: Option<Button>) -> Option<Button> {
    hit.filter(|b| current != Some(*b))
}

/// Selection after switching the view: kept only if the button is visible in the new view.
pub fn after_view_switch(current: Option<Button>, view: &ViewArt) -> Option<Button> {
    current.filter(|b| view.spot(*b).is_some())
}

#[derive(Deserialize)]
struct RawFile {
    #[serde(rename = "viewBox")]
    view_box: std::collections::HashMap<String, [f64; 4]>,
    hotspots: Vec<RawSpot>,
}

#[derive(Deserialize)]
struct RawSpot {
    id: String,
    view: String,
    shape: String,
    cx: Option<f64>,
    cy: Option<f64>,
    r: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    points: Option<Vec<[f64; 2]>>,
}

/// Which input an element id of the artwork stands for. P1..P4 are the vendor's names for the
/// extra inputs; the pairing with the physical paddles is a hypothesis (see the README): P1 is
/// the right back paddle (PR), P2 the left one (PL), P3 is L4 and P4 is R4. Decorative elements
/// (star, profile pill) have no input.
pub fn button_for_id(id: &str) -> Option<Button> {
    Some(match id {
        "btn-a" => Button::A,
        "btn-b" => Button::B,
        "btn-x" => Button::X,
        "btn-y" => Button::Y,
        "btn-up" => Button::Up,
        "btn-down" => Button::Down,
        "btn-left" => Button::Left,
        "btn-right" => Button::Right,
        "btn-lb" => Button::Lb,
        "btn-rb" => Button::Rb,
        "btn-lt" | "trigger-lt" => Button::Lt,
        "btn-rt" | "trigger-rt" => Button::Rt,
        "btn-l3" | "stick-left" => Button::L3,
        "btn-r3" | "stick-right" => Button::R3,
        "btn-select" => Button::Select,
        "btn-start" => Button::Start,
        "btn-home" => Button::Home,
        "btn-share" => Button::Share,
        "btn-pr" => Button::P1,
        "btn-pl" => Button::P2,
        "btn-l4" => Button::P3,
        "btn-r4" => Button::P4,
        _ => return None,
    })
}

fn parse(json: &str) -> ControllerArt {
    let raw: RawFile = serde_json::from_str(json).expect("hotspots.json is valid");
    let view = |name: &str| {
        let vb = raw.view_box[name];
        let mut hotspots: Vec<Hotspot> = Vec::new();
        for s in raw.hotspots.iter().filter(|s| s.view == name) {
            let Some(button) = button_for_id(&s.id) else { continue };
            let shape = match s.shape.as_str() {
                "circle" => Shape::Circle { cx: s.cx.unwrap_or(0.0), cy: s.cy.unwrap_or(0.0), r: s.r.unwrap_or(0.0) },
                "rect" => Shape::Rect {
                    x: s.x.unwrap_or(0.0),
                    y: s.y.unwrap_or(0.0),
                    w: s.w.unwrap_or(0.0),
                    h: s.h.unwrap_or(0.0),
                },
                _ => Shape::Polygon(s.points.iter().flatten().map(|p| (p[0], p[1])).collect()),
            };
            // The key itself ("btn-*") is what the ring follows; a surrounding "stick-*" or
            // "trigger-*" shape only widens the click target.
            hotspots.push(Hotspot { button, shape, visual: s.id.starts_with("btn-") });
        }
        ViewArt { size: (vb[2], vb[3]), hotspots }
    };
    ControllerArt { front: view("front"), back: view("back"), top: view("top") }
}

/// Drawing for a model key of the daemon state. Only the Ultimate 2 exists; others fall back to it.
pub fn art_for(_model: &str) -> &'static ControllerArt {
    static ART: OnceLock<ControllerArt> = OnceLock::new();
    ART.get_or_init(|| parse(include_str!("../data/art/hotspots.json")))
}

/// The three profile LEDs of the front view (viewBox units, from `controller-front.svg`).
const PROFILE_LEDS: [(f64, f64); 3] = [(450.0, 336.5), (450.0, 353.5), (450.0, 371.0)];
const LED_OFF: [&str; 2] = ["#5e5c64", "#77767b"];
const LED_ON: [&str; 2] = ["#3584e4", "#62a0ea"];

fn svg_bytes(view: View, dark: bool) -> &'static [u8] {
    match (view, dark) {
        (View::Front, false) => include_bytes!("../data/art/controller-front.svg"),
        (View::Front, true) => include_bytes!("../data/art/controller-front-dark.svg"),
        (View::Back, false) => include_bytes!("../data/art/controller-back.svg"),
        (View::Back, true) => include_bytes!("../data/art/controller-back-dark.svg"),
        (View::Top, false) => include_bytes!("../data/art/controller-top.svg"),
        (View::Top, true) => include_bytes!("../data/art/controller-top-dark.svg"),
    }
}

type OnSelect = Rc<dyn Fn(Option<Button>, Pick)>;

/// View, dark, lit LED, pixel width, pixel height.
type RasterKey = (View, bool, Option<usize>, i32, i32);

struct ArtState {
    art: &'static ControllerArt,
    view: View,
    interactive: bool,
    hover: Option<Button>,
    selected: Option<Button>,
    changed: HashSet<Button>,
    highlight: Vec<Button>,
    pressed: Pressed,
    on_select: Option<OnSelect>,
    /// Called when the pointer moves onto another button of the picture (`None`: none).
    on_hover: Option<Rc<dyn Fn(Option<Button>)>>,
    /// Rasterised art: (view, dark, pixel width, pixel height) and the picture.
    /// Active profile 0..2: LEDs 1 to N are lit in the front view; `None` lights none.
    active_profile: Option<usize>,
    cache: Option<(RasterKey, Option<Pixbuf>)>,
}

/// The illustration as a widget.
#[derive(Clone)]
pub struct Art {
    pub area: gtk::DrawingArea,
    st: Rc<RefCell<ArtState>>,
}

pub(crate) const ACCENT_LIGHT: (f64, f64, f64) = (0.21, 0.52, 0.89);
pub(crate) const ACCENT_DARK: (f64, f64, f64) = (0.38, 0.63, 0.92);
/// The "differs from the factory setting" dot, in the picture and in the list, in both themes.
pub(crate) const CHANGED_DOT: (f64, f64, f64) = (0.96, 0.62, 0.07);

/// What is pressed on the controller: neither the selection nor the dots, nor a letter on a key.
const PRESSED_LIGHT: (f64, f64, f64) = (0.57, 0.25, 0.67);
const PRESSED_DARK: (f64, f64, f64) = (0.86, 0.54, 0.87);

/// A colour as CSS `rgb(r, g, b)`.
pub(crate) fn css_rgb(c: (f64, f64, f64)) -> String {
    let b = |v: f64| (v * 255.0).round() as u8;
    format!("rgb({}, {}, {})", b(c.0), b(c.1), b(c.2))
}

impl Art {
    pub fn new(model: &str, interactive: bool) -> Art {
        let area = gtk::DrawingArea::builder().hexpand(true).content_width(300).content_height(230).build();
        let st = Rc::new(RefCell::new(ArtState {
            art: art_for(model),
            view: View::Front,
            interactive,
            hover: None,
            selected: None,
            changed: HashSet::new(),
            highlight: Vec::new(),
            pressed: Pressed::default(),
            on_select: None,
            on_hover: None,
            active_profile: None,
            cache: None,
        }));
        let art = Art { area, st };
        art.area.update_property(&[gtk::accessible::Property::Label("Controller illustration")]);
        {
            let st = art.st.clone();
            art.area.set_draw_func(move |area, cr, w, h| draw(area, cr, w, h, &mut st.borrow_mut()));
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
                        let f = art.st.borrow().on_hover.clone();
                        if let Some(f) = f {
                            f(hit);
                        }
                    }
                });
            }
            {
                let art = art.clone();
                motion.connect_leave(move |_| {
                    art.st.borrow_mut().hover = None;
                    art.area.queue_draw();
                    let f = art.st.borrow().on_hover.clone();
                    if let Some(f) = f {
                        f(None);
                    }
                });
            }
            art.area.add_controller(motion);
            let click = gtk::GestureClick::new();
            {
                let art = art.clone();
                click.connect_pressed(move |_, _, x, y| {
                    art.area.grab_focus();
                    let (cur, hit) = (art.st.borrow().selected, art.hit_at(x, y));
                    match after_click(cur, hit) {
                        Some(b) => art.pick(b, Pick::Pointer),
                        None => art.deselect(),
                    }
                });
            }
            art.area.add_controller(click);
            let keys = gtk::EventControllerKey::new();
            {
                let art = art.clone();
                keys.connect_key_pressed(move |_, key, _, _| {
                    let selected = art.st.borrow().selected;
                    let dir = match key_action(key, selected.is_some()) {
                        None => return glib::Propagation::Proceed,
                        Some(KeyAction::Clear) => {
                            art.deselect();
                            return glib::Propagation::Stop;
                        }
                        Some(KeyAction::Enter) => {
                            if let Some(b) = selected {
                                art.pick(b, Pick::Enter);
                            }
                            return glib::Propagation::Stop;
                        }
                        Some(KeyAction::Move(d)) => d,
                    };
                    let (view, cur, art_ref) = {
                        let s = art.st.borrow();
                        (s.view, s.selected, s.art)
                    };
                    let v = art_ref.view(view);
                    let next = match cur.filter(|c| v.spot(*c).is_some()) {
                        Some(c) => v.neighbour(c, dir),
                        None => v.hotspots.iter().find(|h| h.visual).map(|h| h.button),
                    };
                    if let Some(n) = next {
                        art.pick(n, Pick::Arrow);
                    }
                    glib::Propagation::Stop
                });
            }
            art.area.add_controller(keys);
        }
        art
    }

    /// (scale, x offset, y offset) from view units to widget pixels.
    pub(crate) fn transform(&self) -> (f64, f64, f64) {
        let (w, h) = (f64::from(self.area.width()), f64::from(self.area.height()));
        let s = self.st.borrow();
        let (vw, vh) = s.art.view(s.view).size;
        let k = (w / vw).min(h / vh);
        (k, (w - vw * k) / 2.0, (h - vh * k) / 2.0)
    }

    fn hit_at(&self, x: f64, y: f64) -> Option<Button> {
        let (k, ox, oy) = self.transform();
        if k <= 0.0 {
            return None;
        }
        let s = self.st.borrow();
        s.art.view(s.view).hit((x - ox) / k, (y - oy) / k)
    }

    /// Selects an input and calls the selection callback.
    pub fn select(&self, b: Button) {
        self.pick(b, Pick::Pointer);
    }

    fn pick(&self, b: Button, how: Pick) {
        let cb = {
            let mut s = self.st.borrow_mut();
            s.selected = Some(b);
            s.on_select.clone()
        };
        // Show the input: a button that is not in this view switches to one that has it.
        self.show(b);
        self.area.queue_draw();
        if let Some(cb) = cb {
            cb(Some(b), how);
        }
    }

    /// Clears the selection and calls the selection callback. Does nothing if nothing is selected.
    pub fn deselect(&self) {
        let cb = {
            let mut s = self.st.borrow_mut();
            if s.selected.take().is_none() {
                return;
            }
            s.on_select.clone()
        };
        self.area.queue_draw();
        if let Some(cb) = cb {
            cb(None, Pick::Pointer);
        }
    }

    /// Switches the view the user asked for; a selected button that is not in it is deselected.
    pub fn switch_view(&self, v: View) {
        self.set_view(v);
        let (cur, art) = {
            let s = self.st.borrow();
            (s.selected, s.art)
        };
        if cur.is_some() && after_view_switch(cur, art.view(v)).is_none() {
            self.deselect();
        }
    }

    pub fn connect_selected(&self, f: impl Fn(Option<Button>, Pick) + 'static) {
        self.st.borrow_mut().on_select = Some(Rc::new(f));
    }

    /// `f` gets the button under the pointer in the picture whenever that changes (only from the
    /// picture's own pointer, not from [`Art::set_hover`]).
    pub fn connect_hovered(&self, f: impl Fn(Option<Button>) + 'static) {
        self.st.borrow_mut().on_hover = Some(Rc::new(f));
    }

    pub fn view(&self) -> View {
        self.st.borrow().view
    }

    pub fn set_view(&self, v: View) {
        self.st.borrow_mut().view = v;
        self.area.queue_draw();
    }

    /// Switches to the first view that has the button, unless the current one does.
    pub fn show(&self, b: Button) {
        let (cur, art) = {
            let s = self.st.borrow();
            (s.view, s.art)
        };
        if art.view(cur).spot(b).is_none()
            && let Some(v) = [View::Front, View::Back, View::Top].into_iter().find(|v| art.view(*v).spot(b).is_some())
        {
            self.set_view(v);
        }
    }

    /// Which profile is active on the controller (LEDs 1 to N light up in the front view).
    pub fn set_active_profile(&self, slot: Option<usize>) {
        self.st.borrow_mut().active_profile = slot.filter(|s| *s < PROFILE_LEDS.len());
        self.area.queue_draw();
    }

    /// Draws `b` as hovered (a row of the list is under the pointer); `None` clears it.
    pub fn set_hover(&self, b: Option<Button>) {
        if self.st.borrow().hover != b {
            self.st.borrow_mut().hover = b;
            self.area.queue_draw();
        }
    }

    /// The button drawn as hovered.
    pub fn hovered(&self) -> Option<Button> {
        self.st.borrow().hover
    }

    /// Lights up what is held on the controller. Returns a button that was pressed just now but is not
    /// in this view, unless the user is busy with a button of the picture or the list.
    pub fn set_pressed(&self, now: Pressed) -> Option<Button> {
        let mut s = self.st.borrow_mut();
        if s.pressed == now {
            return None;
        }
        let turn = turn_to(&s.pressed, &now, s.art.view(s.view)).filter(|_| s.selected.is_none() && s.hover.is_none());
        s.pressed = now;
        self.area.queue_draw();
        turn
    }

    pub fn pressed(&self) -> Pressed {
        self.st.borrow().pressed.clone()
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

    /// Inputs a page wants to point at (for example the sticks on the stick page). On a picture
    /// that cannot be clicked the view with most of them is shown.
    pub fn set_highlight(&self, list: &[Button]) {
        let (cur, art, interactive) = {
            let s = self.st.borrow();
            (s.view, s.art, s.interactive)
        };
        self.st.borrow_mut().highlight = list.to_vec();
        if !interactive && !list.is_empty() {
            let count = |v: View| list.iter().filter(|b| art.view(v).spot(**b).is_some()).count();
            let best = [View::Front, View::Back].into_iter().max_by_key(|v| (count(*v), *v == cur)).unwrap_or(cur);
            if count(best) > count(cur) {
                self.set_view(best);
            }
        }
        self.area.queue_draw();
    }
}

/// The LEDs (0-based) lit for active profile `slot` (0-based): the controller counts up.
fn lit_leds(slot: usize) -> std::ops::Range<usize> {
    0..(slot + 1).min(PROFILE_LEDS.len())
}

fn raster(view: View, dark: bool, led: Option<usize>, w: i32, h: i32) -> Option<Pixbuf> {
    let mut bytes = glib::Bytes::from_static(svg_bytes(view, dark));
    if let (View::Front, Some(n)) = (view, led) {
        // Light the LEDs as the controller does: profile N lights LEDs 1 to N (checked on the
        // hardware: profile 1 = LED 1, profile 2 = LEDs 1 and 2, no profile = all off).
        let d = usize::from(dark);
        let mut svg = String::from_utf8_lossy(&bytes).into_owned();
        for i in lit_leds(n) {
            svg = svg.replace(
                &format!("fill=\"{}\" id=\"led-{}\"", LED_OFF[d], i + 1),
                &format!("fill=\"{}\" id=\"led-{}\"", LED_ON[d], i + 1),
            );
        }
        bytes = glib::Bytes::from_owned(svg.into_bytes());
    }
    let stream = gio::MemoryInputStream::from_bytes(&bytes);
    match Pixbuf::from_stream_at_scale(&stream, w, h, true, gio::Cancellable::NONE) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("cannot render the controller illustration (is the SVG loader of gdk-pixbuf installed?): {e}");
            None
        }
    }
}

/// Lit keys have a glow around them, which nothing else has; a trigger fills from below.
fn draw_pressed(cr: &cairo::Context, v: &ViewArt, p: &Pressed, c: (f64, f64, f64), px: f64) {
    let paint = |alpha: f64| cr.set_source_rgba(c.0, c.1, c.2, alpha);
    let outline = |shape: &Shape| {
        shape.path(cr);
        cr.set_line_join(cairo::LineJoin::Round);
        for (width, alpha) in [(11.0, 0.35), (3.0, 1.0)] {
            cr.set_line_width(width * px);
            paint(alpha);
            let _ = cr.stroke_preserve();
        }
        cr.new_path();
    };
    for (b, amount) in &p.buttons {
        for h in v.hotspots.iter().filter(|h| h.button == *b && h.visual) {
            let (x, y, w, height) = h.shape.bbox();
            cr.save().ok();
            h.shape.path(cr);
            cr.clip();
            cr.rectangle(x, y + height * (1.0 - amount), w, height * amount);
            paint(0.40);
            let _ = cr.fill();
            cr.restore().ok();
            outline(&h.shape);
        }
    }
    for (b, at) in [Button::L3, Button::R3].into_iter().zip(p.sticks) {
        // The circle around the stick, not its key.
        let ring = v.hotspots.iter().find(|h| h.button == b && !h.visual);
        let (Some([x, y]), Some(h)) = (at, ring) else { continue };
        let Shape::Circle { cx, cy, r } = h.shape else { continue };
        outline(&h.shape);
        // Diagonals report up to 1.41: the dot stays in the ring.
        let r = r / x.hypot(y).max(1.0);
        cr.move_to(cx, cy);
        cr.line_to(cx + x * r, cy + y * r);
        cr.set_line_width(5.0 * px);
        paint(1.0);
        let _ = cr.stroke();
        cr.arc(cx + x * r, cy + y * r, 7.0 * px, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }
}

fn draw(area: &gtk::DrawingArea, cr: &cairo::Context, w: i32, h: i32, st: &mut ArtState) {
    let dark = adw::StyleManager::default().is_dark();
    let accent = if dark { ACCENT_DARK } else { ACCENT_LIGHT };
    let (vw, vh) = st.art.view(st.view).size;
    let k = (f64::from(w) / vw).min(f64::from(h) / vh);
    if k <= 0.0 {
        return;
    }
    let sf = area.scale_factor().max(1);
    let (pw, ph) = (((vw * k) * f64::from(sf)).round() as i32, ((vh * k) * f64::from(sf)).round() as i32);
    let led = if st.view == View::Front { st.active_profile } else { None };
    let key = (st.view, dark, led, pw, ph);
    if st.cache.as_ref().is_none_or(|(k, _)| *k != key) {
        st.cache = Some((key, raster(st.view, dark, led, pw, ph)));
    }
    let (ox, oy) = ((f64::from(w) - vw * k) / 2.0, (f64::from(h) - vh * k) / 2.0);
    cr.save().ok();
    cr.translate(ox, oy);
    if let Some((_, Some(pb))) = &st.cache {
        cr.save().ok();
        cr.scale(1.0 / f64::from(sf), 1.0 / f64::from(sf));
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint();
        cr.restore().ok();
    }
    cr.scale(k, k);
    let px = 1.0 / k;
    if let (View::Front, Some(n)) = (st.view, st.active_profile) {
        // A soft glow around each lit LED.
        for (x, y) in lit_leds(n).filter_map(|i| PROFILE_LEDS.get(i)) {
            cr.arc(*x, *y, 11.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(accent.0, accent.1, accent.2, 0.30);
            let _ = cr.fill();
        }
    }

    let v = st.art.view(st.view);
    let ring = |button: Button, alpha_fill: f64, cr: &cairo::Context| {
        for hsp in v.hotspots.iter().filter(|h| h.button == button && h.visual) {
            hsp.shape.path(cr);
            cr.set_source_rgba(accent.0, accent.1, accent.2, alpha_fill);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(accent.0, accent.1, accent.2, 1.0);
            cr.set_line_width(3.0 * px);
            let _ = cr.stroke();
        }
    };
    for b in &st.highlight {
        ring(*b, 0.30, cr);
    }
    // Hover in the neutral foreground colour, so it never looks like the (accent) selection.
    if let Some(b) = st.hover.filter(|b| st.interactive && st.selected != Some(*b)) {
        let fg = if dark { (1.0, 1.0, 1.0) } else { (0.0, 0.0, 0.0) };
        for hsp in v.hotspots.iter().filter(|h| h.button == b && h.visual) {
            hsp.shape.path(cr);
            cr.set_source_rgba(fg.0, fg.1, fg.2, 0.12);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(fg.0, fg.1, fg.2, 0.75);
            cr.set_line_width(2.5 * px);
            let _ = cr.stroke();
        }
    }
    if let Some(b) = st.selected {
        ring(b, 0.38, cr);
    }
    draw_pressed(cr, v, &st.pressed, if dark { PRESSED_DARK } else { PRESSED_LIGHT }, px);
    for b in &st.changed {
        if let Some(hsp) = v.spot(*b) {
            let (bx, by, bw, _) = hsp.shape.bbox();
            let (cx, cy) = (bx + bw - 2.0 * px * 3.0, by + 2.0 * px * 3.0);
            cr.new_sub_path();
            cr.arc(cx, cy, 6.0 * px, 0.0, std::f64::consts::TAU);
            cr.set_source_rgb(CHANGED_DOT.0, CHANGED_DOT.1, CHANGED_DOT.2);
            let _ = cr.fill_preserve();
            let bg = if dark { 0.15 } else { 1.0 };
            cr.set_source_rgb(bg, bg, bg);
            cr.set_line_width(1.5 * px);
            let _ = cr.stroke();
        }
    }
    cr.restore().ok();

    if st.interactive && area.has_focus() && st.selected.is_none() {
        let fg = area.color();
        cr.set_source_rgba(f64::from(fg.red()), f64::from(fg.green()), f64::from(fg.blue()), 0.4);
        cr.set_line_width(2.0);
        cr.rectangle(1.0, 1.0, f64::from(w) - 2.0, f64::from(h) - 2.0);
        let _ = cr.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWS: [View; 3] = [View::Front, View::Back, View::Top];

    /// The picture must match what the user sees on the controller: profile 2 lights LEDs 1 and 2
    /// (seen on the hardware), not LED 2 alone.
    #[test]
    fn profile_leds_count_up_like_the_controller() {
        assert_eq!(lit_leds(0).collect::<Vec<_>>(), [0]);
        assert_eq!(lit_leds(1).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(lit_leds(2).collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn every_button_has_a_key_in_some_view() {
        let art = art_for("ultimate2");
        for b in Button::ALL {
            assert!(VIEWS.iter().any(|v| art.view(*v).spot(b).is_some()), "{b:?} has no hotspot");
        }
    }

    #[test]
    fn hotspots_are_inside_their_view() {
        let art = art_for("ultimate2");
        for v in VIEWS {
            let va = art.view(v);
            assert!(!va.hotspots.is_empty());
            for h in &va.hotspots {
                let (x, y, w, hh) = h.shape.bbox();
                assert!(
                    x >= 0.0 && y >= 0.0 && x + w <= va.size.0 && y + hh <= va.size.1,
                    "{:?} outside {}",
                    h.button,
                    v.name()
                );
            }
        }
    }

    #[test]
    fn clicking_the_centre_of_a_key_hits_it() {
        // Keys are listed after the shapes that contain them (stick ring, trigger body), and hit
        // testing runs backwards, so a key's centre belongs to the key, not to a container.
        // The bumpers are the exception: a bumper polygon is partly hidden by its trigger in the
        // back view, so only its own visible part counts.
        let art = art_for("ultimate2");
        for v in VIEWS {
            let va = art.view(v);
            for h in va.hotspots.iter().filter(|h| h.visual && !matches!(h.shape, Shape::Polygon(_))) {
                let (x, y) = h.shape.centre();
                assert_eq!(va.hit(x, y), Some(h.button), "{:?} in {}", h.button, v.name());
            }
            assert_eq!(va.hit(1.0, 1.0), None);
        }
    }

    #[test]
    fn the_stick_ring_selects_its_stick() {
        let front = &art_for("ultimate2").front;
        let ring = front.hotspots.iter().find(|h| !h.visual && h.button == Button::L3).expect("ring");
        let Shape::Circle { cx, cy, r } = ring.shape else { panic!("ring is a circle") };
        assert_eq!(front.hit(cx + r * 0.9, cy), Some(Button::L3));
    }

    #[test]
    fn extra_buttons_map_to_the_paddles_and_the_top_edge() {
        // P1 = right paddle (PR), P2 = left (PL), P3 = L4, P4 = R4; the back is seen from behind,
        // so the player's right paddle is on the left of the picture.
        let art = art_for("ultimate2");
        let x = |v: View, b: Button| art.view(v).spot(b).unwrap().shape.centre().0;
        assert!(x(View::Back, Button::P1) < x(View::Back, Button::P2));
        assert!(x(View::Top, Button::P3) < x(View::Top, Button::P4));
        assert!(art.front.spot(Button::P1).is_none() && art.top.spot(Button::P3).is_some());
        assert!(art.front.spot(Button::Lt).is_none() && art.back.spot(Button::Lt).is_some());
    }

    #[test]
    fn decorative_elements_are_not_inputs() {
        assert_eq!(button_for_id("btn-star"), None);
        assert_eq!(button_for_id("btn-profile"), None);
    }

    /// A second click on the selected button is the way back to "nothing selected", as is a
    /// click beside every button; any other button takes over.
    #[test]
    fn clicking_toggles_the_selection() {
        assert_eq!(after_click(None, Some(Button::A)), Some(Button::A));
        assert_eq!(after_click(Some(Button::A), Some(Button::A)), None);
        assert_eq!(after_click(Some(Button::A), Some(Button::B)), Some(Button::B));
        assert_eq!(after_click(Some(Button::A), None), None);
        assert_eq!(after_click(None, None), None);
    }

    /// The editor must never show a button the picture does not: L4 exists only on the top edge,
    /// A only on the front.
    #[test]
    fn switching_the_view_keeps_only_visible_buttons() {
        let art = art_for("ultimate2");
        assert_eq!(after_view_switch(Some(Button::A), &art.front), Some(Button::A));
        assert_eq!(after_view_switch(Some(Button::A), &art.back), None);
        assert_eq!(after_view_switch(Some(Button::P3), &art.top), Some(Button::P3));
        assert_eq!(after_view_switch(Some(Button::P3), &art.front), None);
        assert_eq!(after_view_switch(Some(Button::Lt), &art.back), Some(Button::Lt));
        assert_eq!(after_view_switch(None, &art.top), None);
    }

    /// The triggers are only on the back: without turning the picture nobody would see them light up. But
    /// what is held already or can be seen must not turn it.
    #[test]
    fn a_press_turns_the_picture_only_if_it_cannot_be_seen() {
        let front = &art_for("ultimate2").front;
        let held = |b: &[Button]| Pressed { buttons: b.iter().map(|b| (*b, 1.0)).collect(), ..Default::default() };
        let none = Pressed::default();
        assert_eq!(turn_to(&none, &held(&[Button::Lt]), front), Some(Button::Lt));
        assert_eq!(turn_to(&none, &held(&[Button::A]), front), None);
        assert_eq!(turn_to(&none, &held(&[Button::Lt, Button::A]), front), None, "one of them is there");
        assert_eq!(turn_to(&held(&[Button::A]), &held(&[Button::A, Button::Lt]), front), Some(Button::Lt));
        assert_eq!(turn_to(&held(&[Button::Lt]), &held(&[Button::Lt]), front), None, "the user turned it back");
        assert_eq!(turn_to(&held(&[Button::Lt]), &none, front), None);
        let (stick, back) =
            (|x| Pressed { sticks: [None, Some([x, 0.0])], ..Default::default() }, &art_for("ultimate2").back);
        assert_eq!(turn_to(&none, &stick(0.2), back), None, "it moves without being used");
        assert_eq!(turn_to(&stick(0.2), &stick(-0.9), back), Some(Button::R3));
        assert_eq!(turn_to(&stick(0.9), &stick(1.0), back), None, "the user turned it back");
    }

    /// Arrow keys step through the picture; only Enter or Space hands the focus to the list, and
    /// only when there is a selection (otherwise Space and Enter keep their usual meaning).
    #[test]
    fn keys_in_the_picture() {
        use gtk::gdk::Key;
        assert_eq!(key_action(Key::Left, true), Some(KeyAction::Move(Dir::Left)));
        assert_eq!(key_action(Key::Down, false), Some(KeyAction::Move(Dir::Down)));
        assert_eq!(key_action(Key::Return, true), Some(KeyAction::Enter));
        assert_eq!(key_action(Key::space, true), Some(KeyAction::Enter));
        assert_eq!(key_action(Key::Return, false), None);
        assert_eq!(key_action(Key::Escape, true), Some(KeyAction::Clear));
        assert_eq!(key_action(Key::Escape, false), None);
        assert_eq!(key_action(Key::Tab, true), None);
    }

    /// The list's dots are styled from the same constant as the picture's, so the CSS must say the
    /// same colour.
    #[test]
    fn changed_dot_css_is_the_picture_colour() {
        assert_eq!(css_rgb(CHANGED_DOT), "rgb(245, 158, 18)");
    }

    #[test]
    fn polygon_hit_test_is_even_odd() {
        let sq = Shape::Polygon(vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]);
        assert!(sq.contains(5.0, 5.0) && !sq.contains(11.0, 5.0) && !sq.contains(5.0, -1.0));
    }

    #[test]
    fn arrow_navigation_reaches_every_key_of_the_front_and_top() {
        let art = art_for("ultimate2");
        assert_eq!(art.front.neighbour(Button::A, Dir::Up), Some(Button::Y));
        for v in [&art.front, &art.top, &art.back] {
            let first = v.hotspots.iter().find(|h| h.visual).unwrap().button;
            let mut seen = HashSet::from([first]);
            let mut todo = vec![first];
            while let Some(b) = todo.pop() {
                for d in [Dir::Left, Dir::Right, Dir::Up, Dir::Down] {
                    if let Some(n) = v.neighbour(b, d)
                        && seen.insert(n)
                    {
                        todo.push(n);
                    }
                }
            }
            let missing: Vec<_> =
                v.hotspots.iter().filter(|h| h.visual && !seen.contains(&h.button)).map(|h| h.button).collect();
            assert!(missing.is_empty(), "unreachable by arrows: {missing:?}");
        }
    }
}
