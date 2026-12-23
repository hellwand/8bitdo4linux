//! What is kept on this computer, independent of the controller's three slots: profiles (#68) and
//! macros (#86). They can be saved from the controller, put on it later, renamed, deleted, imported
//! and exported.
//!
//! One JSON file per profile in `$XDG_DATA_HOME/8bitdo4linux/profiles`. The file holds the same Slot
//! JSON as `8bitdo4linux profile get --json` (under `"profile"`), so files from the command line can
//! be imported and library files can be fed to `profile set` (its `profile` part). That part has no
//! macros: on the controller their steps live apart from the profile, and a macro without its steps
//! would play whatever is there. They are under `"macros"`, each as `macro upload` takes it. Files
//! written up to 0.1.5 have none.
//!
//! One `.ini` file of the vendor app's format per macro in `$XDG_DATA_HOME/8bitdo4linux/macros`. The
//! format has no name: the macro is called like its file. Nor has it a start button.

use std::path::{Path, PathBuf};

use crate::commands::{self, Args};
use crate::model::copy_without_macros;
use eightbitdo_proto::commands::MACRO_BLOCK;
use eightbitdo_proto::macros::{MAX_STEPS, MacroFile, MacroStep, MacroUpload};
use eightbitdo_proto::profile::{MACROS_PER_SLOT, MacroRecord, Marker, Name, Slot};
use serde_json::{Value, json};

/// Marks a library file (`"format"`); a file without it is still accepted on import.
pub const FORMAT: &str = "8bitdo4linux-profile";

/// The steps of a profile's macros by their place in it, empty where there is none.
pub type Steps = [Vec<MacroStep>; MACROS_PER_SLOT];

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub slot: Slot,
    pub steps: Steps,
    /// When it was saved (`YYYY-MM-DD`), if the file says.
    pub saved: Option<String>,
}

impl Entry {
    /// The profile's name, as the controller would show it.
    pub fn name(&self) -> String {
        self.slot.name.text().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Unnamed profile".to_owned())
    }
}

fn data_dir() -> PathBuf {
    gtk::glib::user_data_dir().join("8bitdo4linux")
}

/// The folder of the profiles (created on first save).
pub fn dir() -> PathBuf {
    data_dir().join("profiles")
}

/// Puts a macro into a profile that is not on the controller: its record and its steps.
pub fn add_macro(slot: &mut Slot, steps: &mut Steps, up: &MacroUpload) -> Result<(), String> {
    let (i, n) = (usize::from(up.index), up.file.steps.len());
    if i >= MACROS_PER_SLOT || n == 0 || n > MAX_STEPS {
        return Err(format!("macro {i} with {n} steps"));
    }
    let name = Name::new(&up.name).map_err(|e| e.to_string())?;
    if !slot.macros.marker.is_enabled() {
        slot.macros.records.fill(MacroRecord::UNUSED);
        slot.macros.marker = Marker::ENABLED;
    }
    slot.macros.records[i] = MacroRecord {
        name,
        max_steps: n as u16,
        offset: (i * MACRO_BLOCK) as u16,
        key_map: up.trigger,
        cycles_num: up.file.cycles,
        interval_ms: up.file.interval_ms,
        ..MacroRecord::UNUSED
    };
    slot.macros.tidy();
    steps[i].clone_from(&up.file.steps);
    Ok(())
}

/// The macros of a profile, to be written into slot `to` of the controller.
fn uploads(slot: &Slot, steps: &Steps, to: u8) -> Vec<MacroUpload> {
    let used = slot.macros.used().into_iter().filter(|(i, _)| !steps[*i].is_empty());
    used.map(|(i, r)| MacroUpload {
        slot: to,
        index: i as u8,
        name: r.name.text().unwrap_or_default(),
        trigger: r.key_map,
        file: MacroFile { cycles: r.cycles_num, interval_ms: r.interval_ms, steps: steps[i].clone() },
    })
    .collect()
}

/// Reads a profile from library or command line JSON: `{"profile": <Slot>, ...}` or a bare Slot. The
/// path of the entry is empty.
pub fn parse(text: &str) -> Result<Entry, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("This is no profile file: {e}"))?;
    let p = v.get("profile").unwrap_or(&v);
    let slot: Slot = serde::Deserialize::deserialize(p).map_err(|e| format!("This file holds no profile: {e}"))?;
    let (mut slot, mut steps) = (copy_without_macros(&slot), Steps::default());
    // A bare Slot has "macros" too, but no steps.
    if let Some(m) = v.get("macros").filter(|_| v.get("profile").is_some()) {
        let bad = |e: String| format!("The macros in this file cannot be read: {e}");
        let macros: Vec<MacroUpload> = serde::Deserialize::deserialize(m).map_err(|e| bad(format!("{e}")))?;
        macros.iter().try_for_each(|m| add_macro(&mut slot, &mut steps, m)).map_err(bad)?;
    }
    let saved = v.get("saved").and_then(Value::as_str).map(str::to_owned);
    Ok(Entry { path: PathBuf::new(), slot, steps, saved })
}

/// The file text of a profile.
pub fn to_text(slot: &Slot, steps: &Steps, saved: Option<&str>) -> String {
    let v = json!({
        "format": FORMAT,
        "version": 1,
        "saved": saved,
        "profile": copy_without_macros(slot),
        "macros": uploads(slot, steps, 0),
    });
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

/// All profiles in `dir`, sorted by name. Files that cannot be read are skipped and counted.
pub fn list(dir: &Path) -> (Vec<Entry>, usize) {
    let mut out = Vec::new();
    let mut bad = 0;
    let Ok(rd) = std::fs::read_dir(dir) else { return (out, 0) };
    for e in rd.flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
            Ok(e) => out.push(Entry { path, ..e }),
            Err(_) => bad += 1,
        }
    }
    out.sort_by(|a, b| a.name().to_lowercase().cmp(&b.name().to_lowercase()).then(a.path.cmp(&b.path)));
    (out, bad)
}

/// `stem.json` in `dir`, or `stem-2.json` and so on if that is taken.
fn free_path(dir: &Path, stem: &str) -> PathBuf {
    let mut p = dir.join(format!("{stem}.json"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem}-{n}.json"));
        n += 1;
    }
    p
}

/// A file name for a profile.
fn stem(name: &str) -> String {
    let stem: String =
        name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let stem = stem.trim_matches('-');
    if stem.is_empty() { "profile".to_owned() } else { stem.to_owned() }
}

/// The date for the `saved` field of a profile that is saved now.
pub fn today() -> String {
    gtk::glib::DateTime::now_local().and_then(|d| d.format("%Y-%m-%d")).map_or_else(|_| String::new(), Into::into)
}

fn create_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create the folder {}: {e}", dir.display()))
}

/// Writes the file of a profile again. The old one is replaced only once the new one is complete: it
/// is the only copy.
pub fn write(e: &Entry) -> Result<(), String> {
    gtk::glib::file_set_contents(&e.path, to_text(&e.slot, &e.steps, e.saved.as_deref()).as_bytes())
        .map_err(|e| format!("Cannot save the profile: {e}"))
}

/// Saves a profile as a new library file and returns its path.
pub fn save(dir: &Path, slot: &Slot, steps: &Steps, saved: &str) -> Result<PathBuf, String> {
    create_dir(dir)?;
    let path = free_path(dir, &stem(&slot.name.text().unwrap_or_default()));
    let e = Entry { path, slot: slot.clone(), steps: steps.clone(), saved: Some(saved.to_owned()) };
    write(&e)?;
    Ok(e.path)
}

/// Keeps a copy of a profile (#85), unless one is there that has all of it. That one may have more
/// macros: it was put on the controller, but not all of them got there.
pub fn keep(dir: &Path, slot: &Slot, steps: &Steps, saved: &str) -> Result<(), String> {
    let has_all = |e: &Entry| {
        let settings = Slot { macros: slot.macros, ..e.slot.clone() };
        let there = e.slot.macros.used();
        settings == *slot && slot.macros.used().iter().all(|m| there.contains(m) && e.steps[m.0] == steps[m.0])
    };
    if list(dir).0.iter().any(has_all) {
        return Ok(());
    }
    save(dir, slot, steps, saved).map(drop)
}

/// Imports a profile file (library or `profile get --json` output) into `dir`.
pub fn import(dir: &Path, text: &str, today: &str) -> Result<PathBuf, String> {
    let e = parse(text)?;
    save(dir, &e.slot, &e.steps, e.saved.as_deref().unwrap_or(today))
}

/// Renames a library profile in place (the file keeps its path).
pub fn rename(e: &Entry, name: &str) -> Result<(), String> {
    let mut e = e.clone();
    e.slot.name = Name::new(name).map_err(|_| "The name is too long: at most 16 characters.".to_owned())?;
    write(&e)
}

/// The commands that put a profile into a slot of the controller, if wanted with its macros.
///
/// The profile is written first, with a record that nothing can start in the place of each macro: if a
/// later command fails, the missing macros show as incomplete on the Macros page.
pub fn put_commands(e: &Entry, to: usize, macros: bool) -> Vec<Args> {
    let mut s = copy_without_macros(&e.slot);
    s.marker = Marker::ENABLED;
    let ups = if macros { uploads(&e.slot, &e.steps, to as u8) } else { Vec::new() };
    for i in ups.iter().map(|u| usize::from(u.index)) {
        s.macros.records[i] = e.slot.macros.records[i].hidden();
    }
    s.macros.tidy();
    std::iter::once(commands::profile_set(to, &s)).chain(ups.iter().map(commands::macro_upload)).collect()
}

/// A macro in the library.
#[derive(Debug, Clone, PartialEq)]
pub struct Macro {
    pub path: PathBuf,
    /// Not longer than the controller takes.
    pub name: String,
    pub file: MacroFile,
}

/// The folder of the macros (created on first save).
pub fn macro_dir() -> PathBuf {
    data_dir().join("macros")
}

/// The name of a macro file: that of the file, cut to what the controller takes.
pub fn macro_name(path: &Path) -> String {
    cut(&path.file_stem().unwrap_or_default().to_string_lossy(), 16)
}

/// The start of a text, at most `max` UTF-16 units.
fn cut(text: &str, max: usize) -> String {
    let mut units = 0;
    let fits = |c: &char| {
        units += c.len_utf16();
        units <= max
    };
    text.chars().take_while(fits).collect()
}

/// Reads a macro file; `None` if it is gone or holds no macro.
pub fn read_macro(path: &Path) -> Option<MacroFile> {
    MacroFile::parse_ini(&std::fs::read(path).ok()?).ok().filter(|f| !f.steps.is_empty())
}

/// All macros in `dir`, sorted by name. Files that cannot be read are skipped and counted.
pub fn macros(dir: &Path) -> (Vec<Macro>, usize) {
    let (mut out, mut bad) = (Vec::new(), 0);
    let Ok(rd) = std::fs::read_dir(dir) else { return (out, 0) };
    for path in rd.flatten().map(|e| e.path()) {
        if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("ini")) {
            continue;
        }
        match read_macro(&path) {
            Some(file) => out.push(Macro { name: macro_name(&path), path, file }),
            None => bad += 1,
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.path.cmp(&b.path)));
    (out, bad)
}

/// The name as a file name; the macro is called like the file, so only what cannot be in one changes.
fn macro_stem(name: &str) -> String {
    let stem: String = name.trim().chars().map(|c| if c == '/' || c.is_control() { '-' } else { c }).collect();
    if stem.is_empty() { "Macro".to_owned() } else { stem }
}

/// Writes a macro file, all of it or nothing: what is left of a new one would take its name.
fn write_macro(path: &Path, file: &MacroFile) -> Result<(), String> {
    let all_or_nothing = gtk::glib::FileSetContentsFlags::CONSISTENT;
    gtk::glib::file_set_contents_full(path, &file.to_ini(), all_or_nothing, 0o666)
        .map_err(|e| format!("Cannot save the macro: {e}"))
}

/// Saves a macro as a new file and returns the name it got: with a number if another one has the name.
/// The same one again, with the same name, stays one file.
pub fn save_macro(dir: &Path, name: &str, file: &MacroFile) -> Result<String, String> {
    create_dir(dir)?;
    let stem = macro_stem(name);
    let (mut path, mut n) = (dir.join(format!("{stem}.ini")), 1);
    while path.exists() {
        if read_macro(&path).is_some_and(|f| f.to_ini() == file.to_ini()) {
            return Ok(macro_name(&path));
        }
        n += 1;
        // The number must not be what `macro_name` cuts off.
        let number = format!("-{n}");
        path = dir.join(format!("{}{number}.ini", cut(&stem, 16 - number.len())));
    }
    write_macro(&path, file)?;
    Ok(macro_name(&path))
}

/// Writes a changed macro back, under its new name, and returns that.
pub fn change_macro(m: &Macro, name: &str, file: &MacroFile) -> Result<String, String> {
    let mut path = m.path.clone();
    if name.trim() != m.name {
        path.set_file_name(format!("{}.ini", macro_stem(name)));
        if path.exists() {
            return Err("There is already a macro with this name on this computer.".to_owned());
        }
    }
    // The old file goes last: if anything fails, saving can be tried again.
    write_macro(&path, file)?;
    if path != m.path
        && let Err(e) = std::fs::remove_file(&m.path)
    {
        let _ = std::fs::remove_file(&path);
        return Err(format!("Cannot rename the macro: {e}"));
    }
    Ok(macro_name(&path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("8bd-lib-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn named(name: &str) -> Slot {
        let mut s = crate::model::default_slot(0);
        s.name = Name::new(name).unwrap();
        s
    }

    /// The point of the library: a profile saved from a slot comes back unchanged (settings and
    /// name), whatever happened to the slot in between.
    #[test]
    fn a_saved_profile_comes_back_unchanged() {
        let d = tmp("roundtrip");
        let mut s = named("GTA");
        s.hotwheel.speed = 3;
        save(&d, &s, &Steps::default(), "2026-12-23").unwrap();
        let (l, bad) = list(&d);
        assert_eq!((l.len(), bad), (1, 0));
        assert_eq!(l[0].name(), "GTA");
        assert_eq!(l[0].saved.as_deref(), Some("2026-12-23"));
        assert_eq!(put_commands(&l[0], 1, true), [commands::profile_set(1, &copy_without_macros(&s))]);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn jump(index: u8) -> MacroUpload {
        let step = MacroStep { ms: 50, keys: 0x1000, trigger: 0, left_joy: 0x7F7F, right_joy: 0x7F7F };
        let file = MacroFile { cycles: 0, interval_ms: 20, steps: vec![step; 3] };
        MacroUpload { slot: 0, index, name: "Jump".into(), trigger: eightbitdo_proto::profile::Output::P1, file }
    }

    /// Why: a macro that names steps the file does not have would play whatever the slot it is put
    /// into holds. That is so for files of the command line and those written up to 0.1.5.
    #[test]
    fn macros_without_their_steps_are_not_taken_over() {
        let mut s = named("M");
        add_macro(&mut s, &mut Steps::default(), &jump(1)).unwrap();
        for text in [json!({"saved": "x", "profile": s}), json!({"slot": 0, "profile": s}), json!(s)] {
            let e = parse(&text.to_string()).unwrap();
            assert_eq!((e.slot.macros.used().len(), e.slot.macros.incomplete().len()), (0, 0));
            assert_eq!(e.name(), "M");
        }
        // The same for a library file whose profile is given to `profile set` by hand.
        let mut steps = Steps::default();
        add_macro(&mut s, &mut steps, &jump(1)).unwrap();
        let v: Value = serde_json::from_str(&to_text(&s, &steps, None)).unwrap();
        assert_eq!(v["profile"]["macros"], json!(named("M").macros));
        // Why: a hand-copied file has no date; writing it again must not invent an empty one.
        assert_eq!(parse(&v.to_string()).unwrap().saved, None);
    }

    /// A profile comes back with its macros, and goes to the controller so that a break-off at any
    /// command shows every macro that is missing.
    #[test]
    fn a_profile_keeps_its_macros_and_is_never_complete_too_early() {
        let (mut s, mut steps) = (named("GTA"), Steps::default());
        add_macro(&mut s, &mut steps, &jump(1)).unwrap();
        add_macro(&mut s, &mut steps, &jump(3)).unwrap();
        let e = parse(&to_text(&s, &steps, Some("x"))).unwrap();
        assert_eq!((&e.slot, &e.steps), (&s, &steps));

        let cmds = put_commands(&e, 2, true);
        assert_eq!(cmds.iter().map(|c| c[1].as_str()).collect::<Vec<_>>(), ["set", "upload", "upload"]);
        let first: Slot = serde_json::from_str(&cmds[0][3]).unwrap();
        assert!(first.macros.used().is_empty(), "nothing plays before its steps are there");
        assert_eq!(first.macros.incomplete().iter().map(|(i, _)| *i).collect::<Vec<_>>(), [1, 3]);
        let last: MacroUpload = serde_json::from_str(&cmds[2][2]).unwrap();
        assert_eq!(last, MacroUpload { slot: 2, ..jump(3) });
        // Where macros cannot be saved, nothing may look incomplete.
        assert_eq!(put_commands(&e, 2, false), [commands::profile_set(2, &copy_without_macros(&s))]);
    }

    /// Why: replacing a profile again and again must not fill the list with copies of it, but one that
    /// differs only in the steps of a macro would be lost.
    #[test]
    fn the_same_copy_is_kept_once() {
        let d = tmp("keep");
        let (mut s, mut steps) = (named("GTA"), Steps::default());
        let mut up = jump(0);
        for ms in [50, 50, 60, 60] {
            up.file.steps[1].ms = ms;
            add_macro(&mut s, &mut steps, &up).unwrap();
            keep(&d, &s, &steps, "2026-12-23").unwrap();
            keep(&d, &s, &steps, "2026-12-24").unwrap();
        }
        assert_eq!(list(&d).0.len(), 2);
        // Its macros did not get to the controller: nothing is lost with it.
        keep(&d, &copy_without_macros(&s), &Steps::default(), "2026-12-25").unwrap();
        assert_eq!(list(&d).0.len(), 2);
        s.hotwheel.speed += 1;
        keep(&d, &copy_without_macros(&s), &Steps::default(), "2026-12-25").unwrap();
        assert_eq!(list(&d).0.len(), 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The file name is the name of the macro, and two macros of one name stay apart.
    #[test]
    fn macros_are_kept_under_their_names() {
        let d = tmp("macros");
        let (file, mut other) = (jump(0).file, jump(0).file);
        other.cycles = 5;
        let names = || macros(&d).0.into_iter().map(|m| m.name).collect::<Vec<_>>();
        for f in [&file, &file, &other, &other] {
            save_macro(&d, "Jump far", f).unwrap();
        }
        assert_eq!(names(), ["Jump far", "Jump far-2"], "the same macro is not kept twice");
        let m = macros(&d).0.remove(1);
        assert_eq!(m.file, other);
        assert!(change_macro(&m, "Jump far", &file).is_err(), "would replace the other one");
        change_macro(&m, "Up/down", &file).unwrap();
        assert_eq!((names(), macros(&d).0[1].file.clone()), (vec!["Jump far".into(), "Up-down".into()], file.clone()));
        // The write fails (the file name has no room for that of a temporary file): the macro is still there,
        // and saving it can be tried again.
        let m = macros(&d).0.remove(1);
        assert!(change_macro(&m, &"x".repeat(245), &other).is_err());
        assert_eq!((names(), macros(&d).1), (vec!["Jump far".into(), "Up-down".into()], 0));
        assert_eq!(change_macro(&m, "Down", &other).unwrap(), "Down");
        assert_eq!(names(), ["Down", "Jump far"]);
        // The number of a second one is seen also behind a name of full length.
        assert_eq!(save_macro(&d, "Sixteen letters!", &file).unwrap(), "Sixteen letters!");
        for _ in 0..2 {
            assert_eq!(save_macro(&d, "Sixteen letters!", &other).unwrap(), "Sixteen letter-2");
        }
        // The controller takes 16 characters; a file can have a longer name, or another ending.
        std::fs::write(d.join("A very long name for a macro.INI"), file.to_ini()).unwrap();
        std::fs::write(d.join("broken.ini"), "x").unwrap();
        assert_eq!((names()[0].as_str(), macros(&d).1), ("A very long name", 1));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `8bitdo4linux profile get --json` output can be imported; same names do not overwrite.
    #[test]
    fn command_line_files_import_and_names_never_collide() {
        let d = tmp("import");
        let cli = serde_json::to_string(&json!({"slot": 0, "profile": named("Race")})).unwrap();
        let a = import(&d, &cli, "2026-12-24").unwrap();
        let b = import(&d, &cli, "2026-12-24").unwrap();
        assert_ne!(a, b);
        assert_eq!(list(&d).0.len(), 2);
        assert!(import(&d, "{\"no\": 1}", "x").is_err(), "not a profile");
        assert!(import(&d, "nonsense", "x").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Every Apply writes the only copy of the profile again. A full disk or a crash meanwhile must
    /// leave the old one: a second link to it shows whether it was written into.
    #[test]
    fn writing_again_never_touches_the_old_file() {
        let d = tmp("again");
        let path = save(&d, &named("Old"), &Steps::default(), "2026-12-23").unwrap();
        let old = std::fs::read_to_string(&path).unwrap();
        std::fs::hard_link(&path, d.join("link")).unwrap();
        let mut e = list(&d).0.remove(0);
        e.slot = named("New");
        write(&e).unwrap();
        assert_eq!(e.path, path);
        assert_eq!(list(&d).0[0].name(), "New");
        assert_eq!(std::fs::read_to_string(d.join("link")).unwrap(), old);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rename_keeps_the_file_and_checks_the_length() {
        let d = tmp("rename");
        save(&d, &named("Old"), &Steps::default(), "2026-12-23").unwrap();
        let e = list(&d).0.remove(0);
        rename(&e, "New").unwrap();
        let l = list(&d).0;
        assert_eq!((l.len(), l[0].name(), &l[0].path), (1, "New".to_owned(), &e.path));
        assert!(rename(&e, "seventeen chars!!").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
