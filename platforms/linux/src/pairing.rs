//! Makes another device one of the user's own.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::accessible::Property;
use gtk::glib;
use nearlane_core::{ErrorCode, Invitation, Pairing, PairingAttempt, PairingStatus, Request};
use nearlane_ipc::Words;
use qrcode::{Color, EcLevel, QrCode};

use crate::app::App;
use crate::widgets::{code, column, paragraph, row, text_button};

const SHOW: &str = "show";
const ENTER: &str = "enter";

pub struct PairingDialog {
    pub dialog: adw::Dialog,
    pub toasts: adw::ToastOverlay,
    /// Either the ways to pair, or how it is going.
    content: adw::Bin,
    start: gtk::Box,
    ways: gtk::Stack,
    /// Its pages are named after what they show: "loading", "code" and "expired".
    invitation: gtk::Stack,
    picture: gtk::DrawingArea,
    qr: Rc<RefCell<Option<QrCode>>>,
    copy: gtk::Button,
    link: gtk::Entry,
    shown: RefCell<Pairing>,
    /// Whether the engine makes an invitation right now.
    asked: Cell<bool>,
}

impl PairingDialog {
    /// `link` is an invitation that was opened from outside. It only starts out in the text field,
    /// because any website can have links.
    pub fn new(app: &Rc<App>, link: Option<&str>) -> Rc<Self> {
        let words = app.words;
        let centered = |text: &str, classes: &[&str]| {
            let label = paragraph(text, classes);
            label.set_justify(gtk::Justification::Center);
            label.set_xalign(0.5);
            label
        };

        let qr: Rc<RefCell<Option<QrCode>>> = Rc::default();
        let picture = qr_picture(words, &qr);
        let renew = text_button(words.pair_renew(), "app.pair-renew", None, &["suggested-action", "pill"]);
        renew.set_halign(gtk::Align::Center);
        let expired = column(&["inset", "panel"], &[&centered(words.pair_expired(), &[]), &renew]);
        expired.set_valign(gtk::Align::Center);
        let invitation = gtk::Stack::builder().css_classes(["qr"]).halign(gtk::Align::Center).build();
        invitation
            .add_named(&gtk::Spinner::builder().halign(gtk::Align::Center).spinning(true).build(), Some("loading"));
        invitation.add_named(&picture, Some("code"));
        invitation.add_named(&expired, Some("expired"));
        let copy = gtk::Button::builder().label(words.pair_copy_link()).halign(gtk::Align::Center).build();
        let hint = centered(words.pair_show_hint(), &["dim-label"]);
        let show = column(&["inset"], &[&invitation, &hint, &copy]);

        let entry = gtk::Entry::builder().placeholder_text(words.pair_enter_field()).build();
        entry.update_property(&[Property::Label(words.pair_enter_field())]);
        entry.set_text(link.unwrap_or_default());
        let join = text_button(words.pair_start(), "app.pair-join", None, &["suggested-action", "pill"]);
        join.set_halign(gtk::Align::Center);
        let hint = centered(words.pair_enter_hint(), &["dim-label"]);
        let enter = column(&["inset"], &[&entry, &hint, &join]);

        let ways = gtk::Stack::builder().vhomogeneous(false).interpolate_size(true).build();
        ways.add_titled(&show, Some(SHOW), words.pair_show());
        ways.add_titled(&enter, Some(ENTER), words.pair_enter());
        ways.set_visible_child_name(if link.is_some() { ENTER } else { SHOW });
        let switcher = gtk::StackSwitcher::builder().stack(&ways).halign(gtk::Align::Center).build();
        let start =
            column(&["group", "dialog-page"], &[&centered(words.pair_intro(), &["dim-label"]), &switcher, &ways]);

        let content = adw::Bin::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&content));
        let page = adw::ToolbarView::builder().content(&toasts).build();
        page.add_top_bar(&adw::HeaderBar::new());
        let dialog = adw::Dialog::builder().title(words.pair_title()).content_width(400).child(&page).build();

        entry.connect_activate(|entry| _ = entry.activate_action("app.pair-join", None));
        let update_join = glib::clone!(
            #[weak]
            app,
            move |entry: &gtk::Entry| app.enable("pair-join", !entry.text().trim().is_empty())
        );
        update_join(&entry);
        entry.connect_changed(update_join);

        let (shown, asked) = (RefCell::default(), Cell::default());
        let this =
            Self { dialog, toasts, content, start, ways, invitation, picture, qr, copy, link: entry, shown, asked };
        let this = Rc::new(this);
        this.copy.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |copy| {
                if let Some(invitation) = &this.shown.borrow().invitation {
                    copy.clipboard().set_text(&invitation.uri);
                    this.toasts.add_toast(adw::Toast::new(words.action_copied()));
                }
            }
        ));
        this.ways.connect_visible_child_name_notify(glib::clone!(
            #[weak]
            app,
            #[weak]
            this,
            move |_| {
                let shown = this.shown.borrow().clone();
                this.update(&app, &shown);
            }
        ));
        this.content.set_child(Some(&this.start));
        this
    }

    /// Start with what is in the text field, a link or an address.
    pub fn join(&self, app: &Rc<App>) {
        let text = self.link.text().trim().to_owned();
        app.perform(if text.starts_with("nearlane:") {
            Request::PairJoin { uri: text }
        } else {
            Request::PairRequest { to: text }
        });
    }

    /// Fill in a link that was opened while the dialog was open already.
    pub fn set_link(&self, link: &str) {
        self.link.set_text(link);
        self.ways.set_visible_child_name(ENTER);
    }

    pub fn update(self: &Rc<Self>, app: &Rc<App>, pairing: &Pairing) {
        let before = self.shown.replace(pairing.clone());
        if before.attempt != pairing.attempt {
            match &pairing.attempt {
                Some(attempt) => self.content.set_child(Some(&self.attempt_page(app.words, attempt))),
                None => self.content.set_child(Some(&self.start)),
            }
        }
        match &pairing.invitation {
            Some(invitation) if before.invitation != pairing.invitation => self.show_invitation(invitation),
            None if before.invitation.is_some() && before.attempt.is_none() && pairing.attempt.is_none() => {
                self.expire();
            }
            _ => {}
        }
        // An expired one stays until the user wants another.
        let is_wanted = pairing.attempt.is_none() && self.ways.visible_child_name().is_some_and(|way| way == SHOW);
        let is_expired = self.invitation.visible_child_name().is_some_and(|page| page == "expired");
        if is_wanted && pairing.invitation.is_none() && !is_expired {
            self.ask_for_invitation(app);
        }
    }

    pub fn ask_for_invitation(self: &Rc<Self>, app: &Rc<App>) {
        if self.asked.replace(true) {
            return;
        }
        self.invitation.set_visible_child_name("loading");
        self.copy.set_sensitive(false);
        let (this, app) = (Rc::clone(self), Rc::clone(app));
        glib::spawn_future_local(async move {
            if !app.ask(Request::PairOpen).await {
                this.asked.set(false);
                this.expire();
            }
        });
    }

    fn expire(&self) {
        self.invitation.set_visible_child_name("expired");
        self.copy.set_sensitive(false);
    }

    fn show_invitation(self: &Rc<Self>, invitation: &Invitation) {
        self.asked.set(false);
        self.qr.replace(QrCode::with_error_correction_level(&invitation.uri, EcLevel::M).ok());
        self.picture.queue_draw();
        self.invitation.set_visible_child_name("code");
        self.copy.set_sensitive(true);
        let left = (invitation.expires_at_ms - glib::real_time() / 1000).max(0).cast_unsigned();
        glib::timeout_add_local_once(
            Duration::from_millis(left),
            glib::clone!(
                #[weak(rename_to = this)]
                self,
                #[strong]
                invitation,
                move || {
                    if this.shown.borrow().invitation.as_ref().is_none_or(|current| *current == invitation) {
                        this.expire();
                    }
                }
            ),
        );
    }

    /// How pairing is going.
    fn attempt_page(&self, words: Words, attempt: &PairingAttempt) -> adw::StatusPage {
        let name = &attempt.peer_name;
        let button = |label, action, classes: &[&str]| text_button(label, action, None, classes);
        let spinner = || gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build();
        let page = adw::StatusPage::builder().css_classes(["compact"]).build();
        let below = column(&["group", "dialog-page"], &[]);
        below.set_halign(gtk::Align::Center);
        let code_to_compare = attempt.code.as_ref().filter(|code| !code.is_empty());
        if let Some(digits) = code_to_compare
            && matches!(attempt.status, PairingStatus::Comparing | PairingStatus::Waiting)
        {
            let code = code(digits);
            code.set_halign(gtk::Align::Center);
            below.append(&code);
        }
        match attempt.status {
            PairingStatus::Connecting => {
                page.set_title(words.pair_connecting());
                below.append(&spinner());
            }
            PairingStatus::Comparing if code_to_compare.is_some() => {
                page.set_title(&words.pair_compare(name));
                let differ = button(words.pair_compare_differ(), "app.pair-cancel", &["pill"]);
                let same = button(words.pair_compare_match(), "app.pair-confirm", &["pill", "suggested-action"]);
                below.append(&row(&["inset"], &[&differ, &same]));
            }
            PairingStatus::Comparing | PairingStatus::Waiting => {
                page.set_title(&words.pair_waiting(name));
                below.append(&spinner());
            }
            PairingStatus::Paired => {
                page.set_icon_name(Some("object-select-symbolic"));
                page.set_title(&words.pair_done(name));
                let done = button(words.action_done(), "app.pair-done", &["pill", "suggested-action"]);
                below.append(&done);
                self.dialog.set_default_widget(Some(&done));
            }
            PairingStatus::Failed => {
                page.set_icon_name(Some("dialog-warning-symbolic"));
                page.set_title(words.error(attempt.error.as_ref().map_or(ErrorCode::Internal, |error| error.code)));
                below.append(&button(words.action_retry(), "app.pair-cancel", &["pill"]));
            }
        }
        page.set_child(Some(&below));
        page
    }
}

/// Draws whole pixels only, so that the edges stay sharp.
fn qr_picture(words: Words, qr: &Rc<RefCell<Option<QrCode>>>) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder().accessible_role(gtk::AccessibleRole::Img).build();
    area.update_property(&[Property::Label(words.pair_show())]);
    let qr = Rc::clone(qr);
    area.set_draw_func(move |area, context, width, height| {
        let qr = qr.borrow();
        let Some(qr) = &*qr else { return };
        // Cameras look for an empty margin of four modules.
        const MARGIN: usize = 4;
        let scale = area.scale_factor();
        let modules = qr.width() + 2 * MARGIN;
        let side = (width.min(height) * scale) as usize / modules;
        let offset = |length: i32| ((length * scale) as usize - side * modules) / 2 + side * MARGIN;
        let (left, top) = (offset(width), offset(height));
        context.scale(1.0 / f64::from(scale), 1.0 / f64::from(scale));
        context.set_source_color(&area.color());
        for (i, _) in qr.to_colors().iter().enumerate().filter(|(_, color)| **color == Color::Dark) {
            let (x, y) = (left + i % qr.width() * side, top + i / qr.width() * side);
            context.rectangle(x as f64, y as f64, side as f64, side as f64);
        }
        let _ = context.fill();
    });
    area
}
