//! What the app knows and does. The engine owns the truth, this follows it.

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use nearlane_core::{ApiError, Approval, ApprovalKind, Direction, Request, Snapshot, Transfer};
use nearlane_ipc::Words;
use tokio::sync::Notify;

use crate::activity::link;
use crate::composer::{Draft, remove_old_pictures};
use crate::devices::find;
use crate::pairing::PairingDialog;
use crate::settings::SettingsDialog;
use crate::window::MainWindow;
use crate::{engine, notifier, service, widgets};

/// How often to start an engine that ends soon after. Later ones only start if the user wants it.
const MAX_STARTS: u32 = 5;
/// Before trying again to reach the engine. Doubles each time.
const FIRST_RETRY: Duration = Duration::from_millis(500);
const LAST_RETRY: Duration = Duration::from_secs(60);
/// The user does not want to wait for the next try.
static IMPATIENT: Notify = Notify::const_new();

pub struct App {
    pub gtk: adw::Application,
    pub words: Words,
    main: OnceCell<MainWindow>,
    pairing: RefCell<Option<Rc<PairingDialog>>>,
    settings: RefCell<Option<Rc<SettingsDialog>>>,
    snapshot: RefCell<Option<Rc<Snapshot>>>,
    /// Why the engine cannot be reached.
    failure: RefCell<Option<ApiError>>,
    /// The device that the draft goes to.
    recipient: RefCell<Option<String>>,
    /// The user has agreed to pair, so the dialog opens as soon as that begins.
    starts_pairing: Cell<bool>,
}

impl App {
    pub fn new(gtk: adw::Application, words: Words) -> Rc<Self> {
        Rc::new(Self {
            gtk,
            words,
            main: OnceCell::new(),
            pairing: RefCell::default(),
            settings: RefCell::default(),
            snapshot: RefCell::default(),
            failure: RefCell::default(),
            recipient: RefCell::default(),
            starts_pairing: Cell::default(),
        })
    }

    /// Build the window, but keep it hidden.
    pub fn start(self: &Rc<Self>) {
        #[cfg(debug_assertions)]
        if std::env::var_os("NEARLANE_DARK").is_some() {
            adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        }
        widgets::load_style();
        gtk::Window::set_default_icon_name(crate::APP_ID);
        self.add_actions();
        let send = self.gtk.lookup_action("send").and_downcast().expect("was just added");
        let _ = self.main.set(MainWindow::new(self, send));
        gio::spawn_blocking(remove_old_pictures);
        glib::spawn_future_local(Rc::clone(self).follow());
    }

    pub fn stop(&self) {
        service::stop();
    }

    pub fn show(&self) {
        self.main().window.present();
    }

    /// Open files or a link from outside.
    pub fn open(self: &Rc<Self>, arguments: &[OsString], line: &gio::ApplicationCommandLine) {
        let is_link = |argument: &&OsString| argument.to_string_lossy().starts_with("nearlane:");
        let (links, files): (Vec<_>, Vec<_>) = arguments.iter().partition(is_link);
        self.add_files(files.into_iter().map(|file| line.create_file_for_arg(file)).collect());
        if let Some(link) = links.first() {
            self.show_pairing(Some(&link.to_string_lossy()));
        }
    }

    fn main(&self) -> &MainWindow {
        self.main.get().expect("the app has started")
    }

    pub fn window(&self) -> Option<gtk::Window> {
        self.main.get().map(|main| main.window.clone().upcast())
    }

    fn snapshot(&self) -> Option<Rc<Snapshot>> {
        self.snapshot.borrow().clone()
    }

    fn transfer(&self, id: &str) -> Option<Transfer> {
        self.snapshot()?.transfers.iter().find(|transfer| transfer.id == id).cloned()
    }

    // Following the engine

    async fn follow(self: Rc<Self>) {
        let (mut revision, mut failures) = (None, 0);
        loop {
            let may_start = failures < MAX_STARTS;
            match engine::snapshot(revision, may_start).await {
                Ok(snapshot) => {
                    if revision.replace(snapshot.revision).is_some() {
                        failures = 0;
                    }
                    self.receive(snapshot);
                }
                Err(err) => {
                    // The first attempt to bring it back goes unnoticed.
                    if revision.take().is_none() && may_start {
                        self.failure.replace(Some(err));
                        self.update();
                    }
                    let delay = (FIRST_RETRY * 2u32.pow(failures.min(MAX_STARTS + 2))).min(LAST_RETRY);
                    failures = if engine::pause(delay, &IMPATIENT).await { 0 } else { failures + 1 };
                }
            }
        }
    }

    fn receive(self: &Rc<Self>, snapshot: Snapshot) {
        let was_down = self.failure.take().is_some();
        let before = self.snapshot.replace(Some(Rc::new(snapshot)));
        let now = self.snapshot().expect("was just set");
        if before.as_ref() == Some(&now) && !was_down {
            return;
        }
        notifier::update(&self.gtk, self.words, before.as_deref(), &now, self.main().window.is_active());
        let asked = before.map_or(0, |before| before.approvals.len());
        if now.approvals.len() > asked {
            self.main().show_questions();
        }
        self.choose_recipient(&now);
        self.update();
        if now.pairing.attempt.is_some() && self.starts_pairing.take() {
            self.show_pairing(None);
        }
        #[cfg(debug_assertions)]
        self.open_for_recording();
    }

    /// Start with the most recent recipient. Never put another device in the place of one that is
    /// gone while the user may be busy with it, or a draft could end up there.
    fn choose_recipient(&self, snapshot: &Snapshot) {
        let current = self.recipient.borrow().clone();
        let mut device = current.as_ref().and_then(|id| find(&snapshot.devices, id));
        if device.is_none() {
            let main = self.main();
            if current.is_some() && (main.window.is_visible() || !main.composer.is_empty()) {
                return;
            }
            let mut sent = snapshot.transfers.iter().filter(|transfer| transfer.direction == Direction::Send);
            let latest = sent.find_map(|transfer| find(&snapshot.devices, &transfer.peer_id));
            device = latest.or(snapshot.devices.first());
        }
        self.recipient.replace(device.map(|device| device.id.clone()));
    }

    fn update(self: &Rc<Self>) {
        let (snapshot, failure, recipient) = (self.snapshot(), self.failure.borrow(), self.recipient.borrow().clone());
        self.main().update(self, snapshot.as_deref(), failure.as_ref(), recipient.as_deref());
        drop(failure);
        let Some(snapshot) = snapshot else { return };
        self.enable("clear", snapshot.transfers.iter().any(|transfer| transfer.status.is_over()));
        let (pairing, settings) = (self.pairing.borrow().clone(), self.settings.borrow().clone());
        if let Some(pairing) = pairing {
            pairing.update(self, &snapshot.pairing);
        }
        if let Some(settings) = settings {
            settings.update(self, &snapshot);
        }
    }

    // Asking the engine

    /// Ask for something, and say why if it does not work.
    pub async fn ask(&self, request: Request) -> bool {
        let result = engine::ask(request).await;
        if let Err(err) = &result {
            self.say(self.words.error(err.code));
        }
        result.is_ok()
    }

    pub fn perform(self: &Rc<Self>, request: Request) {
        let this = Rc::clone(self);
        glib::spawn_future_local(async move { this.ask(request).await });
    }

    /// Say something for a moment, in front of any dialog.
    fn say(&self, text: &str) {
        let toast = adw::Toast::builder().title(text).use_markup(false).build();
        if let Some(pairing) = &*self.pairing.borrow() {
            pairing.toasts.add_toast(toast);
        } else if let Some(settings) = &*self.settings.borrow() {
            settings.dialog.add_toast(toast);
        } else {
            self.main().toasts.add_toast(toast);
        }
    }

    // Sending

    pub fn choose(self: &Rc<Self>, device: Option<String>) {
        if device.is_some() && *self.recipient.borrow() != device {
            self.recipient.replace(device);
            if let Some(snapshot) = self.snapshot() {
                self.choose_recipient(&snapshot);
            }
            self.update();
        }
    }

    pub fn show_content(&self) {
        self.main().show_content();
    }

    pub fn add_files(self: &Rc<Self>, files: Vec<gio::File>) {
        let files = self.local_paths(files);
        if !files.is_empty() {
            self.main().composer.add(files);
            self.show_content();
            // There may have been no composer without a device.
            self.update();
        }
    }

    pub fn send_files(self: &Rc<Self>, to: &str, files: Vec<gio::File>) {
        let draft = Draft { files: self.local_paths(files), message: String::new() };
        self.deliver(to.to_owned(), draft);
    }

    /// The engine cannot read files that only the file manager can reach.
    fn local_paths(&self, files: Vec<gio::File>) -> Vec<PathBuf> {
        let (local, remote): (Vec<_>, Vec<_>) = files.iter().map(|file| file.path()).partition(Option::is_some);
        if !remote.is_empty() {
            self.say(self.words.error_source_unreadable());
        }
        local.into_iter().flatten().collect()
    }

    fn send(self: &Rc<Self>) {
        let composer = &self.main().composer;
        if let Some(to) = composer.recipient() {
            self.deliver(to, composer.take());
        }
    }

    /// What could not even be started goes back into the draft.
    fn deliver(self: &Rc<Self>, to: String, draft: Draft) {
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            let mut unsent = Draft::default();
            if !draft.files.is_empty() {
                let (to, paths) = (to.clone(), draft.files.clone());
                if !this.ask(Request::Send { to, paths, follow_symlinks: false }).await {
                    unsent.files = draft.files;
                }
            }
            if !draft.message.trim().is_empty() {
                let text = draft.message.trim().to_owned();
                if !this.ask(Request::SendText { to: to.clone(), text }).await {
                    unsent.message = draft.message;
                }
            }
            if !unsent.is_empty() {
                let was_empty = this.main().composer.is_empty();
                this.main().composer.restore(unsent);
                if was_empty {
                    this.choose(Some(to));
                }
            }
        });
    }

    fn paste(self: &Rc<Self>) {
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            match this.main().composer.paste().await {
                Some(files) => this.add_files(files),
                None => this.say(this.words.error_source_unreadable()),
            }
        });
    }

    fn pick(self: &Rc<Self>, folders: bool) {
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            let (dialog, window) = (gtk::FileDialog::new(), this.window());
            let chosen = match folders {
                true => dialog.select_multiple_folders_future(window.as_ref()).await,
                false => dialog.open_multiple_future(window.as_ref()).await,
            };
            match chosen {
                Ok(files) => this.add_files(files.iter().flatten().collect()),
                Err(err) => this.report(&err),
            }
        });
    }

    // What was received

    fn open_received(self: &Rc<Self>, id: &str) {
        let Some(snapshot) = self.snapshot() else { return };
        if let Some(text) = snapshot.texts.iter().find(|text| text.id == id) {
            if let Some(link) = link(&text.text) {
                let launcher = gtk::UriLauncher::new(link);
                launcher.launch(self.window().as_ref(), gio::Cancellable::NONE, self.report_launch());
            }
        } else if let Some([file]) = self.transfer(id).as_ref().map(|transfer| &transfer.saved[..]) {
            self.launch(file);
        }
    }

    fn reveal(self: &Rc<Self>, id: &str) {
        if let Some(file) = self.transfer(id).as_ref().and_then(|transfer| transfer.saved.first()) {
            let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(file)));
            launcher.open_containing_folder(self.window().as_ref(), gio::Cancellable::NONE, self.report_launch());
        }
    }

    fn show_received(self: &Rc<Self>) {
        let Some(snapshot) = self.snapshot() else { return };
        // Nothing may have arrived yet.
        let _ = std::fs::create_dir_all(&snapshot.this_device.receive_dir);
        self.launch(&snapshot.this_device.receive_dir);
    }

    fn launch(self: &Rc<Self>, file: &Path) {
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(file)));
        launcher.launch(self.window().as_ref(), gio::Cancellable::NONE, self.report_launch());
    }

    fn report_launch(self: &Rc<Self>) -> impl FnOnce(Result<(), glib::Error>) + 'static {
        let this = Rc::clone(self);
        move |result| {
            if let Err(err) = result {
                this.report(&err);
            }
        }
    }

    /// Say that a file cannot be opened, unless the user has changed their mind.
    fn report(&self, err: &glib::Error) {
        if !err.matches(gtk::DialogError::Dismissed) {
            self.say(self.words.error_source_unreadable());
        }
    }

    fn copy(&self, id: &str) {
        let Some(snapshot) = self.snapshot() else { return };
        if let Some(text) = snapshot.texts.iter().find(|text| text.id == id) {
            self.main().window.clipboard().set_text(&text.text);
            self.say(self.words.action_copied());
        }
    }

    // Dialogs

    fn show_pairing(self: &Rc<Self>, link: Option<&str>) {
        self.show();
        if self.pairing.borrow().is_some() {
            if let Some(link) = link {
                self.with_pairing(|dialog| dialog.set_link(link));
            }
            return;
        }
        let pairing = PairingDialog::new(self, link);
        pairing.dialog.connect_closed(glib::clone!(
            #[strong(rename_to = this)]
            self,
            move |_| {
                this.pairing.take();
                this.perform(Request::PairCancel);
            }
        ));
        pairing.dialog.present(Some(&self.main().window));
        self.pairing.replace(Some(pairing));
        self.update();
    }

    fn with_pairing(&self, act: impl Fn(&Rc<PairingDialog>)) {
        let open = self.pairing.borrow().clone();
        if let Some(open) = open {
            act(&open);
        }
    }

    fn show_settings(self: &Rc<Self>) {
        if self.settings.borrow().is_some() || self.snapshot().is_none() {
            return;
        }
        let settings = SettingsDialog::new(self);
        settings.dialog.connect_closed(glib::clone!(
            #[strong(rename_to = this)]
            self,
            move |_| {
                this.settings.take();
            }
        ));
        settings.dialog.present(Some(&self.main().window));
        self.settings.replace(Some(settings));
        self.update();
    }

    fn accept(self: &Rc<Self>, id: &str) {
        let Some(snapshot) = self.snapshot() else { return };
        let is_pairing = |approval: &Approval| approval.id == id && approval.kind == ApprovalKind::Pairing;
        self.starts_pairing.set(snapshot.approvals.iter().any(is_pairing));
        self.perform(Request::Answer { id: id.into(), accept: true, block: false });
    }

    /// Ask before a device loses its trust, on all of the user's devices.
    fn remove(self: &Rc<Self>, id: &str) {
        let Some(snapshot) = self.snapshot() else { return };
        let Some(device) = snapshot.devices.iter().find(|device| device.id == id) else { return };
        let words = self.words;
        let title = words.device_remove_title(&device.name);
        let dialog = adw::AlertDialog::new(Some(&title), Some(words.device_remove_body()));
        dialog.add_responses(&[("cancel", words.action_cancel()), ("remove", words.action_remove())]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        let (this, id) = (Rc::clone(self), id.to_owned());
        glib::spawn_future_local(async move {
            if dialog.choose_future(Some(&this.main().window)).await == "remove" {
                this.perform(Request::RemoveDevice { id });
            }
        });
    }

    #[cfg(debug_assertions)]
    fn open_for_recording(self: &Rc<Self>) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| match std::env::var("NEARLANE_OPEN").as_deref() {
            Ok("pairing") => self.show_pairing(None),
            Ok("settings") => self.show_settings(),
            Ok("narrow") => self.main().window.set_default_size(360, 640),
            _ => {}
        });
    }

    // Actions, for buttons, menus, keys and notifications alike

    pub fn enable(&self, action: &str, enabled: bool) {
        if let Some(action) = self.gtk.lookup_action(action).and_downcast::<gio::SimpleAction>() {
            action.set_enabled(enabled);
        }
    }

    fn add_actions(self: &Rc<Self>) {
        type Act = fn(&Rc<App>);
        let actions: [(&str, &[&str], Act); 16] = [
            ("show", &[], |app| app.show()),
            ("send", &["<Control>Return", "<Control>KP_Enter"], |app| app.send()),
            ("add-files", &["<Control>o"], |app| app.pick(false)),
            ("add-folder", &["<Control><Shift>o"], |app| app.pick(true)),
            ("paste", &["<Control><Shift>v"], |app| app.paste()),
            ("pair-new", &["<Control>n"], |app| app.show_pairing(None)),
            ("pair-renew", &[], |app| app.with_pairing(|dialog| dialog.ask_for_invitation(app))),
            ("pair-join", &[], |app| app.with_pairing(|dialog| dialog.join(app))),
            ("pair-done", &[], |app| app.with_pairing(|dialog| _ = dialog.dialog.close())),
            ("pair-confirm", &[], |app| app.perform(Request::PairConfirm)),
            ("pair-cancel", &[], |app| app.perform(Request::PairCancel)),
            ("show-received", &["<Control><Shift>r"], |app| app.show_received()),
            ("clear", &["<Control>k"], |app| app.perform(Request::ClearTransfers)),
            ("settings", &["<Control>comma"], |app| app.show_settings()),
            ("restart", &[], |_| IMPATIENT.notify_one()),
            ("quit", &["<Control>q"], |app| app.gtk.quit()),
        ];
        for (name, keys, act) in actions {
            let action = gio::SimpleAction::new(name, None);
            let this = Rc::clone(self);
            action.connect_activate(move |_, _| act(&this));
            self.gtk.add_action(&action);
            self.gtk.set_accels_for_action(&format!("app.{name}"), keys);
        }
        self.gtk.set_accels_for_action("window.close", &["<Control>w"]);

        /// For one device, transfer or question.
        type ActOn = fn(&Rc<App>, &str);
        let actions: [(&str, ActOn); 11] = [
            ("pair", |app, id| {
                app.starts_pairing.set(true);
                app.perform(Request::PairRequest { to: id.into() });
            }),
            ("remove", |app, id| app.remove(id)),
            ("accept", |app, id| app.accept(id)),
            ("decline", |app, id| app.perform(Request::Answer { id: id.into(), accept: false, block: false })),
            ("block", |app, id| app.perform(Request::Answer { id: id.into(), accept: false, block: true })),
            ("cancel", |app, id| app.perform(Request::CancelTransfer { id: id.into() })),
            ("retry", |app, id| app.perform(Request::RetryTransfer { id: id.into() })),
            ("dismiss", |app, id| app.perform(Request::DismissTransfer { id: id.into() })),
            ("open", |app, id| app.open_received(id)),
            ("reveal", |app, id| app.reveal(id)),
            ("copy", |app, id| app.copy(id)),
        ];
        for (name, act) in actions {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let this = Rc::clone(self);
            action.connect_activate(move |_, id| act(&this, id.and_then(|id| id.str()).unwrap_or_default()));
            self.gtk.add_action(&action);
        }
    }
}
