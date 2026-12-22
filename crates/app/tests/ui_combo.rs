//! GTK regression test: a combo row whose handler re-shows the value (as the Buttons page does after
//! every choice) must run its handler once per user choice and must not loop.
//!
//! Needs a display, so it is ignored by default; run it with a Wayland/X session or headless weston:
//! `cargo test -p eightbitdo4linux-app --test ui_combo -- --ignored`

use adw::prelude::*;
use eightbitdo4linux_app::pages::ChoiceCombo;
use std::cell::Cell;
use std::rc::Rc;

#[test]
#[ignore = "needs a display (run under weston or a desktop session)"]
fn selecting_a_value_runs_the_handler_once_and_showing_never_does() {
    adw::init().expect("a display is needed for this test");
    let labels: Vec<String> = ["A", "B", "X", "Y"].iter().map(|s| (*s).to_owned()).collect();
    let c = ChoiceCombo::new("Acts as", &labels);
    let calls = Rc::new(Cell::new(0u32));
    let chosen = Rc::new(Cell::new(usize::MAX));
    {
        let (calls, chosen, me) = (calls.clone(), chosen.clone(), Rc::downgrade(&c));
        c.connect_changed(move |i| {
            calls.set(calls.get() + 1);
            assert!(calls.get() < 5, "handler loops");
            chosen.set(i);
            // What the page does after a choice: show the (possibly unknown) value again.
            me.upgrade().unwrap().show(Some(i), "");
        });
    }
    // Why: this exact sequence froze the real app (notify -> set model -> notify ...).
    c.row.set_selected(1);
    assert_eq!((calls.get(), chosen.get()), (1, 1));

    // Showing from code never counts as a user choice, also for a value outside the list.
    c.show(Some(3), "");
    c.show(None, "Unknown (0x1234)");
    assert_eq!(calls.get(), 1);
    assert_eq!(c.row.selected(), 4, "the unknown value sits behind the choices");

    // Choosing again afterwards still works and the extra entry goes away.
    c.row.set_selected(0);
    assert_eq!((calls.get(), chosen.get()), (2, 0));
    assert_eq!(c.row.model().unwrap().n_items(), 4);
}
