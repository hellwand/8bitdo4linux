//! The page of one controller: sidebar of sections, shared state (`Ctl`), the Apply/Revert model,
//! busy and progress display, and the overview.
//!
//! Editing model: every settings page edits a local copy; nothing is written until the page's
//! "Apply" is pressed (flash writes are slow and wear the memory, so no write per change). A page
//! with unsaved changes shows a dot in the sidebar and, in the status bar, "Revert" and "Apply". Pages that
//! act directly (profiles, macros) ask for confirmation where it matters.

use crate::art::{Art, View};
use crate::client::{self, Connection, Device, JobMsg, RpcError};
use crate::commands::{self, Args, ProfileList};
use crate::model;
use crate::pages;
use adw::prelude::*;
use eightbitdo_proto::profile::{LedEffect, Slot};
use gtk::glib;
use serde::Deserialize;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

pub struct Section {
    pub key: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    /// Uses the profile selector in the header.
    pub per_profile: bool,
}

pub const SECTIONS: &[Section] = &[
    Section { key: "overview", title: "Overview", icon: "go-home-symbolic", per_profile: false },
    Section { key: "profiles", title: "Profiles", icon: "view-list-symbolic", per_profile: false },
    Section { key: "buttons", title: "Buttons", icon: "applications-games-symbolic", per_profile: true },
    Section { key: "sticks", title: "Sticks & Triggers", icon: "find-location-symbolic", per_profile: true },
    Section { key: "vibration", title: "Vibration", icon: "audio-volume-high-symbolic", per_profile: true },
    Section { key: "macros", title: "Macros", icon: "media-playlist-repeat-symbolic", per_profile: true },
    Section { key: "lighting", title: "Lighting", icon: "display-brightness-symbolic", per_profile: true },
    Section { key: "motion", title: "Motion", icon: "object-rotate-right-symbolic", per_profile: true },
    Section { key: "firmware", title: "Firmware", icon: "software-update-available-symbolic", per_profile: false },
    Section { key: "maintenance", title: "Maintenance", icon: "applications-utilities-symbolic", per_profile: false },
];

fn per_profile(key: &str) -> bool {
    SECTIONS.iter().any(|s| s.key == key && s.per_profile)
}

fn section_title(key: &str) -> &'static str {
    SECTIONS.iter().find(|s| s.key == key).map_or("", |s| s.title)
}

/// What an action leaves behind; decides which unsaved edits it would drop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// Another profile to edit: the pages of the edited profile.
    Slot,
    /// Back to the device list or closing the window: every page.
    Device,
}

/// The pages with unsaved edits (key, dirty) that `leave` would drop.
fn lost_pages(pages: &[(&'static str, bool)], leave: Leave) -> Vec<&'static str> {
    pages.iter().filter(|(k, d)| *d && (leave == Leave::Device || per_profile(k))).map(|(k, _)| *k).collect()
}

/// Pages that are filled again after reading the controller: never one with unsaved edits, so an
/// Apply on one page (or any other reload) keeps what is pending on the others.
fn pages_to_reload(pages: &[(&'static str, bool)]) -> Vec<&'static str> {
    pages.iter().filter(|(_, d)| !*d).map(|(k, _)| *k).collect()
}

/// The text of the discard dialog for the given page titles.
fn guard_body(titles: &[&str]) -> String {
    let names = match titles {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    if titles.len() > 1 {
        format!("Your changes on {names} are not written to the controller yet. To keep them, apply each page first.")
    } else {
        format!("Your changes on {names} are not written to the controller yet.")
    }
}

/// What the one status bar at the bottom shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Busy,
    Unsaved,
    /// The controller uses a change but has not saved it yet.
    Shown,
    Saved,
    Idle,
}

/// Busy wins because the page is locked and the write's progress is what matters; unsaved edits
/// win over the "Saved" note, which must never hide the Apply button of a page edited since. What is
/// not in the controller's flash is never called saved.
fn status_state(busy: bool, unsaved: bool, shown: bool, recently_saved: bool) -> Status {
    if busy {
        Status::Busy
    } else if unsaved {
        Status::Unsaved
    } else if shown {
        Status::Shown
    } else if recently_saved {
        Status::Saved
    } else {
        Status::Idle
    }
}

/// The idle line: parts that are unknown are left out.
fn idle_line(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" \u{b7} ")
}

/// The rows of the header menu: title and whether the controller uses that profile.
fn profile_rows(l: &ProfileList) -> Vec<(String, bool)> {
    (0..3)
        .map(|i| {
            let s = l.slots.get(i);
            (
                model::slot_title(i, s.and_then(|s| s.name.as_deref()), s.is_some_and(|s| s.valid)),
                usize::from(l.cur_slot) == i,
            )
        })
        .collect()
}

/// The slot to edit after the controller switched from `before` to `after`: editing follows when
/// it was on the running profile (or none was running) and nothing is unsaved. A profile picked on
/// purpose while another runs stays.
fn edit_follows(edited: usize, before: Option<usize>, after: Option<usize>, any_dirty: bool) -> Option<usize> {
    let was_running = before.is_none_or(|b| b == edited);
    after.filter(|a| *a != edited && was_running && !any_dirty)
}

/// Below the list: "Activate Profile N" for the edited profile, if it is saved and not active
/// (an empty slot would only apply defaults, so the daemon refuses it).
fn activate_offer(l: &ProfileList, edited: usize) -> Option<String> {
    let saved = l.slots.get(edited).is_some_and(|s| s.valid);
    (saved && usize::from(l.cur_slot) != edited).then(|| format!("Activate Profile {}", edited + 1))
}

type Hook = Box<dyn Fn(&Rc<Ctl>)>;
/// What the pages are filled from: the profile and the LED effect.
type Shown = (Option<Slot>, Option<LedEffect>);
type CmdHook = Box<dyn Fn(&Rc<Ctl>) -> Result<Vec<Args>, String>>;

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
    /// Counts the edits: a write that ends knows whether the page moved on meanwhile.
    edits: Cell<u32>,
    /// The last write failed: an instant page then shows Apply and Revert like any other, or its
    /// edits could be neither saved nor dropped (and would block the Profiles page).
    write_failed: Cell<bool>,
    pending: RefCell<Option<glib::SourceId>>,
}

/// The link went away while the controller showed settings that it had not saved.
pub const FORGOTTEN: &str = "Controller disconnected before the last changes were saved. Check them.";

/// Milliseconds from a change to its write while trying things out. Further changes do not start it
/// again: the write takes the newest values, and the next one waits for its answer.
const LIVE_PACE: u64 = 50;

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
            edits: Cell::new(0),
            write_failed: Cell::new(false),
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

    /// Can every step of a drag go to the controller? Not if each write is a flash commit, creates the
    /// profile (which reads everything again and locks the page) or has just failed.
    pub fn live(&self) -> bool {
        self.saves_itself() && self.ctl.upgrade().is_some_and(|c| c.live() && c.slot_valid())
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
                self.schedule_write(400);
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
        let w = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(p) = w.upgrade() else { return };
            let Some(c) = p.ctl.upgrade() else { return };
            // After a failed write nobody knows what the controller holds.
            if !p.dirty.get() || p.write_failed.get() || c.busy.get() {
                return;
            }
            p.rebase(&c);
            if p.unchanged.borrow().is_some() && p.build_commands(&c).ok() == *p.unchanged.borrow() {
                p.dirty.set(false);
                c.update_chrome();
                c.refresh();
            }
        });
    }

    /// Writes the page after `ms` without further changes; waits while another write runs.
    fn schedule_write(self: &Rc<Self>, ms: u64) {
        self.cancel_write();
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || {
            let Some(p) = w.upgrade() else { return };
            p.pending.borrow_mut().take();
            let Some(c) = p.ctl.upgrade() else { return };
            if !p.dirty.get() {
                return;
            }
            if c.busy.get() {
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
        self.fill(ctl);
        self.dirty.set(false);
        self.write_failed.set(false);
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
        ctl.show(base.clone());
        let mine = self.build_commands(ctl);
        ctl.show(now.clone());
        let (Ok(mine), Some(unchanged)) = (mine, self.unchanged.borrow().clone()) else { return };
        let (Some(old), Some(new)) = (with_commands(&base, &unchanged), with_commands(&base, &mine)) else { return };
        let json = |s: &Shown| serde_json::to_value(&s.0).unwrap_or(Value::Null);
        let mut merged = json(&now);
        model::merge_edits(&json(&old), &json(&new), &mut merged);
        let Ok(profile) = serde_json::from_value(merged) else { return };
        let led = if new.1 == old.1 { now.1 } else { new.1 };

        let failed = self.write_failed.get();
        self.reload(ctl);
        ctl.show((profile, led));
        self.fill(ctl);
        ctl.show(now);
        self.dirty.set(self.build_commands(ctl).ok() != *self.unchanged.borrow());
        self.write_failed.set(failed && self.dirty.get());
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
    pub dev_id: RefCell<String>,
    pub model: String,
    /// More than one controller connected: requests then carry `--device <id>`.
    pub multi: Cell<bool>,
    pub toasts: adw::ToastOverlay,
    pub window: adw::ApplicationWindow,
    pub slot: Cell<usize>,
    pub list: RefCell<Option<ProfileList>>,
    /// The profile of the selected slot; the factory default when the slot is empty.
    pub profile: RefCell<Option<Slot>>,
    /// What the pages without a slot (Lighting, Motion) read: the records are global on the
    /// controller, so any valid slot has them; the factory default when no slot is set up.
    pub global: RefCell<Option<Slot>>,
    /// What the slots hold, as last read or written; `None` for one that cannot be read.
    saved: RefCell<Vec<Option<Slot>>>,
    pub led: RefCell<Option<LedEffect>>,
    /// The interactive illustration of the Buttons page (used by the screenshot helper).
    /// Every front-view picture of this device; they show the active profile's LED.
    pub arts: RefCell<Vec<Art>>,
    pub buttons_art: RefCell<Option<(Art, Vec<gtk::ToggleButton>)>>,
    pub edit_pages: RefCell<Vec<Rc<EditPage>>>,
    /// Called after every (re)load of the profile data.
    pub listeners: RefCell<Vec<Hook>>,
    /// Called whenever the unsaved-changes state may have changed (see [`Ctl::update_chrome`]).
    pub chrome_listeners: RefCell<Vec<Box<dyn Fn()>>>,
    /// The controller disappeared from the state (set by the window).
    pub gone: Cell<bool>,
    pub busy: Cell<bool>,
    /// The running requests belong to this page, which stays usable meanwhile.
    quiet: Cell<Option<&'static str>>,
    /// The status bar: constant height, its text is a live region.
    status: gtk::Label,
    status_icon: gtk::Image,
    status_spinner: gtk::Spinner,
    status_end: gtk::Stack,
    busy_text: RefCell<String>,
    /// Connection and battery of the idle line (set by [`DeviceView::update`]).
    device_info: RefCell<(String, String)>,
    cur_dirty: Cell<bool>,
    recently_saved: Cell<bool>,
    saved_gen: Cell<u32>,
    slot_chosen: Cell<bool>,
    /// The latest active profile reported while busy (see `catch_up`).
    missed_active: Cell<Option<Option<usize>>>,
    /// The profile summary of a state event that came while requests were running.
    missed: RefCell<Option<Value>>,
    /// Revision of the controller's content after the app's last request; `None` while it is read
    /// and with a daemon that does not tell it.
    known_rev: Cell<Option<u64>>,
    /// The controller shows settings it has not saved yet (see [`commands::unsaved`]).
    unsaved: Cell<Option<bool>>,
    /// Somebody else changed the controller: what is shown has to be read again (see `refresh`).
    stale: Cell<bool>,
    current: RefCell<&'static str>,
    // chrome
    banner: adw::Banner,
    busy_bar: gtk::ProgressBar,
    content_area: gtk::Box,
    stack: gtk::Stack,
    /// The header's one profile menu: which profile the pages edit; its list marks the active one.
    profile_menu: gtk::MenuButton,
    /// The menu button's text; ellipsized so the header fits narrow windows (full text in the tooltip).
    profile_label: gtk::Label,
    dots: RefCell<Vec<(&'static str, gtk::Image)>>,
    content_page: adw::NavigationPage,
    split: adw::NavigationSplitView,
}

impl Ctl {
    pub fn toast(&self, msg: &str) {
        let t = adw::Toast::builder().title(msg).use_markup(false).timeout(4).build();
        self.toasts.add_toast(t);
    }

    pub fn toast_error(&self, e: &RpcError) {
        let t = adw::Toast::builder().title(e.message()).use_markup(false).timeout(0).build();
        self.toasts.add_toast(t);
    }

    /// Picks the profile slot to edit (0-based) and loads it; asks first when that would drop
    /// unsaved edits of the edited profile (see [`Ctl::guard`]).
    pub fn select_slot(self: &Rc<Self>, n: usize) {
        // The write of a page that saves by itself is waited for (in `guard`).
        if n >= 3 || n == self.slot.get() || self.busy.get() && self.quiet.get().is_none() {
            return;
        }
        // After an Apply from the dialog the list is read again (the write may have created the
        // profile); `load` keeps the chosen slot.
        self.guard(
            Leave::Slot,
            move |c| {
                c.slot.set(n);
                c.rebuild_profile_menu();
                c.load(false);
            },
            |_| {},
        );
    }

    pub fn slot_valid(&self) -> bool {
        self.list.borrow().as_ref().and_then(|l| l.slots.get(self.slot.get())).is_some_and(|s| s.valid)
    }

    pub fn device_arg(&self) -> Option<String> {
        self.multi.get().then(|| self.dev_id.borrow().clone())
    }

    pub fn set_busy(&self, on: bool, text: &str) {
        self.busy.set(on);
        *self.busy_text.borrow_mut() = text.to_owned();
        self.busy_bar.set_fraction(0.0);
        if !on {
            self.quiet.set(None);
        }
        self.lock_content();
        self.profile_menu.set_sensitive(!on || self.quiet.get().is_some());
        self.refresh_status();
        self.chrome_listeners.borrow().iter().for_each(|l| l());
    }

    /// While requests run the page cannot be used, except the one that is saving by itself: losing
    /// the focus or a drag to every save would make it unusable.
    fn lock_content(&self) {
        let free = self.quiet.get() == Some(*self.current.borrow());
        self.content_area.set_sensitive(!self.busy.get() || free);
    }

    /// Can changes be shown on the controller without saving each of them?
    fn live(&self) -> bool {
        self.unsaved.get().is_some()
    }

    /// Has the controller settings it would forget when switched off?
    pub fn forgets(&self) -> bool {
        self.unsaved.get() == Some(true)
    }

    /// Takes over from the state whether everything is saved; an event older than the last reply
    /// does not count.
    fn note_unsaved(self: &Rc<Self>, summary: Option<&Value>) {
        // Without a summary the daemon has met the controller anew, so quickly that the page is still
        // open. Whether it still has those settings shows when it is read again.
        let Some(summary) = summary else {
            if self.forgets() {
                self.unsaved.set(Some(false));
                self.recently_saved.set(false); // about an earlier change
                self.toasts.add_toast(adw::Toast::builder().title(FORGOTTEN).timeout(0).build());
            }
            return;
        };
        if matches!((self.known_rev.get(), commands::revision(summary)), (Some(k), Some(r)) if r < k) {
            return;
        }
        let before = self.unsaved.replace(commands::unsaved(summary));
        if before == Some(true) && !self.forgets() {
            self.show_saved();
        }
    }

    /// Shows "Saved to the controller." in the status bar for a few seconds.
    fn show_saved(self: &Rc<Self>) {
        self.recently_saved.set(true);
        let n = self.saved_gen.get().wrapping_add(1);
        self.saved_gen.set(n);
        self.refresh_status();
        let c = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_secs(3), move || {
            if let Some(c) = c.upgrade()
                && c.saved_gen.get() == n
            {
                c.recently_saved.set(false);
                c.refresh_status();
            }
        });
    }

    /// Picks what the status bar shows (see [`status_state`]); its height never changes.
    fn refresh_status(&self) {
        // The short writes of a page that saves by itself would only make the bar flicker.
        let busy = self.busy.get() && !(self.live() && self.quiet.get().is_some());
        let state = status_state(busy, self.cur_dirty.get(), self.forgets(), self.recently_saved.get());
        let key = *self.current.borrow();
        let text = match state {
            Status::Busy => format!("{}\u{2026}", self.busy_text.borrow().trim_end_matches('\u{2026}')),
            Status::Unsaved => {
                let new_profile = SECTIONS.iter().any(|s| s.key == key && s.per_profile) && !self.slot_valid();
                format!(
                    "Unsaved changes on {}{}",
                    section_title(key),
                    if new_profile { " (new profile, not on the controller yet)" } else { "" }
                )
            }
            Status::Shown => "On the controller, but not saved yet".to_owned(),
            Status::Saved => "Saved to the controller.".to_owned(),
            Status::Idle => {
                let active = self.active_name().map(|n| format!("{n} active"));
                let info = self.device_info.borrow();
                idle_line(&[active.as_deref().unwrap_or(""), &info.0, &info.1])
            }
        };
        self.status.set_text(&text);
        self.status.set_tooltip_text(Some(&text));
        let icon = match state {
            Status::Unsaved => Some("document-edit-symbolic"),
            Status::Saved => Some("object-select-symbolic"),
            _ => None,
        };
        self.status_spinner.set_visible(state == Status::Busy);
        self.status_icon.set_visible(icon.is_some());
        if let Some(i) = icon {
            self.status_icon.set_icon_name(Some(i));
        }
        self.status_end.set_visible_child_name(match state {
            Status::Busy => "busy",
            Status::Unsaved => "unsaved",
            _ => "none",
        });
    }

    /// Runs requests in order on a worker; shows busy state and progress; `then` gets the results.
    pub fn run(
        self: &Rc<Self>,
        label: &str,
        cmds: Vec<Args>,
        stop_on_error: bool,
        then: impl FnOnce(&Rc<Ctl>, Vec<Result<Value, RpcError>>) + 'static,
    ) {
        if self.busy.get() {
            return;
        }
        self.set_busy(true, label);
        let dev = self.device_arg();
        let cmds = cmds.into_iter().map(|c| commands::with_device(c, dev.as_deref())).collect();
        let rx = client::spawn_job(self.path.clone(), cmds, stop_on_error);
        let ctl = self.clone();
        let label = label.to_owned();
        glib::spawn_future_local(async move {
            let mut then = Some(then);
            while let Ok(msg) = rx.recv().await {
                match msg {
                    JobMsg::Progress(p) => {
                        let text = p.message.clone().unwrap_or_else(|| label.clone());
                        *ctl.busy_text.borrow_mut() = text;
                        ctl.refresh_status();
                        match p.fraction() {
                            Some(f) => ctl.busy_bar.set_fraction(f),
                            None => ctl.busy_bar.pulse(),
                        }
                    }
                    JobMsg::Done(results) => {
                        ctl.set_busy(false, "");
                        for v in results.iter().flatten() {
                            if commands::foreign_change(ctl.known_rev.get(), v) {
                                ctl.stale.set(true);
                            }
                            ctl.known_rev.set(commands::revision(v).or(ctl.known_rev.get()));
                            if let (true, Some(saved)) = (ctl.live(), v.get("saved").and_then(Value::as_bool)) {
                                ctl.unsaved.set(Some(!saved));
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

    /// Shows a daemon message in the banner above the pages.
    fn show_load_error(&self, msg: &str) {
        // Edits still have to be moved onto what the controller holds (see `apply_page`); without
        // any, `refresh` would only repeat the failed reading.
        self.stale.set(self.any_dirty());
        self.banner.set_title(&glib::markup_escape_text(msg));
        self.banner.set_button_label(Some("Retry"));
        self.banner.set_revealed(true);
        self.stack.set_sensitive(false);
    }

    /// The write of a page that saves by itself: the page stays usable, and nothing is read again
    /// afterwards, because the daemon has compared what the controller holds.
    fn write_quietly(self: &Rc<Self>, page: Rc<EditPage>) {
        let cmds = match page.build_commands(self) {
            Ok(c) => c,
            Err(m) => return self.toast(&m),
        };
        // Moved and put back, easily within one drag: that must not end in reading everything again.
        if cmds.is_empty() && self.slot_valid() && !page.write_failed.get() {
            page.dirty.set(false);
            self.update_chrome();
            return self.refresh();
        }
        // An empty slot becomes a profile by the write; the lists have to follow.
        if !self.slot_valid() || cmds.is_empty() {
            return self.apply_page(page, |c, _| c.load(false));
        }
        self.quiet.set(Some(page.key));
        let p = page.clone();
        self.apply_page(page, move |c, sent| {
            c.adopt(sent);
            *p.base.borrow_mut() = c.shown();
            c.notify_listeners();
            c.update_chrome();
        });
    }

    /// Takes over what was just written, as if it had been read.
    fn adopt(self: &Rc<Self>, cmds: &[Args]) {
        let Some(new) = with_commands(&self.shown(), cmds) else {
            self.stale.set(true);
            return;
        };
        if self.global_slot() == self.slot.get() {
            self.global.borrow_mut().clone_from(&new.0);
        }
        if let Some(s) = self.saved.borrow_mut().get_mut(self.slot.get()) {
            s.clone_from(&new.0);
        }
        self.show(new);
    }

    /// The profile the controller runs; `None` if it runs none. Also right after a switch on the
    /// controller, when `global` still waits for unsaved edits.
    pub fn active_slot(&self) -> Option<Slot> {
        let list = self.list.borrow();
        let l = list.as_ref()?;
        let i = usize::from(l.cur_slot);
        l.slots.get(i).filter(|s| s.valid)?;
        self.saved.borrow().get(i)?.clone()
    }

    fn shown(&self) -> Shown {
        (self.profile.borrow().clone(), *self.led.borrow())
    }

    fn show(&self, (profile, led): Shown) {
        *self.profile.borrow_mut() = profile;
        *self.led.borrow_mut() = led;
    }

    /// (Re)loads the profiles, the active slot and the LED effect.
    pub fn load(self: &Rc<Self>, pick_slot: bool) {
        self.load_then(pick_slot, |_| {});
    }

    /// [`Ctl::load`], then `then` if it worked.
    fn load_then(self: &Rc<Self>, pick_slot: bool, then: impl FnOnce(&Rc<Ctl>) + 'static) {
        if self.busy.get() {
            return;
        }
        // Before the reading, so that a failed one is not repeated without end.
        self.stale.set(false);
        self.known_rev.set(None);
        self.run(
            "Reading the controller",
            vec![commands::profile_get_all(), commands::led_get()],
            false,
            move |ctl, res| {
                let mut it = res.into_iter();
                let (list, slots) = match it.next() {
                    Some(Ok(v)) => match commands::parse_all(&v) {
                        Ok(l) => l,
                        Err(m) => return ctl.show_load_error(&m),
                    },
                    Some(Err(e)) => return ctl.show_load_error(&load_error_text(&e)),
                    None => return,
                };
                *ctl.led.borrow_mut() = it.next().and_then(Result::ok).and_then(|v| commands::parse_led(&v).ok());
                let valid = |i: usize| list.slots.get(i).is_some_and(|s| s.valid);
                if pick_slot || !ctl.slot_chosen.get() {
                    let cur = usize::from(list.cur_slot);
                    ctl.slot.set(if valid(cur) { cur } else { (0..3).find(|i| valid(*i)).unwrap_or(0) });
                    ctl.slot_chosen.set(true);
                }
                *ctl.list.borrow_mut() = Some(list);
                // An empty slot is edited from the factory default.
                let get = |i: usize| match slots.get(i) {
                    Some(Err(m)) => Err(m.clone()),
                    Some(Ok(Some(s))) => Ok(s.clone()),
                    _ => Ok(model::default_slot(i)),
                };
                *ctl.saved.borrow_mut() = (0..slots.len()).map(|i| get(i).ok()).collect();
                let (own, global) = match (get(ctl.slot.get()), get(ctl.global_slot())) {
                    (Ok(o), Ok(g)) => (o, g),
                    (Err(m), _) | (_, Err(m)) => {
                        ctl.rebuild_profile_menu(); // another profile can still be chosen
                        return ctl.show_load_error(&m);
                    }
                };
                *ctl.profile.borrow_mut() = Some(own);
                *ctl.global.borrow_mut() = Some(global);
                ctl.banner.set_revealed(false);
                ctl.stack.set_sensitive(true);
                ctl.after_load();
                then(ctl);
            },
        );
    }

    /// What the controller runs, as the menus name it ("Profile 1: GTA", "Factory default");
    /// `None` before the list is read.
    pub fn active_name(&self) -> Option<String> {
        let list = self.list.borrow();
        let l = list.as_ref()?;
        let s = usize::from(l.cur_slot);
        Some(if s < 3 {
            model::slot_title(s, l.slots.get(s).and_then(|i| i.name.as_deref()), true)
        } else {
            model::NO_PROFILE.to_owned()
        })
    }

    /// The slot whose values the live view explains: the active one.
    pub fn global_slot(&self) -> usize {
        self.list.borrow().as_ref().map_or(0, |l| usize::from(l.cur_slot)).min(2)
    }

    fn after_load(self: &Rc<Self>) {
        let active = self.list.borrow().as_ref().map(|l| usize::from(l.cur_slot)).filter(|s| *s < 3);
        for a in self.arts.borrow().iter() {
            a.set_active_profile(active);
        }
        let pages: Vec<_> = self.edit_pages.borrow().clone();
        let flags: Vec<_> = pages.iter().map(|p| (p.key, p.dirty.get())).collect();
        let keep = pages_to_reload(&flags);
        for p in pages.iter().filter(|p| keep.contains(&p.key)) {
            p.reload(self);
        }
        for p in pages.iter().filter(|p| !keep.contains(&p.key)) {
            p.rebase(self);
        }
        self.notify_listeners();
        self.rebuild_profile_menu();
        self.update_chrome();
    }

    fn notify_listeners(self: &Rc<Self>) {
        let n = self.listeners.borrow().len();
        for i in 0..n {
            let l = std::mem::replace(&mut self.listeners.borrow_mut()[i], Box::new(|_| {}));
            l(self);
            self.listeners.borrow_mut()[i] = l;
        }
    }

    /// The controller reports another active profile (switched with its own button, or by another
    /// client): header, status bar, live caption, pictures and the Profiles page follow at once,
    /// also while pages hold unsaved edits (those are kept).
    ///
    /// When the edited profile was the active one and nothing is unsaved, editing moves along to
    /// the new active profile, so the header names the profile that is running.
    ///
    /// Returns whether the active profile changed.
    pub fn follow_active(self: &Rc<Self>, active: Option<usize>) -> bool {
        let before = {
            let mut list = self.list.borrow_mut();
            let Some(l) = list.as_mut() else { return false };
            let now = (l.cur_slot < 3).then_some(usize::from(l.cur_slot));
            if now == active {
                return false;
            }
            l.cur_slot = active.map_or(3, |s| s as u16);
            now
        };
        for a in self.arts.borrow().iter() {
            a.set_active_profile(active);
        }
        let valid = |s: usize| self.list.borrow().as_ref().and_then(|l| l.slots.get(s)).is_some_and(|i| i.valid);
        // The caller reads the controller again right after (nothing unsaved), with this slot.
        if let Some(n) = edit_follows(self.slot.get(), before, active, self.any_dirty()).filter(|n| valid(*n)) {
            self.slot.set(n);
        }
        self.notify_listeners();
        self.rebuild_profile_menu();
        self.update_chrome();
        true
    }

    /// Follows an active profile that was reported while requests were running. Doing it at once
    /// would move `slot` under a running read, and the pages would show the old slot's data under
    /// the new slot's name.
    fn catch_up(self: &Rc<Self>) {
        if self.busy.get() {
            return; // another request followed; its end gets here again
        }
        let moved = self.missed_active.take().is_some_and(|a| self.follow_active(a));
        // Without revisions (old daemon) there is no telling whose change it was.
        let missed = self.missed.take().filter(|_| self.known_rev.get().is_some());
        if moved || missed.is_some_and(|m| self.is_news(&m)) {
            self.stale.set(true);
        }
        self.refresh();
    }

    /// Reads the controller again if somebody else changed it; with unsaved edits, or while a
    /// request runs, that waits until they are written or dropped.
    fn refresh(self: &Rc<Self>) {
        if self.stale.get() && !self.busy.get() && !self.any_dirty() {
            self.load(false);
        }
    }

    /// Does a state event tell of a change that is not the app's own? Reading everything again after
    /// each own save would lock the page.
    fn is_news(&self, summary: &Value) -> bool {
        let led = || summary.get("led").and_then(|l| LedEffect::deserialize(l).ok());
        news(self.known_rev.get(), commands::revision(summary), led(), *self.led.borrow())
    }

    /// Runs `go` now, or asks first when it would drop unsaved edits (see [`Leave`]). Discard
    /// reverts those pages, then runs `go`; Apply (offered when one page has edits) writes them and
    /// runs `go` once the write succeeded; Cancel and Apply run `cancel` right away.
    ///
    /// A page that saves by itself is not asked about: its write is only brought forward.
    pub fn guard(
        self: &Rc<Self>,
        leave: Leave,
        go: impl FnOnce(&Rc<Ctl>) + 'static,
        cancel: impl FnOnce(&Rc<Ctl>) + 'static,
    ) {
        let flags: Vec<_> = self.edit_pages.borrow().iter().map(|p| (p.key, p.dirty.get())).collect();
        let lost = lost_pages(&flags, leave);
        if lost.is_empty() {
            return go(self);
        }
        let lost_now: Vec<_> = self.edit_pages.borrow().iter().filter(|p| lost.contains(&p.key)).cloned().collect();
        // Also with other pages to ask about: `go` could not read anything while the write runs.
        if self.busy.get() && lost_now.iter().any(|p| p.saves_itself()) {
            let c = self.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || c.guard(leave, go, cancel));
            return;
        }
        if let [page] = lost_now.as_slice()
            && page.saves_itself()
        {
            cancel(self);
            page.cancel_write();
            return self.apply_page(page.clone(), |c, _| go(c));
        }
        // Nothing may be written behind the dialog.
        lost_now.iter().for_each(|p| p.cancel_write());
        let titles: Vec<_> = lost.iter().map(|k| section_title(k)).collect();
        let d =
            adw::MessageDialog::new(Some(&self.window), Some("Discard unsaved changes?"), Some(&guard_body(&titles)));
        d.add_response("cancel", "Cancel");
        d.add_response("discard", "Discard");
        d.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        // Apply writes one page; several at once could overwrite each other on an empty slot.
        if lost.len() == 1 {
            d.add_response("apply", "Apply");
            d.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
        }
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        let (c, go, cancel) = (self.clone(), Cell::new(Some(go)), Cell::new(Some(cancel)));
        d.connect_response(None, move |_, r| {
            let pages: Vec<_> = c.edit_pages.borrow().iter().filter(|p| lost.contains(&p.key)).cloned().collect();
            match r {
                "discard" => {
                    for p in &pages {
                        p.reload(&c);
                    }
                    c.update_chrome();
                    if let Some(g) = go.take() {
                        g(&c);
                    }
                }
                "apply" => {
                    if let Some(f) = cancel.take() {
                        f(&c);
                    }
                    if let (Some(p), Some(g)) = (pages.into_iter().next(), go.take()) {
                        c.apply_page(p, |c, _| g(c));
                    }
                }
                _ => {
                    pages.iter().filter(|p| p.saves_itself()).for_each(|p| p.schedule_write(400));
                    if let Some(f) = cancel.take() {
                        f(&c);
                    }
                }
            }
        });
        d.present();
    }

    /// The header menu: the edited profile on the button; in the list all three slots (check mark =
    /// edited, "Active" = the one the controller uses) and, for a saved profile that is not the
    /// active one, "Activate Profile N" below.
    fn rebuild_profile_menu(self: &Rc<Self>) {
        let Some(l) = self.list.borrow().clone() else { return };
        let edited = self.slot.get();
        let rows = profile_rows(&l);
        let Some((title, edited_active)) = rows.get(edited).cloned() else { return };
        // Without this the button reads like the running profile (seen with Profile 2 active).
        self.profile_label.set_text(&if edited_active { title.clone() } else { format!("{title} (not active)") });
        let tip =
            if edited_active { format!("Editing {title}, the active profile") } else { format!("Editing {title}") };
        self.profile_menu.set_tooltip_text(Some(&tip));
        self.profile_menu.update_property(&[gtk::accessible::Property::Label(&format!("Profile: {tip}"))]);
        // The same popover with new content: an open menu stays open when the active profile changes.
        let pop = self.profile_menu.popover().unwrap_or_else(|| {
            let p = gtk::Popover::new();
            self.profile_menu.set_popover(Some(&p));
            p
        });
        let col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(4)
            .margin_end(4)
            .build();
        for (slot, (text, active)) in rows.into_iter().enumerate() {
            let row = gtk::Box::builder().spacing(8).build();
            let check = gtk::Image::from_icon_name("object-select-symbolic");
            check.set_opacity(if slot == edited { 1.0 } else { 0.0 });
            // Opacity hides it only visually: a screen reader still finds it.
            check.update_state(&[gtk::accessible::State::Hidden(slot != edited)]);
            check.update_property(&[gtk::accessible::Property::Label("Editing")]);
            row.append(&check);
            // Regular weight like menu items; a button would make its label bold.
            row.append(&gtk::Label::builder().label(&text).xalign(0.0).hexpand(true).css_classes(["body"]).build());
            if active {
                row.append(&gtk::Label::builder().label("Active").css_classes(["body", "dim-label"]).build());
            }
            let btn = gtk::Button::builder().child(&row).css_classes(["flat"]).build();
            let name = match (slot == edited, active) {
                (true, true) => format!("{text}, editing, active"),
                (true, false) => format!("{text}, editing"),
                (false, true) => format!("{text}, active"),
                (false, false) => text,
            };
            btn.update_property(&[gtk::accessible::Property::Label(&name)]);
            let (c, pop2) = (Rc::downgrade(self), pop.clone());
            btn.connect_clicked(move |_| {
                pop2.popdown();
                if let Some(c) = c.upgrade() {
                    c.select_slot(slot);
                }
            });
            col.append(&btn);
        }
        let offer = activate_offer(&l, edited);
        col.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        // The factory default (no profile active) cannot be edited, only used: a click activates
        // it, and it carries the "Active" mark when the controller runs it.
        {
            let none_active = l.cur_slot >= 3;
            let row = gtk::Box::builder().spacing(8).build();
            let spacer = gtk::Image::from_icon_name("object-select-symbolic");
            spacer.set_opacity(0.0);
            spacer.update_state(&[gtk::accessible::State::Hidden(true)]);
            row.append(&spacer);
            row.append(
                &gtk::Label::builder().label(model::NO_PROFILE).xalign(0.0).hexpand(true).css_classes(["body"]).build(),
            );
            if none_active {
                row.append(&gtk::Label::builder().label("Active").css_classes(["body", "dim-label"]).build());
            }
            let btn = gtk::Button::builder()
                .child(&row)
                .css_classes(["flat"])
                .tooltip_text("Use the controller's factory default, no profile (it cannot be edited)")
                .build();
            let name =
                if none_active { format!("{}, active", model::NO_PROFILE) } else { model::NO_PROFILE.to_owned() };
            btn.update_property(&[gtk::accessible::Property::Label(&name)]);
            let (c, pop2) = (Rc::downgrade(self), pop.clone());
            btn.connect_clicked(move |_| {
                pop2.popdown();
                if let Some(c) = c.upgrade()
                    && !none_active
                {
                    c.activate(None);
                }
            });
            col.append(&btn);
        }
        if let Some(text) = offer {
            // Indented like the rows' names (behind the check mark column).
            let row = gtk::Box::builder().spacing(8).build();
            let spacer = gtk::Image::from_icon_name("object-select-symbolic");
            spacer.set_opacity(0.0);
            row.append(&spacer);
            row.append(&gtk::Label::builder().label(&text).xalign(0.0).css_classes(["body"]).build());
            let btn = gtk::Button::builder()
                .child(&row)
                .css_classes(["flat"])
                .tooltip_text("Make the profile you are editing the one the controller uses")
                .build();
            let (c, pop2) = (Rc::downgrade(self), pop.clone());
            btn.connect_clicked(move |_| {
                pop2.popdown();
                if let Some(c) = c.upgrade() {
                    c.activate(Some(edited));
                }
            });
            col.append(&btn);
        }
        pop.set_child(Some(&col));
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
        self.chrome_listeners.borrow().iter().for_each(|l| l());
    }

    /// Makes a saved slot (or none) the active profile on the controller, persistently.
    pub fn activate(self: &Rc<Self>, slot: Option<usize>) {
        if self.any_dirty() {
            return self.toast("Apply or revert your unsaved changes first.");
        }
        let what = slot.map_or_else(|| model::NO_PROFILE.to_owned(), |s| format!("Profile {}", s + 1));
        self.run("Switching the active profile", vec![commands::profile_activate(slot)], true, move |ctl, res| {
            if let Some(e) = res.iter().find_map(|r| r.as_ref().err()) {
                return ctl.toast_error(e);
            }
            let unverified =
                res.first().and_then(|r| r.as_ref().ok()).and_then(|v| v.get("verified")).and_then(Value::as_bool)
                    == Some(false);
            ctl.toast(&if unverified {
                format!("{what} activated, but the controller did not confirm it.")
            } else {
                format!("{what} is active.")
            });
            ctl.load(false);
        });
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
        let s = SECTIONS.iter().find(|s| s.key == key).expect("section");
        self.content_page.set_title(s.title);
        self.profile_menu.set_visible(s.per_profile);
        self.split.set_show_content(true);
        self.update_chrome();
    }

    /// Drops the visible page's edits (the Revert button).
    pub fn revert(self: &Rc<Self>) {
        let key = *self.current.borrow();
        let pages: Vec<_> = self.edit_pages.borrow().iter().filter(|p| p.key == key).cloned().collect();
        for p in pages {
            p.reload(self);
        }
        self.update_chrome();
        self.refresh();
    }

    /// Whether Apply and Revert (buttons, Ctrl+S, Ctrl+Z) can act now.
    pub fn can_edit_action(&self) -> bool {
        crate::menu::edit_actions_enabled(self.cur_dirty.get(), self.busy.get())
    }

    /// Writes the visible page's edits (the Apply button).
    pub fn apply(self: &Rc<Self>) {
        let key = *self.current.borrow();
        let Some(page) = self.edit_pages.borrow().iter().find(|p| p.key == key).cloned() else { return };
        if !self.slot_valid() {
            return self.apply_page(page, |c, _| c.load(false)); // creates the profile
        }
        self.apply_page(page, |c, sent| {
            c.adopt(sent);
            if c.stale.get() {
                return c.load(false); // also with edits on other pages: they are kept
            }
            c.after_load();
        });
    }

    /// Writes one page's edits; `next` runs after a successful write and reloads what it needs
    /// (pages with unsaved edits keep them, see [`pages_to_reload`]); it gets what was sent.
    ///
    /// If somebody else changed the controller, that is read first: the page writes all its fields.
    fn apply_page(self: &Rc<Self>, page: Rc<EditPage>, next: impl FnOnce(&Rc<Ctl>, &[Args]) + 'static) {
        if self.busy.get() {
            return;
        }
        if self.stale.get() {
            let (valid, quiet) = (self.slot_valid(), self.quiet.get());
            // Until it is written: a page that saves by itself needs Apply and Revert if this fails.
            let failed = page.write_failed.replace(true);
            self.update_chrome();
            return self.load_then(false, move |c| {
                if c.slot_valid() != valid {
                    return c.toast("The profile was created or deleted elsewhere. Check it, then apply again.");
                }
                page.write_failed.set(failed);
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
        if failed && self.forgets() && !cmds.iter().any(|c| c[1] == "set") {
            cmds.push(commands::settings_commit());
            page.dirty.set(true); // until that has worked
        }
        if cmds.is_empty() {
            self.quiet.set(None);
            page.reload(self);
            self.update_chrome();
            return next(self, &[]);
        }
        let sent = cmds.clone();
        let live = self.live() && page.instant.get();
        let cmds = cmds.into_iter().map(|c| self.fill_slot(c));
        let cmds = cmds.map(|c| if live && c[..2] == ["settings", "set"] { commands::live(c) } else { c }).collect();
        let edits = page.edits.get();
        self.run("Writing to the controller", cmds, true, move |ctl, res| {
            let failed = res.iter().find_map(|r| r.as_ref().err());
            page.write_failed.set(failed.is_some());
            if let Some(e) = failed {
                ctl.toast_error(e);
                ctl.update_chrome();
                return;
            }
            let unverified = res.iter().filter_map(|r| r.as_ref().ok()).any(commands::unconfirmed);
            // Edited meanwhile (a page that saves by itself): those edits have their own write.
            page.dirty.set(page.edits.get() != edits);
            ctl.update_chrome();
            if unverified {
                let done = if ctl.forgets() { "Sent to the controller" } else { "Saved" };
                ctl.toast(&format!("{done}, but reading the controller back did not confirm every value."));
            } else if !ctl.forgets() {
                ctl.show_saved();
            }
            next(ctl, &sent);
            if unverified {
                ctl.load(false); // show what it really holds (nothing if `next` is reading already)
            }
        });
    }
}

/// Command templates built by the pages use this as a placeholder for the selected slot.
pub const CURRENT_SLOT: usize = usize::MAX;

impl Ctl {
    /// Resolves the slot placeholder. A `settings set` for a slot without a profile cannot be
    /// sent (the daemon refuses it), so it becomes a `profile set` of the factory default with the
    /// patch merged in: the first Apply on an empty slot creates the profile.
    fn fill_slot(&self, mut c: Args) -> Args {
        let slot = self.slot.get();
        for a in c.iter_mut() {
            if *a == CURRENT_SLOT.to_string() {
                *a = slot.to_string();
            }
        }
        let empty = !self.list.borrow().as_ref().and_then(|l| l.slots.get(slot)).is_some_and(|s| s.valid);
        if empty && c.len() >= 4 && c[0] == "settings" && c[1] == "set" {
            let patch: Value = serde_json::from_str(&c[3]).unwrap_or(Value::Null);
            let mut base = serde_json::to_value(model::default_slot(slot)).unwrap_or(Value::Null);
            model::merge_patch(&mut base, &patch);
            match serde_json::from_value::<Slot>(base) {
                Ok(s) => return commands::profile_set(slot, &s),
                Err(e) => eprintln!("default profile with patch is not a profile: {e}"),
            }
        }
        c
    }
}

/// See [`Ctl::is_news`]. `known` and `rev` are revisions, `None` from a daemon without them; the
/// star button of the controller changes the effect without a new revision.
fn news(known: Option<u64>, rev: Option<u64>, led: Option<LedEffect>, shown: Option<LedEffect>) -> bool {
    match (known, rev) {
        (Some(k), Some(r)) if r < k => false,
        (Some(k), Some(r)) if r == k => led.is_some() && led != shown,
        _ => true,
    }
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
            _ => {}
        }
    }
    Some((profile, led))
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

pub struct DeviceView {
    pub nav_page: adw::NavigationPage,
    pub ctl: Rc<Ctl>,
    side_list: gtk::ListBox,
    overview: Overview,
    side_title: adw::WindowTitle,
    firmware: adw::StatusPage,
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

/// The Firmware page: what is installed, then what the app cannot do (markup-escaped, a StatusPage description is markup).
fn firmware_text(installed: Option<&str>) -> String {
    format!(
        "Installed version: {}\nFirmware checks and updates are not available in the app yet.",
        glib::markup_escape_text(installed.unwrap_or("unknown"))
    )
}

pub fn connection_text(c: &Connection) -> &'static str {
    match c {
        Connection::Dongle => "2.4 GHz dongle",
        Connection::Cable => "USB cable",
        Connection::Unknown => "Unknown",
    }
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

fn info_row(title: &str) -> adw::ActionRow {
    let row = plain_row(title, "");
    row.set_subtitle_selectable(true);
    row.add_css_class("property");
    row
}

impl DeviceView {
    pub fn new(window: &adw::ApplicationWindow, path: PathBuf, dev: &Device, multi: bool) -> DeviceView {
        let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
        let banner = adw::Banner::builder().use_markup(true).build();
        let busy_bar = gtk::ProgressBar::builder().valign(gtk::Align::Center).width_request(160).build();
        let spinner = gtk::Spinner::builder().spinning(true).visible(false).build();
        let status_icon = gtk::Image::builder().visible(false).build();
        let status = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .accessible_role(gtk::AccessibleRole::Status)
            .build();
        let revert_btn = gtk::Button::with_label("Revert");
        let apply_btn = gtk::Button::builder().label("Apply").css_classes(["suggested-action"]).build();
        let buttons = gtk::Box::builder().spacing(8).build();
        buttons.append(&revert_btn);
        buttons.append(&apply_btn);
        // Homogeneous: the bar is as high as its tallest state (the buttons) in every state.
        let status_end = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .hhomogeneous(false)
            .vhomogeneous(true)
            .build();
        status_end.add_named(&gtk::Box::new(gtk::Orientation::Horizontal, 0), Some("none"));
        status_end.add_named(&busy_bar, Some("busy"));
        status_end.add_named(&buttons, Some("unsaved"));
        let status_inner =
            gtk::Box::builder().spacing(8).margin_top(8).margin_bottom(8).margin_start(12).margin_end(12).build();
        status_inner.append(&spinner);
        status_inner.append(&status_icon);
        status_inner.append(&status);
        status_inner.append(&status_end);
        status_inner.add_css_class("toolbar");

        let profile_label = gtk::Label::builder()
            .label("\u{2026}")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(34)
            .build();
        let profile_box = gtk::Box::builder().spacing(6).build();
        profile_box.append(&profile_label);
        profile_box.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
        let profile_menu =
            gtk::MenuButton::builder().child(&profile_box).tooltip_text("Profile you are editing").build();
        profile_menu.update_property(&[gtk::accessible::Property::Label("Profile you are editing")]);

        let content_area = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content_area.set_vexpand(true);
        content_area.append(&stack);
        stack.set_vexpand(true);

        let header = adw::HeaderBar::new();
        header.pack_end(&profile_menu);
        let overlay_col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        overlay_col.append(&banner);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&overlay_col);
        toolbar.add_bottom_bar(&status_inner);
        // Raised: the status bar stands out from the page like the header bar does.
        toolbar.set_bottom_bar_style(adw::ToolbarStyle::Raised);
        let toasts = adw::ToastOverlay::new();
        toolbar.set_content(Some(&content_area));
        toasts.set_child(Some(&toolbar));
        let content_page = adw::NavigationPage::builder().title("Overview").tag("content").child(&toasts).build();

        let split = adw::NavigationSplitView::new();
        let ctl = Rc::new(Ctl {
            path,
            dev_id: RefCell::new(dev.id.clone()),
            model: dev.model.clone(),
            multi: Cell::new(multi),
            toasts,
            window: window.clone(),
            slot: Cell::new(0),
            list: RefCell::new(None),
            profile: RefCell::new(None),
            global: RefCell::new(None),
            saved: RefCell::default(),
            led: RefCell::new(None),
            arts: RefCell::new(Vec::new()),
            buttons_art: RefCell::new(None),
            edit_pages: RefCell::new(Vec::new()),
            listeners: RefCell::new(Vec::new()),
            chrome_listeners: RefCell::new(Vec::new()),
            gone: Cell::new(false),
            busy: Cell::new(false),
            quiet: Cell::new(None),
            status,
            status_icon,
            status_spinner: spinner,
            status_end,
            busy_text: RefCell::new(String::new()),
            device_info: RefCell::new((String::new(), String::new())),
            cur_dirty: Cell::new(false),
            recently_saved: Cell::new(false),
            saved_gen: Cell::new(0),
            slot_chosen: Cell::new(false),
            missed_active: Cell::new(None),
            missed: RefCell::new(None),
            known_rev: Cell::new(None),
            unsaved: Cell::new(None),
            stale: Cell::new(false),
            current: RefCell::new("overview"),
            banner,
            busy_bar,
            content_area,
            stack: stack.clone(),
            profile_menu,
            profile_label,
            dots: RefCell::new(Vec::new()),
            content_page: content_page.clone(),
            split: split.clone(),
        });

        // Overview
        let overview = build_overview(dev);
        ctl.arts.borrow_mut().push(overview.art.clone());
        {
            // Follows the controller: loads, its own profile button, activations from the app.
            let (c, row) = (Rc::downgrade(&ctl), overview.active.clone());
            ctl.chrome_listeners.borrow_mut().push(Box::new(move || {
                if let Some(n) = c.upgrade().and_then(|c| c.active_name()) {
                    row.set_subtitle(&n);
                }
            }));
        }
        stack.add_named(&overview.page, Some("overview"));
        for (key, w) in pages::build(&ctl) {
            stack.add_named(&w, Some(key));
        }
        let fw = adw::StatusPage::builder().icon_name("software-update-available-symbolic").title("Firmware").build();
        stack.add_named(&fw, Some("firmware"));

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
                    c.load(false);
                }
            });
        }

        // Sidebar
        let side_list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        for s in SECTIONS {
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
        {
            let c = Rc::downgrade(&ctl);
            side_list.connect_row_selected(move |_, row| {
                let (Some(row), Some(c)) = (row, c.upgrade()) else { return };
                let name = row.widget_name();
                if let Some(s) = SECTIONS.iter().find(|s| s.key == name.as_str()) {
                    c.show_section(s.key);
                }
            });
        }
        if let Some(first) = side_list.row_at_index(0) {
            side_list.select_row(Some(&first));
        }
        split.set_show_content(false);

        let side_header = adw::HeaderBar::new();
        // Own Back button instead of the header's: the standard one activates `navigation.pop`,
        // which the split view takes first and only uses to hide its content (invisible while not
        // collapsed), so going back took two clicks. This one pops the device page directly and,
        // with unsaved edits (the page then cannot be popped by gesture or shortcut), asks first.
        side_header.set_show_back_button(false);
        let back = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text("Controllers").build();
        back.update_property(&[gtk::accessible::Property::Label("Back")]);
        side_header.pack_start(&back);
        side_header.pack_end(&crate::menu::button());
        let side_title = adw::WindowTitle::new("", "");
        side_header.set_title_widget(Some(&side_title));
        let side_tb = adw::ToolbarView::new();
        side_tb.add_top_bar(&side_header);
        let version = crate::menu::version_label();
        side_tb.add_bottom_bar(&version);
        side_tb.set_content(Some(
            &gtk::ScrolledWindow::builder().child(&side_list).hscrollbar_policy(gtk::PolicyType::Never).build(),
        ));
        let side_page = adw::NavigationPage::builder().title(display_name(dev)).tag("sidebar").child(&side_tb).build();
        split.set_sidebar(Some(&side_page));
        split.set_content(Some(&content_page));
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
        bin.add_breakpoint(bp);
        bin.set_child(Some(&split));
        let nav_page = adw::NavigationPage::builder().title(display_name(dev)).tag("device").child(&bin).build();
        {
            let (c, page) = (Rc::downgrade(&ctl), nav_page.downgrade());
            ctl.chrome_listeners.borrow_mut().push(Box::new(move || {
                let (Some(c), Some(page)) = (c.upgrade(), page.upgrade()) else { return };
                page.set_can_pop(!c.any_dirty());
            }));
            let (c, page) = (Rc::downgrade(&ctl), nav_page.downgrade());
            back.connect_clicked(move |_| {
                let (Some(c), Some(page)) = (c.upgrade(), page.upgrade()) else { return };
                c.guard(
                    Leave::Device,
                    move |_| {
                        if let Some(nav) = page.parent().and_downcast::<adw::NavigationView>() {
                            nav.pop();
                        }
                    },
                    |_| {},
                );
            });
        }

        let view = DeviceView { nav_page, ctl, side_list, overview, side_title, firmware: fw, version };
        view.update(dev, multi);
        view.ctl.load(true);
        view
    }

    pub fn update(&self, d: &Device, multi: bool) {
        self.ctl.multi.set(multi);
        *self.ctl.dev_id.borrow_mut() = d.id.clone();
        let name = display_name(d);
        let (title, subtitle) = split_brand(&name);
        self.side_title.set_title(title);
        self.side_title.set_subtitle(subtitle);
        self.side_title.set_tooltip_text(Some(&name));
        self.nav_page.set_title(&name);
        self.overview.update(d);
        self.firmware.set_description(Some(&firmware_text(d.firmware.as_deref())));
        *self.ctl.device_info.borrow_mut() = (
            connection_text(&d.connection).to_owned(),
            d.battery_percent.map_or_else(String::new, |_| format!("Battery {}", Battery::text(d))),
        );
        self.ctl.note_unsaved(d.profiles.as_ref());
        self.ctl.refresh_status();
    }

    /// Selects a section of the sidebar by key.
    pub fn show(&self, key: &str) {
        if let Some(i) = SECTIONS.iter().position(|s| s.key == key)
            && let Some(row) = self.side_list.row_at_index(i as i32)
        {
            self.side_list.select_row(Some(&row));
        }
    }

    pub fn has_unsaved(&self) -> bool {
        self.ctl.any_dirty()
    }

    /// A state event with a changed profile summary: the active marker follows at once; the data
    /// is read again unless pages hold unsaved edits (Lighting and Motion show the active profile).
    pub fn profiles_changed(&self, summary: Option<&Value>) {
        if let Some(a) = summary.and_then(|p| p.get("active")) {
            let active = a.as_u64().map(|n| n as usize).filter(|n| *n < 3);
            if self.ctl.busy.get() {
                self.ctl.missed_active.set(Some(active));
                *self.ctl.missed.borrow_mut() = summary.cloned();
                return;
            }
            let moved = self.ctl.follow_active(active);
            if !moved && !summary.is_some_and(|s| self.ctl.is_news(s)) {
                return;
            }
        }
        self.ctl.stale.set(true);
        self.ctl.refresh();
    }
}

fn build_overview(dev: &Device) -> Overview {
    let art = Art::new(&dev.model, false);
    art.area.set_content_height(300);
    // The minimum width, not the size: two such columns must fit from `pages::COLUMNS_SP` on.
    art.area.set_content_width(320);
    let toggle_front = gtk::ToggleButton::builder().label("Front").active(true).build();
    let toggle_back = gtk::ToggleButton::builder().label("Back").group(&toggle_front).build();
    let toggles = gtk::Box::builder().css_classes(["linked"]).halign(gtk::Align::Center).build();
    toggles.append(&toggle_front);
    toggles.append(&toggle_back);
    {
        let a = art.clone();
        toggle_front.connect_toggled(move |b| {
            if b.is_active() {
                a.set_view(View::Front);
            }
        });
        let a = art.clone();
        toggle_back.connect_toggled(move |b| {
            if b.is_active() {
                a.set_view(View::Back);
            }
        });
    }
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

    let (active, firmware, id) = (info_row("Active profile"), info_row("Firmware"), info_row("Serial number"));
    active.set_subtitle("Reading…");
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
        self.connection.set_text(connection_text(&d.connection));
        self.firmware.set_subtitle(d.firmware.as_deref().unwrap_or("Unknown"));
        self.id.set_subtitle(&d.id);
        self.battery.set(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(cur_slot: u16, slots: [(bool, Option<&str>); 3]) -> ProfileList {
        let v = serde_json::json!({
            "gamepad_mode": "Windows",
            "cur_slot": cur_slot,
            "slots": slots.iter().enumerate().map(|(i, (valid, name))| serde_json::json!({"slot": i, "valid": valid, "name": name})).collect::<Vec<_>>(),
        });
        commands::parse_profile_list(&v).unwrap()
    }

    /// One header control without a prefix: the old "Editing: Profile 1: GTA" stacked two colons,
    /// and an empty slot had several names (#30 wording: "Profile 3 (empty)"). The header uses the
    /// same names as the status bar and the Profiles page.
    #[test]
    fn header_names_slots_without_a_prefix_or_double_colon() {
        assert_eq!(model::slot_title(0, Some("GTA"), true), "Profile 1: GTA");
        assert_eq!(model::slot_title(1, Some("Profile 2"), true), "Profile 2", "the default name is not repeated");
        assert_eq!(model::slot_title(1, None, true), "Profile 2");
        assert_eq!(
            model::slot_title(2, Some("old"), false),
            "Profile 3 (empty)",
            "a deleted slot's leftover name is not shown"
        );
        for t in profile_rows(&list(0, [(true, Some("GTA")), (true, Some("Racing")), (false, None)])) {
            assert!(t.0.matches(':').count() <= 1, "{}", t.0);
        }
    }

    /// The one menu edits; the profile the controller uses must still be recognisable in it, and
    /// exactly one slot row carries that mark (none when "No profile" runs: its own row has it).
    #[test]
    fn header_menu_marks_the_active_profile() {
        let l = list(1, [(true, Some("GTA")), (true, Some("Racing")), (false, None)]);
        let marks: Vec<bool> = profile_rows(&l).into_iter().map(|r| r.1).collect();
        assert_eq!(marks, [false, true, false]);
        let none = list(3, [(true, Some("GTA")), (true, Some("Racing")), (false, None)]);
        assert!(profile_rows(&none).iter().all(|r| !r.1));
    }

    /// A profile switch on the controller takes the editor along only when the user was editing
    /// the running profile and has nothing unsaved; a deliberate choice or unsaved edits stay.
    #[test]
    fn editing_follows_the_running_profile_only() {
        assert_eq!(edit_follows(0, Some(0), Some(1), false), Some(1), "was on the running one");
        assert_eq!(edit_follows(0, None, Some(1), false), Some(1), "nothing was running");
        assert_eq!(edit_follows(0, Some(1), Some(2), false), None, "picked on purpose");
        assert_eq!(edit_follows(0, Some(0), Some(1), true), None, "unsaved edits stay");
        assert_eq!(edit_follows(0, Some(0), None, false), None, "no profile: nothing to edit");
    }

    /// "Activate" in the menu is for the edited profile only when that changes something and the
    /// daemon would accept it: not for the active one, not for an empty slot.
    #[test]
    fn header_menu_offers_activate_for_a_saved_inactive_profile() {
        let l = list(0, [(true, Some("GTA")), (true, Some("Racing")), (false, None)]);
        assert_eq!(activate_offer(&l, 1).as_deref(), Some("Activate Profile 2"));
        assert_eq!(activate_offer(&l, 0), None, "already active");
        assert_eq!(activate_offer(&l, 2), None, "empty slot");
        let none = list(3, [(true, Some("GTA")), (false, None), (false, None)]);
        assert_eq!(activate_offer(&none, 0).as_deref(), Some("Activate Profile 1"));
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
    /// its edits could be neither saved nor reverted, and they block the Profiles page.
    #[test]
    fn a_failed_instant_write_brings_apply_back() {
        assert!(shows_apply(true, false, false), "ordinary page");
        assert!(!shows_apply(true, true, false), "instant page: its write is on the way");
        assert!(shows_apply(true, true, true));
        assert!(!shows_apply(false, true, true), "nothing left to save");
    }

    /// Every settings page edits the selected profile (Lighting and Motion too: their records are
    /// per profile), so another profile drops the unsaved edits of all of them.
    #[test]
    fn switching_the_profile_loses_the_edits_of_every_settings_page() {
        let pages = [("buttons", true), ("sticks", false), ("lighting", true), ("motion", true)];
        assert_eq!(lost_pages(&pages, Leave::Slot), vec!["buttons", "lighting", "motion"]);
        assert_eq!(lost_pages(&pages, Leave::Device), vec!["buttons", "lighting", "motion"]);
        assert!(lost_pages(&[("buttons", false)], Leave::Device).is_empty());
    }

    /// The bar shows one state at a time. A running write outranks everything (the page is locked),
    /// unsaved edits outrank the "Saved" note (Apply must stay reachable), and the note only
    /// replaces the idle line. "Saved" while the controller would still forget it is a lie.
    #[test]
    fn status_bar_priority_is_busy_unsaved_shown_saved_idle() {
        assert_eq!(status_state(true, true, true, true), Status::Busy);
        assert_eq!(status_state(false, true, true, true), Status::Unsaved);
        assert_eq!(status_state(false, false, true, true), Status::Shown);
        assert_eq!(status_state(false, false, false, true), Status::Saved);
        assert_eq!(status_state(false, false, false, false), Status::Idle);
    }

    /// An unknown battery or connection leaves no dangling separator in the idle line.
    #[test]
    fn firmware_page_names_the_installed_version() {
        assert!(firmware_text(Some("1.10")).starts_with("Installed version: 1.10"));
        assert!(firmware_text(None).starts_with("Installed version: unknown"), "never an empty or missing value");
        assert!(firmware_text(Some("<b>")).contains("&lt;b&gt;"), "the description is markup");
    }

    #[test]
    fn idle_line_skips_unknown_parts() {
        assert_eq!(
            idle_line(&["Profile 1 active", "2.4 GHz dongle", "Battery 61%"]),
            "Profile 1 active \u{b7} 2.4 GHz dongle \u{b7} Battery 61%"
        );
        assert_eq!(idle_line(&["", "USB cable", ""]), "USB cable");
    }

    /// After Apply on Buttons (its flag is cleared first) the reload must not overwrite the
    /// unsaved edits of Sticks & Triggers.
    #[test]
    fn reload_after_apply_keeps_other_pages_edits() {
        let pages = [("buttons", false), ("sticks", true), ("vibration", false)];
        assert_eq!(pages_to_reload(&pages), vec!["buttons", "vibration"]);
    }

    /// The dialog names every page that would lose edits; with several it says how to keep them,
    /// since its Apply writes only one page.
    #[test]
    fn guard_text_names_the_pages() {
        assert_eq!(guard_body(&["Buttons"]), "Your changes on Buttons are not written to the controller yet.");
        let two = guard_body(&["Buttons", "Sticks & Triggers"]);
        assert!(
            two.starts_with("Your changes on Buttons and Sticks & Triggers are") && two.contains("apply each page")
        );
        assert!(guard_body(&["Buttons", "Vibration", "Lighting"]).contains("Buttons, Vibration and Lighting"));
    }
}
