//! Window, device list and the empty states.

use crate::art::Art;
use crate::client::{self, ClientEvent, Device, Problem, State};
use crate::device::{Battery, DeviceView, Leave, connection_text, display_name};
use crate::menu;
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

struct Ui {
    window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    /// Over every page; the device list's messages (a device page has its own).
    toasts: adw::ToastOverlay,
    stack: gtk::Stack,
    status: adw::StatusPage,
    list: gtk::ListBox,
    version: gtk::Label,
    page: RefCell<Option<OpenDevice>>,
    state: RefCell<Option<State>>,
    shot: Option<Shot>,
    shot_scheduled: std::cell::Cell<bool>,
    shot_target: RefCell<Option<gtk::Widget>>,
    apply_action: gio::SimpleAction,
    revert_action: gio::SimpleAction,
    /// Controllers in the last state (0 without a daemon connection).
    last_count: std::cell::Cell<usize>,
    /// Cleared once the user goes back to the list themselves; then the list stays.
    auto_open: std::cell::Cell<bool>,
}

struct OpenDevice {
    id: String,
    view: DeviceView,
    profiles: Option<Value>,
}

/// Debug aid for reviewing the UI without a desktop: renders the window to a PNG and quits.
/// `EIGHTBITDO4LINUX_SHOT="page=buttons;scheme=dark;view=back;select=P1;dirty=1;slot=1;size=700x800;out=/path.png"`
/// (`slot`: the profile to edit, 0-based)
struct Shot {
    page: String,
    dark: bool,
    view: Option<String>,
    select: Option<String>,
    dirty: bool,
    apply: bool,
    /// Switch to the next profile after `dirty`, and render the discard dialog it opens.
    guard: bool,
    /// Show the busy state of the status bar (no request is sent).
    busy: bool,
    poke: bool,
    /// "menu", "about", "shortcuts", or the app action "quit", "apply", "revert": open/run that before the shot.
    open: Option<String>,
    wizard: Option<String>,
    /// Render the macro editor for a macro with this name.
    macro_stem: Option<String>,
    slot: Option<usize>,
    size: Option<(i32, i32)>,
    out: String,
}

fn parse_shot() -> Option<Shot> {
    let v = std::env::var("EIGHTBITDO4LINUX_SHOT").ok()?;
    let get = |k: &str| v.split(';').find_map(|p| p.strip_prefix(&format!("{k}=")).map(str::to_owned));
    Some(Shot {
        page: get("page").unwrap_or_else(|| "overview".into()),
        dark: get("scheme").as_deref() == Some("dark"),
        view: get("view"),
        select: get("select"),
        dirty: get("dirty").is_some() || get("apply").is_some() || get("guard").is_some(),
        apply: get("apply").is_some(),
        guard: get("guard").is_some(),
        busy: get("busy").is_some(),
        poke: get("poke").is_some(),
        open: get("open"),
        wizard: get("wizard"),
        macro_stem: get("macro"),
        slot: get("slot").and_then(|s| s.parse().ok()),
        size: get("size").and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))),
        out: get("out")?,
    })
}

pub fn activate(app: &adw::Application) {
    if let Some(w) = app.active_window() {
        w.present();
        return;
    }
    if let Some(s) = parse_shot() {
        adw::StyleManager::default().set_color_scheme(if s.dark {
            adw::ColorScheme::ForceDark
        } else {
            adw::ColorScheme::ForceLight
        });
    }
    // Overlay scrollbars only show while the pointer moves; keep them visible so a page that continues
    // below the window edge is recognisable as such.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_overlay_scrolling(false);
    }
    let ui = Rc::new(build(app));
    install_actions(app, &ui);
    let weak = Rc::downgrade(&ui);
    ui.window.connect_close_request(move |w| {
        let ctl = weak.upgrade().and_then(|ui| ui.page.borrow().as_ref().map(|p| p.view.ctl.clone()));
        match ctl {
            Some(c) if c.any_dirty() => {
                let w = w.clone();
                // Discard and a successful Apply clear the edits, so this close goes through.
                c.guard(Leave::Device, move |_| w.close(), |_| {});
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    let rx = client::spawn(client::socket_path());
    glib::spawn_future_local(async move {
        while let Ok(ev) = rx.recv().await {
            ui.handle(ev);
        }
    });
}

/// The menu entries and shortcuts. Apply and Revert call what the buttons call, only while that
/// page has unsaved edits and no write runs; Quit closes the window, so the close guard still asks.
/// None of them act while a dialog or the About window has the focus.
fn main(ui: &Rc<Ui>) -> bool {
    ui.window.is_active() || ui.shot.is_some()
}

fn install_actions(app: &adw::Application, ui: &Rc<Ui>) {
    let weak = Rc::downgrade(ui);
    let on = |name: &str, f: fn(&Rc<Ui>)| {
        let a = gio::SimpleAction::new(name, None);
        let weak = weak.clone();
        a.connect_activate(move |_, _| {
            if let Some(ui) = weak.upgrade() {
                f(&ui);
            }
        });
        app.add_action(&a);
    };
    on("about", |ui| {
        menu::about(ui.window.upcast_ref());
    });
    on("shortcuts", |ui| {
        menu::shortcuts(ui.window.upcast_ref());
    });
    on("quit", |ui| {
        if main(ui) {
            ui.window.close();
        }
    });
    for (a, f) in [
        (&ui.apply_action, (|c: &Rc<crate::device::Ctl>| c.apply()) as fn(&Rc<crate::device::Ctl>)),
        (&ui.revert_action, |c| c.revert()),
    ] {
        a.set_enabled(false);
        let weak = Rc::downgrade(ui);
        a.connect_activate(move |_, _| {
            let Some(ui) = weak.upgrade() else { return };
            let ctl = ui.page.borrow().as_ref().map(|p| p.view.ctl.clone());
            if let Some(c) = ctl
                && main(&ui)
                && c.can_edit_action()
            {
                f(&c);
            }
        });
        app.add_action(a);
    }
    for (action, accels) in menu::ACCELS {
        app.set_accels_for_action(action, accels);
    }
}

fn build(app: &adw::Application) -> Ui {
    let status = adw::StatusPage::new();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .valign(gtk::Align::Start)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(640)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .child(&list)
        .build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    let stack = gtk::Stack::new();
    stack.add_named(&status, Some("status"));
    stack.add_named(&scroll, Some("devices"));

    let header = adw::HeaderBar::new();
    header.pack_end(&menu::button());
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    let version = menu::version_label();
    toolbar.add_bottom_bar(&version);
    let root = adw::NavigationPage::builder().title("Controllers").tag("devices").child(&toolbar).build();
    let nav = adw::NavigationView::new();
    nav.add(&root);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&nav));

    // The shot size has to be set before the first present; later it is ignored.
    let (w, h) = parse_shot().and_then(|s| s.size).unwrap_or((1200, 800));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("8BitDo4Linux")
        .default_width(w)
        .default_height(h)
        .width_request(360)
        .height_request(360)
        .content(&toasts)
        .build();
    if eightbitdo_proto::is_dev_build() {
        window.add_css_class("devel");
    }
    window.present();

    let ui = Ui {
        window,
        nav,
        toasts,
        stack,
        status,
        list,
        version,
        page: RefCell::new(None),
        state: RefCell::new(None),
        shot: parse_shot(),
        shot_scheduled: Default::default(),
        shot_target: RefCell::new(None),
        apply_action: gio::SimpleAction::new("apply", None),
        revert_action: gio::SimpleAction::new("revert", None),
        last_count: Default::default(),
        auto_open: std::cell::Cell::new(true),
    };
    ui.show_problem_text("Connecting", "Waiting for the 8bitdo4linux daemon.", true);
    ui
}

impl Ui {
    fn handle(self: &Rc<Self>, ev: ClientEvent) {
        match ev {
            ClientEvent::Connecting => {
                self.set_state(None);
                self.show_problem_text("Connecting", "Waiting for the 8bitdo4linux daemon.", true);
            }
            ClientEvent::Problem(p) => {
                self.set_state(None);
                let (title, text) = problem_text(&p);
                self.show_problem_text(title, &text, false);
            }
            ClientEvent::State(st) => self.set_state(Some(st)),
        }
    }

    fn show_problem_text(&self, title: &str, text: &str, busy: bool) {
        self.status.set_title(&glib::markup_escape_text(title));
        // The description is Pango markup: escape what may carry & or <.
        self.status.set_description(Some(&glib::markup_escape_text(text)));
        if busy {
            let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build();
            self.status.set_child(Some(&spinner));
            self.status.set_icon_name(None);
        } else {
            self.status.set_child(if title == "Daemon not running" { Some(start_command()) } else { None }.as_ref());
            self.status.set_icon_name(Some(match title {
                "Access denied" => "dialog-password-symbolic",
                _ => "dialog-warning-symbolic",
            }));
        }
        self.stack.set_visible_child_name("status");
    }

    /// `None`: no daemon connection, the device list and any open device page go away.
    fn set_state(self: &Rc<Self>, st: Option<State>) {
        *self.state.borrow_mut() = st.clone();
        let devices = st.as_ref().map(|s| s.devices.as_slice()).unwrap_or(&[]);
        self.rebuild_list(devices);
        menu::show_daemon_version(&self.version, st.as_ref().and_then(|s| s.daemon.as_deref()));
        if let Some(st) = &st {
            if st.devices.is_empty() {
                self.status.set_child(gtk::Widget::NONE);
                self.status.set_icon_name(Some("input-gaming-symbolic"));
                self.status.set_title("No controller found");
                self.status.set_description(Some(
                    "Connect an 8BitDo controller with a USB cable, or plug in its 2.4 GHz dongle.",
                ));
                self.stack.set_visible_child_name("status");
            } else {
                self.stack.set_visible_child_name("devices");
            }
        }
        let before = self.last_count.replace(devices.len());
        let open = self.page.borrow().as_ref().map(|p| p.id.clone());
        if open.is_none()
            && self.shot.is_none()
            && let [d] = devices
            && should_auto_open(self.auto_open.get(), before, devices.len())
        {
            self.open_device(&d.id.clone());
        }
        if let Some(id) = open {
            match devices.iter().find(|d| d.id == id) {
                Some(d) => {
                    let mut page = self.page.borrow_mut();
                    if let Some(p) = page.as_mut() {
                        p.view.update(d, devices.len() > 1);
                        if p.profiles != d.profiles {
                            p.profiles = d.profiles.clone();
                            p.view.profiles_changed(d.profiles.as_ref());
                        }
                    }
                }
                None => {
                    // Its own statement: without animations the pop below runs `connect_hidden` at
                    // once, which borrows `page` again.
                    let taken = self.page.borrow_mut().take();
                    if let Some(p) = taken {
                        p.view.ctl.gone.set(true);
                        self.apply_action.set_enabled(false);
                        self.revert_action.set_enabled(false);
                        if p.view.has_unsaved() {
                            // Nothing can be written any more; at least say so.
                            self.toasts.add_toast(
                                adw::Toast::builder()
                                    .title("Controller disconnected. Unsaved changes were not written.")
                                    .timeout(0)
                                    .build(),
                            );
                        } else if p.view.ctl.forgets() && st.is_some() {
                            // Without the daemon (`st`) it is not lost: the daemon saves when it ends.
                            self.toasts.add_toast(
                                adw::Toast::builder()
                                    .title("Controller disconnected before the last changes were saved. Check them.")
                                    .timeout(0)
                                    .build(),
                            );
                        }
                        self.nav.pop_to_page(&self.nav.find_page("devices").expect("root page"));
                    }
                }
            }
        }
        if let Some(shot) = &self.shot
            && !self.shot_scheduled.get()
            && let Some(d) = devices.first()
        {
            self.shot_scheduled.set(true);
            if shot.page != "list" {
                self.open_device(&d.id.clone());
            }
            self.schedule_shot();
        }
    }

    fn rebuild_list(self: &Rc<Self>, devices: &[Device]) {
        self.list.remove_all();
        for d in devices {
            let row = adw::ActionRow::builder()
                .title(display_name(d))
                .subtitle(format!(
                    "{} \u{b7} {}",
                    connection_text(&d.connection),
                    d.firmware.as_deref().map(|f| format!("Firmware {f}")).unwrap_or_else(|| "Firmware unknown".into())
                ))
                .use_markup(false)
                .activatable(true)
                .build();
            let thumb = Art::new(&d.model, false);
            thumb.set_active_profile(
                d.profiles.as_ref().and_then(|p| p.get("active")).and_then(Value::as_u64).map(|n| n as usize),
            );
            thumb.area.set_content_width(104);
            thumb.area.set_content_height(68);
            thumb.area.set_hexpand(false);
            thumb.area.set_margin_top(8);
            thumb.area.set_margin_bottom(8);
            thumb.area.set_margin_start(4);
            row.add_prefix(&thumb.area);
            let battery = Battery::new();
            battery.set(d);
            let bx = gtk::Box::builder().spacing(8).valign(gtk::Align::Center).build();
            bx.append(&battery.bar);
            bx.append(&battery.label);
            row.add_suffix(&bx);
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let ui = Rc::downgrade(self);
            let id = d.id.clone();
            row.connect_activated(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.open_device(&id);
                }
            });
            self.list.append(&row);
        }
    }

    fn open_device(self: &Rc<Self>, id: &str) {
        let (dev, multi, daemon) = match self.state.borrow().as_ref() {
            Some(s) => match s.devices.iter().find(|d| d.id == id) {
                Some(d) => (d.clone(), s.devices.len() > 1, s.daemon.clone()),
                None => return,
            },
            None => return,
        };
        let view = DeviceView::new(&self.window, client::socket_path(), &dev, multi);
        // Fixed for this page: it closes when the connection to the daemon ends.
        menu::show_daemon_version(&view.version, daemon.as_deref());
        {
            // Ctrl+S / Ctrl+Z follow this page's unsaved state and the busy lock.
            let (c, a, r) = (Rc::downgrade(&view.ctl), self.apply_action.clone(), self.revert_action.clone());
            view.ctl.chrome_listeners.borrow_mut().push(Box::new(move || {
                let on = c.upgrade().is_some_and(|c| c.can_edit_action());
                a.set_enabled(on);
                r.set_enabled(on);
            }));
        }
        let nav_page = view.nav_page.clone();
        self.nav.push(&nav_page);
        let weak = Rc::downgrade(self);
        nav_page.connect_hidden(move |p| {
            // Back navigation closes the page; stop updating it. A disconnect takes the page out
            // before it pops, so only the user's own Back gets here with the page still registered.
            if let Some(ui) = weak.upgrade() {
                let mut cur = ui.page.borrow_mut();
                if cur.as_ref().is_some_and(|c| &c.view.nav_page == p) {
                    *cur = None;
                    ui.apply_action.set_enabled(false);
                    ui.revert_action.set_enabled(false);
                    ui.auto_open.set(false);
                }
            }
        });
        *self.page.borrow_mut() = Some(OpenDevice { id: id.to_owned(), profiles: dev.profiles.clone(), view });
    }

    fn schedule_shot(self: &Rc<Self>) {
        let Some(shot) = self.shot.as_ref() else { return };
        let (page, view, select, dirty, apply) =
            (shot.page.clone(), shot.view.clone(), shot.select.clone(), shot.dirty, shot.apply);
        let (wizard, poke, slot, guard) = (shot.wizard.clone(), shot.poke, shot.slot, shot.guard);
        let (busy, open) = (shot.busy, shot.open.clone());
        let macro_stem = shot.macro_stem.clone();
        let ui = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
            if let Some(p) = ui.page.borrow().as_ref() {
                if let Some(n) = slot {
                    p.view.ctl.select_slot(n);
                }
                p.view.show(&page);
                if poke {
                    // Debug: change every control of the page once, to catch handler loops (a hang here
                    // makes the screenshot time out).
                    eprintln!("poked {} controls", p.view.ctl.poke_controls());
                }
                if dirty {
                    let pages = p.view.ctl.edit_pages.borrow().clone();
                    for e in pages.iter().filter(|e| e.key == page) {
                        e.mark();
                    }
                }
                if let Some((art, toggles)) = p.view.ctl.buttons_art.borrow().as_ref() {
                    let idx = match view.as_deref() {
                        Some("back") => 1,
                        Some("top") => 2,
                        _ => 0,
                    };
                    toggles[idx].set_active(true);
                    let sel = select.as_deref().and_then(|n| {
                        eightbitdo_proto::profile::Button::ALL.iter().copied().find(|b| format!("{b:?}") == n)
                    });
                    if let Some(b) = sel {
                        art.select(b);
                    }
                }
            }
            if let Some(step) = wizard.as_deref()
                && let Some(p) = ui.page.borrow().as_ref()
            {
                *ui.shot_target.borrow_mut() =
                    Some(crate::calibrate::open_at(&p.view.ctl, Some(step)).upcast::<gtk::Widget>());
            }
            if let Some(stem) = macro_stem.as_deref()
                && let Some(p) = ui.page.borrow().as_ref()
            {
                *ui.shot_target.borrow_mut() =
                    crate::macro_editor::open_demo(&p.view.ctl, stem).map(|w| w.upcast::<gtk::Widget>());
            }
            if apply && let Some(p) = ui.page.borrow().as_ref() {
                p.view.ctl.apply();
            }
            if busy && let Some(p) = ui.page.borrow().as_ref() {
                p.view.ctl.set_busy(true, "Writing to the controller");
            }
            if guard && let Some(p) = ui.page.borrow().as_ref() {
                let c = p.view.ctl.clone();
                c.select_slot((c.slot.get() + 1) % 3);
                *ui.shot_target.borrow_mut() = gtk::Window::list_toplevels()
                    .into_iter()
                    .find_map(|w| w.downcast::<adw::MessageDialog>().ok())
                    .map(|d| d.upcast::<gtk::Widget>());
            }
            match open.as_deref() {
                Some("about") => *ui.shot_target.borrow_mut() = Some(menu::about(ui.window.upcast_ref()).upcast()),
                Some("shortcuts") => {
                    *ui.shot_target.borrow_mut() = Some(menu::shortcuts(ui.window.upcast_ref()).upcast());
                }
                Some(act @ ("quit" | "apply" | "revert")) => {
                    // What the shortcut does: through the app action, with its guards.
                    if let Some(app) = ui.window.application() {
                        app.activate_action(act, None);
                    }
                    *ui.shot_target.borrow_mut() = gtk::Window::list_toplevels()
                        .into_iter()
                        .find_map(|w| w.downcast::<adw::MessageDialog>().ok())
                        .map(|d| d.upcast::<gtk::Widget>());
                }
                Some("menu") => {
                    let btn = find_menu_button(ui.window.upcast_ref());
                    if let Some(b) = btn {
                        b.popup();
                        *ui.shot_target.borrow_mut() = b.popover().map(|p| p.upcast());
                    }
                }
                _ => {}
            }
            let ui2 = ui.clone();
            glib::timeout_add_local_once(
                std::time::Duration::from_millis(if wizard.is_some() { 2600 } else { 900 }),
                move || ui2.take_shot(),
            );
        });
    }

    fn take_shot(&self) {
        let Some(shot) = self.shot.as_ref() else { return };
        let target: gtk::Widget = self.shot_target.borrow().clone().unwrap_or_else(|| self.window.clone().upcast());
        let (w, h) = (target.width(), target.height());
        let paintable = gtk::WidgetPaintable::new(Some(&target));
        let snapshot = gtk::Snapshot::new();
        gtk::gdk::Paintable::snapshot(
            paintable.upcast_ref::<gtk::gdk::Paintable>(),
            &snapshot,
            f64::from(w),
            f64::from(h),
        );
        let ok = snapshot
            .to_node()
            .zip(target.native().and_then(|n| n.renderer()))
            .map(|(node, r)| r.render_texture(&node, None).save_to_png(&shot.out).is_ok())
            .unwrap_or(false);
        eprintln!("screenshot {}: {}", shot.out, if ok { "ok" } else { "failed" });
        if let Some(app) = self.window.application() {
            app.quit();
        }
    }
}

/// The first visible "Main menu" button (debug shots only).
fn find_menu_button(w: &gtk::Widget) -> Option<gtk::MenuButton> {
    if let Some(b) = w.downcast_ref::<gtk::MenuButton>()
        && b.icon_name().as_deref() == Some("open-menu-symbolic")
        && b.is_mapped()
    {
        return Some(b.clone());
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        if let Some(b) = find_menu_button(&ch) {
            return Some(b);
        }
        c = ch.next_sibling();
    }
    None
}

/// Opens the controller page directly when exactly one controller appears (at startup or after the
/// last one was unplugged): a one-row list is a pointless extra click. Never once the user went back
/// to the list themselves, and never when a second controller goes away (the user is choosing).
fn should_auto_open(allowed: bool, before: usize, now: usize) -> bool {
    allowed && before == 0 && now == 1
}

/// The command that starts the daemon, selectable and with a Copy button (the page is for people
/// who have no daemon yet, and the command needs a terminal).
fn start_command() -> gtk::Widget {
    const CMD: &str = "sudo systemctl enable --now 8bitdo4linux.service";
    let label = gtk::Label::builder().label(CMD).selectable(true).css_classes(["monospace"]).build();
    let copy =
        gtk::Button::builder().icon_name("edit-copy-symbolic").tooltip_text("Copy").valign(gtk::Align::Center).build();
    copy.update_property(&[gtk::accessible::Property::Label("Copy the command")]);
    copy.connect_clicked(move |b| b.clipboard().set_text(CMD));
    let row = gtk::Box::builder().spacing(8).halign(gtk::Align::Center).css_classes(["card"]).build();
    label.set_margin_start(12);
    label.set_margin_top(8);
    label.set_margin_bottom(8);
    copy.set_margin_end(6);
    row.append(&label);
    row.append(&copy);
    row.upcast()
}

fn problem_text(p: &Problem) -> (&'static str, String) {
    match p {
        Problem::NotRunning => (
            "Daemon not running",
            "The 8bitdo4linux daemon is not reachable. Start it with the command below; \
             the app keeps retrying and connects as soon as it is up."
                .into(),
        ),
        Problem::AccessDenied => (
            "Access denied",
            "The daemon only talks to users with an active local session. \
             Run the app from your desktop session, or ask the administrator to allow your group."
                .into(),
        ),
        Problem::Incompatible(v) => (
            "Incompatible daemon",
            format!(
                "The daemon speaks protocol version {v}, this app understands up to {}. Update the app.",
                client::SUPPORTED_PROTOCOL
            ),
        ),
        Problem::Other(e) => ("Connection problem", format!("{e}\nThe app keeps retrying.")),
    }
}

#[cfg(test)]
mod tests {
    use super::should_auto_open;

    #[test]
    fn one_controller_opens_directly() {
        // Startup and replugging the only controller: skip the one-row list.
        assert!(should_auto_open(true, 0, 1));
    }

    #[test]
    fn going_back_keeps_the_list() {
        // The user asked for the list; replugging must not push them forward again.
        assert!(!should_auto_open(false, 0, 1));
    }

    #[test]
    fn several_controllers_need_a_choice() {
        assert!(!should_auto_open(true, 0, 2));
        // One of two unplugged while the list shows: the user is choosing, leave it.
        assert!(!should_auto_open(true, 2, 1));
        // A state update with the same single controller is not an appearance.
        assert!(!should_auto_open(true, 1, 1));
    }
}
