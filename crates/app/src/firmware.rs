//! The Firmware page: which versions are installed, whether they equal the original, and whether there are
//! newer ones. Nothing is downloaded or installed.

use crate::client::{Connection, Device};
use crate::commands::{self, Comparison, FirmwarePart};
use crate::device::{Ctl, info_row, plain_row};
use crate::pages::{columns, group};
use crate::versions::{self, HOST, Problem, Release, Version};
use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub struct FirmwarePage {
    pub widget: gtk::Widget,
    ctl: Weak<Ctl>,
    controller: Part,
    dongle: Part,
    compare: adw::ActionRow,
    check: adw::ActionRow,
    check_button: gtk::Button,
    /// The daemon was asked for the versions, on this connection.
    asked: Cell<bool>,
    /// Connection and version of the controller in the last state.
    device: RefCell<(Connection, Option<String>)>,
}

/// The controller or the dongle.
struct Part {
    group: adw::PreferencesGroup,
    installed: adw::ActionRow,
    original: adw::ActionRow,
    newest: adw::ActionRow,
    notes: adw::ActionRow,
    data: RefCell<(FirmwarePart, Option<Release>)>,
}

impl Part {
    fn new(title: &str) -> Part {
        let notes = plain_row("", "");
        notes.set_subtitle_selectable(true);
        let part = Part {
            group: group(title, ""),
            installed: info_row("Installed version"),
            original: info_row("Original firmware"),
            newest: info_row("Newer version"),
            notes,
            data: RefCell::default(),
        };
        for row in [&part.installed, &part.original, &part.newest, &part.notes] {
            part.group.add(row);
        }
        part.change(|_, _| {});
        part
    }

    fn change(&self, f: impl FnOnce(&mut FirmwarePart, &mut Option<Release>)) {
        let (part, release) = &mut *self.data.borrow_mut();
        f(part, release);
        self.installed.set_subtitle(&installed_text(part));
        self.original.set_subtitle(&original_text(part));
        self.newest.set_subtitle(&newest_text(part, release.as_ref()));
        self.notes.set_visible(release.is_some());
        if let Some(r) = release {
            let date = r.date.as_ref().map(|d| format!(" ({d})")).unwrap_or_default();
            self.notes.set_title(&format!("Release notes of {}{date}", r.version));
            self.notes.set_subtitle(if r.notes.is_empty() { "None" } else { &r.notes });
        }
    }
}

fn installed_text(p: &FirmwarePart) -> String {
    let version = p.version.as_deref().unwrap_or("Unknown");
    if p.beta { format!("{version} (beta)") } else { version.to_owned() }
}

fn original_text(p: &FirmwarePart) -> String {
    let version = p.version.as_ref().map(|v| format!(" {v}")).unwrap_or_default();
    match p.result {
        None => "Not compared yet".to_owned(),
        Some(Comparison::Original) => format!("Matches the original{version}"),
        Some(Comparison::Modified) => format!("Differs from the original{version}"),
        Some(Comparison::Unknown) => "No reference for this version".to_owned(),
        Some(Comparison::Failed) => "Could not be read completely".to_owned(),
    }
}

fn newest_text(installed: &FirmwarePart, newest: Option<&Release>) -> String {
    let Some(newest) = newest else { return "Not checked yet".to_owned() };
    match installed.version.as_deref().and_then(Version::parse) {
        // A beta has the number of the version it leads to, so that version is newer.
        Some(v) if v > newest.version || v == newest.version && !installed.beta => "Up to date".to_owned(),
        Some(_) => format!("{} available", newest.version),
        None => format!("The newest is {}", newest.version),
    }
}

/// What is known after an answer of the daemon. No answer has everything: the versions come without a result,
/// and the comparison does not say again whether it is a beta version.
fn merged(old: &FirmwarePart, new: FirmwarePart) -> FirmwarePart {
    let version = new.version.or_else(|| old.version.clone());
    let same = version == old.version;
    FirmwarePart { version, beta: new.beta || same && old.beta, result: new.result.or(old.result.filter(|_| same)) }
}

impl FirmwarePage {
    pub fn new(ctl: &Rc<Ctl>) -> Rc<FirmwarePage> {
        let action = |title: &str, subtitle: &str, label: &str| {
            let row = plain_row(title, subtitle);
            let button = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
            row.add_suffix(&button);
            row.set_activatable_widget(Some(&button));
            (row, button)
        };
        let (compare, compare_button) = action(
            "Compare with the original",
            "Only reads the firmware. This cannot rule out changed firmware that hides itself, and a second chip in \
             the controller is not covered.",
            "Compare",
        );
        let (check, check_button) = action("Check for a newer version", &check_text(""), "Check");
        let checks = group("Checks", "");
        checks.add(&compare);
        checks.add(&check);
        let updates =
            group("Updates", "This app does not install firmware. For now, use the software of 8BitDo for that.");
        let (controller, dongle) = (Part::new("Controller"), Part::new("Dongle"));
        let widget = columns(
            &[controller.group.upcast_ref(), dongle.group.upcast_ref()],
            &[checks.upcast_ref(), updates.upcast_ref()],
        );
        let page = Rc::new(FirmwarePage {
            widget,
            ctl: Rc::downgrade(ctl),
            controller,
            dongle,
            compare,
            check,
            check_button: check_button.clone(),
            asked: Cell::new(false),
            device: RefCell::default(),
        });
        let on = |f: fn(&Rc<FirmwarePage>)| {
            let p = Rc::downgrade(&page);
            move || p.upgrade().iter().for_each(f)
        };
        let f = on(FirmwarePage::ask_versions);
        page.widget.connect_map(move |_| f());
        let f = on(FirmwarePage::compare);
        compare_button.connect_clicked(move |_| f());
        let f = on(FirmwarePage::check);
        check_button.connect_clicked(move |_| f());
        page
    }

    /// Takes over the state. What was found out holds for the same version on the same connection only.
    pub fn update(self: &Rc<Self>, d: &Device) {
        let now = (d.connection.clone(), d.firmware.clone());
        if *self.device.borrow() == now {
            return;
        }
        let before = self.device.replace(now.clone());
        // The state got the version only now, and the daemon's answers had it already: nothing changed.
        if before == (now.0.clone(), None) && self.controller.data.borrow().0.version == now.1 {
            return;
        }
        self.dongle.group.set_visible(now.0 == Connection::Dongle);
        self.controller.change(|p, _| *p = FirmwarePart { version: now.1, ..Default::default() });
        self.dongle.change(|p, _| *p = FirmwarePart::default());
        self.asked.set(false);
        if self.widget.is_mapped() {
            self.ask_versions();
        }
    }

    /// Asks the daemon for what the state does not have, once it is of use.
    fn ask_versions(self: &Rc<Self>) {
        let Some(ctl) = self.ctl.upgrade().filter(|_| !self.asked.replace(true)) else { return };
        let page = self.clone();
        ctl.when_idle(move |c| {
            c.run("Reading the firmware versions", vec![commands::firmware()], true, move |_, res| {
                match res.into_iter().next() {
                    Some(Ok(v)) => {
                        page.show(&v);
                    }
                    // An older daemon: the version from the state is all there is.
                    Some(Err(e)) if e.code() == Some("unknown_command") => {
                        page.compare.set_visible(false);
                        page.controller.original.set_visible(false);
                        page.dongle.original.set_visible(false);
                    }
                    _ => page.asked.set(false), // again when the page is opened the next time
                }
            });
        });
    }

    fn show(&self, reply: &serde_json::Value) -> bool {
        let Ok(f) = commands::parse_firmware(reply) else { return false };
        self.dongle.group.set_visible(f.dongle.is_some());
        for (part, new) in [(&self.controller, f.controller), (&self.dongle, f.dongle.unwrap_or_default())] {
            part.change(|p, _| *p = merged(p, new));
        }
        true
    }

    fn compare(self: &Rc<Self>) {
        let Some(ctl) = self.ctl.upgrade().filter(|c| !c.busy.get()) else { return };
        for part in [&self.controller, &self.dongle] {
            part.change(|p, _| p.result = None);
        }
        let page = self.clone();
        ctl.run("Comparing the firmware", vec![commands::firmware_compare()], true, move |c, res| {
            match res.into_iter().next() {
                Some(Ok(v)) if page.show(&v) => {}
                Some(Ok(_)) => c.toast_lasting("The daemon gave an answer that this app does not understand."),
                Some(Err(e)) if c.connected.get() => c.toast_error(&e),
                _ => {} // the controller is gone, and this page with it
            }
        });
    }

    fn check(self: &Rc<Self>) {
        self.show_newest(None);
        self.check.set_subtitle(&check_text("Asking\u{2026}"));
        self.check_button.set_sensitive(false);
        let page = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let found = versions::newest().await;
            if let Some(p) = page.upgrade() {
                p.check_button.set_sensitive(true);
                p.show_newest(Some(found));
            }
        });
    }

    fn show_newest(&self, found: Option<Result<[Release; 2], Problem>>) {
        let (releases, problem) = match found {
            Some(Ok(r)) => (r.map(Some), String::new()),
            Some(Err(e)) => ([None, None], e.text()),
            None => ([None, None], String::new()),
        };
        self.check.set_subtitle(&check_text(&problem));
        for (part, new) in [&self.controller, &self.dongle].into_iter().zip(releases) {
            part.change(|_, r| *r = new);
        }
    }
}

/// The line of the check: how it stands, then always what pressing the button does.
fn check_text(status: &str) -> String {
    let what = format!(
        "Asks {HOST}, a server of 8BitDo, for its public list of versions, only when you press the button. Nothing \
         about you or your controller is sent; like every website, it sees your internet address."
    );
    if status.is_empty() { what } else { format!("{status}\n{what}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_version_is_offered_by_number() {
        let newest = |v: &str| Release { version: Version::parse(v).unwrap(), date: None, notes: String::new() };
        let part = |v: Option<&str>| FirmwarePart { version: v.map(Into::into), ..Default::default() };
        let text = |installed, v: &str| newest_text(&part(installed), Some(&newest(v)));
        assert_eq!(text(Some("1.09"), "1.10"), "1.10 available");
        assert_eq!(text(Some("1.10"), "1.10"), "Up to date");
        // Newer than the list, e.g. a beta version: going back is no update.
        assert_eq!(text(Some("1.11"), "1.10"), "Up to date");
        // Never "up to date" without knowing what is installed.
        assert_eq!(text(None, "1.10"), "The newest is 1.10");
        assert_eq!(newest_text(&part(Some("1.10")), None), "Not checked yet");
        // A beta of 1.10 comes before 1.10.
        let beta = FirmwarePart { beta: true, ..part(Some("1.10")) };
        assert_eq!(newest_text(&beta, Some(&newest("1.10"))), "1.10 available");
        assert_eq!(newest_text(&beta, Some(&newest("1.09"))), "Up to date");
    }

    #[test]
    fn an_answer_takes_away_only_what_it_changes() {
        let part = |v: &str, beta, result| FirmwarePart { version: Some(v.into()), beta, result };
        let compared = part("1.10", false, Some(Comparison::Original));
        assert_eq!(merged(&compared, part("1.10", false, None)), compared, "the versions come without a result");
        assert_eq!(merged(&compared, part("1.11", false, None)).result, None, "the result was for 1.10");
        let failed = part("1.10", false, Some(Comparison::Failed));
        assert_eq!(merged(&compared, failed.clone()), failed, "the last comparison counts");
        let unknown = part("1.10", false, Some(Comparison::Unknown));
        assert!(merged(&part("1.10", true, None), unknown).beta, "the comparison does not say beta");
    }

    #[test]
    fn only_a_full_match_is_called_original() {
        let text = |r| original_text(&FirmwarePart { version: Some("1.10".into()), beta: false, result: r });
        assert_eq!(text(Some(Comparison::Original)), "Matches the original 1.10");
        assert_eq!(text(Some(Comparison::Modified)), "Differs from the original 1.10");
        assert_eq!(text(Some(Comparison::Unknown)), "No reference for this version");
        assert_eq!(text(Some(Comparison::Failed)), "Could not be read completely");
        assert_eq!(text(None), "Not compared yet");
    }
}
