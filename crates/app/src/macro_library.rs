//! The list of the macros on this computer (#86), see `crate::library`. It is where macros are used, on
//! the Macros page of a profile, and where the profiles on this computer are, also without a controller.

use crate::device::{Ctl, Target, plain_row};
use crate::library::{self, Macro};
use crate::macro_editor::{self, Draft};
use crate::macro_steps;
use crate::model;
use crate::pages::{Sections, confirm_dialog, entry, group, main_button, more_button, name_dialog, save_ini};
use adw::prelude::*;
use eightbitdo_proto::macros::MacroFile;
use gtk::gio;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

pub struct MacroLibrary {
    pub group: adw::PreferencesGroup,
    bin: adw::BreakpointBin,
    rows: RefCell<Vec<adw::ActionRow>>,
    pub window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    /// `None` on the start page: there is no controller.
    ctl: Option<Weak<Ctl>>,
    /// On the Macros page of a profile: the macros can be added to it. New ones are made there.
    in_profile: bool,
}

thread_local! {
    static ALL: RefCell<Vec<Weak<MacroLibrary>>> = RefCell::default();
}

/// Reads the visible lists again, after a macro was saved by a window that does not know them.
pub fn refresh_shown() {
    let all: Vec<_> = ALL.with_borrow(|all| all.iter().filter_map(Weak::upgrade).collect());
    all.iter().filter(|l| l.group.is_mapped()).for_each(MacroLibrary::refresh);
}

/// "3 steps · 0.25 s · repeats 1×"
pub fn describe(f: &MacroFile) -> String {
    let steps = if f.steps.len() == 1 { "1 step".to_owned() } else { format!("{} steps", f.steps.len()) };
    let (length, repeats) = (macro_steps::duration_text(&f.steps), macro_steps::repeats_text(f.cycles));
    format!("{steps} \u{b7} {length} \u{b7} {repeats}")
}

impl MacroLibrary {
    /// `bin`: the page, see [`main_button`].
    pub fn new(
        bin: &adw::BreakpointBin,
        window: &adw::ApplicationWindow,
        toasts: &adw::ToastOverlay,
        ctl: Option<&Rc<Ctl>>,
    ) -> Rc<MacroLibrary> {
        let in_profile = ctl.is_some_and(|c| !matches!(c.target, Target::Controller));
        let group = group(
            "Macros on this computer",
            if in_profile {
                "Add one to this profile, or choose it for a button on the Buttons page. If you change one here, add it again: the copies in your profiles stay as they are."
            } else {
                "To use one, open a profile and add it on its Macros page."
            },
        );
        let lib = Rc::new(MacroLibrary {
            group,
            bin: bin.clone(),
            rows: RefCell::default(),
            window: window.clone(),
            toasts: toasts.clone(),
            ctl: ctl.map(Rc::downgrade),
            in_profile,
        });
        if !in_profile {
            let buttons = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
            let all = [
                ("New\u{2026}", "Create a macro", MacroLibrary::create as fn(&Rc<MacroLibrary>)),
                ("Import\u{2026}", "Add a macro file (.ini)", MacroLibrary::import),
            ];
            for (label, tip, run) in all {
                let b = gtk::Button::builder().label(label).tooltip_text(tip).css_classes(["flat"]).build();
                let l = Rc::downgrade(&lib);
                b.connect_clicked(move |_| {
                    if let Some(l) = l.upgrade() {
                        run(&l);
                    }
                });
                buttons.append(&b);
            }
            lib.group.set_header_suffix(Some(&buttons));
        }
        // Changed on another page: read again whenever the list appears.
        let l = Rc::downgrade(&lib);
        lib.group.connect_map(move |_| {
            if let Some(l) = l.upgrade() {
                l.refresh();
            }
        });
        ALL.with_borrow_mut(|all| {
            all.retain(|l| l.strong_count() > 0);
            all.push(Rc::downgrade(&lib));
        });
        lib
    }

    pub fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::builder().title(msg).use_markup(false).timeout(4).build());
    }

    /// The controller to record from, if one has to be named.
    pub fn device_arg(&self) -> Option<String> {
        self.ctl.as_ref()?.upgrade()?.device_arg()
    }

    pub fn refresh(self: &Rc<Self>) {
        self.rows.borrow_mut().drain(..).for_each(|r| self.group.remove(&r));
        let (macros, bad) = library::macros(&library::macro_dir());
        let mut rows = Vec::new();
        if macros.is_empty() {
            let how = if self.in_profile {
                "Choose \"Save to this computer\" in the menu of a macro to keep a copy here."
            } else {
                "Create a macro, or import a macro file."
            };
            rows.push(plain_row("No macros yet", how));
        }
        for m in macros {
            let row = plain_row(&m.name, &describe(&m.file));
            let act = |f: fn(&Rc<MacroLibrary>, &Macro)| {
                let (l, m) = (Rc::downgrade(self), m.clone());
                move || {
                    if let Some(l) = l.upgrade() {
                        f(&l, &m);
                    }
                }
            };
            let add = gtk::Button::builder()
                .label("Add to profile\u{2026}")
                .valign(gtk::Align::Center)
                .tooltip_text("Copy this macro into the profile and choose its button")
                .build();
            if self.in_profile {
                let run = act(MacroLibrary::add);
                add.connect_clicked(move |_| run());
                main_button(&self.bin, &row, &add);
            }
            let edit = gtk::Button::builder()
                .label("Edit")
                .valign(gtk::Align::Center)
                .tooltip_text("Edit the macro on this computer")
                .build();
            let run = act(MacroLibrary::edit);
            edit.connect_clicked(move |_| run());
            row.add_suffix(&edit);
            let (in_profile, to_profile) = (self.in_profile, act(MacroLibrary::add));
            let (export, rename, delete) =
                (act(MacroLibrary::export), act(MacroLibrary::rename), act(MacroLibrary::delete));
            row.add_suffix(&more_button(move || {
                let mut all: Sections = Vec::new();
                // Its button is not shown in a narrow window.
                if in_profile && !add.is_mapped() {
                    all.push((None, vec![entry("Add to profile\u{2026}", to_profile.clone())]));
                }
                all.push((
                    None,
                    vec![entry("Export\u{2026}", export.clone()), entry("Rename\u{2026}", rename.clone())],
                ));
                all.push((None, vec![entry("Delete\u{2026}", delete.clone())]));
                all
            }));
            rows.push(row);
        }
        if bad > 0 {
            rows.push(plain_row(
                &format!("{bad} file(s) in the macros folder could not be read"),
                &library::macro_dir().display().to_string(),
            ));
        }
        rows.iter().for_each(|r| self.group.add(r));
        *self.rows.borrow_mut() = rows;
    }

    /// Keeps a copy of a macro.
    pub fn save(self: &Rc<Self>, name: &str, file: &MacroFile) {
        let saved = library::save_macro(&library::macro_dir(), name, file);
        self.toast(&match &saved {
            Ok(name) => format!("Saved \"{name}\" to this computer."),
            Err(m) => m.clone(),
        });
        self.refresh();
    }

    /// Opens the editor of the profile with a copy; the start button is chosen there.
    fn add(self: &Rc<Self>, m: &Macro) {
        if let Some(c) = self.ctl.as_ref().and_then(Weak::upgrade) {
            macro_editor::open(&c, Draft { index: None, name: m.name.clone(), trigger: None, file: m.file.clone() });
        }
    }

    fn create(self: &Rc<Self>) {
        macro_editor::open_library(self, None);
    }

    fn edit(self: &Rc<Self>, m: &Macro) {
        macro_editor::open_library(self, Some(m.clone()));
    }

    fn import(self: &Rc<Self>) {
        let l = self.clone();
        choose_ini(&self.window, move |r| match r {
            Ok((name, file)) => l.save(&name, &file),
            Err(m) => l.toast(&m),
        });
    }

    fn export(self: &Rc<Self>, m: &Macro) {
        let l = self.clone();
        save_ini(&self.window, &m.name, m.file.clone(), move |text| l.toast(text));
    }

    fn rename(self: &Rc<Self>, m: &Macro) {
        let (l, m) = (self.clone(), m.clone());
        name_dialog(&self.window, "Rename macro", &m.name.clone(), move |name| {
            let new = match model::macro_name_error(name) {
                Some(e) => Err(e.to_owned()),
                None => library::change_macro(&m, name, &m.file),
            };
            if let Err(e) = new {
                l.toast(&e);
            }
            l.refresh();
        });
    }

    fn delete(self: &Rc<Self>, m: &Macro) {
        let (l, path) = (self.clone(), m.path.clone());
        confirm_dialog(
            &self.window,
            &format!("Delete \"{}\"?", m.name),
            "The file moves to the trash. Copies of this macro in your profiles stay.",
            "Delete",
            true,
            move || {
                // No permanent delete as a fallback: the dialog promised the trash.
                if let Err(err) = gio::File::for_path(&path).trash(gio::Cancellable::NONE) {
                    l.toast(&format!("Could not move {} to the trash: {err}", path.display()));
                }
                l.refresh();
            },
        );
    }
}

/// Asks for a macro file; `f` gets the name and the macro, or what is wrong.
pub fn choose_ini(window: &adw::ApplicationWindow, f: impl FnOnce(Result<(String, MacroFile), String>) + 'static) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Macro files (.ini)"));
    filter.add_pattern("*.ini");
    filter.add_pattern("*.INI");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder().title("Choose a macro file").filters(&filters).build();
    dialog.open(Some(window), gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else { return };
        let name = file.basename().map(|p| library::macro_name(&p)).unwrap_or_default();
        f(match file.load_contents(gio::Cancellable::NONE) {
            Ok((b, _)) => match MacroFile::parse_ini(&b) {
                Ok(m) if m.steps.is_empty() => Err("This macro file has no steps.".to_owned()),
                Ok(m) => Ok((name, m)),
                Err(e) => Err(format!("This is not a macro file: {e}")),
            },
            Err(e) => Err(format!("Could not read the file: {e}")),
        });
    });
}
