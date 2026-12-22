//! The user's own devices and those nearby.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::accessible::Property;
use gtk::{gio, glib};
use nearlane_core::{Device, Snapshot, Transfer};
use nearlane_ipc::Words;

use crate::activity::{is_running, progress};
use crate::app::App;
use crate::rows::Rows;
use crate::widgets::{Badge, accept_files, add_to_menu, column, line, paragraph, row, set_context_menu};

pub struct Devices {
    pub root: gtk::ListBox,
    rows: RefCell<Rows<gtk::ListBox, DeviceRow>>,
    /// While true, a new selection is not the user's.
    updating: Cell<bool>,
    words: Words,
}

enum Item<'a> {
    Heading(&'static str),
    Hint(&'static str),
    /// With the transfer that is going on.
    Device(&'a Device, Option<&'a Transfer>),
}

impl<'a> Item<'a> {
    fn of(device: &'a Device, transfers: &'a [Transfer]) -> (&'a str, Self) {
        let current = transfers.iter().find(|transfer| transfer.peer_id == device.id && is_running(transfer));
        (&device.id, Self::Device(device, current))
    }
}

impl Devices {
    pub fn new(app: &Rc<App>) -> Rc<Self> {
        let root = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        root.update_property(&[Property::Label(app.words.devices())]);
        let rows = RefCell::new(Rows::new(root.clone()));
        let this = Rc::new(Self { root, rows, updating: Cell::new(false), words: app.words });
        this.root.connect_row_selected(glib::clone!(
            #[weak]
            app,
            #[weak]
            this,
            move |_, row| {
                let Some(row) = row.filter(|_| !this.updating.get()) else { return };
                let id = this.rows.borrow().id(row.index().max(0) as usize).map(str::to_owned);
                app.choose(id);
            }
        ));
        this.root.connect_row_activated(glib::clone!(
            #[weak]
            app,
            move |_, _| app.show_content()
        ));
        this
    }

    pub fn update(&self, app: &Rc<App>, snapshot: &Snapshot, recipient: Option<&str>, is_searching: bool) {
        let words = self.words;
        let (mine, nearby): (Vec<_>, Vec<_>) = snapshot.devices.iter().partition(|device| device.trusted);
        let mut items = vec![("mine", Item::Heading(words.devices_mine()))];
        items.extend(mine.is_empty().then(|| ("no mine", Item::Hint(words.devices_mine_none()))));
        items.extend(mine.into_iter().map(|device| Item::of(device, &snapshot.transfers)));
        if is_searching || !nearby.is_empty() {
            items.push(("nearby", Item::Heading(words.devices_nearby())));
        }
        if is_searching && nearby.is_empty() {
            items.push(("no nearby", Item::Hint(words.devices_nearby_none())));
        }
        items.extend(nearby.into_iter().map(|device| Item::of(device, &snapshot.transfers)));

        self.updating.set(true);
        let create = |item: &Item| DeviceRow::new(app, item);
        self.rows.borrow_mut().update(&items, create, |row, item| row.update(words, item));
        let rows = self.rows.borrow();
        self.root.select_row(recipient.and_then(|id| rows.row(id)).map(AsRef::as_ref));
        self.updating.set(false);
    }
}

/// A device and the progress of its current transfer.
type Shown = Rc<RefCell<Option<(Device, Option<f64>)>>>;

struct DeviceRow {
    root: gtk::ListBoxRow,
    badge: Badge,
    name: gtk::Label,
    away: gtk::Label,
    progress: gtk::ProgressBar,
    shown: Shown,
}

impl AsRef<gtk::ListBoxRow> for DeviceRow {
    fn as_ref(&self) -> &gtk::ListBoxRow {
        &self.root
    }
}

impl DeviceRow {
    fn new(app: &Rc<App>, item: &Item) -> Self {
        let words = app.words;
        let (badge, name) = (Badge::new(), line("", &[]));
        let away = line(words.device_offline(), &["caption", "dim-label"]);
        let progress = gtk::ProgressBar::builder().css_classes(["slim"]).build();
        let root = gtk::ListBoxRow::new();
        let shown = Shown::default();
        match item {
            Item::Heading(text) | Item::Hint(text) => {
                let is_heading = matches!(item, Item::Heading(_));
                let label = if is_heading {
                    line(text, &["caption-heading", "dim-label"])
                } else {
                    paragraph(text, &["caption", "dim-label"])
                };
                if is_heading {
                    label.set_accessible_role(gtk::AccessibleRole::Heading);
                }
                root.set_child(Some(&label));
                root.add_css_class("section");
                root.set_selectable(false);
                root.set_activatable(false);
                root.set_focusable(false);
            }
            Item::Device(device, _) => {
                let id = device.id.clone();
                let state = column(&["tight"], &[&name, &progress, &away]);
                state.set_valign(gtk::Align::Center);
                state.set_hexpand(true);
                root.set_child(Some(&row(&["inset", "device"], &[&badge.root, &state])));
                let shown = Rc::clone(&shown);
                set_context_menu(&root, move || match &*shown.borrow() {
                    Some((device, _)) => device_menu(words, &device.id, device.trusted),
                    None => gio::Menu::new(),
                });
                // Files dropped here are sent at once.
                accept_files(
                    &root,
                    glib::clone!(
                        #[weak]
                        app,
                        move |files| app.send_files(&id, files)
                    ),
                );
            }
        }
        Self { root, badge, name, away, progress, shown }
    }

    fn update(&self, words: Words, item: &Item) {
        let Item::Device(device, transfer) = item else { return };
        let progress = transfer.map(|transfer| progress(transfer).unwrap_or(0.0));
        if self.shown.borrow().as_ref().is_some_and(|(d, p)| d == *device && *p == progress) {
            return;
        }
        self.badge.update(device);
        self.name.set_label(&device.name);
        self.root.set_tooltip_text(Some(&device.name));
        self.away.set_visible(!device.online && progress.is_none());
        self.progress.set_visible(progress.is_some());
        self.progress.set_fraction(progress.unwrap_or(0.0));
        let presence = if device.online { words.device_online() } else { words.device_offline() };
        self.root.update_property(&[Property::Label(&format!("{}, {presence}", device.name))]);
        self.shown.replace(Some(((*device).clone(), progress)));
    }
}

/// What can be done with a device, besides sending.
pub fn device_menu(words: Words, id: &str, trusted: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    match trusted {
        true => add_to_menu(&menu, words.device_remove(), "app.remove", id),
        false => add_to_menu(&menu, words.device_pair(), "app.pair", id),
    }
    menu
}

/// Find a device again. A nearby one only has the beginning of its id, until it is paired.
pub fn find<'a>(devices: &'a [Device], id: &str) -> Option<&'a Device> {
    let beginning = id.strip_prefix("nl-").and_then(|id| id.split(' ').next()).filter(|id| id.len() == 8);
    let is_paired_now = |device: &&Device| {
        let digits = device.id.get(..8).filter(|_| device.trusted);
        digits.zip(beginning).is_some_and(|(digits, beginning)| digits.eq_ignore_ascii_case(beginning))
    };
    devices.iter().find(|device| device.id == id).or_else(|| devices.iter().find(is_paired_now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_still_the_same_after_pairing() {
        let device =
            |id: &str, trusted| Device { id: id.into(), name: String::new(), trusted, online: true, address: None };
        let paired = format!("0123abcd{}", "e".repeat(56));
        let devices = [device("nl-89abcdef", false), device(&paired, true), device("4567abcd", false)];
        let found = |id| find(&devices, id).map(|device| device.id.as_str());
        assert_eq!(found("nl-0123abcd"), Some(paired.as_str()));
        assert_eq!(found("nl-0123ABCD (2)"), Some(paired.as_str()));
        assert_eq!(found("nl-89abcdef"), Some("nl-89abcdef"));
        for other in ["nl-4567abcd", "nl-0123", "nl-", "0123abcd", "nl-0123abcde", ""] {
            assert_eq!(found(other), None, "{other}");
        }
    }
}
