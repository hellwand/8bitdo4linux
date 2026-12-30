//! The pages of a controller (profiles, maintenance) and of a profile: buttons, sticks and triggers,
//! vibration, macros, lighting, motion.

use crate::art::{Art, Pick, View};
use crate::backup;
use crate::client::RpcError;
use crate::commands;
use crate::device::{CURRENT_SLOT, Ctl, EditPage, Open, Target, plain_row};
use crate::extra_lights::{Choice, EffectList, Extras, Section};
use crate::library::{self, Steps};
use crate::macro_editor::{self, Draft};
use crate::macro_library::{MacroLibrary, choose_ini};
use crate::macro_steps;
use crate::model::{self, MotionSettings, StickRanges};
use crate::ring_lights::{RingLights, StickLights};
use crate::switch_off;
use crate::vibration_test::VibrationTest;
use adw::prelude::*;
use eightbitdo_proto::kept::Kept;
use eightbitdo_proto::macros::{MacroFile, MacroUpload};
use eightbitdo_proto::profile::{
    BUTTON_COUNT, Button, GamepadMode, LedEffect, MacroBindings, MacroRecord, MotionMethod, MotionTarget, Name, Output,
    Rumble, STOP_ENDLESS, Slot, feature, is_endless,
};
use eightbitdo_proto::rings;
use gtk::{gio, glib};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};

/// The pages of `ctl` with their section key (the overview and firmware pages are in `device`).
pub fn build(ctl: &Rc<Ctl>) -> Vec<(&'static str, gtk::Widget)> {
    if let Target::Controller = ctl.target {
        if ctl.dinput.get() {
            return vec![("profiles", profiles(ctl))];
        }
        return vec![("profiles", profiles(ctl)), ("maintenance", maintenance(ctl))];
    }
    vec![
        ("buttons", buttons(ctl)),
        ("sticks", sticks(ctl)),
        ("vibration", vibration(ctl)),
        ("lighting", lighting(ctl)),
        ("motion", motion(ctl)),
        ("macros", macros(ctl)),
    ]
}

// ---------------------------------------------------------------------------------------------
// Widget helpers

pub fn group(title: &str, description: &str) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    if !description.is_empty() {
        g.set_description(Some(description));
    }
    g
}

pub fn switch_row(title: &str, subtitle: &str) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).use_markup(false).build()
}

pub fn combo_row(title: &str, subtitle: &str, items: &[&str]) -> adw::ComboRow {
    let m = gtk::StringList::new(items);
    let row = adw::ComboRow::builder().title(title).subtitle(subtitle).use_markup(false).model(&m).build();
    let longest = items.iter().map(|i| i.chars().count()).max().unwrap_or(0);
    row.set_list_factory(Some(&full_text_list(&row, longest)));
    row
}

/// Shows the chosen entry of a combo row in full: in a narrow window the title wraps instead. Only for short entries.
pub fn full_text_value() -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    f.connect_bind(|_, li| {
        let Some(li) = li.downcast_ref::<gtk::ListItem>() else { return };
        let text = li.item().and_downcast::<gtk::StringObject>().map(|s| s.string());
        li.set_child(Some(&gtk::Label::new(text.as_deref())));
    });
    f
}

/// Heads the macros in the list of functions of a button. It is an entry that cannot be chosen: a
/// combo row has no sections before libadwaita 1.6.
const MACROS_HEADING: &str = "Macros";
/// The same for the macros of the library: they are copied into the profile.
const LIBRARY_HEADING: &str = "Macros on this computer";

/// The entry behind the functions of an extra button that opens [`several_dialog`].
const SEVERAL: &str = "Several buttons\u{2026}";

/// Toggle buttons that flow into rows, for the buttons of the controller.
pub fn toggles(labels: &[&str]) -> (gtk::FlowBox, Vec<gtk::ToggleButton>) {
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .min_children_per_line(4)
        .max_children_per_line(8)
        .homogeneous(true)
        .column_spacing(6)
        .row_spacing(6)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    let toggle = |label: &&str| {
        let b = gtk::ToggleButton::builder().label(*label).build();
        flow.append(&b);
        // The toggle takes the focus, not the box around it.
        if let Some(c) = b.parent() {
            c.set_focusable(false);
        }
        b
    };
    let all = labels.iter().map(toggle).collect();
    (flow, all)
}

/// Asks what `b` presses together, starting with `now`; `f` gets the new value.
fn several_dialog(window: &adw::ApplicationWindow, b: Button, now: Output, f: impl Fn(Output) + 'static) {
    let all = model::combination(now);
    let labels: Vec<String> = all.iter().map(|(o, _)| model::part_label(*o)).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let (offered, more) = labels.split_at(model::COMBINABLE.len());
    let (flow, mut buttons) = toggles(offered);
    flow.set_max_children_per_line(4);
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    content.append(&flow);
    if !more.is_empty() {
        // Their names are long: among the others they would make every column as wide.
        let (flow, more) = toggles(more);
        flow.set_min_children_per_line(1);
        flow.set_max_children_per_line(2);
        let parts: Vec<Output> = all[offered.len()..].iter().map(|(o, _)| *o).collect();
        content.append(&gtk::Label::builder().label(model::not_offered_note(&parts)).wrap(true).xalign(0.0).build());
        content.append(&flow);
        buttons.extend(more);
    }
    let d = adw::MessageDialog::new(
        Some(window),
        Some(&format!("Buttons for {}", model::button_short(b))),
        Some("All of them are pressed together, LT and RT fully."),
    );
    d.set_extra_child(Some(&content));
    d.add_response("cancel", "Cancel");
    d.add_response("set", "Set");
    d.set_response_appearance("set", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("set"));
    d.set_close_response("cancel");
    d.set_response_enabled("set", all.iter().any(|(_, on)| *on));
    for (b, (_, on)) in buttons.iter().zip(&all) {
        b.set_active(*on);
    }
    for b in &buttons {
        let (d, buttons) = (d.downgrade(), buttons.iter().map(|b| b.downgrade()).collect::<Vec<_>>());
        b.connect_toggled(move |_| {
            if let Some(d) = d.upgrade() {
                let any = buttons.iter().filter_map(|b| b.upgrade()).any(|b| b.is_active());
                d.set_response_enabled("set", any);
            }
        });
    }
    d.connect_response(Some("set"), move |_, _| {
        let pressed = all.iter().zip(&buttons).filter(|(_, b)| b.is_active());
        f(Output::from_raw(pressed.fold(0, |raw, ((o, _), _)| raw | o.raw())));
    });
    d.present();
}

/// The entries of an open dropdown. The stock ones cut their text short in narrow rows; these are
/// as wide as the longest text.
fn full_text_list(row: &adw::ComboRow, longest: usize) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    let text = |li: &gtk::ListItem| li.item().and_downcast::<gtk::StringObject>().map(|s| s.string());
    let parts = |li: &gtk::ListItem| {
        let b = li.child()?;
        Some((b.first_child()?.downcast::<gtk::Label>().ok()?, b.last_child()?))
    };
    let mark = move |li: &gtk::ListItem, row: &adw::ComboRow| {
        if let Some((_, check)) = parts(li) {
            check.set_opacity(if li.item() == row.selected_item() { 1.0 } else { 0.0 });
        }
    };
    let r = row.downgrade();
    f.connect_setup(move |_, li| {
        let Some(li) = li.downcast_ref::<gtk::ListItem>() else { return };
        let b = gtk::Box::builder().spacing(6).build();
        b.append(&gtk::Label::builder().xalign(0.0).hexpand(true).width_chars(longest as i32).build());
        b.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        li.set_child(Some(&b));
        if let Some(r) = r.upgrade() {
            let li = li.downgrade();
            r.connect_selected_item_notify(move |r| {
                if let Some(li) = li.upgrade() {
                    mark(&li, r);
                }
            });
        }
    });
    let r = row.downgrade();
    f.connect_bind(move |_, li| {
        let Some(li) = li.downcast_ref::<gtk::ListItem>() else { return };
        if let (Some((label, _)), Some(t)) = (parts(li), text(li)) {
            let heading = t == MACROS_HEADING || t == LIBRARY_HEADING;
            label.set_label(&t);
            label.set_css_classes(if heading { &["caption-heading", "dim-label"] } else { &[] });
            li.set_activatable(!heading);
            li.set_selectable(!heading);
            li.set_focusable(!heading);
        }
        if let Some(r) = r.upgrade() {
            mark(li, &r);
        }
    });
    f
}

/// A combo row whose list is built once. Showing a value never touches the model from inside a
/// selection handler (that fed back into `notify::selected` and froze the UI): the handler is
/// blocked while the selection is set from code, and a value that is not in the list gets one
/// extra entry that is appended or removed in place.
pub struct ChoiceCombo {
    pub row: adw::ComboRow,
    strings: gtk::StringList,
    /// The entries built once; the macros follow them, behind their heading.
    functions: usize,
    /// All entries but the extra one.
    fixed: Cell<usize>,
    handler: RefCell<Option<glib::SignalHandlerId>>,
}

impl ChoiceCombo {
    pub fn new(title: &str, labels: &[String]) -> Rc<ChoiceCombo> {
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let row = combo_row(title, "", &refs);
        let strings = row.model().and_downcast::<gtk::StringList>().expect("string list");
        let n = labels.len();
        Rc::new(ChoiceCombo { row, strings, functions: n, fixed: Cell::new(n), handler: RefCell::new(None) })
    }

    /// `f(index)` runs once per choice made by the user (never for [`Self::show`]).
    pub fn connect_changed(self: &Rc<Self>, f: impl Fn(usize) + 'static) {
        let me = Rc::downgrade(self);
        let id = self.row.connect_selected_notify(move |r| {
            let i = r.selected() as usize;
            // The extra "unknown value" entry is not a choice.
            if me.upgrade().is_some_and(|c| i < c.fixed.get()) {
                f(i);
            }
        });
        *self.handler.borrow_mut() = Some(id);
    }

    /// Index of the first macro; the heading sits before it.
    fn first_macro(&self) -> usize {
        self.functions + 1
    }

    /// Index of the first macro of the library, behind `macros` of the profile.
    fn first_of_library(&self, macros: usize) -> usize {
        self.first_macro() + if macros > 0 { macros + 1 } else { 0 }
    }

    /// Offers the macros of the profile and of the library below the functions. Call [`Self::show`]
    /// afterwards.
    fn set_macros(&self, names: &[String], library: &[String]) {
        let mut new: Vec<&str> = Vec::new();
        for (heading, names) in [(MACROS_HEADING, names), (LIBRARY_HEADING, library)] {
            if !names.is_empty() {
                new.push(heading);
                new.extend(names.iter().map(String::as_str));
            }
        }
        let old: Vec<_> = (self.functions..self.fixed.get()).filter_map(|i| self.strings.string(i as u32)).collect();
        if old == new {
            return;
        }
        let guard = self.handler.borrow();
        if let Some(id) = guard.as_ref() {
            self.row.block_signal(id);
        }
        let n = self.functions as u32;
        self.strings.splice(n, self.strings.n_items() - n, &new);
        self.fixed.set(self.functions + new.len());
        if let Some(id) = guard.as_ref() {
            self.row.unblock_signal(id);
        }
    }

    /// Shows a choice (`Some(index)`) or an unknown value (`None`, labelled `extra`).
    pub fn show(&self, index: Option<usize>, extra: &str) {
        let guard = self.handler.borrow();
        if let Some(id) = guard.as_ref() {
            self.row.block_signal(id);
        }
        let fixed = self.fixed.get();
        while self.strings.n_items() as usize > fixed {
            self.strings.remove(fixed as u32);
        }
        let idx = match index {
            Some(i) => i,
            None => {
                self.strings.append(extra);
                fixed
            }
        };
        self.row.set_selected(idx as u32);
        if let Some(id) = guard.as_ref() {
            self.row.unblock_signal(id);
        }
    }
}

struct ScaleRow {
    row: adw::ActionRow,
    scale: gtk::Scale,
    label: gtk::Label,
    show: fn(f64) -> String,
}

impl ScaleRow {
    fn new(
        page: &Rc<EditPage>,
        title: &str,
        subtitle: &str,
        min: f64,
        max: f64,
        show: fn(f64) -> String,
        factory: u8,
    ) -> Rc<ScaleRow> {
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, 1.0);
        scale.set_digits(0);
        scale.set_draw_value(false);
        scale.set_valign(gtk::Align::Center);
        scale.set_hexpand(true);
        scale.set_width_request(160);
        scale.update_property(&[gtk::accessible::Property::Label(title)]);
        let label = gtk::Label::builder().width_chars(5).xalign(1.0).css_classes(["numeric"]).build();
        let row = plain_row(title, subtitle);
        row.add_suffix(&scale);
        row.add_suffix(&label);
        let mark = FactoryMark::on(&row, true);
        let sr = Rc::new(ScaleRow { row, scale, label, show });
        sr.label.set_text(&show(sr.scale.value()));
        mark.show(model::scale_differs(sr.scale.value(), factory));
        let s = sr.scale.clone();
        // As a drag to that value, so a linked slider (see `link_range`) still limits it.
        mark.button.connect_clicked(move |_| {
            s.emit_by_name::<bool>("change-value", &[&gtk::ScrollType::Jump, &f64::from(factory)]);
        });
        let (p, l) = (page.clone(), sr.label.clone());
        sr.scale.connect_value_changed(move |s| {
            l.set_text(&show(s.value()));
            mark.show(model::scale_differs(s.value(), factory));
            p.mark();
        });
        sr
    }
    fn set(&self, v: f64) {
        self.scale.set_value(v);
        self.label.set_text(&(self.show)(v));
    }
    fn get(&self) -> u8 {
        self.scale.value().round() as u8
    }
}

/// The dead zone slider stops at the outer limit and the limit at the dead zone.
fn link_range(dead: &gtk::Scale, limit: &gtk::Scale) {
    let veto = |s: &gtk::Scale, v: f64, allowed: f64| {
        if (allowed - v).abs() < f64::EPSILON {
            return glib::Propagation::Proceed;
        }
        s.set_value(allowed);
        glib::Propagation::Stop
    };
    let l = limit.clone();
    dead.connect_change_value(move |s, _, v| veto(s, v, model::clamp_dead_zone(v, l.value())));
    let d = dead.clone();
    limit.connect_change_value(move |s, _, v| veto(s, v, model::clamp_outer_limit(v, d.value())));
}

fn pct_stick(v: f64) -> String {
    format!("{:.0}%", model::stick_percent(v))
}
fn pct_trigger(v: f64) -> String {
    format!("{:.0}%", model::trigger_percent(v))
}
fn plain_num(v: f64) -> String {
    format!("{v:.0}")
}
fn pct255(v: f64) -> String {
    format!("{:.0}%", v / 2.55)
}
fn level(v: f64) -> String {
    if v < 0.5 { "Off".into() } else { format!("{v:.0}") }
}

/// A card with the controller picture; the inputs it highlights show what a setting acts on.
fn art_card(ctl: &Rc<Ctl>) -> (gtk::Box, Art) {
    let art = Art::new(&ctl.model, false);
    ctl.arts.borrow_mut().push(art.clone());
    art.area.set_content_height(230);
    art.area.set_content_width(300);
    let card = gtk::Box::builder().css_classes(["card"]).valign(gtk::Align::Start).build();
    art.area.set_margin_top(10);
    art.area.set_margin_bottom(10);
    art.area.set_hexpand(true);
    card.append(&art.area);
    (card, art)
}

/// Page width (sp, without the sidebar) from which a page puts its two columns side by side.
const COLUMNS_SP: f64 = 760.0;

/// The layout of every page that is not Buttons or Sticks: groups in a centred clamp, in one
/// column (`right` empty, a narrow clamp: a lone group stretched over 1600 px reads badly) or in
/// two columns from [`COLUMNS_SP`] on, stacked below that. Wider windows grow the columns up to
/// the clamp instead of leaving a 575 px strip in the middle.
pub fn columns(left: &[&gtk::Widget], right: &[&gtk::Widget]) -> gtk::Widget {
    columns_of(if right.is_empty() { 640 } else { 1100 }, left, right, None)
}

/// [`columns`] with its own width of the clamp. `last` is below the left column, and with the columns stacked it is the
/// end of the page.
fn columns_of(max: i32, left: &[&gtk::Widget], right: &[&gtk::Widget], last: Option<&gtk::Widget>) -> gtk::Widget {
    let col = |ws: &[&gtk::Widget]| {
        let b = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .hexpand(true)
            .valign(gtk::Align::Start)
            .build();
        ws.iter().for_each(|w| b.append(*w));
        b
    };
    let row = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).build();
    let (left_col, right_col) = (col(left), col(right));
    row.append(&left_col);
    if !right.is_empty() {
        row.append(&right_col);
    }
    if let Some(w) = last {
        right_col.append(w);
    }
    let clamp = adw::Clamp::builder()
        .maximum_size(max)
        .tightening_threshold(max)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .child(&row)
        .build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    let bin = adw::BreakpointBin::new();
    bin.set_width_request(300);
    bin.set_height_request(300);
    if !right.is_empty() {
        let wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MinWidth,
            COLUMNS_SP,
            adw::LengthUnit::Sp,
        ));
        wide.add_setter(&row, "orientation", Some(&gtk::Orientation::Horizontal.to_value()));
        wide.add_setter(&row, "homogeneous", Some(&true.to_value()));
        if let Some(w) = last {
            // Weak: the page holds the breakpoint.
            let move_to = |from: &gtk::Box, to: &gtk::Box| {
                let (from, to, w) = (from.downgrade(), to.downgrade(), w.downgrade());
                move |_: &adw::Breakpoint| {
                    if let (Some(from), Some(to), Some(w)) = (from.upgrade(), to.upgrade(), w.upgrade()) {
                        from.remove(&w);
                        to.append(&w);
                    }
                }
            };
            wide.connect_apply(move_to(&right_col, &left_col));
            wide.connect_unapply(move_to(&left_col, &right_col));
        }
        bin.add_breakpoint(wide);
    }
    bin.set_child(Some(&scroll));
    bin.upcast()
}

pub fn flat_button(icon: &str, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    b.update_property(&[gtk::accessible::Property::Label(tooltip)]);
    b
}

/// The orange dot a setting row shows while its value differs from the factory setting (the same
/// dot as on the Buttons page). It is a flat button: a click resets the row to the factory value.
#[derive(Clone)]
struct FactoryMark {
    button: gtk::Button,
    /// Keep the space of a hidden mark (the row then never changes width), or collapse it.
    reserve: bool,
}

impl FactoryMark {
    /// Adds the dot as the last suffix of `row`.
    fn on(row: &impl IsA<adw::ActionRow>, reserve: bool) -> FactoryMark {
        let button = flat_button("media-record-symbolic", "Reset to factory setting");
        button.add_css_class("changed-dot");
        button.update_property(&[gtk::accessible::Property::Label("Changed from the factory setting; reset")]);
        row.add_suffix(&button);
        let mark = FactoryMark { button, reserve };
        mark.show(false);
        mark
    }
    fn show(&self, differs: bool) {
        if self.reserve {
            fade(&self.button, differs);
        } else {
            self.button.set_visible(differs);
        }
    }
}

/// Shows or hides a mark but keeps its space, so a row does not change width when a mark appears
/// (a hidden mark is transparent, cannot be focused or clicked and is not announced).
fn fade(w: &(impl IsA<gtk::Widget> + IsA<gtk::Accessible>), on: bool) {
    w.set_opacity(if on { 1.0 } else { 0.0 });
    w.set_sensitive(on);
    w.update_state(&[gtk::accessible::State::Hidden(!on)]);
}

/// Marks a switch row that is not at its factory state; reset flips it back.
fn track_switch(row: &adw::SwitchRow, factory: bool) {
    let mark = FactoryMark::on(row, true);
    let r = row.clone();
    mark.button.connect_clicked(move |_| r.set_active(factory));
    row.connect_active_notify(move |r| mark.show(r.is_active() != factory));
}

/// Marks a combo row that does not show its factory entry; reset selects it again.
fn track_combo(row: &adw::ComboRow, factory: u32) {
    let mark = FactoryMark::on(row, true);
    let r = row.clone();
    mark.button.connect_clicked(move |_| r.set_selected(factory));
    mark.show(row.selected() != factory);
    row.connect_selected_notify(move |r| mark.show(r.selected() != factory));
}

fn set_combo_by_value<T: PartialEq + Copy>(row: &adw::ComboRow, list: &[(T, &str)], v: T) {
    let idx = list.iter().position(|(c, _)| *c == v).unwrap_or(0);
    row.set_selected(idx as u32);
}

// ---------------------------------------------------------------------------------------------
// Buttons

/// Page widths (the page, without the sidebar: about 900 / 1140 sp of window) from which the Buttons page uses two columns / puts the picture left.
const MEDIUM_SP: f64 = 620.0;
const WIDE_SP: f64 = 860.0;

struct ButtonsState {
    outputs: RefCell<[Output; BUTTON_COUNT]>,
    /// The macros and what starts them; a macro replaces the output of its button.
    macros: RefCell<MacroBindings>,
    /// The macros on this computer.
    library: RefCell<Vec<library::Macro>>,
    selected: Cell<Option<Button>>,
}

impl ButtonsState {
    /// The macros of the library to choose from: not those that the profile already has. The steps of those
    /// on the controller are not known here.
    fn offered(&self, ctl: &Ctl) -> Vec<library::Macro> {
        let (m, file) = (self.macros.borrow(), ctl.entry());
        let same = |i: usize, r: &MacroRecord, l: &library::Macro| {
            file.as_ref().is_none_or(|e| e.steps[i] == l.file.steps)
                && r.name.text().as_deref() == Some(&l.name)
                && usize::from(r.max_steps) == l.file.steps.len()
                && (r.cycles_num, r.interval_ms) == (l.file.cycles, l.file.interval_ms)
        };
        let all = self.library.borrow();
        all.iter().filter(|l| !m.used().iter().any(|(i, r)| same(*i, r, l))).cloned().collect()
    }
}

/// What macro `index` is called in the list of functions: in quotes, a macro can be named "A". Short,
/// the rows of the paddles have little room beside their title.
fn macro_entry(m: &MacroBindings, index: usize) -> String {
    format!("\"{}\"", model::macro_title(index, &m.records[index]))
}

/// Makes `b` play macro `index`, or none, and says what is not to be seen in the row of `b`.
fn choose_macro(ctl: &Ctl, page: &EditPage, st: &ButtonsState, b: Button, index: Option<usize>) {
    page.added.borrow_mut().retain(|(a, _)| *a != b);
    let mut m = st.macros.borrow_mut();
    let name = |i: usize| model::macro_title(i, &m.records[i]);
    let replaced = model::macro_on(&m, b);
    if let Some(i) = index
        && let Some(from) = Button::ALL.into_iter().find(|b| model::macro_on(&m, *b) == Some(i))
    {
        say_moved(ctl, st, &name(i), from, b);
    }
    if let Some(i) = replaced {
        ctl.toast(&format!("\"{}\" has no start button now. The macro is kept.", name(i)));
    }
    model::bind_macro(&mut m, b, index);
}

fn say_moved(ctl: &Ctl, st: &ButtonsState, name: &str, from: Button, to: Button) {
    ctl.toast(&format!(
        "\"{name}\" starts with {} now. {} is back to: {}",
        model::button_short(to),
        model::button_short(from),
        model::output_label(st.outputs.borrow()[from.index()])
    ));
}

/// Makes `b` play a macro of the library; Apply copies it into the profile.
fn choose_from_library(ctl: &Ctl, page: &EditPage, st: &ButtonsState, b: Button, m: library::Macro) {
    let (old, mut added): (Vec<_>, Vec<_>) =
        page.added.take().into_iter().partition(|(a, o)| *a == b || o.path == m.path);
    added.push((b, m));
    let names: Vec<&str> = added.iter().map(|(_, m)| m.name.as_str()).collect();
    if model::places(&st.macros.borrow(), &names).is_none() {
        ctl.toast(macro_editor::FULL);
        added.pop();
        added.extend(old);
        *page.added.borrow_mut() = added;
        return;
    }
    let (_, m) = added.last().expect("just added");
    if let Some((from, _)) = old.iter().find(|(a, o)| *a != b && o.path == m.path) {
        say_moved(ctl, st, &m.name, *from, b);
    }
    choose_macro(ctl, page, st, b, None);
    *page.added.borrow_mut() = added;
}

/// The views of the picture to choose from. A toggle that is already the shown view (the page itself switched
/// it) must not run again: switching would drop a selected button that the new view does not show.
pub fn view_toggles(art: &Art) -> (gtk::Box, Vec<gtk::ToggleButton>) {
    let front = gtk::ToggleButton::builder().label("Front").active(true).build();
    let back = gtk::ToggleButton::builder().label("Back").group(&front).build();
    let top = gtk::ToggleButton::builder()
        .label("Top")
        .group(&front)
        .tooltip_text("The top edge: L4 and R4 are only here")
        .build();
    let row = gtk::Box::builder().css_classes(["linked"]).halign(gtk::Align::Center).build();
    let all = vec![front, back, top];
    for (btn, view) in all.iter().zip([View::Front, View::Back, View::Top]) {
        row.append(btn);
        let a = art.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() && a.view() != view {
                a.switch_view(view);
            }
        });
    }
    (row, all)
}

/// The picture shows `b` (and the Front/Back/Top switcher follows) without touching the selection:
/// only a view that lacks the button is left, so moving over the list does not make it flicker.
pub fn show_in_art(art: &Art, toggles: &[gtk::ToggleButton], b: Button) {
    art.show(b);
    toggles[match art.view() {
        View::Front => 0,
        View::Back => 1,
        View::Top => 2,
    }]
    .set_active(true);
}

/// The picture's accessible description: which button is selected and what it acts as.
fn describe(art: &Art, b: Option<Button>, page: &EditPage, st: &ButtonsState) {
    let (m, added) = (st.macros.borrow(), page.added.borrow());
    let plays = |b: Button| {
        let new = added.iter().find(|(a, _)| *a == b).map(|(_, m)| m.name.clone());
        new.or_else(|| model::macro_on(&m, b).map(|i| model::macro_title(i, &m.records[i])))
    };
    let text = match b.and_then(|b| Some((b, plays(b)?))) {
        Some((b, name)) => format!("Selected: {}, plays macro {name}", model::button_short(b)),
        None => model::selection_description(b.map(|b| (b, st.outputs.borrow()[b.index()]))),
    };
    art.area.update_property(&[gtk::accessible::Property::Description(&text)]);
}

fn buttons(ctl: &Rc<Ctl>) -> gtk::Widget {
    let page = EditPage::new(ctl, "buttons");
    let st = Rc::new(ButtonsState {
        outputs: RefCell::new(std::array::from_fn(|i| model::default_output(Button::ALL[i]))),
        macros: RefCell::new(model::default_slot(0).macros),
        library: RefCell::default(),
        selected: Cell::new(None),
    });

    let art = Art::new(&ctl.model, true);
    ctl.arts.borrow_mut().push(art.clone());
    art.area.set_content_width(240);
    // Fits the ratio of the frame below, which would ask for more width otherwise.
    art.area.set_content_height(184);
    art.area.set_hexpand(true);
    let (views, toggles) = view_toggles(&art);
    views.set_margin_top(12);
    let hint = gtk::Label::builder()
        .label("Orange dots mark buttons that differ from the factory setting.")
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(12)
        .build();
    let left = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Start)
        .css_classes(["card"])
        .build();
    left.append(&views);
    // The picture grows with the width (up to the clamp), keeping its aspect ratio.
    let frame = gtk::AspectFrame::builder()
        .ratio(1.3)
        .obey_child(false)
        .child(&art.area)
        .margin_start(12)
        .margin_end(12)
        .build();
    let clamp = adw::Clamp::builder().maximum_size(700).tightening_threshold(700).child(&frame).build();
    left.append(&clamp);
    left.append(&hint);

    if let Some(display) = gtk::gdk::Display::default() {
        let css = gtk::CssProvider::new();
        css.load_from_string(
            "row.compact-row { min-height: 0; } row.compact-row > box.header { min-height: 0; padding-top: 0; padding-bottom: 0; }\n\
             row.compact-row > box.header > box.title { margin-top: 6px; margin-bottom: 6px; }\n\
             row.button-selected { background-color: alpha(@accent_bg_color, 0.22); }\n\
             row.button-hover { background-color: alpha(@window_fg_color, 0.12); }\n\
             button.changed-dot { color: CHANGED; min-width: 24px; min-height: 24px; padding: 0; }\n\
             button.swatch { min-width: 0; min-height: 0; padding: 3px; }"
                .replace("CHANGED", &crate::art::css_rgb(crate::art::CHANGED_DOT))
                .as_str(),
        );
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    // The list is the editor: every row has its own "Acts as" dropdown.
    let labels = model::output_labels(model::OUTPUT_CHOICES);
    let mut with_several = labels.clone();
    with_several.push(SEVERAL.to_owned());
    let extra = [Button::P1, Button::P2, Button::P3, Button::P4];
    let mut choices_by_button: Vec<Option<Rc<ChoiceCombo>>> = vec![None; BUTTON_COUNT];
    let mut dots_by_button: Vec<Option<gtk::Button>> = vec![None; BUTTON_COUNT];
    let mut groups: Vec<adw::PreferencesGroup> = Vec::new();
    for (title, members) in model::BUTTON_GROUPS {
        let g = group(title, "");
        for b in *members {
            let choice =
                ChoiceCombo::new(model::button_short(*b), if extra.contains(b) { &with_several } else { &labels });
            choice.row.add_css_class("compact-row");
            let mark = FactoryMark::on(&choice.row, false);
            g.add(&choice.row);
            choices_by_button[b.index()] = Some(choice);
            dots_by_button[b.index()] = Some(mark.button);
        }
        groups.push(g);
    }
    let choices: Vec<Rc<ChoiceCombo>> =
        choices_by_button.into_iter().map(|r| r.expect("every button grouped")).collect();
    let dots: Vec<gtk::Button> = dots_by_button.into_iter().map(|r| r.expect("every button grouped")).collect();

    // Two columns of groups (A: face, shoulders, sticks; B: D-pad, system, extra buttons).
    let col = || {
        gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .hexpand(true)
            .valign(gtk::Align::Start)
            .build()
    };
    let (col_a, col_b) = (col(), col());
    for (i, g) in groups.iter().enumerate() {
        if i < 3 { &col_a } else { &col_b }.append(g);
    }
    let cols = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).hexpand(true).build();
    cols.append(&col_a);
    cols.append(&col_b);

    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    outer.append(&left);
    outer.append(&cols);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .child(&outer)
        .build();
    // Narrow: one column under the picture. Medium: smaller picture on top, two columns below.
    // Wide: the picture on the left, the two columns to its right.
    let bin = adw::BreakpointBin::new();
    bin.set_width_request(300);
    bin.set_height_request(300);
    let width_at_least = |sp: f64| {
        adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MinWidth,
            sp,
            adw::LengthUnit::Sp,
        ))
    };
    let medium = width_at_least(MEDIUM_SP);
    medium.add_setter(&cols, "orientation", Some(&gtk::Orientation::Horizontal.to_value()));
    medium.add_setter(&left, "halign", Some(&gtk::Align::Center.to_value()));
    medium.add_setter(&left, "width-request", Some(&400i32.to_value()));
    medium.add_setter(&clamp, "maximum-size", Some(&400i32.to_value()));
    bin.add_breakpoint(medium);
    let wide = width_at_least(WIDE_SP);
    // Only the last matching breakpoint applies, so it repeats the medium setters.
    wide.add_setter(&cols, "orientation", Some(&gtk::Orientation::Horizontal.to_value()));
    wide.add_setter(&outer, "orientation", Some(&gtk::Orientation::Horizontal.to_value()));
    // The picture takes its share of the spare width, so it grows with the window instead of
    // leaving empty space; the two columns keep their compact rows.
    wide.add_setter(&left, "halign", Some(&gtk::Align::Fill.to_value()));
    wide.add_setter(&left, "hexpand", Some(&true.to_value()));
    wide.add_setter(&left, "width-request", Some(&240i32.to_value()));
    // Columns need ~250 px to show a label and its dropdown; below that the picture gives way.
    wide.add_setter(&col_a, "width-request", Some(&250i32.to_value()));
    wide.add_setter(&col_b, "width-request", Some(&250i32.to_value()));
    wide.add_setter(&clamp, "maximum-size", Some(&900i32.to_value()));
    wide.add_setter(&clamp, "tightening-threshold", Some(&900i32.to_value()));
    bin.add_breakpoint(wide);
    bin.set_child(Some(&scroll));
    let toggle_set = toggles.clone();
    *ctl.buttons_art.borrow_mut() = Some((art.clone(), toggles));
    // The controller never uses a profile that is only on this computer.
    if matches!(ctl.target, Target::Slot(_)) {
        let live = crate::live::Live::new(ctl);
        let (a, t) = (art.clone(), toggle_set.clone());
        live.picture(&art, move |b| show_in_art(&a, &t, b));
        let caption = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            // Its natural width would widen the card in the medium layout.
            .max_width_chars(40)
            .css_classes(["dim-label", "caption"])
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(12)
            .build();
        live.picture_caption(&caption);
        left.append(&caption);
    }

    // Refresh everything that shows the mapping.
    let refresh_all: Rc<dyn Fn()> = {
        let (st, page, art, choices, dots) = (st.clone(), page.clone(), art.clone(), choices.clone(), dots.clone());
        let ctl = Rc::downgrade(ctl);
        Rc::new(move || {
            let Some(ctl) = ctl.upgrade() else { return };
            let outs = *st.outputs.borrow();
            let mut changed = HashSet::new();
            let macros = *st.macros.borrow();
            let used: Vec<usize> = macros.used().into_iter().map(|(i, _)| i).collect();
            let names: Vec<String> = used.iter().map(|i| macro_entry(&macros, *i)).collect();
            let library = st.offered(&ctl);
            let library_names: Vec<String> = library.iter().map(|m| format!("\"{}\"", m.name)).collect();
            let added = page.added.borrow();
            for (i, b) in Button::ALL.iter().enumerate() {
                let cur = outs[i];
                let offered = model::TRIGGER_CHOICES.contains(&model::own_code(*b));
                if offered {
                    choices[i].set_macros(&names, &library_names);
                }
                let plays = model::macro_on(&macros, *b);
                let new = added.iter().find(|(a, _)| a == b).map(|(_, m)| m);
                match (new, plays) {
                    (Some(m), _) => {
                        let at = library.iter().position(|l| l.path == m.path);
                        let first = choices[i].first_of_library(used.len());
                        choices[i].show(at.map(|p| first + p), &format!("\"{}\"", m.name));
                    }
                    (None, Some(m)) => choices[i].show(
                        used.iter().position(|u| *u == m && offered).map(|p| choices[i].first_macro() + p),
                        &macro_entry(&macros, m),
                    ),
                    (None, None) => {
                        choices[i].show(model::OUTPUT_CHOICES.iter().position(|c| *c == cur), &model::output_label(cur))
                    }
                }
                let differs = new.is_some() || plays.is_some() || cur != model::default_output(*b);
                // A long combination is cut off in the row.
                let several = (cur.parts().len() > 1).then(|| format!("Set to {}. ", model::output_label(cur)));
                let tip = differs.then(|| {
                    let new =
                        new.map(|m| format!("Plays the macro \"{}\", which Apply copies into this profile. ", m.name));
                    let plays = new.or(plays.map(|m| format!("Plays the macro {}. ", macro_entry(&macros, m))));
                    let factory = model::output_label(model::default_output(*b));
                    format!("{}Factory setting: {factory}", plays.or(several).unwrap_or_default())
                });
                choices[i].row.set_tooltip_text(tip.as_deref());
                dots[i].set_visible(differs);
                if differs {
                    changed.insert(*b);
                }
            }
            art.set_changed(changed);
            describe(&art, st.selected.get(), &page, &st);
        })
    };
    // Changed on another page: read again whenever this one appears.
    let (st1, refresh) = (st.clone(), refresh_all.clone());
    bin.connect_map(move |_| {
        *st1.library.borrow_mut() = library::macros(&library::macro_dir()).0;
        refresh();
    });

    {
        let (st, page, art2, choices_sel, toggles_sel) =
            (st.clone(), page.clone(), art.clone(), choices.clone(), toggle_set.clone());
        let st_keys = st.clone();
        // `focus`: the selection came from the picture, so the row is brought into view and its
        // dropdown gets the keyboard focus (the scrolled window follows the focus). A click in the
        // list needs neither.
        let sel: Rc<dyn Fn(Option<Button>, bool)> = Rc::new(move |b, focus| {
            if let Some(old) = st.selected.replace(b) {
                choices_sel[old.index()].row.remove_css_class("button-selected");
            }
            art2.set_selected(b);
            describe(&art2, b, &page, &st);
            if let Some(b) = b {
                show_in_art(&art2, &toggles_sel, b);
                let row = &choices_sel[b.index()].row;
                row.add_css_class("button-selected");
                if focus {
                    row.grab_focus();
                }
            }
        });
        let s = sel.clone();
        // Arrow keys keep the focus in the picture; a click or Enter moves it to the row.
        art.connect_selected(move |b, how| s(b, how != Pick::Arrow));
        for (i, c) in choices.iter().enumerate() {
            let b = Button::ALL[i];
            // Hovering a row points at its button in the picture.
            let motion = gtk::EventControllerMotion::new();
            let (a, t) = (art.clone(), toggle_set.clone());
            let row = c.row.clone();
            motion.connect_enter(move |_, _, _| {
                show_in_art(&a, &t, b);
                a.set_hover(Some(b));
                row.add_css_class("button-hover");
            });
            let (a, t, row, st) = (art.clone(), toggle_set.clone(), c.row.clone(), st_keys.clone());
            motion.connect_leave(move |_| {
                a.set_hover(None);
                row.remove_css_class("button-hover");
                // Not at once: on the way to another row the picture would flicker.
                let (a, t, st) = (a.clone(), t.clone(), st.clone());
                glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
                    if let Some(b) = st.selected.get().filter(|_| a.hovered().is_none()) {
                        show_in_art(&a, &t, b);
                    }
                });
            });
            c.row.add_controller(motion);
        }
        // And the other way round: a button under the pointer in the picture lights its row, with
        // the same look as hovering the row itself (neutral; the selection is the accent colour).
        let rows: Vec<adw::ComboRow> = choices.iter().map(|c| c.row.clone()).collect();
        let lit: Rc<Cell<Option<usize>>> = Rc::default();
        art.connect_hovered(move |b| {
            if let Some(r) = lit.take().and_then(|i| rows.get(i)) {
                r.remove_css_class("button-hover");
            }
            if let Some(i) = b.map(|b| b.index())
                && let Some(r) = rows.get(i)
            {
                r.add_css_class("button-hover");
                lit.set(Some(i));
            }
        });
        // A click on a row selects it, a click anywhere else but the picture clears the selection
        // (the picture handles its own clicks). The gesture only watches: the click goes on.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (s, st, bin2, left2, choices2) = (sel.clone(), st_keys.clone(), bin.clone(), left.clone(), choices.clone());
        click.connect_pressed(move |_, _, x, y| {
            let Some(hit) = bin2.pick(x, y, gtk::PickFlags::DEFAULT) else { return };
            if hit == *left2.upcast_ref::<gtk::Widget>() || hit.is_ancestor(&left2) {
                return;
            }
            let row =
                choices2.iter().position(|c| hit == *c.row.upcast_ref::<gtk::Widget>() || hit.is_ancestor(&c.row));
            let new = row.map(|i| Button::ALL[i]);
            if new != st.selected.get() {
                s(new, false);
            }
        });
        bin.add_controller(click);
        // Esc anywhere on the page (the picture handles it itself when it has the focus).
        let keys = gtk::EventControllerKey::new();
        let s = sel.clone();
        let st = st_keys;
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape && st.selected.get().is_some() {
                s(None, false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        bin.add_controller(keys);
    }
    for (i, c) in choices.iter().enumerate() {
        let b = Button::ALL[i];
        let (st1, page1, refresh1) = (st.clone(), page.clone(), refresh_all.clone());
        let (ctl1, combo) = (Rc::downgrade(ctl), Rc::downgrade(c));
        c.connect_changed(move |i| {
            let (Some(ctl), Some(c)) = (ctl1.upgrade(), combo.upgrade()) else { return };
            let used: Vec<usize> = st1.macros.borrow().used().into_iter().map(|(i, _)| i).collect();
            let new = i.checked_sub(c.first_of_library(used.len())).and_then(|n| st1.offered(&ctl).into_iter().nth(n));
            if extra.contains(&b) && i == model::OUTPUT_CHOICES.len() {
                let (c, page, st, refresh) = (Rc::downgrade(&ctl), page1.clone(), st1.clone(), refresh1.clone());
                let now = st1.outputs.borrow()[b.index()];
                several_dialog(&ctl.window, b, now, move |o| {
                    let Some(ctl) = c.upgrade() else { return };
                    st.outputs.borrow_mut()[b.index()] = o;
                    choose_macro(&ctl, &page, &st, b, None);
                    page.mark();
                    refresh();
                });
            } else if let Some(o) = model::OUTPUT_CHOICES.get(i) {
                st1.outputs.borrow_mut()[b.index()] = *o;
                choose_macro(&ctl, &page1, &st1, b, None);
                page1.mark();
            } else if let Some(m) = new {
                choose_from_library(&ctl, &page1, &st1, b, m);
                page1.mark();
            } else if let Some(index) = i.checked_sub(c.first_macro()).and_then(|n| used.get(n)) {
                choose_macro(&ctl, &page1, &st1, b, Some(*index));
                page1.mark();
            }
            refresh1();
        });
        let (st, page, refresh, ctl) = (st.clone(), page.clone(), refresh_all.clone(), Rc::downgrade(ctl));
        dots[i].connect_clicked(move |_| {
            let Some(ctl) = ctl.upgrade() else { return };
            choose_macro(&ctl, &page, &st, b, None);
            st.outputs.borrow_mut()[b.index()] = model::default_output(b);
            page.mark();
            refresh();
        });
    }
    {
        let (st1, st2, refresh) = (st.clone(), st, refresh_all);
        let (page1, page2) = (page.clone(), page.clone());
        page.set_hooks(
            move |ctl| {
                if let Some(p) = ctl.profile.borrow().as_ref() {
                    *st1.outputs.borrow_mut() = p.map.outputs;
                    let mut m = model::bindings(p);
                    // The button starts the macro that is to be added, whatever it got elsewhere.
                    page1.added.borrow().iter().for_each(|(b, _)| model::bind_macro(&mut m, *b, None));
                    *st1.macros.borrow_mut() = m;
                }
                refresh();
            },
            move |ctl| {
                let (outs, m, added) = (*st2.outputs.borrow(), *st2.macros.borrow(), page2.added.borrow());
                if !added.is_empty() && matches!(ctl.target, Target::Slot(_)) && !ctl.known.macros_allowed() {
                    return Err("Set the controller's switch to 2.4G to save macros.".to_owned());
                }
                // As they are now: they can be changed on the Macros page after they were chosen.
                let read = |(b, m): &(Button, library::Macro)| {
                    library::read_macro(&m.path).ok_or_else(|| {
                        let button = model::button_short(*b);
                        format!("Choose again for {button}: \"{}\" is not on this computer any more.", m.name)
                    })
                };
                let files = added.iter().map(read).collect::<Result<Vec<_>, _>>()?;
                let names: Vec<&str> = added.iter().map(|(_, m)| m.name.as_str()).collect();
                let places = model::places(&m, &names).ok_or(macro_editor::FULL)?;
                let mut cmds = vec![commands::settings_set(CURRENT_SLOT, &model::buttons_patch(&outs, &m))];
                cmds.extend(added.iter().zip(files).zip(places).map(|(((b, m), file), i)| {
                    commands::macro_upload(&MacroUpload {
                        slot: ctl.slot() as u8,
                        index: i as u8,
                        name: m.name.clone(),
                        trigger: model::own_code(*b),
                        file,
                    })
                }));
                Ok(cmds)
            },
        );
    }
    bin.upcast()
}

// ---------------------------------------------------------------------------------------------
// Sticks and triggers

fn sticks(ctl: &Rc<Ctl>) -> gtk::Widget {
    let page = EditPage::new(ctl, "sticks");

    let factory = model::default_slot(0);
    let (fs, ft) = (factory.sticks, factory.triggers);
    let mk = |title: &str, max: f64, show: fn(f64) -> String, (start, end): (u8, u8)| {
        (
            ScaleRow::new(&page, "Dead zone", "", 0.0, max, show, start),
            ScaleRow::new(&page, "Outer limit", "", 0.0, max, show, end),
            title.to_owned(),
        )
    };
    let (ls_s, ls_e, _) = mk("Left stick", 128.0, pct_stick, (fs.left_start, fs.left_end));
    let (rs_s, rs_e, _) = mk("Right stick", 128.0, pct_stick, (fs.right_start, fs.right_end));
    let (lt_s, lt_e, _) = mk("Left trigger", 255.0, pct_trigger, (ft.lt_start, ft.lt_end));
    let (rt_s, rt_e, _) = mk("Right trigger", 255.0, pct_trigger, (ft.rt_start, ft.rt_end));
    // Every switch here is a feature bit; none is set at the factory.
    let inv = |t: &str, s: &str| {
        let r = switch_row(t, s);
        track_switch(&r, false);
        let p = page.clone();
        r.connect_active_notify(move |_| p.mark());
        r
    };
    let (lx, ly) = (inv("Invert horizontal", ""), inv("Invert vertical", ""));
    let (rx, ry) = (inv("Invert horizontal", ""), inv("Invert vertical", ""));
    let swap_sticks = inv("Swap left and right stick", "");
    let swap_dpad = inv(
        "Swap left stick and D-pad",
        "The left stick presses the D-pad directions and the D-pad moves the left stick. Functions and macros of the \
         D-pad do not work then. Not together with swapped sticks or an inverted left stick.",
    );
    let swap_trig = inv("Swap LT and RT", "");
    // As in the vendor app: what is switched on switches off what it does not go together with.
    let apart: [(&adw::SwitchRow, &[&adw::SwitchRow]); 4] = [
        (&swap_dpad, &[&lx, &ly, &swap_sticks]),
        (&lx, &[&swap_dpad]),
        (&ly, &[&swap_dpad]),
        (&swap_sticks, &[&swap_dpad]),
    ];
    for (r, others) in apart {
        let (p, others) = (page.clone(), others.iter().map(|o| o.downgrade()).collect::<Vec<_>>());
        r.connect_active_notify(move |r| {
            // Not while a profile is shown: one that has both, from another program, stays as it is.
            if r.is_active() && !p.loading() {
                others.iter().filter_map(|o| o.upgrade()).for_each(|o| o.set_active(false));
            }
        });
    }

    // Three columns fit beside each other only with narrower sliders.
    for r in [&ls_s, &ls_e, &rs_s, &rs_e, &lt_s, &lt_e, &rt_s, &rt_e] {
        r.scale.set_width_request(80);
        r.label.set_width_chars(4);
    }
    for (d, l) in [(&ls_s, &ls_e), (&rs_s, &rs_e), (&lt_s, &lt_e), (&rt_s, &rt_e)] {
        link_range(&d.scale, &l.scale);
    }
    let live = crate::live::Live::new(ctl);
    // What the two sliders mean is said once per group, so the rows stay one line high.
    let ranges = "Dead zone: ignored movement. Outer limit: full deflection.";
    let gl = group("Left stick", ranges);
    gl.add(&live.stick(&ls_s.scale, &ls_e.scale, false));
    for r in [&ls_s.row, &ls_e.row] {
        gl.add(r);
    }
    gl.add(&lx);
    gl.add(&ly);
    let gr = group("Right stick", ranges);
    gr.add(&live.stick(&rs_s.scale, &rs_e.scale, true));
    for r in [&rs_s.row, &rs_e.row] {
        gr.add(r);
    }
    gr.add(&rx);
    gr.add(&ry);
    let gs = group("Sticks", "");
    gs.add(&swap_sticks);
    gs.add(&swap_dpad);
    // The live bars and the swap on top, then one group per trigger with the same two rows as a stick.
    let gb =
        group("Triggers", "If a trigger does not reach 100% when fully pressed, calibrate it on the Maintenance page.");
    gb.add(&live.triggers([&lt_s.scale, &lt_e.scale, &rt_s.scale, &rt_e.scale]));
    gb.add(&swap_trig);
    let glt = group("Left trigger (LT)", ranges);
    let grt = group("Right trigger (RT)", ranges);
    for (g, rows) in [(&glt, [&lt_s.row, &lt_e.row]), (&grt, [&rt_s.row, &rt_e.row])] {
        for r in rows {
            g.add(r);
        }
    }
    let gt = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
    for g in [&gb, &glt, &grt] {
        gt.append(g);
    }
    let [gl, gr, gs, gt] = [gl.upcast::<gtk::Widget>(), gr.upcast(), gs.upcast(), gt.upcast()];
    // Wide: Left stick | Right stick | Triggers, the stick swap under both sticks. Medium: the
    // sticks side by side, triggers below. Narrow: one column. The live views replace the picture.
    let grid = gtk::Grid::builder().column_spacing(18).row_spacing(18).column_homogeneous(true).build();
    for (g, col, row, span, rows) in [(&gl, 0, 0, 1, 1), (&gr, 1, 0, 1, 1), (&gs, 0, 1, 2, 1), (&gt, 2, 0, 1, 2)] {
        g.set_valign(gtk::Align::Start);
        grid.attach(g, col, row, span, rows);
    }
    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
    col.append(&live.caption());
    col.append(&grid);
    let clamp = adw::Clamp::builder()
        .maximum_size(1400)
        .tightening_threshold(1400)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .child(&col)
        .build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    let bin = adw::BreakpointBin::new();
    bin.set_width_request(300);
    bin.set_height_request(300);
    let lm = grid.layout_manager().expect("grid layout");
    let place = |bp: &adw::Breakpoint, at: [(&gtk::Widget, i32, i32, i32); 4]| {
        for (g, col, row, span) in at {
            let c = lm.layout_child(g);
            bp.add_setter(&c, "column", Some(&col.to_value()));
            bp.add_setter(&c, "row", Some(&row.to_value()));
            bp.add_setter(&c, "column-span", Some(&span.to_value()));
            bp.add_setter(&c, "row-span", Some(&1.to_value()));
        }
    };
    // Widths of this page itself; the sidebar takes up to 210 sp beside it, so three columns from
    // windows of about 1100 sp, one column below about 800 sp.
    let medium = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        880.0,
        adw::LengthUnit::Sp,
    ));
    place(&medium, [(&gl, 0, 0, 1), (&gr, 1, 0, 1), (&gs, 0, 1, 2), (&gt, 0, 2, 2)]);
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        600.0,
        adw::LengthUnit::Sp,
    ));
    place(&narrow, [(&gl, 0, 0, 1), (&gr, 0, 1, 1), (&gs, 0, 2, 1), (&gt, 0, 3, 1)]);
    bin.add_breakpoint(medium);
    bin.add_breakpoint(narrow);
    bin.set_child(Some(&scroll));
    let w =
        Rc::new((ls_s, ls_e, rs_s, rs_e, lt_s, lt_e, rt_s, rt_e, lx, ly, rx, ry, swap_sticks, swap_trig, swap_dpad));
    let w1 = w.clone();
    let w2 = w;
    page.set_hooks(
        move |ctl| {
            let Some(p) = ctl.profile.borrow().clone() else { return };
            let s = &p.sticks;
            let t = &p.triggers;
            w1.0.set(f64::from(s.left_start));
            w1.1.set(f64::from(s.left_end));
            w1.2.set(f64::from(s.right_start));
            w1.3.set(f64::from(s.right_end));
            w1.4.set(f64::from(t.lt_start));
            w1.5.set(f64::from(t.lt_end));
            w1.6.set(f64::from(t.rt_start));
            w1.7.set(f64::from(t.rt_end));
            let f = &p.special;
            w1.8.set_active(f.has(feature::INVERT_LEFT_X));
            w1.9.set_active(f.has(feature::INVERT_LEFT_Y));
            w1.10.set_active(f.has(feature::INVERT_RIGHT_X));
            w1.11.set_active(f.has(feature::INVERT_RIGHT_Y));
            w1.12.set_active(f.has(feature::SWAP_STICKS));
            w1.13.set_active(f.has(feature::SWAP_TRIGGERS));
            w1.14.set_active(f.has(feature::STICK_AS_DPAD));
        },
        move |ctl| {
            let w = &w2;
            model::check_ranges("Left stick", w.0.get(), w.1.get())?;
            model::check_ranges("Right stick", w.2.get(), w.3.get())?;
            model::check_ranges("Left trigger", w.4.get(), w.5.get())?;
            model::check_ranges("Right trigger", w.6.get(), w.7.get())?;
            let cur = ctl.profile.borrow().as_ref().map_or(0, |p| p.special.features);
            let features = model::features_with(
                cur,
                &[
                    (feature::INVERT_LEFT_X, w.8.is_active()),
                    (feature::INVERT_LEFT_Y, w.9.is_active()),
                    (feature::INVERT_RIGHT_X, w.10.is_active()),
                    (feature::INVERT_RIGHT_Y, w.11.is_active()),
                    (feature::SWAP_STICKS, w.12.is_active()),
                    (feature::SWAP_TRIGGERS, w.13.is_active()),
                    (feature::STICK_AS_DPAD, w.14.is_active()),
                ],
            );
            // One merge patch: ranges and feature bits go in a single write transaction.
            let mut patch = model::sticks_patch(StickRanges {
                left_start: w.0.get(),
                left_end: w.1.get(),
                right_start: w.2.get(),
                right_end: w.3.get(),
            });
            let obj = patch.as_object_mut().expect("object");
            for extra in [
                model::triggers_patch(StickRanges {
                    left_start: w.4.get(),
                    left_end: w.5.get(),
                    right_start: w.6.get(),
                    right_end: w.7.get(),
                }),
                model::special_patch(features),
            ] {
                obj.extend(extra.as_object().expect("object").clone());
            }
            Ok(vec![commands::settings_set(CURRENT_SLOT, &patch)])
        },
    );
    bin.upcast()
}

// ---------------------------------------------------------------------------------------------
// Vibration

fn vibration(ctl: &Rc<Ctl>) -> gtk::Widget {
    let page = EditPage::new(ctl, "vibration");
    let g = group("Strength", "Per motor, from off to the strongest setting.");
    let factory = model::default_slot(0).rumble;
    let (fl, fr) = (model::factory_level(factory.left), model::factory_level(factory.right));
    let left = ScaleRow::new(&page, "Left motor", "The larger motor: deep rumble.", 0.0, 5.0, level, fl);
    let right = ScaleRow::new(&page, "Right motor", "The smaller motor: fine buzz.", 0.0, 5.0, level, fr);
    for s in [&left, &right] {
        s.scale.set_round_digits(0);
        // Leaves room for the texts in a narrow window.
        s.scale.set_width_request(110);
        s.label.set_width_chars(3);
        for i in 0..=5 {
            s.scale.add_mark(f64::from(i), gtk::PositionType::Bottom, None);
        }
        g.add(&s.row);
    }

    let t = group(
        "Try it",
        if matches!(ctl.target, Target::Slot(_)) {
            "The motors run while you hold a button on the controller or here, at the level of the sliders. Only \
             Apply saves it."
        } else {
            "The motors run while you hold a button on the controller or here, at the level of the sliders. Nothing \
             is saved on the controller; Apply saves to this computer only."
        },
    );
    let (l, r) = (left.clone(), right.clone());
    VibrationTest::build(ctl, &t, [&left.scale, &right.scale], move || [l.get(), r.get()]);
    let (note, try_it, try_text) = (g.clone(), t.clone(), t.description());
    ctl.listeners.borrow_mut().push(Box::new(move |ctl| {
        // A profile on this computer can be open without a controller.
        let connected = ctl.connected.get();
        try_it.set_sensitive(connected);
        try_it.set_description(if connected {
            try_text.as_deref()
        } else {
            Some(if ctl.dinput.get() {
                "The vibration cannot be tried in D-input mode."
            } else {
                "Connect a controller to try the vibration."
            })
        });
        let android = ctl
            .known
            .list
            .borrow()
            .as_ref()
            .is_some_and(|l| l.gamepad_mode == eightbitdo_proto::profile::GamepadMode::Android);
        note.set_description(Some(if android {
            "With the controller's switch on Bluetooth it does not vibrate; these values apply when you switch back."
        } else {
            "Per motor, from off to the strongest setting."
        }));
    }));

    let (l1, r1, l2, r2) = (left.clone(), right.clone(), left, right);
    page.set_hooks(
        move |ctl| {
            if let Some(p) = ctl.profile.borrow().as_ref() {
                l1.set(f64::from(Rumble::value_to_level(p.rumble.left)));
                r1.set(f64::from(Rumble::value_to_level(p.rumble.right)));
            }
        },
        move |_| Ok(vec![commands::settings_set(CURRENT_SLOT, &model::rumble_patch(l2.get(), r2.get()))]),
    );
    columns(&[g.upcast_ref()], &[t.upcast_ref()])
}

// ---------------------------------------------------------------------------------------------
// Lighting

/// Two colour wheels side by side on one card (effect colour and background), each with a caption
/// and the orange factory mark, so both sit at the same height. One below the other where the page is too
/// narrow for both.
fn wheel_pair(
    page: &Rc<EditPage>,
    title: &str,
    description: &str,
    names: [&str; 2],
    factory: [(u8, u8, u8); 2],
    adj: &gtk::Adjustment,
    factory_v: u8,
) -> (adw::PreferencesGroup, [Rc<crate::wheel::ColourPick>; 2]) {
    let g = group(title, description);
    let outer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["card"]).build();
    let card = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(2)
        .build();
    outer.append(&card);
    outer.append(&bright_bar(adj, factory_v));
    let picks = [0, 1].map(|k| {
        let p = page.clone();
        let pick = crate::wheel::ColourPick::new(names[k], move || p.follows_drag());
        let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).margin_top(8).build();
        let head = gtk::CenterBox::new();
        head.set_center_widget(Some(&gtk::Label::builder().label(names[k]).css_classes(["heading"]).build()));
        let mark =
            FactoryMark { button: flat_button("media-record-symbolic", "Reset to factory setting"), reserve: true };
        mark.button.add_css_class("changed-dot");
        mark.show(false);
        head.set_end_widget(Some(&mark.button));
        col.append(&head);
        col.append(&pick.panel);
        card.insert(&gtk::FlowBoxChild::builder().child(&col).focusable(false).build(), -1);
        // The wheel holds full-brightness colours, so the factory colour depends on the slider.
        let (f, a) = (factory[k], adj.clone());
        let on_wheel = move || model::factory_on_wheel(f, a.value().round() as u8, factory_v);
        let (pk, w) = (pick.clone(), on_wheel.clone());
        mark.button.connect_clicked(move |_| pk.set(w(), true));
        let a = adj.clone();
        let show = Rc::new(move |c| mark.show(model::wheel_differs(c, on_wheel(), a.value().round() as u8)));
        let (pk, s) = (pick.clone(), show.clone());
        adj.connect_value_changed(move |_| s(pk.rgb()));
        let p = page.clone();
        pick.connect_set(move |c, user| {
            show(c);
            if user {
                p.mark();
            }
        });
        pick
    });
    g.add(&outer);
    (g, picks)
}

/// The brightness slider shown under each set of colour wheels; all share `adj`, so they move
/// together and the page writes the value once.
fn bright_bar(adj: &gtk::Adjustment, factory: u8) -> gtk::Widget {
    let bar = gtk::Box::builder().spacing(12).margin_start(12).margin_end(6).margin_bottom(8).build();
    bar.append(&gtk::Label::builder().label("Brightness").css_classes(["heading"]).build());
    let scale = gtk::Scale::new(gtk::Orientation::Horizontal, Some(adj));
    scale.set_hexpand(true);
    scale.set_draw_value(false);
    scale.update_property(&[gtk::accessible::Property::Label("Brightness of all colors of this profile")]);
    bar.append(&scale);
    let pct = gtk::Label::builder().width_chars(5).xalign(1.0).css_classes(["numeric"]).build();
    bar.append(&pct);
    let mark = FactoryMark { button: flat_button("media-record-symbolic", "Reset to factory setting"), reserve: true };
    mark.button.add_css_class("changed-dot");
    bar.append(&mark.button);
    let a = adj.clone();
    mark.button.connect_clicked(move |_| a.set_value(f64::from(factory)));
    let update = move |a: &gtk::Adjustment| {
        pct.set_text(&pct255(a.value()));
        mark.show(model::scale_differs(a.value(), factory));
    };
    update(adj);
    adj.connect_value_changed(update);
    bar.upcast()
}

/// What the text under the picture says: what the lights of the controller show, with `list` as the choice.
fn lights_caption(ctl: &Ctl, list: &EffectList) -> String {
    let led = *ctl.led.borrow();
    let (now, dark) = {
        let known = ctl.known.extras.borrow();
        (known.on_controller(led), led.is_some_and(|led| known.are_dark(led)))
    };
    match (&ctl.target, ctl.known.active()) {
        (Target::File(_), _) => "Preview only. The lights on the controller do not change.".to_owned(),
        _ if list.chosen() != now => format!("The controller does not show \u{201c}{}\u{201d} yet.", list.name()),
        _ if dark => "The lights are dark: the controller is set to a ring light that it cannot show.".to_owned(),
        _ if led.is_some_and(rings::is_ours) => {
            "The controller shows the ring light, not the colors of a profile.".to_owned()
        }
        _ if matches!(led, Some(LedEffect::Other(_))) => {
            "The controller has an effect that this app does not know.".to_owned()
        }
        (_, active) if active == Some(ctl.slot()) => "The controller shows your changes too.".to_owned(),
        (_, active) => {
            let names = slot_names(ctl);
            let other = active.map_or("the factory default", |i| names[i].as_str());
            format!("Preview of {}. The controller shows the lights of {other}.", ctl.name())
        }
    }
}

fn lighting(ctl: &Rc<Ctl>) -> gtk::Widget {
    let page = EditPage::new(ctl, "lighting");
    page.set_instant();
    let factory = model::Lighting::of(&model::default_slot(0));

    // The effect is a setting of the controller; a profile on this computer has none to change, but
    // it holds the colors of every effect.
    let is_file = matches!(ctl.target, Target::File(_));
    let (g, title) = if is_file {
        (group("", ""), "Effect to preview")
    } else {
        (group("Whole controller", ""), "Lighting effect for all profiles")
    };
    let list = EffectList::new(title);
    g.add(&list.row);
    let (picture, art) = art_card(ctl);
    picture.set_orientation(gtk::Orientation::Vertical);
    picture.remove(&art.area);
    let (art, lights) = RingLights::over(&art);
    picture.append(&art);
    // Under the picture, and under the two rings of the effect Custom, which take its place.
    let captions = [(); 2].map(|()| {
        gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["dim-label", "caption"])
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(12)
            .build()
    });
    picture.append(&captions[0]);
    // Settings of the controller too, but not of 8BitDo's firmware.
    let extra = (!is_file).then(|| Section::new(ctl, &page, &list));
    if let Some(extra) = &extra {
        g.add(extra.newer_rings());
    }
    let (g2, captions2, list2) = (g.clone(), captions.clone(), list.clone());
    ctl.listeners.borrow_mut().push(Box::new(move |ctl| {
        if !is_file {
            g2.set_description(Some(&glib::markup_escape_text(&format!("Not part of {}.", ctl.name()))));
        }
        captions2.iter().for_each(|c| c.set_text(&lights_caption(ctl, &list2)));
    }));
    let bright = ScaleRow::new(
        &page,
        "Brightness",
        "All colors of this profile together.",
        1.0,
        255.0,
        pct255,
        factory.brightness(),
    );
    // The row itself is not shown: its slider holds the value for the bars under the wheels.
    let adj = bright.scale.adjustment();

    let speed = ScaleRow::new(&page, "Speed", "How fast the ring turns.", 1.0, 15.0, plain_num, factory.speed);
    let speed_g = adw::PreferencesGroup::new();
    speed_g.add(&speed.row);
    let (dyn_g, [dyn_btn, dyn_bg_btn]) = wheel_pair(
        &page,
        "Colors",
        "The tracing color lights up where you press or move; the background shows the rest of the time.",
        ["Tracing", "Background"],
        [factory.dynamic.0, factory.dynamic.1],
        &adj,
        factory.brightness(),
    );
    let (hot_g, [hot_btn, hot_bg_btn]) = wheel_pair(
        &page,
        "Colors",
        "The ring color circles the stick over the background.",
        ["Ring", "Background"],
        [factory.hotwheel.0, factory.hotwheel.1],
        &adj,
        factory.brightness(),
    );

    // Custom: the two rings, a colour for the selected lights, sync and copy.
    let rings = crate::leds::Rings::new();
    let rings_box =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).css_classes(["card"]).build();
    rings.area.set_margin_top(12);
    rings_box.append(&rings.area);
    let ring_labels = gtk::Box::builder().homogeneous(true).margin_bottom(12).build();
    ring_labels.append(&gtk::Label::builder().label("Left stick").css_classes(["caption", "dim-label"]).build());
    ring_labels.append(&gtk::Label::builder().label("Right stick").css_classes(["caption", "dim-label"]).build());
    rings_box.append(&ring_labels);
    rings_box.append(&captions[1]);
    let custom = group("Lights", "Click a light to select it; Ctrl+click adds more.");
    custom.add(&rings_box);
    // As high as the higher one: the list of the effects below it must not move away under the pointer.
    let lights_view = gtk::Stack::new();
    lights_view.add_child(&picture);
    lights_view.add_child(&custom);
    let sel_g = group("Color of the selected lights", "Select one or more lights first.");
    let p = page.clone();
    let sel_btn = crate::wheel::ColourPick::new("Color of the selected lights", move || p.follows_drag());
    sel_btn.panel.add_css_class("card");
    sel_btn.panel.append(&bright_bar(&adj, factory.brightness()));
    sel_g.add(&sel_btn.panel);
    let sel_row = plain_row("Selection", "");
    let all = gtk::Button::builder().label("Select all").valign(gtk::Align::Center).build();
    sel_row.add_suffix(&all);
    let sync = switch_row("Sync left and right", "A light colors the same place on the other ring too.");
    let copy_row = plain_row("Copy one ring to the other", "");
    let l2r = gtk::Button::builder().label("Left → right").valign(gtk::Align::Center).build();
    let r2l = gtk::Button::builder().label("Right → left").valign(gtk::Align::Center).build();
    copy_row.add_suffix(&l2r);
    copy_row.add_suffix(&r2l);
    let tools = adw::PreferencesGroup::new();
    tools.add(&sel_row);
    tools.add(&sync);
    tools.add(&copy_row);
    {
        let (r, b, sg) = (rings.clone(), sel_btn.clone(), sel_g.clone());
        let update = move || {
            let any = r.any_selected();
            b.set_pickable(any);
            b.set_blank(!any || r.is_mixed());
            sg.set_description(Some(if any {
                "Click or drag in the wheel."
            } else {
                "Select one or more lights first."
            }));
            if let Some(c) = r.selected_colour() {
                b.set(c, false);
            }
        };
        update();
        rings.connect_selected(update);
    }
    {
        let (r, p) = (rings.clone(), page.clone());
        sel_btn.connect_set(move |c, user| {
            if user && r.paint(c) {
                p.mark();
            }
        });
    }
    {
        let r = rings.clone();
        all.connect_clicked(move |_| r.select_all());
        let r = rings.clone();
        sync.connect_active_notify(move |s| r.sync.set(s.is_active()));
        let (r, p) = (rings.clone(), page.clone());
        l2r.connect_clicked(move |_| {
            if r.copy_ring(true) {
                p.mark();
            }
        });
        let (r, p) = (rings.clone(), page.clone());
        r2l.connect_clicked(move |_| {
            if r.copy_ring(false) {
                p.mark();
            }
        });
    }

    {
        let (page, c) = (page.clone(), Rc::downgrade(ctl));
        let (dr, hr, sr, pic) = (dyn_g.clone(), hot_g.clone(), speed_g.clone(), picture);
        let (sg, cu, tl, view) = (sel_g.clone(), custom, tools.clone(), lights_view.clone());
        let update = move |list: &EffectList| {
            let is = |x: LedEffect| list.chosen() == Choice::Led(x);
            dr.set_visible(is(LedEffect::Dynamic));
            hr.set_visible(is(LedEffect::Hotwheel));
            sr.set_visible(is(LedEffect::Hotwheel));
            sg.set_visible(is(LedEffect::Custom));
            tl.set_visible(is(LedEffect::Custom));
            // Its own two rings show the lights already.
            if is(LedEffect::Custom) {
                view.set_visible_child(&cu);
            } else {
                view.set_visible_child(&pic);
            }
            if let Some(c) = c.upgrade() {
                captions.iter().for_each(|l| l.set_text(&lights_caption(&c, list)));
            }
        };
        update(&list);
        let c = Rc::downgrade(ctl);
        list.connect_changed(move |list, by_user| {
            update(list);
            let Some(led) = list.chosen().vendor().filter(|_| by_user) else { return };
            if let Some(c) = c.upgrade().filter(|_| is_file) {
                *c.led.borrow_mut() = Some(led);
            } else {
                page.mark();
            }
        });
    }
    {
        let (list2, dy, hot, a, sp) = (
            list.clone(),
            [dyn_btn.clone(), dyn_bg_btn.clone()],
            [hot_btn.clone(), hot_bg_btn.clone()],
            adj.clone(),
            speed.clone(),
        );
        let show: Rc<dyn Fn()> = Rc::new(move || {
            let shown = match list2.chosen() {
                Choice::Led(LedEffect::Dynamic) => Some((&dy, None)),
                Choice::Led(LedEffect::Hotwheel) => Some((&hot, Some(sp.get()))),
                _ => None,
            };
            let brightness = a.value() / a.upper();
            lights.set(shown.map(|([m, b], speed)| StickLights {
                moving: m.rgb(),
                background: b.rgb(),
                brightness,
                speed,
            }));
        });
        for b in [&dyn_btn, &dyn_bg_btn, &hot_btn, &hot_bg_btn] {
            let s = show.clone();
            b.connect_set(move |_, _| s());
        }
        let s = show.clone();
        adj.connect_value_changed(move |_| s());
        let s = show.clone();
        speed.scale.connect_value_changed(move |_| s());
        list.connect_changed(move |_, _| show());
    }

    let (list1, extra1) = (list.clone(), extra.clone());
    let (db1, dbb1, hb1, hbb1, sp1, rg1) =
        (dyn_btn.clone(), dyn_bg_btn.clone(), hot_btn.clone(), hot_bg_btn.clone(), speed.clone(), rings.clone());
    let (db2, dbb2, hb2, hbb2, sp2, rg2) =
        (dyn_btn.clone(), dyn_bg_btn.clone(), hot_btn.clone(), hot_bg_btn.clone(), speed, rings);
    let picks = [&dyn_btn, &dyn_bg_btn, &hot_btn, &hot_bg_btn, &sel_btn].map(Clone::clone);
    let (br1, br2) = (bright.clone(), bright.clone());
    // The colours as the wheels have them: the brightness is still to come.
    let wheels = Rc::new(move || model::Lighting {
        dynamic: (db2.rgb(), dbb2.rgb()),
        hotwheel: (hb2.rgb(), hbb2.rgb()),
        speed: sp2.get(),
        single: rg2.colours(),
    });
    let show = Rc::new(move |l: model::Lighting, v: u8| {
        br1.set(f64::from(v));
        db1.set(l.dynamic.0, false);
        dbb1.set(l.dynamic.1, false);
        hb1.set(l.hotwheel.0, false);
        hbb1.set(l.hotwheel.1, false);
        sp1.set(f64::from(l.speed));
        rg1.set_colours(l.single);
    });
    for pick in picks {
        let (br, wheels, show, b) = (bright.clone(), wheels.clone(), show.clone(), bright.clone());
        pick.connect_light(
            move |c| model::dimmed(c, b.get().max(1)),
            move |pick, c| {
                let mut v = br.get().max(1);
                if let Some((l, up)) = wheels().room_for(v, c) {
                    show(l, up);
                    v = up;
                }
                pick.set(model::typed_on_wheel(c, v), true);
            },
        );
        adj.connect_value_changed(move |_| pick.light_changed());
    }
    // What the page would write.
    let current = Rc::new(move || wheels().scaled(br2.get().max(1), 255));
    let (current1, filled) = (current.clone(), Cell::new(false));
    page.set_hooks(
        move |ctl| {
            if let Some(extra) = &extra1 {
                extra.fill_list(ctl);
            } else if let Some(led) = *ctl.led.borrow() {
                list1.show(None, &Extras::default(), Choice::Led(led));
            }
            if let Some(p) = ctl.profile.borrow().as_ref() {
                // The colour buttons show full-brightness colours, the slider the brightness.
                let dim = model::Lighting::of(p);
                // The page's own write coming back: the wheels know the colours better than the
                // controller, which has only their dimmed, rounded values.
                if filled.replace(true) && current1() == dim {
                    return;
                }
                let v = model::brightness_shown(&dim);
                show(dim.scaled(255, v), v);
            }
        },
        move |ctl| {
            // `None`: it stays as it is. The effects of the ring light have a button of their own.
            let eff = list.chosen().vendor();
            let l = current();
            let patch = match ctl.profile.borrow().as_ref() {
                Some(p) => model::lighting_change(p, &l),
                None => Some(model::lighting_patch(&l)),
            };
            let mut cmds: Vec<_> = patch.iter().map(|p| commands::settings_set(CURRENT_SLOT, p)).collect();
            if let Some(eff) = eff.filter(|e| *e != ctl.led.borrow().unwrap_or(LedEffect::Off)) {
                cmds.push(commands::led_set(eff));
            }
            Ok(cmds)
        },
    );
    let left: Vec<&gtk::Widget> = vec![lights_view.upcast_ref(), g.upcast_ref()];
    let mut right: Vec<&gtk::Widget> =
        vec![dyn_g.upcast_ref(), hot_g.upcast_ref(), speed_g.upcast_ref(), sel_g.upcast_ref(), tools.upcast_ref()];
    let mut last = None;
    if let Some(extra) = &extra {
        let [ring_light, home_led] = extra.groups();
        right.push(ring_light.upcast_ref());
        // Like the effect it counts for the whole controller. In a narrow window the settings of the effect go before it.
        last = Some(home_led.upcast_ref());
    }
    let page = columns_of(1100, &left, &right, last);
    if let Some(extra) = extra {
        page.connect_map(move |_| extra.opened());
    }
    page
}

// ---------------------------------------------------------------------------------------------
// Motion

const OFF: &str = "Off";
const NO_BUTTON: &str = "No button";

/// A list of the Motion page. A stored value that is not offered is one more entry, so that it is shown
/// as it is and stays.
struct MotionCombo<T> {
    row: adw::ComboRow,
    offered: Vec<(T, String)>,
    shown: RefCell<Vec<T>>,
    /// Switching motion control on has chosen this instead of "Off" or no button. Switching it off
    /// again takes that back.
    instead_of: Cell<Option<(T, T)>>,
}

impl<T: PartialEq + Copy + 'static> MotionCombo<T> {
    fn new(title: &str, subtitle: &str, offered: Vec<(T, String)>) -> MotionCombo<T> {
        let row = combo_row(title, subtitle, &offered.iter().map(|c| c.1.as_str()).collect::<Vec<_>>());
        MotionCombo { row, offered, shown: RefCell::default(), instead_of: Cell::new(None) }
    }

    fn show(&self, v: T, label: String) {
        let mut all = self.offered.clone();
        if !all.iter().any(|c| c.0 == v) {
            all.push((v, label));
        }
        *self.shown.borrow_mut() = all.iter().map(|c| c.0).collect();
        let names: Vec<&str> = all.iter().map(|c| c.1.as_str()).collect();
        self.row.set_model(Some(&gtk::StringList::new(&names)));
        self.row.set_selected(all.iter().position(|c| c.0 == v).unwrap_or(0) as u32);
        self.instead_of.set(None);
    }

    fn value(&self) -> Option<T> {
        self.shown.borrow().get(self.row.selected() as usize).copied()
    }

    /// The switch was used. `none` is no choice for motion control that is switched on, unless it is
    /// `stored` that way.
    fn switched(&self, on: bool, stored: bool, none: T, label: &str) {
        let v = self.value();
        if on && !stored && v == Some(none) {
            self.show(self.offered[0].0, String::new());
            self.instead_of.set(Some((self.offered[0].0, none)));
        } else if let Some((_, old)) = self.instead_of.get().filter(|i| !on && v == Some(i.0)) {
            self.show(old, label.to_owned());
        }
    }
}

fn motion(ctl: &Rc<Ctl>) -> gtk::Widget {
    let page = EditPage::new(ctl, "motion");
    // The picture marks the stick that follows the tilt, and shows how it moves.
    let (card, art) = art_card(ctl);
    // The controller never uses a profile that is only on this computer.
    if matches!(ctl.target, Target::Slot(_)) {
        let live = crate::live::Live::new(ctl);
        live.picture(&art, |_| {}); // both sticks are in this view
        let caption = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(12)
            .build();
        live.motion_caption(&caption);
        card.set_orientation(gtk::Orientation::Vertical);
        card.append(&caption);
    }

    let g = group("Motion control", "Each profile has its own motion settings.");
    let on = switch_row("Use motion control", "Steer a stick by tilting the controller.");
    let offered = model::TARGET_CHOICES.iter().map(|(t, n)| (*t, (*n).to_owned())).collect();
    let target = Rc::new(MotionCombo::new("Steers", "The stick that follows the tilt.", offered));
    let method = combo_row(
        "Activation mode",
        "Hold the button or press it to toggle.",
        &model::METHOD_CHOICES.iter().map(|(_, n)| *n).collect::<Vec<_>>(),
    );
    let offered = model::TRIGGER_CHOICES.iter().map(|o| (*o, model::output_label(*o))).collect();
    let button = Rc::new(MotionCombo::new("Activation button", "", offered));
    let factory = model::default_slot(0).motion;
    let sens =
        ScaleRow::new(&page, "Sensitivity", "From 1 (least) to 10 (most).", 1.0, 10.0, plain_num, factory.sensitivity);
    let dead =
        ScaleRow::new(&page, "Dead zone", "Ignores small tilts. 0 to 100.", 0.0, 100.0, plain_num, factory.dead_zone);
    // "Steers" and the activation button are covered by the switch, their factory values (off and none)
    // are no choices: both stay unmarked.
    track_switch(&on, factory.enabled());
    track_combo(&method, model::METHOD_CHOICES.iter().position(|c| c.0 == factory.method).unwrap_or(0) as u32);
    g.add(&on);
    let combos: [&adw::ActionRow; 3] = [target.row.upcast_ref(), method.upcast_ref(), button.row.upcast_ref()];
    for r in combos.into_iter().chain([&sens.row, &dead.row]) {
        g.add(r);
        on.bind_property("active", r, "sensitive").sync_create().build();
    }

    let mark = |page: &Rc<EditPage>| {
        let p = page.clone();
        move || p.mark()
    };
    {
        let (p, t, b, c) = (page.clone(), target.clone(), button.clone(), Rc::downgrade(ctl));
        on.connect_active_notify(move |on| {
            if p.loading() {
                return;
            }
            let ctl = c.upgrade();
            let stored = ctl.is_some_and(|c| c.profile.borrow().as_ref().is_some_and(|p| p.motion.enabled()));
            t.switched(on.is_active(), stored, MotionTarget::Off, OFF);
            b.switched(on.is_active(), stored, Output::Disabled, NO_BUTTON);
            p.mark();
        });
        let m = mark(&page);
        method.connect_selected_notify(move |_| m());
        let m = mark(&page);
        button.row.connect_selected_notify(move |_| m());
        let (m, art, t) = (mark(&page), art, Rc::downgrade(&target));
        target.row.connect_selected_notify(move |_| {
            let sticks: &[Button] = match t.upgrade().and_then(|t| t.value()) {
                Some(MotionTarget::RightStick) => &[Button::R3],
                Some(MotionTarget::LeftStick) => &[Button::L3],
                _ => &[],
            };
            art.set_highlight(sticks);
            m();
        });
    }

    let w = Rc::new((on, target, method, button, sens, dead));
    let w1 = w.clone();
    let w2 = w;
    page.set_hooks(
        move |ctl| {
            let Some(p) = ctl.profile.borrow().clone() else { return };
            let m = &p.motion;
            w1.0.set_active(m.enabled());
            let label = if m.target == MotionTarget::Off { OFF.to_owned() } else { "Unknown".to_owned() };
            w1.1.show(m.target, label);
            w1.1.row.notify("selected");
            set_combo_by_value(&w1.2, model::METHOD_CHOICES, m.method);
            let none = m.button == Output::Disabled;
            w1.3.show(m.button, if none { NO_BUTTON.to_owned() } else { model::output_label(m.button) });
            w1.4.set(f64::from(m.sensitivity.clamp(1, 10)));
            w1.5.set(f64::from(m.dead_zone.min(100)));
        },
        move |_| {
            let w = &w2;
            let method = model::METHOD_CHOICES.get(w.2.selected() as usize).map_or(MotionMethod::None, |c| c.0);
            Ok(vec![commands::settings_set(
                CURRENT_SLOT,
                &model::motion_patch(MotionSettings {
                    on: w.0.is_active(),
                    target: w.1.value().unwrap_or(MotionTarget::Off),
                    method,
                    button: w.3.value().unwrap_or(Output::Disabled),
                    sensitivity: w.4.get(),
                    dead_zone: w.5.get(),
                }),
            )])
        },
    );
    columns(&[g.upcast_ref()], &[card.upcast_ref()])
}

// ---------------------------------------------------------------------------------------------
// Maintenance: calibration, backup and reset

fn maintenance(ctl: &Rc<Ctl>) -> gtk::Widget {
    let g = group(
        "Calibration",
        "Fixes drifting sticks or triggers that do not reach 100%. Replaces the factory calibration.",
    );
    let g2 = group("Reset", "Clears all profiles, macros, motion and lighting. Stick calibration is kept.");
    let cal = plain_row("Calibrate sticks and triggers", "");
    let cal_btn = gtk::Button::builder().label("Calibrate\u{2026}").valign(gtk::Align::Center).build();
    cal.add_suffix(&cal_btn);
    cal.set_activatable_widget(Some(&cal_btn));
    let reset = plain_row("Reset to defaults", "");
    let reset_btn = gtk::Button::builder()
        .label("Reset\u{2026}")
        .valign(gtk::Align::Center)
        .css_classes(["destructive-action"])
        .build();
    reset.add_suffix(&reset_btn);
    reset.set_activatable_widget(Some(&reset_btn));
    g.add(&cal);
    g2.add(&reset);
    let c = Rc::downgrade(ctl);
    cal_btn.connect_clicked(move |_| {
        if let Some(c) = c.upgrade() {
            crate::calibrate::open(&c);
        }
    });
    let c = Rc::downgrade(ctl);
    reset_btn.connect_clicked(move |_| {
        if let Some(c) = c.upgrade() {
            reset_dialog(&c);
        }
    });
    let (switch_off, opened) = switch_off::section(ctl);
    let page =
        columns(&[g.upcast_ref(), switch_off.upcast_ref()], &[backup::section(ctl).upcast_ref(), g2.upcast_ref()]);
    page.connect_map(move |_| opened());
    ctl.needs_read.borrow_mut().push(page.clone());
    page
}

fn reset_dialog(ctl: &Rc<Ctl>) {
    let keep = KeepCopy::new(ctl, None);
    confirm_keep(
        ctl,
        keep,
        "Reset to defaults?",
        &format!(
            "Reset all profiles, macros, motion and lighting? Stick calibration is not changed. {NO_UNDO} The lighting effect belongs to the controller and is not in a copy."
        ),
        "Reset",
        |c| {
            c.run("Resetting the controller", vec![commands::reset()], true, |ctl, res| match res.into_iter().next() {
                Some(Ok(v)) => {
                    let msg = match commands::parse_reset(&v) {
                        Ok(r) if r.verified => {
                            format!(
                                "Controller reset: {} profiles cleared, {} macros erased.",
                                r.slots_cleared, r.macros_erased
                            )
                        }
                        Ok(_) => "Controller reset, but reading it back did not confirm every value.".to_owned(),
                        Err(_) => "Controller reset.".to_owned(),
                    };
                    ctl.toast(&msg);
                    ctl.load();
                }
                Some(Err(e)) => ctl.toast_error(&e),
                None => {}
            });
        },
    );
}

// ---------------------------------------------------------------------------------------------
// Profiles

/// With the switch of the controller at BT the macros are out of reach (#92).
pub const MACROS_NEED_24G: &str =
    "Macros can only be read and saved while the switch on the controller is at 2.4G, also with the cable.";

pub fn confirm_dialog(
    window: &impl IsA<gtk::Window>,
    heading: &str,
    body: &str,
    action: &str,
    destructive: bool,
    on_yes: impl Fn() + 'static,
) -> adw::MessageDialog {
    let d = adw::MessageDialog::new(Some(window), Some(heading), Some(body));
    d.add_response("cancel", "Cancel");
    d.add_response("go", action);
    d.set_response_appearance(
        "go",
        if destructive { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested },
    );
    d.set_default_response(Some("cancel"));
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| {
        if r == "go" {
            on_yes();
        }
    });
    d.present();
    d
}

/// Says what went wrong where a message at the bottom would cut the text off: it has one line. It stays when
/// the controller goes away, see [`is_question`].
pub fn problem_dialog(window: &impl IsA<gtk::Window>, heading: &str, body: &str) {
    let d = adw::MessageDialog::new(Some(window), Some(heading), Some(body));
    d.add_response("close", "Close");
    d.present();
}

/// Whether a dialog asks something: those have a way to say no, a report can only be closed.
pub fn is_question(d: &adw::MessageDialog) -> bool {
    d.close_response() != "close"
}

const NO_UNDO: &str = "Without a copy this cannot be undone.";

/// "Keep a copy on this computer" in a question after which profiles of the controller are lost (#85).
#[derive(Clone)]
struct KeepCopy {
    row: adw::SwitchRow,
    list: gtk::ListBox,
    /// The slot that is lost, or all.
    slot: Option<usize>,
    /// What it held when the question was asked.
    asked: Option<Result<Option<Slot>, String>>,
    /// The next question starts with the choice of this one.
    remember: bool,
}

impl KeepCopy {
    /// For a slot that gets another profile: the question is about two of them.
    fn replaced(ctl: &Ctl, slot: usize) -> KeepCopy {
        let keep = KeepCopy::new(ctl, Some(slot));
        keep.row.set_title("Keep the replaced profile on this computer");
        keep
    }

    fn new(ctl: &Ctl, slot: Option<usize>) -> KeepCopy {
        let row = adw::SwitchRow::builder().title("Keep a copy on this computer").active(true).build();
        let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        list.append(&row);
        let mut keep = KeepCopy { row, list, slot, asked: None, remember: false };
        keep.set_slot(ctl, slot);
        keep
    }

    /// For deleting one profile: the switch is as it was the last time. All other questions start with a copy, because
    /// there the loss is easier to miss.
    fn deleted(ctl: &Ctl, slot: usize) -> KeepCopy {
        let keep = KeepCopy { remember: true, ..KeepCopy::new(ctl, Some(slot)) };
        keep.row.set_active(library::copy_on_delete());
        keep
    }

    /// Hidden if there is no profile to lose.
    fn set_slot(&mut self, ctl: &Ctl, slot: Option<usize>) {
        self.slot = slot;
        self.asked = slot.and_then(|n| ctl.known.slot(n));
        let known = ctl.known.list.borrow();
        let lost = known.iter().flat_map(|l| &l.slots).filter(|s| s.valid && slot.is_none_or(|n| n == s.slot));
        let macros: Vec<u32> = lost.map(|s| s.macros).collect();
        self.row.set_visible(!macros.is_empty());
        self.row.set_subtitle(&match (macros.iter().any(|n| *n > 0), ctl.known.macros_allowed()) {
            (false, _) => String::new(),
            (true, true) => "With the macros. Reading them takes a few seconds.".to_owned(),
            (true, false) => format!("Without the macros. {MACROS_NEED_24G}"),
        });
    }

    /// Saves the copies if wanted, then runs `then`; not if one of them could not be saved, or if the slot
    /// does not hold what the question was about any more.
    fn run(&self, ctl: &Rc<Ctl>, then: impl FnOnce(&Rc<Ctl>) + 'static) {
        if self.remember && self.row.get_visible() {
            library::set_copy_on_delete(self.row.is_active());
        }
        let (slot, asked) = (self.slot, self.asked.clone());
        let same = move |ctl: &Ctl| {
            let same = slot.is_none_or(|n| asked.is_some() && ctl.known.slot(n) == asked);
            if !same {
                ctl.toast("This slot has changed meanwhile. Nothing was changed.");
            }
            same
        };
        if !same(ctl) {
            return;
        }
        if !self.row.get_visible() || !self.row.is_active() {
            return then(ctl);
        }
        let macros = ctl.known.macros_allowed();
        read_profiles(ctl, self.slot, move |ctl, read| {
            let kept = read.and_then(|all| {
                // The switch was moved since the question promised them.
                if macros && all.iter().any(|r| r.without_macros) {
                    return Err(MACROS_NEED_24G.to_owned());
                }
                all.iter().try_for_each(|r| library::keep(&library::dir(), &r.slot, &r.steps, &library::today()))?;
                Ok(all.len())
            });
            match kept {
                Ok(n) => {
                    match n {
                        0 => {}
                        1 => ctl.toast("A copy of the profile is on this computer."),
                        _ => ctl.toast("Copies of the profiles are on this computer."),
                    }
                    ctl.notify_listeners();
                    if same(ctl) {
                        then(ctl);
                    }
                }
                Err(m) => problem_dialog(
                    &ctl.window,
                    "Nothing was changed",
                    &format!("The copy could not be saved.\n\nReason: {m}"),
                ),
            }
        });
    }
}

/// Asks before profiles of the controller are lost, and offers to keep a copy.
fn confirm_keep(
    ctl: &Rc<Ctl>,
    keep: KeepCopy,
    heading: &str,
    body: &str,
    action: &str,
    then: impl Fn(&Rc<Ctl>) + Clone + 'static,
) {
    // It may be playing: another profile erases its steps on the way, and erased steps hold every button down.
    // After a deletion it can go on with the next profile that has macros.
    let endless = |n: usize| {
        let held = ctl.known.slot(n).and_then(Result::ok).flatten();
        held.is_some_and(|s| s.macros.any_endless())
    };
    let mut body = body.to_owned();
    if (0..3).any(|n| keep.slot.is_none_or(|slot| slot == n) && endless(n)) {
        body += &format!("\n\n{STOP_ENDLESS}");
    }
    let (c, k) = (ctl.clone(), keep.clone());
    let d = confirm_dialog(&ctl.window, heading, &body, action, true, move || k.run(&c, then.clone()));
    d.set_extra_child(Some(&keep.list));
}

fn report(ctl: &Rc<Ctl>, res: &[Result<Value, RpcError>], ok: &str) -> bool {
    match res.iter().find_map(|r| r.as_ref().err()) {
        Some(e) => {
            ctl.toast_error(e);
            false
        }
        None => {
            if res.iter().flatten().any(commands::unconfirmed) {
                ctl.toast("The controller took the change, but reading it back did not confirm it.");
            } else {
                ctl.toast(ok);
            }
            true
        }
    }
}

struct ProfileRow {
    row: adw::ActionRow,
    check: gtk::Image,
    create: gtk::Button,
    activate: gtk::Button,
    edit: gtk::Button,
    more: gtk::MenuButton,
}

fn check_mark() -> gtk::Image {
    let check = gtk::Image::from_icon_name("object-select-symbolic");
    check.set_tooltip_text(Some("Active on the controller"));
    check.update_property(&[gtk::accessible::Property::Label("Active on the controller")]);
    check
}

/// Opens the profile of a row, like a click on the row itself.
fn edit_button() -> gtk::Button {
    gtk::Button::builder().label("Edit").valign(gtk::Align::Center).tooltip_text("Open this profile to edit it").build()
}

/// A page that hides the main buttons of its rows when it is narrow (see [`main_button`]).
pub fn rows_page() -> adw::BreakpointBin {
    let bin = adw::BreakpointBin::new();
    bin.set_width_request(300);
    bin.set_height_request(300);
    bin.add_breakpoint(adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        560.0,
        adw::LengthUnit::Sp,
    )));
    bin
}

/// Adds the main button of a row; on a narrow [`rows_page`] the name needs the space, and the
/// row's More menu offers the action instead.
pub fn main_button(bin: &adw::BreakpointBin, row: &adw::ActionRow, button: &impl IsA<gtk::Widget>) {
    row.add_suffix(&unless_narrow(bin, button));
}

fn unless_narrow(bin: &adw::BreakpointBin, button: &impl IsA<gtk::Widget>) -> adw::Bin {
    let holder = adw::Bin::builder().child(button).build();
    bin.bind_property("current-breakpoint", &holder, "visible")
        .transform_to(|_, narrow: Option<adw::Breakpoint>| Some(narrow.is_none()))
        .sync_create()
        .build();
    holder
}

/// An entry of a menu and what it does.
pub type Entry = (String, Box<dyn Fn()>);
/// The sections of a menu, with a title or without.
pub type Sections = Vec<(Option<&'static str>, Vec<Entry>)>;

pub fn entry(label: impl Into<String>, run: impl Fn() + 'static) -> Entry {
    (label.into(), Box::new(run))
}

/// The menu of `button` is built whenever it opens, from what is known then.
fn set_menu(button: &gtk::MenuButton, sections: impl Fn() -> Sections + 'static) {
    button.set_create_popup_func(move |button| {
        let (menu, actions) = (gio::Menu::new(), gio::SimpleActionGroup::new());
        for (s, (title, entries)) in sections().into_iter().enumerate() {
            let section = gio::Menu::new();
            for (i, (label, run)) in entries.into_iter().enumerate() {
                let a = gio::SimpleAction::new(&format!("a{s}-{i}"), None);
                a.connect_activate(move |_, _| run());
                actions.add_action(&a);
                // A menu takes an underscore for a mnemonic.
                section.append(Some(&label.replace('_', "__")), Some(&format!("menu.a{s}-{i}")));
            }
            menu.append_section(title, &section);
        }
        button.insert_action_group("menu", Some(&actions));
        button.set_popover(Some(&gtk::PopoverMenu::from_model(Some(&menu))));
    });
}

pub fn more_button(sections: impl Fn() -> Sections + 'static) -> gtk::MenuButton {
    let b = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text("More")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    b.update_property(&[gtk::accessible::Property::Label("More")]);
    set_menu(&b, sections);
    b
}

/// The controller's page to start from: the three slots, and the profiles on this computer.
fn profiles(ctl: &Rc<Ctl>) -> gtk::Widget {
    let bin = rows_page();
    let g = group("On the controller", "Open a profile to edit it. This also makes it the active one.");
    // "No profile": the controller's own factory settings (no slot active).
    let none_row = plain_row(model::NO_PROFILE, "The controller's built-in mapping; none of your profiles is used.");
    let none_check = check_mark();
    none_row.add_prefix(&none_check);
    let none_btn = gtk::Button::builder().label("Activate").valign(gtk::Align::Center).build();
    none_row.add_suffix(&none_btn);
    // Nothing to edit here: only the space of the two buttons of the other rows, so that all line up.
    let [edits, mores] = [(); 2].map(|()| gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal));
    let [no_edit, no_more] = [(); 2].map(|()| gtk::Box::new(gtk::Orientation::Horizontal, 0));
    main_button(&bin, &none_row, &no_edit);
    none_row.add_suffix(&no_more);
    edits.add_widget(&no_edit);
    mores.add_widget(&no_more);
    g.add(&none_row);
    {
        let c = Rc::downgrade(ctl);
        none_btn.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                c.activate(None, true);
            }
        });
    }
    let lib = Library::new(&bin, &ctl.window, &ctl.toasts, &ctl.open, Some(ctl));
    let rows: Vec<ProfileRow> = (0..3)
        .map(|i| {
            // What a button or menu entry of this row does.
            let act = |f: fn(&Rc<Ctl>, usize)| {
                let c = Rc::downgrade(ctl);
                move || {
                    if let Some(c) = c.upgrade() {
                        f(&c, i);
                    }
                }
            };
            let row = plain_row(&format!("Profile {}", i + 1), "");
            let check = check_mark();
            row.add_prefix(&check);
            let activate = gtk::Button::builder().valign(gtk::Align::Center).build();
            let create = gtk::Button::builder()
                .label("Set up")
                .valign(gtk::Align::Center)
                .tooltip_text("Create this profile from the factory defaults")
                .build();
            let make_active = act(|c, i| c.activate(Some(i), true));
            let (c, l) = (Rc::downgrade(ctl), Rc::downgrade(&lib));
            let save = move || {
                if let (Some(c), Some(l)) = (c.upgrade(), l.upgrade()) {
                    l.save_slot(&c, i);
                }
            };
            let run = make_active.clone();
            activate.connect_clicked(move |_| run());
            let run = act(create_profile);
            create.connect_clicked(move |_| run());
            let open = act(|c, i| (c.open)(Target::Slot(i), None));
            let run = open.clone();
            row.connect_activated(move |_| run());
            let edit = edit_button();
            let run = open.clone();
            edit.connect_clicked(move |_| run());
            let (btn, edit_btn) = (activate.clone(), edit.clone());
            let (rename, copy, delete) = (act(rename_dialog), act(copy_dialog), act(delete_dialog));
            let more = more_button(move || {
                let mut first = vec![
                    entry("Rename\u{2026}", rename.clone()),
                    entry("Save to this computer", save.clone()),
                    entry("Copy to\u{2026}", copy.clone()),
                ];
                // Their buttons are not shown in a narrow window.
                if !edit_btn.is_mapped() {
                    first.insert(0, entry("Edit", open.clone()));
                }
                if btn.get_visible() && !btn.is_mapped() {
                    first.insert(0, entry(btn.label().unwrap_or_default(), make_active.clone()));
                }
                vec![(None, first), (None, vec![entry("Delete\u{2026}", delete.clone())])]
            });
            main_button(&bin, &row, &activate);
            // One of the two is shown, in the same place.
            let place = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            place.append(&create);
            place.append(&unless_narrow(&bin, &edit));
            row.add_suffix(&place);
            row.add_suffix(&more);
            edits.add_widget(&create);
            edits.add_widget(&edit);
            mores.add_widget(&more);
            g.add(&row);
            ProfileRow { row, check, create, activate, edit, more }
        })
        .collect();

    // Hidden until the controller's list arrived: the rows' default state (every check, Set up and
    // Activate at once) is no state of any controller.
    g.set_visible(false);
    ctl.needs_read.borrow_mut().push(g.clone().upcast());
    // Held here, the library lives as long as the page.
    let (g2, lib2) = (g.clone(), lib.clone());
    ctl.listeners.borrow_mut().push(Box::new(move |ctl| {
        // A copy may have been kept.
        if lib2.group.is_mapped() {
            lib2.refresh();
        }
        let list = ctl.known.list.borrow();
        let Some(l) = list.as_ref() else { return };
        g2.set_visible(true);
        let none_active = l.cur_slot >= 3;
        none_check.set_opacity(if none_active { 1.0 } else { 0.0 });
        // Opacity hides the check only visually; a screen reader must not announce it on inactive rows.
        none_check.update_state(&[gtk::accessible::State::Hidden(!none_active)]);
        none_btn.set_visible(!none_active);
        for (i, r) in rows.iter().enumerate() {
            let s = l.slots.get(i);
            let valid = s.is_some_and(|s| s.valid);
            let name = s.and_then(|s| s.name.clone()).filter(|n| !n.is_empty());
            r.row.set_title(&model::slot_title(i, name.as_deref(), valid));
            let active = usize::from(l.cur_slot) == i;
            let temporary = active && ctl.known.temporary();
            let macros = s.map_or(0, |s| s.macros);
            let mut parts = Vec::new();
            if temporary {
                parts.push("Active until the controller is switched off".to_owned());
            } else if active {
                parts.push("Active on the controller".to_owned());
            }
            if valid {
                parts.push(macros_text(macros));
                match s.map_or(0, |s| s.incomplete) {
                    0 => {}
                    1 => parts.push("1 macro is incomplete".to_owned()),
                    n => parts.push(format!("{n} macros are incomplete")),
                }
            } else {
                parts.push("Starts from the factory default when you set it up".to_owned());
            }
            r.row.set_subtitle(&parts.join(" \u{b7} "));
            r.check.set_opacity(if active { 1.0 } else { 0.0 });
            r.check.update_state(&[gtk::accessible::State::Hidden(!active)]);
            r.row.set_activatable(valid);
            r.create.set_visible(!valid);
            r.activate.set_visible(valid && (!active || ctl.known.can_keep()));
            let (label, tip) = if active {
                ("Make permanent", "Keep this the active profile when the controller is switched off")
            } else {
                ("Activate", "Make this the active profile on the controller")
            };
            r.activate.set_label(label);
            r.activate.set_tooltip_text(Some(tip));
            r.edit.set_visible(valid);
            fade(&r.more, valid);
        }
    }));
    let groups = columns_of(1100, &[g.upcast_ref(), lib.group.upcast_ref(), lib.macros.group.upcast_ref()], &[], None);
    bin.set_child(Some(&groups));
    bin.upcast()
}

// ---------------------------------------------------------------------------------------------
// The profiles on this computer (#68), see `crate::library`.

/// Their list: on the controller's Profiles page, and on the start page while there is no controller.
pub struct Library {
    pub group: adw::PreferencesGroup,
    /// Shown below it.
    pub macros: Rc<MacroLibrary>,
    bin: adw::BreakpointBin,
    rows: RefCell<Vec<adw::ActionRow>>,
    /// Their buttons "Put on controller".
    puts: RefCell<Vec<gtk::MenuButton>>,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    open: Open,
    /// `None` on the start page: there is no controller to put a profile on.
    ctl: Option<Weak<Ctl>>,
}

fn macros_text(n: u32) -> String {
    match n {
        0 => "No macros".to_owned(),
        1 => "1 macro".to_owned(),
        n => format!("{n} macros"),
    }
}

fn slot_titles(ctl: &Ctl) -> Vec<String> {
    let list = ctl.known.list.borrow();
    (0..3)
        .map(|i| {
            let s = list.as_ref().and_then(|l| l.slots.get(i));
            model::slot_title(i, s.and_then(|s| s.name.as_deref()), s.is_some_and(|s| s.valid))
        })
        .collect()
}

/// Only the names, as a profile's own page shows them.
fn slot_names(ctl: &Ctl) -> Vec<String> {
    let list = ctl.known.list.borrow();
    let name = |i: usize| list.as_ref().and_then(|l| l.slots.get(i)).and_then(|s| s.name.as_deref());
    (0..3).map(|i| model::slot_name(i, name(i))).collect()
}

pub fn put_tooltip(ctl: Option<&Ctl>) -> &'static str {
    if ctl.is_some_and(|c| c.dinput.get()) {
        return "Not possible in D-input mode";
    }
    match ctl.filter(|c| c.connected.get()) {
        None => "Connect a controller",
        Some(c) if !c.known.can_put() => "The controller has to be read first",
        Some(_) => "Write this profile into a slot of the controller",
    }
}

fn put_menu_button() -> gtk::MenuButton {
    gtk::MenuButton::builder().label("Put on controller").valign(gtk::Align::Center).build()
}

/// "Put on controller" inside a profile that is only on this computer: unsaved edits are saved to
/// the computer first, and afterwards the slot's profile is open on the same page.
pub fn put_button(ctl: &Rc<Ctl>) -> gtk::MenuButton {
    let b = put_menu_button();
    let c = Rc::downgrade(ctl);
    set_menu(&b, move || {
        let Some(c) = c.upgrade() else { return Vec::new() };
        let slots = slot_titles(&c).into_iter().enumerate();
        let entries = slots.map(|(slot, title)| {
            let c = Rc::downgrade(&c);
            entry(title, move || {
                // `save_all` would wait for a running request and then write a second time.
                let Some(c) = c.upgrade().filter(|c| c.can_put()) else { return };
                c.save_all(move |c| {
                    let Some(e) = c.entry() else { return };
                    put_on(c, &e, slot, move |c| {
                        // The list of the slots is no longer right.
                        c.known.outdate();
                        (c.open)(Target::Slot(slot), Some(c.section()));
                    });
                });
            })
        });
        vec![(None, entries.collect())]
    });
    b
}

impl Library {
    pub fn new(
        bin: &adw::BreakpointBin,
        window: &adw::ApplicationWindow,
        toasts: &adw::ToastOverlay,
        open: &Open,
        ctl: Option<&Rc<Ctl>>,
    ) -> Rc<Library> {
        let group = group(
            "Only on this computer",
            if ctl.is_some() {
                "Open one to edit it, or put it on the controller to play with it."
            } else {
                "You can edit these without a controller."
            },
        );
        let import = gtk::Button::builder()
            .label("Import…")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .tooltip_text("Add a profile file")
            .build();
        group.set_header_suffix(Some(&import));
        let lib = Rc::new(Library {
            group,
            macros: MacroLibrary::new(bin, window, toasts, ctl),
            bin: bin.clone(),
            rows: RefCell::new(Vec::new()),
            puts: RefCell::default(),
            window: window.clone(),
            toasts: toasts.clone(),
            open: open.clone(),
            ctl: ctl.map(Rc::downgrade),
        });
        if let Some(c) = ctl {
            let l = Rc::downgrade(&lib);
            c.chrome_listeners.borrow_mut().push(Box::new(move || {
                if let Some(l) = l.upgrade() {
                    l.show_can_put();
                }
            }));
        }
        let l = Rc::downgrade(&lib);
        import.connect_clicked(move |_| {
            if let Some(l) = l.upgrade() {
                l.import();
            }
        });
        // Edited or renamed on another page: read again whenever the list appears.
        let l = Rc::downgrade(&lib);
        lib.group.connect_map(move |_| {
            if let Some(l) = l.upgrade() {
                l.refresh();
            }
        });
        lib
    }

    fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::builder().title(msg).use_markup(false).timeout(4).build());
    }

    fn show_can_put(&self) {
        let ctl = self.ctl.as_ref().and_then(Weak::upgrade);
        for b in self.puts.borrow().iter() {
            b.set_sensitive(ctl.as_ref().is_some_and(|c| c.known.can_put()));
            b.set_tooltip_text(Some(put_tooltip(ctl.as_deref())));
        }
    }

    fn refresh(self: &Rc<Self>) {
        for r in self.rows.borrow_mut().drain(..) {
            self.group.remove(&r);
        }
        self.puts.borrow_mut().clear();
        let (entries, bad) = library::list(&library::dir());
        let mut rows = Vec::new();
        if entries.is_empty() {
            let ctl = self.ctl.as_ref().and_then(Weak::upgrade);
            let how = match ctl {
                Some(c) if c.dinput.get() => {
                    "Import a profile file, or switch the controller on in X-input mode to save its profiles here."
                }
                Some(_) => "Choose \"Save to this computer\" in the menu of a profile to keep a copy here.",
                None => "Import a profile file, or connect a controller to save its profiles here.",
            };
            rows.push(plain_row("No profiles yet", how));
        }
        for e in entries {
            let mut sub: Vec<_> = e.saved.iter().map(|d| format!("Saved {d}")).collect();
            sub.push(macros_text(e.slot.macros.used().len() as u32));
            let row = plain_row(&e.name(), &sub.join(" \u{b7} "));
            row.set_activatable(true);
            let icon = gtk::Image::builder()
                .icon_name("computer-symbolic")
                .css_classes(["warning"])
                .tooltip_text("Not on the controller")
                .build();
            row.add_prefix(&icon);
            let put = put_menu_button();
            self.puts.borrow_mut().push(put.clone());
            let to_slot = {
                let (ctl, e) = (self.ctl.clone(), e.clone());
                move || -> Vec<Entry> {
                    let Some(c) = ctl.as_ref().and_then(Weak::upgrade) else { return Vec::new() };
                    let entries = slot_titles(&c).into_iter().enumerate().map(|(slot, title)| {
                        let (c, e) = (Rc::downgrade(&c), e.clone());
                        entry(title, move || {
                            // Without knowing what the slot holds nobody could be asked about it.
                            if let Some(c) = c.upgrade().filter(|c| c.known.can_put()) {
                                put_on(&c, &e, slot, |c| c.load());
                            }
                        })
                    });
                    entries.collect()
                }
            };
            let slots = to_slot.clone();
            set_menu(&put, move || vec![(None, slots())]);
            main_button(&self.bin, &row, &put);
            let edit = edit_button();
            main_button(&self.bin, &row, &edit);
            let open = {
                let (open, e) = (self.open.clone(), e.clone());
                move || open(Target::File(Box::new(e.clone())), None)
            };
            let run = open.clone();
            edit.connect_clicked(move |_| run());
            let (l, e2, p, run) = (Rc::downgrade(self), e.clone(), put.clone(), open.clone());
            row.add_suffix(&more_button(move || {
                let act = |f: fn(&Rc<Library>, &library::Entry)| {
                    let (l, e) = (l.clone(), e2.clone());
                    move || {
                        if let Some(l) = l.upgrade() {
                            f(&l, &e);
                        }
                    }
                };
                let mut all: Sections = Vec::new();
                if !p.is_mapped() && p.is_sensitive() {
                    all.push((Some("Put on controller"), to_slot()));
                }
                let mut more =
                    vec![entry("Export\u{2026}", act(Library::export)), entry("Rename\u{2026}", act(Library::rename))];
                if !edit.is_mapped() {
                    more.insert(0, entry("Edit", run.clone()));
                }
                all.push((None, more));
                all.push((None, vec![entry("Delete\u{2026}", act(Library::delete))]));
                all
            }));
            row.connect_activated(move |_| open());
            rows.push(row);
        }
        if bad > 0 {
            rows.push(plain_row(
                &format!("{bad} file(s) in the profiles folder could not be read"),
                &library::dir().display().to_string(),
            ));
        }
        for r in &rows {
            self.group.add(r);
        }
        *self.rows.borrow_mut() = rows;
        self.show_can_put();
    }

    fn save_slot(self: &Rc<Self>, ctl: &Rc<Ctl>, slot: usize) {
        let l = self.clone();
        read_profiles(ctl, Some(slot), move |ctl, read| {
            let saved = read.and_then(|all| {
                let r = all.first().ok_or("This profile is not on the controller any more.")?;
                library::save(&library::dir(), &r.slot, &r.steps, &library::today())?;
                let name = model::slot_name(slot, r.slot.name.text().as_deref());
                Ok((name, r.without_macros))
            });
            match saved {
                Ok((name, false)) => ctl.toast(&format!("Saved \"{name}\" to this computer.")),
                Ok((name, true)) => problem_dialog(
                    &ctl.window,
                    "Saved without the macros",
                    &format!("\"{name}\" is on this computer now, but its macros are missing. {MACROS_NEED_24G}"),
                ),
                Err(m) => ctl.toast(&m),
            }
            l.refresh();
        });
    }

    fn import(self: &Rc<Self>) {
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Profile files (.json)"));
        filter.add_pattern("*.json");
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder().title("Import a profile").filters(&filters).build();
        let l = self.clone();
        dialog.open(Some(&self.window), gio::Cancellable::NONE, move |res| {
            let Ok(file) = res else { return };
            let text = match file.load_contents(gio::Cancellable::NONE) {
                Ok((b, _)) => String::from_utf8_lossy(&b).into_owned(),
                Err(e) => return l.toast(&format!("Could not read the file: {e}")),
            };
            match library::import(&library::dir(), &text, &library::today()) {
                Ok(_) => {
                    l.toast("Profile imported.");
                    l.refresh();
                }
                Err(m) => l.toast(&m),
            }
        });
    }

    fn export(self: &Rc<Self>, e: &library::Entry) {
        let name =
            e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "profile.json".into());
        let dialog = gtk::FileDialog::builder().title("Export the profile").initial_name(name).build();
        let (l, e) = (self.clone(), e.clone());
        dialog.save(Some(&self.window), gio::Cancellable::NONE, move |res| {
            let Ok(file) = res else { return };
            let Some(path) = file.path() else { return l.toast("Can only export to a local folder.") };
            let text = library::to_text(&e.slot, &e.steps, e.saved.as_deref());
            match std::fs::write(&path, text) {
                Ok(()) => l.toast("Profile exported."),
                Err(err) => l.toast(&format!("Could not export: {err}")),
            }
        });
    }

    fn rename(self: &Rc<Self>, e: &library::Entry) {
        let (l, e2) = (self.clone(), e.clone());
        name_dialog(&self.window, "Rename profile", &e.name(), move |name| match library::rename(&e2, name) {
            Ok(()) => l.refresh(),
            Err(m) => l.toast(&m),
        });
    }

    fn delete(self: &Rc<Self>, e: &library::Entry) {
        let (l, e2) = (self.clone(), e.clone());
        confirm_dialog(
            &self.window,
            &format!("Delete \"{}\"?", e.name()),
            "The file moves to the trash. Profiles on the controller are not touched.",
            "Delete",
            true,
            move || {
                let f = gio::File::for_path(&e2.path);
                // No permanent delete as a fallback: the dialog promised the trash.
                if let Err(err) = f.trash(gio::Cancellable::NONE) {
                    l.toast(&format!("Could not move {} to the trash: {err}", e2.path.display()));
                }
                l.refresh();
            },
        );
    }
}

/// A profile as it was read from the controller.
struct ReadProfile {
    slot: Slot,
    steps: Steps,
    /// It has macros that could not be read (see [`MACROS_NEED_24G`]).
    without_macros: bool,
}

/// Reads the profiles of the controller, or the one in slot `only`, with the steps of their macros.
fn read_profiles(
    ctl: &Rc<Ctl>,
    only: Option<usize>,
    then: impl FnOnce(&Rc<Ctl>, Result<Vec<ReadProfile>, String>) + 'static,
) {
    backup::read_contents(ctl, vec![commands::profile_get_all()], only, move |ctl, read| {
        let profiles = read.map(|(c, _)| {
            let bt = c.mode != GamepadMode::Windows;
            let read =
                |k: Kept| ReadProfile { without_macros: bt && !k.missing.is_empty(), slot: k.slot, steps: k.steps };
            c.slots.into_iter().flatten().map(read).collect()
        });
        then(ctl, profiles);
    });
}

/// Writes a profile of this computer into a slot (asks first if the slot holds one), then `done`.
fn put_on(ctl: &Rc<Ctl>, e: &library::Entry, slot: usize, done: impl Fn(&Rc<Ctl>) + Clone + 'static) {
    let macros = ctl.known.macros_allowed();
    let left_out = !macros && !e.slot.macros.used().is_empty();
    let cmds = library::put_commands(e, slot, macros);
    let name = e.name();
    let write = {
        let c = ctl.clone();
        move || {
            let (name, done) = (name.clone(), done.clone());
            c.run("Writing the profile", cmds.clone(), true, move |ctl, res| {
                match res.iter().find_map(|r| r.as_ref().err()) {
                    // The profile is there, and shows which macros are not.
                    Some(e) if res.len() > 1 => {
                        let text = format!(
                            "\"{name}\" is now profile {}, but not all of its macros could be saved. Put it on the controller again.\n\nReason: {}",
                            slot + 1,
                            e.message()
                        );
                        problem_dialog(&ctl.window, "Some macros are missing", &text);
                        ctl.load();
                    }
                    _ => {
                        if report(ctl, &res, &format!("\"{name}\" is now profile {}.", slot + 1)) {
                            done(ctl);
                        }
                    }
                }
            });
        }
    };
    let without = format!("They stay on this computer. {MACROS_NEED_24G}");
    if ctl.known.list.borrow().as_ref().and_then(|l| l.slots.get(slot)).is_some_and(|s| s.valid) {
        let mut body =
            format!("Everything this slot holds is replaced by \"{}\", also its macros. {NO_UNDO}", e.name());
        if left_out {
            body = format!("{body}\n\n\"{}\" goes to the controller without its macros. {without}", e.name());
        }
        confirm_keep(
            ctl,
            KeepCopy::replaced(ctl, slot),
            &format!("Replace \"{}\"?", slot_titles(ctl)[slot]),
            &body,
            "Replace",
            move |_| write(),
        );
    } else if left_out {
        let heading = format!("Put \"{}\" on the controller without its macros?", e.name());
        confirm_dialog(&ctl.window, &heading, &without, "Put on controller", false, write);
    } else {
        write();
    }
}

/// Writes the factory default profile into an empty slot and opens it.
fn create_profile(ctl: &Rc<Ctl>, slot: usize) {
    let cmd = commands::profile_set(slot, &model::default_slot(slot));
    ctl.run("Creating the profile", vec![cmd], true, move |ctl, res| {
        if report(ctl, &res, &format!("Profile {} created.", slot + 1)) {
            ctl.known.outdate();
            (ctl.open)(Target::Slot(slot), None);
        }
    });
}

/// Asks for a name, starting with `cur`; `f` gets the new one.
pub fn name_dialog(window: &adw::ApplicationWindow, title: &str, cur: &str, f: impl Fn(&str) + 'static) {
    let entry = gtk::Entry::builder().text(cur).max_length(16).activates_default(true).build();
    entry.update_property(&[gtk::accessible::Property::Label("Name")]);
    let d = adw::MessageDialog::new(Some(window), Some(title), Some("Names have up to 16 characters."));
    d.set_extra_child(Some(&entry));
    d.add_response("cancel", "Cancel");
    d.add_response("rename", "Rename");
    d.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("rename"));
    d.set_close_response("cancel");
    d.connect_response(Some("rename"), move |_, _| f(&entry.text()));
    d.present();
}

fn rename_dialog(ctl: &Rc<Ctl>, slot: usize) {
    let cur = ctl.known.list.borrow().as_ref().and_then(|l| l.slots.get(slot)).and_then(|s| s.name.clone());
    let c = ctl.clone();
    name_dialog(&ctl.window, "Rename profile", &cur.unwrap_or_default(), move |text| {
        if Name::new(text).is_err() {
            return c.toast("The name is too long: at most 16 characters.");
        }
        c.run("Renaming", vec![commands::settings_set(slot, &model::name_patch(text))], true, |ctl, res| {
            if report(ctl, &res, "Profile renamed.") {
                ctl.load();
            }
        });
    });
}

fn delete_dialog(ctl: &Rc<Ctl>, slot: usize) {
    let is_active = ctl.known.active() == Some(slot);
    let body = if is_active {
        format!(
            "The profile and its settings are erased from the controller. It is the active profile, so the controller switches to \"{}\". {NO_UNDO}",
            model::NO_PROFILE
        )
    } else {
        format!("The profile and its settings are erased from the controller. {NO_UNDO}")
    };
    // The heading names the profile as the lists do ("Profile 1: GTA"), not only its number.
    let title = slot_titles(ctl).swap_remove(slot);
    let keep = KeepCopy::deleted(ctl, slot);
    confirm_keep(ctl, keep, &format!("Delete \"{title}\"?"), &body, "Delete", move |c| {
        c.run("Deleting", vec![commands::profile_delete(slot)], true, |ctl, res| {
            if report(ctl, &res, "Profile deleted.") {
                ctl.load();
            }
        });
    });
}

fn copy_dialog(ctl: &Rc<Ctl>, src: usize) {
    let targets: Vec<usize> = (0..3).filter(|i| *i != src).collect();
    let mut titles = slot_titles(ctl);
    titles.remove(src);
    let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
    let combo = combo_row("Copy to profile", "", &refs);
    let keep = Rc::new(RefCell::new(KeepCopy::replaced(ctl, targets[0])));
    let list = keep.borrow().list.clone();
    list.prepend(&combo);
    let (c, k, t) = (ctl.clone(), keep.clone(), targets.clone());
    combo.connect_selected_notify(move |combo| {
        if let Some(slot) = t.get(combo.selected() as usize) {
            k.borrow_mut().set_slot(&c, Some(*slot));
        }
    });
    let d = adw::MessageDialog::new(
        Some(&ctl.window),
        Some(&format!("Copy profile {}", src + 1)),
        Some("Everything the target slot holds is replaced. Macros are not copied."),
    );
    d.set_extra_child(Some(&list));
    d.add_response("cancel", "Cancel");
    d.add_response("copy", "Copy");
    d.set_response_appearance("copy", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("cancel"));
    d.set_close_response("cancel");
    let c = ctl.clone();
    d.connect_response(None, move |_, r| {
        if r != "copy" {
            return;
        }
        let Some(dst) = targets.get(combo.selected() as usize).copied() else { return };
        keep.borrow().run(&c, move |c| {
            c.run("Reading the profile", vec![commands::profile_get(src)], true, move |ctl, res| {
                let slot = match res.into_iter().next() {
                    Some(Ok(v)) => commands::parse_profile_get(&v),
                    Some(Err(e)) => return ctl.toast_error(&e),
                    None => return,
                };
                let slot = match slot {
                    Ok(s) => model::copy_without_macros(&s),
                    Err(m) => return ctl.toast(&m),
                };
                ctl.run("Copying", vec![commands::profile_set(dst, &slot)], true, move |ctl, res| {
                    if report(ctl, &res, &format!("Copied to profile {}.", dst + 1)) {
                        ctl.load();
                    }
                });
            });
        });
    });
    d.present();
}

// ---------------------------------------------------------------------------------------------
// Macros

fn macros(ctl: &Rc<Ctl>) -> gtk::Widget {
    let bin = rows_page();
    let lib = MacroLibrary::new(&bin, &ctl.window, &ctl.toasts, Some(ctl));
    let g = group("Macros in this profile", "A macro replays recorded presses when its button is pressed.");
    let g2 = group("Add a macro", "A profile holds up to four macros.");
    let action = |title: &str, subtitle: &str, label: &str, run: fn(&Rc<Ctl>)| {
        let row = plain_row(title, subtitle);
        let btn = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
        row.add_suffix(&btn);
        row.set_activatable_widget(Some(&btn));
        g2.add(&row);
        let c = Rc::downgrade(ctl);
        btn.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                run(&c);
            }
        });
    };
    action("New macro", "Record it from the controller or build it step by step.", "Create\u{2026}", |c| {
        macro_editor::open(c, Draft::new_macro());
    });
    action(
        "Import macro file",
        "A macro file (.ini) saved here or by the 8BitDo Ultimate Software on Windows.",
        "Choose File\u{2026}",
        choose_macro_file,
    );
    let library = lib.group.clone();
    let shown: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
    let empty = plain_row("No macros", "Nothing is bound in this profile yet.");
    empty.add_css_class("dim-label");
    g.add(&empty);
    let g_list = g.clone();
    ctl.listeners.borrow_mut().push(Box::new(move |ctl| {
        for r in shown.borrow_mut().drain(..) {
            g.remove(&r);
        }
        let prof = ctl.profile.borrow();
        let used = prof.as_ref().map(model::used_macros).unwrap_or_default();
        let incomplete = prof.as_ref().map(|p| p.macros.incomplete()).unwrap_or_default();
        empty.set_visible(used.is_empty() && incomplete.is_empty());
        for (i, r) in incomplete {
            let row = plain_row(
                &model::macro_title(i, r),
                "Incomplete: saving it was interrupted, so no button starts it. Write it again or delete it.",
            );
            let buttons = [
                ("document-edit-symbolic", "Write the macro again", rewrite_macro as fn(&Rc<Ctl>, usize)),
                ("user-trash-symbolic", "Delete the incomplete macro", delete_macro),
            ];
            for (icon, tip, run) in buttons {
                let b = flat_button(icon, tip);
                row.add_suffix(&b);
                let c = Rc::downgrade(ctl);
                b.connect_clicked(move |_| {
                    if let Some(c) = c.upgrade() {
                        run(&c, i);
                    }
                });
            }
            g.add(&row);
            shown.borrow_mut().push(row);
        }
        for (i, r) in used {
            let name = model::macro_title(i, r);
            let row = plain_row(
                &name,
                &format!(
                    "{} \u{b7} {} \u{b7} {}",
                    if r.max_steps == 1 { "1 step".to_owned() } else { format!("{} steps", r.max_steps) },
                    match r.key_map {
                        Output::Disabled => "no start button".to_owned(),
                        o => format!("starts with {}", model::output_label(o)),
                    },
                    macro_steps::repeats_text(r.cycles_num)
                ),
            );
            let act = |f: fn(&Rc<Ctl>, usize)| {
                let c = Rc::downgrade(ctl);
                move || {
                    if let Some(c) = c.upgrade() {
                        f(&c, i);
                    }
                }
            };
            let edit = flat_button("document-edit-symbolic", "Edit the macro");
            let run = act(edit_macro);
            edit.connect_clicked(move |_| run());
            row.add_suffix(&edit);
            let (c, l) = (Rc::downgrade(ctl), Rc::downgrade(&lib));
            let save = move || {
                let (Some(c), Some(l)) = (c.upgrade(), l.upgrade()) else { return };
                read_macro(&c, i, move |_, d| l.save(&title_or(&d.name, i), &d.file));
            };
            let (export, delete) = (act(export_macro), act(delete_macro));
            row.add_suffix(&more_button(move || {
                vec![
                    (None, vec![entry("Save to this computer", save.clone()), entry("Export\u{2026}", export.clone())]),
                    (None, vec![entry("Delete\u{2026}", delete.clone())]),
                ]
            }));
            g.add(&row);
            shown.borrow_mut().push(row);
        }
    }));
    bin.set_child(Some(&columns(&[g_list.upcast_ref(), g2.upcast_ref()], &[library.upcast_ref()])));
    bin.upcast()
}

/// The name of macro `index`, also if it has none.
fn title_or(name: &str, index: usize) -> String {
    if name.is_empty() { format!("Macro {}", index + 1) } else { name.to_owned() }
}

/// Reads macro `index` of the edited profile for `then`. On the controller its steps are not part of the
/// profile.
fn read_macro(ctl: &Rc<Ctl>, index: usize, then: impl FnOnce(&Rc<Ctl>, Draft) + 'static) {
    let then = move |ctl: &Rc<Ctl>, steps| {
        let Some(r) = ctl.profile.borrow().as_ref().map(|p| p.macros.records[index]) else { return };
        let draft = Draft {
            index: Some(index),
            name: r.name.text().unwrap_or_default(),
            trigger: Some(r.key_map),
            file: MacroFile { cycles: r.cycles_num, interval_ms: r.interval_ms, steps },
        };
        then(ctl, draft);
    };
    if let Some(mut e) = ctl.entry() {
        return then(ctl, std::mem::take(&mut e.steps[index]));
    }
    let cmds = vec![commands::macro_read(ctl.slot(), index)];
    ctl.run("Reading the macro", cmds, true, move |ctl, res| match res.into_iter().next() {
        Some(Ok(v)) => match commands::parse_macro_steps(&v) {
            Ok(s) => then(ctl, s),
            Err(m) => ctl.toast(&m),
        },
        Some(Err(e)) => ctl.toast_error(&e),
        None => {}
    });
}

fn edit_macro(ctl: &Rc<Ctl>, index: usize) {
    read_macro(ctl, index, |ctl, draft| {
        macro_editor::open(ctl, draft);
    });
}

/// The editor for a macro whose saving broke off. Its steps and its button are gone.
fn rewrite_macro(ctl: &Rc<Ctl>, index: usize) {
    let Some(r) = ctl.profile.borrow().as_ref().map(|p| p.macros.records[index]) else { return };
    let file = MacroFile { cycles: r.cycles_num, interval_ms: r.interval_ms, steps: Vec::new() };
    macro_editor::open(ctl, Draft { index: Some(index), name: r.name.text().unwrap_or_default(), trigger: None, file });
}

fn export_macro(ctl: &Rc<Ctl>, index: usize) {
    read_macro(ctl, index, move |ctl, draft| {
        let c = ctl.clone();
        save_ini(&ctl.window, &title_or(&draft.name, index), draft.file, move |text| c.toast(text));
    });
}

/// Asks where to save a macro as a file; `say` gets how that went.
pub fn save_ini(window: &adw::ApplicationWindow, name: &str, file: MacroFile, say: impl Fn(&str) + 'static) {
    let name = format!("{}.ini", name.replace('/', "-"));
    let dialog = gtk::FileDialog::builder().title("Export the macro").initial_name(name).build();
    dialog.save(Some(window), gio::Cancellable::NONE, move |res| {
        let Ok(chosen) = res else { return };
        let Some(path) = chosen.path() else { return say("Can only export to a local folder.") };
        match std::fs::write(&path, file.to_ini()) {
            Ok(()) => say("Macro exported."),
            Err(err) => say(&format!("Could not export: {err}")),
        }
    });
}

fn delete_macro(ctl: &Rc<Ctl>, index: usize) {
    let c = ctl.clone();
    let record = ctl.profile.borrow().as_ref().map(|p| p.macros.records[index]);
    let name = record.and_then(|r| r.name.text()).unwrap_or_default();
    let mut text =
        format!("The macro is removed from {}. Save it to this computer first if you want to keep it.", ctl.title());
    if ctl.entry().is_none() && record.is_some_and(|r| r.is_used() && is_endless(r.cycles_num)) {
        text += " If it is playing now, press its button again to stop it before you delete it.";
    }
    confirm_dialog(&ctl.window, &format!("Delete \"{}\"?", title_or(&name, index)), &text, "Delete", true, move || {
        if c.entry().is_some() {
            let deleted = c.change_file(|e| {
                e.slot.macros.records[index] = MacroRecord::UNUSED;
                e.slot.macros.tidy();
                e.steps[index].clear();
                Ok(())
            });
            c.toast(&deleted.map_or_else(|m| m, |()| "Macro deleted.".to_owned()));
            return c.after_load();
        }
        let cmds = vec![commands::macro_delete(c.slot(), index)];
        c.run("Deleting the macro (this takes a few seconds)", cmds, true, |ctl, res| {
            report(ctl, &res, "Macro deleted.");
            ctl.load();
        });
    });
}

fn choose_macro_file(ctl: &Rc<Ctl>) {
    if macro_editor::free_index(ctl).is_none() {
        return ctl.toast(macro_editor::FULL);
    }
    let c = ctl.clone();
    choose_ini(&ctl.window, move |r| match r {
        Ok((name, file)) => {
            macro_editor::open(&c, Draft { index: None, name, trigger: None, file });
        }
        Err(m) => c.toast(&m),
    });
}
