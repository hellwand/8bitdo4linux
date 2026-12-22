//! Window, device list, empty states and the device page scaffold.

use crate::client::{self, ClientEvent, Connection, Device, Problem, State};
use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;

/// Sections of a device page. Only the overview shows real data so far.
const SECTIONS: &[(&str, &str, &str)] = &[
    ("profiles", "Profiles", "Slots 1 to 3 with names, load and delete will appear here."),
    ("buttons", "Buttons", "Button remapping will appear here."),
    ("sticks", "Sticks & Triggers", "Dead zones and range limits will appear here."),
    ("vibration", "Vibration", "Rumble strength per motor will appear here."),
    ("lighting", "Lighting", "LED effects and colours will appear here."),
    ("motion", "Motion", "Gyro mapping will appear here."),
    ("macros", "Macros", "Macro recording and binding will appear here."),
    ("firmware", "Firmware", "Firmware checks and updates will appear here."),
];

struct Ui {
    nav: adw::NavigationView,
    stack: gtk::Stack,
    status: adw::StatusPage,
    list: gtk::ListBox,
    page: RefCell<Option<DevicePage>>,
    state: RefCell<Option<State>>,
}

struct DevicePage {
    id: String,
    nav_page: adw::NavigationPage,
    info: Info,
}

/// Widgets of the overview that change with every state event.
struct Info {
    model: adw::ActionRow,
    connection: adw::ActionRow,
    firmware: adw::ActionRow,
    id: adw::ActionRow,
    battery: Battery,
}

struct Battery {
    bar: gtk::LevelBar,
    label: gtk::Label,
}

pub fn activate(app: &adw::Application) {
    if let Some(w) = app.active_window() {
        w.present();
        return;
    }
    let ui = Rc::new(build(app));
    let rx = client::spawn(client::socket_path());
    glib::spawn_future_local(async move {
        while let Ok(ev) = rx.recv().await {
            ui.handle(ev);
        }
    });
}

fn build(app: &adw::Application) -> Ui {
    let status = adw::StatusPage::new();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let clamp = adw::Clamp::builder()
        .maximum_size(640)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .child(&list)
        .build();
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    let stack = gtk::Stack::new();
    stack.add_named(&status, Some("status"));
    stack.add_named(&scroll, Some("devices"));

    let header = adw::HeaderBar::new();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    let root = adw::NavigationPage::builder().title("Controllers").tag("devices").child(&toolbar).build();
    let nav = adw::NavigationView::new();
    nav.add(&root);

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("8BitDo4Linux")
        .default_width(900)
        .default_height(640)
        .width_request(360)
        .height_request(360)
        .content(&nav)
        .build();
    window.present();

    let ui = Ui { nav, stack, status, list, page: RefCell::new(None), state: RefCell::new(None) };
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
        self.status.set_title(title);
        self.status.set_description(Some(text));
        if busy {
            let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build();
            self.status.set_child(Some(&spinner));
            self.status.set_icon_name(None);
        } else {
            self.status.set_child(gtk::Widget::NONE);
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
        let open = self.page.borrow().as_ref().map(|p| p.id.clone());
        if let Some(id) = open {
            match devices.iter().find(|d| d.id == id) {
                Some(d) => {
                    if let Some(p) = self.page.borrow().as_ref() {
                        p.info.update(d);
                        p.nav_page.set_title(&display_name(d));
                    }
                }
                None => {
                    if let Some(p) = self.page.borrow_mut().take() {
                        self.nav.pop_to_page(&self.nav.find_page("devices").expect("root page"));
                        drop(p);
                    }
                }
            }
        }
    }

    fn rebuild_list(self: &Rc<Self>, devices: &[Device]) {
        self.list.remove_all();
        for d in devices {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&display_name(d)))
                .subtitle(glib::markup_escape_text(&summary(d)))
                .activatable(true)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("input-gaming-symbolic"));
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
        let dev = match self.state.borrow().as_ref().and_then(|s| s.devices.iter().find(|d| d.id == id).cloned()) {
            Some(d) => d,
            None => return,
        };
        let (nav_page, info) = device_page(&dev);
        info.update(&dev);
        self.nav.push(&nav_page);
        let weak = Rc::downgrade(self);
        nav_page.connect_hidden(move |p| {
            // Back navigation closes the page; stop updating it.
            if let Some(ui) = weak.upgrade() {
                let mut cur = ui.page.borrow_mut();
                if cur.as_ref().is_some_and(|c| &c.nav_page == p) {
                    *cur = None;
                }
            }
        });
        *self.page.borrow_mut() = Some(DevicePage { id: id.to_owned(), nav_page, info });
    }
}

fn problem_text(p: &Problem) -> (&'static str, String) {
    match p {
        Problem::NotRunning => (
            "Daemon not running",
            "The 8bitdo4linux daemon is not reachable. Start it with\n\
             sudo systemctl enable --now 8bitdo4linux.service\n\
             The app keeps retrying and connects as soon as it is up."
                .into(),
        ),
        Problem::AccessDenied => (
            "Access denied",
            "The daemon only talks to users with an active local session on a seat. \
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

fn display_name(d: &Device) -> String {
    match (d.name.is_empty(), d.model.is_empty()) {
        (false, _) => d.name.clone(),
        (true, false) => d.model.clone(),
        _ => d.id.clone(),
    }
}

fn connection_text(c: &Connection) -> &'static str {
    match c {
        Connection::Dongle => "2.4 GHz dongle",
        Connection::Cable => "USB cable",
        Connection::Unknown => "Unknown",
    }
}

fn summary(d: &Device) -> String {
    let fw = d.firmware.as_deref().map(|f| format!("Firmware {f}")).unwrap_or_else(|| "Firmware unknown".into());
    format!("{} \u{b7} {fw}", connection_text(&d.connection))
}

impl Battery {
    fn new() -> Self {
        let bar = gtk::LevelBar::builder()
            .min_value(0.0)
            .max_value(100.0)
            .width_request(80)
            .valign(gtk::Align::Center)
            .build();
        bar.add_offset_value(gtk::LEVEL_BAR_OFFSET_LOW, 20.0);
        bar.add_offset_value(gtk::LEVEL_BAR_OFFSET_HIGH, 100.0);
        bar.update_property(&[gtk::accessible::Property::Label("Battery level")]);
        let label = gtk::Label::builder().width_chars(9).xalign(1.0).css_classes(["numeric"]).build();
        Battery { bar, label }
    }

    fn set(&self, d: &Device) {
        match d.battery_percent {
            Some(p) => {
                self.bar.set_value(f64::from(p.min(100)));
                self.bar.set_sensitive(true);
                let charging = if d.charging == Some(true) { " \u{26a1}" } else { "" };
                self.label.set_text(&format!("{p} %{charging}"));
            }
            None => {
                self.bar.set_value(0.0);
                self.bar.set_sensitive(false);
                self.label.set_text("Unknown");
            }
        }
    }
}

impl Info {
    fn update(&self, d: &Device) {
        self.model.set_subtitle(&glib::markup_escape_text(&display_name(d)));
        self.connection.set_subtitle(connection_text(&d.connection));
        self.firmware.set_subtitle(&glib::markup_escape_text(d.firmware.as_deref().unwrap_or("Unknown")));
        self.id.set_subtitle(&glib::markup_escape_text(&d.id));
        self.battery.set(d);
    }
}

fn info_row(title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle_selectable(true).build();
    row.add_css_class("property");
    row
}

fn overview(group_rows: &Info) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    group.add(&group_rows.model);
    group.add(&group_rows.connection);
    let bat = adw::ActionRow::builder().title("Battery").build();
    let bx = gtk::Box::builder().spacing(8).valign(gtk::Align::Center).build();
    bx.append(&group_rows.battery.bar);
    bx.append(&group_rows.battery.label);
    bat.add_suffix(&bx);
    group.add(&bat);
    group.add(&group_rows.firmware);
    group.add(&group_rows.id);
    page.add(&group);
    page
}

fn placeholder(title: &str, text: &str) -> adw::StatusPage {
    adw::StatusPage::builder()
        .icon_name("preferences-system-symbolic")
        .title(format!("{title}: coming soon"))
        .description(text)
        .build()
}

fn device_page(dev: &Device) -> (adw::NavigationPage, Info) {
    let info = Info {
        model: info_row("Model"),
        connection: info_row("Connection"),
        firmware: info_row("Firmware"),
        id: info_row("Serial"),
        battery: Battery::new(),
    };

    let content_stack = gtk::Stack::new();
    content_stack.add_named(&overview(&info), Some("overview"));
    for (key, title, text) in SECTIONS {
        content_stack.add_named(&placeholder(title, text), Some(key));
    }
    let content_header = adw::HeaderBar::new();
    let content_tb = adw::ToolbarView::new();
    content_tb.add_top_bar(&content_header);
    content_tb.set_content(Some(&content_stack));
    let content_page = adw::NavigationPage::builder().title("Overview").tag("content").child(&content_tb).build();

    let side_list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let mut entries = vec![("overview", "Overview")];
    entries.extend(SECTIONS.iter().map(|(k, t, _)| (*k, *t)));
    for (key, title) in &entries {
        let row = adw::ActionRow::builder().title(*title).build();
        row.set_widget_name(key);
        side_list.append(&row);
    }
    let split = adw::NavigationSplitView::new();
    {
        let stack = content_stack.clone();
        let page = content_page.clone();
        let split = split.clone();
        side_list.connect_row_selected(move |_, row| {
            if let Some(row) = row {
                let key = row.widget_name();
                stack.set_visible_child_name(&key);
                if let Some(r) = row.downcast_ref::<adw::ActionRow>() {
                    page.set_title(&r.title());
                }
                split.set_show_content(true);
            }
        });
    }
    // Select the overview without forcing the content page on narrow windows.
    if let Some(first) = side_list.row_at_index(0) {
        side_list.select_row(Some(&first));
    }
    split.set_show_content(false);

    let side_header = adw::HeaderBar::new();
    let side_tb = adw::ToolbarView::new();
    side_tb.add_top_bar(&side_header);
    side_tb.set_content(Some(&gtk::ScrolledWindow::builder().child(&side_list).build()));
    let side_page = adw::NavigationPage::builder().title(display_name(dev)).tag("sidebar").child(&side_tb).build();
    split.set_sidebar(Some(&side_page));
    split.set_content(Some(&content_page));
    split.set_min_sidebar_width(220.0);

    // Collapse into a navigation stack on narrow windows (GNOME HIG adaptive layout).
    let wrapper = adw::NavigationPage::builder().title(display_name(dev)).tag("device").child(&split).build();
    if let Some(win) = wrapper.root().and_downcast::<adw::ApplicationWindow>() {
        add_breakpoint(&win, &split);
    } else {
        let split = split.clone();
        wrapper.connect_realize(move |w| {
            if let Some(win) = w.root().and_downcast::<adw::ApplicationWindow>() {
                add_breakpoint(&win, &split);
            }
        });
    }
    (wrapper, info)
}

fn add_breakpoint(win: &adw::ApplicationWindow, split: &adw::NavigationSplitView) {
    let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        640.0,
        adw::LengthUnit::Sp,
    ));
    bp.add_setter(split, "collapsed", Some(&true.to_value()));
    win.add_breakpoint(bp);
}
