//! The main menu (GNOME HIG: Keyboard Shortcuts, About), the shortcuts window and the rule for
//! when the Apply and Revert shortcuts are available.

use adw::prelude::*;
use eightbitdo_proto::VERSION;

pub const APP_ID: &str = "io.github.hellwand.EightBitDo4Linux";

/// Ctrl+S and Ctrl+Z act on the visible page's edits, like the Apply and Revert buttons: only with
/// unsaved edits on that page, and not while a write is running (the page is locked then, a second
/// Apply would send the same commands twice).
pub fn edit_actions_enabled(page_dirty: bool, busy: bool) -> bool {
    page_dirty && !busy
}

/// (action, accelerators) installed by [`crate::ui`]; the first accelerator is the one the
/// shortcuts window shows.
pub const ACCELS: &[(&str, &[&str])] = &[
    ("app.apply", &["<Ctrl>s"]),
    ("app.revert", &["<Ctrl>z"]),
    ("app.quit", &["<Ctrl>q"]),
    ("app.shortcuts", &["<Ctrl>question", "<Ctrl>slash"]),
];

/// The primary menu button for the end of a header bar; every header gets its own button on the
/// one menu model.
pub fn button() -> gtk::MenuButton {
    let menu = gtk::gio::Menu::new();
    let section = gtk::gio::Menu::new();
    section.append(Some("Keyboard Shortcuts"), Some("app.shortcuts"));
    section.append(Some("About 8BitDo4Linux"), Some("app.about"));
    menu.append_section(None, &section);
    let b = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .primary(false)
        .tooltip_text("Main menu")
        .build();
    b.update_property(&[gtk::accessible::Property::Label("Main menu")]);
    b
}

/// "v0.1.3", small and dim, for the bottom of the controller list and the sidebar:
/// the version is visible without a controller and without opening About. [`show_daemon_version`]
/// adds the daemon's if it differs.
pub fn version_label() -> gtk::Label {
    gtk::Label::builder()
        .label(version_text(None))
        .tooltip_text(format!("8BitDo4Linux {VERSION}"))
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["caption", "dim-label"])
        .selectable(true)
        .margin_top(8)
        .margin_bottom(8)
        .build()
}

/// `daemon`: the version the connected daemon reports, `None` if there is none or it did not say.
pub fn show_daemon_version(label: &gtk::Label, daemon: Option<&str>) {
    label.set_label(&version_text(daemon));
}

fn version_text(daemon: Option<&str>) -> String {
    let own = short_version(VERSION);
    match daemon {
        Some(d) if d != VERSION => format!("{own}\nThe daemon is a different build: {d}"),
        _ => own,
    }
}

/// The sidebar is narrow: "modified" is only in the tooltip and in About.
fn short_version(v: &str) -> String {
    format!("v{}", v.replace(", modified)", ")"))
}

pub fn about(parent: &gtk::Window) -> adw::AboutWindow {
    let w = adw::AboutWindow::builder()
        .transient_for(parent)
        .application_name("8BitDo4Linux")
        .application_icon(APP_ID)
        .version(VERSION)
        .developer_name("hellwand")
        .developers(vec!["hellwand".to_owned()])
        .website("https://hellwand.github.io/8bitdo4linux/")
        .issue_url("https://github.com/hellwand/8bitdo4linux/issues")
        .license_type(gtk::License::Gpl30)
        .comments("Unofficial, not affiliated with 8BitDo.")
        .build();
    w.present();
    w
}

pub fn shortcuts(parent: &gtk::Window) -> gtk::ShortcutsWindow {
    let row = |title: &str, accel: &str| {
        format!(
            "<child><object class=\"GtkShortcutsShortcut\"><property name=\"title\">{title}</property>\
             <property name=\"accelerator\">{}</property></object></child>",
            glib_escape(accel)
        )
    };
    let xml = format!(
        "<interface><object class=\"GtkShortcutsWindow\" id=\"w\"><property name=\"modal\">1</property>\
         <child><object class=\"GtkShortcutsSection\"><property name=\"section-name\">shortcuts</property>\
         <property name=\"max-height\">10</property>\
         <child><object class=\"GtkShortcutsGroup\"><property name=\"title\">General</property>{}{}{}{}</object></child>\
         <child><object class=\"GtkShortcutsGroup\"><property name=\"title\">Buttons page</property>{}</object></child>\
         </object></child></object></interface>",
        row("Apply the page's changes", "<Ctrl>s"),
        row("Revert the page's changes", "<Ctrl>z"),
        row("Keyboard shortcuts", "<Ctrl>question"),
        row("Quit", "<Ctrl>q"),
        row("Deselect the button", "Escape"),
    );
    // The builder only knows these types once they were used.
    gtk::ShortcutsWindow::static_type();
    gtk::ShortcutsSection::static_type();
    gtk::ShortcutsGroup::static_type();
    gtk::ShortcutsShortcut::static_type();
    let w: gtk::ShortcutsWindow = gtk::Builder::from_string(&xml).object("w").expect("shortcuts window");
    w.set_transient_for(Some(parent));
    w.present();
    w
}

fn glib_escape(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}

#[cfg(test)]
mod tests {
    use super::{VERSION, edit_actions_enabled, short_version, version_text};

    #[test]
    fn names_the_daemon_only_if_it_is_another_build() {
        // The usual case, app and daemon from one build: no second line to wonder about.
        assert_eq!(version_text(Some(VERSION)), version_text(None));
        // A release next to a development build of the same version, and one not yet restarted.
        for other in ["0.1.4", concat!(env!("CARGO_PKG_VERSION"), "-dev (0000000)")] {
            assert!(version_text(Some(other)).ends_with(&format!("different build: {other}")));
        }
    }

    /// Why: the whole text did not fit the sidebar (follow-up of #83).
    #[test]
    fn the_sidebar_shows_a_short_version() {
        assert_eq!(short_version("0.1.5-dev (dc9248a, modified)"), "v0.1.5-dev (dc9248a)");
        assert_eq!(short_version("0.1.5-dev (dc9248a)"), "v0.1.5-dev (dc9248a)");
        assert_eq!(short_version("0.2.0"), "v0.2.0");
    }

    #[test]
    fn needs_unsaved_edits() {
        // Nothing to apply or revert: the shortcut must not send an empty write.
        assert!(!edit_actions_enabled(false, false));
        assert!(edit_actions_enabled(true, false));
    }

    #[test]
    fn not_while_writing() {
        // The page is locked during a write; Ctrl+S then would double-send the commands.
        assert!(!edit_actions_enabled(true, true));
    }
}
