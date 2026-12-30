//! Lighting page: the settings of the extra functions "ring light" and "Home LED", if the controller's firmware has
//! them. What they need, and what a failure leaves behind, is in the daemon.
//!
//! They are for the whole controller and not in a profile, and every change erases a part of its flash and takes
//! seconds. So they do not go with the rest of this page, which saves by itself: each group has its own button and says
//! whether the controller has what it shows. That counts for the choice of an effect too: they are in the same list as
//! 8BitDo's ([`EffectList`]), but the page sends only those of 8BitDo by itself.
//!
//! The question which functions are there reads checksums of the whole firmware, so it is asked once per connection,
//! and only when this page is opened. The values are read each time, and again when the daemon tells that the command
//! line may have changed them.

use crate::client::RpcError;
use crate::commands::{self, Args, Comparison, RingLight};
use crate::device::{Ctl, EditPage, plain_row};
use crate::firmware_update::sentence;
use crate::model::{self, LED_CHOICES, dimmed};
use crate::pages::{combo_row, confirm_dialog, full_text_value, group, problem_dialog};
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
    /// The ring light could not be read the last time: what `rings` has may be wrong.
    unread: bool,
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

    /// The ring light, if its effects can be chosen.
    fn usable_rings(&self) -> Option<&RingLight> {
        self.rings.as_ref().filter(|_| !self.unread)
    }

    /// What the ring light shows with this lighting effect: the star button can choose another one than the stored.
    fn shown_rings(&self, led: Option<LedEffect>) -> Option<Rings> {
        let r = self.usable_rings()?;
        rings::shown(led?, r.rings, r.version).filter(|s| r.effects.contains(&s.kind))
    }

    /// The entry of the list for what the controller shows with this lighting effect.
    pub fn on_controller(&self, led: Option<LedEffect>) -> Choice {
        self.shown_rings(led).map_or(Choice::Led(led.unwrap_or(LedEffect::Off)), |r| Choice::Own(r.kind))
    }

    /// The version of the ring light, 0 if it is not known.
    fn rings_version(&self) -> u8 {
        self.rings.as_ref().map_or(0, |r| r.version)
    }

    /// Do the lights show nothing, because the controller is set to a ring light that it does not have?
    pub fn are_dark(&self, led: LedEffect) -> bool {
        rings::is_ours(led) && (self.no_rings || self.usable_rings().is_some() && self.shown_rings(Some(led)).is_none())
    }
}

/// An effect in the list of the page Lighting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    /// One of [`LED_CHOICES`], or one that the controller has and nobody can choose here.
    Led(LedEffect),
    /// One of the extra function "ring light".
    Own(Kind),
}

impl Choice {
    /// The effect of 8BitDo's that this is. Only such a one is written by the page.
    pub fn vendor(self) -> Option<LedEffect> {
        match self {
            Choice::Led(led) if LED_CHOICES.iter().any(|c| c.0 == led) => Some(led),
            _ => None,
        }
    }
}

/// Effect, name and hint.
type Entry = (Choice, &'static str, &'static str);

/// What can be chosen, "Off" last, and behind that what the controller has if it is nothing of these: called "Off", it
/// could not be switched off.
fn entries(led: Option<LedEffect>, known: &Extras) -> Vec<Entry> {
    let mut all: Vec<Entry> = LED_CHOICES.iter().map(|&(e, name, hint)| (Choice::Led(e), name, hint)).collect();
    let own = known.usable_rings().into_iter().flat_map(|r| {
        r.effects.iter().map(|k| {
            let (name, hint, _) = about(r.version, *k);
            (Choice::Own(*k), name, hint)
        })
    });
    let off = all.len() - 1;
    all.splice(off..off, own);
    let now = known.on_controller(led);
    if let Choice::Led(led) = now
        && now.vendor().is_none()
    {
        let (name, hint) = if known.are_dark(led) { model::RING_LIGHT_DARK } else { model::about_effect(led) };
        all.push((now, name, hint));
    }
    all
}

/// The list of all lighting effects.
pub struct EffectList {
    pub row: adw::ComboRow,
    entries: RefCell<Vec<Entry>>,
    filling: Cell<bool>,
    changed: RefCell<Vec<Changed>>,
}

/// Gets whether the user has chosen something, or else the page.
type Changed = Box<dyn Fn(&EffectList, bool)>;

impl EffectList {
    pub fn new(title: &str) -> Rc<EffectList> {
        let entries = entries(None, &Extras::default());
        let names: Vec<_> = entries.iter().map(|e| e.1).collect();
        let row = combo_row(title, entries[0].2, &names);
        row.set_factory(Some(&full_text_value()));
        let list =
            Rc::new(EffectList { row, entries: entries.into(), filling: Cell::default(), changed: RefCell::default() });
        let l = Rc::downgrade(&list);
        list.row.connect_selected_notify(move |_| {
            if let Some(l) = l.upgrade().filter(|l| !l.filling.get()) {
                l.tell(true);
            }
        });
        list
    }

    pub fn connect_changed(&self, f: impl Fn(&EffectList, bool) + 'static) {
        self.changed.borrow_mut().push(Box::new(f));
    }

    fn tell(&self, by_user: bool) {
        self.row.set_subtitle(self.entry().2);
        self.changed.borrow().iter().for_each(|f| f(self, by_user));
    }

    fn entry(&self) -> Entry {
        let entries = self.entries.borrow();
        entries.get(self.row.selected() as usize).copied().unwrap_or(entries[0])
    }

    pub fn chosen(&self) -> Choice {
        self.entry().0
    }

    pub fn name(&self) -> &'static str {
        self.entry().1
    }

    /// Shows `choice`. That is no choice of the user, also if other entries are there now.
    pub fn show(&self, led: Option<LedEffect>, known: &Extras, choice: Choice) {
        let new = entries(led, known);
        let names = |all: &[Entry]| all.iter().map(|e| e.1).collect::<Vec<_>>();
        let (old, names) = (names(&self.entries.borrow()), names(&new));
        let at = new.iter().position(|e| e.0 == choice).unwrap_or_default();
        *self.entries.borrow_mut() = new;
        self.filling.set(true);
        if old != names {
            self.row.set_model(Some(&gtk::StringList::new(&names)));
        }
        self.row.set_selected(at as u32);
        self.filling.set(false);
        self.tell(false);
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

/// A background that is off gets this brightness when a color is chosen for it, or nothing would be seen of that.
const VISIBLE: f64 = 32.0;

/// The group of the ring light without an effect.
const RING_LIGHT: &str = model::RING_LIGHT.0;
/// The state of an effect that was only chosen.
const NOT_THERE: &str = "Not on the controller yet";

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
    /// Not in the group yet.
    older: adw::ActionRow,
    /// Instead of the settings if they could not be read.
    problem: adw::ActionRow,
    again: gtk::Button,
}

impl Part {
    /// `state_first`: the button comes before the settings, or a narrow window would show that something is still to be
    /// pressed only behind all of them.
    fn new(
        module: &'static Module,
        title: &str,
        description: &str,
        settings: Vec<gtk::Widget>,
        state_first: bool,
    ) -> Part {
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
        if state_first {
            group.add(&state);
        }
        settings.iter().for_each(|w| group.add(w));
        if !state_first {
            group.add(&state);
        }
        group.add(&problem);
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
    page: Weak<EditPage>,
    list: Rc<EffectList>,
    /// The ring light effect that was the last one in the list; the group is shown while it is chosen.
    kind: Cell<Kind>,
    rings: Part,
    speed: Slider,
    brightness: Slider,
    /// How bright the second color is, 0 to 255.
    background: Slider,
    colours: adw::PreferencesRow,
    names: [gtk::Label; 2],
    picks: [Rc<ColourPick>; 2],
    /// What the effect in the group has without a change of the user, see [`Section::unchanged`].
    base: Cell<Rings>,
    /// The user has chosen the effect from the list, and the controller has not shown it since then.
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
    pub fn new(ctl: &Rc<Ctl>, page: &Rc<EditPage>, list: &Rc<EffectList>) -> Rc<Section> {
        let speed = Slider::new("Speed", "", 100.0);
        let brightness = Slider::new("Brightness", "", 100.0);
        let background = Slider::new("Background", "", 255.0);
        let (colours, names, picks) = wheels();
        let rings = Part::new(
            &RINGS,
            RING_LIGHT,
            ABOUT_RINGS,
            vec![
                speed.row.clone().upcast(),
                brightness.row.clone().upcast(),
                colours.clone().upcast(),
                background.row.clone().upcast(),
            ],
            true,
        );
        let percent = Slider::new("Brightness", "", 100.0);
        percent.scale.set_value(100.0); // as `home_filled`
        let home = Part::new(
            &HOME_LED,
            "Home LED",
            "An extra function of this project. One setting for all profiles, and not in a backup. Even at 0% the LED glows a \
             little while the controller searches or pairs.",
            vec![percent.row.clone().upcast()],
            false,
        );
        home.group.add(&home.older);
        rings.older.set_title("There is a newer ring light");
        let s = Rc::new(Section {
            ctl: Rc::downgrade(ctl),
            page: Rc::downgrade(page),
            list: list.clone(),
            kind: Cell::new(Kind::ALL[0]),
            rings,
            speed,
            brightness,
            background,
            colours,
            names,
            picks,
            base: Cell::new(Rings::standard(Kind::ALL[0])),
            picked: Cell::default(),
            drafts: RefCell::default(),
            home,
            percent,
            home_filled: Cell::new(100),
            filling: Cell::default(),
            asking: Cell::default(),
        });
        s.fill(s.unchanged(Kind::ALL[0]));
        s.connect(ctl);
        s
    }

    /// The groups: the ring light and the Home LED.
    pub fn groups(&self) -> [&adw::PreferencesGroup; 2] {
        [&self.rings.group, &self.home.group]
    }

    /// Tells of a newer ring light. It goes below the list: the group is hidden with an effect that the older one cannot
    /// show, and that is when it is needed most.
    pub fn newer_rings(&self) -> &adw::ActionRow {
        &self.rings.older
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
        // The first color is sent as it is, the second one with its own brightness. That of the whole effect is a
        // setting of its own, on the command line too, and in no color.
        let (background, w) = (self.background.scale.clone(), Rc::downgrade(self));
        self.picks[1].connect_light(
            move |c| dimmed(c, background.value().round() as u8),
            move |pick, c| {
                let Some(s) = w.upgrade() else { return };
                let (full, v) = split(c);
                pick.set(full, false); // not as the user: black has to stay black
                s.background.scale.set_value(f64::from(v));
                s.edited();
            },
        );
        let pick = Rc::downgrade(&self.picks[1]);
        self.background.scale.connect_value_changed(move |_| pick.upgrade().iter().for_each(|p| p.light_changed()));
        let s = Rc::downgrade(self);
        self.list.connect_changed(move |list, by_user| {
            let Some(s) = s.upgrade() else { return };
            if by_user {
                s.chosen(list.chosen());
            }
            s.show_group();
        });
        // The lighting effect can change everywhere: on this page, on the controller, on the command line.
        let s = Rc::downgrade(self);
        ctl.listeners.borrow_mut().push(Box::new(move |ctl| {
            let Some(s) = s.upgrade() else { return };
            s.follow(ctl);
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
            let has_values = [&s.rings, &s.home].iter().any(|p| ctl.known.extras.borrow().has(p.module));
            // The list is there as long as the page is, the groups are not.
            if news && has_values && s.list.row.is_mapped() {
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
        self.rings.show(known, false); // see `show_group`
        self.home.show(known, known.home.is_some());
        if let Some(r) = known.usable_rings() {
            self.show_rings(r, false);
        } else {
            self.rings.show_settings(false); // if the group is shown, then because of that
        }
        if let Some(p) = known.home {
            self.show_home(p, false);
        }
        self.show_list();
    }

    /// The group of the ring light is there for the effect that is chosen, or to say that it could not be read.
    fn show_group(&self) {
        let Some(ctl) = self.ctl.upgrade() else { return };
        let known = ctl.known.extras.borrow();
        let own = matches!(self.list.chosen(), Choice::Own(_));
        self.rings.group.set_visible(known.has(&RINGS) && (own || known.unread));
    }

    /// What the list has to show if the page is filled for the lighting effect `led`: what the user is about to save, or
    /// else what the controller has.
    fn choice(&self, led: Option<LedEffect>, known: &Extras) -> Choice {
        let unsaved = known.usable_rings().is_some_and(|r| r.effects.contains(&self.kind.get())) && self.is_unsaved();
        if unsaved { Choice::Own(self.kind.get()) } else { known.on_controller(led) }
    }

    /// Fills the list with the page.
    pub fn fill_list(&self, ctl: &Ctl) {
        let (led, known) = (*ctl.led.borrow(), ctl.known.extras.borrow().clone());
        self.list.show(led, &known, self.choice(led, &known));
    }

    /// The same at any other time: an effect of 8BitDo's that is still to be written stays chosen.
    fn show_list(&self) {
        let Some(ctl) = self.ctl.upgrade() else { return };
        if self.vendor_waits(&ctl) {
            let (led, known) = (*ctl.led.borrow(), ctl.known.extras.borrow().clone());
            self.list.show(led, &known, self.list.chosen());
        } else {
            self.fill_list(&ctl);
        }
        self.changed();
    }

    fn vendor_waits(&self, ctl: &Ctl) -> bool {
        let chosen = self.list.chosen().vendor();
        chosen.is_some_and(|led| Some(led) != *ctl.led.borrow()) && self.page.upgrade().is_some_and(|p| p.dirty.get())
    }

    /// Shows another effect that the controller has now, by its star button.
    fn follow(&self, ctl: &Ctl) {
        let known = ctl.known.extras.borrow().clone();
        if let Some(r) = known.usable_rings() {
            let now = known.shown_rings(*ctl.led.borrow());
            if now.is_some_and(|n| n.kind == self.kind.get()) {
                self.picked.set(false);
            }
            if now.is_some_and(|n| n != self.wanted()) && !self.is_unsaved() {
                self.show_rings(r, false);
            }
        }
        self.show_list();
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

    /// Fills the group. What the user has changed stays, unless it was `saved` just now.
    fn show_rings(&self, r: &RingLight, saved: bool) {
        let Some(ctl) = self.ctl.upgrade() else { return };
        let shown = ctl.known.extras.borrow().shown_rings(*ctl.led.borrow());
        let show = if saved {
            self.picked.set(false);
            let now = r.rings.unwrap_or_else(|| self.wanted());
            self.take_draft(now.kind);
            now
        } else if self.wanted() != self.base.get() {
            self.wanted()
        } else if let Some(now) =
            shown.filter(|n| !self.vendor_waits(&ctl) && (!self.picked.get() || n.kind == self.kind.get()))
        {
            // What was changed on it before it was left.
            self.take_draft(now.kind).unwrap_or(now)
        } else {
            self.unchanged(self.kind.get())
        };
        if shown.is_some_and(|n| n.kind == show.kind) {
            self.picked.set(false);
        }
        self.fill(show);
        let star = if r.version >= STAR_SINCE { format!("{ABOUT_RINGS} {ABOUT_STAR}") } else { ABOUT_RINGS.to_owned() };
        self.rings.group.set_description(Some(&star));
        self.rings.show_settings(true);
        self.show_kind();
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
        self.kind.set(r.kind);
        self.base.set(self.unchanged(r.kind));
        self.speed.scale.set_value(f64::from(r.speed.get()));
        self.brightness.scale.set_value(f64::from(r.brightness.get()));
        let (full, v) = split(r.color2.rgb());
        self.picks[0].set(r.color.rgb(), false);
        self.picks[1].set(full, false);
        self.background.scale.set_value(f64::from(v));
        self.filling.set(false);
    }

    /// What the group shows.
    fn wanted(&self) -> Rings {
        let colour = |(r, g, b): Rgb| Colour::from_rgb(r, g, b);
        Rings {
            kind: self.kind.get(),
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

    /// The user has chosen another effect: a ring light effect is shown as it was left, or unchanged.
    fn chosen(&self, choice: Choice) {
        let left = self.wanted();
        if left != self.base.get() {
            self.take_draft(left.kind);
            self.drafts.borrow_mut().push(left);
        }
        if let Choice::Own(kind) = choice {
            let shown = self.ctl.upgrade().and_then(|c| c.known.extras.borrow().shown_rings(*c.led.borrow()));
            // One of 8BitDo's may be on its way to the controller. If it is not, `follow` finds out.
            let replaced = self.ctl.upgrade().is_some_and(|c| c.in_background());
            self.picked.set(replaced || shown.is_none_or(|r| r.kind != kind));
            self.fill(self.take_draft(kind).unwrap_or_else(|| self.unchanged(kind)));
        } else {
            self.picked.set(false);
            self.fill(self.unchanged(left.kind));
        }
        self.show_kind();
        self.changed();
    }

    /// Only the settings that count for the effect.
    fn show_kind(&self) {
        let kind = self.kind.get();
        let Some(ctl) = self.ctl.upgrade() else { return };
        let version = {
            let known = ctl.known.extras.borrow();
            if known.unread {
                return; // the group has only the error
            }
            known.rings_version()
        };
        let (name, _, colours) = about(version, kind);
        self.rings.group.set_title(name);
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
        let led = *ctl.led.borrow();
        let (shown, stored, version) = {
            let known = ctl.known.extras.borrow();
            (known.shown_rings(led), known.stored_rings(), known.rings_version())
        };
        let (wanted, on) = (self.wanted(), shown.is_some());
        let name = |r: Rings| about(version, r.kind).0;
        let (title, mut text) = match shown {
            Some(now) if now == wanted && stored.is_some_and(|r| r.kind != now.kind) => {
                ("On", "The controller shows this effect. You chose it with the star button.".to_owned())
            }
            Some(now) if now == wanted => ("On", "The controller shows this effect.".to_owned()),
            Some(now) if now.kind == wanted.kind => {
                ("Not saved yet", "The controller does not show your changes before you save them.".to_owned())
            }
            Some(now) => (NOT_THERE, format!("The controller still shows {}.", name(now))),
            None if led.is_some_and(rings::is_ours) => (NOT_THERE, "The lights are dark now.".to_owned()),
            None => {
                let now = model::about_effect(led.unwrap_or(LedEffect::Off)).0;
                (NOT_THERE, format!("The controller is still set to \u{201c}{now}\u{201d}."))
            }
        };
        let same = shown == Some(wanted);
        // There is only one record. Without a word, saving another effect would take the settings of this one.
        if let Some(lost) = stored.filter(|r| !same && r.kind != wanted.kind && has_own_settings(version, *r)) {
            let what = if on { "Saving" } else { "Switching it on" };
            text += &format!(" {what} also replaces your settings for {}.", name(lost));
        }
        self.rings.save.set_label(if on { "Save" } else { "Switch On" });
        self.rings.set_state(title, &text, !same);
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
                    {
                        let mut known = extras.borrow_mut();
                        (known.rings, known.unread) = (Some(r.clone()), false);
                    }
                    self.show_rings(&r, false);
                    ctl.notify_listeners();
                }
                Err(e) => {
                    extras.borrow_mut().unread = true;
                    self.rings.group.set_title(RING_LIGHT);
                    self.not_read(ctl, &self.rings, &e);
                    ctl.notify_listeners();
                }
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
            ctl.effect_set(known.led);
            ctl.toast("Ring light saved.");
            Ok(())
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

    fn with_rings(led: LedEffect, version: u8) -> Extras {
        let rings = Some(Rings::standard_in(version, Kind::Comet));
        let effects = Kind::shown_by(version).to_vec();
        Extras { rings: Some(RingLight { rings, led, effects, version }), ..Extras::default() }
    }

    fn names(led: LedEffect, known: &Extras) -> Vec<&'static str> {
        entries(Some(led), known).iter().map(|e| e.1).collect()
    }

    /// Why: with a second list for them, nobody found where to choose an effect of the ring light (#116). An entry that a
    /// controller cannot show would be as confusing.
    #[test]
    fn one_list_has_every_effect_that_the_controller_can_show() {
        let led = LedEffect::Dynamic;
        assert_eq!(names(led, &Extras::default()), ["Dynamic", "Fire Ring", "Custom", "Off"]);
        let all = ["Dynamic", "Fire Ring", "Custom", "Rainbow", "Comet", "Sparks", "Battery", "Sticks", "Off"];
        assert_eq!(names(led, &with_rings(led, 4)), all);
        assert_eq!(names(rings::EFFECT, &with_rings(rings::EFFECT, 4)), all, "what is on is one of them");
        let older = ["Dynamic", "Fire Ring", "Custom", "Rainbow", "Comet", "Sparks", "Battery", "Off"];
        assert_eq!(names(led, &with_rings(led, 1)), older);
    }

    /// Why: an effect that is none of the entries, shown as "Off", could not be switched off. The page must not write it
    /// either, nor one that needs its own button.
    #[test]
    fn what_cannot_be_chosen_has_an_honest_entry_and_is_never_written() {
        let last = |led, known: &Extras| *entries(Some(led), known).last().unwrap();
        let (on, star) = (rings::EFFECT, rings::by_star(Kind::Sparks));
        assert_eq!(last(on, &Extras::default()).1, "Ring light", "not asked yet");
        assert_eq!(last(on, &Extras { unread: true, ..with_rings(on, 4) }).1, "Ring light");
        assert_eq!(last(on, &Extras { no_rings: true, ..Extras::default() }).1, "Ring light (dark)");
        assert_eq!(last(star, &with_rings(star, 2)).1, "Ring light (dark)", "only version 3 knows the star button");
        assert_eq!(last(LedEffect::Other(13), &with_rings(on, 4)).1, "Unknown");
        for led in [on, star, LedEffect::Other(13)] {
            assert_eq!(last(led, &Extras::default()).0.vendor(), None);
        }
        let written = entries(Some(on), &with_rings(on, 4)).iter().filter_map(|e| e.0.vendor()).count();
        assert_eq!(written, LED_CHOICES.len());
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
