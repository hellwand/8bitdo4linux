//! The macro editor: a window with the steps on the left, the macro's settings and the selected
//! step on the right. Steps are added by hand or recorded from the controller's live input.

use crate::client::{self, InputSample, InputWatch};
use crate::commands;
use crate::device::{Ctl, Target, plain_row};
use crate::library::{self, Macro};
use crate::macro_library::{self, MacroLibrary};
use crate::macro_steps::{self as steps, DIRECTIONS, KEYS, Recorder, key_bit};
use crate::model;
use crate::pages::{combo_row, flat_button, group, toggles};
use adw::prelude::*;
use eightbitdo_proto::macros::{MAX_STEPS, MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{ENDLESS, MACROS_PER_SLOT, MacroRecord, Output, Slot, is_endless};
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// What the editor starts from.
pub struct Draft {
    /// The macro being edited, or `None` for a new one.
    pub index: Option<usize>,
    pub name: String,
    pub trigger: Option<Output>,
    pub file: MacroFile,
}

impl Draft {
    pub fn new_macro() -> Draft {
        Draft {
            index: None,
            name: String::new(),
            trigger: None,
            file: MacroFile { cycles: 1, interval_ms: 0, steps: Vec::new() },
        }
    }
}

/// Where a new macro goes: the first free place of the edited profile. An incomplete macro keeps its
/// place, it can be written again.
pub fn free_index(ctl: &Ctl) -> Option<usize> {
    let prof = ctl.profile.borrow();
    let Some(p) = prof.as_ref() else { return Some(0) };
    (0..MACROS_PER_SLOT).find(|i| macro_at(p, *i).is_none())
}

/// The macro in a place of the profile, also an incomplete one.
fn macro_at(p: &Slot, index: usize) -> Option<MacroRecord> {
    let (used, incomplete) = (p.macros.used(), p.macros.incomplete());
    used.iter().chain(&incomplete).find(|(i, _)| *i == index).map(|(_, r)| **r)
}

/// Is `now` still the profile `was` that the macro in place `index` was made for? A slot may hold another
/// one after the controller was away. `tried`: what earlier attempts to save have maybe left there.
fn same_profile(was: &Slot, now: &Slot, index: usize, tried: &[MacroUpload]) -> bool {
    let own = macro_at(now, index);
    let left = |up: &MacroUpload| {
        own.is_none_or(|r| {
            let complete = (usize::from(r.max_steps), r.key_map) == (up.file.steps.len(), up.trigger);
            r.name.text().as_deref() == Some(&up.name) && (r.is_incomplete() || complete)
        })
    };
    was.name == now.name
        && (0..MACROS_PER_SLOT).filter(|i| *i != index).all(|i| macro_at(was, i) == macro_at(now, i))
        && (own == macro_at(was, index) || tried.iter().any(left))
}

pub const FULL: &str = "This profile already has four macros. Delete one first.";

/// Milliseconds between the rounds of a macro that repeats without end, the vendor app's default. Without a
/// pause a game may not see that a button was released in between.
const ENDLESS_PAUSE: f64 = 30.0;

/// Where the macro is saved.
#[derive(Clone)]
enum Goal {
    /// The profile of a page.
    Profile(Rc<Ctl>),
    /// The macros on this computer: a new one, or this one again.
    Library(Rc<MacroLibrary>, Option<Macro>),
}

const GONE: &str =
    "the controller is not connected. Connect it and choose Save again, or save the macro to this computer.";

struct Editor {
    goal: Goal,
    win: adw::Window,
    /// The profile as it was on opening.
    profile: Option<Slot>,
    /// The entries of `trigger`.
    choices: Vec<Output>,
    index: usize,
    own: Option<usize>,
    steps: RefCell<Vec<MacroStep>>,
    selected: Cell<Option<usize>>,
    changed: Cell<bool>,
    /// Set while the widgets are filled from the data: their signals are no edits then.
    filling: Cell<bool>,
    name: adw::EntryRow,
    trigger: adw::ComboRow,
    endless: adw::SwitchRow,
    repeat: adw::SpinRow,
    /// What the macro had on opening: several numbers mean without end, and the one it has stays.
    cycles: u32,
    interval: adw::SpinRow,
    list: gtk::ListBox,
    /// The rows with their number labels.
    rows: RefCell<Vec<(adw::ActionRow, gtk::Label)>>,
    empty: gtk::Label,
    list_group: adw::PreferencesGroup,
    detail: adw::PreferencesGroup,
    ms: adw::SpinRow,
    keys: Vec<gtk::ToggleButton>,
    triggers: [gtk::ToggleButton; 2],
    sticks: [adw::ComboRow; 2],
    save: gtk::Button,
    add: gtk::Button,
    record: gtk::ToggleButton,
    problem: gtk::Label,
    /// Shown when the macro could not be saved to its profile: the steps must not be lost.
    keep: gtk::Button,
    /// The attempts to save it to the controller. All of them: the last one may not have got there.
    tried: RefCell<Vec<MacroUpload>>,
    recording: RefCell<Option<Recording>>,
}

struct Recording {
    /// Keeps the live input coming.
    _watch: InputWatch,
    rec: Recorder,
    /// Since when the newest step runs.
    since: Instant,
    /// Counts up the time of the newest step.
    clock: glib::SourceId,
    /// Gone with the recording: its samples may still be on their way when the next one starts.
    _alive: Rc<()>,
}

/// Opens the editor over the main window (`None` if the profile has no room for a new macro).
pub fn open(ctl: &Rc<Ctl>, draft: Draft) -> Option<adw::Window> {
    let Some(index) = draft.index.or_else(|| free_index(ctl)) else {
        ctl.toast(FULL);
        return None;
    };
    Some(open_for(Goal::Profile(ctl.clone()), index, draft))
}

/// Opens the editor for a macro on this computer, or a new one. It has no start button there.
pub fn open_library(lib: &Rc<MacroLibrary>, m: Option<Macro>) -> adw::Window {
    let draft = match &m {
        Some(m) => Draft { index: Some(0), name: m.name.clone(), trigger: None, file: m.file.clone() },
        None => Draft::new_macro(),
    };
    open_for(Goal::Library(lib.clone(), m), 0, draft)
}

fn open_for(goal: Goal, index: usize, draft: Draft) -> adw::Window {
    // Which profile the macro goes to: the main window behind the editor is easy to overlook.
    let (parent, profile, place) = match &goal {
        Goal::Profile(c) => (&c.window, c.profile.borrow().clone(), format!("in {}", c.title())),
        Goal::Library(l, _) => (&l.window, None, "on this computer".to_owned()),
    };
    let win = adw::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(if draft.index.is_some() { "Edit macro" } else { "New macro" })
        .default_width(860)
        .default_height(800)
        .width_request(360)
        .height_request(300)
        .build();
    let header = adw::HeaderBar::builder().show_end_title_buttons(false).show_start_title_buttons(false).build();
    let cancel = gtk::Button::builder().label("Cancel").build();
    let save = gtk::Button::builder().label("Save").css_classes(["suggested-action"]).build();
    header.set_title_widget(Some(&adw::WindowTitle::new(&win.title().unwrap_or_default(), &place)));
    header.pack_start(&cancel);
    header.pack_end(&save);

    let settings = group("Macro", "");
    let name = adw::EntryRow::builder().title("Name").use_markup(false).text(&draft.name).build();
    let free = |o: &Output| profile.as_ref().is_none_or(|p| steps::trigger_taken(p, *o, None).is_none());
    let first = draft.trigger.unwrap_or_else(|| {
        let paddles = [Output::P1, Output::P2, Output::P3, Output::P4];
        paddles.iter().chain(model::TRIGGER_CHOICES).copied().find(free).unwrap_or(Output::P1)
    });
    let mut choices = vec![Output::Disabled];
    choices.extend(model::TRIGGER_CHOICES);
    if !choices.contains(&first) {
        choices.push(first); // set by the vendor app or the CLI: keep it
    }
    let mut labels = model::output_labels(&choices);
    labels[0] = "No button".to_owned();
    let trigger = combo_row(
        "Starts with",
        "The button that plays the macro.",
        &labels.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    trigger.set_selected(choices.iter().position(|o| *o == first).unwrap_or(0) as u32);
    let spin = |title: &str, subtitle: &str, min: f64, max: f64, step: f64| {
        let r = adw::SpinRow::with_range(min, max, step);
        r.set_use_markup(false);
        r.set_title(title);
        r.set_subtitle(subtitle);
        r
    };
    let cycles = draft.file.cycles;
    // Its steps are replaced on the controller while it may be playing them.
    let playing = is_endless(cycles)
        && draft.index.is_some()
        && matches!(&goal, Goal::Profile(c) if matches!(c.target, Target::Slot(_)));
    let endless = adw::SwitchRow::builder()
        .title("Repeat until the button is pressed again")
        .subtitle(if playing {
            "Press the button again to stop it. If it is playing now, stop it before you save."
        } else {
            "Press the button again to stop it."
        })
        .active(is_endless(cycles))
        .build();
    let repeat = spin("Repeat", "How often it plays per press.", 1.0, 255.0, 1.0);
    if !is_endless(cycles) {
        repeat.set_value(f64::from(cycles));
    }
    endless.bind_property("active", &repeat, "sensitive").sync_create().invert_boolean().build();
    // A file may hold more than the editor offers: keep it.
    let pause = f64::from(draft.file.interval_ms);
    let interval = spin("Pause between repeats", "In milliseconds.", 0.0, pause.max(60_000.0), 10.0);
    interval.set_value(pause);
    let rows: [&gtk::Widget; 5] =
        [name.upcast_ref(), trigger.upcast_ref(), endless.upcast_ref(), repeat.upcast_ref(), interval.upcast_ref()];
    for r in rows {
        settings.add(r);
    }
    trigger.set_visible(matches!(goal, Goal::Profile(_)));

    let list_group = group("Steps", "");
    let buttons = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
    let record = gtk::ToggleButton::builder()
        .label("Record")
        .tooltip_text("Record from the controller: every press and its length becomes a step")
        .build();
    let add = gtk::Button::builder().label("Add step").build();
    buttons.append(&record);
    buttons.append(&add);
    list_group.set_header_suffix(Some(&buttons));
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::Single).build();
    let empty = gtk::Label::builder()
        .label("Choose Record and press buttons on the controller, or add steps by hand.")
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["dim-label"])
        .margin_top(24)
        .margin_bottom(24)
        .build();
    list_group.add(&empty);

    let detail = group("Selected step", "What is held down, and for how long.");
    let ms = spin("Length", "In milliseconds.", 1.0, 65_535.0, 10.0);
    detail.add(&ms);
    let labels: Vec<&str> = KEYS.iter().map(|(_, n)| *n).chain(["LT", "RT"]).collect();
    let (flow, mut keys) = toggles(&labels);
    let triggers = keys.split_off(KEYS.len()).try_into().expect("LT and RT");
    detail.add(&flow);
    let sticks = ["Left stick", "Right stick"].map(|t| {
        let r = combo_row(t, "", &DIRECTIONS.map(|(_, n)| n));
        detail.add(&r);
        r
    });

    let problem =
        gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["error"]).margin_start(12).margin_end(12).build();
    let keep = gtk::Button::builder()
        .label("Save to this computer")
        .halign(gtk::Align::Start)
        .margin_start(12)
        .visible(false)
        .build();
    let side = |ws: &[&gtk::Widget]| {
        let b = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(12)
            .margin_bottom(18)
            .margin_start(12)
            .margin_end(12)
            .build();
        ws.iter().for_each(|w| b.append(*w));
        gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .vexpand(true)
            .child(&b)
            .build()
    };
    let body = gtk::Box::builder().homogeneous(true).build();
    // Stop has to stay in reach while the list follows the recording: only the list scrolls.
    let left = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    list_group.set_margin_top(12);
    list_group.set_margin_start(12);
    list_group.set_margin_end(12);
    left.append(&list_group);
    left.append(&side(&[list.upcast_ref()]));
    body.append(&left);
    body.append(&side(&[problem.upcast_ref(), keep.upcast_ref(), settings.upcast_ref(), detail.upcast_ref()]));
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&body));
    win.set_content(Some(&toolbar));
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        720.0,
        adw::LengthUnit::Sp,
    ));
    narrow.add_setter(&body, "orientation", Some(&gtk::Orientation::Vertical.to_value()));
    win.add_breakpoint(narrow);

    let e = Rc::new(Editor {
        goal,
        win: win.clone(),
        profile,
        choices,
        index,
        own: draft.index,
        steps: RefCell::new(draft.file.steps),
        selected: Cell::new(None),
        changed: Cell::new(false),
        filling: Cell::new(false),
        name,
        trigger,
        endless,
        repeat,
        cycles,
        interval,
        list,
        rows: RefCell::default(),
        empty,
        list_group,
        detail,
        ms,
        keys,
        triggers,
        sticks,
        save,
        add,
        record,
        problem,
        keep,
        tried: RefCell::default(),
        recording: RefCell::new(None),
    });
    e.connect();
    cancel.connect_clicked({
        let w = win.clone();
        move |_| w.close()
    });
    e.rebuild(if e.steps.borrow().is_empty() { None } else { Some(0) });
    // The window keeps the editor alive.
    let keep = RefCell::new(Some(e.clone()));
    win.connect_close_request(move |_| {
        let Some(e) = keep.borrow().clone() else { return glib::Propagation::Proceed };
        if e.changed.get() {
            e.ask_discard();
            return glib::Propagation::Stop;
        }
        e.recording.borrow_mut().take();
        keep.borrow_mut().take();
        glib::Propagation::Proceed
    });
    win.present();
    win
}

/// Screenshot helper: the editor with a few steps.
pub fn open_demo(ctl: &Rc<Ctl>, name: &str) -> Option<adw::Window> {
    let step = |ms, keys, left_joy| MacroStep { keys, left_joy, ..steps::idle_step(ms) };
    let (a, x) = (key_bit(Output::A), key_bit(Output::X));
    let mut steps = vec![step(60, a, 0x007F), step(40, 0, 0x007F), step(60, a, 0x007F), step(120, 0, steps::CENTRE)];
    steps.push(step(250, x | key_bit(Output::Rb), 0x7FFF));
    let file = MacroFile { cycles: 1, interval_ms: 0, steps };
    open(ctl, Draft { index: None, name: name.to_owned(), trigger: None, file })
}

impl Editor {
    fn connect(self: &Rc<Self>) {
        let edit = |e: &Rc<Editor>| {
            let w = Rc::downgrade(e);
            move || {
                if let Some(e) = w.upgrade() {
                    e.edited();
                }
            }
        };
        let f = edit(self);
        self.name.connect_changed(move |_| f());
        let f = edit(self);
        self.trigger.connect_selected_notify(move |_| f());
        let w = Rc::downgrade(self);
        self.endless.connect_active_notify(move |r| {
            let Some(e) = w.upgrade() else { return };
            if r.is_active() && e.interval.value() == 0.0 {
                e.interval.set_value(ENDLESS_PAUSE);
            }
            e.edited();
        });
        for r in [&self.repeat, &self.interval] {
            let f = edit(self);
            r.connect_value_notify(move |_| f());
        }

        let step = |e: &Rc<Editor>| {
            let w = Rc::downgrade(e);
            move || {
                if let Some(e) = w.upgrade() {
                    e.step_edited();
                }
            }
        };
        let f = step(self);
        self.ms.connect_value_notify(move |_| f());
        for b in self.keys.iter().chain(&self.triggers) {
            let f = step(self);
            b.connect_toggled(move |_| f());
        }
        for c in &self.sticks {
            let f = step(self);
            c.connect_selected_notify(move |_| f());
        }

        let w = Rc::downgrade(self);
        self.list.connect_row_selected(move |_, r| {
            if let (Some(e), Some(r)) = (w.upgrade(), r)
                && !e.filling.get()
            {
                e.select(Some(r.index() as usize));
            }
        });
        let w = Rc::downgrade(self);
        self.add.connect_clicked(move |_| {
            if let Some(e) = w.upgrade() {
                let at = e.selected.get().map_or(0, |i| i + 1);
                e.steps.borrow_mut().insert(at, steps::idle_step(50));
                e.rebuild(Some(at));
                e.edited();
            }
        });
        let w = Rc::downgrade(self);
        self.record.connect_toggled(move |b| {
            if let Some(e) = w.upgrade() {
                if b.is_active() { e.start_recording() } else { e.stop_recording() }
            }
        });
        let w = Rc::downgrade(self);
        self.save.connect_clicked(move |_| {
            if let Some(e) = w.upgrade() {
                e.save();
            }
        });
        let w = Rc::downgrade(self);
        self.keep.connect_clicked(move |_| {
            if let Some(e) = w.upgrade() {
                e.save_here();
            }
        });
    }

    /// Fills the list from the steps and selects one.
    fn rebuild(self: &Rc<Self>, select: Option<usize>) {
        self.filling.set(true);
        self.rows.borrow_mut().drain(..).for_each(|(r, _)| self.list.remove(&r));
        let n = self.steps.borrow().len();
        for (i, s) in self.steps.borrow().iter().enumerate() {
            let row = self.insert_row(i, s);
            let up = flat_button("go-up-symbolic", "Move up");
            up.set_sensitive(i > 0);
            let down = flat_button("go-down-symbolic", "Move down");
            down.set_sensitive(i + 1 < n);
            let del = flat_button("user-trash-symbolic", "Delete the step");
            for (b, what) in [(up, Move::Up), (down, Move::Down), (del, Move::Delete)] {
                row.add_suffix(&b);
                let w = Rc::downgrade(self);
                b.connect_clicked(move |_| {
                    if let Some(e) = w.upgrade() {
                        e.move_step(i, what);
                    }
                });
            }
        }
        self.filling.set(false);
        self.empty.set_visible(n == 0);
        self.list.set_visible(n > 0);
        self.select(select.filter(|_| n > 0).map(|i| i.min(n - 1)));
        self.check();
    }

    /// Adds a row for step `i` and renumbers the ones behind it.
    fn insert_row(&self, i: usize, s: &MacroStep) -> adw::ActionRow {
        let row = plain_row(&steps::describe(s), &format!("{} ms", s.ms));
        let number = gtk::Label::builder().width_chars(3).css_classes(["dim-label", "numeric"]).build();
        row.add_prefix(&number);
        self.list.insert(&row, i as i32);
        let mut rows = self.rows.borrow_mut();
        rows.insert(i, (row.clone(), number));
        for (n, (_, number)) in rows.iter().enumerate().skip(i) {
            number.set_label(&(n + 1).to_string());
        }
        row
    }

    fn move_step(self: &Rc<Self>, i: usize, what: Move) {
        let select = {
            let mut s = self.steps.borrow_mut();
            match what {
                Move::Up => s.swap(i, i - 1),
                Move::Down => s.swap(i, i + 1),
                Move::Delete => drop(s.remove(i)),
            }
            match what {
                Move::Up => i - 1,
                Move::Down => i + 1,
                Move::Delete => i,
            }
        };
        self.rebuild(Some(select));
        self.edited();
    }

    /// Shows step `i` on the right.
    fn select(&self, i: Option<usize>) {
        self.selected.set(i);
        self.detail.set_sensitive(i.is_some());
        let Some(i) = i else { return };
        let s = self.steps.borrow()[i];
        self.filling.set(true);
        self.list.select_row(self.rows.borrow().get(i).map(|(r, _)| r));
        self.ms.set_value(f64::from(s.ms));
        for (b, (o, _)) in self.keys.iter().zip(KEYS) {
            b.set_active(s.keys & key_bit(o) != 0);
        }
        let (lt, rt) = steps::triggers(&s);
        self.triggers[0].set_active(lt);
        self.triggers[1].set_active(rt);
        for (c, joy) in self.sticks.iter().zip([s.left_joy, s.right_joy]) {
            // A position in between (from a file of the vendor app) is shown as nothing selected.
            c.set_selected(steps::direction_index(joy).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
        }
        self.filling.set(false);
    }

    /// Takes the selected step from the widgets. Analog values the user did not touch stay.
    fn step_edited(self: &Rc<Self>) {
        let Some(i) = self.selected.get().filter(|_| !self.filling.get()) else { return };
        {
            let mut all = self.steps.borrow_mut();
            let s = &mut all[i];
            let now = (self.triggers[0].is_active(), self.triggers[1].is_active());
            if now != steps::triggers(s) {
                steps::set_triggers(s, now.0, now.1);
            }
            for (b, (o, _)) in self.keys.iter().zip(KEYS) {
                s.keys = s.keys & !key_bit(o) | if b.is_active() { key_bit(o) } else { 0 };
            }
            s.ms = self.ms.value().round() as u16;
            if let Some((d, _)) = DIRECTIONS.get(self.sticks[0].selected() as usize) {
                s.left_joy = *d;
            }
            if let Some((d, _)) = DIRECTIONS.get(self.sticks[1].selected() as usize) {
                s.right_joy = *d;
            }
            if let Some((r, _)) = self.rows.borrow().get(i) {
                r.set_title(&steps::describe(s));
                r.set_subtitle(&format!("{} ms", s.ms));
            }
        }
        self.edited();
    }

    fn edited(&self) {
        if !self.filling.get() {
            self.changed.set(true);
            self.check();
        }
    }

    fn chosen_trigger(&self) -> Output {
        self.choices.get(self.trigger.selected() as usize).copied().unwrap_or(Output::P1)
    }

    /// Updates the summary and says why Save is not possible yet.
    fn check(&self) {
        let started = self.recording.borrow().as_ref().map(|r| r.rec.held().is_some());
        let recording = started.is_some();
        let all = self.steps.borrow();
        self.list_group.set_description(Some(&match (started, all.len()) {
            (Some(false), _) => "Waiting: the recording starts with the first press on the controller.".to_owned(),
            (Some(true), _) => "Recording: choose Stop when you are done.".to_owned(),
            (_, 0) => String::new(),
            (_, 1) => format!("1 step, {}", steps::duration_text(&all)),
            (_, n) => format!("{n} of at most {MAX_STEPS} steps, {}", steps::duration_text(&all)),
        }));
        let taken = self
            .profile
            .as_ref()
            .and_then(|p| steps::trigger_taken(p, self.chosen_trigger(), self.own))
            .map(|n| format!("This button already starts \"{n}\". Choose another one."));
        let name = model::macro_name_error(&self.name.text()).map(str::to_owned);
        if name.is_some() && self.changed.get() {
            self.name.add_css_class("error");
        } else {
            self.name.remove_css_class("error");
        }
        // A new macro starts without a name; that is no mistake to point at yet.
        let show = taken.is_some() || self.changed.get() || !all.is_empty();
        let problem = taken.or(name);
        let can_save = problem.is_none() && !all.is_empty() && !recording;
        self.save.set_sensitive(can_save);
        self.keep.set_sensitive(can_save);
        self.problem.set_text(problem.as_deref().unwrap_or(""));
        self.problem.set_visible(problem.is_some() && show);
        self.add.set_sensitive(!recording && all.len() < MAX_STEPS);
        self.record.set_sensitive(recording || all.len() < MAX_STEPS);
        self.detail.set_sensitive(!recording && self.selected.get().is_some());
    }

    /// New steps go behind the selected one.
    fn insert_at(&self) -> usize {
        self.selected.get().map_or(0, |i| i + 1)
    }

    fn start_recording(self: &Rc<Self>) {
        let (path, device) = match &self.goal {
            Goal::Profile(c) => {
                let c = c.now().unwrap_or_else(|| c.clone());
                (c.path.clone(), c.device_arg())
            }
            Goal::Library(l, _) => (client::socket_path(), l.device_arg()),
        };
        let (watch, rx) = match client::watch_input(&path, device.as_deref()) {
            Ok(w) => w,
            Err(err) => {
                self.record.set_active(false);
                return self.show_problem(&format!("Recording is not possible: {err}"));
            }
        };
        let w = Rc::downgrade(self);
        let clock = glib::timeout_add_local(Duration::from_millis(100), move || {
            let Some(e) = w.upgrade() else { return glib::ControlFlow::Break };
            e.show_running_time()
        });
        let alive = Rc::new(());
        let over = Rc::downgrade(&alive);
        *self.recording.borrow_mut() =
            Some(Recording { _watch: watch, rec: Recorder::default(), since: Instant::now(), clock, _alive: alive });
        // The steps that were there wait; the recorded ones are shown between them.
        self.rows.borrow().iter().for_each(|(r, _)| r.set_sensitive(false));
        self.empty.set_visible(false);
        self.record.set_label("Stop");
        self.record.add_css_class("destructive-action");
        self.check();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(s) = rx.recv().await {
                let Some(e) = w.upgrade().filter(|_| over.strong_count() > 0) else { return };
                let Some(s) = s else { continue }; // not connected right now
                if !e.record_sample(&s) {
                    e.record.set_active(false);
                    return;
                }
            }
            // The connection ended by itself.
            if let Some(e) = w.upgrade().filter(|_| over.strong_count() > 0) {
                e.record.set_active(false);
            }
        });
    }

    /// Records a sample and shows what it changed; false if there is no room for more.
    fn record_sample(&self, s: &InputSample) -> bool {
        let mut r = self.recording.borrow_mut();
        let Some(live) = r.as_mut() else { return false };
        let (before, done) = (live.rec.held(), live.rec.steps().len());
        if !live.rec.feed(s) || live.rec.steps().len() + self.steps.borrow().len() >= MAX_STEPS {
            return false;
        }
        let Some(held) = live.rec.held().filter(|h| before != Some(*h)) else { return true };
        live.since = Instant::now();
        // The row that was running gets its final time (a very long hold becomes several steps),
        // and one for what is held now follows.
        for (i, s) in live.rec.steps().iter().chain([&held]).enumerate().skip(done) {
            let at = self.insert_at() + i;
            if i == done && before.is_some() {
                let (row, _) = &self.rows.borrow()[at];
                row.set_title(&steps::describe(s));
                row.set_subtitle(&format!("{} ms", s.ms));
                continue;
            }
            let row = self.insert_row(at, s);
            row.set_selectable(false);
            row.set_focusable(false);
            // Only a row that was laid out has a place to scroll to.
            row.add_tick_callback(|row, _| {
                if row.height() == 0 {
                    return glib::ControlFlow::Continue;
                }
                if let Some(v) = row.ancestor(gtk::Viewport::static_type()).and_downcast::<gtk::Viewport>() {
                    v.scroll_to(row, None);
                }
                glib::ControlFlow::Break
            });
        }
        drop(r);
        if before.is_none() {
            self.list.set_visible(true);
            self.check();
            self.changed.set(true);
        }
        true
    }

    fn show_running_time(&self) -> glib::ControlFlow {
        let r = self.recording.borrow();
        let Some(live) = r.as_ref() else { return glib::ControlFlow::Break };
        if live.rec.held().is_some() {
            let (row, _) = &self.rows.borrow()[self.insert_at() + live.rec.steps().len()];
            row.set_subtitle(&format!("{} ms", live.since.elapsed().as_millis()));
        }
        glib::ControlFlow::Continue
    }

    fn stop_recording(self: &Rc<Self>) {
        let Some(Recording { rec, clock, .. }) = self.recording.borrow_mut().take() else { return };
        clock.remove();
        self.record.set_label("Record");
        self.record.remove_css_class("destructive-action");
        let mut new = rec.finish();
        let at = self.insert_at();
        new.truncate(MAX_STEPS - self.steps.borrow().len());
        if new.is_empty() {
            self.rebuild(self.selected.get());
            return self.show_problem("Nothing was recorded. Is the controller on?");
        }
        let last = at + new.len() - 1;
        self.steps.borrow_mut().splice(at..at, new);
        self.rebuild(Some(last));
    }

    fn show_problem(&self, text: &str) {
        self.problem.set_text(text);
        self.problem.set_visible(true);
    }

    fn ask_discard(self: &Rc<Self>) {
        let d = adw::MessageDialog::new(Some(&self.win), Some("Discard this macro?"), Some("It is not saved yet."));
        d.add_response("cancel", "Keep editing");
        d.add_response("discard", "Discard");
        d.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        let e = self.clone();
        d.connect_response(Some("discard"), move |_, _| {
            e.changed.set(false);
            e.win.close();
        });
        d.present();
    }

    /// Name and content as they are in the window.
    fn content(&self) -> (String, MacroFile) {
        let file = MacroFile {
            cycles: match self.endless.is_active() {
                true if is_endless(self.cycles) => self.cycles,
                true => ENDLESS,
                false => self.repeat.value().round() as u32,
            },
            interval_ms: self.interval.value().round() as u32,
            steps: self.steps.borrow().clone(),
        };
        (self.name.text().trim().to_owned(), file)
    }

    fn save(self: &Rc<Self>) {
        let (name, file) = self.content();
        let ctl = match &self.goal {
            Goal::Profile(c) => c,
            Goal::Library(l, old) => {
                let saved = match old {
                    Some(m) => library::change_macro(m, &name, &file),
                    None => library::save_macro(&library::macro_dir(), &name, &file),
                };
                l.refresh();
                return match saved {
                    Ok(name) => {
                        l.toast(&format!("Saved \"{name}\" to this computer."));
                        self.close();
                    }
                    Err(m) => self.show_problem(&m),
                };
            }
        };
        let up =
            MacroUpload { slot: ctl.slot() as u8, index: self.index as u8, name, trigger: self.chosen_trigger(), file };
        if ctl.entry().is_some() {
            if let Err(m) = ctl.change_file(|e| library::add_macro(&mut e.slot, &mut e.steps, &up)) {
                return self.show_problem(&m);
            }
            self.close();
            ctl.saved_macro.set(Some(self.index));
            return ctl.after_load();
        }
        // The controller may have been gone since the window opened.
        let Some(now) = ctl.now() else { return self.not_saved(GONE) };
        self.win.set_sensitive(false);
        let e = self.clone();
        now.when_idle(move |c| e.upload(c, up, false));
    }

    /// Saves the macro to the controller, only if its profile is still there. `read`: it was read for that.
    fn upload(self: &Rc<Self>, ctl: &Rc<Ctl>, up: MacroUpload, read: bool) {
        if !ctl.connected.get() {
            return self.not_saved(GONE);
        }
        let e = self.clone();
        let known = match ctl.known.slot(usize::from(up.slot)) {
            None if !read => {
                ctl.load();
                return ctl.when_idle(move |c| e.upload(c, up, true));
            }
            None => {
                return self
                    .not_saved("the controller could not be read. Try again, or save the macro to this computer.");
            }
            Some(slot) => slot.ok().flatten(),
        };
        let both = self.profile.as_ref().zip(known.as_ref());
        if !both.is_some_and(|(was, now)| same_profile(was, now, self.index, &self.tried.borrow())) {
            return self
                .not_saved("the profile on the controller is not the same any more. Save the macro to this computer.");
        }
        let cmds = vec![commands::macro_upload(&up)];
        self.tried.borrow_mut().push(up);
        ctl.run("Saving the macro (this takes a few seconds)", cmds, true, move |ctl, res| {
            e.win.set_sensitive(true);
            if let Some(err) = res.iter().find_map(|r| r.as_ref().err()) {
                ctl.known.outdate(); // it may have been written in part
                return e.not_saved(&err.message());
            }
            let sure = !res.iter().filter_map(|r| r.as_ref().ok()).any(commands::unconfirmed);
            ctl.toast(if sure {
                "Macro saved to the controller."
            } else {
                "Macro saved, but reading it back did not confirm it."
            });
            e.close();
            ctl.saved_macro.set(Some(e.index));
            ctl.load();
        });
    }

    fn not_saved(&self, why: &str) {
        self.win.set_sensitive(true);
        self.show_problem(&format!("Not saved: {why}"));
        self.keep.set_visible(true);
    }

    /// Keeps the macro in the library instead.
    fn save_here(&self) {
        let (name, file) = self.content();
        if let Err(m) = library::save_macro(&library::macro_dir(), &name, &file) {
            return self.show_problem(&m);
        }
        macro_library::refresh_shown();
        if let Goal::Profile(c) = &self.goal {
            c.toast(&format!("Saved \"{name}\" to this computer."));
        }
        self.close();
    }

    /// Closes the window after saving.
    fn close(&self) {
        self.changed.set(false);
        self.win.close();
    }
}

#[derive(Clone, Copy)]
enum Move {
    Up,
    Down,
    Delete,
}
