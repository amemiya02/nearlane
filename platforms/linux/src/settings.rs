//! The settings of this device.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use nearlane_core::{Request, Snapshot, ThisDevice, Visibility};

use crate::app::App;
use crate::autostart;

const VISIBILITIES: [Visibility; 3] = [Visibility::Everyone, Visibility::FleetOnly, Visibility::Stealth];

pub struct SettingsDialog {
    pub dialog: adw::PreferencesDialog,
    name: adw::EntryRow,
    folder: adw::ActionRow,
    visibility: adw::ComboRow,
    address: adw::ActionRow,
    version: adw::ActionRow,
    shown: RefCell<Option<ThisDevice>>,
    /// While true, changes of the widgets are not the user's.
    updating: Cell<bool>,
}

impl SettingsDialog {
    pub fn new(app: &Rc<App>) -> Rc<Self> {
        let words = app.words;
        let name = adw::EntryRow::builder().title(words.settings_name()).show_apply_button(true).build();
        // Subtitles from outside must not be taken for markup.
        let folder = adw::ActionRow::builder().title(words.settings_folder()).use_markup(false).build();
        let change = gtk::Button::builder().label(words.action_change()).valign(gtk::Align::Center).build();
        folder.add_suffix(&change);
        folder.set_activatable_widget(Some(&change));
        let login = adw::SwitchRow::builder().title(words.settings_login()).subtitle(words.settings_login_hint());
        let login = login.active(autostart::is_on()).visible(autostart::is_possible()).build();

        let names = gtk::StringList::new(&VISIBILITIES.map(|visibility| words.visibility(visibility)));
        let visibility = adw::ComboRow::builder().title(words.settings_visibility()).model(&names).build();

        let address = adw::ActionRow::builder().title(words.settings_address()).use_markup(false).build();
        address.set_subtitle_selectable(true);
        address.add_css_class("property");
        let report = adw::ActionRow::builder().title(words.settings_report()).subtitle(words.settings_report_hint());
        let report = report.activatable(true).build();
        report.add_suffix(&gtk::Image::from_icon_name("document-save-symbolic"));
        let version = adw::ActionRow::builder().use_markup(false).css_classes(["dim-label"]).build();

        let page = adw::PreferencesPage::new();
        for rows in [
            &[name.upcast_ref::<gtk::Widget>(), folder.upcast_ref(), login.upcast_ref()][..],
            &[visibility.upcast_ref()],
            &[address.upcast_ref(), report.upcast_ref(), version.upcast_ref()],
        ] {
            let group = adw::PreferencesGroup::new();
            rows.iter().for_each(|row| group.add(*row));
            page.add(&group);
        }
        let dialog = adw::PreferencesDialog::builder().title(words.settings()).search_enabled(false).build();
        dialog.add(&page);

        let (shown, updating) = (RefCell::default(), Cell::default());
        let this = Rc::new(Self { dialog, name, folder, visibility, address, version, shown, updating });
        this.name.connect_apply(glib::clone!(
            #[weak]
            app,
            move |row| app.perform(Request::SetName { name: row.text().into() })
        ));
        change.connect_clicked(glib::clone!(
            #[weak]
            app,
            #[weak]
            this,
            move |_| {
                glib::spawn_future_local(async move { this.choose_folder(&app).await });
            }
        ));
        this.visibility.connect_selected_notify(glib::clone!(
            #[weak]
            app,
            #[weak]
            this,
            move |row| {
                if let Some(visibility) = VISIBILITIES.get(row.selected() as usize).filter(|_| !this.updating.get()) {
                    app.perform(Request::SetVisibility { visibility: *visibility });
                }
            }
        ));
        login.connect_active_notify(|row| {
            if row.is_active() != autostart::is_on() && autostart::set(row.is_active()).is_err() {
                row.set_active(autostart::is_on());
            }
        });
        report.connect_activated(glib::clone!(
            #[weak]
            app,
            #[weak]
            this,
            move |_| {
                glib::spawn_future_local(async move { this.save_report(&app).await });
            }
        ));
        this
    }

    pub fn update(&self, app: &App, snapshot: &Snapshot) {
        let device = &snapshot.this_device;
        let before = self.shown.replace(Some(device.clone()));
        if before.as_ref() == Some(device) {
            return;
        }
        let words = app.words;
        self.updating.set(true);
        // Not while somebody is typing another one.
        if before.is_none_or(|before| before.name != device.name) {
            self.name.set_text(&device.name);
        }
        self.folder.set_subtitle(&shorten(&device.receive_dir));
        let index = VISIBILITIES.iter().position(|visibility| *visibility == device.visibility).unwrap_or_default();
        self.visibility.set_selected(index as u32);
        let hint = if device.visibility == Visibility::Stealth { words.visibility_stealth_hint() } else { "" };
        self.visibility.set_subtitle(hint);
        let addresses = device.addresses.iter().map(|address| format!("{}:{}", address.ip, device.port));
        self.address.set_subtitle(&addresses.collect::<Vec<_>>().join("\n"));
        self.address.set_visible(!device.addresses.is_empty());
        self.version.set_title(&words.settings_version(&snapshot.version));
        self.updating.set(false);
    }

    async fn choose_folder(&self, app: &Rc<App>) {
        let current = self.shown.borrow().as_ref().map(|device| gio::File::for_path(&device.receive_dir));
        let dialog = gtk::FileDialog::builder().title(app.words.settings_folder()).build();
        dialog.set_initial_folder(current.as_ref());
        if let Ok(folder) = dialog.select_folder_future(app.window().as_ref()).await
            && let Some(path) = folder.path()
        {
            app.perform(Request::SetReceiveDir { path });
        }
    }

    async fn save_report(&self, app: &Rc<App>) {
        let dialog = gtk::FileDialog::builder().initial_name("nearlane-report.json").build();
        if let Ok(file) = dialog.save_future(app.window().as_ref()).await
            && let Some(path) = file.path()
            && app.ask(Request::ExportDiagnostics { path }).await
        {
            self.dialog.add_toast(adw::Toast::new(app.words.settings_report_saved()));
        }
    }
}

/// Like “~/Downloads/Nearlane”.
fn shorten(path: &std::path::Path) -> String {
    match path.strip_prefix(glib::home_dir()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}
