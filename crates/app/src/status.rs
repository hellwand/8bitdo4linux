//! The status bar. Everything has its fixed place, so that nothing moves or replaces anything else:
//! the controller's state on the left, one message about the user's work next to it (in a narrow
//! window on a line of its own), Revert and Apply on the right, and a thin line for requests that
//! take longer on the upper edge.

use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct StatusBar {
    pub root: gtk::Overlay,
    grid: gtk::Grid,
    info: gtk::Label,
    /// Two of the same: a new text fades in on the one that is hidden.
    message: gtk::Stack,
    sides: [(gtk::Box, gtk::Image, gtk::Label); 2],
    front: Cell<usize>,
    text: RefCell<String>,
    buttons: gtk::Stack,
    line: gtk::Revealer,
    progress: gtk::ProgressBar,
    /// The daemon says how far the request is; otherwise the line only moves.
    counted: Rc<Cell<bool>>,
}

/// The theme draws nothing at all of a progress bar at 0, not even while it pulses.
const VISIBLE: f64 = 0.02;

fn label() -> gtk::builders::LabelBuilder {
    gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End)
}

impl StatusBar {
    /// `has_buttons`: the pages above can have unsaved changes; the room for the buttons is then kept.
    pub fn new(revert: &gtk::Button, apply: &gtk::Button, has_buttons: bool) -> StatusBar {
        // Room for the longest text ("Profile 1: ... active" is only on the controller's own pages):
        // another profile or battery level must not move the message.
        let chars = if has_buttons { 28 } else { 64 };
        let info = label().css_classes(["dim-label"]).width_chars(chars).max_width_chars(chars).build();
        let message = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        let sides = [(); 2].map(|()| {
            let icon = gtk::Image::builder().visible(false).build();
            // As small as it gets: a long text must not push the other parts aside.
            let text = label().max_width_chars(1).hexpand(true).accessible_role(gtk::AccessibleRole::Status).build();
            let side = gtk::Box::builder().spacing(8).build();
            side.append(&icon);
            side.append(&text);
            message.add_child(&side);
            (side, icon, text)
        });
        let both = gtk::Box::builder().spacing(8).build();
        both.append(revert);
        both.append(apply);
        // Always as high as the buttons.
        let buttons = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .hhomogeneous(has_buttons)
            .vhomogeneous(true)
            .build();
        buttons.add_named(&gtk::Box::new(gtk::Orientation::Horizontal, 0), Some("none"));
        buttons.add_named(&both, Some("buttons"));

        let grid = gtk::Grid::builder()
            .column_spacing(18)
            .row_spacing(4)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();
        grid.attach(&info, 0, 0, 1, 1);
        grid.attach(&message, 1, 0, 1, 1);
        grid.attach(&buttons, 2, 0, 1, 1);

        let progress = gtk::ProgressBar::builder().fraction(VISIBLE).build();
        progress.add_css_class("osd"); // thin; the builder would drop the class of the orientation
        let line = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .child(&progress)
            .valign(gtk::Align::Start)
            .can_target(false)
            .build();
        let root = gtk::Overlay::builder().child(&grid).build();
        root.add_overlay(&line);
        StatusBar {
            root,
            grid,
            info,
            message,
            sides,
            front: Cell::new(0),
            text: RefCell::default(),
            buttons,
            line,
            progress,
            counted: Rc::default(),
        }
    }

    /// Makes the message go on its own line while `bp` applies.
    pub fn two_lines(&self, bp: &adw::Breakpoint) {
        let place = self.grid.layout_manager().expect("a grid has one").layout_child(&self.message);
        bp.add_setter(&place, "column", Some(&0.to_value()));
        bp.add_setter(&place, "row", Some(&1.to_value()));
        bp.add_setter(&place, "column-span", Some(&3.to_value()));
        bp.add_setter(&self.info, "hexpand", Some(&true.to_value()));
        bp.add_setter(&self.info, "width-chars", Some(&(-1).to_value()));
        // At the smallest width the battery level would be cut off next to the buttons.
        bp.add_setter(&self.info, "wrap", Some(&true.to_value()));
        bp.add_setter(&self.info, "lines", Some(&2.to_value()));
    }

    pub fn set_info(&self, text: &str) {
        self.info.set_text(text);
        self.info.set_tooltip_text(Some(text));
    }

    pub fn set_message(&self, text: &str, icon: Option<&str>, error: bool) {
        if *self.text.borrow() == text {
            return;
        }
        *self.text.borrow_mut() = text.to_owned();
        self.front.set(1 - self.front.get());
        let (side, image, label) = &self.sides[self.front.get()];
        label.set_text(text);
        label.set_tooltip_text(Some(text).filter(|t| !t.is_empty()));
        image.set_visible(icon.is_some());
        image.set_icon_name(icon);
        if error {
            side.add_css_class("error");
        } else {
            side.remove_css_class("error");
        }
        self.message.set_visible_child(side);
    }

    pub fn show_buttons(&self, on: bool) {
        self.buttons.set_visible_child_name(if on { "buttons" } else { "none" });
    }

    pub fn lock_buttons(&self, on: bool) {
        self.buttons.set_sensitive(!on);
    }

    /// A new request; `what` is for screen readers.
    pub fn begin(&self, what: &str) {
        self.counted.set(false);
        self.progress.update_property(&[gtk::accessible::Property::Label(what)]);
    }

    pub fn set_fraction(&self, fraction: f64) {
        self.counted.set(true);
        self.progress.set_fraction(fraction.max(VISIBLE));
    }

    pub fn show_line(&self, on: bool) {
        if on == self.line.reveals_child() {
            return;
        }
        self.line.set_reveal_child(on);
        if !on {
            return;
        }
        let (line, progress, counted) = (self.line.downgrade(), self.progress.clone(), self.counted.clone());
        let step = move || {
            if !counted.get() {
                progress.pulse();
            }
        };
        step();
        glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            let Some(line) = line.upgrade().filter(|l| l.reveals_child()) else { return glib::ControlFlow::Break };
            // Nothing moves by itself if the user has switched animations off.
            if line.settings().is_gtk_enable_animations() {
                step();
            }
            glib::ControlFlow::Continue
        });
    }
}
