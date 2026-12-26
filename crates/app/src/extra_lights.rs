//! Lighting page: the settings of the extra functions "ring light" and "Home LED", if the controller's firmware has
//! them. What they need, and what a failure leaves behind, is in the daemon.
//!
//! They are for the whole controller and not in a profile, and every change erases a part of its flash and takes
//! seconds. So they do not go with the rest of this page, which saves by itself: each group has its own button and says
//! whether the controller has what it shows.
//!
//! The question which functions are there reads checksums of the whole firmware, so it is asked once per connection,
//! and only when this page is opened. The values are read each time, and again when the daemon tells that the command
//! line may have changed them.

use crate::client::RpcError;
use crate::commands::{self, Args, Comparison, RingLight};
use crate::device::{Ctl, plain_row};
use crate::firmware_update::sentence;
use crate::pages::{combo_row, confirm_dialog, group, problem_dialog};
use crate::switch_off::{may_be_over, press_first};
use crate::versions::Version;
use crate::wheel::{ColourPick, Rgb};
use adw::prelude::*;
use eightbitdo_proto::profile::{Colour, LedEffect};
use eightbitdo_proto::rings::{self, FLASHES_SINCE, Kind, Percent, Rings, STAR_SINCE};
use eightbitdo_proto::update::modules::{self, HOME_LED, Module, RINGS, SWITCH_OFF};
use gtk::glib;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// What is known of the extra functions of a controller, for all its pages.
#[derive(Debug, Clone, Default)]
pub struct Extras {
    /// `None`: not asked yet.
    functions: Option<Vec<String>>,
    /// Those of them that are there in an older version.
    older: Vec<String>,
    /// The firmware is known, and has no ring light.
    no_rings: bool,
    rings: Option<RingLight>,
    home: Option<u8>,
    /// The switch-off time.
    time: Option<Option<u16>>,
    /// The values are from this [`Ctl::extra_rev`] or later.
    rev: Option<u64>,
}

impl Extras {
    fn has(&self, m: &Module) -> bool {
        self.functions.as_ref().is_some_and(|f| f.iter().any(|n| n == m.name))
    }

    /// The ring light that the controller has stored.
    pub fn stored_rings(&self) -> Option<Rings> {
        self.rings.as_ref().and_then(|r| r.rings)
    }

    /// What the ring light shows with this lighting effect: the star button can choose another one than the stored.
    fn shown_rings(&self, led: Option<LedEffect>) -> Option<Rings> {
        self.rings.as_ref().and_then(|r| rings::shown(led?, r.rings, r.version))
    }

    /// The version of the ring light, 0 if it is not known.
    fn rings_version(&self) -> u8 {
        self.rings.as_ref().map_or(0, |r| r.version)
    }

    /// Do the lights show nothing, because the controller is set to a ring light that it does not have?
    pub fn are_dark(&self, led: LedEffect) -> bool {
        rings::is_ours(led) && (self.no_rings || self.rings.is_some() && self.shown_rings(Some(led)).is_none())
    }
}

/// Name, hint (short, or a narrow window cuts the name off) and the names of the two colors of an effect in this version of
/// the ring light. Without names it has its own colors.
fn about(version: u8, kind: Kind) -> (&'static str, &'static str, Option<[&'static str; 2]>) {
    match kind {
        Kind::Rainbow => ("Rainbow", "All colors go around the rings.", None),
        Kind::Comet => ("Comet", "A light runs through both rings.", Some(["Comet", "Background"])),
        Kind::Sparks if version >= FLASHES_SINCE => {
            ("Sparks", "Short flashes at random places.", Some(["Flash", "Background"]))
        }
        Kind::Sparks => ("Sparks", "Each button starts a wave.", Some(["Wave", "Background"])),
        Kind::Battery => ("Battery", "As full as the battery.", Some(["Charge", "Background"])),
        Kind::Sticks => ("Sticks", "Shows what you move or press.", Some(["Active", "Background"])),
    }
}

fn has_speed(kind: Kind) -> bool {
    !matches!(kind, Kind::Battery | Kind::Sticks)
}

/// What the slider for the speed changes, where that is not clear from the name.
fn speed_hint(version: u8, kind: Kind) -> &'static str {
    if kind == Kind::Sparks && version >= FLASHES_SINCE { "How many flashes. A few even at 0%." } else { "" }
}

/// More than the brightness, which counts for every effect?
fn has_own_settings(version: u8, r: Rings) -> bool {
    r != Rings { brightness: r.brightness, ..Rings::standard_in(version, r.kind) }
}

/// A color as one of full brightness for the wheel, and how bright it is. [`dimmed`] gives it back exactly.
fn split(c: Rgb) -> (Rgb, u8) {
    let v = c.0.max(c.1).max(c.2);
    if v == 0 {
        return ((255, 255, 255), 0);
    }
    let full = |c: u8| ((u16::from(c) * 255 + u16::from(v) / 2) / u16::from(v)) as u8;
    ((full(c.0), full(c.1), full(c.2)), v)
}

fn dimmed(c: Rgb, v: u8) -> Rgb {
    let dim = |c: u8| ((u16::from(c) * u16::from(v) + 127) / 255) as u8;
    (dim(c.0), dim(c.1), dim(c.2))
}

/// A background that is off gets this brightness when a color is chosen for it, or nothing would be seen of that.
const VISIBLE: f64 = 32.0;

const ABOUT_RINGS: &str = "Effects of this project, not 8BitDo's. One for all profiles, and not in a backup.";
const ABOUT_STAR: &str = "Once you have saved one, the star button on the controller goes through all effects, 8BitDo's and \
                          these. After 5 minutes without input the lights breathe.";

struct Slider {
    row: adw::ActionRow,
    scale: gtk::Scale,
}

impl Slider {
    fn new(title: &str, subtitle: &str, max: f64) -> Slider {
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, max, 1.0);
        scale.set_draw_value(false);
        scale.set_valign(gtk::Align::Center);
        scale.set_hexpand(true);
        scale.set_width_request(160);
        scale.update_property(&[gtk::accessible::Property::Label(title)]);
        let label = gtk::Label::builder().width_chars(5).xalign(1.0).css_classes(["numeric"]).label("0%").build();
        let row = plain_row(title, subtitle);
        row.add_suffix(&scale);
        row.add_suffix(&label);
        scale.connect_value_changed(move |s| label.set_text(&format!("{:.0}%", s.value() * 100.0 / max)));
        Slider { row, scale }
    }
    fn get(&self) -> u8 {
        self.scale.value().round() as u8
    }
    fn percent(&self) -> Percent {
        Percent::new(self.get()).expect("the slider ends at 100")
    }
}

/// What the group of each function has around its settings.
struct Part {
    module: &'static Module,
    group: adw::PreferencesGroup,
    settings: Vec<gtk::Widget>,
    /// How the controller stands to what the group shows, and the button that sends it.
    state: adw::ActionRow,
    save: gtk::Button,
    older: adw::ActionRow,
    /// Instead of the settings if they could not be read.
    problem: adw::ActionRow,
    again: gtk::Button,
}

impl Part {
    fn new(module: &'static Module, title: &str, description: &str, settings: Vec<gtk::Widget>) -> Part {
        let group = group(title, description);
        let button = |label| gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
        let (state, save, again) = (plain_row("", ""), button("Save"), button("Read Again"));
        save.add_css_class("suggested-action");
        state.add_suffix(&save);
        let older = plain_row(
            "There is a newer version",
            "To get it, open the controller's page Firmware and press \u{201c}Compare\u{201d}, then \
             \u{201c}Install\u{201d} at the extra functions.",
        );
        let problem = plain_row("The setting could not be read", "");
        problem.add_suffix(&again);
        settings.iter().for_each(|w| group.add(w));
        [&state, &older, &problem].iter().for_each(|w| group.add(*w));
        group.set_visible(false);
        Part { module, group, settings, state, save, older, problem, again }
    }

    /// `there`: there is something to show already.
    fn show(&self, known: &Extras, there: bool) {
        self.group.set_visible(there && known.has(self.module));
        self.older.set_visible(known.older.iter().any(|n| n == self.module.name));
    }

    fn show_settings(&self, there: bool) {
        self.settings.iter().for_each(|w| w.set_visible(there));
        self.state.set_visible(there);
        self.problem.set_visible(!there);
    }

    fn show_problem(&self, e: &RpcError) {
        self.show_settings(false);
        self.problem.set_subtitle(&sentence(&e.message()));
    }

    fn set_state(&self, title: &str, subtitle: &str, can_save: bool) {
        self.state.set_title(title);
        self.state.set_subtitle(subtitle);
        self.save.set_sensitive(can_save);
    }
}

pub struct Section {
    ctl: Weak<Ctl>,
    rings: Part,
    effect: adw::ComboRow,
    speed: Slider,
    brightness: Slider,
    /// How bright the second color is, 0 to 255.
    background: Slider,
    colours: adw::PreferencesRow,
    names: [gtk::Label; 2],
    picks: [Rc<ColourPick>; 2],
    off: gtk::Button,
    /// The entries of `effect`.
    kinds: RefCell<Vec<Kind>>,
    /// What the effect in the group has without a change of the user, see [`Section::unchanged`].
    base: Cell<Rings>,
    /// The user has chosen it from the list, and the controller has not shown it since then.
    picked: Cell<bool>,
    /// What the user has changed on other effects without saving it.
    drafts: RefCell<Vec<Rings>>,
    home: Part,
    percent: Slider,
    home_filled: Cell<u8>,
    /// The settings are being filled, not used.
    filling: Cell<bool>,
    asking: Cell<bool>,
}

/// The two wheels, one below the other where the page is too narrow for both.
fn wheels() -> (adw::PreferencesRow, [gtk::Label; 2], [Rc<ColourPick>; 2]) {
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(2)
        .build();
    let names = [0, 1].map(|_| gtk::Label::builder().css_classes(["heading"]).build());
    let picks = [0, 1].map(|k| {
        let pick = ColourPick::new(["First color", "Second color"][k], || true);
        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).margin_top(8).build();
        column.append(&names[k]);
        column.append(&pick.panel);
        flow.insert(&gtk::FlowBoxChild::builder().child(&column).focusable(false).build(), -1);
        pick
    });
    (adw::PreferencesRow::builder().title("Colors").activatable(false).child(&flow).build(), names, picks)
}

impl Section {
    pub fn new(ctl: &Rc<Ctl>) -> Rc<Section> {
        let effect = combo_row("Extra effect", "", &[]);
        let speed = Slider::new("Speed", "", 100.0);
        let brightness = Slider::new("Brightness", "", 100.0);
        let background = Slider::new("Background", "", 255.0);
        let (colours, names, picks) = wheels();
        let rings = Part::new(
            &RINGS,
            "Ring light",
            ABOUT_RINGS,
            vec![
                effect.clone().upcast(),
                speed.row.clone().upcast(),
                brightness.row.clone().upcast(),
                colours.clone().upcast(),
                background.row.clone().upcast(),
            ],
        );
        let off = gtk::Button::builder().label("Switch Off").valign(gtk::Align::Center).build();
        rings.state.remove(&rings.save);
        rings.state.add_suffix(&off);
        rings.state.add_suffix(&rings.save);
        let percent = Slider::new("Brightness", "", 100.0);
        percent.scale.set_value(100.0); // as `home_filled`
        let home = Part::new(
            &HOME_LED,
            "Home LED",
            "An extra function of this project. One setting for all profiles, and not in a backup. Even at 0% the LED glows a \
             little while the controller searches or pairs.",
            vec![percent.row.clone().upcast()],
        );
        let s = Rc::new(Section {
            ctl: Rc::downgrade(ctl),
            rings,
            effect,
            speed,
            brightness,
            background,
            colours,
            names,
            picks,
            off,
            kinds: RefCell::default(),
            base: Cell::new(Rings::standard(Kind::ALL[0])),
            picked: Cell::default(),
            drafts: RefCell::default(),
            home,
            percent,
            home_filled: Cell::new(100),
            filling: Cell::default(),
            asking: Cell::default(),
        });
        s.connect(ctl);
        s
    }

    /// The groups: the ring light and the Home LED.
    pub fn groups(&self) -> [&adw::PreferencesGroup; 2] {
        [&self.rings.group, &self.home.group]
    }

    fn connect(self: &Rc<Self>, ctl: &Rc<Ctl>) {
        let on = |f: fn(&Rc<Section>)| {
            let s = Rc::downgrade(self);
            move || s.upgrade().iter().for_each(f)
        };
        for again in [&self.rings.again, &self.home.again] {
            let f = on(Section::ask);
            again.connect_clicked(move |_| f());
        }
        let f = on(Section::save_rings);
        self.rings.save.connect_clicked(move |_| f());
        let f = on(Section::switch_off);
        self.off.connect_clicked(move |_| f());
        let f = on(Section::save_home);
        self.home.save.connect_clicked(move |_| f());
        for slider in [&self.speed, &self.brightness, &self.background, &self.percent] {
            let f = on(Section::edited);
            slider.scale.connect_value_changed(move |_| f());
        }
        for (k, pick) in self.picks.iter().enumerate() {
            let s = Rc::downgrade(self);
            pick.connect_set(move |_, user| {
                let Some(s) = s.upgrade().filter(|_| user) else { return };
                if k == 1 && s.background.get() == 0 {
                    s.background.scale.set_value(VISIBLE);
                }
                s.edited();
            });
        }
        let f = on(Section::chosen);
        self.effect.connect_selected_notify(move |_| f());
        // The lighting effect can change everywhere: on this page, on the controller, on the command line.
        let s = Rc::downgrade(self);
        ctl.listeners.borrow_mut().push(Box::new(move |ctl| {
            let Some(s) = s.upgrade() else { return };
            s.follow(ctl);
            s.changed();
            s.look_again(ctl);
        }));
    }

    /// The page is opened: shows what is known already, and asks.
    pub fn opened(self: &Rc<Self>) {
        let Some(ctl) = self.ctl.upgrade() else { return };
        let known = ctl.known.extras.borrow().clone();
        self.show(&known);
        self.ask();
    }

    /// Asks again if somebody else may have changed a value since the last time. Not in the middle of a request: it can be
    /// the reason, see [`Section::own_change`].
    fn look_again(self: &Rc<Self>, ctl: &Rc<Ctl>) {
        let s = self.clone();
        ctl.when_idle(move |ctl| {
            let seen = ctl.known.extras.borrow().rev;
            let news = seen.zip(ctl.extra_rev.get()).is_some_and(|(seen, now)| now > seen);
            if news && [&s.rings, &s.home].iter().any(|p| p.group.is_mapped()) {
                s.ask();
            }
        });
    }

    /// The daemon has counted a command of this page, or is about to tell so.
    fn own_change(ctl: &Ctl) {
        if let Some(rev) = &mut ctl.known.extras.borrow_mut().rev {
            *rev += 1;
        }
    }

    fn show(&self, known: &Extras) {
        self.rings.show(known, known.rings.is_some());
        self.home.show(known, known.home.is_some());
        if let Some(r) = &known.rings {
            self.show_rings(r, false);
        }
        if let Some(p) = known.home {
            self.show_home(p, false);
        }
    }

    /// Shows another effect that the controller has now, by its star button. Not before the group was filled the first
    /// time, nor in place of an error.
    fn follow(&self, ctl: &Ctl) {
        let ready = !self.kinds.borrow().is_empty() && !self.rings.problem.get_visible();
        let Some(r) = ctl.known.extras.borrow().rings.clone().filter(|_| ready) else { return };
        let now = self.on_controller(&r);
        if now.kind == self.base.get().kind {
            self.picked.set(false);
        }
        if now != self.wanted() && !self.is_unsaved() {
            self.show_rings(&r, false);
        }
    }

    /// Has the user changed or chosen what the group shows?
    fn is_unsaved(&self) -> bool {
        self.picked.get() || self.wanted() != self.base.get()
    }

    /// A setting was moved. If that took a change back, the group follows the controller again, but not while the user is
    /// still moving it.
    fn edited(self: &Rc<Self>) {
        self.changed();
        if self.filling.get() || self.is_unsaved() {
            return;
        }
        let s = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(1), move || {
            if let Some(s) = s.upgrade()
                && let Some(ctl) = s.ctl.upgrade()
            {
                s.follow(&ctl);
            }
        });
    }

    /// What the controller shows, or else what it has stored.
    fn on_controller(&self, r: &RingLight) -> Rings {
        let led = self.ctl.upgrade().and_then(|c| *c.led.borrow());
        let shown = led.and_then(|led| rings::shown(led, r.rings, r.version));
        shown.or(r.rings).unwrap_or_else(|| Rings::standard(Kind::ALL[0]))
    }

    /// What the user has changed stays, unless `all`.
    fn show_rings(&self, r: &RingLight, all: bool) {
        let now = if all { r.rings } else { None }.unwrap_or_else(|| self.on_controller(r));
        let keep = (!all && self.is_unsaved()).then(|| self.wanted());
        // The same for an effect that is not in the group at the moment.
        let keep = keep.or_else(|| self.take_draft(now.kind).filter(|_| !all));
        if *self.kinds.borrow() != r.effects {
            self.filling.set(true);
            let names: Vec<_> = r.effects.iter().map(|k| about(r.version, *k).0).collect();
            self.effect.set_model(Some(&gtk::StringList::new(&names)));
            self.kinds.borrow_mut().clone_from(&r.effects);
            self.filling.set(false);
        }
        let show = keep.unwrap_or(now);
        self.picked.set(self.picked.get() && show.kind != now.kind);
        self.fill(show);
        let star = if r.version >= STAR_SINCE { format!("{ABOUT_RINGS} {ABOUT_STAR}") } else { ABOUT_RINGS.to_owned() };
        self.rings.group.set_description(Some(&star));
        self.rings.show_settings(true);
        self.show_kind();
        self.changed();
    }

    fn show_home(&self, percent: u8, all: bool) {
        let keep = !all && self.percent.get() != self.home_filled.get();
        self.home_filled.set(percent);
        if !keep {
            self.percent.scale.set_value(f64::from(percent));
        }
        self.home.show_settings(true);
        self.changed();
    }

    fn fill(&self, r: Rings) {
        self.filling.set(true);
        self.base.set(self.unchanged(r.kind));
        let at = self.kinds.borrow().iter().position(|k| *k == r.kind);
        self.effect.set_selected(at.unwrap_or_default() as u32);
        self.speed.scale.set_value(f64::from(r.speed.get()));
        self.brightness.scale.set_value(f64::from(r.brightness.get()));
        let (full, v) = split(r.color2.rgb());
        self.picks[0].set(r.color.rgb(), false);
        self.picks[1].set(full, false);
        self.background.scale.set_value(f64::from(v));
        self.filling.set(false);
    }

    fn kind(&self) -> Kind {
        let kinds = self.kinds.borrow();
        kinds.get(self.effect.selected() as usize).copied().unwrap_or(self.base.get().kind)
    }

    /// What the group shows.
    fn wanted(&self) -> Rings {
        if self.kinds.borrow().is_empty() {
            return self.base.get(); // not filled yet
        }
        let colour = |(r, g, b): Rgb| Colour::from_rgb(r, g, b);
        Rings {
            kind: self.kind(),
            speed: self.speed.percent(),
            brightness: self.brightness.percent(),
            color: colour(self.picks[0].rgb()),
            color2: colour(dimmed(self.picks[1].rgb(), self.background.get())),
        }
    }

    /// What an effect has if the user changes nothing: what is stored for it, or else what the star button would show, or
    /// its standard.
    fn unchanged(&self, kind: Kind) -> Rings {
        let ctl = self.ctl.upgrade();
        let known = ctl.as_ref().map(|c| c.known.extras.borrow());
        let stored = known.as_ref().and_then(|k| k.stored_rings()).filter(|r| r.kind == kind);
        let by_star = || known.as_ref()?.shown_rings(Some(rings::by_star(kind)));
        stored.or_else(by_star).unwrap_or_else(|| {
            let version = known.as_ref().map_or(0, |k| k.rings_version());
            Rings::standard_in(version, kind)
        })
    }

    /// What the user has changed on an effect that was left, once.
    fn take_draft(&self, kind: Kind) -> Option<Rings> {
        let mut drafts = self.drafts.borrow_mut();
        let i = drafts.iter().position(|d| d.kind == kind)?;
        Some(drafts.swap_remove(i))
    }

    /// Another effect: as the user has left it, or unchanged.
    fn chosen(self: &Rc<Self>) {
        if self.filling.get() {
            return;
        }
        let (kind, base) = (self.kind(), self.base.get());
        let left = Rings { kind: base.kind, ..self.wanted() };
        self.take_draft(left.kind);
        if left != base {
            self.drafts.borrow_mut().push(left);
        }
        let known = self.ctl.upgrade().and_then(|c| c.known.extras.borrow().rings.clone());
        self.picked.set(known.is_none_or(|r| self.on_controller(&r).kind != kind));
        self.fill(self.take_draft(kind).unwrap_or_else(|| self.unchanged(kind)));
        self.show_kind();
        self.changed();
    }

    /// Only the settings that count for the effect.
    fn show_kind(&self) {
        let kind = self.kind();
        let version = self.ctl.upgrade().map_or(0, |c| c.known.extras.borrow().rings_version());
        let (_, hint, colours) = about(version, kind);
        self.effect.set_subtitle(hint);
        self.speed.row.set_subtitle(speed_hint(version, kind));
        self.speed.row.set_visible(has_speed(kind));
        self.colours.set_visible(colours.is_some());
        self.background.row.set_visible(colours.is_some());
        for (label, name) in self.names.iter().zip(colours.unwrap_or_default()) {
            label.set_text(name);
        }
    }

    /// Says whether the controller has what the groups show.
    fn changed(&self) {
        let Some(ctl) = self.ctl.upgrade().filter(|_| !self.filling.get()) else { return };
        let (shown, stored, version) = {
            let known = ctl.known.extras.borrow();
            (known.shown_rings(*ctl.led.borrow()), known.stored_rings(), known.rings_version())
        };
        // The older version does not have every effect that the star button of the new one chooses.
        let (ours, dark) = (is_on(&ctl), stored.is_some() && shown.is_none());
        let (on, same) = (ours && !dark, shown == Some(self.wanted()));
        let by_star = shown.zip(stored).is_some_and(|(s, r)| r.kind != s.kind);
        // There is only one record. Without a word, saving another effect would take the settings of this one.
        let lost =
            stored.filter(|r| r.kind != self.kind() && has_own_settings(version, *r)).map(|r| about(version, r.kind).0);
        let (title, mut text) = match (on, same) {
            (true, true) if by_star => ("On", "The controller shows this effect. You chose it with the star button."),
            (true, true) => ("On", "The controller shows this effect."),
            (true, false) => ("Not saved yet", "The controller does not show your changes before you save them."),
            (false, _) if ours => {
                ("Off", "The lights are dark: this version does not have the effect that was chosen.")
            }
            (false, _) => ("Off", "Switching it on replaces the lighting effect of 8BitDo."),
        };
        let with_lost;
        if let Some(name) = lost.filter(|_| !on || !same) {
            let what = if on { "Saving" } else { "Switching it on" };
            with_lost = format!("{text} {what} also replaces your settings for {name}.");
            text = &with_lost;
        }
        self.rings.save.set_label(if on { "Save" } else { "Switch On" });
        self.rings.set_state(title, text, !on || !same);
        self.off.set_visible(ours);
        if self.percent.get() == self.home_filled.get() {
            self.home.set_state("Saved", "The controller has this brightness.", false);
        } else {
            self.home.set_state("Not saved yet", "The LED does not change before you save it.", true);
        }
    }

    /// Asks which functions there are, if that is not known, and then for their values, one after the other. Not with
    /// [`Ctl::run`]: that would keep the page from taking clicks, for functions that most controllers do not have.
    fn ask(self: &Rc<Self>) {
        let Some(ctl) = self.ctl.upgrade().filter(|c| c.connected.get()) else { return };
        // Only this version can have any.
        let other = |v: &String| Version::parse(v) != Some(modules::VERSION.into());
        if ctl.firmware.borrow().as_ref().is_some_and(other) || self.asking.replace(true) {
            return;
        }
        {
            let mut known = ctl.known.extras.borrow_mut();
            if known.rev != ctl.extra_rev.get() {
                // The page Maintenance or the command line can have changed the time.
                (known.rev, known.time) = (ctl.extra_rev.get(), None);
            }
        }
        let s = self.clone();
        glib::spawn_future_local(async move {
            s.ask_all(&ctl).await;
            s.asking.set(false);
            s.look_again(&ctl);
        });
    }

    async fn ask_all(self: &Rc<Self>, ctl: &Rc<Ctl>) {
        let extras = &ctl.known.extras;
        if extras.borrow().functions.is_none() {
            match ctl.ask_beside(commands::firmware_compare()).await.map(|v| commands::parse_firmware(&v)) {
                Ok(Ok(f)) if f.controller.result != Some(Comparison::Failed) => {
                    let known = matches!(f.controller.result, Some(Comparison::Original | Comparison::Extended));
                    let (functions, older) = (f.controller.functions, f.controller.older);
                    let no_rings = known && functions.iter().all(|n| n != RINGS.name);
                    let rev = extras.borrow().rev;
                    *extras.borrow_mut() =
                        Extras { functions: Some(functions), older, no_rings, rev, ..Extras::default() };
                }
                // An older daemon.
                Err(e) if matches!(e.code(), Some("unknown_command" | "bad_args")) => {
                    extras.borrow_mut().functions = Some(Vec::new());
                }
                // Again when the page is opened the next time.
                _ => return,
            }
            let known = extras.borrow().clone();
            self.show(&known);
            if known.no_rings {
                ctl.notify_listeners(); // the page may have to say that the lights are dark
            }
        }
        let has = |m| extras.borrow().has(m);
        if has(&RINGS) {
            match ctl.ask_beside(commands::rings_get()).await.and_then(rings_reply) {
                Ok(r) => {
                    extras.borrow_mut().rings = Some(r.clone());
                    self.rings.show(&extras.borrow(), true);
                    self.show_rings(&r, false);
                    ctl.notify_listeners();
                }
                Err(e) => self.not_read(ctl, &self.rings, &e),
            }
        }
        if has(&HOME_LED) {
            match ctl.ask_beside(commands::home_led_get()).await.and_then(home_reply) {
                Ok(p) => {
                    extras.borrow_mut().home = Some(p);
                    self.home.show(&extras.borrow(), true);
                    self.show_home(p, false);
                }
                Err(e) => self.not_read(ctl, &self.home, &e),
            }
        }
        // For the warning before something is saved.
        if (has(&RINGS) || has(&HOME_LED)) && has(&SWITCH_OFF) && !ctl.on_cable.get() {
            let time = ctl.ask_beside(commands::switch_off_get()).await.ok();
            extras.borrow_mut().time = time.and_then(|v| commands::parse_switch_off(&v).ok()).map(|t| t.minutes);
        }
    }

    fn not_read(&self, ctl: &Rc<Ctl>, part: &Part, e: &RpcError) {
        if !ctl.connected.get() {
            return; // this page is gone too
        }
        // Another firmware runs now.
        if e.code() == Some("no_function") {
            ctl.known.extras.take();
            return self.show(&Extras::default());
        }
        part.show(&ctl.known.extras.borrow(), true);
        part.show_problem(e);
    }

    /// Saving erases the values of all functions for a moment, and then the controller switches off if it was not used
    /// for 15 minutes. It can only still be on after that if its own time is longer.
    fn send(
        self: &Rc<Self>,
        what: &'static str,
        cmd: Args,
        failed: &'static str,
        done: impl Fn(&Rc<Section>, &Rc<Ctl>, Value) -> Result<(), RpcError> + 'static,
    ) {
        let Some(ctl) = self.ctl.upgrade() else { return };
        let (over, s) = {
            let known = ctl.known.extras.borrow();
            let time = known.time.unwrap_or(None); // not known: to be safe
            (may_be_over(time, time).filter(|_| known.has(&SWITCH_OFF) && !ctl.on_cable.get()), self.clone())
        };
        let go = move |ctl: &Rc<Ctl>| {
            let (s, cmd, done) = (s.clone(), cmd.clone(), done);
            ctl.when_idle(move |c| {
                c.run(what, vec![cmd], true, move |c, mut res| {
                    let r = res.pop().unwrap_or_else(no_reply).and_then(|v| done(&s, c, v));
                    if let Err(e) = r
                        && c.connected.get()
                    {
                        problem_dialog(&c.window, failed, &sentence(&e.message()));
                        s.ask(); // what counts now
                    }
                });
            });
        };
        let Some(over) = over else { return go(&ctl) };
        let (c, go) = (ctl.clone(), Cell::new(Some(go)));
        let text = press_first(over, "your settings of the extra functions", "Save");
        confirm_dialog(&ctl.window, "Press a button first", &text, "Save", false, move || {
            if let Some(go) = go.take() {
                go(&c);
            }
        });
    }

    fn save_rings(self: &Rc<Self>) {
        let cmd = commands::rings_set(&self.wanted());
        // The later click counts, not an effect of 8BitDo's that was chosen before it and is still to be written.
        let replaces = self.ctl.upgrade().and_then(|c| c.chosen_effect());
        self.send("Saving the ring light", cmd, "The ring light was not saved", move |s, ctl, v| {
            let r = rings_reply(v)?;
            Section::own_change(ctl);
            let known = {
                let mut known = ctl.known.extras.borrow_mut();
                // This reply does not say which effects there are, nor the version.
                let (effects, version) = known.rings.take().map(|r| (r.effects, r.version)).unwrap_or_default();
                known.rings.insert(RingLight { effects, version, ..r }).clone()
            };
            s.show_rings(&known, true);
            ctl.effect_set(known.led, replaces.as_ref());
            ctl.toast("Ring light saved.");
            Ok(())
        });
    }

    fn switch_off(self: &Rc<Self>) {
        let Some(ctl) = self.ctl.upgrade() else { return };
        // Not with `send`: this stores nothing.
        ctl.when_idle(|c| {
            c.run("Switching the ring light off", vec![commands::rings_off()], true, |c, mut res| {
                match res.pop().unwrap_or_else(no_reply).and_then(rings_reply) {
                    Ok(r) => {
                        Section::own_change(c);
                        c.effect_set(r.led, None);
                    }
                    Err(e) if c.connected.get() => {
                        problem_dialog(&c.window, "The ring light was not switched off", &sentence(&e.message()));
                    }
                    Err(_) => {}
                }
            });
        });
    }

    fn save_home(self: &Rc<Self>) {
        let cmd = commands::home_led_set(self.percent.get());
        self.send("Saving the brightness", cmd, "The brightness of the Home LED was not saved", |s, ctl, v| {
            let percent = home_reply(v)?;
            Section::own_change(ctl);
            ctl.known.extras.borrow_mut().home = Some(percent);
            s.show_home(percent, true);
            ctl.toast(&format!("Home LED set to {percent}%."));
            Ok(())
        });
    }
}

/// The controller is set to the ring light. It can still show nothing, see [`Extras::are_dark`].
fn is_on(ctl: &Ctl) -> bool {
    ctl.led.borrow().is_some_and(rings::is_ours)
}

fn no_reply() -> Result<Value, RpcError> {
    Err(RpcError::Transport("no reply".into()))
}

fn rings_reply(v: Value) -> Result<RingLight, RpcError> {
    commands::parse_rings(&v).map_err(RpcError::Transport)
}

fn home_reply(v: Value) -> Result<u8, RpcError> {
    commands::parse_home_led(&v).map_err(RpcError::Transport)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Why: a color from the command line that changes on its way through the wheel and the slider would be shown as not
    /// saved, and written by a click that was about something else.
    #[test]
    fn every_color_comes_back_from_the_wheel_and_the_slider() {
        for a in 0..=255 {
            for b in 0..=255 {
                let c = (a, b, a / 3);
                let (full, v) = split(c);
                assert_eq!(dimmed(full, v), c);
            }
        }
        assert_eq!(split((0, 0, 16)), ((0, 0, 255), 16));
    }

    /// Why: a setting without a meaning looks broken, a missing one cannot be set.
    #[test]
    fn each_effect_has_the_settings_that_count() {
        let shown = Kind::ALL.map(|k| (has_speed(k), about(FLASHES_SINCE, k).2.is_some()));
        assert_eq!(shown, [(true, false), (true, true), (true, true), (false, true), (false, true)]);
    }

    /// Why: the colors of an older ring light are not the ones of the new one. Taken for settings of the user, the page would
    /// warn of a loss that is none, and hide one that is.
    #[test]
    fn the_standard_of_an_older_ring_light_is_not_a_setting_of_the_user() {
        for (version, other) in [(3, 4), (4, 3)] {
            let sparks = Rings::standard_in(version, Kind::Sparks);
            let dimmed = Rings { brightness: Percent::new(5).unwrap(), ..sparks };
            assert!(!has_own_settings(version, sparks) && !has_own_settings(version, dimmed));
            assert!(has_own_settings(other, sparks));
        }
    }
}
