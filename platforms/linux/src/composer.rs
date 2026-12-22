//! Collects files and a message for one device.

use std::cell::RefCell;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::accessible::Property;
use gtk::{gdk, gio, glib};
use nearlane_core::Device;
use nearlane_ipc::Words;

use crate::devices::device_menu;
use crate::rows::Rows;
use crate::widgets::{Badge, column, line, paragraph, row, text_button};

/// More than anyone checks one by one.
const MAX_CHIPS: usize = 30;
/// The engine gives up on absent devices after a week, but the user may try again.
const KEEP_PASTED: Duration = Duration::from_secs(30 * 24 * 3600);

/// What the user is about to send.
#[derive(Debug, Default)]
pub struct Draft {
    pub files: Vec<PathBuf>,
    pub message: String,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.message.trim().is_empty()
    }
}

pub struct Composer {
    pub root: gtk::Box,
    badge: Badge,
    title: gtk::Label,
    hint: gtk::Label,
    menu: gtk::MenuButton,
    chips: RefCell<Rows<gtk::Box, gtk::Box>>,
    more_chips: gtk::Label,
    chips_view: gtk::ScrolledWindow,
    message: gtk::TextView,
    files: RefCell<Vec<PathBuf>>,
    shown: RefCell<Option<Device>>,
    send: gio::SimpleAction,
    words: Words,
}

impl Composer {
    pub fn new(words: Words, send: gio::SimpleAction) -> Rc<Self> {
        let (badge, title) = (Badge::new(), line(words.compose_choose(), &["heading"]));
        badge.root.set_visible(false);
        let hint = paragraph(words.compose_choose_hint(), &["caption", "dim-label"]);
        let titles = column(&[], &[&title, &hint]);
        titles.set_hexpand(true);
        titles.set_valign(gtk::Align::Center);
        let menu = gtk::MenuButton::builder().icon_name("view-more-symbolic").css_classes(["flat"]).build();
        menu.set_valign(gtk::Align::Center);
        menu.set_visible(false);

        let chips = row(&["near"], &[]);
        let more_chips = line("", &["dim-label"]);
        let chips_view = gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).visible(false);
        let chips_view = chips_view.child(&row(&["near"], &[&chips, &more_chips])).build();

        let (message, message_view) = message_field(words);
        let add_buttons = [
            ("document-open-symbolic", words.compose_add_files(), "app.add-files"),
            ("folder-symbolic", words.compose_add_folder(), "app.add-folder"),
            ("edit-paste-symbolic", words.compose_paste(), "app.paste"),
        ]
        .map(|(icon, label, action)| {
            let content = adw::ButtonContent::builder().icon_name(icon).label(label).can_shrink(true).build();
            let button = gtk::Button::builder().child(&content).action_name(action).tooltip_text(label).build();
            button.update_property(&[Property::Label(label)]);
            button
        });
        let add = row(&["near"], &[&add_buttons[0], &add_buttons[1], &add_buttons[2]]);
        add.set_hexpand(true);
        let send_button = text_button(words.action_send(), "app.send", None, &["suggested-action"]);

        let header = row(&["inset"], &[&badge.root, &titles, &menu]);
        let footer = row(&["near"], &[&add, &send_button]);
        let root = column(&["card", "panel", "inset"], &[&header, &chips_view, &message_view, &footer]);
        let this = Rc::new(Self {
            root,
            badge,
            title,
            hint,
            menu,
            chips: RefCell::new(Rows::new(chips)),
            more_chips,
            chips_view,
            message,
            files: RefCell::default(),
            shown: RefCell::default(),
            send,
            words,
        });
        this.message.buffer().connect_changed(glib::clone!(
            #[weak]
            this,
            move |_| this.update_send()
        ));
        // Files on the clipboard would otherwise arrive as text.
        this.message.connect_paste_clipboard(|message| {
            let formats = message.clipboard().formats().union_deserialize_types();
            if !formats.contains_type(String::static_type()) || has_files(&message.clipboard()) {
                message.stop_signal_emission_by_name("paste-clipboard");
                let _ = message.activate_action("app.paste", None);
            }
        });
        this.update_send();
        this
    }

    /// The device that the user sees.
    pub fn recipient(&self) -> Option<String> {
        self.shown.borrow().as_ref().map(|device| device.id.clone())
    }

    /// Show for whom the draft is.
    pub fn update(&self, device: Option<&Device>) {
        if self.shown.borrow().as_ref() == device {
            return;
        }
        let words = self.words;
        let before = self.shown.replace(device.cloned());
        self.badge.root.set_visible(device.is_some());
        self.menu.set_visible(device.is_some());
        let (title, hint) = match (device, before) {
            (Some(device), _) => {
                (words.compose_to(&device.name), (!device.online).then(|| words.device_offline_hint(&device.name)))
            }
            // It is gone. The draft waits for another choice.
            (None, Some(before)) => {
                (words.compose_choose().to_owned(), Some(format!("{} · {}", before.name, words.device_offline())))
            }
            (None, None) => return,
        };
        self.title.set_label(&title);
        self.hint.set_visible(hint.is_some());
        self.hint.set_label(&hint.unwrap_or_default());
        if let Some(device) = device {
            self.badge.update(device);
            self.menu.set_menu_model(Some(&device_menu(words, &device.id, device.trusted)));
            self.menu.set_tooltip_text(Some(&device.name));
        }
        self.update_send();
    }

    pub fn is_empty(&self) -> bool {
        self.files.borrow().is_empty() && self.text().trim().is_empty()
    }

    pub fn add(self: &Rc<Self>, files: impl IntoIterator<Item = PathBuf>) {
        for file in files {
            let mut all = self.files.borrow_mut();
            if !all.contains(&file) {
                all.push(file);
            }
        }
        self.show_files();
    }

    /// Hand over the draft and start a new one.
    pub fn take(self: &Rc<Self>) -> Draft {
        let draft = Draft { files: self.files.take(), message: self.text() };
        self.message.buffer().set_text("");
        self.show_files();
        draft
    }

    /// Bring back what could not be sent, next to what the user has added since.
    pub fn restore(self: &Rc<Self>, draft: Draft) {
        let buffer = self.message.buffer();
        let separator = if draft.message.is_empty() || buffer.char_count() == 0 { "" } else { "\n" };
        buffer.insert(&mut buffer.start_iter(), &(draft.message + separator));
        self.add(draft.files);
    }

    /// Insert text from the clipboard, or return the files or the picture there. None if that fails.
    pub async fn paste(&self) -> Option<Vec<gio::File>> {
        let clipboard = self.root.clipboard();
        let formats = clipboard.formats().union_deserialize_types();
        if has_files(&clipboard) {
            let value = clipboard.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await;
            return Some(value.ok()?.get::<gdk::FileList>().ok()?.files());
        }
        if formats.contains_type(String::static_type()) {
            let text = clipboard.read_text_future().await.ok()?;
            self.message.buffer().insert_at_cursor(&text.unwrap_or_default());
            self.message.grab_focus();
        } else if formats.contains_type(gdk::Texture::static_type()) {
            let picture = clipboard.read_texture_future().await.ok()??;
            let file = gio::spawn_blocking(move || save_picture(&picture)).await.ok()??;
            return Some(vec![gio::File::for_path(file)]);
        }
        Some(Vec::new())
    }

    pub fn focus(&self) {
        self.message.grab_focus();
    }

    fn text(&self) -> String {
        let buffer = self.message.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).into()
    }

    fn update_send(&self) {
        self.send.set_enabled(self.shown.borrow().is_some() && !self.is_empty());
    }

    fn show_files(self: &Rc<Self>) {
        let files = self.files.borrow();
        let ids: Vec<_> = files.iter().take(MAX_CHIPS).map(|file| (file.to_string_lossy(), file)).collect();
        let items: Vec<_> = ids.iter().map(|(id, file)| (id.as_ref(), *file)).collect();
        self.chips.borrow_mut().update(&items, |file| self.chip(file), |_, _| {});
        self.more_chips.set_label(&format!("+{}", files.len().saturating_sub(MAX_CHIPS)));
        self.more_chips.set_visible(files.len() > MAX_CHIPS);
        self.chips_view.set_visible(!files.is_empty());
        drop(files);
        self.update_send();
    }

    fn chip(self: &Rc<Self>, file: &Path) -> gtk::Box {
        let name = file.file_name().unwrap_or(file.as_os_str()).to_string_lossy();
        let icon = if file.is_dir() { "folder-symbolic" } else { "text-x-generic-symbolic" };
        let label = gtk::Label::new(Some(&shorten(&name)));
        let remove = gtk::Button::builder().icon_name("window-close-symbolic").css_classes(["flat", "circular"]);
        let remove = remove.tooltip_text(self.words.compose_remove(&name)).build();
        remove.update_property(&[Property::Label(&self.words.compose_remove(&name))]);
        let file = file.to_owned();
        remove.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                this.files.borrow_mut().retain(|other| *other != file);
                this.show_files();
            }
        ));
        row(&["chip", "near"], &[&gtk::Image::from_icon_name(icon), &label, &remove])
    }
}

/// Grows with the message. Return sends, with Shift it starts a new line.
fn message_field(words: Words) -> (gtk::TextView, gtk::Overlay) {
    let message = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).build();
    message.update_property(&[Property::Label(words.compose_message())]);
    let scroller = gtk::ScrolledWindow::builder().child(&message).css_classes(["message"]);
    let scroller = scroller.hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true);
    let hint = line(words.compose_message(), &["dim-label", "message-hint"]);
    hint.set_can_target(false);
    hint.set_valign(gtk::Align::Start);
    let field = gtk::Overlay::builder().child(&scroller.max_content_height(180).build()).build();
    field.add_overlay(&hint);

    message.connect_preedit_changed(glib::clone!(
        #[weak]
        hint,
        move |message, preedit| hint.set_visible(preedit.is_empty() && message.buffer().char_count() == 0)
    ));
    message.buffer().connect_changed(move |buffer| hint.set_visible(buffer.char_count() == 0));
    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        message,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |keys, key, _, modifiers| {
            let is_return = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter);
            if !is_return || modifiers.contains(gdk::ModifierType::SHIFT_MASK) {
                return glib::Propagation::Proceed;
            }
            // Input methods use Return to finish a word.
            if !keys.current_event().is_some_and(|event| message.im_context_filter_keypress(&event)) {
                let _ = message.activate_action("app.send", None);
            }
            glib::Propagation::Stop
        }
    ));
    message.add_controller(keys);
    (message, field)
}

/// Like “Holiday pictures … (final).zip”. A label would give up all of its width in a list that scrolls.
fn shorten(name: &str) -> String {
    let (count, start, end) = (name.chars().count(), 16, 10);
    if count <= start + end + 1 {
        return name.to_owned();
    }
    name.chars().take(start).chain(['…']).chain(name.chars().skip(count - end)).collect()
}

fn has_files(clipboard: &gdk::Clipboard) -> bool {
    clipboard.formats().union_deserialize_types().contains_type(gdk::FileList::static_type())
}

/// Where pasted pictures wait until they are sent.
fn pasted() -> PathBuf {
    glib::user_cache_dir().join("nearlane/pasted")
}

fn save_picture(picture: &gdk::Texture) -> Option<PathBuf> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(pasted()).ok()?;
    let name = glib::DateTime::now_local().and_then(|now| now.format("%Y-%m-%d %H.%M.%S.%f.png")).ok()?;
    let file = pasted().join(name);
    picture.save_to_png(&file).is_ok().then_some(file)
}

/// Remove pasted pictures that no transfer can need any more.
pub fn remove_old_pictures() {
    let is_old = |file: &std::fs::DirEntry| {
        let age = file.metadata().and_then(|meta| meta.modified()).ok().and_then(|time| time.elapsed().ok());
        age.is_some_and(|age| age > KEEP_PASTED)
    };
    for file in std::fs::read_dir(pasted()).into_iter().flatten().flatten().filter(is_old) {
        let _ = std::fs::remove_file(file.path());
    }
}
