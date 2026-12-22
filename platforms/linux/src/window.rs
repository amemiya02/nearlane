//! The main window: devices at the side, everything about sending and receiving next to them.

use std::rc::Rc;

use adw::prelude::*;
use gtk::accessible::Property;
use gtk::{gio, glib};
use nearlane_core::{ApiError, ErrorCode, Snapshot};
use nearlane_ipc::Words;

use crate::activity::Activity;
use crate::app::App;
use crate::approvals::Approvals;
use crate::composer::Composer;
use crate::devices::Devices;
use crate::widgets::{accept_files, brand_mark, column, icon_button, line, row, text_button};

pub struct MainWindow {
    pub window: adw::ApplicationWindow,
    pub composer: Rc<Composer>,
    pub toasts: adw::ToastOverlay,
    split: adw::NavigationSplitView,
    scroller: gtk::ScrolledWindow,
    /// Hidden until the engine has answered.
    page: gtk::Box,
    devices: Rc<Devices>,
    problem: adw::Banner,
    approvals: Approvals,
    welcome: adw::StatusPage,
    activity: Activity,
    this_device: gtk::Button,
    name: gtk::Label,
    visibility: gtk::Label,
    drop_hint: gtk::Label,
}

impl MainWindow {
    pub fn new(app: &Rc<App>, send: gio::SimpleAction) -> Self {
        let words = app.words;
        let devices = Devices::new(app);
        let (name, visibility) = (line("", &[]), line("", &["caption", "dim-label"]));
        let this_device = this_device_button(words, &name, &visibility);
        let sidebar = adw::ToolbarView::new();
        sidebar.add_top_bar(&sidebar_header(words));
        sidebar.set_content(Some(&scroller(&devices.root)));
        sidebar.add_bottom_bar(&this_device);

        let composer = Composer::new(words, send);
        let (approvals, activity) = (Approvals::new(words), Activity::new(words));
        let pair = text_button(words.pair_title(), "app.pair-new", None, &["pill", "suggested-action"]);
        pair.set_halign(gtk::Align::Center);
        let welcome = adw::StatusPage::builder().icon_name("phone-symbolic").title(words.devices_mine_none());
        let welcome = welcome.child(&pair).visible(false).build();
        let page = column(&["group", "page"], &[&approvals.root, &composer.root, &welcome, &activity.root]);
        page.set_visible(false);
        let clamp = adw::Clamp::builder().maximum_size(720).child(&page).build();

        let drop_hint = line("", &["title-2", "drop-hint"]);
        drop_hint.set_xalign(0.5);
        drop_hint.set_can_target(false);
        drop_hint.set_visible(false);
        let scroller = scroller(&clamp);
        let droppable = gtk::Overlay::builder().child(&scroller).build();
        droppable.add_overlay(&drop_hint);
        let add = glib::clone!(
            #[weak]
            app,
            move |files| app.add_files(files)
        );
        accept_files(&droppable, add).connect_current_drop_notify(glib::clone!(
            #[weak]
            drop_hint,
            move |target| drop_hint.set_visible(target.current_drop().is_some())
        ));
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&droppable));
        let problem = adw::Banner::builder().action_name("app.restart").use_markup(false).build();
        let content = adw::ToolbarView::builder().content(&toasts).build();
        content.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
        content.add_top_bar(&problem);

        let split = adw::NavigationSplitView::builder()
            .sidebar(&adw::NavigationPage::new(&sidebar, words.app_name()))
            .content(&adw::NavigationPage::new(&content, words.activity()))
            .show_content(true)
            .max_sidebar_width(300.0)
            .build();
        let window = adw::ApplicationWindow::builder()
            .application(&app.gtk)
            .title(words.app_name())
            .content(&split)
            .default_width(860)
            .default_height(620)
            .width_request(360)
            .height_request(300)
            // The app stays to ask and tell about what comes in.
            .hide_on_close(true)
            .build();
        let condition = adw::BreakpointCondition::parse("max-width: 620sp").expect("a valid condition");
        let narrow = adw::Breakpoint::new(condition);
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(narrow);
        // Elsewhere than in a text field, which handles this itself.
        let paste = gtk::ShortcutController::new();
        let trigger = gtk::ShortcutTrigger::parse_string("<Control>v");
        paste.add_shortcut(gtk::Shortcut::new(trigger, Some(gtk::NamedAction::new("app.paste"))));
        split.add_controller(paste);

        Self {
            window,
            composer,
            toasts,
            split,
            scroller,
            page,
            devices,
            problem,
            approvals,
            welcome,
            activity,
            this_device,
            name,
            visibility,
            drop_hint,
        }
    }

    pub fn show_content(&self) {
        self.split.set_show_content(true);
    }

    pub fn show_questions(&self) {
        self.show_content();
        self.scroller.vadjustment().set_value(0.0);
    }

    pub fn update(
        &self,
        app: &Rc<App>,
        snapshot: Option<&Snapshot>,
        failure: Option<&ApiError>,
        recipient: Option<&str>,
    ) {
        let words = app.words;
        self.show_problem(words, failure, snapshot);
        let Some(snapshot) = snapshot else { return };
        let this_device = &snapshot.this_device;
        let is_searching =
            failure.is_none() && !this_device.addresses.is_empty() && this_device.discovery_error.is_none();
        self.devices.update(app, snapshot, recipient, is_searching);
        self.approvals.update(&snapshot.approvals);
        let device = snapshot.devices.iter().find(|device| Some(device.id.as_str()) == recipient);
        self.composer.update(device);
        let has_use_for_draft = !snapshot.devices.is_empty() || !self.composer.is_empty();
        self.composer.root.set_visible(has_use_for_draft);
        self.welcome.set_visible(!has_use_for_draft);
        self.welcome.set_description(is_searching.then(|| words.devices_nearby_hint()));
        self.activity.update(snapshot);
        self.name.set_label(&this_device.name);
        self.visibility.set_label(words.visibility(this_device.visibility));
        self.this_device.set_visible(true);
        let hint = device.map_or(words.compose_drop().to_owned(), |device| words.compose_to(&device.name));
        self.drop_hint.set_label(&hint);
        if !self.page.is_visible() {
            self.page.set_visible(true);
            self.composer.focus();
        }
    }

    /// Say what keeps devices apart, and offer what helps.
    fn show_problem(&self, words: Words, failure: Option<&ApiError>, snapshot: Option<&Snapshot>) {
        let text = match failure {
            // The reason is for whoever can help. It has no translation.
            Some(error) if error.code == ErrorCode::NotRunning => {
                Some(format!("{}\n{}", words.problem_engine(), error.detail))
            }
            Some(error) => Some(words.error(error.code).to_owned()),
            None => snapshot.and_then(|snapshot| problem(words, snapshot)).map(str::to_owned),
        };
        if let Some(text) = &text {
            self.problem.set_title(text);
            self.problem.set_button_label(failure.map(|_| words.problem_engine_restart()));
        }
        self.problem.set_revealed(text.is_some());
    }
}

fn problem(words: Words, snapshot: &Snapshot) -> Option<&'static str> {
    let device = &snapshot.this_device;
    if device.addresses.is_empty() {
        return Some(words.problem_network());
    }
    if let Some(error) = &device.discovery_error {
        return Some(words.error(error.code));
    }
    // A VPN does no harm as long as devices are found.
    let is_alone = snapshot.devices.iter().all(|device| !device.online);
    (device.vpn_active && is_alone).then(|| words.problem_vpn())
}

fn scroller(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(child).build()
}

fn sidebar_header(words: Words) -> adw::HeaderBar {
    let menu = gio::Menu::new();
    let received = gio::Menu::new();
    received.append(Some(words.action_show_received()), Some("app.show-received"));
    received.append(Some(words.action_clear_finished()), Some("app.clear"));
    let rest = gio::Menu::new();
    rest.append(Some(words.action_settings()), Some("app.settings"));
    rest.append(Some(words.action_quit()), Some("app.quit"));
    menu.append_section(None, &received);
    menu.append_section(None, &rest);
    let button = gtk::MenuButton::builder().icon_name("open-menu-symbolic").primary(true).menu_model(&menu);
    let button = button.tooltip_text(words.app_name()).build();
    button.update_property(&[Property::Label(words.app_name())]);
    let header = adw::HeaderBar::new();
    header.pack_start(&icon_button("list-add-symbolic", words.pair_title(), "app.pair-new", None));
    header.pack_end(&button);
    header
}

/// What others see of this device. Leads to where it can be changed.
fn this_device_button(words: Words, name: &gtk::Label, visibility: &gtk::Label) -> gtk::Button {
    let names = column(&[], &[name, visibility]);
    names.set_hexpand(true);
    let icon = gtk::Image::from_icon_name("emblem-system-symbolic");
    let content = row(&["inset", "device"], &[&brand_mark(), &names, &icon]);
    let button = gtk::Button::builder().child(&content).css_classes(["flat"]).action_name("app.settings").build();
    button.set_tooltip_text(Some(words.action_settings()));
    button.set_visible(false);
    button
}
