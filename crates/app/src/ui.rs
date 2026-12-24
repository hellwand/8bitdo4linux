//! Window, start page (without a controller), device list and the page of the profiles on this computer.

use crate::art::Art;
use crate::client::{self, ClientEvent, Device, Mode, Problem, State};
use crate::device::{Battery, Ctl, DeviceView, Find, Known, Open, Target, display_name, link_text};
use crate::pages::{self, Library};
use crate::{fields, library, menu};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

const APP_NAME: &str = "8BitDo4Linux";

struct Ui {
    window: adw::ApplicationWindow,
    nav: adw::NavigationView,
    /// Over every page.
    toasts: adw::ToastOverlay,
    stack: gtk::Stack,
    /// The start page: what to do, or what is wrong.
    title: gtk::Label,
    text: gtk::Label,
    spinner: gtk::Spinner,
    /// A command that helps.
    command: adw::Bin,
    /// No answer from the daemon yet.
    connecting: std::cell::Cell<bool>,
    list: gtk::ListBox,
    version: gtk::Label,
    page: RefCell<Option<OpenDevice>>,
    /// The opened profile, on top of the controller's page or (without a controller) of the library's.
    editor: RefCell<Option<DeviceView>>,
    open: Open,
    find: Find,
    /// The profiles and macros on this computer, for the time without a controller.
    _library: Rc<Library>,
    library_page: adw::NavigationPage,
    state: RefCell<Option<State>>,
    shot: Option<Shot>,
    shot_scheduled: std::cell::Cell<bool>,
    shot_target: RefCell<Option<gtk::Widget>>,
    apply_action: gio::SimpleAction,
    revert_action: gio::SimpleAction,
    /// Controllers in the last state (0 without a daemon connection).
    last_count: std::cell::Cell<usize>,
    /// The controller that was opened last.
    last_id: RefCell<Option<String>>,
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
/// (`slot`: the profile to edit, 0-based; `file=GTA`: one on this computer; `page=list`: the start page;
/// `page=library`: the profiles and macros on this computer, without a controller;
/// `sidebar=1`: the list of pages in a narrow window; `delay=5000`: ms before the picture)
struct Shot {
    page: String,
    dark: bool,
    view: Option<String>,
    select: Option<String>,
    dirty: bool,
    apply: bool,
    /// Leave the profile after `dirty`, and render the dialog that opens.
    guard: bool,
    /// Show a long operation in the status bar (no request is sent).
    busy: bool,
    poke: bool,
    /// "menu", "more" (the first row's), "about", "shortcuts", or the app action "quit", "apply", "revert": open/run that before the shot.
    open: Option<String>,
    wizard: Option<String>,
    /// Render the macro editor for a macro with this name.
    macro_stem: Option<String>,
    slot: Option<usize>,
    file: Option<String>,
    sidebar: bool,
    delay: u64,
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
        file: get("file"),
        sidebar: get("sidebar").is_some(),
        delay: get("delay").and_then(|s| s.parse().ok()).unwrap_or(900),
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
    strong_banner();
    fields::watch();
    let ui = Rc::new_cyclic(|weak| build(app, weak.clone()));
    install_actions(app, &ui);
    let weak = Rc::downgrade(&ui);
    ui.window.connect_close_request(move |w| {
        match weak.upgrade().and_then(|ui| ui.editor()) {
            Some(c) if c.any_dirty() => {
                let w = w.clone();
                // Discard and a successful Apply clear the edits, so this close goes through.
                c.leave(move |_| w.close());
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    let weak = Rc::downgrade(&ui);
    ui.nav.connect_popped(move |_, page| {
        if let Some(ui) = weak.upgrade() {
            ui.popped(page);
        }
    });
    let rx = client::spawn(client::socket_path());
    glib::spawn_future_local(async move {
        while let Ok(ev) = rx.recv().await {
            ui.handle(ev);
        }
    });
}

/// The banner over the pages is grey, and half transparent without the focus. But with the controller in
/// your hands the window usually has no focus, so it gets the accent colour and stays the same.
fn strong_banner() {
    let Some(display) = gtk::gdk::Display::default() else { return };
    let css = gtk::CssProvider::new();
    css.load_from_string(
        "banner > revealer > widget, banner > revealer > widget:backdrop {\
           background-color: mix(@window_bg_color, @accent_bg_color, 0.35); margin-bottom: 8px; }\n\
         banner > revealer > widget:backdrop > label, banner > revealer > widget:backdrop > button { filter: none; }\n\
         banner > revealer > widget > button { background-color: @accent_bg_color; color: @accent_fg_color; }\n\
         banner > revealer > widget > button:hover { background-image: image(alpha(@accent_fg_color, 0.12)); }",
    );
    gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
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
    for (a, f) in [(&ui.apply_action, (|c: &Rc<Ctl>| c.apply()) as fn(&Rc<Ctl>)), (&ui.revert_action, |c| c.revert())] {
        a.set_enabled(false);
        let weak = Rc::downgrade(ui);
        a.connect_activate(move |_, _| {
            let Some(ui) = weak.upgrade() else { return };
            if let Some(c) = ui.editor()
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

fn build(app: &adw::Application, weak: Weak<Ui>) -> Ui {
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
    let label = |class: &str| {
        let justify = gtk::Justification::Center;
        gtk::Label::builder().wrap(true).justify(justify).css_classes([class]).build()
    };
    let (title, text) = (label("title-1"), label("body"));
    let spinner = gtk::Spinner::builder().visible(false).width_request(20).height_request(20).build();
    let command = adw::Bin::builder().visible(false).margin_top(12).build();
    let to_library = gtk::Button::builder()
        .label("Profiles and macros")
        .halign(gtk::Align::Center)
        .margin_top(24)
        .css_classes(["pill"])
        .build();
    let start = start_page(&title, &text, &spinner, &command, &to_library);
    let stack = gtk::Stack::new();
    stack.add_named(&start, Some("start"));
    stack.add_named(&scroll, Some("devices"));

    let header = adw::HeaderBar::new();
    header.pack_end(&menu::button());
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    let version = menu::version_label();
    toolbar.add_bottom_bar(&version);
    let root = adw::NavigationPage::builder().title(APP_NAME).tag("devices").child(&toolbar).build();
    let nav = adw::NavigationView::new();
    nav.add(&root);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&nav));

    // The shot size has to be set before the first present; later it is ignored.
    let (w, h) = parse_shot().and_then(|s| s.size).unwrap_or((1200, 800));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(APP_NAME)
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

    let w = weak.clone();
    let find: Find = Rc::new(move |id| w.upgrade()?.controller(id));
    let open: Open = Rc::new(move |target, section| {
        if let Some(ui) = weak.upgrade() {
            ui.open_profile(target, section);
        }
    });
    let bin = pages::rows_page();
    let library = Library::new(&bin, &window, &toasts, &open, None);
    let library_page = library_page(&bin, &library);
    let (n, page) = (nav.downgrade(), library_page.clone());
    to_library.connect_clicked(move |_| {
        // Not twice, with a second click while it slides in.
        if let Some(nav) = n.upgrade().filter(|n| n.find_page("library").is_none()) {
            nav.push(&page);
        }
    });

    Ui {
        window,
        nav,
        toasts,
        stack,
        title,
        text,
        spinner,
        command,
        connecting: Default::default(),
        list,
        version,
        page: RefCell::new(None),
        editor: RefCell::new(None),
        open,
        find,
        _library: library,
        library_page,
        state: RefCell::new(None),
        shot: parse_shot(),
        shot_scheduled: Default::default(),
        shot_target: RefCell::new(None),
        apply_action: gio::SimpleAction::new("apply", None),
        revert_action: gio::SimpleAction::new("revert", None),
        last_count: Default::default(),
        last_id: Default::default(),
        auto_open: std::cell::Cell::new(true),
    }
}

/// The controller as a calm picture, what to do, and the way to what works without a controller. The same
/// for every state, so nothing jumps when it changes.
fn start_page(
    title: &gtk::Label,
    text: &gtk::Label,
    spinner: &gtk::Spinner,
    command: &adw::Bin,
    button: &gtk::Button,
) -> adw::BreakpointBin {
    let art = Art::new("", false);
    art.area.set_content_height(320);
    art.area.set_opacity(0.75);
    let heading = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).margin_top(12).build();
    heading.append(spinner);
    heading.append(title);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .valign(gtk::Align::Center)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(24)
        .margin_end(24)
        .build();
    content.append(&art.area);
    content.append(&heading);
    content.append(text);
    content.append(command);
    content.append(button);
    let clamp = adw::Clamp::builder().maximum_size(560).child(&content).build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    let bin = adw::BreakpointBin::builder().width_request(300).height_request(200).child(&scroll).build();
    // The last one that fits counts. In the smallest window the button is still visible.
    use adw::BreakpointConditionLengthType::{MaxHeight, MaxWidth};
    for (kind, limit, height, gap, class) in [
        (MaxHeight, 600.0, 200, 24, "title-1"),
        (MaxWidth, 480.0, 200, 24, "title-2"),
        (MaxHeight, 400.0, 84, 6, "title-2"),
    ] {
        let condition = adw::BreakpointCondition::new_length(kind, limit, adw::LengthUnit::Sp);
        let b = adw::Breakpoint::new(condition);
        b.add_setter(&art.area, "content-height", Some(&height.to_value()));
        b.add_setter(button, "margin-top", Some(&gap.to_value()));
        b.add_setter(title, "css-classes", Some(&[class].to_value()));
        bin.add_breakpoint(b);
    }
    bin
}

/// The profiles and macros on this computer, without a controller.
fn library_page(bin: &adw::BreakpointBin, library: &Library) -> adw::NavigationPage {
    let groups = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).build();
    groups.append(&library.group);
    groups.append(&library.macros.group);
    let clamp = adw::Clamp::builder()
        .maximum_size(640)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .child(&groups)
        .build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    bin.set_child(Some(&scroll));
    let header = adw::HeaderBar::new();
    header.pack_end(&menu::button());
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(bin));
    adw::NavigationPage::builder().title("Profiles and macros").tag("library").child(&toolbar).build()
}

impl Ui {
    fn handle(self: &Rc<Self>, ev: ClientEvent) {
        self.connecting.set(ev == ClientEvent::Connecting);
        match ev {
            ClientEvent::Connecting => {
                self.set_state(None);
                // Usually the daemon answers at once: no spinner that only flashes.
                let ui = Rc::downgrade(self);
                glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
                    if let Some(ui) = ui.upgrade().filter(|ui| ui.connecting.get()) {
                        ui.show_start("Connecting", "Waiting for the 8bitdo4linux daemon.");
                        ui.spinner.set_visible(true);
                        ui.spinner.start();
                    }
                });
            }
            ClientEvent::Problem(p) => {
                self.set_state(None);
                let (title, text) = problem_text(&p);
                self.show_start(title, &text);
                if p == Problem::NotRunning {
                    self.command.set_child(Some(&start_command()));
                    self.command.set_visible(true);
                }
            }
            ClientEvent::State(st) => self.set_state(Some(st)),
        }
    }

    /// The text of the start page.
    fn show_start(&self, title: &str, text: &str) {
        self.title.set_label(title);
        self.text.set_label(text);
        self.spinner.stop();
        self.spinner.set_visible(false);
        self.command.set_visible(false);
    }

    /// `None`: no daemon connection, the device list and any open device page go away.
    fn set_state(self: &Rc<Self>, st: Option<State>) {
        *self.state.borrow_mut() = st.clone();
        let devices = st.as_ref().map(|s| s.devices.as_slice()).unwrap_or(&[]);
        self.rebuild_list(devices);
        menu::show_daemon_version(&self.version, st.as_ref().and_then(|s| s.daemon.as_deref()));
        let root = self.nav.find_page("devices").expect("root page");
        if devices.is_empty() {
            if st.is_some() {
                // A dongle without a controller that is on looks the same as nothing.
                self.show_start("Switch on your controller", "Use its 2.4 GHz dongle or a USB cable.");
            }
            root.set_title(APP_NAME);
            self.stack.set_visible_child_name("start");
        } else {
            root.set_title("Controllers");
            self.stack.set_visible_child_name("devices");
        }
        let before = self.last_count.replace(devices.len());
        let open = self.page.borrow().as_ref().map(|p| p.id.clone());
        match open.map(|id| devices.iter().find(|d| d.id == id)) {
            // Switched off and on in another mode, faster than the daemon tells: other pages.
            Some(Some(d)) if self.other_mode(d) => {
                self.device_gone(true);
                self.open_device(&d.id);
            }
            Some(Some(d)) => self.update_device(d, devices.len() > 1),
            Some(None) => self.device_gone(st.is_some()),
            None => {}
        }
        // The library's page is only for the time without a controller: the controller's page has the same.
        let library = self.nav.find_page("library").is_some();
        if library != devices.is_empty() && (library || self.editor().is_some()) {
            self.show_pages();
        }
        // A profile that stayed open without a controller gets the one that comes: its page goes
        // below the profile.
        let ids: Vec<_> = devices.iter().map(|d| d.id.as_str()).collect();
        let id = coming_back(&ids, self.last_id.borrow().as_deref()).map(str::to_owned);
        if self.page.borrow().is_none()
            && self.shot.is_none()
            && let Some(id) = id
            && (self.editor().is_some() || should_auto_open(self.auto_open.get(), before, devices.len()))
        {
            self.open_device(&id);
        }
        if let Some(shot) = &self.shot
            && !self.shot_scheduled.get()
            && (!devices.is_empty() || matches!(&*shot.page, "list" | "library") || st.is_some() && shot.file.is_some())
        {
            self.shot_scheduled.set(true);
            if let Some(d) = devices.first().filter(|_| shot.page != "list") {
                self.open_device(&d.id.clone());
            }
            self.schedule_shot();
        }
    }

    /// Is the open page of the controller for a mode that it is not in any more?
    fn other_mode(&self, d: &Device) -> bool {
        self.page.borrow().as_ref().is_some_and(|p| p.view.ctl.dinput.get() != (d.mode == Mode::Dinput))
    }

    /// The opened profile.
    fn editor(&self) -> Option<Rc<Ctl>> {
        self.editor.borrow().as_ref().map(|v| v.ctl.clone())
    }

    /// The page of a connected controller for a window that was opened from an earlier one. That window
    /// covers this one, so nobody else can open the page.
    fn controller(self: &Rc<Self>, id: &str) -> Option<Rc<Ctl>> {
        let is_open = |ui: &Ui| ui.page.borrow().as_ref().is_some_and(|p| p.id == id);
        if !is_open(self) {
            if self.editor().is_some_and(|c| matches!(c.target, Target::Slot(_))) {
                return None; // of another controller
            }
            if !self.state.borrow().as_ref().is_some_and(|s| s.devices.iter().any(|d| d.id == id)) {
                return None;
            }
            let other = self.page.borrow_mut().take();
            if let Some(p) = other {
                p.view.ctl.close();
            }
            self.open_device(id);
            self.show_pages();
        }
        let editor = self.editor().filter(|c| matches!(c.target, Target::Slot(_)));
        editor.or_else(|| self.page.borrow().as_ref().map(|p| p.view.ctl.clone()))
    }

    /// New state of the open controller.
    fn update_device(&self, d: &Device, multi: bool) {
        if let Some(v) = self.editor.borrow().as_ref() {
            v.update(Some(d), multi);
        }
        let ctl = {
            let mut page = self.page.borrow_mut();
            let Some(p) = page.as_mut() else { return };
            p.view.update(Some(d), multi);
            if p.profiles == d.profiles {
                return;
            }
            p.profiles = d.profiles.clone();
            p.view.ctl.clone()
        };
        // The page that shows what is on the controller; a profile on this computer does not.
        let editor = self.editor().filter(|c| matches!(c.target, Target::Slot(_)));
        editor.unwrap_or(ctl).profiles_changed(d.profiles.as_ref());
    }

    /// The controller of the open page (or the daemon) is gone. Its page and a profile on it close;
    /// a profile on this computer stays open with its unsaved edits.
    fn device_gone(&self, daemon: bool) {
        let Some(p) = self.page.borrow_mut().take() else { return };
        // Without the daemon it is not lost: the daemon saves when it ends.
        let forgotten = p.view.ctl.known.forgets() && daemon;
        p.view.ctl.known.forget();
        p.view.ctl.close();
        let toast = |text| self.toasts.add_toast(adw::Toast::builder().title(text).timeout(0).build());
        let (mut unwritten, mut in_doubt) = (false, false);
        let editor = self.editor.borrow_mut().take();
        if let Some(v) = editor {
            if matches!(v.ctl.target, Target::File(_)) {
                v.update(None, false);
                *self.editor.borrow_mut() = Some(v);
            } else {
                (unwritten, in_doubt) = (v.has_unsaved(), v.ctl.in_doubt());
                self.close_editor(v);
            }
        }
        // A question about this controller must not be answered for the next one. What was reported stays: it
        // may be about what the controller holds now, because it went away.
        for d in gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<adw::MessageDialog>().ok()) {
            if d.transient_for().as_ref() == Some(self.window.upcast_ref()) && pages::is_question(&d) {
                d.close();
            }
        }
        // Nothing can be written any more; at least say so.
        if unwritten && !in_doubt {
            toast("Controller disconnected. Unsaved changes were not written.");
        } else if in_doubt || forgotten {
            toast(crate::device::FORGOTTEN);
        }
        self.show_pages();
    }

    fn close_editor(&self, v: DeviceView) {
        v.ctl.close();
        self.apply_action.set_enabled(false);
        self.revert_action.set_enabled(false);
    }

    /// Opens a profile over the page it was chosen on; instead of the profile that is open, if any.
    fn open_profile(self: &Rc<Self>, target: Target, section: Option<&'static str>) {
        let old = self.editor.borrow_mut().take();
        let view = {
            let page = self.page.borrow();
            let state = self.state.borrow();
            let dev = page.as_ref().and_then(|p| state.as_ref()?.devices.iter().find(|d| d.id == p.id));
            let known = page.as_ref().map(|p| p.view.ctl.known.clone()).unwrap_or_default();
            let view = DeviceView::new(
                &self.window,
                client::socket_path(),
                dev,
                self.last_count.get() > 1,
                target,
                known,
                self.open.clone(),
            );
            menu::show_daemon_version(&view.version, state.as_ref().and_then(|s| s.daemon.as_deref()));
            *view.ctl.find.borrow_mut() = Some(self.find.clone());
            view
        };
        // Ctrl+S / Ctrl+Z follow this page's unsaved state and the busy lock.
        let (c, a, r) = (Rc::downgrade(&view.ctl), self.apply_action.clone(), self.revert_action.clone());
        view.ctl.chrome_listeners.borrow_mut().push(Box::new(move || {
            let on = c.upgrade().is_some_and(|c| c.can_edit_action());
            a.set_enabled(on);
            r.set_enabled(on);
        }));
        if let Some(s) = section {
            view.show(s);
        }
        let (ctl, nav_page) = (view.ctl.clone(), view.nav_page.clone());
        *self.editor.borrow_mut() = Some(view);
        match old {
            Some(old) => {
                self.close_editor(old);
                self.show_pages();
            }
            None => self.nav.push(&nav_page),
        }
        self.link_editor();
        ctl.start();
    }

    /// The controller's page (without a controller the library's) and the profile over it, from the start
    /// page on.
    fn show_pages(&self) {
        let mut pages = vec![self.nav.find_page("devices").expect("root page")];
        pages.extend(self.page.borrow().as_ref().map(|p| p.view.nav_page.clone()));
        if self.last_count.get() == 0 && self.editor().is_some() {
            pages.push(self.library_page.clone());
        }
        pages.extend(self.editor.borrow().as_ref().map(|v| v.nav_page.clone()));
        self.nav.replace(&pages);
    }

    /// A profile on this computer does not read the controller; it follows the page below it.
    fn link_editor(&self) {
        let (Some(p), Some(e)) = (self.page.borrow().as_ref().map(|p| p.view.ctl.clone()), self.editor()) else {
            return;
        };
        if matches!(e.target, Target::File(_)) {
            let e = Rc::downgrade(&e);
            p.listeners.borrow_mut().push(Box::new(move |_| {
                if let Some(e) = e.upgrade() {
                    e.known_changed();
                }
            }));
        }
    }

    fn rebuild_list(self: &Rc<Self>, devices: &[Device]) {
        self.list.remove_all();
        for d in devices {
            let row = adw::ActionRow::builder()
                .title(display_name(d))
                .subtitle(match d.firmware.as_deref() {
                    None if d.mode == Mode::Dinput => link_text(d),
                    f => format!("{} \u{b7} Firmware {}", link_text(d), f.unwrap_or("unknown")),
                })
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
        // A profile that is open already gets to know the controller with its page.
        let known = self.editor().map_or_else(|| Rc::new(Known::default()), |e| e.known.clone());
        let path = client::socket_path();
        let view = DeviceView::new(&self.window, path, Some(&dev), multi, Target::Controller, known, self.open.clone());
        // Fixed for this page: it closes when the connection to the daemon ends.
        menu::show_daemon_version(&view.version, daemon.as_deref());
        *view.ctl.find.borrow_mut() = Some(self.find.clone());
        let (ctl, nav_page) = (view.ctl.clone(), view.nav_page.clone());
        *self.last_id.borrow_mut() = Some(id.to_owned());
        *self.page.borrow_mut() = Some(OpenDevice { id: id.to_owned(), profiles: dev.profiles.clone(), view });
        if let Some(e) = self.editor.borrow().as_ref() {
            e.update(Some(&dev), multi);
        }
        if self.editor().is_some() {
            self.show_pages();
            self.link_editor();
        } else {
            self.nav.push(&nav_page);
        }
        ctl.start();
    }

    /// The user went back. Pages that close by themselves are replaced, which does not get here.
    fn popped(&self, page: &adw::NavigationPage) {
        let is = |v: &DeviceView| v.nav_page == *page;
        if self.editor.borrow().as_ref().is_some_and(is) {
            let editor = self.editor.borrow_mut().take();
            if let Some(v) = editor {
                self.close_editor(v);
            }
            // The profile's page took the events meanwhile.
            let below = self.page.borrow().as_ref().map(|p| (p.view.ctl.clone(), p.profiles.clone()));
            if let Some((c, summary)) = below {
                c.known.read_again();
                c.known_changed();
                c.profiles_changed(summary.as_ref());
            }
        } else if self.page.borrow().as_ref().is_some_and(|p| is(&p.view)) {
            let closed = self.page.borrow_mut().take();
            if let Some(p) = closed {
                p.view.ctl.close();
            }
            self.auto_open.set(false);
        }
    }

    fn schedule_shot(self: &Rc<Self>) {
        let Some(shot) = self.shot.as_ref() else { return };
        let (page, view, select, dirty, apply) =
            (shot.page.clone(), shot.view.clone(), shot.select.clone(), shot.dirty, shot.apply);
        let (wizard, poke, slot, guard) = (shot.wizard.clone(), shot.poke, shot.slot, shot.guard);
        let (busy, open) = (shot.busy, shot.open.clone());
        let (file, sidebar, delay) = (shot.file.clone(), shot.sidebar, shot.delay);
        let macro_stem = shot.macro_stem.clone();
        let ui = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
            let device = ui.page.borrow().as_ref().map(|p| p.view.ctl.clone());
            if page == "library" {
                ui.nav.push(&ui.library_page);
            }
            if let Some(name) = file {
                let entry = library::list(&library::dir()).0.into_iter().find(|e| e.name() == name);
                ui.open_profile(Target::File(Box::new(entry.expect("no such profile"))), None);
            } else if let Some(c) = &device
                && (slot.is_some() || crate::device::PROFILE_SECTIONS.iter().any(|s| s.key == page))
            {
                ui.open_profile(Target::Slot(slot.or(c.known.active()).unwrap_or(0)), None);
            }
            match (ui.editor.borrow().as_ref(), ui.page.borrow().as_ref()) {
                _ if sidebar => {}
                (Some(v), _) => v.show(&page),
                (None, Some(p)) => p.view.show(&page),
                _ => {}
            }
            let editor = ui.editor();
            if let Some(c) = editor.as_ref().or(device.as_ref()) {
                if poke {
                    // Debug: change every control of the page once, to catch handler loops (a hang here
                    // makes the screenshot time out).
                    eprintln!("poked {} controls", c.poke_controls());
                }
                if dirty {
                    let pages = c.edit_pages.borrow().clone();
                    for e in pages.iter().filter(|e| e.key == page) {
                        e.mark();
                    }
                }
                if let Some((art, toggles)) = c.buttons_art.borrow().as_ref() {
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
                && let Some(c) = &device
            {
                *ui.shot_target.borrow_mut() = Some(crate::calibrate::open_at(c, Some(step)).upcast::<gtk::Widget>());
            }
            if let Some(stem) = macro_stem.as_deref()
                && let Some(c) = &editor
            {
                *ui.shot_target.borrow_mut() =
                    crate::macro_editor::open_demo(c, stem).map(|w| w.upcast::<gtk::Widget>());
            }
            if let Some(c) = &editor {
                if apply {
                    c.apply();
                }
                if busy {
                    c.set_busy(true, "Resetting the controller");
                }
                if guard {
                    c.leave(|_| {});
                    *ui.shot_target.borrow_mut() = gtk::Window::list_toplevels()
                        .into_iter()
                        .find_map(|w| w.downcast::<adw::MessageDialog>().ok())
                        .map(|d| d.upcast::<gtk::Widget>());
                }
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
                Some(which @ ("menu" | "more")) => {
                    let icon = if which == "menu" { "open-menu-symbolic" } else { "view-more-symbolic" };
                    let btn = find_menu_button(ui.window.upcast_ref(), icon);
                    if let Some(b) = btn {
                        b.popup();
                        *ui.shot_target.borrow_mut() = b.popover().map(|p| p.upcast());
                    }
                }
                _ => {}
            }
            let ui2 = ui.clone();
            glib::timeout_add_local_once(
                std::time::Duration::from_millis(if wizard.is_some() { 2600 } else { delay }),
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

/// The first visible menu button with this icon (debug shots only).
fn find_menu_button(w: &gtk::Widget, icon: &str) -> Option<gtk::MenuButton> {
    if let Some(b) = w.downcast_ref::<gtk::MenuButton>()
        && b.icon_name().as_deref() == Some(icon)
        && b.is_mapped()
    {
        return Some(b.clone());
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        if let Some(b) = find_menu_button(&ch, icon) {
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

/// The controller for a profile that is open without one: the one it was opened with (after a restart
/// of the daemon several may come at once), or else the only one.
fn coming_back<'a>(ids: &[&'a str], last: Option<&str>) -> Option<&'a str> {
    match ids {
        [id] => Some(id),
        _ => ids.iter().find(|id| Some(**id) == last).copied(),
    }
}

/// The command that starts the daemon, selectable and with a Copy button (the page is for people
/// who have no daemon yet, and the command needs a terminal).
fn start_command() -> gtk::Widget {
    const CMD: &str = "sudo systemctl enable --now 8bitdo4linux.service";
    let label = gtk::Label::builder().label(CMD).selectable(true).wrap(true).css_classes(["monospace"]).build();
    // A narrow window does not break the line inside "--now".
    let mut whole = gtk::pango::AttrInt::new_allow_breaks(false);
    let at = CMD.find("--now").expect("in the command") as u32;
    whole.set_start_index(at);
    whole.set_end_index(at + 5);
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(whole);
    label.set_attributes(Some(&attrs));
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
    use super::{coming_back, should_auto_open};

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

    #[test]
    fn an_open_profile_gets_its_own_controller_back() {
        // "Put on controller" writes to it: with several, never to one the user did not open.
        assert_eq!(coming_back(&["a", "b"], Some("b")), Some("b"));
        assert_eq!(coming_back(&["a", "b"], None), None);
        assert_eq!(coming_back(&["a", "b"], Some("c")), None);
        assert_eq!(coming_back(&["a"], Some("c")), Some("a"), "the only one is no choice");
    }
}
