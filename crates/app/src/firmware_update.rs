//! The window that installs a firmware: what to know before, the download, the checks and the installation by the
//! daemon, and how it ended.
//!
//! Until the daemon says "installing", Cancel and closing the window stop it, and the old firmware stays. From then
//! on nothing can, so the window has no Cancel any more, and neither it nor the main window can be closed until the
//! result is there. It does not depend on the controller's page, which goes away meanwhile: the device restarts, and
//! for the dongle the controller has to be off.

use crate::backup;
use crate::client::{self, JobMsg, Progress, RpcError};
use crate::commands::{self, Args, InstallReply};
use crate::device::{Ctl, plain_row};
use crate::versions::{self, HOST, Version};
use adw::prelude::*;
use eightbitdo_proto::firmware::Target;
use eightbitdo_proto::update::modules::{self, Module, SWITCH_OFF, VERSION, suffix};
use eightbitdo_proto::update::{ENTER, RESCUE};
use gtk::glib;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// What is to be installed.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub target: Target,
    pub to: Version,
    /// What is installed, if that is known, and whether it is a beta version.
    pub from: Option<Version>,
    pub beta: bool,
    /// The controller is on the cable already.
    pub cable: bool,
    /// The extra functions to put into it, and those that are in the installed one, `None` if it was not compared.
    pub functions: Vec<&'static Module>,
    pub installed: Option<Vec<&'static Module>>,
    /// The controller is in its boot mode, see `repair`.
    pub repair: bool,
}

pub fn device_name(target: Target) -> &'static str {
    if target == Target::Dongle { "dongle" } else { "controller" }
}

impl Plan {
    /// Not a newer version by its number. The user chose that, and the daemon wants to be told.
    fn same_or_older(&self) -> bool {
        self.from.is_none_or(|from| self.to <= from)
    }

    /// "Version 1.10 instead of 1.09.", and what happens to the extra functions.
    fn change(&self) -> String {
        let version = self.version_change();
        let Some(installed) = &self.installed else {
            // Only this version can have some.
            let can = self.target != Target::Dongle && self.from.is_none_or(|v| v == VERSION.into()) && !self.beta;
            let lost = if can { " If the controller has extra functions, this takes them out." } else { "" };
            return version + lost;
        };
        let lost: Vec<_> = installed.iter().filter(|m| !self.functions.contains(m)).map(|m| m.title).collect();
        if lost.is_empty() { version } else { format!("{version} It takes out the {}.", lost.join(", ")) }
    }

    fn version_change(&self) -> String {
        let beta = if self.beta { " (beta)" } else { "" };
        match self.from {
            Some(from) if from == self.to && !self.beta => format!("Version {} again.", self.to),
            Some(from) if from > self.to => {
                format!("Version {}, which is older than the installed {from}{beta}.", self.to)
            }
            Some(from) => format!("Version {} instead of {from}{beta}.", self.to),
            None => format!("Version {}. Which one is installed is not known.", self.to),
        }
    }

    /// The rows of the first page.
    fn rows(&self) -> Vec<(&'static str, String)> {
        let (connect, keep, fails) = if self.target == Target::Dongle {
            (
                "Leave the dongle plugged in, and switch the controller off: hold Home until its lights are off."
                    .to_owned(),
                "Leave the dongle in and the controller off until the result is shown.",
                "No way is known to repair a dongle that does not start any more.",
            )
        } else {
            (
                if self.repair {
                    "Leave the cable in; LB and RB are not needed any more. The battery cannot be checked in the boot mode."
                        .to_owned()
                } else {
                    format!(
                        "{} with its USB cable; it is never updated over the dongle. Its battery needs 50% or more.",
                        if self.cable { "Leave the controller connected" } else { "Connect the controller" }
                    )
                },
                "Leave the cable in, and press nothing on the controller until the result is shown.",
                if self.repair { AGAIN } else { RESCUE },
            )
        };
        let file = if self.functions.is_empty() {
            format!("It is 8BitDo's own file, downloaded from {HOST} and not changed.")
        } else {
            let names: Vec<_> = self.functions.iter().map(|m| m.title).collect();
            let (are, them) = if names.len() > 1 { ("are", "them") } else { ("is", "it") };
            format!(
                "8BitDo's own file is downloaded from {HOST}, and the {} {are} put into it on this computer. To take \
                 {them} out again, install the original on the page Firmware.",
                names.join(", ")
            )
        };
        vec![
            ("Firmware", format!("{} {file}", self.change())),
            ("Connection", connect),
            (
                "Do not unplug anything",
                format!(
                    "{keep} The computer must stay on. Close other programs that talk to the controller, like Steam."
                ),
            ),
            ("If it fails", fails.to_owned()),
        ]
    }
}

/// After a repair that did not get to its end.
const AGAIN: &str = concat!(
    "What was installed before is not touched until the new firmware is completely in the controller. Leave the cable in and \
     try it again. If the controller is not found then: ",
    eightbitdo_proto::enter!(),
    ". Do not start it without LB and RB before that: a damaged one may look dead for hours."
);

/// The daemon's texts for a repair name its commands, so these replace what follows after the reason.
fn repair_text(state: &str, text: &str) -> Option<String> {
    let reason = first_sentence(text);
    match state {
        "cancelled" => Some(format!("Nothing was installed. {AGAIN}")),
        "stopped" | "unclear" => Some(format!("{reason} {AGAIN}")),
        "bootloader" => Some(
            "The new firmware is completely in the controller, but may not be installed yet. Let go of LB and RB, leave the \
             cable in, and try it again. If it ends like this again: unplug the cable, hold Home for about 12 seconds, let \
             go, and connect it again without pressing LB or RB."
                .to_owned(),
        ),
        "damaged" => Some(
            "The controller runs, but its firmware is neither the old nor the new one. Do not switch it off. Close this \
             window, and install the firmware again on the page Firmware."
                .to_owned(),
        ),
        "unknown" => Some(format!(
            "The controller did not come back. It may still be installing: leave it alone for two minutes. If it stays away, \
             get it into its boot mode again: {ENTER}. Then install the other version first: the chip for sticks, triggers \
             and lights is only written if the version changes."
        )),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    /// The user decides: the first page, or a result.
    Waiting,
    /// The file comes from the server.
    Loading,
    /// The daemon checks or copies.
    Working,
    /// The point of no return is passed.
    Installing,
}

/// What the main button of a message does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Next {
    /// Starts over, with what is there already.
    Retry(&'static str),
    /// Installs also over a firmware that is not a known original.
    Replace(&'static str),
}

struct Updater {
    main: adw::ApplicationWindow,
    path: PathBuf,
    /// The page that this was opened from. A repair has none.
    ctl: Option<Rc<Ctl>>,
    plan: Plan,
    win: adw::Window,
    install: gtk::Button,
    stack: gtk::Stack,
    cancel: gtk::Button,
    /// The page while something runs.
    work: adw::StatusPage,
    bar: gtk::ProgressBar,
    /// The page for everything the user has to read: a result, or what is in the way.
    message: adw::StatusPage,
    next_button: gtk::Button,
    close: gtk::Button,
    next: Cell<Next>,
    stage: Cell<Stage>,
    /// Counts the downloads: one that was cancelled does not count.
    download: Cell<u32>,
    file: RefCell<Option<Vec<u8>>>,
    /// The user agreed to replace a firmware that is not a known original.
    modified: Cell<bool>,
    /// An installation has left something that may not start again. Until one succeeds, no text may sound as if all
    /// was well without it.
    damaged: Cell<bool>,
    /// The daemon is asked to stop.
    cancelling: Cell<bool>,
    /// What to close once it has stopped.
    closing: RefCell<Vec<gtk::Window>>,
    inhibited: Cell<Option<u32>>,
    guard: RefCell<Option<glib::SignalHandlerId>>,
}

fn status_page(child: &impl IsA<gtk::Widget>) -> adw::StatusPage {
    adw::StatusPage::builder().child(child).vexpand(true).build()
}

pub fn pill(label: &str, class: &str) -> gtk::Button {
    gtk::Button::builder().label(label).halign(gtk::Align::Center).css_classes(["pill", class]).build()
}

/// Where the settings of the installed functions are.
fn where_to_set(functions: &[&Module]) -> String {
    let mut text = String::new();
    if functions.contains(&&SWITCH_OFF) {
        text += " Then choose the switch-off time on the page Maintenance.";
    }
    let lights: Vec<_> = functions.iter().filter(|m| **m != &SWITCH_OFF).map(|m| m.title).collect();
    if !lights.is_empty() {
        text +=
            &format!(" Open any profile for the {}: the settings are on its page Lighting.", lights.join(" and the "));
    }
    text
}

/// The daemon's texts start in the middle of a line.
pub fn sentence(text: &str) -> String {
    let mut c = text.chars();
    let first = c.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let end = if text.ends_with(['.', '!', '?']) { "" } else { "." };
    first + c.as_str() + end
}

/// Without what follows, which is about commands in some of the daemon's texts.
pub fn first_sentence(text: &str) -> String {
    sentence(text.split(". ").next().unwrap_or_default())
}

/// Icon and heading for how it ended (`state` of docs/socket-protocol.md), and what can be done about it here.
fn result(state: &str, target: Target, to: Version) -> (&'static str, String, Option<Next>) {
    let (it, retry) = (device_name(target), Some(Next::Retry("Try Again")));
    let (ok, warning, error) = ("object-select-symbolic", "dialog-warning-symbolic", "dialog-error-symbolic");
    match state {
        "installed" => (ok, "Done".to_owned(), None),
        "installed_incomplete" => (warning, format!("Firmware {to} is installed, but not everything answers"), None),
        "cancelled" => ("process-stop-symbolic", "Cancelled".to_owned(), retry),
        "stopped" => (error, "Nothing was installed".to_owned(), retry),
        "not_installed" => (error, format!("The {it} still has its old firmware"), retry),
        "waiting" | "unclear" => (warning, format!("Restart the {it}"), None),
        "unknown" => (warning, format!("The {it} did not come back yet"), None),
        "bootloader" => (error, format!("The {it} did not start"), None),
        "damaged" => (error, "The firmware is damaged".to_owned(), Some(Next::Replace("Install Again"))),
        _ => (error, "It is not known how this ended".to_owned(), None),
    }
}

/// What the checks found in the way. The two that the user can overrule are named with what the app does about them.
fn in_the_way(r: &InstallReply) -> (&'static str, String, Next) {
    let failed: Vec<_> = r.checks.iter().filter(|c| !c.ok).collect();
    let text = |c: &&commands::Check| {
        match c.check.as_str() {
        "installed firmware" => {
            "Either it was changed or damaged, or this app does not know its version. If you go on, it is replaced; \
                                 this app cannot bring it back."
                .to_owned()
        }
        "extra functions" => {
            "Extra functions need 8BitDo's firmware 1.10 on the controller already. Install that first, from the menu next \
             to the installed version."
                .to_owned()
        }
        "version" => {
            "This is not newer than the installed firmware. To install it all the same, choose the version in the \
                      menu next to the installed one."
                .to_owned()
        }
        _ => sentence(&c.text),
    }
    };
    let all: Vec<String> = failed.iter().map(text).collect();
    let (title, next) = match failed.as_slice() {
        [c] if c.check == "installed firmware" => {
            ("The installed firmware is not a known original of 8BitDo", Next::Replace("Replace It"))
        }
        _ => ("Not possible like this", Next::Retry("Check and Install")),
    };
    (title, if all.is_empty() { sentence(&r.text) } else { all.join("\n\n") }, next)
}

/// While a backup is made, as an installation would break it off. It ends when nobody has this any more: saved,
/// cancelled or failed.
struct BackingUp {
    row: adw::ActionRow,
    buttons: [gtk::Button; 2],
    saved: Cell<bool>,
}

impl BackingUp {
    fn start(row: adw::ActionRow, buttons: [gtk::Button; 2]) -> BackingUp {
        row.set_subtitle("Backing up\u{2026}");
        buttons.iter().for_each(|b| b.set_sensitive(false));
        BackingUp { row, buttons, saved: Cell::new(false) }
    }
}

impl Drop for BackingUp {
    fn drop(&mut self) {
        self.row.set_subtitle(if self.saved.get() { "Backup saved." } else { "No backup was saved." });
        self.buttons.iter().for_each(|b| b.set_sensitive(true));
    }
}

/// Opens the window. Nothing is downloaded or sent before the user presses Install in it.
pub fn open(ctl: &Rc<Ctl>, plan: Plan) {
    open_over(&ctl.window, ctl.path.clone(), Some(ctl.clone()), plan);
}

pub fn open_over(main: &adw::ApplicationWindow, path: PathBuf, ctl: Option<Rc<Ctl>>, plan: Plan) {
    let it = device_name(plan.target);
    let win = adw::Window::builder()
        .transient_for(main)
        .modal(true)
        .title("Firmware")
        .default_width(560)
        .default_height(680)
        .width_request(340)
        .height_request(340)
        .build();
    let bar = gtk::ProgressBar::builder().pulse_step(0.08).width_request(240).build();
    let buttons = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    let u = Rc::new(Updater {
        main: main.clone(),
        path,
        ctl,
        win: win.clone(),
        install: pill("Install", if plan.same_or_older() { "destructive-action" } else { "suggested-action" }),
        stack: gtk::Stack::new(),
        cancel: gtk::Button::with_label("Cancel"),
        work: status_page(&bar),
        bar,
        message: status_page(&buttons),
        next_button: pill("", "flat"),
        close: pill("Close", "flat"),
        next: Cell::new(Next::Retry("")),
        stage: Cell::new(Stage::Waiting),
        download: Cell::default(),
        file: RefCell::default(),
        modified: Cell::default(),
        damaged: Cell::default(),
        cancelling: Cell::default(),
        closing: RefCell::default(),
        inhibited: Cell::default(),
        guard: RefCell::default(),
        plan,
    });
    buttons.append(&u.next_button);
    buttons.append(&u.close);
    // Only the window keeps `u`, and it lets go when it is closed.
    let on = |f: fn(&Rc<Updater>)| {
        let u = Rc::downgrade(&u);
        move |_: &gtk::Button| u.upgrade().iter().for_each(f)
    };

    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    for (title, text) in u.plan.rows() {
        list.append(&plain_row(title, &text));
    }
    if let Some(ctl) = &u.ctl {
        list.insert(&u.backup_row(ctl), 1);
    }
    let label = |text: &str, class| {
        let center = gtk::Justification::Center;
        gtk::Label::builder().label(text).wrap(true).justify(center).css_classes([class]).build()
    };
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&label(
        &format!("Install firmware {} on the {it}{}?", u.plan.to, suffix(&u.plan.functions)),
        "title-2",
    ));
    if !u.plan.functions.is_empty() {
        content.append(&label(
            &format!(
                "{} This is not 8BitDo's firmware any more, but 8BitDo's with changes of this project in it. If the \
                 controller does not start with it, the way back is the repair from its bootloader (below), which was \
                 tried only once, on a controller that was not damaged.",
                modules::tried(&u.plan.functions)
            ),
            "warning",
        ));
    }
    if u.plan.repair {
        content.append(&label(crate::repair::TRIED_ONCE, "warning"));
    }
    if u.plan.target == Target::Dongle {
        content.append(&label(
            "This was not tried on a real dongle yet, only on a simulated one. Until then, better use 8BitDo's own page \
             web.8bitdo.com, which works on Linux too.",
            "warning",
        ));
    }
    content.append(&list);
    let clamp = adw::Clamp::builder().maximum_size(520).child(&content).build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    u.install.set_margin_top(12);
    u.install.set_margin_bottom(12);
    u.install.connect_clicked(on(|u| u.start()));
    // Always in view, below what scrolls.
    let first = adw::ToolbarView::builder().content(&scroll).bottom_bar_style(adw::ToolbarStyle::Raised).build();
    first.add_bottom_bar(&u.install);

    u.work.set_icon_name(Some("software-update-available-symbolic"));
    u.stack.add_named(&first, Some("first"));
    u.stack.add_named(&u.work, Some("work"));
    u.stack.add_named(&u.message, Some("message"));
    let header = adw::HeaderBar::new();
    header.pack_start(&u.cancel);
    let toolbar = adw::ToolbarView::builder().content(&u.stack).build();
    toolbar.add_top_bar(&header);
    win.set_content(Some(&toolbar));

    u.cancel.connect_clicked(on(|u| if u.stage.get() == Stage::Waiting { u.win.close() } else { u.cancel() }));
    u.close.connect_clicked(on(|u| u.win.close()));
    u.next_button.connect_clicked(on(|u| {
        if matches!(u.next.get(), Next::Replace(_)) {
            u.modified.set(true);
        }
        u.start();
    }));
    let w = Rc::downgrade(&u);
    let guard = main.connect_close_request(move |main| match w.upgrade() {
        Some(u) => {
            let r = u.close_request(main.upcast_ref());
            if r == glib::Propagation::Proceed {
                u.win.close(); // it does not go with the other by itself
            }
            r
        }
        None => glib::Propagation::Proceed,
    });
    *u.guard.borrow_mut() = Some(guard);
    // It moves while there is nothing to count.
    let w = Rc::downgrade(&u);
    glib::timeout_add_local(Duration::from_millis(120), move || match w.upgrade() {
        Some(u) => {
            if u.bar.is_mapped() && u.bar.fraction() == 0.0 {
                u.bar.pulse();
            }
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });
    win.connect_close_request(move |win| {
        let r = u.close_request(win.upcast_ref());
        if r == glib::Propagation::Proceed
            && let Some(id) = u.guard.take()
        {
            u.main.disconnect(id);
        }
        r
    });
    win.present();
}

impl Updater {
    /// Profiles are not touched by an update, but there is no better moment for a copy.
    fn backup_row(&self, ctl: &Rc<Ctl>) -> adw::ActionRow {
        let text = "An update does not touch them. A backup is a good idea all the same.";
        let row = plain_row("Your profiles stay", text);
        let button = gtk::Button::builder().label("Back Up\u{2026}").valign(gtk::Align::Center).build();
        row.add_suffix(&button);
        let (ctl, win, r, install) = (ctl.clone(), self.win.downgrade(), row.downgrade(), self.install.downgrade());
        button.connect_clicked(move |button| {
            let (Some(win), Some(row), Some(install)) = (win.upgrade(), r.upgrade(), install.upgrade()) else { return };
            match ctl.now() {
                Some(c) => {
                    let backing_up = BackingUp::start(row, [button.clone(), install]);
                    c.when_idle(move |c| {
                        backup::back_up(c, win.upcast_ref(), move |_| backing_up.saved.set(true));
                    });
                }
                None => row.set_subtitle(
                    "The controller is not connected as before. Connect it like that again, or use Backup on the page \
                     Maintenance.",
                ),
            }
        });
        row
    }

    fn set_stage(&self, stage: Stage) {
        self.stage.set(stage);
        let fixed = stage == Stage::Installing;
        self.cancel.set_visible(!fixed && self.stack.visible_child_name().as_deref() != Some("message"));
        self.cancel.set_sensitive(true);
        self.win.set_deletable(!fixed);
        // Neither going to sleep nor logging out in between.
        let Some(app) = self.main.application() else { return };
        let flags = gtk::ApplicationInhibitFlags::SUSPEND | gtk::ApplicationInhibitFlags::LOGOUT;
        match (stage == Stage::Waiting, self.inhibited.get()) {
            (false, None) => self.inhibited.set(Some(app.inhibit(Some(&self.win), flags, Some("Installing firmware")))),
            (true, Some(cookie)) => {
                self.inhibited.set(None);
                if cookie != 0 {
                    app.uninhibit(cookie);
                }
            }
            _ => {}
        }
    }

    /// `fraction` 0: it is not known how far it is.
    fn show_work(&self, stage: Stage, title: &str, text: &str, fraction: f64) {
        self.stack.set_visible_child_name("work");
        if self.stage.get() != stage {
            self.set_stage(stage);
        }
        if self.work.title() != title {
            self.work.set_title(title);
            self.work.set_description(Some(&glib::markup_escape_text(text)));
            self.bar.update_property(&[gtk::accessible::Property::Label(title)]);
        }
        self.bar.set_fraction(fraction);
    }

    fn show_message(&self, icon: &str, title: &str, text: &str, next: Option<Next>) {
        self.cancelling.set(false);
        self.closing.take(); // there is something to read first
        self.work.set_title("");
        // Wherever it can be tried again, nothing better is installed yet.
        let (it, damaged) = (device_name(self.plan.target), self.damaged.get() && next.is_some());
        let (icon, title, text) = if damaged {
            let off = if self.plan.target == Target::Dongle { "unplug" } else { "switch off" };
            let first = format!("Do not {off} the {it}: it may not start again. Install the firmware again now.");
            ("dialog-error-symbolic", "The firmware is still damaged", format!("{first}\n\n{text}"))
        } else {
            (icon, title, text.to_owned())
        };
        self.message.set_icon_name(Some(icon));
        self.message.set_title(&glib::markup_escape_text(title));
        self.message.set_description(Some(&glib::markup_escape_text(&text)));
        self.next_button.set_visible(next.is_some());
        self.close.set_css_classes(&["pill", if next.is_some() { "flat" } else { "suggested-action" }]);
        if let Some(n) = next {
            let (label, class) = match n {
                Next::Retry(label) => (label, "suggested-action"),
                Next::Replace(label) => (label, "destructive-action"),
            };
            self.next.set(n);
            self.next_button.set_label(label);
            self.next_button.set_css_classes(&["pill", class]);
        }
        self.stack.set_visible_child_name("message");
        self.set_stage(Stage::Waiting);
    }

    /// Whether `window`, this one or the main one, may close now.
    fn close_request(self: &Rc<Self>, window: &gtk::Window) -> glib::Propagation {
        match self.stage.get() {
            Stage::Waiting => return glib::Propagation::Proceed,
            Stage::Loading => {
                self.download.set(self.download.get() + 1);
                self.set_stage(Stage::Waiting);
                return glib::Propagation::Proceed;
            }
            Stage::Working => {
                // Only when the daemon has stopped: it may just have passed the point of no return.
                self.closing.borrow_mut().push(window.clone());
                self.cancel();
            }
            Stage::Installing => {}
        }
        glib::Propagation::Stop
    }

    fn cancel(self: &Rc<Self>) {
        match self.stage.get() {
            Stage::Loading => {
                self.download.set(self.download.get() + 1);
                self.cancelled();
            }
            Stage::Working if !self.cancelling.replace(true) => {
                self.cancel.set_sensitive(false);
                self.work.set_title("Cancelling");
                self.work.set_description(None);
                self.ask_to_stop();
            }
            _ => {}
        }
    }

    /// Again until it has stopped: the daemon may get this before the command that it is about.
    fn ask_to_stop(self: &Rc<Self>) {
        client::spawn_job(self.path.clone(), vec![commands::firmware_cancel()], true);
        let u = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if let Some(u) = u.upgrade().filter(|u| u.cancelling.get()) {
                u.ask_to_stop();
            }
        });
    }

    fn cancelled(&self) {
        let (icon, title, next) = result("cancelled", self.plan.target, self.plan.to);
        let damaged = self.damaged.get();
        let text = if self.plan.repair {
            repair_text("cancelled", "").unwrap_or_default()
        } else if damaged {
            "The installation was cancelled.".to_owned()
        } else if self.modified.get() {
            // Perhaps what an installation left before this window was opened.
            format!(
                "The {} keeps the firmware that it had, which is not a known original.",
                device_name(self.plan.target)
            )
        } else {
            format!("The {} keeps its old firmware.", device_name(self.plan.target))
        };
        let mut closing = self.closing.take();
        if damaged || self.plan.repair {
            closing.clear(); // that has to be read first; it can be closed then
        }
        self.show_message(icon, &title, &text, next);
        closing.iter().for_each(|w| w.close());
    }

    /// The file, if it is not there yet, then the checks, then the installation.
    fn start(self: &Rc<Self>) {
        if self.stage.get() != Stage::Waiting {
            return; // a second click
        }
        if self.file.borrow().is_some() {
            return self.check();
        }
        self.show_work(Stage::Loading, "Downloading the firmware", &format!("From {HOST}."), 0.0);
        let (u, n) = (self.clone(), self.download.get());
        glib::spawn_future_local(async move {
            let got = versions::download(u.plan.target, u.plan.to).await;
            if u.download.get() != n {
                return; // cancelled
            }
            match got {
                Ok(file) => {
                    *u.file.borrow_mut() = Some(file);
                    u.check();
                }
                Err(e) => {
                    let text = format!("{}\n\nNothing was changed.", e.text());
                    let retry = Some(Next::Retry("Try Again"));
                    u.show_message("dialog-error-symbolic", "The firmware was not downloaded", &text, retry);
                }
            }
        });
    }

    fn command(&self, confirm: bool) -> Args {
        let file = self.file.borrow();
        let file = file.as_deref().unwrap_or_default();
        if self.plan.repair {
            return commands::firmware_recover(Some(file), confirm);
        }
        // A damaged firmware can have any version.
        let same_or_older = self.plan.same_or_older() || self.modified.get();
        commands::firmware_install(file, self.functions(), confirm, same_or_older, self.modified.get())
    }

    /// None once an installation has damaged something: then the original comes first.
    fn functions(&self) -> &[&'static Module] {
        if self.damaged.get() { &[] } else { &self.plan.functions }
    }

    fn check(self: &Rc<Self>) {
        self.show_work(Stage::Working, &self.checking(), "This only reads.", 0.0);
        self.run(self.command(false), |u, r| match r {
            _ if u.cancelling.get() => u.cancelled(),
            Ok(r) if r.ready => u.run(u.command(true), |u, r| u.ended(r)),
            Ok(r) => {
                let (title, mut text, next) = in_the_way(&r);
                if u.plan.repair && r.checks.iter().any(|c| !c.ok && c.check == "reading") {
                    text = format!("{} {AGAIN}", first_sentence(&text));
                }
                u.show_message("dialog-warning-symbolic", title, &text, Some(next));
            }
            Err(e) => u.failed(&e),
        });
    }

    fn checking(&self) -> String {
        format!("Checking the {}", device_name(self.plan.target))
    }

    /// Sends a command to the daemon. If the app ends meanwhile, the daemon stops, as long as that is possible.
    fn run(self: &Rc<Self>, cmd: Args, then: impl FnOnce(&Rc<Updater>, Result<InstallReply, RpcError>) + 'static) {
        let rx = client::spawn_job(self.path.clone(), vec![cmd], true);
        let u = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                match msg {
                    JobMsg::Progress(p) => u.progress(&p),
                    JobMsg::Done(mut r) => {
                        let first: Result<Value, _> =
                            r.pop().unwrap_or_else(|| Err(RpcError::Transport("no reply".into())));
                        return then(&u, first.and_then(|v| commands::parse_install(&v).map_err(RpcError::Transport)));
                    }
                }
            }
        });
    }

    fn progress(&self, p: &Progress) {
        let (it, to) = (device_name(self.plan.target), self.plan.to);
        let part = p.fraction().unwrap_or_default();
        const FIXED: &str = "Nothing can stop it now. Leave everything connected, switch nothing off, and press nothing on \
                             the controller. This can take more than a minute.";
        let step = p.stage.as_deref().or(p.phase.as_deref()).unwrap_or_default();
        if self.cancelling.get() && !matches!(step, "installing" | "restarting" | "compare") {
            return;
        }
        let copying = if self.plan.repair {
            "What was installed before is not touched yet. Do not unplug anything."
        } else if self.damaged.get() {
            "The firmware is still damaged, and stays so if you cancel. Do not unplug or switch off anything."
        } else {
            "The old firmware is still there, and stays if you cancel. Do not unplug anything."
        };
        let (stage, title, text, fraction) = match step {
            "check" => (Stage::Working, self.checking(), "This only reads.", part),
            "transfer" => (Stage::Working, format!("Copying firmware {to} to the {it}"), copying, part),
            "verify" => (Stage::Working, "Reading the copy back".to_owned(), copying, part),
            "installing" => (Stage::Installing, format!("Installing firmware {to}"), FIXED, 0.0),
            "restarting" => (Stage::Installing, format!("The {it} restarts"), FIXED, 0.0),
            "compare" => (Stage::Installing, "Comparing what runs now".to_owned(), FIXED, part),
            _ => return,
        };
        if stage == Stage::Installing {
            // Too late for it.
            self.cancelling.set(false);
            self.closing.take();
        }
        self.show_work(stage, &title, text, fraction);
    }

    fn ended(self: &Rc<Self>, r: Result<InstallReply, RpcError>) {
        let r = match r {
            Ok(r) => r,
            Err(e) => return self.failed(&e),
        };
        if r.state == "cancelled" {
            return self.cancelled();
        }
        let (mut icon, mut title, mut next) = result(&r.state, self.plan.target, self.plan.to);
        let mut text = sentence(&r.text);
        if self.plan.repair {
            // The same again does no harm, only not from a controller that runs.
            next = matches!(&*r.state, "cancelled" | "stopped" | "unclear" | "bootloader")
                .then_some(Next::Retry("Try Again"));
            text = repair_text(&r.state, &r.text).unwrap_or(text);
            // It is still in its boot mode, and a restart could start a damaged firmware.
            if r.state == "unclear" {
                (icon, title) =
                    ("dialog-error-symbolic", "It is not known whether the firmware will be installed".to_owned());
            }
        }
        if r.state == "installed" && self.plan.target == Target::Dongle {
            text += " You can switch the controller on again.";
        }
        if r.state == "installed" {
            text += &where_to_set(self.functions());
        }
        self.show_message(icon, &title, &text, next);
        if r.state == "damaged" && !self.plan.repair {
            self.damaged.set(true);
        }
        // The controller can be back so soon that its page never went.
        if let Some(c) = self.ctl.as_ref().and_then(|c| c.now()) {
            c.known.extras.take();
            c.firmware_listeners.borrow().iter().for_each(|f| f());
        }
    }

    /// The daemon refused it, or is gone.
    fn failed(self: &Rc<Self>, e: &RpcError) {
        let it = device_name(self.plan.target);
        let error = "dialog-error-symbolic";
        let retry = Some(Next::Retry("Try Again"));
        if matches!(e, RpcError::Transport(_)) && self.stage.get() == Stage::Installing {
            let mut text = format!(
                "{}.\n\nThe installation had begun, so the {it} may still be busy with it, or install it at its next \
                 restart. Leave it alone for two minutes, then compare its firmware with the original on the page Firmware.",
                e.message()
            );
            if self.plan.target != Target::Dongle {
                text += &format!("\n\n{RESCUE}");
            }
            return self.show_message(error, "It is not known how this ended", &text, None);
        }
        let text = match e {
            RpcError::Remote(_) => sentence(&e.message()),
            RpcError::Transport(_) if self.plan.repair => format!("{}.\n\n{AGAIN}", e.message()),
            RpcError::Transport(_) => {
                format!("{}.\n\nThe installation had not begun, so the {it} should run as before.", e.message())
            }
        };
        self.show_message(error, "Nothing was installed", &text, retry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(from: Option<u16>, beta: bool) -> Plan {
        let (functions, installed) = (Vec::new(), Some(Vec::new()));
        let from = from.map(Into::into);
        Plan {
            target: Target::ControllerOnCable,
            to: 110.into(),
            from,
            beta,
            cable: false,
            functions,
            installed,
            repair: false,
        }
    }

    /// Why: the flag switches off a check of the daemon, so an ordinary update must not carry it.
    #[test]
    fn only_a_version_that_is_not_newer_is_sent_with_the_flag() {
        assert!(!plan(Some(109), false).same_or_older());
        for p in [plan(Some(110), false), plan(Some(110), true), plan(Some(111), false), plan(None, false)] {
            assert!(p.same_or_older(), "{p:?}");
        }
        assert_eq!(plan(Some(110), true).change(), "Version 1.10 instead of 1.10 (beta).");
        assert_eq!(plan(Some(111), false).change(), "Version 1.10, which is older than the installed 1.11.");
    }

    /// Why: with a function in it the text must not promise an unchanged file, and one that goes must be named.
    #[test]
    fn the_text_says_what_happens_to_extra_functions() {
        let file = |functions, installed| {
            let p = Plan { functions, installed, ..plan(Some(110), false) };
            p.rows()[0].1.clone()
        };
        let put = file(vec![&SWITCH_OFF], Some(vec![]));
        assert!(put.contains("switch-off time is put into it") && !put.contains("not changed"), "{put}");
        let out = file(vec![], Some(vec![&SWITCH_OFF]));
        assert!(out.contains("takes out the switch-off time") && out.contains("not changed"), "{out}");
        assert!(!file(vec![], Some(vec![])).contains("takes"));
        // Not compared, as after every start: it can have some, but not with another version, or in the dongle.
        let not_compared = |p: Plan| Plan { installed: None, ..p }.change().contains("If the controller has extra");
        assert!(not_compared(plan(Some(110), false)) && not_compared(plan(None, false)));
        assert!(!not_compared(plan(Some(109), false)) && !not_compared(plan(Some(110), true)));
        assert!(!not_compared(Plan { target: Target::Dongle, ..plan(None, false) }));
    }

    /// Why: "Replace It" goes on without the check that failed, so it must not be offered if another one failed too.
    #[test]
    fn only_a_modified_firmware_alone_can_be_overruled() {
        let next = |failed: &[&str]| {
            let check = |c: &&str| commands::Check { check: (*c).into(), ok: false, text: "no cable".into() };
            let checks = failed.iter().map(check).collect();
            in_the_way(&InstallReply {
                state: "checked".into(),
                text: "not possible".into(),
                ready: false,
                from: None,
                checks,
            })
        };
        assert!(matches!(next(&["installed firmware"]).2, Next::Replace(_)));
        for other in [&["installed firmware", "battery"][..], &["version"], &["product"], &[]] {
            assert!(matches!(next(other).2, Next::Retry(_)), "{other:?}");
        }
        assert_eq!(next(&["device"]).1, "No cable.");
        assert_eq!(next(&[]).1, "Not possible.");
    }

    /// Why: starting over is only right if nothing can be waiting in the device.
    #[test]
    fn trying_again_is_offered_only_where_nothing_waits() {
        let next = |s: &str| result(s, Target::Dongle, 106.into()).2;
        for s in ["cancelled", "stopped", "not_installed"] {
            assert!(matches!(next(s), Some(Next::Retry(_))), "{s}");
        }
        for s in
            ["installed", "installed_incomplete", "waiting", "unclear", "unknown", "bootloader", "from a later daemon"]
        {
            assert_eq!(next(s), None, "{s}");
        }
    }
}
