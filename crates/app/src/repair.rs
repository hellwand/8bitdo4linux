//! The window for a controller that does not start any more: how it gets into its boot mode, what is in it, and the ways
//! out. It only looks and lets the controller start; installing is the window of `firmware_update`.
//!
//! The daemon does not list a controller in its boot mode, so nothing here depends on a controller's page.

use crate::client::{self, JobMsg, RpcError};
use crate::commands::{self, InstallReply};
use crate::device::plain_row;
use crate::firmware::known;
use crate::firmware_update::{self, Plan, first_sentence, pill, sentence};
use crate::versions::Version;
use adw::prelude::*;
use eightbitdo_proto::firmware::Target;
use eightbitdo_proto::update::ENTER;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

pub const TRIED_ONCE: &str = "This was tried once, on a controller that was not damaged. 8BitDo's own software can repair a \
                              controller too.";
const OTHER_VERSION: &str = "If only the sticks, triggers or lights do not work, or if it does not start with this version: \
                             install the other version first, and then the one that you want. Their chip is only written if \
                             the version changes.";

/// What is in the boot mode.
#[derive(Debug, PartialEq)]
struct Found {
    /// A controller that can be repaired.
    there: bool,
    /// Its firmware is whole, so it can just be started.
    start: bool,
    text: String,
}

fn found(r: &InstallReply) -> Found {
    let failed = |name: &str| r.checks.iter().any(|c| !c.ok && c.check == name);
    // These two are no obstacle for an installation, which replaces both.
    let (waiting, damaged) = (failed("no other update"), failed("installed firmware"));
    let other = r.checks.iter().find(|c| !c.ok && !matches!(&*c.check, "no other update" | "installed firmware"));
    if let Some(c) = other {
        let text = if c.check == "reading" {
            format!("{} Try it again. If the controller is not found then: {ENTER}.", first_sentence(&c.text))
        } else {
            sentence(&c.text)
        };
        return Found { there: false, start: false, text };
    }
    let mut text = Vec::new();
    if waiting {
        text.push(
            "An update from before waits in the controller, and nobody knows whether it is complete. Installing a version \
             replaces it."
                .to_owned(),
        );
    }
    if damaged {
        text.push(
            "The firmware in the controller is damaged, or not a known original of 8BitDo; one with extra functions counts \
             as that too. Installing a version replaces it."
                .to_owned(),
        );
        if !waiting {
            text.push(
                "If you know that it works: unplug the cable, hold Home for about 12 seconds, let go, and connect it again \
                 without pressing LB or RB."
                    .to_owned(),
            );
        }
    } else {
        let is = r.from.as_deref().unwrap_or("firmware");
        text.push(format!("The firmware in the controller is 8BitDo's {is}, and it is not damaged."));
        if r.ready {
            text.push("\"Start It\" ends the boot mode and changes nothing.".to_owned());
        }
        text.push(OTHER_VERSION.to_owned());
    }
    Found { there: true, start: r.ready, text: text.join("\n\n") }
}

/// Heading and text for how the start ended. The daemon's texts name commands.
fn started(r: &InstallReply) -> (&'static str, String) {
    match r.state.as_str() {
        "left" => ("The controller runs again", sentence(&r.text)),
        "left_incomplete" => (
            "The controller runs, but not everything answers",
            format!(
                "The chip for sticks, triggers and lights does not answer. Restart the controller. {OTHER_VERSION}"
            ),
        ),
        "bootloader" => (
            "The controller is still in its boot mode",
            "Nothing was changed in it. Let go of LB and RB, and look again. If that does not help, install a version."
                .to_owned(),
        ),
        "unknown" => (
            "The controller did not come back yet",
            format!(
                "Nothing was changed in it. If it stays away, get it into the boot mode again: {ENTER}. Then install a \
                 version. {OTHER_VERSION}"
            ),
        ),
        _ => ("It is not known how this ended", sentence(&r.text)),
    }
}

struct Repair {
    main: adw::ApplicationWindow,
    path: PathBuf,
    win: adw::Window,
    /// How to get there. Out of the way once it is there, or the buttons would be out of view.
    steps: gtk::ListBox,
    look: gtk::Button,
    bar: gtk::ProgressBar,
    title: gtk::Label,
    text: gtk::Label,
    start: gtk::Button,
    install: Vec<gtk::Button>,
    from: RefCell<Option<Version>>,
    busy: Cell<bool>,
}

/// Opens the window. Nothing is sent before the user presses a button in it.
pub fn open(main: &adw::ApplicationWindow, path: PathBuf) {
    let label = |class: &str| {
        let center = gtk::Justification::Center;
        gtk::Label::builder().wrap(true).justify(center).css_classes([class]).build()
    };
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(12)
        .margin_end(12)
        .build();
    let (heading, warning) = (label("title-2"), label("warning"));
    heading.set_label("Repair a controller that does not start");
    warning.set_label(TRIED_ONCE);
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    for (title, text) in [
        ("1. Switch it off", "Unplug the cable and the dongle, and hold Home for about 12 seconds."),
        (
            "2. Start its boot mode",
            "Hold LB and RB while you plug the USB cable in, then let go. The computer sees it as \"8BitDo Boot\". Unplug \
             every other controller.",
        ),
        ("3. Look at it", "This only reads. After that you decide what to do."),
    ] {
        list.append(&plain_row(title, text));
    }
    let win = adw::Window::builder()
        .transient_for(main)
        .modal(true)
        .title("Repair")
        .default_width(560)
        .default_height(680)
        .width_request(340)
        .height_request(340)
        .build();
    let versions: Vec<Version> = known(Target::ControllerOnCable).collect();
    let r = Rc::new(Repair {
        main: main.clone(),
        path,
        win: win.clone(),
        steps: list.clone(),
        look: pill("Look at the Controller", "suggested-action"),
        bar: gtk::ProgressBar::builder().visible(false).build(),
        title: label("title-3"),
        text: label("body"),
        start: pill("Start It", "suggested-action"),
        install: versions.iter().map(|v| pill(&format!("Install {v}\u{2026}"), "flat")).collect(),
        from: RefCell::default(),
        busy: Cell::default(),
    });
    let on = |f: fn(&Rc<Repair>)| {
        let r = Rc::downgrade(&r);
        move |_: &gtk::Button| r.upgrade().iter().for_each(f)
    };
    r.look.connect_clicked(on(Repair::look));
    r.start.connect_clicked(on(Repair::start));
    for (button, to) in r.install.iter().zip(versions) {
        let r = Rc::downgrade(&r);
        button.connect_clicked(move |_| r.upgrade().iter().for_each(|r| r.install(to)));
    }
    let parts: [&gtk::Widget; 7] = [
        heading.upcast_ref(),
        warning.upcast_ref(),
        list.upcast_ref(),
        r.bar.upcast_ref(),
        r.title.upcast_ref(),
        r.text.upcast_ref(),
        r.start.upcast_ref(),
    ];
    parts.iter().for_each(|w| content.append(*w));
    r.install.iter().for_each(|b| content.append(b));
    r.offer(false, false);
    r.say("", "");

    let clamp = adw::Clamp::builder().maximum_size(520).child(&content).build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    r.look.set_margin_top(12);
    r.look.set_margin_bottom(12);
    let toolbar = adw::ToolbarView::builder().content(&scroll).bottom_bar_style(adw::ToolbarStyle::Raised).build();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.add_bottom_bar(&r.look);
    win.set_content(Some(&toolbar));
    // Only the window keeps `r`, and it lets go when it is closed.
    win.connect_close_request(move |_| {
        let _ = &r;
        glib::Propagation::Proceed
    });
    win.present();
}

impl Repair {
    fn say(&self, title: &str, text: &str) {
        for (label, text) in [(&self.title, title), (&self.text, text)] {
            label.set_label(text);
            label.set_visible(!text.is_empty());
        }
    }

    fn offer(&self, start: bool, install: bool) {
        self.steps.set_visible(!install);
        self.start.set_visible(start);
        self.install.iter().for_each(|b| b.set_visible(install));
    }

    /// Sends `firmware recover` without a file.
    fn run(
        self: &Rc<Self>,
        confirm: bool,
        title: &str,
        then: impl FnOnce(&Repair, Result<InstallReply, RpcError>) + 'static,
    ) {
        if self.busy.replace(true) {
            return; // a second click
        }
        self.look.set_sensitive(false);
        self.offer(false, false);
        self.steps.set_visible(false);
        self.say(title, "Leave the cable in, and press nothing on the controller.");
        self.bar.set_fraction(0.0);
        self.bar.set_visible(true);
        let rx = client::spawn_job(self.path.clone(), vec![commands::firmware_recover(None, confirm)], true);
        let r = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                let Some(r) = r.upgrade() else { return };
                match msg {
                    JobMsg::Progress(p) => r.bar.set_fraction(p.fraction().unwrap_or_default()),
                    JobMsg::Done(mut all) => {
                        let first = all.pop().unwrap_or_else(|| Err(RpcError::Transport("no reply".into())));
                        r.busy.set(false);
                        r.look.set_sensitive(true);
                        r.look.set_label("Look Again");
                        r.bar.set_visible(false);
                        return then(&r, first.and_then(|v| commands::parse_install(&v).map_err(RpcError::Transport)));
                    }
                }
            }
        });
    }

    fn look(self: &Rc<Self>) {
        self.run(false, "Reading the firmware", |r, reply| match reply {
            Ok(reply) => {
                let f = found(&reply);
                *r.from.borrow_mut() = reply.from.as_deref().and_then(Version::parse);
                r.offer(f.start, f.there);
                r.say(if f.there { "The controller is in its boot mode" } else { "Not possible like this" }, &f.text);
            }
            Err(e) => {
                r.offer(false, false);
                r.say("Not possible at the moment", &sentence(&e.message()));
            }
        });
    }

    fn start(self: &Rc<Self>) {
        self.run(true, "Starting the controller", |r, reply| match reply {
            Ok(reply) => {
                let (title, text) = started(&reply);
                r.say(title, &text);
            }
            // The daemon may have sent the start already.
            Err(e @ RpcError::Transport(_)) => r.say(
                "It is not known how this ended",
                &format!(
                    "{} Nothing was changed in the controller. \"Look Again\" shows whether it is still in its boot mode.",
                    sentence(&e.message())
                ),
            ),
            Err(e) => r.say("The controller was not started", &sentence(&e.message())),
        });
    }

    fn install(&self, to: Version) {
        let plan = Plan {
            target: Target::ControllerOnCable,
            to,
            from: *self.from.borrow(),
            beta: false,
            cable: true,
            functions: Vec::new(),
            installed: None,
            repair: true,
        };
        self.win.close();
        firmware_update::open_over(&self.main, self.path.clone(), None, plan);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(ready: bool, from: Option<&str>, failed: &[(&str, &str)]) -> InstallReply {
        let check =
            |(c, t): &(&str, &str)| commands::Check { check: (*c).to_owned(), ok: false, text: (*t).to_owned() };
        InstallReply {
            state: "checked".into(),
            text: String::new(),
            ready,
            from: from.map(str::to_owned),
            checks: failed.iter().map(check).collect(),
        }
    }

    /// Why: a damaged firmware or a waiting update must not be started, but is exactly what an installation is for.
    #[test]
    fn what_can_be_done_depends_on_what_is_in_the_controller() {
        let f = |ready, from, failed: &[&str]| {
            let failed: Vec<_> = failed.iter().map(|c| (*c, "x")).collect();
            let f = found(&reply(ready, from, &failed));
            (f.there, f.start)
        };
        assert_eq!(f(true, Some("1.10"), &[]), (true, true));
        for failed in [&["installed firmware"][..], &["no other update"], &["no other update", "installed firmware"]] {
            assert_eq!(f(false, None, failed), (true, false), "{failed:?}");
        }
        for failed in [&["device"][..], &["product"], &["reading"], &["a check of a later daemon"]] {
            assert_eq!(f(false, None, failed), (false, false), "{failed:?}");
        }
    }

    /// Why: without LB and RB the bootloader installs a waiting update, whether it is complete or not.
    #[test]
    fn starting_by_hand_is_not_named_while_an_update_waits() {
        let text = |failed: &[(&str, &str)]| found(&reply(false, None, failed)).text;
        assert!(text(&[("installed firmware", "")]).contains("without pressing LB or RB"));
        assert!(!text(&[("no other update", ""), ("installed firmware", "")]).contains("without pressing"));
    }

    /// Why: the daemon's text after a failed read tells to run a command again, which nobody did here.
    #[test]
    fn a_failed_read_names_no_command() {
        let daemon = "the device could not be read: no answer. Nothing was changed in it. Run the same command again";
        let text = found(&reply(false, None, &[("reading", daemon)])).text;
        assert!(text.starts_with("The device could not be read: no answer.") && !text.contains("command"), "{text}");
    }
}
