//! Maintenance page: back up the whole controller into one file, and restore it (#100). What is in the
//! file and the order of the writes are in `eightbitdo_proto::backup`, which the command line uses too.

use crate::commands::{self, Args};
use crate::device::{Ctl, plain_row};
use crate::library;
use crate::model;
use crate::pages::{MACROS_NEED_24G, confirm_dialog, group, problem_dialog};
use adw::prelude::*;
use eightbitdo_proto::backup::{Backup, Restore, Store};
use eightbitdo_proto::kept::{Contents, Kept, Reading, any_endless};
use eightbitdo_proto::profile::STOP_ENDLESS;
use gtk::{gio, glib};
use serde_json::Value;
use std::rc::Rc;
use std::time::SystemTime;

pub fn section(ctl: &Rc<Ctl>) -> adw::PreferencesGroup {
    let g = group(
        "Backup",
        "All profiles with their macros, which one is active, and the lighting effect, in one file. Pairings, \
         calibration and the profiles for the other position of the switch (2.4G or BT) are not in it.",
    );
    let add = |title: &str, label: &str, run: fn(&Rc<Ctl>)| {
        let row = plain_row(title, "");
        let btn = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
        row.add_suffix(&btn);
        row.set_activatable_widget(Some(&btn));
        g.add(&row);
        let c = Rc::downgrade(ctl);
        btn.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                run(&c);
            }
        });
    };
    add("Save to a file", "Back Up\u{2026}", |c| back_up(c, c.window.upcast_ref(), |c| c.toast("Backup saved.")));
    add("Restore from a file", "Restore\u{2026}", choose);
    g
}

/// Reads the profiles of the controller, or the one in slot `only`, with the steps of their macros. `first`
/// starts with [`commands::profile_get_all`]; `then` also gets the replies to it.
pub fn read_contents(
    ctl: &Rc<Ctl>,
    first: Vec<Args>,
    only: Option<usize>,
    then: impl FnOnce(&Rc<Ctl>, Result<(Contents, Vec<Value>), String>) + 'static,
) {
    ctl.run("Reading the profile", first, true, move |ctl, res| {
        let replies: Result<Vec<Value>, _> = res.into_iter().collect();
        let replies = match replies {
            Ok(r) => r,
            Err(e) => return then(ctl, Err(e.message())),
        };
        let reading = match Reading::start(&replies[0], only) {
            Ok(r) => r,
            Err(m) => return then(ctl, Err(m)),
        };
        let cmds = reading.commands();
        if cmds.is_empty() {
            return then(ctl, reading.finish(&[]).map(|c| (c, replies)));
        }
        ctl.run("Reading the macros", cmds, true, move |ctl, res| {
            let steps: Result<Vec<Value>, _> = res.into_iter().collect();
            let read = steps.map_err(|e| e.message()).and_then(|s| reading.finish(&s));
            then(ctl, read.map(|c| (c, replies)));
        });
    });
}

fn everything() -> Vec<Args> {
    vec![commands::profile_get_all(), commands::led_get()]
}

/// What the controller holds, and the replies that said so.
fn read_all(ctl: &Rc<Ctl>, then: impl FnOnce(&Rc<Ctl>, Result<(Backup, Vec<Value>), String>) + 'static) {
    read_contents(ctl, everything(), None, move |ctl, read| {
        let read = read.and_then(|(c, replies)| {
            let firmware = ctl.firmware.borrow().clone();
            let b = Backup::new(c, &replies[1], &ctl.model, firmware.as_deref(), SystemTime::now())?;
            Ok((b, replies))
        });
        then(ctl, read);
    });
}

/// Asks where to, over `window`, and calls `saved` if there is a file then.
pub fn back_up(ctl: &Rc<Ctl>, window: &gtk::Window, saved: impl Fn(&Rc<Ctl>) + 'static) {
    let (window, saved) = (window.clone(), Rc::new(saved));
    read_all(ctl, move |ctl, read| {
        let b = match read.and_then(|(b, _)| b.check().map(|()| b)) {
            Ok(b) => b,
            Err(m) => return problem_dialog(&window, "Nothing was saved", &m),
        };
        let missing = b.missing();
        if missing.is_empty() {
            return save(ctl, &window, &b, saved);
        }
        let names: Vec<String> = missing.iter().map(|(n, m)| format!("Profile {}: {m}", n + 1)).collect();
        let why = match b.store {
            Store::Bluetooth => MACROS_NEED_24G,
            Store::Radio => "Saving them to the controller was interrupted. Write them again on the Macros page first.",
        };
        let body = format!("These macros would not be in the file:\n{}\n\n{why}", names.join("\n"));
        let (c, w) = (ctl.clone(), window.clone());
        confirm_dialog(&window, "Back up without some macros?", &body, "Back Up", false, move || {
            save(&c, &w, &b, saved.clone());
        });
    });
}

fn save(ctl: &Rc<Ctl>, window: &gtk::Window, b: &Backup, saved: Rc<impl Fn(&Rc<Ctl>) + 'static>) {
    let name = format!("8bitdo4linux-backup-{}.json", library::today());
    let dialog = gtk::FileDialog::builder().title("Save the backup").initial_name(name).build();
    let (c, w, text) = (ctl.clone(), window.clone(), b.to_text());
    dialog.save(Some(window), gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else { return };
        let Some(path) = file.path() else {
            return problem_dialog(&w, "The backup was not saved", "Can only save to a local folder.");
        };
        // The dialog has asked before an old file is replaced. That stays until the new one is complete.
        match glib::file_set_contents(&path, text.as_bytes()) {
            Ok(()) => saved(&c),
            Err(e) => problem_dialog(&w, "The backup was not saved", &e.to_string()),
        }
    });
}

fn choose(ctl: &Rc<Ctl>) {
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Backups (.json)"));
    filter.add_pattern("*.json");
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder().title("Restore a backup").filters(&filters).build();
    let c = ctl.clone();
    dialog.open(Some(&ctl.window), gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else { return };
        let Some(path) = file.path() else { return c.toast("Can only open a file in a local folder.") };
        let file = std::fs::File::open(&path).map_err(|e| format!("The file cannot be read: {e}"));
        match file.and_then(Backup::read) {
            // The controller can be gone since, or be back with a new page.
            Ok(b) => c.when_idle(move |c| match c.now() {
                Some(c) => c.when_idle(move |c| ask(c, b)),
                None => problem_dialog(&c.window, "Nothing was changed", "The controller is not connected."),
            }),
            Err(m) => problem_dialog(&c.window, "This file cannot be restored", &m),
        }
    });
}

fn profile_text(k: &Kept) -> String {
    let name = k.slot.name.text().filter(|n| !n.trim().is_empty());
    let name = name.map_or_else(|| "A profile without a name".to_owned(), |n| format!("\"{n}\""));
    match k.slot.macros.used().len() {
        0 => name,
        1 => format!("{name} with 1 macro"),
        n => format!("{name} with {n} macros"),
    }
}

fn active_text(b: &Backup) -> String {
    let title = |n: usize| {
        let name = b.slots[n].as_ref().and_then(|k| k.slot.name.text());
        model::slot_title(n, name.as_deref(), true)
    };
    b.active.map_or_else(|| model::NO_PROFILE.to_owned(), title)
}

/// What happens to a slot.
fn slot_text(now: &Backup, file: &Backup, plan: &Restore, n: usize) -> String {
    let mut text = match (&now.slots[n], &file.slots[n]) {
        (None, None) => "Stays empty".to_owned(),
        (Some(old), _) if !plan.changed[n] => format!("{} stays as it is", profile_text(old)),
        (Some(old), Some(new)) => format!("{} is replaced by {}", profile_text(old), profile_text(new)),
        (None, Some(new)) => format!("Empty now, gets {}", profile_text(new)),
        (Some(old), None) => format!("{} is deleted: this place is empty in the backup", profile_text(old)),
    };
    if !plan.lost[n].is_empty() {
        text += &format!("\nThese macros will be lost and cannot be copied: {}", plan.lost[n].join(", "));
    }
    if !plan.left_out[n].is_empty() {
        text += &format!("\nWithout these macros: {}", plan.left_out[n].join(", "));
    }
    text
}

/// Shows what would be replaced by what, then asks.
fn ask(ctl: &Rc<Ctl>, file: Backup) {
    read_all(ctl, move |ctl, read| {
        let planned = read.and_then(|(now, seen)| Ok((Restore::new(&now, &file)?, now, seen)));
        let (plan, now, seen) = match planned {
            Ok(p) => p,
            Err(m) => return problem_dialog(&ctl.window, "Nothing was changed", &m),
        };
        let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        for n in 0..now.slots.len() {
            list.append(&plain_row(&format!("Profile {}", n + 1), &slot_text(&now, &file, &plan, n)));
        }
        let changes = |title: &str, text: fn(&Backup) -> String| {
            let (old, new) = (text(&now), text(&file));
            let text = if old == new { new } else { format!("{new} (now: {old})") };
            list.append(&plain_row(title, &text));
        };
        changes("Active profile", active_text);
        changes("Lighting effect", |b| {
            model::LED_CHOICES.iter().find(|c| c.0 == b.led).map_or(model::OTHER_EFFECT.0, |c| c.1).to_owned()
        });
        let lost: Vec<Kept> =
            (0..now.slots.len()).filter(|n| plan.changed[*n]).filter_map(|n| now.slots[n].clone()).collect();
        let keep = adw::SwitchRow::builder().title("Keep the replaced profiles on this computer").active(true).build();
        if lost.iter().any(|k| !k.missing.is_empty()) {
            keep.set_subtitle(match now.store {
                Store::Bluetooth => "Without the macros, which can only be read with the switch at 2.4G.",
                Store::Radio => "Without the macros that are incomplete.",
            });
        }
        if !lost.is_empty() {
            list.append(&keep);
        }
        let mut body = format!("This backup is from {}.", file.saved);
        if now.store != file.store {
            body += &format!(
                " It has the profiles for {}, but the switch on the controller is at the position for {}: those \
                 profiles would be replaced.",
                file.store.text(),
                now.store.text()
            );
        }
        if now.store == Store::Bluetooth && !file.slots.iter().flatten().all(|k| k.slot.macros.used().is_empty()) {
            body += &format!(" The macros would be left out. {MACROS_NEED_24G}");
        }
        if plan.changed.contains(&true) && any_endless(&seen[0]) {
            body += &format!("\n\n{STOP_ENDLESS}");
        }
        let c = ctl.clone();
        let d = confirm_dialog(&ctl.window, "Restore this backup?", &body, "Restore", true, move || {
            let lost = if keep.is_active() { lost.clone() } else { Vec::new() };
            let (plan, seen) = (plan.clone(), seen.clone());
            c.when_idle(move |c| start(c, plan, lost, seen));
        });
        d.set_extra_child(Some(&list));
    });
}

/// Keeps the copies, then writes; not if the controller does not hold what the question was about any more.
fn start(ctl: &Rc<Ctl>, plan: Restore, lost: Vec<Kept>, seen: Vec<Value>) {
    ctl.run("Reading the controller", everything(), true, move |ctl, res| {
        let now: Result<Vec<Value>, _> = res.into_iter().collect();
        let nothing = |why: &str| problem_dialog(&ctl.window, "Nothing was changed", why);
        match now {
            Ok(now) if now == seen => {}
            Ok(_) => return nothing("The controller has changed meanwhile. Restore the backup again."),
            Err(e) => return nothing(&e.message()),
        }
        let kept = lost.iter().try_for_each(|k| library::keep(&library::dir(), &k.slot, &k.steps, &library::today()));
        if let Err(m) = kept {
            return nothing(&format!("The copy could not be saved.\n\nReason: {m}"));
        }
        ctl.run("Restoring the backup", plan.commands().to_vec(), true, move |ctl, res| {
            let replies: Vec<Option<&Value>> = res.iter().map(|r| r.as_ref().ok()).collect();
            let o = plan.outcome(&replies);
            if o.complete {
                match plan.left_out_count() {
                    0 => ctl.toast("Backup restored."),
                    1 => ctl.toast("Backup restored without 1 macro."),
                    n => ctl.toast(&format!("Backup restored without {n} macros.")),
                }
            } else {
                let error = res.iter().find_map(|r| r.as_ref().err()).map(|e| e.message());
                let why = error.unwrap_or_else(|| "Reading back showed something else than was written.".to_owned());
                let parts = [
                    ("Restored", &o.done),
                    ("Empty, or still as before", &o.unsure),
                    ("Not complete: empty, or with incomplete macros", &o.broken),
                    ("Still as before", &o.untouched),
                ];
                let mut text =
                    "Restore the same backup again to repair it. Until then the active profile and the lighting \
                     effect may not be the right ones.\n"
                        .to_owned();
                for (what, slots) in parts.iter().filter(|(_, s)| !s.is_empty()) {
                    let list: Vec<String> = slots.iter().map(|n| format!("profile {}", n + 1)).collect();
                    text += &format!("\n{what}: {}", list.join(", "));
                }
                problem_dialog(
                    &ctl.window,
                    "The backup is not completely restored",
                    &format!("{text}\n\nReason: {why}"),
                );
            }
            ctl.load();
        });
    });
}
