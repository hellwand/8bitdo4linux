//! Leaving a field for text or numbers, the same in every window: GTK keeps the focus in it until
//! another widget takes it, so after a click on an empty area it is not clear whether the value counts.

use adw::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::rc::Rc;

/// The field that has or last had the focus, and its text from before the edit.
type Last = Rc<RefCell<Option<(gtk::Text, String)>>>;

/// Watches every window that opens from now on. The application itself only knows the main window.
pub fn watch() {
    gtk::Window::toplevels().connect_items_changed(|all, at, _, added| {
        (at..at + added).filter_map(|i| all.item(i).and_downcast()).for_each(|w| watch_window(&w));
    });
}

fn watch_window(win: &gtk::Window) {
    let last = Last::default();
    let l = last.clone();
    win.connect_focus_widget_notify(move |w| {
        if let Some(t) = focused(w) {
            let text = t.text().into();
            l.replace(Some((t, text)));
        }
    });

    // Only looks: the click goes on to where it belongs.
    let click = gtk::GestureClick::builder().name("leave-field").build();
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let w = win.downgrade();
    click.connect_pressed(move |g, _, x, y| {
        let Some(win) = w.upgrade() else { return };
        let Some(t) = focused(&win) else { return };
        // The menu of a field is a surface of its own.
        if g.current_event().is_some_and(|e| e.surface() != win.surface()) {
            return;
        }
        // The whole row belongs to its field, with the title and the - and + buttons. A plain entry in a row
        // is one of several things there.
        let entry = t.parent().filter(|p| p.is::<gtk::Entry>());
        let field = entry.or_else(|| t.ancestor(adw::PreferencesRow::static_type())).or_else(|| t.parent());
        let hit = win.pick(x, y, gtk::PickFlags::DEFAULT);
        if !field.is_some_and(|f| hit.is_some_and(|h| h == f || h.is_ancestor(&f))) {
            leave(&win);
        }
    });
    win.add_controller(click);

    let keys = gtk::EventControllerKey::builder().name("leave-field").build();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let w = win.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        let Some(win) = w.upgrade() else { return glib::Propagation::Proceed };
        let before = last.borrow().clone();
        let Some(t) = focused(&win) else {
            // Tab goes on from the field that was left, not from the start of the window.
            if matches!(key, gdk::Key::Tab | gdk::Key::ISO_Left_Tab)
                && gtk::prelude::GtkWindowExt::focus(&win).is_none()
                && let Some((t, _)) = before.filter(|(t, _)| t.is_mapped())
            {
                t.grab_focus_without_selecting();
            }
            return glib::Propagation::Proceed;
        };
        // In a dialog with one field, Enter and Escape answer the dialog.
        if t.activates_default() {
            return glib::Propagation::Proceed;
        }
        match key {
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => leave(&win),
            gdk::Key::Escape => {
                if let Some((_, old)) = before.filter(|(l, old)| *l == t && t.text() != *old) {
                    t.set_text(&old);
                }
                leave(&win);
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);
}

/// The field with the focus. The search in an opened list is none: it goes away with the list.
fn focused(win: &gtk::Window) -> Option<gtk::Text> {
    let t = gtk::prelude::GtkWindowExt::focus(win).and_downcast::<gtk::Text>()?;
    t.ancestor(gtk::Popover::static_type()).is_none().then_some(t)
}

/// A number field takes its text when it loses the focus.
fn leave(win: &gtk::Window) {
    gtk::prelude::GtkWindowExt::set_focus(win, gtk::Widget::NONE);
}
