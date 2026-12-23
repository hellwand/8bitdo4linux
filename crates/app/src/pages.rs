//! The pages of a device: profiles, buttons, sticks and triggers, vibration, lighting, motion, macros.

use crate::art::{Art, Pick, View};
use crate::client::RpcError;
use crate::commands;
use crate::device::{CURRENT_SLOT, Ctl, EditPage, plain_row};
use crate::macro_editor::{self, Draft};
use crate::model::{self, MotionSettings, StickRanges};
use crate::vibration_test::VibrationTest;
use adw::prelude::*;
use eightbitdo_proto::macros::MacroFile;
use eightbitdo_proto::profile::{
    BUTTON_COUNT, Button, LedEffect, MotionMethod, MotionTarget, Name, Output, Rumble, feature,
};
use gtk::glib;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

/// All pages with their section key.
pub fn build(ctl: &Rc<Ctl>) -> Vec<(&'static str, gtk::Widget)> {
    vec![
        ("profiles", profiles(ctl)),
        ("buttons", buttons(ctl)),
        ("sticks", sticks(ctl)),
        ("vibration", vibration(ctl)),
        ("lighting", lighting(ctl)),
        ("motion", motion(ctl)),
        ("macros", macros(ctl)),
        ("maintenance", maintenance(ctl)),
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

fn switch_row(title: &str, subtitle: &str) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).use_markup(false).build()
}

pub fn combo_row(title: &str, subtitle: &str, items: &[&str]) -> adw::ComboRow {
    let m = gtk::StringList::new(items);
    let row = adw::ComboRow::builder().title(title).subtitle(subtitle).use_markup(false).model(&m).build();
    let longest = items.iter().map(|i| i.chars().count()).max().unwrap_or(0);
    row.set_list_factory(Some(&full_text_list(&row, longest)));
    row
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
            label.set_label(&t);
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
    fixed: usize,
    handler: RefCell<Option<glib::SignalHandlerId>>,
}

impl ChoiceCombo {
    pub fn new(title: &str, labels: &[String]) -> Rc<ChoiceCombo> {
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let row = combo_row(title, "", &refs);
        let strings = row.model().and_downcast::<gtk::StringList>().expect("string list");
        Rc::new(ChoiceCombo { row, strings, fixed: labels.len(), handler: RefCell::new(None) })
    }

    /// `f(index)` runs once per choice made by the user (never for [`Self::show`]).
    pub fn connect_changed(self: &Rc<Self>, f: impl Fn(usize) + 'static) {
        let me = Rc::downgrade(self);
        let fixed = self.fixed;
        let id = self.row.connect_selected_notify(move |r| {
            let i = r.selected() as usize;
            // The extra "unknown value" entry is not a choice.
            if me.upgrade().is_some() && i < fixed {
                f(i);
            }
        });
        *self.handler.borrow_mut() = Some(id);
    }

    /// Shows a choice (`Some(index)`) or an unknown value (`None`, labelled `extra`).
    pub fn show(&self, index: Option<usize>, extra: &str) {
        let guard = self.handler.borrow();
        if let Some(id) = guard.as_ref() {
            self.row.block_signal(id);
        }
        while self.strings.n_items() as usize > self.fixed {
            self.strings.remove(self.fixed as u32);
        }
        let idx = match index {
            Some(i) => i,
            None => {
                self.strings.append(extra);
                self.fixed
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
    art.area.set_content_width(320);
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
    columns_from(COLUMNS_SP, left, right)
}

/// [`columns`] with its own width for the switch to two columns.
fn columns_from(min_sp: f64, left: &[&gtk::Widget], right: &[&gtk::Widget]) -> gtk::Widget {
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
    row.append(&col(left));
    if !right.is_empty() {
        row.append(&col(right));
    }
    let max = if right.is_empty() { 640 } else { 1100 };
    let clamp = adw::Clamp::builder()
        .maximum_size(max)
        .tightening_threshold(max)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(12)
        .margin_end(12)
        .child(&row)
        .build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    let bin = adw::BreakpointBin::new();
    bin.set_width_request(300);
    bin.set_height_request(300);
    if !right.is_empty() {
        let wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MinWidth,
            min_sp,
            adw::LengthUnit::Sp,
        ));
        wide.add_setter(&row, "orientation", Some(&gtk::Orientation::Horizontal.to_value()));
        wide.add_setter(&row, "homogeneous", Some(&true.to_value()));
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

/// Page widths (the page, without the sidebar: about 900 / 1100 sp of window) from which the Buttons page uses two columns / puts the picture left.
const MEDIUM_SP: f64 = 620.0;
const WIDE_SP: f64 = 820.0;

struct ButtonsState {
    outputs: RefCell<[Output; BUTTON_COUNT]>,
    /// The macro each button plays; it replaces the output.
    macros: RefCell<[Option<String>; BUTTON_COUNT]>,
    selected: Cell<Option<Button>>,
}

/// The picture shows `b` (and the Front/Back/Top switcher follows) without touching the selection:
/// only a view that lacks the button is left, so moving over the list does not make it flicker.
fn show_in_art(art: &Art, toggles: &[gtk::ToggleButton], b: Button) {
    art.show(b);
    toggles[match art.view() {
        View::Front => 0,
        View::Back => 1,
        View::Top => 2,
    }]
    .set_active(true);
}

/// The picture's accessible description: which button is selected and what it acts as.
fn describe(art: &Art, b: Option<Button>, st: &ButtonsState) {
    let text = match b.and_then(|b| Some((b, st.macros.borrow()[b.index()].clone()?))) {
        Some((b, name)) => format!("Selected: {}, plays macro {name}", model::button_short(b)),
        None => model::selection_description(b.map(|b| (b, st.outputs.borrow()[b.index()]))),
    };
    art.area.update_property(&[gtk::accessible::Property::Description(&text)]);
}

fn buttons(ctl: &Rc<Ctl>) -> gtk::Widget {
    let page = EditPage::new(ctl, "buttons");
    let st = Rc::new(ButtonsState {
        outputs: RefCell::new(std::array::from_fn(|i| model::default_output(Button::ALL[i]))),
        macros: RefCell::default(),
        selected: Cell::new(None),
    });

    let art = Art::new(&ctl.model, true);
    ctl.arts.borrow_mut().push(art.clone());
    art.area.set_content_width(240);
    art.area.set_hexpand(true);
    let front = gtk::ToggleButton::builder().label("Front").active(true).build();
    let back = gtk::ToggleButton::builder().label("Back").group(&front).build();
    let top = gtk::ToggleButton::builder()
        .label("Top")
        .group(&front)
        .tooltip_text("The top edge: L4 and R4 are only here")
        .build();
    let toggles = gtk::Box::builder().css_classes(["linked"]).halign(gtk::Align::Center).margin_top(12).build();
    toggles.append(&front);
    toggles.append(&back);
    toggles.append(&top);
    // A toggle that is already the shown view (the page itself switched it) must not run again:
    // switching would drop a selected button that the new view does not show.
    for (btn, view) in [(&front, View::Front), (&back, View::Back), (&top, View::Top)] {
        let a = art.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() && a.view() != view {
                a.switch_view(view);
            }
        });
    }
    let hint = gtk::Label::builder()
        .label("Orange dots mark buttons that differ from the factory setting.")
        .wrap(true)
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
    left.append(&toggles);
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
    let mut choices_by_button: Vec<Option<Rc<ChoiceCombo>>> = vec![None; BUTTON_COUNT];
    let mut dots_by_button: Vec<Option<gtk::Button>> = vec![None; BUTTON_COUNT];
    let mut groups: Vec<adw::PreferencesGroup> = Vec::new();
    for (title, members) in model::BUTTON_GROUPS {
        let g = group(title, "");
        for b in *members {
            let choice = ChoiceCombo::new(model::button_short(*b), &labels);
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
    let toggle_set = vec![front.clone(), back.clone(), top.clone()];
    *ctl.buttons_art.borrow_mut() = Some((art.clone(), vec![front, back, top]));

    // Refresh everything that shows the mapping.
    let refresh_all: Rc<dyn Fn()> = {
        let (st, art, choices, dots) = (st.clone(), art.clone(), choices.clone(), dots.clone());
        Rc::new(move || {
            let outs = *st.outputs.borrow();
            let mut changed = HashSet::new();
            for (i, b) in Button::ALL.iter().enumerate() {
                let cur = outs[i];
                let macro_name = st.macros.borrow()[i].clone();
                choices[i].row.set_sensitive(macro_name.is_none());
                if let Some(n) = macro_name {
                    choices[i].show(None, &format!("Macro: {n}"));
                    choices[i].row.set_tooltip_text(Some("Change or delete the macro on the Macros page."));
                    dots[i].set_visible(false);
                    continue;
                }
                let differs = cur != model::default_output(*b);
                choices[i].show(model::OUTPUT_CHOICES.iter().position(|c| *c == cur), &model::output_label(cur));
                let tip =
                    differs.then(|| format!("Factory setting: {}", model::output_label(model::default_output(*b))));
                choices[i].row.set_tooltip_text(tip.as_deref());
                dots[i].set_visible(differs);
                if differs {
                    changed.insert(*b);
                }
            }
            art.set_changed(changed);
            describe(&art, st.selected.get(), &st);
        })
    };

    {
        let (st, art2, choices_sel, toggles_sel) = (st.clone(), art.clone(), choices.clone(), toggle_set.clone());
        let st_keys = st.clone();
        // `focus`: the selection came from the picture, so the row is brought into view and its
        // dropdown gets the keyboard focus (the scrolled window follows the focus). A click in the
        // list needs neither.
        let sel: Rc<dyn Fn(Option<Button>, bool)> = Rc::new(move |b, focus| {
            if let Some(old) = st.selected.replace(b) {
                choices_sel[old.index()].row.remove_css_class("button-selected");
            }
            art2.set_selected(b);
            describe(&art2, b, &st);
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
            let (a, row) = (art.clone(), c.row.clone());
            motion.connect_leave(move |_| {
                a.set_hover(None);
                row.remove_css_class("button-hover");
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
    let (st_m, refresh) = (st.clone(), refresh_all.clone());
    ctl.listeners.borrow_mut().push(Box::new(move |ctl| {
        let prof = ctl.profile.borrow();
        let on = |i| prof.as_ref().and_then(|p| model::macro_on(p, Button::ALL[i]));
        *st_m.macros.borrow_mut() = std::array::from_fn(on);
        refresh();
    }));
    for (i, c) in choices.iter().enumerate() {
        let b = Button::ALL[i];
        let (st1, page1, refresh1) = (st.clone(), page.clone(), refresh_all.clone());
        c.connect_changed(move |i| {
            if let Some(o) = model::OUTPUT_CHOICES.get(i) {
                st1.outputs.borrow_mut()[b.index()] = *o;
                page1.mark();
                refresh1();
            }
        });
        let (st, page, refresh) = (st.clone(), page.clone(), refresh_all.clone());
        dots[i].connect_clicked(move |_| {
            st.outputs.borrow_mut()[b.index()] = model::default_output(b);
            page.mark();
            refresh();
        });
    }
    {
        let (st1, st2, refresh) = (st.clone(), st, refresh_all);
        page.set_hooks(
            move |ctl| {
                if let Some(p) = ctl.profile.borrow().as_ref() {
                    *st1.outputs.borrow_mut() = p.map.outputs;
                }
                refresh();
            },
            move |_| {
                let outs = *st2.outputs.borrow();
                Ok(vec![commands::settings_set(CURRENT_SLOT, &model::outputs_patch(&outs))])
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
    let swap_trig = inv("Swap LT and RT", "");

    // Three columns fit beside each other only with narrower sliders.
    for r in [&ls_s, &ls_e, &rs_s, &rs_e, &lt_s, &lt_e, &rt_s, &rt_e] {
        r.scale.set_width_request(100);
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
    // The live bars and the swap on top, then one group per trigger with the same two rows as a stick.
    let gb = group("Triggers", "");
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
    let grid = gtk::Grid::builder().column_spacing(24).row_spacing(18).column_homogeneous(true).build();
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
        .margin_start(12)
        .margin_end(12)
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
    let w = Rc::new((ls_s, ls_e, rs_s, rs_e, lt_s, lt_e, rt_s, rt_e, lx, ly, rx, ry, swap_sticks, swap_trig));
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
        for i in 0..=5 {
            s.scale.add_mark(f64::from(i), gtk::PositionType::Bottom, None);
        }
        g.add(&s.row);
    }

    let t = group(
        "Try it",
        "The motors run while you hold a button on the controller or here, at the level of the sliders. Only Apply \
         saves it.",
    );
    let (l, r) = (left.clone(), right.clone());
    VibrationTest::build(ctl, &t, [&left.scale, &right.scale], move || [l.get(), r.get()]);
    let note = g.clone();
    ctl.listeners.borrow_mut().push(Box::new(move |ctl| {
        let android = ctl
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
/// and the orange factory mark, so both sit at the same height.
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
    let card = gtk::Box::builder().homogeneous(true).spacing(12).build();
    outer.append(&card);
    outer.append(&bright_bar(adj, factory_v));
    let picks = [0, 1].map(|k| {
        let p = page.clone();
        let pick = crate::wheel::ColourPick::new(names[k], move || p.live());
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
        card.append(&col);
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

fn lighting(ctl: &Rc<Ctl>) -> gtk::Widget {
    let page = EditPage::new(ctl, "lighting");
    page.set_instant();
    let factory = model::Lighting::of(&model::default_slot(0));

    let g = group("Effect", "One effect for every profile; each profile keeps its own colors.");
    let names: Vec<&str> = model::LED_CHOICES.iter().map(|(_, n, _)| *n).collect();
    let effect = combo_row("Lighting effect", model::LED_CHOICES[0].2, &names);
    g.add(&effect);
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
    g.add(&speed.row);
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
    let custom = group("Lights", "Click a light to select it; Ctrl+click adds more.");
    custom.add(&rings_box);
    let sel_g = group("Color of the selected lights", "Select one or more lights first.");
    let p = page.clone();
    let sel_btn = crate::wheel::ColourPick::new("Color of the selected lights", move || p.live());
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
        let (page, effect2) = (page.clone(), effect.clone());
        let (dr, hr, sr) = (dyn_g.clone(), hot_g.clone(), speed.row.clone());
        let (sg, cu, tl) = (sel_g.clone(), custom.clone(), tools.clone());
        let update = move || {
            let e = model::LED_CHOICES.get(effect2.selected() as usize).map(|(e, _, _)| *e);
            let is = |x: LedEffect| e == Some(x);
            dr.set_visible(is(LedEffect::Dynamic));
            hr.set_visible(is(LedEffect::Hotwheel));
            sr.set_visible(is(LedEffect::Hotwheel));
            sg.set_visible(is(LedEffect::Custom));
            cu.set_visible(is(LedEffect::Custom));
            tl.set_visible(is(LedEffect::Custom));
            effect2.set_subtitle(model::LED_CHOICES.get(effect2.selected() as usize).map_or("", |c| c.2));
        };
        let u = update.clone();
        effect.connect_selected_notify(move |_| {
            u();
            page.mark();
        });
        update();
    }

    let (e1, e2) = (effect.clone(), effect);
    let (db1, dbb1, hb1, hbb1, sp1, rg1) =
        (dyn_btn.clone(), dyn_bg_btn.clone(), hot_btn.clone(), hot_bg_btn.clone(), speed.clone(), rings.clone());
    let (db2, dbb2, hb2, hbb2, sp2, rg2) = (dyn_btn, dyn_bg_btn, hot_btn, hot_bg_btn, speed, rings);
    let (br1, br2) = (bright.clone(), bright);
    // What the page would write.
    let current = Rc::new(move || {
        model::Lighting {
            dynamic: (db2.rgb(), dbb2.rgb()),
            hotwheel: (hb2.rgb(), hbb2.rgb()),
            speed: sp2.get(),
            single: rg2.colours(),
        }
        .scaled(br2.get().max(1), 255)
    });
    let (current1, filled) = (current.clone(), Cell::new(false));
    page.set_hooks(
        move |ctl| {
            let cur = model::shown_effect(*ctl.led.borrow());
            set_combo_by_value(&e1, &model::LED_CHOICES.iter().map(|(e, n, _)| (*e, *n)).collect::<Vec<_>>(), cur);
            if let Some(p) = ctl.profile.borrow().as_ref() {
                // The colour buttons show full-brightness colours, the slider the brightness.
                let dim = model::Lighting::of(p);
                // The page's own write coming back: the wheels know the colours better than the
                // controller, which has only their dimmed, rounded values.
                if filled.replace(true) && current1() == dim {
                    e1.notify("selected");
                    return;
                }
                let v = model::brightness_shown(&dim);
                let l = dim.scaled(255, v);
                br1.set(f64::from(v));
                db1.set(l.dynamic.0, false);
                dbb1.set(l.dynamic.1, false);
                hb1.set(l.hotwheel.0, false);
                hbb1.set(l.hotwheel.1, false);
                sp1.set(f64::from(l.speed));
                rg1.set_colours(l.single);
            }
            e1.notify("selected");
        },
        move |ctl| {
            let eff = model::LED_CHOICES.get(e2.selected() as usize).map_or(LedEffect::Off, |(e, _, _)| *e);
            let l = current();
            let patch = match ctl.profile.borrow().as_ref() {
                Some(p) => model::lighting_change(p, &l),
                None => Some(model::lighting_patch(&l)),
            };
            let mut cmds: Vec<_> = patch.iter().map(|p| commands::settings_set(CURRENT_SLOT, p)).collect();
            if eff != model::shown_effect(*ctl.led.borrow()) {
                cmds.push(commands::led_set(eff));
            }
            Ok(cmds)
        },
    );
    columns(
        &[g.upcast_ref(), sel_g.upcast_ref()],
        &[dyn_g.upcast_ref(), hot_g.upcast_ref(), custom.upcast_ref(), tools.upcast_ref()],
    )
}

// ---------------------------------------------------------------------------------------------
// Motion

/// The target chosen in the "Steers" combo, whose list depends on the switch ([`model::target_choices`]).
fn motion_target(row: &adw::ComboRow, on: bool) -> MotionTarget {
    model::target_choices(on).get(row.selected() as usize).map_or(MotionTarget::Off, |c| c.0)
}

/// Rebuilds the "Steers" list for the switch state and selects `t` (the first entry if it is not offered).
fn show_motion_target(row: &adw::ComboRow, on: bool, t: MotionTarget) {
    let names: Vec<&str> = model::target_choices(on).iter().map(|(_, n)| *n).collect();
    row.set_model(Some(&gtk::StringList::new(&names)));
    set_combo_by_value(row, model::target_choices(on), t);
}

fn motion(ctl: &Rc<Ctl>) -> gtk::Widget {
    let page = EditPage::new(ctl, "motion");
    // The picture marks the stick that follows the tilt.
    let (card, art) = art_card(ctl);

    let g = group("Motion control", "Each profile has its own motion settings.");
    let on = switch_row("Use motion control", "Steer a stick by tilting the controller.");
    let target = combo_row(
        "Steers",
        "The stick that follows the tilt.",
        &model::target_choices(false).iter().map(|(_, n)| *n).collect::<Vec<_>>(),
    );
    let method = combo_row(
        "Activation mode",
        "Hold the button or press it to toggle.",
        &model::METHOD_CHOICES.iter().map(|(_, n)| *n).collect::<Vec<_>>(),
    );
    let trig_labels = model::output_labels(model::TRIGGER_CHOICES);
    let button = combo_row("Activation button", "", &trig_labels.iter().map(String::as_str).collect::<Vec<_>>());
    let factory = model::default_slot(0).motion;
    let sens =
        ScaleRow::new(&page, "Sensitivity", "From 1 (least) to 10 (most).", 1.0, 10.0, plain_num, factory.sensitivity);
    let dead =
        ScaleRow::new(&page, "Dead zone", "Ignores small tilts. 0 to 100.", 0.0, 100.0, plain_num, factory.dead_zone);
    // "Steers" is covered by the switch (its factory value, Off, is only offered while the switch
    // is off) and the activation button's factory value (none) is not in its list: both stay unmarked.
    track_switch(&on, factory.enabled());
    track_combo(&method, model::METHOD_CHOICES.iter().position(|c| c.0 == factory.method).unwrap_or(0) as u32);
    g.add(&on);
    for r in [target.upcast_ref::<adw::ActionRow>(), method.upcast_ref(), button.upcast_ref(), &sens.row, &dead.row] {
        g.add(r);
        on.bind_property("active", r, "sensitive").sync_create().build();
    }

    let mark = |page: &Rc<EditPage>| {
        let p = page.clone();
        move || p.mark()
    };
    {
        let (m, t) = (mark(&page), target.clone());
        // "Off" is offered only while the switch is off; turning it on keeps the target or picks
        // the first real one.
        on.connect_active_notify(move |on| {
            let (now, was) = (on.is_active(), motion_target(&t, !on.is_active()));
            show_motion_target(&t, now, was);
            m();
        });
        let m = mark(&page);
        method.connect_selected_notify(move |_| m());
        let m = mark(&page);
        button.connect_selected_notify(move |_| m());
        let (m, art, on2) = (mark(&page), art, on.clone());
        target.connect_selected_notify(move |t| {
            let sticks: &[Button] = match motion_target(t, on2.is_active()) {
                MotionTarget::RightStick => &[Button::R3],
                MotionTarget::LeftStick => &[Button::L3],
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
            show_motion_target(&w1.1, m.enabled(), m.target);
            w1.1.notify("selected");
            set_combo_by_value(&w1.2, model::METHOD_CHOICES, m.method);
            w1.3.set_selected(model::TRIGGER_CHOICES.iter().position(|c| *c == m.button).unwrap_or(0) as u32);
            w1.4.set(f64::from(m.sensitivity.clamp(1, 10)));
            w1.5.set(f64::from(m.dead_zone.min(100)));
        },
        move |_| {
            let w = &w2;
            let target = motion_target(&w.1, w.0.is_active());
            let method = model::METHOD_CHOICES.get(w.2.selected() as usize).map_or(MotionMethod::None, |c| c.0);
            let button = model::TRIGGER_CHOICES.get(w.3.selected() as usize).copied().unwrap_or(Output::Disabled);
            if w.0.is_active() && target == MotionTarget::Off {
                return Err("Choose which stick motion control steers.".into());
            }
            Ok(vec![commands::settings_set(
                CURRENT_SLOT,
                &model::motion_patch(MotionSettings {
                    on: w.0.is_active(),
                    target,
                    method,
                    button,
                    sensitivity: w.4.get(),
                    dead_zone: w.5.get(),
                }),
            )])
        },
    );
    columns(&[g.upcast_ref()], &[card.upcast_ref()])
}

// ---------------------------------------------------------------------------------------------
// Maintenance: calibration and reset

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
    columns(&[g.upcast_ref()], &[g2.upcast_ref()])
}

fn reset_dialog(ctl: &Rc<Ctl>) {
    if !guarded(ctl) {
        return;
    }
    let c = ctl.clone();
    confirm_dialog(
        ctl,
        "Reset to defaults?",
        "Reset all profiles, macros, motion and lighting? Stick calibration is not changed. This cannot be undone.",
        "Reset",
        true,
        move || {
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
                    ctl.load(true);
                }
                Some(Err(e)) => ctl.toast_error(&e),
                None => {}
            });
        },
    );
}

// ---------------------------------------------------------------------------------------------
// Profiles

fn confirm_dialog(
    ctl: &Rc<Ctl>,
    heading: &str,
    body: &str,
    action: &str,
    destructive: bool,
    on_yes: impl Fn() + 'static,
) {
    let d = adw::MessageDialog::new(Some(&ctl.window), Some(heading), Some(body));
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
}

/// Runs a write from the Profiles or Macros page; refuses while another page has unsaved edits
/// (the reload after the write would drop them).
fn guarded(ctl: &Rc<Ctl>) -> bool {
    if ctl.any_dirty() {
        ctl.toast("Apply or revert your unsaved changes first.");
        return false;
    }
    true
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
    selected: gtk::Label,
    rename: gtk::Button,
    create: gtk::Button,
    activate: gtk::Button,
    copy: gtk::Button,
    keep: gtk::Button,
    delete: gtk::Button,
}

fn profiles(ctl: &Rc<Ctl>) -> gtk::Widget {
    let g = group(
        "Profiles",
        "The controller has three profile slots. Activate one here or with the profile button on the controller.",
    );
    // "No profile": the controller's own factory settings (no slot active).
    let none_row = plain_row(model::NO_PROFILE, "The controller's built-in mapping; none of your profiles is used.");
    let none_check = gtk::Image::from_icon_name("object-select-symbolic");
    none_check.set_tooltip_text(Some("Active on the controller"));
    none_check.update_property(&[gtk::accessible::Property::Label("Active on the controller")]);
    none_row.add_prefix(&none_check);
    let none_btn = gtk::Button::builder().label("Activate").valign(gtk::Align::Center).build();
    none_row.add_suffix(&none_btn);
    g.add(&none_row);
    {
        let c = Rc::downgrade(ctl);
        none_btn.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                c.activate(None);
            }
        });
    }
    let rows: Vec<Rc<ProfileRow>> = (0..3)
        .map(|i| {
            let row = plain_row(&format!("Profile {}", i + 1), "");
            row.set_activatable(true);
            let check = gtk::Image::from_icon_name("object-select-symbolic");
            check.set_tooltip_text(Some("Active on the controller"));
            check.update_property(&[gtk::accessible::Property::Label("Active on the controller")]);
            row.add_prefix(&check);
            let selected = gtk::Label::builder()
                .label("Editing")
                .css_classes(["dim-label", "caption"])
                .valign(gtk::Align::Center)
                .build();
            let rename = flat_button("document-edit-symbolic", "Rename profile");
            let copy = flat_button("edit-copy-symbolic", "Copy to another slot");
            let keep = flat_button("bookmark-new-symbolic", "Save to the library on this computer");
            let delete = flat_button("user-trash-symbolic", "Delete profile");
            let activate = gtk::Button::builder()
                .label("Activate")
                .valign(gtk::Align::Center)
                .tooltip_text("Make this the active profile on the controller")
                .build();
            let create = gtk::Button::builder()
                .label("Set up")
                .valign(gtk::Align::Center)
                .tooltip_text("Create this profile from the factory defaults")
                .build();
            for w in [
                selected.upcast_ref::<gtk::Widget>(),
                create.upcast_ref(),
                activate.upcast_ref(),
                rename.upcast_ref(),
                keep.upcast_ref(),
                copy.upcast_ref(),
                delete.upcast_ref(),
            ] {
                row.add_suffix(w);
            }
            g.add(&row);
            Rc::new(ProfileRow { row, check, selected, rename, create, activate, copy, keep, delete })
        })
        .collect();

    let lib = Library::new(ctl);
    for (i, r) in rows.iter().enumerate() {
        let (c, l) = (Rc::downgrade(ctl), lib.clone());
        r.keep.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                l.save_slot(&c, i);
            }
        });
        let c = Rc::downgrade(ctl);
        r.row.connect_activated(move |_| {
            if let Some(c) = c.upgrade() {
                c.select_slot(i);
            }
        });
        let c = Rc::downgrade(ctl);
        r.activate.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                c.activate(Some(i));
            }
        });
        let c = Rc::downgrade(ctl);
        r.create.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                create_profile(&c, i);
            }
        });
        let c = Rc::downgrade(ctl);
        r.rename.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                rename_dialog(&c, i);
            }
        });
        let c = Rc::downgrade(ctl);
        r.delete.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                delete_dialog(&c, i);
            }
        });
        let c = Rc::downgrade(ctl);
        r.copy.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                copy_dialog(&c, i);
            }
        });
    }

    // Hidden until the controller's list arrived: the rows' default state (every check, Set up and
    // Activate at once) is no state of any controller.
    g.set_visible(false);
    let (rows2, g2) = (rows, g.clone());
    ctl.listeners.borrow_mut().push(Box::new(move |ctl| {
        let list = ctl.list.borrow();
        let Some(l) = list.as_ref() else { return };
        g2.set_visible(true);
        let none_active = l.cur_slot >= 3;
        none_check.set_opacity(if none_active { 1.0 } else { 0.0 });
        // Opacity hides the check only visually; a screen reader must not announce it on inactive rows.
        none_check.update_state(&[gtk::accessible::State::Hidden(!none_active)]);
        none_btn.set_visible(!none_active);
        for (i, r) in rows2.iter().enumerate() {
            let s = l.slots.get(i);
            let valid = s.is_some_and(|s| s.valid);
            let name = s.and_then(|s| s.name.clone()).filter(|n| !n.is_empty());
            r.row.set_title(&model::slot_title(i, name.as_deref(), valid));
            let active = usize::from(l.cur_slot) == i;
            let macros = s.map_or(0, |s| s.macros);
            let mut parts = Vec::new();
            if active {
                parts.push("Active on the controller".to_owned());
            }
            if valid {
                parts.push(match macros {
                    0 => "No macros".to_owned(),
                    1 => "1 macro".to_owned(),
                    n => format!("{n} macros"),
                });
            } else {
                parts.push("Starts from the factory default when you set it up".to_owned());
            }
            r.row.set_subtitle(&parts.join(" \u{b7} "));
            r.check.set_opacity(if active { 1.0 } else { 0.0 });
            r.check.update_state(&[gtk::accessible::State::Hidden(!active)]);
            r.selected.set_visible(ctl.slot.get() == i);
            r.rename.set_sensitive(valid);
            r.copy.set_sensitive(valid);
            r.keep.set_sensitive(valid);
            r.keep.set_visible(valid);
            r.delete.set_sensitive(valid);
            r.create.set_visible(!valid);
            r.activate.set_visible(valid && !active);
            r.rename.set_visible(valid);
            r.copy.set_visible(valid);
            r.delete.set_visible(valid);
        }
    }));
    // The rows carry many buttons: side by side only where the profile names still fit on a line.
    columns_from(920.0, &[g.upcast_ref()], &[lib.group.upcast_ref()])
}

// ---------------------------------------------------------------------------------------------
// Profile library (#68): profiles kept on this computer, see `crate::library`.

struct Library {
    group: adw::PreferencesGroup,
    rows: RefCell<Vec<adw::ActionRow>>,
    /// Slot titles the "Put into" menus were built with.
    titles: RefCell<Vec<String>>,
}

fn slot_titles(ctl: &Ctl) -> Vec<String> {
    let list = ctl.list.borrow();
    (0..3)
        .map(|i| {
            let s = list.as_ref().and_then(|l| l.slots.get(i));
            model::slot_title(i, s.and_then(|s| s.name.as_deref()), s.is_some_and(|s| s.valid))
        })
        .collect()
}

fn today() -> String {
    glib::DateTime::now_local().ok().and_then(|d| d.format("%Y-%m-%d").ok()).map_or_else(String::new, |s| s.to_string())
}

impl Library {
    fn new(ctl: &Rc<Ctl>) -> Rc<Library> {
        let group = group(
            "Library",
            "Profiles saved on this computer. Put one into any slot whenever you need it; macros are not kept.",
        );
        let import = gtk::Button::builder()
            .label("Import…")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .tooltip_text("Add a profile file to the library")
            .build();
        group.set_header_suffix(Some(&import));
        let lib = Rc::new(Library { group, rows: RefCell::new(Vec::new()), titles: RefCell::new(Vec::new()) });
        let (c, l) = (Rc::downgrade(ctl), Rc::downgrade(&lib));
        import.connect_clicked(move |_| {
            if let (Some(c), Some(l)) = (c.upgrade(), l.upgrade()) {
                l.import(&c);
            }
        });
        lib.refresh(ctl);
        // Slot titles in the "Put into" menus follow the controller (rebuilt only when they change,
        // so the state polls do not close an open menu).
        let l = Rc::downgrade(&lib);
        ctl.listeners.borrow_mut().push(Box::new(move |ctl| {
            if let Some(l) = l.upgrade()
                && *l.titles.borrow() != slot_titles(ctl)
            {
                l.refresh(ctl);
            }
        }));
        lib
    }

    fn refresh(self: &Rc<Self>, ctl: &Rc<Ctl>) {
        for r in self.rows.borrow_mut().drain(..) {
            self.group.remove(&r);
        }
        let titles = slot_titles(ctl);
        let (entries, bad) = crate::library::list(&crate::library::dir());
        let mut rows = Vec::new();
        if entries.is_empty() {
            rows.push(plain_row("No saved profiles yet", "Use the save button of a profile to keep a copy here."));
        }
        for e in entries {
            let sub = e.saved.as_deref().map_or_else(String::new, |d| format!("Saved {d}"));
            let row = plain_row(&e.name(), &sub);
            let put = gtk::MenuButton::builder()
                .label("Put into")
                .valign(gtk::Align::Center)
                .tooltip_text("Write this profile into a slot of the controller")
                .build();
            let menu = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
            let pop = gtk::Popover::builder().child(&menu).build();
            put.set_popover(Some(&pop));
            for (slot, title) in titles.iter().enumerate() {
                let b = gtk::Button::builder().label(title).css_classes(["flat"]).build();
                let (c, e, pop) = (Rc::downgrade(ctl), e.clone(), pop.clone());
                b.connect_clicked(move |_| {
                    pop.popdown();
                    if let Some(c) = c.upgrade() {
                        put_into(&c, &e, slot);
                    }
                });
                menu.append(&b);
            }
            let export = flat_button("document-send-symbolic", "Export to a file");
            let rename = flat_button("document-edit-symbolic", "Rename");
            let delete = flat_button("user-trash-symbolic", "Delete from the library");
            row.add_suffix(&put);
            row.add_suffix(&export);
            row.add_suffix(&rename);
            row.add_suffix(&delete);
            let (c, e2) = (Rc::downgrade(ctl), e.clone());
            export.connect_clicked(move |_| {
                if let Some(c) = c.upgrade() {
                    export_entry(&c, &e2);
                }
            });
            let (c, l, e2) = (Rc::downgrade(ctl), Rc::downgrade(self), e.clone());
            rename.connect_clicked(move |_| {
                if let (Some(c), Some(l)) = (c.upgrade(), l.upgrade()) {
                    l.rename(&c, &e2);
                }
            });
            let (c, l, e2) = (Rc::downgrade(ctl), Rc::downgrade(self), e);
            delete.connect_clicked(move |_| {
                if let (Some(c), Some(l)) = (c.upgrade(), l.upgrade()) {
                    l.delete(&c, &e2);
                }
            });
            rows.push(row);
        }
        if bad > 0 {
            rows.push(plain_row(
                &format!("{bad} file(s) in the library folder could not be read"),
                &crate::library::dir().display().to_string(),
            ));
        }
        for r in &rows {
            self.group.add(r);
        }
        *self.rows.borrow_mut() = rows;
        *self.titles.borrow_mut() = titles;
    }

    fn save_slot(self: &Rc<Self>, ctl: &Rc<Ctl>, slot: usize) {
        let l = self.clone();
        ctl.run("Reading the profile", vec![commands::profile_get(slot)], true, move |ctl, res| {
            let s = match res.into_iter().next() {
                Some(Ok(v)) => commands::parse_profile_get(&v),
                Some(Err(e)) => return ctl.toast_error(&e),
                None => return,
            };
            let s = match s {
                Ok(s) => s,
                Err(m) => return ctl.toast(&m),
            };
            match crate::library::save(&crate::library::dir(), &s, &today()) {
                Ok(_) => {
                    let name = s.name.text().unwrap_or_default();
                    ctl.toast(&format!("Saved \"{name}\" to the library."));
                    l.refresh(ctl);
                }
                Err(m) => ctl.toast(&m),
            }
        });
    }

    fn import(self: &Rc<Self>, ctl: &Rc<Ctl>) {
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Profile files (.json)"));
        filter.add_pattern("*.json");
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder().title("Import a profile").filters(&filters).build();
        let (c, l) = (ctl.clone(), self.clone());
        dialog.open(Some(&ctl.window), gtk::gio::Cancellable::NONE, move |res| {
            let Ok(file) = res else { return };
            let text = match file.load_contents(gtk::gio::Cancellable::NONE) {
                Ok((b, _)) => String::from_utf8_lossy(&b).into_owned(),
                Err(e) => return c.toast(&format!("Could not read the file: {e}")),
            };
            match crate::library::import(&crate::library::dir(), &text, &today()) {
                Ok(_) => {
                    c.toast("Profile added to the library.");
                    l.refresh(&c);
                }
                Err(m) => c.toast(&m),
            }
        });
    }

    fn rename(self: &Rc<Self>, ctl: &Rc<Ctl>, e: &crate::library::Entry) {
        let entry = gtk::Entry::builder().text(e.name()).max_length(16).activates_default(true).build();
        entry.update_property(&[gtk::accessible::Property::Label("Profile name")]);
        let d = adw::MessageDialog::new(
            Some(&ctl.window),
            Some("Rename saved profile"),
            Some("Names have up to 16 characters."),
        );
        d.set_extra_child(Some(&entry));
        d.add_response("cancel", "Cancel");
        d.add_response("rename", "Rename");
        d.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("rename"));
        d.set_close_response("cancel");
        let (c, l, e) = (ctl.clone(), self.clone(), e.clone());
        d.connect_response(None, move |_, r| {
            if r != "rename" {
                return;
            }
            match crate::library::rename(&e, &entry.text()) {
                Ok(()) => l.refresh(&c),
                Err(m) => c.toast(&m),
            }
        });
        d.present();
    }

    fn delete(self: &Rc<Self>, ctl: &Rc<Ctl>, e: &crate::library::Entry) {
        let (c, l, e) = (ctl.clone(), self.clone(), e.clone());
        confirm_dialog(
            ctl,
            &format!("Delete \"{}\" from the library?", e.name()),
            "The file moves to the trash. Profiles on the controller are not touched.",
            "Delete",
            true,
            move || {
                let f = gtk::gio::File::for_path(&e.path);
                // No permanent delete as a fallback: the dialog promised the trash.
                if let Err(err) = f.trash(gtk::gio::Cancellable::NONE) {
                    c.toast(&format!("Could not move {} to the trash: {err}", e.path.display()));
                }
                l.refresh(&c);
            },
        );
    }
}

/// Writes a library profile into a slot (asks first if the slot holds a profile).
fn put_into(ctl: &Rc<Ctl>, e: &crate::library::Entry, slot: usize) {
    if !guarded(ctl) {
        return;
    }
    let profile = crate::library::for_slot(e);
    let name = e.name();
    let write = {
        let c = ctl.clone();
        move || {
            let name = name.clone();
            c.run("Writing the profile", vec![commands::profile_set(slot, &profile)], true, move |ctl, res| {
                if report(ctl, &res, &format!("\"{name}\" is now profile {}.", slot + 1)) {
                    ctl.load(false);
                }
            });
        }
    };
    let (valid, title) = {
        let list = ctl.list.borrow();
        let s = list.as_ref().and_then(|l| l.slots.get(slot));
        let valid = s.is_some_and(|s| s.valid);
        (valid, model::slot_title(slot, s.and_then(|s| s.name.as_deref()), valid))
    };
    if valid {
        confirm_dialog(
            ctl,
            &format!("Replace \"{title}\"?"),
            &format!(
                "Everything this slot holds is replaced by \"{}\". Its macros stay on the controller but are no longer bound. Save it to the library first if you want to keep it.",
                e.name()
            ),
            "Replace",
            true,
            write,
        );
    } else {
        write();
    }
}

fn export_entry(ctl: &Rc<Ctl>, e: &crate::library::Entry) {
    let name = e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "profile.json".into());
    let dialog = gtk::FileDialog::builder().title("Export the profile").initial_name(name).build();
    let (c, e) = (ctl.clone(), e.clone());
    dialog.save(Some(&ctl.window), gtk::gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else { return };
        let Some(path) = file.path() else { return c.toast("Can only export to a local folder.") };
        let text = crate::library::to_text(&e.slot, e.saved.as_deref());
        match std::fs::write(&path, text) {
            Ok(()) => c.toast("Profile exported."),
            Err(err) => c.toast(&format!("Could not export: {err}")),
        }
    });
}

/// Writes the factory default profile into an empty slot.
fn create_profile(ctl: &Rc<Ctl>, slot: usize) {
    if !guarded(ctl) {
        return;
    }
    let cmd = commands::profile_set(slot, &model::default_slot(slot));
    ctl.run("Creating the profile", vec![cmd], true, move |ctl, res| {
        if report(ctl, &res, &format!("Profile {} created.", slot + 1)) {
            ctl.load(false);
        }
    });
}

fn rename_dialog(ctl: &Rc<Ctl>, slot: usize) {
    if !guarded(ctl) {
        return;
    }
    let cur =
        ctl.list.borrow().as_ref().and_then(|l| l.slots.get(slot)).and_then(|s| s.name.clone()).unwrap_or_default();
    let entry = gtk::Entry::builder().text(&cur).max_length(16).activates_default(true).build();
    entry.update_property(&[gtk::accessible::Property::Label("Profile name")]);
    let d = adw::MessageDialog::new(Some(&ctl.window), Some("Rename profile"), Some("Names have up to 16 characters."));
    d.set_extra_child(Some(&entry));
    d.add_response("cancel", "Cancel");
    d.add_response("rename", "Rename");
    d.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("rename"));
    d.set_close_response("cancel");
    let c = ctl.clone();
    d.connect_response(None, move |_, r| {
        if r != "rename" {
            return;
        }
        let text = entry.text().to_string();
        if Name::new(&text).is_err() {
            return c.toast("The name is too long: at most 16 characters.");
        }
        c.run("Renaming", vec![commands::settings_set(slot, &model::name_patch(&text))], true, |ctl, res| {
            if report(ctl, &res, "Profile renamed.") {
                ctl.load(false);
            }
        });
    });
    d.present();
}

fn delete_dialog(ctl: &Rc<Ctl>, slot: usize) {
    if !guarded(ctl) {
        return;
    }
    let c = ctl.clone();
    let is_active = ctl.list.borrow().as_ref().is_some_and(|l| usize::from(l.cur_slot) == slot);
    let body = if is_active {
        format!(
            "The profile and its settings are erased from the controller. It is the active profile, so the controller switches to \"{}\". This cannot be undone.",
            model::NO_PROFILE
        )
    } else {
        "The profile and its settings are erased from the controller. This cannot be undone.".to_owned()
    };
    // The heading names the profile as the lists do ("Profile 1: GTA"), not only its number.
    let title = {
        let list = ctl.list.borrow();
        let s = list.as_ref().and_then(|l| l.slots.get(slot));
        model::slot_title(slot, s.and_then(|s| s.name.as_deref()), true)
    };
    confirm_dialog(ctl, &format!("Delete \"{title}\"?"), &body, "Delete", true, move || {
        c.run("Deleting", vec![commands::profile_delete(slot)], true, |ctl, res| {
            if report(ctl, &res, "Profile deleted.") {
                ctl.load(true);
            }
        });
    });
}

fn copy_dialog(ctl: &Rc<Ctl>, src: usize) {
    if !guarded(ctl) {
        return;
    }
    let targets: Vec<usize> = (0..3).filter(|i| *i != src).collect();
    let titles: Vec<String> = targets
        .iter()
        .map(|i| {
            let s = ctl.list.borrow().as_ref().and_then(|l| l.slots.get(*i).cloned());
            model::slot_title(*i, s.as_ref().and_then(|s| s.name.as_deref()), s.as_ref().is_some_and(|s| s.valid))
        })
        .collect();
    let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
    let combo = combo_row("Copy to profile", "", &refs);
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    list.append(&combo);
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
                    ctl.load(false);
                }
            });
        });
    });
    d.present();
}

// ---------------------------------------------------------------------------------------------
// Macros

fn macros(ctl: &Rc<Ctl>) -> gtk::Widget {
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
            if let Some(c) = c.upgrade().filter(guarded) {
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
                    if let Some(c) = c.upgrade().filter(guarded) {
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
                    "{} \u{b7} starts with {} \u{b7} repeats {}\u{d7}",
                    if r.max_steps == 1 { "1 step".to_owned() } else { format!("{} steps", r.max_steps) },
                    model::output_label(r.key_map),
                    r.cycles_num.max(1)
                ),
            );
            let buttons = [
                ("document-edit-symbolic", "Edit the macro", edit_macro as fn(&Rc<Ctl>, usize)),
                ("document-save-symbolic", "Save the macro as a file", export_macro),
                ("user-trash-symbolic", "Delete the macro", delete_macro),
            ];
            for (icon, tip, run) in buttons {
                let b = flat_button(icon, tip);
                row.add_suffix(&b);
                let c = Rc::downgrade(ctl);
                b.connect_clicked(move |_| {
                    if let Some(c) = c.upgrade().filter(guarded) {
                        run(&c, i);
                    }
                });
            }
            g.add(&row);
            shown.borrow_mut().push(row);
        }
    }));
    columns(&[g_list.upcast_ref()], &[g2.upcast_ref()])
}

/// Reads macro `index` of the edited profile (its steps are not part of the profile) for `then`.
fn read_macro(ctl: &Rc<Ctl>, index: usize, then: impl FnOnce(&Rc<Ctl>, Draft) + 'static) {
    let cmds = vec![commands::macro_read(ctl.slot.get(), index)];
    ctl.run("Reading the macro", cmds, true, move |ctl, res| {
        let steps = match res.into_iter().next() {
            Some(Ok(v)) => match commands::parse_macro_steps(&v) {
                Ok(s) => s,
                Err(m) => return ctl.toast(&m),
            },
            Some(Err(e)) => return ctl.toast_error(&e),
            None => return,
        };
        let Some(r) = ctl.profile.borrow().as_ref().map(|p| p.macros.records[index]) else { return };
        let draft = Draft {
            index: Some(index),
            name: r.name.text().unwrap_or_default(),
            trigger: Some(r.key_map),
            file: MacroFile { cycles: r.cycles_num, interval_ms: r.interval_ms, steps },
        };
        then(ctl, draft);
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
    read_macro(ctl, index, |ctl, draft| {
        let name = if draft.name.is_empty() { "macro" } else { &draft.name };
        let dialog = gtk::FileDialog::builder()
            .title("Save the macro")
            .initial_name(format!("{}.ini", name.replace('/', "-")))
            .build();
        let c = ctl.clone();
        dialog.save(Some(&ctl.window), gtk::gio::Cancellable::NONE, move |res| {
            let Ok(file) = res else { return };
            let Some(path) = file.path() else { return c.toast("Can only save to a local folder.") };
            match std::fs::write(&path, draft.file.to_ini()) {
                Ok(()) => c.toast("Macro saved as a file."),
                Err(err) => c.toast(&format!("Could not save the file: {err}")),
            }
        });
    });
}

fn delete_macro(ctl: &Rc<Ctl>, index: usize) {
    // The edited profile can change while the dialog is open (its button on the controller).
    let (c, slot) = (ctl.clone(), ctl.slot.get());
    let name = ctl.profile.borrow().as_ref().and_then(|p| p.macros.records[index].name.text()).unwrap_or_default();
    let name = if name.is_empty() { format!("Macro {}", index + 1) } else { name };
    confirm_dialog(
        ctl,
        &format!("Delete \"{name}\"?"),
        &format!("The macro is removed from profile {}. Save it as a file first if you want to keep it.", slot + 1),
        "Delete",
        true,
        move || {
            let cmds = vec![commands::macro_delete(slot, index)];
            c.run("Deleting the macro (this takes a few seconds)", cmds, true, |ctl, res| {
                report(ctl, &res, "Macro deleted.");
                ctl.load(false);
            });
        },
    );
}

fn choose_macro_file(ctl: &Rc<Ctl>) {
    if macro_editor::free_index(ctl).is_none() {
        return ctl.toast("This profile already has four macros. Delete one first.");
    }
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Macro files (.ini)"));
    filter.add_pattern("*.ini");
    filter.add_pattern("*.INI");
    let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder().title("Choose a macro file").filters(&filters).build();
    let c = ctl.clone();
    dialog.open(Some(&ctl.window), gtk::gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else { return };
        let stem =
            file.basename().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_default();
        let bytes = match file.load_contents(gtk::gio::Cancellable::NONE) {
            Ok((b, _)) => b,
            Err(e) => return c.toast(&format!("Could not read the file: {e}")),
        };
        match MacroFile::parse_ini(&bytes) {
            Ok(m) if m.steps.is_empty() => c.toast("This macro file has no steps."),
            Ok(file) => {
                let name = stem.chars().take(16).collect();
                macro_editor::open(&c, Draft { index: None, name, trigger: None, file });
            }
            Err(e) => c.toast(&format!("This is not a macro file: {e}")),
        }
    });
}
