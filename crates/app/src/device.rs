//! The pages of a controller or of one profile: sidebar of sections, shared state (`Ctl`), the
//! Apply/Revert model, busy and progress display, and the overview.
//!
//! A page has a fixed [`Target`]: the controller (its profiles, overview, firmware, maintenance) or
//! one profile, in a slot or only on this computer. Another profile means another page.
//!
//! Editing model: every settings page edits a local copy; nothing is written until the page's
//! "Apply" is pressed (flash writes are slow and wear the memory, so no write per change). A page
//! with unsaved changes shows a dot in the sidebar and, in the status bar, "Revert" and "Apply". Pages that
//! act directly (profiles, macros) ask for confirmation where it matters.

use crate::art::Art;
use crate::client::{self, Connection, Device, JobMsg, Mode, RpcError};
use crate::commands::{self, Args, ProfileList};
use crate::extra_lights::Extras;
use crate::firmware::FirmwarePage;
use crate::library::{self, Entry, Steps};
use crate::live::Live;
use crate::model;
use crate::pages;
use crate::status::StatusBar;
use adw::prelude::*;
use eightbitdo_proto::profile::{Button, GamepadMode, LedEffect, Slot};
use eightbitdo_proto::rings::{self, EFFECT, Rings};
use gtk::glib;
use serde::Deserialize;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

pub struct Section {
    pub key: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
}

/// The pages of the controller. The first one opens.
pub const CONTROLLER_SECTIONS: &[Section] = &[
    Section { key: "profiles", title: "Profiles", icon: "view-list-symbolic" },
    Section { key: "overview", title: "Overview", icon: "go-home-symbolic" },
    Section { key: "firmware", title: "Firmware", icon: "software-update-available-symbolic" },
    Section { key: "maintenance", title: "Maintenance", icon: "applications-utilities-symbolic" },
];

/// The pages of a controller in D-input mode: what works without its settings. "Profiles" has those on this
/// computer then.
const DINPUT_SECTIONS: &[Section] = &[
    Section { key: "overview", title: "Overview", icon: "go-home-symbolic" },
    Section { key: "profiles", title: "Profiles", icon: "view-list-symbolic" },
];

const DINPUT_BANNER: &str =
    "D-input mode has no settings. For those, hold Home until the controller is off, then press Home alone.";

/// The pages of one profile.
pub const PROFILE_SECTIONS: &[Section] = &[
    Section { key: "buttons", title: "Buttons", icon: "applications-games-symbolic" },
    Section { key: "sticks", title: "Sticks & Triggers", icon: "find-location-symbolic" },
    Section { key: "vibration", title: "Vibration", icon: "audio-volume-high-symbolic" },
    Section { key: "macros", title: "Macros", icon: "media-playlist-repeat-symbolic" },
    Section { key: "lighting", title: "Lighting", icon: "display-brightness-symbolic" },
    Section { key: "motion", title: "Motion", icon: "object-rotate-right-symbolic" },
];

fn section_title(key: &str) -> &'static str {
    PROFILE_SECTIONS.iter().find(|s| s.key == key).map_or("", |s| s.title)
}

/// What a page is about; it never changes while the page is open.
#[derive(Clone)]
pub enum Target {
    Controller,
    /// The profile in this slot of the controller (0-based).
    Slot(usize),
    /// A profile that is only on this computer.
    File(Box<Entry>),
}

/// Opens a profile, on the page with this key if one is given.
pub type Open = Rc<dyn Fn(Target, Option<&'static str>)>;

/// Finds the open page of the controller with this id, see [`Ctl::now`].
pub type Find = Rc<dyn Fn(&str) -> Option<Rc<Ctl>>>;

/// What is known of the controller. Its page and the profile opened from there share it, so neither
/// has to read again what the other wrote.
#[derive(Default)]
pub struct Known {
    pub list: RefCell<Option<ProfileList>>,
    /// The profile of each slot: `None` if it is empty, an error if it cannot be read.
    slots: RefCell<Vec<Result<Option<Slot>, String>>>,
    led: Rc<RefCell<Option<LedEffect>>>,
    /// Revision of the controller's content after the app's last request; `None` while it is read
    /// and with a daemon that does not tell it.
    rev: Cell<Option<u64>>,
    /// The controller shows settings it has not saved yet (see [`commands::unsaved`]).
    unsaved: Cell<Option<bool>>,
    /// Is the active profile still active after the controller was switched off (see
    /// [`commands::active_saved`])?
    active_saved: Cell<Option<Option<bool>>>,
    /// The last reading failed: what is known may be wrong.
    unread: Cell<bool>,
    /// Somebody else changed the controller: what is shown has to be read again (see `refresh`).
    stale: Cell<bool>,
    /// Of the firmware that runs: gone with an installation too.
    pub extras: RefCell<Extras>,
}

impl Known {
    /// The active slot; `None` with the factory default and before the list is read.
    pub fn active(&self) -> Option<usize> {
        self.list.borrow().as_ref().map(|l| usize::from(l.cur_slot)).filter(|s| *s < 3)
    }

    /// The stored settings the controller runs with.
    pub fn active_profile(&self) -> Option<Slot> {
        self.slots.borrow().get(self.active()?)?.clone().ok()?
    }

    /// Is the active profile gone when the controller is switched off?
    pub fn temporary(&self) -> bool {
        self.active_saved.get() == Some(Some(false))
    }

    /// Can it make sense to save which profile is active? Also if the daemon does not know.
    pub fn can_keep(&self) -> bool {
        self.active_saved.get().is_some_and(|s| s != Some(true))
    }

    /// Is it known what a slot holds, so that a profile can be put there?
    pub fn can_put(&self) -> bool {
        self.list.borrow().is_some() && !self.unread.get()
    }

    /// After a failed reading: another page tries it once more.
    pub fn read_again(&self) {
        self.stale.set(self.stale.get() || self.unread.get());
    }

    /// What a slot holds; `None` if that has to be read (again).
    pub fn slot(&self, n: usize) -> Option<Result<Option<Slot>, String>> {
        self.slots.borrow().get(n).filter(|_| !self.stale.get()).cloned()
    }

    /// Can macros be read and saved now? Not with the controller's switch at BT (see
    /// `macros::MacroError::WrongBank`).
    pub fn macros_allowed(&self) -> bool {
        self.list.borrow().as_ref().is_some_and(|l| l.gamepad_mode == GamepadMode::Windows)
    }

    /// Returns whether that is a change.
    fn set_active(&self, active: Option<usize>) -> bool {
        let raw = active.map_or(3, |s| s as u16);
        self.list.borrow_mut().as_mut().is_some_and(|l| std::mem::replace(&mut l.cur_slot, raw) != raw)
    }

    /// Has the controller settings it would forget when switched off?
    pub fn forgets(&self) -> bool {
        self.unsaved.get() == Some(true)
    }

    /// The app itself wrote something that changes more than one profile's settings.
    pub fn outdate(&self) {
        self.stale.set(true);
    }

    /// The controller is gone; another one may come.
    pub fn forget(&self) {
        self.list.take();
        self.slots.take();
        self.led.take();
        self.rev.set(None);
        self.unsaved.set(None);
        self.active_saved.set(None);
        self.unread.set(false);
        self.stale.set(false);
        self.extras.take();
    }
}

/// Pages that are filled again after reading the controller: never one with unsaved edits, so an
/// Apply on one page (or any other reload) keeps what is pending on the others.
fn pages_to_reload(pages: &[(&'static str, bool)]) -> Vec<&'static str> {
    pages.iter().filter(|(_, d)| !*d).map(|(k, _)| *k).collect()
}

/// The text of the dialog on leaving, for the given page titles.
fn leave_body(titles: &[&str]) -> String {
    let names = match titles {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!("Your changes on {names} are not saved yet.")
}

/// What the message in the status bar is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    /// A long operation with steps.
    Running,
    /// The changes of this page, or of one that was left, could not be written.
    Failed,
    Unsaved,
    /// Changes that are saved without Apply, but not yet.
    Pending,
    Saved,
    Nothing,
}

/// The first one that is true. What is not saved wins over the "Saved" note, which must never appear
/// before it is right, and over the text of an operation that is already done and only stays to be read.
fn status_state(running: bool, failed: bool, unsaved: bool, pending: bool, done: bool, saved: bool) -> Status {
    let all = [
        (running, Status::Running),
        (failed, Status::Failed),
        (unsaved, Status::Unsaved),
        (pending, Status::Pending),
        (done, Status::Running),
        (saved, Status::Saved),
    ];
    all.iter().find(|s| s.0).map_or(Status::Nothing, |s| s.1)
}

/// Shorter requests show nothing but their result.
const SLOW: Duration = Duration::from_millis(500);
/// Once shown, the progress of a longer one stays so long.
const SHOWN_FOR: Duration = Duration::from_millis(1000);

/// Requests of several steps that take seconds: the status bar says what is running.
fn has_steps(cmds: &[Args]) -> bool {
    cmds.iter().any(|c| match (c[0].as_str(), c.get(1).map(String::as_str)) {
        ("macro", Some(what)) => what != "read",
        ("profile", Some(what)) => what == "set",
        (what, sub) => {
            what == "reset"
                || matches!(
                    (what, sub),
                    ("firmware", Some("compare")) | ("settings", Some("switch-off" | "home-led" | "rings"))
                )
        }
    })
}

/// The state of the controller: parts that are unknown are left out. A line can only break between them.
fn info_line(parts: &[&str]) -> String {
    let parts: Vec<_> = parts.iter().filter(|p| !p.is_empty()).map(|p| p.replace(' ', "\u{a0}")).collect();
    parts.join(" \u{b7} ")
}

type Hook = Box<dyn Fn(&Rc<Ctl>)>;
/// What the pages are filled from: the profile and the LED effect.
type Shown = (Option<Slot>, Option<LedEffect>);
type CmdHook = Box<dyn Fn(&Rc<Ctl>) -> Result<Vec<Args>, String>>;

/// The stored values that the failed writes of a page were to replace. Nobody knows how far those got, and
/// whatever is saved next would save them too.
#[derive(Default, Clone)]
struct Undo {
    records: serde_json::Map<String, Value>,
    led: Option<Args>,
}

impl Undo {
    /// A write that failed again changes nothing about what was there before the first one. `light`: the ring light that
    /// is stored; it has a command of its own. An effect of it that the star button chose is not brought back, but that one.
    fn note(&mut self, stored: &Shown, sent: &[Args], light: Option<Rings>) {
        let slot = serde_json::to_value(&stored.0).unwrap_or(Value::Null);
        for c in sent {
            let words: Vec<&str> = c.iter().map(String::as_str).collect();
            let records = match words.as_slice() {
                ["settings", "set", _, patch] => serde_json::from_str(patch).unwrap_or_default(),
                ["settings", "led", _] => {
                    let old = stored.1.map(|led| match light {
                        Some(r) if rings::is_ours(led) => commands::rings_set(&r),
                        _ => commands::led_set(led),
                    });
                    self.led = self.led.take().or(old);
                    continue;
                }
                ["macro", ..] => serde_json::Map::from_iter([("macros".to_owned(), Value::Null)]),
                _ => continue,
            };
            for (k, _) in records {
                if let Some(old) = slot.get(&k) {
                    self.records.entry(k).or_insert_with(|| old.clone());
                }
            }
        }
    }

    fn commands(&self) -> Vec<Args> {
        let records = Some(&self.records).filter(|r| !r.is_empty());
        let set = records.map(|r| commands::settings_set(CURRENT_SLOT, &Value::Object(r.clone())));
        set.into_iter().chain(self.led.clone()).collect()
    }
}

/// A settings page with local edits.
pub struct EditPage {
    pub key: &'static str,
    pub dirty: Cell<bool>,
    loading: Cell<bool>,
    ctl: Weak<Ctl>,
    reload: RefCell<Option<Hook>>,
    commands: RefCell<Option<CmdHook>>,
    /// Writes every change by itself, like the vendor app's lighting page; no Apply needed. The
    /// controller shows it at once, and the daemon saves it after a pause (see [`Ctl::live`]).
    instant: Cell<bool>,
    /// What Apply would send right after loading: the same again means that nothing is changed.
    unchanged: RefCell<Option<Vec<Args>>>,
    /// What the page was filled from, before the edits.
    base: RefCell<Shown>,
    /// A look whether anything still differs is on the way.
    rechecking: Cell<bool>,
    /// Counts the edits: a write that ends knows whether the page moved on meanwhile.
    edits: Cell<u32>,
    /// Macros of the library chosen for a button. They are no part of the profile before Apply, which
    /// copies them into it.
    pub added: RefCell<Vec<(Button, library::Macro)>>,
    /// The last write failed: an instant page then shows Apply and Revert like any other, or its
    /// edits could be neither saved nor dropped.
    write_failed: Cell<bool>,
    /// Why, for "Not " in the status bar: "saved: …", or "undone: …" if Revert failed too.
    error: RefCell<String>,
    /// What Revert has to send then.
    undo: RefCell<Undo>,
    /// What each write that failed since then has sent: the controller may hold that instead of `base`, and
    /// a value that differs from it is the user's choice, also if it is the one in `base`.
    tried: RefCell<Vec<Vec<Args>>>,
    pending: RefCell<Option<glib::SourceId>>,
}

/// The link went away while the controller showed settings that it had not saved.
pub const FORGOTTEN: &str = "Controller disconnected before the last changes were saved. Check them.";

/// Milliseconds from a change to its write while trying things out. Further changes do not start it
/// again: the write takes the newest values, and the next one waits for its answer.
const LIVE_PACE: u64 = 50;

/// The same where each write is saved at once: after a pause, so that the status bar does not change
/// between "Not saved yet" and "Saved" while the user goes on.
const SAVE_PAUSE: u64 = 1500;

fn shows_apply(dirty: bool, instant: bool, write_failed: bool) -> bool {
    dirty && (!instant || write_failed)
}

impl EditPage {
    pub fn new(ctl: &Rc<Ctl>, key: &'static str) -> Rc<EditPage> {
        let p = Rc::new(EditPage {
            key,
            dirty: Cell::new(false),
            loading: Cell::new(false),
            ctl: Rc::downgrade(ctl),
            reload: RefCell::new(None),
            commands: RefCell::new(None),
            instant: Cell::new(false),
            unchanged: RefCell::new(None),
            base: RefCell::default(),
            rechecking: Cell::new(false),
            edits: Cell::new(0),
            added: RefCell::default(),
            write_failed: Cell::new(false),
            error: RefCell::default(),
            undo: RefCell::default(),
            tried: RefCell::default(),
            pending: RefCell::new(None),
        });
        ctl.edit_pages.borrow_mut().push(p.clone());
        p
    }

    /// `reload` fills the widgets from `ctl.profile` / `ctl.led`; `commands` turns the widgets into
    /// the requests of an Apply.
    pub fn set_hooks(
        &self,
        reload: impl Fn(&Rc<Ctl>) + 'static,
        commands: impl Fn(&Rc<Ctl>) -> Result<Vec<Args>, String> + 'static,
    ) {
        *self.reload.borrow_mut() = Some(Box::new(reload));
        *self.commands.borrow_mut() = Some(Box::new(commands));
    }

    /// Makes the page write each change by itself (see [`EditPage::mark`]).
    pub fn set_instant(&self) {
        self.instant.set(true);
    }

    /// Will the page's edits be written without asking?
    fn saves_itself(&self) -> bool {
        self.instant.get() && !self.write_failed.get()
    }

    /// Can every step of a drag go to the controller? Not if each write is a flash commit or has just
    /// failed.
    fn live(&self) -> bool {
        self.saves_itself() && self.ctl.upgrade().is_some_and(|c| c.live())
    }

    /// Is every step of a drag taken over? For a profile on this computer the picture follows; its
    /// file is written once the drag rests.
    pub fn follows_drag(&self) -> bool {
        self.live() || self.saves_itself() && self.ctl.upgrade().is_some_and(|c| c.is_file())
    }

    fn cancel_write(&self) {
        if let Some(id) = self.pending.borrow_mut().take() {
            id.remove();
        }
    }

    /// Whether the page shows Apply and Revert.
    fn needs_apply(&self) -> bool {
        shows_apply(self.dirty.get(), self.instant.get(), self.write_failed.get())
    }

    /// Call from every change handler.
    pub fn mark(self: &Rc<Self>) {
        if self.loading.get() {
            return;
        }
        self.edits.set(self.edits.get().wrapping_add(1));
        if self.instant.get() {
            if !self.live() {
                self.schedule_write(SAVE_PAUSE);
            } else if self.pending.borrow().is_none() {
                self.schedule_write(LIVE_PACE); // also in the middle of a drag
            }
        } else {
            self.recheck_soon();
        }
        if self.dirty.get() {
            return;
        }
        self.dirty.set(true);
        if let Some(c) = self.ctl.upgrade() {
            c.update_chrome();
        }
    }

    /// Drops the "unsaved" state again if the edit put everything back to what is stored. Later, when
    /// all handlers of the edit have run: the page is only then consistent.
    fn recheck_soon(self: &Rc<Self>) {
        if self.rechecking.replace(true) {
            return;
        }
        let w = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(p) = w.upgrade() else { return };
            let Some(c) = p.ctl.upgrade() else { return };
            c.when_idle(move |c| {
                p.rechecking.set(false);
                // After a failed write nobody knows what the controller holds.
                if !p.dirty.get() || p.write_failed.get() {
                    return;
                }
                p.rebase(c);
                if p.unchanged.borrow().is_some() && p.build_commands(c).ok() == *p.unchanged.borrow() {
                    p.dirty.set(false);
                    c.update_chrome();
                    c.refresh();
                }
            });
        });
    }

    /// Writes the page after `ms` without further changes; waits while another write runs.
    fn schedule_write(self: &Rc<Self>, ms: u64) {
        self.cancel_write();
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            let Some(p) = w.upgrade() else { return };
            p.pending.borrow_mut().take();
            let Some(c) = p.ctl.upgrade() else { return };
            if !p.dirty.get() {
                return;
            }
            if c.busy.get() || c.asking.get() {
                return p.schedule_write(if c.live() { LIVE_PACE } else { 200 });
            }
            c.write_quietly(p.clone());
        });
        *self.pending.borrow_mut() = Some(id);
    }

    pub fn loading(&self) -> bool {
        self.loading.get()
    }

    pub fn reload(&self, ctl: &Rc<Ctl>) {
        self.cancel_write();
        self.added.take();
        self.fill(ctl);
        self.dirty.set(false);
        self.write_failed.set(false);
        self.error.take();
        self.undo.take();
        self.tried.take();
        *self.unchanged.borrow_mut() = self.build_commands(ctl).ok();
        *self.base.borrow_mut() = ctl.shown();
    }

    fn fill(&self, ctl: &Rc<Ctl>) {
        self.loading.set(true);
        if let Some(h) = self.reload.borrow().as_ref() {
            h(ctl);
        }
        self.loading.set(false);
    }

    /// Moves the unsaved edits onto what the controller holds now, if that has changed since the page
    /// was filled: Apply writes the whole page, and must not put old values back. Edits that cannot
    /// be sent (a dead zone above the outer limit) stay as they are until they can.
    fn rebase(self: &Rc<Self>, ctl: &Rc<Ctl>) {
        let (now, base) = (ctl.shown(), self.base.borrow().clone());
        if now == base {
            return;
        }
        // Without the macros to be added: they find their place in the profile as it is now, and if there
        // is none the page must still learn that one was deleted.
        let added = self.added.take();
        ctl.show(base.clone());
        let mine = self.build_commands(ctl);
        ctl.show(now.clone());
        *self.added.borrow_mut() = added;
        let (Ok(mine), Some(unchanged)) = (mine, self.unchanged.borrow().clone()) else { return };
        let (Some(old), Some(new)) = (with_commands(&base, &unchanged), with_commands(&base, &mine)) else {
            return;
        };
        let tried = self.tried.borrow().clone();
        let (mut merged, mut lost) = (now.clone(), None);
        for from in std::iter::once(old.clone()).chain(tried.iter().filter_map(|t| with_commands(&old, t))) {
            let Some((m, l)) = merge(&from, new.clone(), &now, merged, ctl.saved_macro.get()) else { return };
            (merged, lost) = (m, lost.or(l));
        }
        if let (Some(i), Some(lost), Some(now)) = (ctl.saved_macro.get(), lost, &now.0) {
            let title = |i: usize| model::macro_title(i, &now.macros.records[i]);
            let button = model::output_label(now.macros.records[i].key_map);
            ctl.toast(&format!("{button} starts \"{}\" now, not \"{}\".", title(i), title(lost)));
        }
        let mut added = self.added.take();
        if let (Some(i), Some(old), Some(now)) = (ctl.saved_macro.get(), &old.0, &now.0) {
            let saved = &now.macros.records[i];
            // As in `keep_saved_button`: the button chosen in the editor is the later choice.
            if old.macros.records[i].key_map != saved.key_map {
                added.retain(|(b, m)| {
                    let keep = model::own_code(*b) != saved.key_map;
                    if !keep {
                        let (button, title) = (model::button_short(*b), model::macro_title(i, saved));
                        ctl.toast(&format!("{button} starts \"{title}\" now, not \"{}\".", m.name));
                    }
                    keep
                });
            }
        }

        let (failed, error, undo) = (self.write_failed.get(), self.error.take(), self.undo.take());
        self.reload(ctl);
        *self.added.borrow_mut() = added;
        ctl.show(merged);
        self.fill(ctl);
        ctl.show(now);
        self.dirty.set(self.build_commands(ctl).ok() != *self.unchanged.borrow());
        // The failed write has got there, but it is not saved: that still takes Apply or Revert.
        if failed && !ctl.is_file() && ctl.known.forgets() {
            self.dirty.set(true);
        }
        self.write_failed.set(failed && self.dirty.get());
        if self.write_failed.get() {
            *self.error.borrow_mut() = error;
            *self.undo.borrow_mut() = undo;
            // Not read since: `base` still does not say what the controller holds.
            if ctl.outdated() {
                *self.tried.borrow_mut() = tried;
            }
        }
        if self.dirty.get() && self.saves_itself() {
            self.schedule_write(400);
        }
    }

    fn build_commands(&self, ctl: &Rc<Ctl>) -> Result<Vec<Args>, String> {
        match self.commands.borrow().as_ref() {
            Some(h) => h(ctl),
            None => Ok(Vec::new()),
        }
    }
}

pub struct Ctl {
    pub path: PathBuf,
    pub target: Target,
    pub known: Rc<Known>,
    pub open: Open,
    pub find: RefCell<Option<Find>>,
    pub dev_id: RefCell<String>,
    pub model: String,
    /// The controller's, if known (set by [`DeviceView::update`]).
    pub firmware: RefCell<Option<String>>,
    /// The controller is on the cable.
    pub on_cable: Cell<bool>,
    /// Counts what may have changed a setting of an extra function (set by [`DeviceView::update`]).
    pub extra_rev: Cell<Option<u64>>,
    /// Called when an installation has ended. The page may still be the one from before it.
    pub firmware_listeners: RefCell<Vec<Box<dyn Fn()>>>,
    /// More than one controller connected: requests then carry `--device <id>`.
    pub multi: Cell<bool>,
    /// There is a controller that takes commands. A profile that is only on this computer stays open without one.
    pub connected: Cell<bool>,
    /// There is one in D-input mode, which takes none.
    pub dinput: Cell<bool>,
    /// The window's, over every page: a message outlives the page it is about.
    pub toasts: adw::ToastOverlay,
    pub window: adw::ApplicationWindow,
    /// The profile this page edits, as it is stored.
    pub profile: RefCell<Option<Slot>>,
    /// The steps of its macros, if it is on this computer. Those on the controller are read when needed.
    steps: RefCell<Steps>,
    /// The LED effect: the controller's, or for a profile on this computer the one to preview.
    pub led: Rc<RefCell<Option<LedEffect>>>,
    /// The interactive illustration of the Buttons page (used by the screenshot helper).
    /// Every front-view picture of this device; they show the active profile's LED.
    pub arts: RefCell<Vec<Art>>,
    pub buttons_art: RefCell<Option<(Art, Vec<gtk::ToggleButton>)>>,
    pub edit_pages: RefCell<Vec<Rc<EditPage>>>,
    /// Called after every (re)load of the profile data.
    pub listeners: RefCell<Vec<Hook>>,
    /// Called whenever the unsaved-changes state may have changed (see [`Ctl::update_chrome`]).
    pub chrome_listeners: RefCell<Vec<Box<dyn Fn()>>>,
    pub busy: Cell<bool>,
    /// A long question runs beside the requests, see [`Ctl::ask_beside`].
    asking: Cell<bool>,
    /// The macro that the editor has just saved, until the pages are filled again.
    pub saved_macro: Cell<Option<usize>>,
    /// The running requests belong to this page, which stays usable meanwhile.
    quiet: Cell<Option<&'static str>>,
    bar: StatusBar,
    /// The running request takes longer: its progress shows, and what cannot be used is grey.
    slow: Cell<bool>,
    /// Counts the starts and ends of requests, for the timers of the progress.
    busy_gen: Cell<u32>,
    /// Since when the progress shows.
    progress_since: Cell<Option<Instant>>,
    /// The long operation that the status bar names.
    activity: RefCell<String>,
    /// Connection and battery (set by [`DeviceView::update`]).
    device_info: RefCell<(String, String)>,
    cur_dirty: Cell<bool>,
    recently_saved: Cell<bool>,
    /// What the status bar says for a few seconds after that.
    saved_text: RefCell<String>,
    saved_gen: Cell<u32>,
    /// Counts the attempts to leave the page: only the last one counts.
    leaving: Cell<u32>,
    /// The profile summary of a state event that came while requests were running.
    missed: RefCell<Option<Value>>,
    load_error: RefCell<Option<String>>,
    /// What cannot be used while the controller cannot be read.
    pub needs_read: RefCell<Vec<gtk::Widget>>,
    current: RefCell<&'static str>,
    // chrome
    banner: adw::Banner,
    content_area: gtk::Box,
    stack: gtk::Stack,
    heading: Heading,
    dots: RefCell<Vec<(&'static str, gtk::Image)>>,
    content_page: adw::NavigationPage,
    split: adw::NavigationSplitView,
}

/// The strip under the header bar that names the profile; it does not scroll away.
struct Heading {
    name: gtk::Label,
    line: gtk::Label,
}

impl Ctl {
    pub fn toast(&self, msg: &str) {
        let t = adw::Toast::builder().title(msg).use_markup(false).timeout(4).build();
        self.toasts.add_toast(t);
    }

    pub fn toast_error(&self, e: &RpcError) {
        self.toast_lasting(&e.message());
    }

    /// A message that stays until it is closed.
    pub fn toast_lasting(&self, msg: &str) {
        let t = adw::Toast::builder().title(msg).use_markup(false).timeout(0).build();
        self.toasts.add_toast(t);
    }

    /// The slot this page edits. [`CURRENT_SLOT`], which the daemon refuses, if it edits none.
    pub fn slot(&self) -> usize {
        if let Target::Slot(n) = self.target { n } else { CURRENT_SLOT }
    }

    fn is_file(&self) -> bool {
        matches!(self.target, Target::File(_))
    }

    /// The profile's name, as the heading and the messages show it.
    pub fn name(&self) -> String {
        match &self.target {
            Target::Controller => String::new(),
            Target::Slot(n) => {
                let name = self.profile.borrow().as_ref().and_then(|p| p.name.text());
                model::slot_name(*n, name.as_deref())
            }
            Target::File(e) => e.name(),
        }
    }

    /// The profile's name as the lists show it, with the number of its slot.
    pub fn title(&self) -> String {
        match self.target {
            Target::Slot(n) => {
                let name = self.profile.borrow().as_ref().and_then(|p| p.name.text());
                model::slot_title(n, name.as_deref(), true)
            }
            _ => self.name(),
        }
    }

    /// The page to send requests to: this one, or after a disconnect the one that the same controller got
    /// when it came back. For windows that stay open meanwhile (macro editor, calibration).
    pub fn now(self: &Rc<Self>) -> Option<Rc<Ctl>> {
        if self.connected.get() {
            return Some(self.clone());
        }
        let find = self.find.borrow().clone()?;
        find(&self.dev_id.borrow()).filter(|c| c.connected.get())
    }

    /// Whether a profile can be written into a slot now.
    pub fn can_put(&self) -> bool {
        self.connected.get() && !self.busy.get() && self.known.can_put()
    }

    pub fn device_arg(&self) -> Option<String> {
        self.multi.get().then(|| self.dev_id.borrow().clone())
    }

    /// A request starts or ends; `activity` is the text for a long operation. The user sees nothing of
    /// a short one, so that nothing flickers.
    pub fn set_busy(self: &Rc<Self>, on: bool, activity: &str) {
        self.busy.set(on);
        self.slow.set(false);
        if !on {
            self.quiet.set(None);
        }
        let n = self.busy_gen.get().wrapping_add(1);
        self.busy_gen.set(n);
        let since = self.progress_since.get();
        if on || since.is_some() {
            let wait = if on { SLOW } else { since.map_or(Duration::ZERO, |t| SHOWN_FOR.saturating_sub(t.elapsed())) };
            let (c, activity) = (Rc::downgrade(self), activity.to_owned());
            glib::timeout_add_local_once(wait, move || match c.upgrade() {
                Some(c) if c.busy_gen.get() == n => c.show_progress(on.then_some(&activity)),
                _ => {}
            });
        }
        self.busy_changed();
    }

    /// `None` hides it.
    fn show_progress(&self, activity: Option<&str>) {
        self.slow.set(activity.is_some());
        self.progress_since.set(activity.map(|_| Instant::now()));
        *self.activity.borrow_mut() = activity.unwrap_or_default().to_owned();
        self.bar.show_line(activity.is_some());
        self.busy_changed();
    }

    fn busy_changed(&self) {
        self.lock_content();
        self.refresh_status();
        self.chrome_listeners.borrow().iter().for_each(|l| l());
    }

    /// Is the page locked while requests run? Not the one that is saving by itself: losing the focus or
    /// a drag to every save would make it unusable.
    fn locked(&self) -> bool {
        self.busy.get() && self.quiet.get() != Some(*self.current.borrow())
    }

    /// The locked page takes no input (see [`block_input`]), but is grey only if that lasts.
    fn lock_content(&self) {
        self.content_area.set_sensitive(!(self.locked() && self.slow.get()));
        self.bar.lock_buttons(self.slow.get());
    }

    /// Can changes be shown on the controller without saving each of them? Not those of a profile on
    /// this computer: they never reach it.
    fn live(&self) -> bool {
        !self.is_file() && self.known.unsaved.get().is_some()
    }

    /// Takes over from the state whether everything is saved; an event older than the last reply
    /// does not count.
    fn note_unsaved(self: &Rc<Self>, summary: Option<&Value>) {
        let known = &self.known;
        // Without a summary the daemon has met the controller anew, so quickly that the page is still
        // open. Whether it still has those settings shows when it is read again.
        let Some(summary) = summary else {
            if known.forgets() {
                known.unsaved.set(Some(false));
                self.recently_saved.set(false); // about an earlier change
                self.toasts.add_toast(adw::Toast::builder().title(FORGOTTEN).timeout(0).build());
            }
            return;
        };
        if matches!((known.rev.get(), commands::revision(summary)), (Some(k), Some(r)) if r < k) {
            return;
        }
        let before = known.unsaved.replace(commands::unsaved(summary));
        if before == Some(true) && !known.forgets() {
            // All that was pending, maybe also from a profile that was open before this one.
            self.show_saved("Saved to the controller.".to_owned());
        }
        let active = commands::active_saved(summary);
        if known.active_saved.replace(active) != active {
            self.known_changed();
        }
    }

    /// The status bar says for a few seconds what was saved, from its next refresh on.
    fn show_saved(self: &Rc<Self>, text: String) {
        *self.saved_text.borrow_mut() = text;
        self.recently_saved.set(true);
        let n = self.saved_gen.get().wrapping_add(1);
        self.saved_gen.set(n);
        let c = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            if let Some(c) = c.upgrade()
                && c.saved_gen.get() == n
            {
                c.recently_saved.set(false);
                c.refresh_status();
            }
        });
    }

    /// Picks what the status bar shows (see [`status_state`]).
    fn refresh_status(&self) {
        // A profile's page says in its heading whether that one is active.
        let active = matches!(self.target, Target::Controller).then(|| self.active_name()).flatten();
        let active = active.map(|n| format!("{n} active"));
        let info = self.device_info.borrow();
        self.bar.set_info(&info_line(&[active.as_deref().unwrap_or(""), &info.0, &info.1]));

        let key = *self.current.borrow();
        let pages = self.edit_pages.borrow();
        // Also of a page that the user has left meanwhile. Unsaved changes on the visible one come first:
        // Revert and Apply are about those.
        let mut failed = pages.iter().filter(|p| p.dirty.get() && p.write_failed.get() && !p.error.borrow().is_empty());
        let error = failed.find(|p| p.key == key || !self.cur_dirty.get()).map(|p| {
            let what = if p.key == key { "Not".to_owned() } else { format!("{} not", section_title(p.key)) };
            format!("{what} {}", p.error.borrow())
        });
        let pending =
            self.known.forgets() && !self.is_file() || pages.iter().any(|p| p.dirty.get() && p.saves_itself());
        let activity = self.activity.borrow();
        let state = status_state(
            self.slow.get() && !activity.is_empty(),
            error.is_some(),
            self.cur_dirty.get(),
            pending,
            !activity.is_empty(),
            self.recently_saved.get(),
        );
        if matches!(state, Status::Failed | Status::Unsaved | Status::Pending) {
            self.recently_saved.set(false); // about earlier changes
        }
        let (text, icon) = match state {
            Status::Running => (format!("{activity}\u{2026}"), None),
            Status::Failed => (error.unwrap_or_default(), Some("dialog-error-symbolic")),
            Status::Unsaved => {
                (format!("Unsaved changes in {}: {}", self.name(), section_title(key)), Some("document-edit-symbolic"))
            }
            Status::Pending => ("Not saved yet".to_owned(), None),
            Status::Saved => (self.saved_text.borrow().clone(), Some("object-select-symbolic")),
            Status::Nothing => (String::new(), None),
        };
        self.bar.set_message(&text, icon, state == Status::Failed);
        self.bar.show_buttons(self.cur_dirty.get());
    }

    /// Runs requests in order on a worker; shows the progress of longer ones; `then` gets the results.
    /// Does nothing once the controller is gone: the requests could reach the next one.
    pub fn run(
        self: &Rc<Self>,
        label: &str,
        cmds: Vec<Args>,
        stop_on_error: bool,
        then: impl FnOnce(&Rc<Ctl>, Vec<Result<Value, RpcError>>) + 'static,
    ) {
        if self.busy.get() || !self.connected.get() {
            return;
        }
        self.set_busy(true, if has_steps(&cmds) { label } else { "" });
        self.bar.begin(label);
        let dev = self.device_arg();
        let cmds = cmds.into_iter().map(|c| commands::with_device(c, dev.as_deref())).collect();
        let rx = client::spawn_job(self.path.clone(), cmds, stop_on_error);
        let ctl = self.clone();
        glib::spawn_future_local(async move {
            let mut then = Some(then);
            while let Ok(msg) = rx.recv().await {
                match msg {
                    JobMsg::Progress(p) => {
                        if let Some(f) = p.fraction() {
                            ctl.bar.set_fraction(f);
                        }
                    }
                    JobMsg::Done(results) => {
                        ctl.set_busy(false, "");
                        if results.iter().any(Result::is_err) {
                            ctl.show_progress(None); // it must not look as if it still went on
                        }
                        for v in results.iter().flatten() {
                            if commands::foreign_change(ctl.known.rev.get(), v) {
                                ctl.known.stale.set(true);
                            }
                            ctl.known.rev.set(commands::revision(v).or(ctl.known.rev.get()));
                            if let (true, Some(saved)) = (ctl.live(), v.get("saved").and_then(Value::as_bool)) {
                                ctl.known.unsaved.set(Some(!saved));
                            }
                        }
                        if let Some(t) = then.take() {
                            t(&ctl, results);
                        }
                        ctl.catch_up();
                        return;
                    }
                }
            }
            // Worker vanished without a result.
            ctl.set_busy(false, "");
            ctl.catch_up();
        });
    }

    /// A question that takes a second or more, while the page stays usable. The daemon does one thing after the other, so
    /// this waits for what a page saves by itself, and such a page waits for this: its write would look stuck.
    pub async fn ask_beside(&self, cmd: Args) -> Result<Value, RpcError> {
        let saving = || self.edit_pages.borrow().iter().any(|p| p.dirty.get() && p.saves_itself());
        while self.connected.get() && (self.busy.get() || saving()) {
            glib::timeout_future(Duration::from_millis(100)).await;
        }
        let gone = || Err(RpcError::Transport("no reply".into()));
        if !self.connected.get() {
            return gone(); // it could reach the next controller
        }
        self.asking.set(true);
        let cmd = commands::with_device(cmd, self.device_arg().as_deref());
        let rx = client::spawn_job(self.path.clone(), vec![cmd], true);
        let mut reply = None;
        while let Ok(msg) = rx.recv().await {
            if let JobMsg::Done(mut r) = msg {
                reply = r.pop();
                break;
            }
        }
        self.asking.set(false);
        reply.unwrap_or_else(gone)
    }

    /// Shows a daemon message in the banner above the pages.
    fn show_load_error(self: &Rc<Self>, msg: &str) {
        // Edits still have to be moved onto what the controller holds (see `apply_page`); without
        // any, `refresh` would only repeat the failed reading.
        self.known.stale.set(self.any_dirty());
        *self.load_error.borrow_mut() = Some(msg.to_owned());
        self.needs_read.borrow().iter().for_each(|w| w.set_sensitive(false));
        // It was maybe read for the write of a page that saves by itself: that one needs Apply and
        // Revert now.
        self.dirty_pages().iter().filter(|p| p.instant.get()).for_each(|p| p.write_failed.set(true));
        if matches!(self.target, Target::Controller) {
            self.notify_listeners(); // a profile on this computer that is open cannot be put on it
        }
        self.update_chrome();
    }

    /// The banner on every page: a failed reading, or that the controller runs another profile.
    fn update_banner(&self) {
        if self.dinput.get() && !self.is_file() {
            self.banner.set_title(DINPUT_BANNER);
            self.banner.set_button_label(None);
            return self.banner.set_revealed(true);
        }
        let own = self.known.active() == Some(self.slot());
        let other = self.active_name().filter(|_| matches!(self.target, Target::Slot(_)) && !own);
        let (text, button) = match (self.load_error.borrow().as_ref(), other) {
            (Some(e), _) => (e.clone(), "Retry".to_owned()),
            (None, Some(other)) => {
                // Also after a failed activation: this says nothing about the reason. The name of this
                // profile is right below; two names in one sentence are easily mixed up.
                (
                    format!("This profile is not active. The controller uses {other}."),
                    "Activate this profile".to_owned(),
                )
            }
            _ => return self.banner.set_revealed(false),
        };
        self.banner.set_title(&glib::markup_escape_text(&text));
        // The label takes an underscore for a mnemonic.
        self.banner.set_button_label(Some(&button.replace('_', "__")));
        self.banner.set_revealed(true);
    }

    fn banner_clicked(self: &Rc<Self>) {
        if self.load_error.borrow().is_some() {
            self.load();
        } else {
            self.activate(Some(self.slot()), false);
        }
    }

    /// The write of a page that saves by itself: the page stays usable, and nothing is read again
    /// afterwards, because the daemon has compared what the controller holds.
    fn write_quietly(self: &Rc<Self>, page: Rc<EditPage>) {
        // Moved and put back, easily within one drag: nothing to write, nor to fill in again.
        if !page.write_failed.get() && page.build_commands(self).is_ok_and(|c| c.is_empty()) {
            page.dirty.set(false);
            self.update_chrome();
            return self.refresh();
        }
        self.quiet.set(Some(page.key));
        let p = page.clone();
        self.apply_page(page, move |c| {
            *p.base.borrow_mut() = c.shown();
            c.notify_listeners();
            c.update_chrome();
        });
    }

    /// The lighting effect that a page is about to write, as its command.
    pub fn chosen_effect(self: &Rc<Self>) -> Option<Args> {
        self.dirty_pages().iter().find_map(|p| p.build_commands(self).ok()?.into_iter().find(is_effect))
    }

    /// The controller has got `led` as its lighting effect, but not from a page: Revert must not bring back the one from
    /// before. `replaces`: the choice from before that, which must not be written any more. Everything else that is not
    /// saved stays.
    pub fn effect_set(self: &Rc<Self>, led: LedEffect, replaces: Option<&Args>) {
        for p in self.dirty_pages() {
            p.undo.borrow_mut().led = None;
            p.tried.borrow_mut().iter_mut().for_each(|sent| sent.retain(|c| !is_effect(c)));
            let chosen = p.build_commands(self).ok().and_then(|cmds| cmds.into_iter().find(is_effect));
            if let Some(c) = chosen.filter(|c| Some(c) == replaces) {
                // As if the page had been filled with it: then it is no edit (see `rebase`).
                let base = p.base.borrow().clone();
                if let Some(new) = with_commands(&base, &[c]) {
                    *p.base.borrow_mut() = new;
                }
            }
        }
        *self.led.borrow_mut() = Some(led);
        self.after_load();
    }

    /// Takes over what was just written, as if it had been read.
    fn adopt(self: &Rc<Self>, cmds: &[Args]) {
        let Some(new) = with_commands(&self.shown(), cmds) else {
            self.known.stale.set(true);
            return;
        };
        if let Some(s) = self.known.slots.borrow_mut().get_mut(self.slot()) {
            *s = Ok(new.0.clone());
        }
        self.show(new);
    }

    /// The effect to preview is no part of a profile on this computer.
    fn shown(&self) -> Shown {
        (self.profile.borrow().clone(), self.led.borrow().filter(|_| !self.is_file()))
    }

    fn show(&self, (profile, led): Shown) {
        *self.profile.borrow_mut() = profile;
        if !self.is_file() {
            *self.led.borrow_mut() = led;
        }
    }

    /// Fills a new page.
    pub fn start(self: &Rc<Self>) {
        if let Target::File(e) = &self.target {
            *self.profile.borrow_mut() = Some(e.slot.clone());
            self.steps.borrow_mut().clone_from(&e.steps);
            self.after_load();
        } else if self.dinput.get() {
            self.known_changed();
        } else if self.known.list.borrow().is_none() || self.known.stale.get() {
            self.load();
        } else {
            self.show_known();
        }
    }

    /// (Re)loads the profiles, the active slot and the LED effect.
    pub fn load(self: &Rc<Self>) {
        self.load_then(|_| {});
    }

    /// [`Ctl::load`], then `then` if it worked.
    fn load_then(self: &Rc<Self>, then: impl FnOnce(&Rc<Ctl>) + 'static) {
        if self.busy.get() {
            return;
        }
        // Before the reading, so that a failed one is not repeated without end.
        self.known.stale.set(false);
        self.known.rev.set(None);
        self.run(
            "Reading the controller",
            vec![commands::profile_get_all(), commands::led_get()],
            false,
            move |ctl, res| {
                let mut it = res.into_iter();
                let read = match it.next() {
                    Some(Ok(v)) => commands::parse_all(&v),
                    Some(Err(e)) => Err(load_error_text(&e)),
                    None => return,
                };
                ctl.known.unread.set(read.is_err());
                let (list, slots) = match read {
                    Ok(l) => l,
                    Err(m) => return ctl.show_load_error(&m),
                };
                *ctl.known.led.borrow_mut() = it.next().and_then(Result::ok).and_then(|v| commands::parse_led(&v).ok());
                *ctl.known.list.borrow_mut() = Some(list);
                *ctl.known.slots.borrow_mut() = slots;
                if ctl.show_known() {
                    then(ctl);
                }
            },
        );
    }

    /// Fills the pages from what is known of the controller; false if the profile cannot be shown.
    /// When it is shown for the first time it also becomes the active one: the lighting is then
    /// visible and the buttons can be tried at once. That is not saved to the flash.
    fn show_known(self: &Rc<Self>) -> bool {
        let first = self.profile.borrow().is_none();
        if let Target::Slot(n) = self.target {
            let error = match self.known.slots.borrow().get(n) {
                Some(Ok(Some(s))) => {
                    *self.profile.borrow_mut() = Some(s.clone());
                    None
                }
                Some(Err(m)) => Some(m.clone()),
                _ => Some("This profile is not on the controller any more.".to_owned()),
            };
            if let Some(m) = error {
                self.show_load_error(&m);
                return false;
            }
        }
        self.load_error.take();
        self.needs_read.borrow().iter().for_each(|w| w.set_sensitive(true));
        self.after_load();
        if let Target::Slot(n) = self.target
            && first
            && self.known.active() != Some(n)
        {
            self.activate(Some(n), false);
        }
        true
    }

    /// What the controller runs, as the menus name it ("Profile 1: GTA", "Factory default");
    /// `None` before the list is read.
    pub fn active_name(&self) -> Option<String> {
        let list = self.known.list.borrow();
        let l = list.as_ref()?;
        let s = usize::from(l.cur_slot);
        Some(if s < 3 {
            model::slot_title(s, l.slots.get(s).and_then(|i| i.name.as_deref()), true)
        } else {
            model::NO_PROFILE.to_owned()
        })
    }

    /// Shows the profile again after it was read or changed.
    pub fn after_load(self: &Rc<Self>) {
        let pages: Vec<_> = self.edit_pages.borrow().clone();
        let flags: Vec<_> = pages.iter().map(|p| (p.key, p.dirty.get())).collect();
        let keep = pages_to_reload(&flags);
        for p in pages.iter().filter(|p| keep.contains(&p.key)) {
            p.reload(self);
        }
        for p in pages.iter().filter(|p| !keep.contains(&p.key)) {
            p.rebase(self);
        }
        self.saved_macro.set(None);
        self.known_changed();
    }

    /// Shows what is known of the controller; the settings pages stay as they are.
    pub fn known_changed(self: &Rc<Self>) {
        for a in self.arts.borrow().iter() {
            a.set_active_profile(self.known.active().filter(|_| !self.is_file()));
        }
        self.notify_listeners();
        self.update_chrome();
    }

    pub fn notify_listeners(self: &Rc<Self>) {
        let n = self.listeners.borrow().len();
        for i in 0..n {
            let l = std::mem::replace(&mut self.listeners.borrow_mut()[i], Box::new(|_| {}));
            l(self);
            self.listeners.borrow_mut()[i] = l;
        }
    }

    /// A state event with a changed profile summary. Another active profile (switched with the
    /// controller's own button, or by another client) shows at once, but what is being edited stays;
    /// a change made elsewhere is read, unless pages hold unsaved edits.
    pub fn profiles_changed(self: &Rc<Self>, summary: Option<&Value>) {
        match summary {
            // The running request may be the reason.
            Some(s) if self.busy.get() => {
                *self.missed.borrow_mut() = Some(s.clone());
                return;
            }
            Some(s) => self.take_in(s, true),
            None => self.known.stale.set(true),
        }
        self.refresh();
    }

    fn take_in(self: &Rc<Self>, summary: &Value, check_news: bool) {
        let rev = self.known.rev.get().zip(commands::revision(summary));
        if rev.is_some_and(|(known, event)| event < known) {
            return; // older than the last reply
        }
        if let Some(a) = summary.get("active")
            && self.known.set_active(a.as_u64().map(|n| n as usize).filter(|n| *n < 3))
        {
            self.known_changed();
        }
        if check_news && self.is_news(summary) {
            self.known.stale.set(true);
        }
    }

    /// Takes in the event that came while requests were running.
    fn catch_up(self: &Rc<Self>) {
        if self.busy.get() {
            return; // another request followed; its end gets here again
        }
        if let Some(m) = self.missed.take() {
            // Without revisions (old daemon) there is no telling whose change it was.
            self.take_in(&m, self.known.rev.get().is_some());
        }
        self.refresh();
    }

    /// Does the page show something of the controller that somebody else has changed?
    fn outdated(&self) -> bool {
        self.known.stale.get() && !self.is_file()
    }

    /// Reads the controller again if somebody else changed it; with unsaved edits, or while a
    /// request runs, that waits until they are written or dropped.
    fn refresh(self: &Rc<Self>) {
        if self.outdated() && !self.busy.get() && !self.any_dirty() {
            self.load();
        }
    }

    /// Does a state event tell of a change that is not the app's own? Reading everything again after
    /// each own save would lock the page.
    fn is_news(&self, summary: &Value) -> bool {
        let led = || summary.get("led").and_then(|l| LedEffect::deserialize(l).ok());
        news(self.known.rev.get(), commands::revision(summary), led(), *self.known.led.borrow())
    }

    fn dirty_pages(&self) -> Vec<Rc<EditPage>> {
        self.edit_pages.borrow().iter().filter(|p| p.dirty.get()).cloned().collect()
    }

    /// Runs `f` as soon as no request runs.
    pub fn when_idle(self: &Rc<Self>, f: impl FnOnce(&Rc<Ctl>) + 'static) {
        if !self.busy.get() {
            return f(self);
        }
        let c = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(100), move || c.when_idle(f));
    }

    /// Writes the pages with unsaved edits, each after the previous one, then runs `go`. If a write
    /// fails it ends there.
    pub fn save_all(self: &Rc<Self>, go: impl FnOnce(&Rc<Ctl>) + 'static) {
        self.when_idle(move |c| {
            let Some(page) = c.dirty_pages().into_iter().next() else { return go(c) };
            page.cancel_write();
            c.apply_page(page, move |c| {
                c.after_write();
                c.save_all(go);
            });
        });
    }

    /// The one place that asks about unsaved edits: runs `go` once there are none left, saved or
    /// discarded. A page that saves by itself is not asked about, its write is only brought forward.
    pub fn leave(self: &Rc<Self>, go: impl FnOnce(&Rc<Ctl>) + 'static) {
        let n = self.leaving.get().wrapping_add(1);
        self.leaving.set(n);
        let go = move |c: &Rc<Ctl>| {
            if c.leaving.get() == n {
                go(c);
            }
        };
        self.when_idle(move |c| {
            let asked: Vec<_> = c.dirty_pages().into_iter().filter(|p| !p.saves_itself()).collect();
            if asked.is_empty() {
                return c.save_all(go);
            }
            if c.leaving.get() != n {
                return; // the later attempt asks
            }
            let titles: Vec<_> = asked.iter().map(|p| section_title(p.key)).collect();
            let heading = format!("Unsaved changes in {}", c.name());
            let d = adw::MessageDialog::new(Some(&c.window), Some(&heading), Some(&leave_body(&titles)));
            d.add_response("cancel", "Cancel");
            d.add_response("discard", "Discard");
            d.add_response("apply", "Apply");
            d.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
            d.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
            d.set_default_response(Some("cancel"));
            d.set_close_response("cancel");
            let (c, go) = (c.clone(), Cell::new(Some(go)));
            d.connect_response(None, move |_, r| {
                let Some(go) = go.take().filter(|_| r != "cancel") else { return };
                if r == "discard" { c.discard(asked.clone(), go) } else { c.save_all(go) }
            });
            d.present();
        });
    }

    /// Drops the edits of these pages, then leaves. If a failed write cannot be taken back, that is asked
    /// about: the controller may not answer for long, and the page must not be a trap.
    fn discard(self: &Rc<Self>, pages: Vec<Rc<EditPage>>, go: impl FnOnce(&Rc<Ctl>) + 'static) {
        self.take_back(pages.clone(), move |c, done| {
            let Err(m) = done else { return c.save_all(go) };
            let body = format!("The controller may still use them. Reason: {m}");
            let d = adw::MessageDialog::new(Some(&c.window), Some("Your changes could not be undone"), Some(&body));
            d.add_response("cancel", "Stay");
            d.add_response("leave", "Leave anyway");
            d.add_response("again", "Try again");
            d.set_response_appearance("leave", adw::ResponseAppearance::Destructive);
            d.set_response_appearance("again", adw::ResponseAppearance::Suggested);
            d.set_default_response(Some("cancel"));
            d.set_close_response("cancel");
            let (c, go) = (c.clone(), Cell::new(Some(go)));
            d.connect_response(None, move |_, r| {
                let Some(go) = go.take().filter(|_| r != "cancel") else { return };
                if r == "again" {
                    return c.discard(pages.clone(), go);
                }
                pages.iter().for_each(|p| p.reload(&c));
                c.update_chrome();
                c.save_all(go);
            });
            d.present();
        });
    }

    /// Drops the edits of these pages. After a failed write that takes a write too: the stored values go back
    /// to the controller. If that fails, the pages stay as they are, and `then` gets the reason.
    fn take_back(self: &Rc<Self>, pages: Vec<Rc<EditPage>>, then: impl FnOnce(&Rc<Ctl>, Result<(), String>) + 'static) {
        let undo: Vec<Args> = pages.iter().flat_map(|p| p.undo.borrow().commands()).collect();
        let drop_edits = |c: &Rc<Ctl>, pages: &[Rc<EditPage>]| {
            pages.iter().for_each(|p| p.reload(c));
            c.update_chrome();
        };
        if undo.is_empty() {
            drop_edits(self, &pages);
            return then(self, Ok(()));
        }
        let cmds = undo.iter().map(|c| self.fill_slot(c.clone())).collect();
        self.run("Undoing your changes", cmds, false, move |ctl, res| {
            // The profile was deleted meanwhile, or a macro of it: there is nothing to go back to.
            let refused = |e: &&RpcError| e.code() == Some("bad_args");
            let errors = || res.iter().filter_map(|r| r.as_ref().err());
            let unsure = |v: &Value| commands::unconfirmed(v) || v["saved"] == false;
            let failed = errors().find(|e| !refused(e)).map(RpcError::message).or_else(|| {
                let unsure = res.iter().flatten().any(unsure);
                unsure.then(|| "The controller did not confirm the old settings.".to_owned())
            });
            if let Some(m) = failed {
                for p in pages.iter().filter(|p| !p.undo.borrow().commands().is_empty()) {
                    *p.error.borrow_mut() = format!("undone: {m}");
                    p.tried.borrow_mut().push(p.undo.borrow().commands());
                }
                ctl.update_chrome();
                return then(ctl, Err(m));
            }
            if errors().next().is_some() {
                ctl.known.stale.set(true);
                ctl.toast_lasting("Your changes could not be undone: the profile has changed meanwhile. Check it.");
            } else {
                ctl.adopt(&undo);
                ctl.show_saved("Your changes are undone.".to_owned());
            }
            drop_edits(ctl, &pages);
            then(ctl, Ok(()));
        });
    }

    pub fn update_chrome(&self) {
        let key = *self.current.borrow();
        let pages = self.edit_pages.borrow();
        // An instant page writes by itself: no Apply bar for the moment until its write starts.
        let cur_dirty = pages.iter().any(|p| p.key == key && p.needs_apply());
        self.cur_dirty.set(cur_dirty);
        self.refresh_status();
        for (k, dot) in self.dots.borrow().iter() {
            dot.set_visible(pages.iter().any(|p| p.key == *k && p.dirty.get()));
        }
        drop(pages);
        self.update_heading();
        self.update_banner();
        self.chrome_listeners.borrow().iter().for_each(|l| l());
    }

    fn update_heading(&self) {
        self.heading.name.set_text(&self.name());
        self.heading.line.set_text(&match self.target {
            Target::Slot(n) => {
                let active = if self.known.active() == Some(n) { "Active" } else { "Not active" };
                format!("Profile {} on the controller \u{b7} {active}", n + 1)
            }
            _ => "Only on this computer".to_owned(),
        });
    }

    /// Makes a saved slot (or none) the active profile. Without `persist` that lasts until the
    /// controller is switched off or something is saved to it; it costs no flash write.
    ///
    /// Only the active marker changes, so unsaved edits do not matter. It is shown at once and read
    /// again if the controller did not follow.
    pub fn activate(self: &Rc<Self>, slot: Option<usize>, persist: bool) {
        if self.busy.get() {
            return;
        }
        self.known.set_active(slot);
        let saved = &self.known.active_saved;
        if persist && saved.get().is_some() {
            saved.set(Some(Some(true))); // shown at once, too
        }
        self.known_changed();
        // The flash write takes seconds, and what is clicked meanwhile would be dropped.
        if !persist {
            self.quiet.set(Some(*self.current.borrow()));
        }
        self.run(
            "Switching the active profile",
            vec![commands::profile_activate(slot, persist)],
            true,
            move |ctl, res| {
                let what = ctl.active_name().unwrap_or_default();
                match res.first() {
                    Some(Ok(v)) if !commands::unconfirmed(v) => {
                        if persist {
                            ctl.toast(&format!("{what} is active."));
                        }
                        return;
                    }
                    Some(Ok(_)) => ctl.toast(&format!("{what} activated, but the controller did not confirm it.")),
                    Some(Err(e)) => ctl.toast_error(e),
                    None => {}
                }
                // Not known before the next state event, unless one has told already.
                let saved = &ctl.known.active_saved;
                if persist && saved.get() == Some(Some(true)) {
                    saved.set(Some(None));
                }
                ctl.load();
            },
        );
    }

    /// Debug aid (screenshot helper): changes every combo row, switch and scale of the visible page
    /// once, as a user would, and returns how many controls it touched.
    pub fn poke_controls(&self) -> usize {
        fn walk(w: &gtk::Widget, n: &mut usize) {
            if let Some(c) = w.downcast_ref::<adw::ComboRow>() {
                let items = c.model().map_or(0, |m| m.n_items());
                if items > 1 {
                    c.set_selected((c.selected() + 1) % items);
                    *n += 1;
                }
            } else if let Some(s) = w.downcast_ref::<gtk::Switch>() {
                s.set_active(!s.is_active());
                *n += 1;
            } else if let Some(s) = w.downcast_ref::<gtk::Scale>() {
                let a = s.adjustment();
                s.set_value(if s.value() + a.step_increment() <= a.upper() {
                    s.value() + a.step_increment()
                } else {
                    a.lower()
                });
                *n += 1;
            }
            let mut ch = w.first_child();
            while let Some(c) = ch {
                walk(&c, n);
                ch = c.next_sibling();
            }
        }
        let mut n = 0;
        if let Some(w) = self.stack.visible_child() {
            walk(&w, &mut n);
        }
        n
    }

    pub fn any_dirty(&self) -> bool {
        self.edit_pages.borrow().iter().any(|p| p.dirty.get())
    }

    fn show_section(&self, key: &'static str) {
        *self.current.borrow_mut() = key;
        self.lock_content();
        self.stack.set_visible_child_name(key);
        let s = CONTROLLER_SECTIONS.iter().chain(PROFILE_SECTIONS).find(|s| s.key == key).expect("section");
        self.content_page.set_title(s.title);
        self.split.set_show_content(true);
        self.update_chrome();
    }

    /// The key of the visible page.
    pub fn section(&self) -> &'static str {
        *self.current.borrow()
    }

    /// Runs `f` with the visible page if it has edits. While a request runs that waits: Apply and Revert
    /// show, so the click counts.
    fn with_edits(self: &Rc<Self>, f: impl FnOnce(&Rc<Ctl>, Rc<EditPage>) + 'static) {
        let key = *self.current.borrow();
        self.when_idle(move |c| {
            let page = c.edit_pages.borrow().iter().find(|p| p.key == key && p.dirty.get()).cloned();
            if let Some(page) = page {
                f(c, page);
            }
        });
    }

    /// Drops the visible page's edits (the Revert button).
    pub fn revert(self: &Rc<Self>) {
        self.with_edits(|c, page| {
            c.take_back(vec![page], |c, done| {
                if done.is_ok() {
                    c.refresh();
                }
            });
        });
    }

    /// Has a write failed of which nobody knows how far it got?
    pub fn in_doubt(&self) -> bool {
        self.edit_pages.borrow().iter().any(|p| !p.undo.borrow().commands().is_empty())
    }

    /// Whether Apply and Revert (buttons, Ctrl+S, Ctrl+Z) can act now.
    pub fn can_edit_action(&self) -> bool {
        crate::menu::edit_actions_enabled(self.cur_dirty.get(), self.slow.get())
    }

    /// Writes the visible page's edits (the Apply button).
    pub fn apply(self: &Rc<Self>) {
        self.with_edits(|c, page| c.apply_page(page, Self::after_write));
    }

    /// Shows what was written; also with edits on other pages: they are kept.
    fn after_write(self: &Rc<Self>) {
        if self.outdated() { self.load() } else { self.after_load() }
    }

    /// Writes one page's edits; `next` runs after a successful write and shows what it needs
    /// (pages with unsaved edits keep them, see [`pages_to_reload`]).
    ///
    /// If somebody else changed the controller, that is read first: the page writes all its fields.
    fn apply_page(self: &Rc<Self>, page: Rc<EditPage>, next: impl FnOnce(&Rc<Ctl>) + 'static) {
        if self.busy.get() {
            return;
        }
        if self.outdated() {
            let quiet = self.quiet.get();
            // Reading forgets a failed write that has reached the controller; it still has to be saved.
            let (failed, undo) = (page.write_failed.get(), page.undo.borrow().clone());
            return self.load_then(move |c| {
                page.write_failed.set(failed);
                *page.undo.borrow_mut() = undo;
                c.quiet.set(quiet);
                c.apply_page(page, next);
            });
        }
        let failed = page.write_failed.get();
        page.rebase(self);
        let mut cmds = match page.build_commands(self) {
            Ok(c) => c,
            Err(m) => return self.toast(&m),
        };
        // The write that failed may have reached the controller: then nothing differs any more, but
        // the daemon does not save it by itself.
        if failed && !self.is_file() && self.known.forgets() && !cmds.iter().any(|c| c[1] == "set") {
            cmds.push(commands::settings_commit());
            page.dirty.set(true); // until that has worked
        }
        if cmds.is_empty() {
            self.quiet.set(None);
            page.reload(self);
            self.update_chrome();
            return next(self);
        }
        if self.is_file() {
            self.quiet.set(None);
            let saved = self.change_file(|e| {
                let new = with_commands(&(Some(e.slot.clone()), None), &cmds).and_then(|(p, _)| p);
                e.slot = new.ok_or("These settings do not fit the profile.")?;
                for c in cmds.iter().filter(|c| c[0] == "macro") {
                    let up = serde_json::from_str(&c[2]).map_err(|e| e.to_string())?;
                    library::add_macro(&mut e.slot, &mut e.steps, &up)?;
                }
                Ok(())
            });
            page.write_failed.set(saved.is_err());
            if let Err(m) = saved {
                self.toast(&m);
                *page.error.borrow_mut() = format!("saved: {m}");
                return self.update_chrome();
            }
            page.dirty.set(false);
            self.update_chrome();
            return next(self);
        }
        let sent = cmds.clone();
        let live = self.live() && page.instant.get();
        let cmds = cmds.into_iter().map(|c| self.fill_slot(c));
        let cmds = cmds.map(|c| if live && c[..2] == ["settings", "set"] { commands::live(c) } else { c }).collect();
        let edits = page.edits.get();
        self.run("Writing to the controller", cmds, true, move |ctl, res| {
            let failed = res.iter().find_map(|r| r.as_ref().err());
            page.write_failed.set(failed.is_some());
            // A macro that was added: only the controller tells how its record looks now.
            let macros = sent.iter().any(|c| c[0] == "macro");
            if let Some(e) = failed {
                ctl.toast_error(e);
                // A refused command wrote nothing.
                let refused = |r: &Result<_, RpcError>| matches!(r, Err(e) if e.code() == Some("bad_args"));
                let written = res.iter().position(refused).unwrap_or(sent.len());
                let rings = ctl.known.extras.borrow().stored_rings();
                page.undo.borrow_mut().note(&ctl.shown(), &sent[..written], rings);
                page.tried.borrow_mut().push(sent[..written].to_vec());
                ctl.known.stale.set(ctl.known.stale.get() || macros);
                *page.error.borrow_mut() = format!("saved: {}", e.message());
                ctl.update_chrome();
                return;
            }
            let unverified = res.iter().filter_map(|r| r.as_ref().ok()).any(commands::unconfirmed);
            page.undo.take();
            // Edited meanwhile (a page that saves by itself): those edits have their own write.
            page.dirty.set(page.edits.get() != edits);
            ctl.adopt(&sent);
            ctl.known.stale.set(ctl.known.stale.get() || macros);
            if !unverified && !ctl.known.forgets() {
                ctl.show_saved(format!("Saved to {}.", ctl.name()));
            }
            ctl.update_chrome();
            if unverified {
                // Also if `next` goes on with another page: read what it really holds.
                ctl.known.stale.set(true);
                let done = if ctl.known.forgets() { "Sent to the controller" } else { "Saved" };
                ctl.toast(&format!("{done}, but reading the controller back did not confirm every value."));
            }
            next(ctl);
            if unverified {
                ctl.load(); // nothing if `next` is reading already
            }
        });
    }

    /// Changes the profile of a page that is about one on this computer, first in its file.
    pub fn change_file(self: &Rc<Self>, change: impl FnOnce(&mut Entry) -> Result<(), String>) -> Result<(), String> {
        let mut e = self.entry().ok_or("This profile is not on this computer.")?;
        change(&mut e)?;
        e.saved = Some(library::today());
        library::write(&e)?;
        *self.profile.borrow_mut() = Some(e.slot);
        *self.steps.borrow_mut() = e.steps;
        self.show_saved(format!("Saved to {} on this computer.", self.name()));
        Ok(())
    }

    /// The profile of this page as a file on this computer, with what was saved since it opened.
    pub fn entry(&self) -> Option<Entry> {
        let Target::File(e) = &self.target else { return None };
        Some(Entry { slot: self.profile.borrow().clone()?, steps: self.steps.borrow().clone(), ..(**e).clone() })
    }

    /// The page has closed. Its widgets and the hooks that fill them hold each other.
    pub fn close(&self) {
        // The vibration test stops its motors: nothing is left to do that afterwards.
        self.connected.set(false);
        // Nor is anything saved any more that a waiting `leave` could go on after.
        self.leaving.set(self.leaving.get().wrapping_add(1));
        self.chrome_listeners.borrow().iter().for_each(|l| l());
        for p in self.edit_pages.take() {
            p.cancel_write();
            p.reload.take();
            p.commands.take();
        }
        self.listeners.take();
        self.chrome_listeners.take();
        self.arts.take();
        self.buttons_art.take();
    }

    /// Resolves the slot placeholder.
    fn fill_slot(&self, mut c: Args) -> Args {
        for a in c.iter_mut().filter(|a| **a == CURRENT_SLOT.to_string()) {
            *a = self.slot().to_string();
        }
        c
    }
}

/// Command templates built by the pages use this as a placeholder for the slot of the edited
/// profile. No controller has such a slot, so an unresolved one is refused.
pub const CURRENT_SLOT: usize = usize::MAX;

/// See [`Ctl::is_news`]. `known` and `rev` are revisions, `None` from a daemon without them; the
/// star button of the controller changes the effect without a new revision.
fn news(known: Option<u64>, rev: Option<u64>, led: Option<LedEffect>, shown: Option<LedEffect>) -> bool {
    match (known, rev) {
        (Some(k), Some(r)) if r < k => false,
        (Some(k), Some(r)) if r == k => led.is_some() && led != shown,
        _ => true,
    }
}

fn is_effect(cmd: &Args) -> bool {
    cmd[..2] == ["settings", "led"]
}

/// `shown` after the commands of a page; `None` if a patch does not fit the profile.
fn with_commands(shown: &Shown, cmds: &[Args]) -> Option<Shown> {
    let (mut profile, mut led) = shown.clone();
    for c in cmds {
        let words: Vec<&str> = c.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["settings", "set", _, patch] => {
                let mut v = serde_json::to_value(profile.as_ref()?).ok()?;
                model::merge_patch(&mut v, &serde_json::from_str(patch).ok()?);
                profile = Some(serde_json::from_value(v).ok()?);
            }
            ["settings", "led", name] => {
                led = model::LED_CHOICES.iter().map(|c| c.0).find(|e| commands::led_set(*e)[2] == *name);
            }
            ["settings", "rings", "set", ..] => led = Some(EFFECT),
            _ => {}
        }
    }
    Some((profile, led))
}

/// Puts what differs between `from` and `new` into `merged`, which is what the controller holds (`now`) with
/// the edits found so far. `saved`: the macro that the editor has just saved; also returns the one that lost
/// its button to it.
fn merge(
    from: &Shown,
    mut new: Shown,
    now: &Shown,
    merged: Shown,
    saved: Option<usize>,
) -> Option<(Shown, Option<usize>)> {
    let lost = match (saved, &from.0, &mut new.0, &now.0) {
        (Some(i), Some(from), Some(new), Some(now)) => {
            model::keep_saved_button(&from.macros, &mut new.macros, &now.macros, i)
        }
        _ => None,
    };
    let json = |s: &Shown| serde_json::to_value(&s.0).unwrap_or(Value::Null);
    let mut profile = json(&merged);
    model::merge_edits(&json(from), &json(&new), &mut profile);
    let mut profile: Option<Slot> = serde_json::from_value(profile).ok()?;
    if let (Some(from), Some(new), Some(now), Some(p)) = (&from.0, &new.0, &now.0, &mut profile) {
        model::keep_chosen_buttons(&from.macros, &new.macros, &now.macros, &mut p.macros);
    }
    Some(((profile, if new.1 == from.1 { merged.1 } else { new.1 }), lost))
}

fn load_error_text(e: &RpcError) -> String {
    match e.code() {
        Some("unknown_command") => {
            "This version of the daemon cannot read or edit profiles yet. Update the daemon.".into()
        }
        Some("no_device") => {
            "The controller is not reachable right now. Wake it up or reconnect it, then retry.".into()
        }
        Some("device_busy") => "The controller is busy. Try again in a moment.".into(),
        _ => e.message(),
    }
}

/// The page of a controller or of one profile (see [`Target`]).
pub struct DeviceView {
    pub nav_page: adw::NavigationPage,
    pub ctl: Rc<Ctl>,
    side_list: gtk::ListBox,
    /// The parts that only the controller's page has: overview, title and firmware page.
    device: Option<(Overview, adw::WindowTitle, Option<Rc<FirmwarePage>>)>,
    pub version: gtk::Label,
}

struct Overview {
    page: gtk::Widget,
    art: Art,
    name: gtk::Label,
    connection: gtk::Label,
    active: adw::ActionRow,
    firmware: adw::ActionRow,
    id: adw::ActionRow,
    battery: Battery,
}

pub struct Battery {
    pub bar: gtk::LevelBar,
    pub label: gtk::Label,
}

pub fn display_name(d: &Device) -> String {
    match (d.name.is_empty(), d.model.is_empty()) {
        (false, _) => d.name.clone(),
        (true, false) => d.model.clone(),
        _ => d.id.clone(),
    }
}

/// Title and subtitle of the sidebar header, which is only 180-210 px wide: "8BitDo Ultimate 2
/// Wireless" does not fit on one line, so the brand goes into the subtitle and the model stays
/// readable. Names without the brand prefix stay whole.
pub fn split_brand(name: &str) -> (&str, &str) {
    match name.strip_prefix("8BitDo ") {
        Some(rest) if !rest.trim().is_empty() => (rest, "8BitDo"),
        _ => (name, ""),
    }
}

pub fn connection_text(c: &Connection) -> &'static str {
    match c {
        Connection::Dongle => "2.4 GHz dongle",
        Connection::Cable => "USB cable",
        Connection::Unknown => "Unknown",
    }
}

/// How the controller is connected, and its mode if that is not the usual one.
pub fn link_text(d: &Device) -> String {
    let how = connection_text(&d.connection);
    if d.mode == Mode::Dinput { format!("{how}, D-input mode") } else { how.to_owned() }
}

impl Default for Battery {
    fn default() -> Self {
        Self::new()
    }
}

impl Battery {
    pub fn new() -> Self {
        let bar = gtk::LevelBar::builder()
            .min_value(0.0)
            .max_value(100.0)
            .width_request(80)
            .valign(gtk::Align::Center)
            .build();
        bar.add_offset_value(gtk::LEVEL_BAR_OFFSET_LOW, 20.0);
        bar.add_offset_value(gtk::LEVEL_BAR_OFFSET_HIGH, 100.0);
        bar.update_property(&[gtk::accessible::Property::Label("Battery level")]);
        let label = gtk::Label::builder().width_chars(9).xalign(1.0).css_classes(["numeric"]).build();
        Battery { bar, label }
    }

    pub fn text(d: &Device) -> String {
        match d.battery_percent {
            Some(p) => format!("{p}%{}", if d.charging == Some(true) { " \u{26a1}" } else { "" }),
            None => "Unknown".into(),
        }
    }

    pub fn set(&self, d: &Device) {
        match d.battery_percent {
            Some(p) => {
                self.bar.set_value(f64::from(p.min(100)));
                self.bar.set_sensitive(true);
            }
            None => {
                self.bar.set_value(0.0);
                self.bar.set_sensitive(false);
            }
        }
        self.label.set_text(&Battery::text(d));
    }
}

pub fn plain_row(title: &str, subtitle: &str) -> adw::ActionRow {
    adw::ActionRow::builder().title(title).subtitle(subtitle).use_markup(false).build()
}

pub fn info_row(title: &str) -> adw::ActionRow {
    let row = plain_row(title, "");
    row.set_subtitle_selectable(true);
    row.add_css_class("property");
    row
}

impl DeviceView {
    /// `dev` is `None` for a profile on this computer without a controller.
    pub fn new(
        window: &adw::ApplicationWindow,
        path: PathBuf,
        dev: Option<&Device>,
        multi: bool,
        target: Target,
        known: Rc<Known>,
        open: Open,
    ) -> DeviceView {
        let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
        let banner = adw::Banner::builder().use_markup(true).build();
        let revert_btn = gtk::Button::with_label("Revert");
        let apply_btn = gtk::Button::builder().label("Apply").css_classes(["suggested-action"]).build();
        let content_area = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content_area.set_vexpand(true);
        content_area.append(&stack);
        stack.set_vexpand(true);

        let is_device = matches!(target, Target::Controller);
        let is_file = matches!(target, Target::File(_));
        let bar = StatusBar::new(&revert_btn, &apply_btn, !is_device);
        let (strip, heading) = build_heading(is_file);
        strip.set_visible(!is_device);
        let header = adw::HeaderBar::new();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&banner);
        toolbar.add_top_bar(&strip);
        toolbar.add_bottom_bar(&bar.root);
        // Raised: the status bar stands out from the page like the header bar does.
        toolbar.set_bottom_bar_style(adw::ToolbarStyle::Raised);
        toolbar.set_content(Some(&content_area));
        let toasts = window.content().and_downcast::<adw::ToastOverlay>().unwrap_or_default();
        let dinput = dev.is_some_and(|d| d.mode == Mode::Dinput);
        let sections = match (is_device, dinput) {
            (true, false) => CONTROLLER_SECTIONS,
            (true, true) => DINPUT_SECTIONS,
            (false, _) => PROFILE_SECTIONS,
        };
        let content_page =
            adw::NavigationPage::builder().title(sections[0].title).tag("content").child(&toolbar).build();

        let split = adw::NavigationSplitView::new();
        // Without a known effect, or with none, the preview starts with one that has colors.
        let led = if is_file {
            let now = model::shown_effect(*known.led.borrow());
            Rc::new(RefCell::new(Some(if now == LedEffect::Off { model::LED_CHOICES[0].0 } else { now })))
        } else {
            known.led.clone()
        };
        let ctl = Rc::new(Ctl {
            path,
            target,
            known,
            open,
            find: RefCell::default(),
            dev_id: RefCell::default(),
            model: dev.map(|d| d.model.clone()).unwrap_or_default(),
            firmware: RefCell::default(),
            on_cable: Cell::default(),
            extra_rev: Cell::default(),
            firmware_listeners: RefCell::default(),
            multi: Cell::new(multi),
            connected: Cell::new(dev.is_some() && !dinput),
            dinput: Cell::new(dinput),
            toasts,
            window: window.clone(),
            profile: RefCell::new(None),
            steps: RefCell::default(),
            led,
            arts: RefCell::new(Vec::new()),
            buttons_art: RefCell::new(None),
            edit_pages: RefCell::new(Vec::new()),
            listeners: RefCell::new(Vec::new()),
            chrome_listeners: RefCell::new(Vec::new()),
            busy: Cell::new(false),
            asking: Cell::new(false),
            saved_macro: Cell::new(None),
            quiet: Cell::new(None),
            bar,
            slow: Cell::new(false),
            busy_gen: Cell::new(0),
            progress_since: Cell::new(None),
            activity: RefCell::default(),
            device_info: RefCell::new((String::new(), String::new())),
            cur_dirty: Cell::new(false),
            recently_saved: Cell::new(false),
            saved_text: RefCell::default(),
            saved_gen: Cell::new(0),
            leaving: Cell::new(0),
            missed: RefCell::new(None),
            load_error: RefCell::new(None),
            needs_read: RefCell::default(),
            current: RefCell::new(sections[0].key),
            banner,
            content_area,
            stack: stack.clone(),
            heading,
            dots: RefCell::new(Vec::new()),
            content_page: content_page.clone(),
            split: split.clone(),
        });

        for (key, w) in pages::build(&ctl) {
            stack.add_named(&w, Some(key));
        }
        // What is on this computer is also on the controller's page, which says itself what needs it.
        if !is_device {
            ctl.needs_read.borrow_mut().push(stack.clone().upcast());
        }
        let side_title = adw::WindowTitle::new("", "");
        let device = dev.filter(|_| is_device).map(|dev| {
            let overview = build_overview(dev, &ctl);
            ctl.arts.borrow_mut().push(overview.art.clone());
            // Follows the controller: loads, its own profile button, activations from the app.
            let (c, row) = (Rc::downgrade(&ctl), overview.active.clone());
            ctl.chrome_listeners.borrow_mut().push(Box::new(move || {
                if let Some(n) = c.upgrade().and_then(|c| c.active_name()) {
                    row.set_subtitle(&n);
                }
            }));
            stack.add_named(&overview.page, Some("overview"));
            // Not in D-input mode, like in the list of pages.
            let fw = (!dinput).then(|| FirmwarePage::new(&ctl));
            if let Some(fw) = &fw {
                stack.add_named(&fw.widget, Some("firmware"));
            }
            (overview, side_title.clone(), fw)
        });
        stack.set_visible_child_name(sections[0].key);
        let put = is_file.then(|| pages::put_button(&ctl));
        if let Some(b) = &put {
            strip.append(b);
        }

        block_input(&ctl);

        // Chrome handlers
        {
            let c = Rc::downgrade(&ctl);
            apply_btn.connect_clicked(move |_| {
                if let Some(c) = c.upgrade() {
                    c.apply();
                }
            });
            let c = Rc::downgrade(&ctl);
            revert_btn.connect_clicked(move |_| {
                if let Some(c) = c.upgrade() {
                    c.revert();
                }
            });
            let c = Rc::downgrade(&ctl);
            ctl.banner.connect_button_clicked(move |_| {
                if let Some(c) = c.upgrade() {
                    c.banner_clicked();
                }
            });
        }

        // Sidebar
        let side_list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        for s in sections {
            // Plain rows (icon, title, dot): lower than action rows, so the sidebar stays compact.
            let line = gtk::Box::builder().spacing(10).margin_top(6).margin_bottom(6).margin_start(4).build();
            line.append(&gtk::Image::from_icon_name(s.icon));
            line.append(
                &gtk::Label::builder()
                    .label(s.title)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            let dot = gtk::Image::builder()
                .icon_name("media-record-symbolic")
                .css_classes(["accent"])
                .visible(false)
                .tooltip_text("Unsaved changes")
                .build();
            dot.update_property(&[gtk::accessible::Property::Label("Unsaved changes")]);
            line.append(&dot);
            let row = gtk::ListBoxRow::builder().child(&line).build();
            row.set_widget_name(s.key);
            ctl.dots.borrow_mut().push((s.key, dot));
            side_list.append(&row);
        }
        if is_device && !dinput {
            // Below the profiles: what belongs to the controller itself.
            side_list.set_header_func(|row, _| {
                if row.index() == 1 && row.header().is_none() {
                    row.set_header(Some(&controller_header()));
                }
            });
        }
        let show = {
            let c = Rc::downgrade(&ctl);
            move |row: &gtk::ListBoxRow| {
                let Some(c) = c.upgrade() else { return };
                if let Some(s) = sections.iter().find(|s| s.key == row.widget_name().as_str()) {
                    c.show_section(s.key);
                }
            }
        };
        // Only another page counts: the list selects its row again when it gets the focus, which must
        // not lead a narrow window away from the list.
        let (show2, c) = (show.clone(), Rc::downgrade(&ctl));
        side_list.connect_row_selected(move |_, row| {
            if let Some(row) = row
                && c.upgrade().is_some_and(|c| c.section() != row.widget_name().as_str())
            {
                show2(row);
            }
        });
        // In a narrow window the list covers the page: a click on the selected row leads back to it.
        side_list.connect_row_activated(move |_, row| show(row));
        if let Some(first) = side_list.row_at_index(0) {
            side_list.select_row(Some(&first));
        }

        let side_header = adw::HeaderBar::new();
        // Own Back button instead of the header's: the standard one activates `navigation.pop`,
        // which the split view takes first and only uses to hide its content (invisible while not
        // collapsed), so going back took two clicks. This one pops the page directly and, with
        // unsaved edits (the page then cannot be popped by gesture or shortcut), asks first.
        side_header.set_show_back_button(false);
        let back =
            gtk::Button::builder().tooltip_text(if is_device { "Controllers" } else { "Back to profiles" }).build();
        back.update_property(&[gtk::accessible::Property::Label("Back")]);
        side_header.pack_start(&back);
        side_header.pack_end(&crate::menu::button());
        if is_device {
            back.set_icon_name("go-previous-symbolic");
            side_header.set_title_widget(Some(&side_title));
        } else {
            let label = gtk::Label::new(Some("Profiles"));
            let content = gtk::Box::builder().spacing(6).build();
            content.append(&gtk::Image::from_icon_name("go-previous-symbolic"));
            content.append(&label);
            back.set_child(Some(&content));
            back.add_css_class("flat");
            // The name is above every page; only the narrow list of pages has to say it itself.
            let title = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).build();
            let name = gtk::Label::builder().css_classes(["title"]).ellipsize(gtk::pango::EllipsizeMode::End).build();
            let line =
                gtk::Label::builder().css_classes(["subtitle"]).ellipsize(gtk::pango::EllipsizeMode::End).build();
            if is_file {
                name.add_css_class("warning");
            }
            ctl.heading.name.bind_property("label", &name, "label").sync_create().build();
            ctl.heading.line.bind_property("label", &line, "label").sync_create().build();
            title.append(&name);
            title.append(&line);
            split.bind_property("collapsed", &title, "visible").sync_create().build();
            split.bind_property("collapsed", &label, "visible").sync_create().invert_boolean().build();
            side_header.set_title_widget(Some(&title));
        }
        let side_tb = adw::ToolbarView::new();
        side_tb.add_top_bar(&side_header);
        let version = crate::menu::version_label();
        side_tb.add_bottom_bar(&version);
        side_tb.set_content(Some(
            &gtk::ScrolledWindow::builder().child(&side_list).hscrollbar_policy(gtk::PolicyType::Never).build(),
        ));
        let title = dev.filter(|_| is_device).map_or_else(|| ctl.name(), display_name);
        let side_page = adw::NavigationPage::builder().title(&title).tag("sidebar").child(&side_tb).build();
        split.set_sidebar(Some(&side_page));
        split.set_content(Some(&content_page));
        // In a narrow window a controller opens with its profiles, a profile with the list of its pages.
        split.set_show_content(is_device);
        split.set_min_sidebar_width(180.0);
        split.set_max_sidebar_width(265.0);
        // Side by side, the sidebar's Back is the only one; collapsed, the content's leads to the sidebar.
        split.bind_property("collapsed", &header, "show-back-button").sync_create().build();

        // Collapse into a navigation stack on narrow widths, decided by the page's own width.
        let bin = adw::BreakpointBin::new();
        bin.set_width_request(360);
        bin.set_height_request(360);
        let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            700.0,
            adw::LengthUnit::Sp,
        ));
        bp.add_setter(&split, "collapsed", Some(&true.to_value()));
        bp.add_setter(&strip, "orientation", Some(&gtk::Orientation::Vertical.to_value()));
        if let Some(b) = &put {
            bp.add_setter(b, "halign", Some(&gtk::Align::Start.to_value()));
        }
        ctl.bar.two_lines(&bp);
        // The last one that fits applies.
        let two_lines = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            1100.0,
            adw::LengthUnit::Sp,
        ));
        ctl.bar.two_lines(&two_lines);
        bin.add_breakpoint(two_lines);
        bin.add_breakpoint(bp);
        bin.set_child(Some(&split));
        let nav_page = adw::NavigationPage::builder()
            .title(&title)
            .tag(if is_device { "device" } else { "profile" })
            .child(&bin)
            .build();
        {
            let (c, page) = (Rc::downgrade(&ctl), nav_page.downgrade());
            ctl.chrome_listeners.borrow_mut().push(Box::new(move || {
                let (Some(c), Some(page)) = (c.upgrade(), page.upgrade()) else { return };
                page.set_can_pop(!c.any_dirty() && !c.busy.get());
                if let Some(b) = &put {
                    // Grey while a request runs only if that lasts, like the page.
                    b.set_sensitive(c.can_put() || c.busy.get() && !c.slow.get() && c.connected.get());
                    b.set_tooltip_text(Some(pages::put_tooltip(Some(&c))));
                }
            }));
            let (c, page) = (Rc::downgrade(&ctl), nav_page.downgrade());
            back.connect_clicked(move |_| {
                let (Some(c), Some(page)) = (c.upgrade(), page.upgrade()) else { return };
                c.leave(move |_| {
                    // It may have closed by itself meanwhile (controller disconnected).
                    if let Some(nav) = page.parent().and_downcast::<adw::NavigationView>()
                        && nav.visible_page().as_ref() == Some(&page)
                    {
                        nav.pop();
                    }
                });
            });
        }

        let view = DeviceView { nav_page, ctl, side_list, device, version };
        view.update(dev, multi);
        view.ctl.update_heading(); // the profile may have to be read first, or cannot be
        view
    }

    /// `d` is `None` when the controller is gone; only a profile on this computer stays open then.
    pub fn update(&self, d: Option<&Device>, multi: bool) {
        self.ctl.multi.set(multi);
        *self.ctl.device_info.borrow_mut() = match d {
            Some(d) => {
                (link_text(d), d.battery_percent.map_or_else(String::new, |_| format!("Battery {}", Battery::text(d))))
            }
            None => ("No controller connected".to_owned(), String::new()),
        };
        if let Some(d) = d {
            *self.ctl.dev_id.borrow_mut() = d.id.clone();
            self.ctl.firmware.borrow_mut().clone_from(&d.firmware);
            self.ctl.on_cable.set(d.connection == Connection::Cable);
            if self.ctl.extra_rev.replace(d.extra_rev) != d.extra_rev {
                self.ctl.notify_listeners();
            }
        }
        if let (Some(d), Some((overview, title, firmware))) = (d, &self.device) {
            let name = display_name(d);
            let (main, brand) = split_brand(&name);
            title.set_title(main);
            title.set_subtitle(brand);
            title.set_tooltip_text(Some(&name));
            self.nav_page.set_title(&name);
            overview.update(d);
            firmware.iter().for_each(|f| f.update(d));
        }
        let dinput = d.is_some_and(|d| d.mode == Mode::Dinput);
        let (was, now) = ((self.ctl.connected.get(), self.ctl.dinput.get()), (d.is_some() && !dinput, dinput));
        self.ctl.connected.set(now.0);
        self.ctl.dinput.set(now.1);
        if was != now {
            self.ctl.known_changed();
        }
        // The page of a profile on this computer has nothing to say about it; the one below it does.
        if let Some(d) = d.filter(|_| !self.ctl.is_file()) {
            self.ctl.note_unsaved(d.profiles.as_ref());
        }
        self.ctl.refresh_status();
    }

    /// Selects a section of the sidebar by key.
    pub fn show(&self, key: &str) {
        let mut rows = (0..).map_while(|i| self.side_list.row_at_index(i));
        if let Some(row) = rows.find(|r| r.widget_name() == key) {
            self.side_list.select_row(Some(&row));
            self.ctl.split.set_show_content(true);
        }
    }

    pub fn has_unsaved(&self) -> bool {
        self.ctl.any_dirty()
    }
}

/// While a request runs, the page takes no clicks and keys (see [`Ctl::locked`]). Making it insensitive
/// would do that too, but turns it grey and takes the focus, also for a tenth of a second.
fn block_input(ctl: &Rc<Ctl>) {
    use gtk::gdk::EventType as E;
    let input = gtk::EventControllerLegacy::new();
    input.set_propagation_phase(gtk::PropagationPhase::Capture);
    let c = Rc::downgrade(ctl);
    input.connect_event(move |_, event| {
        // Releases pass, or a button or slider would stay pressed.
        let starts = matches!(event.event_type(), E::ButtonPress | E::KeyPress | E::TouchBegin | E::Scroll);
        if starts && c.upgrade().is_some_and(|c| c.locked()) {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    ctl.content_area.add_controller(input);
}

/// The heading over the pages of a profile: its name and where it is stored. A profile that is not
/// on the controller has another color.
fn build_heading(is_file: bool) -> (gtk::Box, Heading) {
    let name = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["title-1"])
        .accessible_role(gtk::AccessibleRole::Heading)
        .build();
    let line = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    let below = gtk::Box::builder().spacing(6).build();
    if is_file {
        below.append(&gtk::Image::from_icon_name("computer-symbolic"));
        below.add_css_class("heading");
        below.add_css_class("warning");
        name.add_css_class("warning");
    } else {
        line.add_css_class("dim-label");
    }
    below.append(&line);
    let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
    texts.append(&name);
    texts.append(&below);
    let strip = gtk::Box::builder().spacing(12).margin_top(4).margin_start(18).margin_end(18).build();
    strip.append(&texts);
    (strip, Heading { name, line })
}

fn controller_header() -> gtk::Widget {
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(6).build();
    b.append(&gtk::Separator::builder().margin_start(6).margin_end(6).build());
    b.append(
        &gtk::Label::builder()
            .label("Controller")
            .xalign(0.0)
            .margin_start(18)
            .margin_bottom(6)
            .css_classes(["caption-heading", "dim-label"])
            .build(),
    );
    b.upcast()
}

fn build_overview(dev: &Device, ctl: &Rc<Ctl>) -> Overview {
    let dinput = ctl.dinput.get();
    let art = Art::new(&dev.model, false);
    art.area.set_content_height(300);
    // The minimum width, not the size: two such columns must fit from `pages::COLUMNS_SP` on.
    art.area.set_content_width(300);
    let (toggles, views) = pages::view_toggles(&art);
    views[2].set_visible(dinput); // only needed for what lights up
    // Hero: picture, name, then connection and battery as chips below the picture (never over it).
    let name = gtk::Label::builder().css_classes(["title-2"]).wrap(true).justify(gtk::Justification::Center).build();
    let connection = gtk::Label::builder().css_classes(["caption-heading"]).build();
    let conn_chip = gtk::Box::builder().css_classes(["card"]).valign(gtk::Align::Center).build();
    connection.set_margin_top(4);
    connection.set_margin_bottom(4);
    connection.set_margin_start(10);
    connection.set_margin_end(10);
    conn_chip.append(&connection);
    let battery = Battery::new();
    battery.label.set_width_chars(0);
    let bat_chip = gtk::Box::builder().spacing(8).css_classes(["card"]).valign(gtk::Align::Center).build();
    battery.bar.set_margin_start(10);
    battery.bar.set_margin_top(4);
    battery.bar.set_margin_bottom(4);
    battery.label.set_margin_end(10);
    bat_chip.append(&battery.bar);
    bat_chip.append(&battery.label);
    let chips = gtk::Box::builder().spacing(8).halign(gtk::Align::Center).build();
    chips.append(&conn_chip);
    chips.append(&bat_chip);
    let hero = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).css_classes(["card"]).build();
    art.area.set_margin_top(14);
    art.area.set_margin_start(12);
    art.area.set_margin_end(12);
    hero.append(&art.area);
    hero.append(&name);
    hero.append(&chips);
    toggles.set_margin_bottom(14);
    hero.append(&toggles);
    if dinput {
        let caption = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(12)
            .build();
        hero.append(&caption);
        let (live, a) = (Live::new(ctl), art.clone());
        live.picture(&art, move |b| pages::show_in_art(&a, &views, b));
        live.dinput_caption(&caption);
    }

    let (active, firmware, id) = (info_row("Active profile"), info_row("Firmware"), info_row("Serial number"));
    active.set_subtitle("Reading…");
    if dinput {
        active.set_title("Mode");
        active.set_subtitle("D-input");
        firmware.set_visible(false);
    }
    let g = adw::PreferencesGroup::new();
    g.add(&active);
    g.add(&firmware);
    g.add(&id);
    // The picture and the facts side by side on wide windows, stacked on narrow ones.
    hero.set_valign(gtk::Align::Start);
    let page = pages::columns(&[hero.upcast_ref()], &[g.upcast_ref()]);
    Overview { page, art, name, connection, active, firmware, id, battery }
}

impl Overview {
    fn update(&self, d: &Device) {
        self.name.set_text(&display_name(d));
        self.connection.set_text(&link_text(d));
        self.firmware.set_subtitle(d.firmware.as_deref().unwrap_or("Unknown"));
        self.id.set_subtitle(&d.id);
        self.battery.set(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One name without a prefix: the old "Editing: Profile 1: GTA" stacked two colons, and an empty
    /// slot had several names (#30 wording: "Profile 3 (empty)"). The status bar, the menus and the
    /// Profiles page use the same names.
    #[test]
    fn slots_are_named_without_a_prefix_or_double_colon() {
        assert_eq!(model::slot_title(0, Some("GTA"), true), "Profile 1: GTA");
        assert_eq!(model::slot_title(1, Some("Profile 2"), true), "Profile 2", "the default name is not repeated");
        assert_eq!(model::slot_title(1, None, true), "Profile 2");
        assert_eq!(
            model::slot_title(2, Some("old"), false),
            "Profile 3 (empty)",
            "a deleted slot's leftover name is not shown"
        );
    }

    /// The heading over an opened profile must never be empty, or nothing says what is edited.
    #[test]
    fn a_profile_without_a_name_is_called_by_its_slot() {
        assert_eq!(model::slot_name(0, Some("GTA")), "GTA");
        assert_eq!(model::slot_name(1, Some(" ")), "Profile 2");
        assert_eq!(model::slot_name(1, None), "Profile 2");
    }

    /// The active marker moves by itself (profile button, opening a profile): only a real change may
    /// count, and without a list there is nothing to mark.
    #[test]
    fn the_active_slot_is_known_only_with_a_list() {
        let k = Known::default();
        assert!(!k.set_active(Some(1)));
        assert_eq!(k.active(), None);
        let v = serde_json::json!({"gamepad_mode": "Windows", "cur_slot": 0, "slots": []});
        *k.list.borrow_mut() = Some(commands::parse_profile_list(&v).unwrap());
        assert!(!k.set_active(Some(0)), "no change");
        assert!(k.set_active(Some(1)));
        assert_eq!(k.active(), Some(1));
        assert!(k.set_active(None));
        assert_eq!(k.active(), None, "factory default");
    }

    /// The brand moves to the subtitle so the model name fits the narrow sidebar; other names
    /// (a renamed controller, another brand) are never cut apart.
    #[test]
    fn sidebar_title_puts_the_brand_in_the_subtitle() {
        assert_eq!(split_brand("8BitDo Ultimate 2 Wireless"), ("Ultimate 2 Wireless", "8BitDo"));
        assert_eq!(split_brand("My Pad"), ("My Pad", ""));
        assert_eq!(split_brand("8BitDoUltimate"), ("8BitDoUltimate", ""), "only the word 8BitDo");
        assert_eq!(split_brand("8BitDo "), ("8BitDo ", ""), "never an empty title");
    }

    /// Why: taking the event about the app's own save for a foreign change made it read everything
    /// again after every save, which locked the page under the mouse.
    #[test]
    fn events_about_own_changes_are_no_news() {
        let (dynamic, off) = (Some(LedEffect::Dynamic), Some(LedEffect::Off));
        assert!(!news(Some(7), Some(7), dynamic, dynamic), "own save");
        assert!(!news(Some(7), Some(6), off, dynamic), "an event older than the last reply");
        assert!(news(Some(7), Some(8), dynamic, dynamic), "somebody else wrote");
        assert!(news(Some(7), Some(7), off, dynamic), "star button on the controller");
        assert!(news(None, Some(7), None, None), "a daemon without revisions in its replies");
    }

    /// A page that saves by itself hides Apply, except after a failed write: without the buttons
    /// its edits could be neither saved nor reverted.
    #[test]
    fn a_failed_instant_write_brings_apply_back() {
        assert!(shows_apply(true, false, false), "ordinary page");
        assert!(!shows_apply(true, true, false), "instant page: its write is on the way");
        assert!(shows_apply(true, true, true));
        assert!(!shows_apply(false, true, true), "nothing left to save");
    }

    /// Why: "Saved" while something is not is a lie, and an operation that is done may stay a moment
    /// to be read, but not over an error or unsaved changes.
    #[test]
    fn what_is_not_saved_wins_over_what_is_done() {
        assert_eq!(status_state(true, true, true, true, true, true), Status::Running);
        assert_eq!(status_state(false, true, true, true, true, true), Status::Failed);
        assert_eq!(status_state(false, false, true, true, true, true), Status::Unsaved);
        assert_eq!(status_state(false, false, false, true, true, true), Status::Pending);
        assert_eq!(status_state(false, false, false, false, true, true), Status::Running);
        assert_eq!(status_state(false, false, false, false, false, true), Status::Saved);
        assert_eq!(status_state(false, false, false, false, false, false), Status::Nothing);
    }

    /// Only what takes seconds is named; a setting is not, however slow the controller is.
    #[test]
    fn long_operations_are_named() {
        let set = commands::profile_set(0, &model::default_slot(0));
        let time = commands::switch_off_set(None);
        for c in [commands::reset(), commands::macro_delete(0, 1), set, commands::firmware_compare(), time] {
            assert!(has_steps(&[c]));
        }
        let read = commands::macro_read(0, 1);
        let short = [commands::profile_get_all(), read, commands::settings_commit(), commands::firmware()];
        assert!(!has_steps(&short));
    }

    /// An unknown battery or connection leaves no dangling separator in the status bar.
    #[test]
    fn info_line_skips_unknown_parts() {
        assert_eq!(
            info_line(&["Profile 1 active", "2.4 GHz dongle", "Battery 61%"]),
            "Profile\u{a0}1\u{a0}active \u{b7} 2.4\u{a0}GHz\u{a0}dongle \u{b7} Battery\u{a0}61%"
        );
        assert_eq!(info_line(&["", "USB cable", ""]), "USB\u{a0}cable");
    }

    /// Why: Revert after a failed write sends this. A record that is missing, or that already has the values
    /// of the failed write, would keep what the user has thrown away.
    #[test]
    fn undo_has_what_every_failed_write_was_to_replace() {
        let old = model::default_slot(0);
        let shown = |s: &Slot| (Some(s.clone()), Some(LedEffect::Hotwheel));
        let set = |v| commands::settings_set(CURRENT_SLOT, &v);
        let mut undo = Undo::default();
        assert!(undo.commands().is_empty());
        undo.note(&shown(&old), &[set(serde_json::json!({"rumble": {"left": 0.1}}))], None);
        // Tried again after reading what the first one has left there, with a macro to be added.
        let mut torn = old.clone();
        torn.rumble.left = 0.1;
        let upload = vec!["macro".to_owned(), "upload".to_owned(), String::new()];
        let again = [set(serde_json::json!({"rumble": {"left": 0.2}, "map": {}})), upload];
        undo.note(&shown(&torn), &again, None);
        undo.note(&shown(&torn), &[commands::led_set(LedEffect::Off)], None);
        let all = undo.commands();
        assert_eq!(all[1], commands::led_set(LedEffect::Hotwheel));
        let patch: Value = serde_json::from_str(&all[0][3]).unwrap();
        let old = serde_json::to_value(&old).unwrap();
        let records = ["rumble", "map", "macros"].map(|k| (k.to_owned(), old[k].clone()));
        assert_eq!(patch, Value::Object(serde_json::Map::from_iter(records)));
        // "off" in place of the ring light would leave the rings dark.
        for led in [EFFECT, LedEffect::Other(12)] {
            let (mut undo, r) = (Undo::default(), Rings::standard(eightbitdo_proto::rings::Kind::Comet));
            undo.note(&(None, Some(led)), &[commands::led_set(LedEffect::Dynamic)], Some(r));
            assert_eq!(undo.commands(), [commands::rings_set(&r)]);
        }
    }

    /// After Apply on Buttons (its flag is cleared first) the reload must not overwrite the
    /// unsaved edits of Sticks & Triggers.
    #[test]
    fn reload_after_apply_keeps_other_pages_edits() {
        let pages = [("buttons", false), ("sticks", true), ("vibration", false)];
        assert_eq!(pages_to_reload(&pages), vec!["buttons", "vibration"]);
    }

    /// The one dialog on leaving names every page that would lose edits.
    #[test]
    fn leave_text_names_the_pages() {
        assert_eq!(leave_body(&["Buttons"]), "Your changes on Buttons are not saved yet.");
        assert!(leave_body(&["Buttons", "Sticks & Triggers"]).contains("Buttons and Sticks & Triggers"));
        assert!(leave_body(&["Buttons", "Vibration", "Motion"]).contains("Buttons, Vibration and Motion"));
    }
}
