//! The macro editor: a window with the steps on the left, the macro's settings and the selected
//! step on the right. Steps are added by hand or recorded from the controller's live input.

use crate::client::{self, InputWatch};
use crate::commands;
use crate::device::{Ctl, plain_row};
use crate::macro_steps::{self as steps, DIRECTIONS, KEYS, Recorder, key_bit};
use crate::model;
use crate::pages::{combo_row, flat_button, group};
use adw::prelude::*;
use eightbitdo_proto::macros::{MAX_STEPS, MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{MACROS_PER_SLOT, Output, Slot};
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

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

/// Where a new macro goes: the first free place of the edited profile.
pub fn free_index(ctl: &Ctl) -> Option<usize> {
    let prof = ctl.profile.borrow();
    let used: Vec<usize> =
        prof.as_ref().map(model::used_macros).unwrap_or_default().into_iter().map(|(i, _)| i).collect();
    (0..MACROS_PER_SLOT).find(|i| !used.contains(i))
}

struct Editor {
    ctl: Rc<Ctl>,
    win: adw::Window,
    slot: usize,
    /// The profile as it was on opening. The edited profile of the main window can change behind
    /// the editor (its button on the controller), the macro still belongs to this one.
    profile: Option<Slot>,
    slot_valid: bool,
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
    repeat: adw::SpinRow,
    interval: adw::SpinRow,
    list: gtk::ListBox,
    rows: RefCell<Vec<adw::ActionRow>>,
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
    recording: RefCell<Option<(InputWatch, Recorder)>>,
}

/// Opens the editor over the main window (`None` if the profile has no room for a new macro).
pub fn open(ctl: &Rc<Ctl>, draft: Draft) -> Option<adw::Window> {
    let Some(index) = draft.index.or_else(|| free_index(ctl)) else {
        ctl.toast("This profile already has four macros. Delete one first.");
        return None;
    };
    let win = adw::Window::builder()
        .transient_for(&ctl.window)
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
    // Which profile the macro goes to: the main window behind the editor is easy to overlook.
    let slot = ctl.slot.get();
    let name = ctl.profile.borrow().as_ref().and_then(|p| p.name.text());
    let place = model::slot_title(slot, name.as_deref(), ctl.slot_valid());
    header.set_title_widget(Some(&adw::WindowTitle::new(&win.title().unwrap_or_default(), &format!("in {place}"))));
    header.pack_start(&cancel);
    header.pack_end(&save);

    let settings = group("Macro", "");
    let name = adw::EntryRow::builder().title("Name").use_markup(false).text(&draft.name).build();
    let profile = ctl.profile.borrow().clone();
    let free = |o: &Output| profile.as_ref().is_none_or(|p| steps::trigger_taken(p, *o, None).is_none());
    let first = draft.trigger.unwrap_or_else(|| {
        let paddles = [Output::P1, Output::P2, Output::P3, Output::P4];
        paddles.iter().chain(model::TRIGGER_CHOICES).copied().find(free).unwrap_or(Output::P1)
    });
    let mut choices = model::TRIGGER_CHOICES.to_vec();
    if !choices.contains(&first) {
        choices.push(first); // set by the vendor app or the CLI: keep it
    }
    let labels = model::output_labels(&choices);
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
    // A file may hold more than the editor offers: keep it.
    let (cycles, pause) = (f64::from(draft.file.cycles.max(1)), f64::from(draft.file.interval_ms));
    let repeat = spin("Repeat", "How often it plays per press.", 1.0, cycles.max(999.0), 1.0);
    repeat.set_value(cycles);
    let interval = spin("Pause between repeats", "In milliseconds.", 0.0, pause.max(60_000.0), 10.0);
    interval.set_value(pause);
    for r in [name.upcast_ref::<gtk::Widget>(), trigger.upcast_ref(), repeat.upcast_ref(), interval.upcast_ref()] {
        settings.add(r);
    }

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
    list_group.add(&list);

    let detail = group("Selected step", "What is held down, and for how long.");
    let ms = spin("Length", "In milliseconds.", 1.0, 65_535.0, 10.0);
    detail.add(&ms);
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
    let toggle = |label: &str| {
        let b = gtk::ToggleButton::builder().label(label).build();
        flow.append(&b);
        // The toggle takes the focus, not the box around it.
        if let Some(c) = b.parent() {
            c.set_focusable(false);
        }
        b
    };
    let keys: Vec<_> = KEYS.iter().map(|(_, n)| toggle(n)).collect();
    let triggers = ["LT", "RT"].map(toggle);
    detail.add(&flow);
    let sticks = ["Left stick", "Right stick"].map(|t| {
        let r = combo_row(t, "", &DIRECTIONS.map(|(_, n)| n));
        detail.add(&r);
        r
    });

    let problem =
        gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["error"]).margin_start(12).margin_end(12).build();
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
    body.append(&side(&[list_group.upcast_ref()]));
    body.append(&side(&[problem.upcast_ref(), settings.upcast_ref(), detail.upcast_ref()]));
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
        ctl: ctl.clone(),
        win: win.clone(),
        slot: ctl.slot.get(),
        profile,
        slot_valid: ctl.slot_valid(),
        choices,
        index,
        own: draft.index,
        steps: RefCell::new(draft.file.steps),
        selected: Cell::new(None),
        changed: Cell::new(false),
        filling: Cell::new(false),
        name,
        trigger,
        repeat,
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
    Some(win)
}

/// Screenshot helper: the editor with a few steps.
pub fn open_demo(ctl: &Rc<Ctl>, name: &str) -> Option<adw::Window> {
    let step = |ms, keys, left_joy| MacroStep { keys, left_joy, ..steps::idle_step(ms) };
    let (a, x) = (key_bit(Output::B), key_bit(Output::Y));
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
    }

    /// Fills the list from the steps and selects one.
    fn rebuild(self: &Rc<Self>, select: Option<usize>) {
        self.filling.set(true);
        self.rows.borrow_mut().drain(..).for_each(|r| self.list.remove(&r));
        let n = self.steps.borrow().len();
        for (i, s) in self.steps.borrow().iter().enumerate() {
            let row = plain_row(&steps::describe(s), &format!("{} ms", s.ms));
            row.add_prefix(
                &gtk::Label::builder()
                    .label((i + 1).to_string())
                    .width_chars(3)
                    .css_classes(["dim-label", "numeric"])
                    .build(),
            );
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
            self.list.append(&row);
            self.rows.borrow_mut().push(row);
        }
        self.filling.set(false);
        self.empty.set_visible(n == 0);
        self.list.set_visible(n > 0);
        self.select(select.filter(|_| n > 0).map(|i| i.min(n - 1)));
        self.check();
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
        self.list.select_row(self.rows.borrow().get(i));
        self.ms.set_value(f64::from(s.ms));
        for (b, (o, _)) in self.keys.iter().zip(KEYS) {
            b.set_active(s.keys & key_bit(o) != 0);
        }
        let (lt, rt) = steps::triggers(&s);
        self.triggers[0].set_active(lt > 0);
        self.triggers[1].set_active(rt > 0);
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
            let (lt, rt) = steps::triggers(s);
            let pick = |old: u8, b: &gtk::ToggleButton| match (b.is_active(), old) {
                (false, _) => 0,
                (true, 0) => 255,
                (true, v) => v,
            };
            steps::set_triggers(s, pick(lt, &self.triggers[0]), pick(rt, &self.triggers[1]));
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
            if let Some(r) = self.rows.borrow().get(i) {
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
        let recording = self.recording.borrow().is_some();
        let all = self.steps.borrow();
        self.list_group.set_description(Some(&match (recording, all.len()) {
            (true, _) => "Recording: press buttons on the controller, then choose Stop.".to_owned(),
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
        self.save.set_sensitive(problem.is_none() && !all.is_empty() && !recording);
        self.problem.set_text(problem.as_deref().unwrap_or(""));
        self.problem.set_visible(problem.is_some() && show);
        self.add.set_sensitive(!recording && all.len() < MAX_STEPS);
        self.record.set_sensitive(recording || all.len() < MAX_STEPS);
        self.list.set_sensitive(!recording);
        self.detail.set_sensitive(!recording && self.selected.get().is_some());
    }

    /// New steps go behind the selected one.
    fn start_recording(self: &Rc<Self>) {
        let (watch, rx) = match client::watch_input(&self.ctl.path, self.ctl.device_arg().as_deref()) {
            Ok(w) => w,
            Err(err) => {
                self.record.set_active(false);
                return self.show_problem(&format!("Recording is not possible: {err}"));
            }
        };
        *self.recording.borrow_mut() = Some((watch, Recorder::default()));
        self.record.set_label("Stop");
        self.record.add_css_class("destructive-action");
        self.check();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(s) = rx.recv().await {
                let Some(e) = w.upgrade() else { return };
                let room = {
                    let mut r = e.recording.borrow_mut();
                    let Some((_, rec)) = r.as_mut() else { return };
                    let Some(s) = s else { continue }; // not connected right now
                    rec.feed(&s) && rec.len() + e.steps.borrow().len() < MAX_STEPS
                };
                if !room {
                    e.record.set_active(false);
                    return;
                }
            }
            // The connection ended by itself.
            if let Some(e) = w.upgrade() {
                e.record.set_active(false);
            }
        });
    }

    fn stop_recording(self: &Rc<Self>) {
        let Some((_, rec)) = self.recording.borrow_mut().take() else { return };
        self.record.set_label("Record");
        self.record.remove_css_class("destructive-action");
        let mut new = rec.finish();
        let at = self.selected.get().map_or(0, |i| i + 1);
        new.truncate(MAX_STEPS - self.steps.borrow().len());
        if new.is_empty() {
            self.check();
            return self.show_problem("Nothing was recorded. Is the controller on?");
        }
        let last = at + new.len() - 1;
        self.steps.borrow_mut().splice(at..at, new);
        self.changed.set(true);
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

    fn save(self: &Rc<Self>) {
        let up = MacroUpload {
            slot: self.slot as u8,
            index: self.index as u8,
            name: self.name.text().trim().to_owned(),
            trigger: self.chosen_trigger(),
            file: MacroFile {
                cycles: self.repeat.value().round() as u32,
                interval_ms: self.interval.value().round() as u32,
                steps: self.steps.borrow().clone(),
            },
        };
        // A macro lives in a profile: an empty slot gets its factory-default profile first.
        let mut cmds = vec![commands::macro_upload(&up)];
        if !self.slot_valid {
            cmds.insert(0, commands::profile_set(self.slot, &model::default_slot(self.slot)));
        }
        if self.ctl.busy.get() {
            return self.show_problem("The controller is busy. Try again in a moment.");
        }
        self.win.set_sensitive(false);
        let e = self.clone();
        self.ctl.run("Saving the macro (this takes a few seconds)", cmds, true, move |ctl, res| {
            e.win.set_sensitive(true);
            if let Some(err) = res.iter().find_map(|r| r.as_ref().err()) {
                return e.show_problem(&format!("Not saved: {}", err.message()));
            }
            let sure = !res.iter().filter_map(|r| r.as_ref().ok()).any(commands::unconfirmed);
            ctl.toast(if sure {
                "Macro saved to the controller."
            } else {
                "Macro saved, but reading it back did not confirm it."
            });
            e.changed.set(false);
            e.win.close();
            ctl.load(false);
        });
    }
}

#[derive(Clone, Copy)]
enum Move {
    Up,
    Down,
    Delete,
}
