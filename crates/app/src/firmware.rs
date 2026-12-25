//! The Firmware page: which versions are installed, whether they equal the original, and whether there are
//! newer ones, and which extra functions are to be in it. What it offers to install is in `firmware_update`.

use crate::client::{Connection, Device};
use crate::commands::{self, Comparison, FirmwarePart};
use crate::device::{Ctl, info_row, plain_row};
use crate::firmware_update::{self, Plan};
use crate::pages::{Sections, columns, entry, group, more_button, switch_row};
use crate::versions::{self, HOST, Problem, Release, Version};
use adw::prelude::*;
use eightbitdo_proto::firmware::Target;
use eightbitdo_proto::update::VENDOR;
use eightbitdo_proto::update::modules::{self, Module, suffix};
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub struct FirmwarePage {
    pub widget: gtk::Widget,
    ctl: Weak<Ctl>,
    controller: Rc<Part>,
    dongle: Rc<Part>,
    extra: Extra,
    compare: adw::ActionRow,
    check: adw::ActionRow,
    check_button: gtk::Button,
    /// The daemon was asked for the versions, on this connection.
    asked: Cell<bool>,
    /// Connection and version of the controller in the last state.
    device: RefCell<(Connection, Option<String>)>,
}

/// The group for the extra functions of the controller.
struct Extra {
    group: adw::PreferencesGroup,
    switches: [adw::SwitchRow; modules::ALL.len()],
    install: adw::ActionRow,
    button: gtk::Button,
    /// What the switches were set for.
    shown: RefCell<FirmwarePart>,
}

/// What the button of [`Extra`] does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Nothing,
    /// The version is not the right one.
    Update,
    Compare,
    Install,
}

/// What can be done with the firmware `p` if the functions in it are to be `want`, and the text for it.
fn step(p: &FirmwarePart, want: &[&'static Module]) -> (Step, String) {
    let right = |v: &String| Version::parse(v) == Some(modules::VERSION.into());
    if p.beta || p.version.as_ref().is_some_and(|v| !right(v)) {
        let text = "Needs 8BitDo's firmware 1.10. Install that first, from the menu next to the installed version.";
        return (Step::Update, text.to_owned());
    }
    if functions_in(p).is_none() {
        return (Step::Compare, "Compare the firmware first. That shows which functions are in it already.".to_owned());
    }
    let names: Vec<&str> = want.iter().map(|m| m.name).collect();
    match want {
        _ if p.functions == names && older_in(p).next().is_some() => {
            let titles: Vec<_> = older_in(p).map(|m| m.title).collect();
            (Step::Install, format!("Installs the newer version of: {}. The settings stay.", titles.join(", ")))
        }
        _ if p.functions == names => (Step::Nothing, "Nothing to install. Turn a function on or off first.".to_owned()),
        [] => (Step::Install, "Installs 8BitDo's original 1.10, without extra functions.".to_owned()),
        _ => (Step::Install, format!("Installs 8BitDo's 1.10{}.", suffix(want))),
    }
}

fn what_it_does(m: &Module) -> &'static str {
    match m.name {
        "switch-off" => {
            "Choose after how many minutes without a button the controller switches itself off, or never. With 8BitDo's \
             firmware it is always 15. The time is then on the page Maintenance."
        }
        "home-led" => {
            "Choose how bright the Home LED is, down to dark. The brightness is then on the page Lighting of every profile."
        }
        "rings" => {
            "More effects for the lights around the sticks: rainbow, comet, sparks, battery and sticks. They are then on \
             the page Lighting of every profile. Once you have saved one, the star button goes through all effects. After 5 \
             minutes without input they breathe."
        }
        _ => "",
    }
}

/// `None` if it is not known.
fn functions_in(p: &FirmwarePart) -> Option<Vec<&'static Module>> {
    let known = !matches!(p.result, None | Some(Comparison::Failed));
    known.then(|| p.functions.iter().filter_map(|n| modules::by_name(n)).collect())
}

/// The functions that are there in an older version than the one that can be installed.
fn older_in(p: &FirmwarePart) -> impl Iterator<Item = &'static Module> {
    p.older.iter().filter_map(|n| modules::by_name(n))
}

impl Extra {
    fn new() -> Extra {
        let group = group(
            "Extra functions",
            &format!(
                "Small changes of this project in 8BitDo's firmware for the controller. With one of them it is not \
                 8BitDo's firmware any more. {}",
                modules::tried(&modules::ALL)
            ),
        );
        let switches = modules::ALL.map(|m| {
            let mut title = m.title.to_owned();
            title[..1].make_ascii_uppercase();
            switch_row(&title, what_it_does(m))
        });
        let install = plain_row("Installation", "");
        let button = gtk::Button::builder().valign(gtk::Align::Center).build();
        install.add_suffix(&button);
        switches.iter().for_each(|s| group.add(s));
        group.add(&install);
        Extra { group, switches, install, button, shown: RefCell::default() }
    }

    /// What the switches say.
    fn wanted(&self) -> Vec<&'static Module> {
        modules::ALL.into_iter().zip(&self.switches).filter(|(_, s)| s.is_active()).map(|(m, _)| m).collect()
    }

    /// The switches keep what the user chose as long as the firmware is the same.
    fn show(&self, p: &FirmwarePart) {
        if self.shown.replace(p.clone()) != *p {
            let there = functions_in(p).unwrap_or_default();
            modules::ALL.iter().zip(&self.switches).for_each(|(m, s)| s.set_active(there.contains(m)));
        }
        let (step, text) = step(p, &self.wanted());
        self.install.set_subtitle(&text);
        self.switches.iter().for_each(|s| s.set_sensitive(matches!(step, Step::Nothing | Step::Install)));
        self.button.set_label(if step == Step::Compare { "Compare" } else { "Install\u{2026}" });
        self.button.set_visible(step != Step::Update);
        self.button.set_sensitive(step != Step::Nothing);
    }
}

/// The controller or the dongle.
struct Part {
    target: Target,
    /// Installs the newest version.
    update: gtk::Button,
    /// The versions that can be installed again or instead.
    more: gtk::MenuButton,
    group: adw::PreferencesGroup,
    installed: adw::ActionRow,
    original: adw::ActionRow,
    newest: adw::ActionRow,
    notes: adw::ActionRow,
    data: RefCell<(FirmwarePart, Option<Release>)>,
    /// The controller is on the cable.
    on_cable: Cell<bool>,
    /// The daemon cannot install anything.
    old_daemon: Cell<bool>,
}

impl Part {
    fn new(ctl: &Rc<Ctl>, target: Target, title: &str) -> Rc<Part> {
        let notes = plain_row("", "");
        notes.set_subtitle_selectable(true);
        let part = Rc::new_cyclic(|part: &Weak<Part>| Part {
            target,
            update: gtk::Button::builder()
                .label("Update\u{2026}")
                .valign(gtk::Align::Center)
                .css_classes(["suggested-action"])
                .build(),
            more: {
                let (part, ctl) = (part.clone(), Rc::downgrade(ctl));
                more_button(move || part.upgrade().map_or_else(Vec::new, |p| p.versions(&ctl)))
            },
            group: group(title, ""),
            installed: info_row("Installed version"),
            original: info_row("Original firmware"),
            newest: info_row("Newer version"),
            notes,
            data: RefCell::default(),
            on_cable: Cell::default(),
            old_daemon: Cell::default(),
        });
        part.installed.add_suffix(&part.more);
        part.newest.add_suffix(&part.update);
        let (p, c) = (Rc::downgrade(&part), Rc::downgrade(ctl));
        part.update.connect_clicked(move |_| {
            let Some(part) = p.upgrade() else { return };
            let newest = part.data.borrow().1.as_ref().map(|r| r.version);
            if let Some(version) = newest {
                part.install(&c, version);
            }
        });
        for row in [&part.installed, &part.original, &part.newest, &part.notes] {
            part.group.add(row);
        }
        part.change(|_, _| {});
        part
    }

    /// The menu: every version that this app can install.
    fn versions(self: &Rc<Self>, ctl: &Weak<Ctl>) -> Sections {
        let installed = self.data.borrow().0.clone();
        let entries = known(self.target).map(|v| {
            let (part, ctl) = (self.clone(), ctl.clone());
            entry(install_text(&installed, v), move || part.install(&ctl, v))
        });
        vec![(None, entries.collect())]
    }

    fn install(&self, ctl: &Weak<Ctl>, to: Version) {
        self.install_with(ctl, to, Vec::new());
    }

    fn install_with(&self, ctl: &Weak<Ctl>, to: Version, functions: Vec<&'static Module>) {
        let Some(ctl) = ctl.upgrade() else { return };
        let installed = self.data.borrow().0.clone();
        let from = installed.version.as_deref().and_then(Version::parse);
        let cable = self.target != Target::Dongle && self.on_cable.get();
        let there = functions_in(&installed);
        let (target, beta) = (self.target, installed.beta);
        firmware_update::open(&ctl, Plan { target, to, from, beta, cable, functions, installed: there });
    }

    fn change(&self, f: impl FnOnce(&mut FirmwarePart, &mut Option<Release>)) {
        let (part, release) = &mut *self.data.borrow_mut();
        f(part, release);
        self.installed.set_subtitle(&installed_text(part));
        self.original.set_subtitle(&original_text(part));
        let update = release.as_ref().filter(|r| is_newer(part, r.version));
        let can_update = update.is_some_and(|r| known(self.target).any(|v| v == r.version));
        self.update.set_visible(can_update && !self.old_daemon.get());
        let mut newest = newest_text(part, release.as_ref());
        if update.is_some() && !can_update {
            newest += "\nThis version of the app does not know it yet and cannot install it.";
        }
        self.newest.set_subtitle(&newest);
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
        Some(Comparison::Extended) => {
            // A newer daemon may know others.
            let old = |n: &String| if p.older.contains(n) { modules::OLDER } else { "" };
            let name = |n: &String| modules::by_name(n).map_or(n.clone(), |m| m.title.to_owned()) + old(n);
            let names: Vec<String> = p.functions.iter().map(name).collect();
            format!("8BitDo's{version} with extra functions: {}", names.join(", "))
        }
        Some(Comparison::Modified) => format!("Differs from the original{version}"),
        Some(Comparison::Unknown) => "No reference for this version".to_owned(),
        Some(Comparison::Failed) => "Could not be read completely".to_owned(),
    }
}

fn newest_text(installed: &FirmwarePart, newest: Option<&Release>) -> String {
    let Some(newest) = newest else { return "Not checked yet".to_owned() };
    match installed.version.as_deref().and_then(Version::parse) {
        Some(_) if is_newer(installed, newest.version) => format!("{} available", newest.version),
        Some(_) => "Up to date".to_owned(),
        None => format!("The newest is {}", newest.version),
    }
}

/// `false` also if it is not known what is installed. A beta has the number of the version it leads to, so that
/// version is newer.
fn is_newer(installed: &FirmwarePart, version: Version) -> bool {
    let now = installed.version.as_deref().and_then(Version::parse);
    now.is_some_and(|now| version > now || version == now && installed.beta)
}

/// The versions that can be installed, the newest first.
fn known(target: Target) -> impl Iterator<Item = Version> {
    VENDOR.iter().rev().filter(move |k| k.target == target).map(|k| k.version.into())
}

/// The entry of the menu for a version.
fn install_text(installed: &FirmwarePart, version: Version) -> String {
    match installed.version.as_deref().and_then(Version::parse) {
        Some(now) if now > version => format!("Go back to {version}\u{2026}"),
        Some(now) if now == version && installed.result == Some(Comparison::Extended) => {
            format!("Install the original {version}\u{2026}")
        }
        Some(now) if now == version && !installed.beta => format!("Install {version} again\u{2026}"),
        _ => format!("Install {version}\u{2026}"),
    }
}

/// What is known after an answer of the daemon. No answer has everything: the versions come without a result,
/// and the comparison does not say again whether it is a beta version.
fn merged(old: &FirmwarePart, new: FirmwarePart) -> FirmwarePart {
    let version = new.version.or_else(|| old.version.clone());
    let same = version == old.version;
    let beta = new.beta || same && old.beta;
    let (result, functions, older) = match new.result {
        None if same => (old.result, old.functions.clone(), old.older.clone()),
        r => (r, new.functions, new.older),
    };
    FirmwarePart { version, beta, result, functions, older }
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
        let updates = group(
            "Updates",
            "Without extra functions, this app installs 8BitDo's own firmware, unchanged. That was tried with one \
             controller, not with a dongle yet: for that, better use 8BitDo's page web.8bitdo.com.",
        );
        let controller = Part::new(ctl, Target::ControllerOnCable, "Controller");
        let dongle = Part::new(ctl, Target::Dongle, "Dongle");
        let extra = Extra::new();
        let widget = columns(
            &[controller.group.upcast_ref(), dongle.group.upcast_ref()],
            &[checks.upcast_ref(), extra.group.upcast_ref(), updates.upcast_ref()],
        );
        let page = Rc::new(FirmwarePage {
            widget,
            ctl: Rc::downgrade(ctl),
            controller,
            dongle,
            extra,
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
        let f = on(FirmwarePage::extra);
        page.extra.button.connect_clicked(move |_| f());
        for s in &page.extra.switches {
            let f = on(FirmwarePage::show_extra);
            s.connect_active_notify(move |_| f());
        }
        let f = on(FirmwarePage::changed);
        ctl.firmware_listeners.borrow_mut().push(Box::new(f));
        page.show_extra();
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
        self.controller.on_cable.set(now.0 == Connection::Cable);
        self.controller.change(|p, _| *p = FirmwarePart { version: now.1, ..Default::default() });
        self.dongle.change(|p, _| *p = FirmwarePart::default());
        self.show_extra();
        self.asked.set(false);
        if self.widget.is_mapped() {
            self.ask_versions();
        }
    }

    /// Another firmware was installed, or that was tried: what was compared before does not count any more.
    fn changed(self: &Rc<Self>) {
        for part in [&self.controller, &self.dongle] {
            part.change(|p, _| (p.result, p.functions, p.older) = Default::default());
        }
        self.show_extra();
        self.asked.set(false);
        if self.widget.is_mapped() {
            self.ask_versions();
        }
    }

    fn show_extra(self: &Rc<Self>) {
        self.extra.show(&self.controller.data.borrow().0);
    }

    /// The button of the group.
    fn extra(self: &Rc<Self>) {
        let want = self.extra.wanted();
        let step = step(&self.controller.data.borrow().0, &want).0;
        match step {
            Step::Compare => self.compare(),
            Step::Install => self.controller.install_with(&self.ctl, modules::VERSION.into(), want),
            Step::Nothing | Step::Update => {}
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
                        page.extra.group.set_visible(false);
                        for part in [&page.controller, &page.dongle] {
                            part.original.set_visible(false);
                            part.more.set_visible(false);
                            part.old_daemon.set(true);
                        }
                    }
                    _ => page.asked.set(false), // again when the page is opened the next time
                }
            });
        });
    }

    fn show(self: &Rc<Self>, reply: &serde_json::Value) -> bool {
        let Ok(f) = commands::parse_firmware(reply) else { return false };
        self.dongle.group.set_visible(f.dongle.is_some());
        for (part, new) in [(&self.controller, f.controller), (&self.dongle, f.dongle.unwrap_or_default())] {
            part.change(|p, _| *p = merged(p, new));
        }
        self.show_extra();
        true
    }

    fn compare(self: &Rc<Self>) {
        let Some(ctl) = self.ctl.upgrade().filter(|c| !c.busy.get()) else { return };
        for part in [&self.controller, &self.dongle] {
            part.change(|p, _| (p.result, p.functions, p.older) = Default::default());
        }
        self.show_extra();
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

    /// Why: the menu also has older versions, and must not call that an update.
    #[test]
    fn the_menu_says_what_a_version_would_be() {
        let part = |v: Option<&str>, beta| FirmwarePart { version: v.map(Into::into), beta, ..Default::default() };
        let texts = |p: FirmwarePart| known(Target::ControllerOnCable).map(|v| install_text(&p, v)).collect::<Vec<_>>();
        assert_eq!(texts(part(Some("1.10"), false)), ["Install 1.10 again\u{2026}", "Go back to 1.09\u{2026}"]);
        assert_eq!(texts(part(Some("1.09"), false)), ["Install 1.10\u{2026}", "Install 1.09 again\u{2026}"]);
        assert_eq!(texts(part(Some("1.10"), true)), ["Install 1.10\u{2026}", "Go back to 1.09\u{2026}"]);
        assert_eq!(texts(part(None, false)), ["Install 1.10\u{2026}", "Install 1.09\u{2026}"]);
        assert!(!is_newer(&part(None, false), Version::parse("1.10").unwrap()), "not known what is installed");
    }

    #[test]
    fn an_answer_takes_away_only_what_it_changes() {
        let part = |v: &str, beta, result| FirmwarePart { version: Some(v.into()), beta, result, ..Default::default() };
        let compared = part("1.10", false, Some(Comparison::Original));
        assert_eq!(merged(&compared, part("1.10", false, None)), compared, "the versions come without a result");
        assert_eq!(merged(&compared, part("1.11", false, None)).result, None, "the result was for 1.10");
        let failed = part("1.10", false, Some(Comparison::Failed));
        assert_eq!(merged(&compared, failed.clone()), failed, "the last comparison counts");
        let unknown = part("1.10", false, Some(Comparison::Unknown));
        assert!(merged(&part("1.10", true, None), unknown).beta, "the comparison does not say beta");
        let ours = extended("1.10");
        assert_eq!(merged(&ours, part("1.10", false, None)), ours, "the functions stay with the result");
        assert_eq!(merged(&ours, compared.clone()), compared, "and go with it");
    }

    #[test]
    fn only_a_full_match_is_called_original() {
        let text = |r| original_text(&FirmwarePart { version: Some("1.10".into()), result: r, ..Default::default() });
        assert_eq!(text(Some(Comparison::Original)), "Matches the original 1.10");
        assert_eq!(text(Some(Comparison::Modified)), "Differs from the original 1.10");
        assert_eq!(text(Some(Comparison::Unknown)), "No reference for this version");
        assert_eq!(text(Some(Comparison::Failed)), "Could not be read completely");
        assert_eq!(text(None), "Not compared yet");
        assert_eq!(original_text(&extended("1.10")), "8BitDo's 1.10 with extra functions: switch-off time");
    }

    fn extended(version: &str) -> FirmwarePart {
        let functions = vec!["switch-off".to_owned()];
        FirmwarePart {
            version: Some(version.into()),
            result: Some(Comparison::Extended),
            functions,
            ..Default::default()
        }
    }

    /// Why: only a comparison tells what is in the firmware. A button that installs before that could take out what
    /// the user has, or put in what is there.
    #[test]
    fn extra_functions_can_be_changed_only_if_it_is_known_what_is_there() {
        let part = |v: &str, result| FirmwarePart { version: Some(v.into()), result, ..Default::default() };
        let (all, none) = (modules::ALL, []);
        let step = |p: &FirmwarePart, want: &[&'static Module]| super::step(p, want).0;
        for want in [&all[..], &none] {
            assert_eq!(step(&part("1.10", None), want), Step::Compare);
            assert_eq!(step(&part("1.10", Some(Comparison::Failed)), want), Step::Compare);
            assert_eq!(step(&part("1.09", Some(Comparison::Original)), want), Step::Update);
            let beta = FirmwarePart { beta: true, ..part("1.10", Some(Comparison::Unknown)) };
            assert_eq!(step(&beta, want), Step::Update);
        }
        let original = part("1.10", Some(Comparison::Original));
        assert_eq!((step(&original, &all), step(&original, &none)), (Step::Install, Step::Nothing));
        let ours = extended("1.10");
        assert_eq!((step(&ours, &all), step(&ours, &none)), (Step::Install, Step::Install));
        assert_eq!(step(&ours, &functions_in(&ours).unwrap()), Step::Nothing);
        // The same function, but a newer version of it.
        let older = FirmwarePart { functions: vec!["rings".into()], older: vec!["rings".into()], ..extended("1.10") };
        assert_eq!(step(&older, &functions_in(&older).unwrap()), Step::Install);
        assert_eq!(original_text(&older), "8BitDo's 1.10 with extra functions: ring light (older version)");
        assert_eq!(install_text(&ours, 110.into()), "Install the original 1.10\u{2026}", "not the same again");
        assert!(modules::ALL.iter().all(|m| !what_it_does(m).is_empty()));
    }
}
