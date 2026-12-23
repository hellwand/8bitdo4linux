//! The profile library: profiles kept on this computer, independent of the controller's three
//! slots (#68). A profile can be saved from a slot, put into any slot later, renamed, deleted,
//! imported and exported, without losing it when its slot is overwritten.
//!
//! One JSON file per profile in `$XDG_DATA_HOME/8bitdo4linux/profiles`. The file holds the same Slot
//! JSON as `8bitdo4linux profile get --json` (under `"profile"`), so files from the command line can
//! be imported and library files can be fed to `profile set` (its `profile` part). Macro steps live
//! in the controller's flash per slot and are not part of a profile: the library keeps profiles
//! without macros, as copying between slots does.

use std::path::{Path, PathBuf};

use eightbitdo_proto::profile::{Name, Slot};
use serde_json::{Value, json};

/// Marks a library file (`"format"`); a file without it is still accepted on import.
pub const FORMAT: &str = "8bitdo4linux-profile";

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub slot: Slot,
    /// When it was saved (`YYYY-MM-DD`), if the file says.
    pub saved: Option<String>,
}

impl Entry {
    /// The profile's name, as the controller would show it.
    pub fn name(&self) -> String {
        self.slot.name.text().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Unnamed profile".to_owned())
    }
}

/// The library folder (created on first save).
pub fn dir() -> PathBuf {
    gtk::glib::user_data_dir().join("8bitdo4linux").join("profiles")
}

/// Reads a profile from library or command line JSON: `{"profile": <Slot>, ...}` or a bare Slot.
pub fn parse(text: &str) -> Result<(Slot, Option<String>), String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("This is no profile file: {e}"))?;
    let p = v.get("profile").unwrap_or(&v);
    let slot: Slot = serde::Deserialize::deserialize(p).map_err(|e| format!("This file holds no profile: {e}"))?;
    let saved = v.get("saved").and_then(Value::as_str).map(str::to_owned);
    Ok((crate::model::copy_without_macros(&slot), saved))
}

/// The file text of a profile.
pub fn to_text(slot: &Slot, saved: Option<&str>) -> String {
    let v = json!({
        "format": FORMAT,
        "version": 1,
        "saved": saved,
        "profile": crate::model::copy_without_macros(slot),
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
            Ok((slot, saved)) => out.push(Entry { path, slot, saved }),
            Err(_) => bad += 1,
        }
    }
    out.sort_by(|a, b| a.name().to_lowercase().cmp(&b.name().to_lowercase()).then(a.path.cmp(&b.path)));
    (out, bad)
}

/// A file name for `name` in `dir` that is not taken yet.
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let stem: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_owned();
    let stem = if stem.is_empty() { "profile".to_owned() } else { stem };
    let mut p = dir.join(format!("{stem}.json"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem}-{n}.json"));
        n += 1;
    }
    p
}

/// The date for the `saved` field of a profile that is saved now.
pub fn today() -> String {
    gtk::glib::DateTime::now_local().and_then(|d| d.format("%Y-%m-%d")).map_or_else(|_| String::new(), Into::into)
}

/// Writes the file of a profile again. The old one is replaced only once the new one is complete: it
/// is the only copy.
pub fn write(path: &Path, slot: &Slot, saved: Option<&str>) -> Result<(), String> {
    gtk::glib::file_set_contents(path, to_text(slot, saved).as_bytes())
        .map_err(|e| format!("Cannot save the profile: {e}"))
}

/// Saves a profile as a new library file and returns its path.
pub fn save(dir: &Path, slot: &Slot, saved: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create the folder for the profiles: {e}"))?;
    let name = slot.name.text().unwrap_or_default();
    let path = free_path(dir, &name);
    write(&path, slot, Some(saved))?;
    Ok(path)
}

/// Imports a profile file (library or `profile get --json` output) into `dir`.
pub fn import(dir: &Path, text: &str, today: &str) -> Result<PathBuf, String> {
    let (slot, saved) = parse(text)?;
    save(dir, &slot, saved.as_deref().unwrap_or(today))
}

/// Renames a library profile in place (the file keeps its path).
pub fn rename(e: &Entry, name: &str) -> Result<(), String> {
    let mut slot = e.slot.clone();
    slot.name = Name::new(name).map_err(|_| "The name is too long: at most 16 characters.".to_owned())?;
    write(&e.path, &slot, e.saved.as_deref())
}

/// The profile of a library entry, ready to write into a slot.
pub fn for_slot(e: &Entry) -> Slot {
    let mut s = crate::model::copy_without_macros(&e.slot);
    s.marker = eightbitdo_proto::profile::Marker::ENABLED;
    s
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
        save(&d, &s, "2026-12-23").unwrap();
        let (l, bad) = list(&d);
        assert_eq!((l.len(), bad), (1, 0));
        assert_eq!(l[0].name(), "GTA");
        assert_eq!(l[0].saved.as_deref(), Some("2026-12-23"));
        assert_eq!(for_slot(&l[0]), crate::model::copy_without_macros(&s));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Macro steps stay in the slot's flash; a library profile that kept the bindings would point
    /// at steps of whatever slot it is put into later.
    #[test]
    fn macros_are_not_kept() {
        let mut s = named("M");
        s.macros.total_cnt = 2;
        s.macros.records[0].max_steps = 5;
        let (back, _) = parse(&to_text(&s, Some("x"))).unwrap();
        // Why: a hand-copied file has no date; writing it again must not invent an empty one.
        assert_eq!(parse(&to_text(&s, None)).unwrap().1, None);
        assert_eq!(back.macros.total_cnt, 0);
        assert_eq!(back.macros.records[0].max_steps, 0);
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
        let path = save(&d, &named("Old"), "2026-12-23").unwrap();
        let old = std::fs::read_to_string(&path).unwrap();
        std::fs::hard_link(&path, d.join("link")).unwrap();
        write(&path, &named("New"), None).unwrap();
        assert_eq!(list(&d).0[0].name(), "New");
        assert_eq!(std::fs::read_to_string(d.join("link")).unwrap(), old);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rename_keeps_the_file_and_checks_the_length() {
        let d = tmp("rename");
        save(&d, &named("Old"), "2026-12-23").unwrap();
        let e = list(&d).0.remove(0);
        rename(&e, "New").unwrap();
        let l = list(&d).0;
        assert_eq!((l.len(), l[0].name(), &l[0].path), (1, "New".to_owned(), &e.path));
        assert!(rename(&e, "seventeen chars!!").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
