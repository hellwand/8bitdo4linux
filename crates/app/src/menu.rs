//! The main menu (GNOME HIG: Keyboard Shortcuts, About), the shortcuts window and the rule for
//! when the Apply and Revert shortcuts are available.

use adw::prelude::*;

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

/// "8BitDo4Linux 0.1.3", small and dim, for the bottom of the controller list and the sidebar:
/// the version is visible without a controller and without opening About.
pub fn version_label() -> gtk::Label {
    gtk::Label::builder()
        .label(format!("8BitDo4Linux {}", env!("CARGO_PKG_VERSION")))
        .css_classes(["caption", "dim-label"])
        .selectable(true)
        .margin_top(8)
        .margin_bottom(8)
        .build()
}

pub fn about(parent: &gtk::Window) -> adw::AboutWindow {
    let w = adw::AboutWindow::builder()
        .transient_for(parent)
        .application_name("8BitDo4Linux")
        .application_icon(APP_ID)
        .version(env!("CARGO_PKG_VERSION"))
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
    use super::edit_actions_enabled;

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
