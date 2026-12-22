//! Questions that only the user can answer.

use std::cell::RefCell;
use std::time::Duration;

use adw::prelude::*;
use gtk::accessible::Property;
use gtk::{gio, glib, pango};
use nearlane_core::{Approval, ApprovalKind};
use nearlane_ipc::{Words, format_bytes};

use crate::rows::Rows;
use crate::widgets::{add_to_menu, code, column, line, paragraph, row, text_button};

/// A question may appear under the pointer of somebody who is about to click on something else.
const ACCEPT_DELAY: Duration = Duration::from_millis(700);

pub struct Approvals {
    pub root: gtk::Box,
    cards: RefCell<Rows<gtk::Box, gtk::Box>>,
    words: Words,
}

impl Approvals {
    pub fn new(words: Words) -> Self {
        let root = column(&["inset"], &[]);
        Self { cards: RefCell::new(Rows::new(root.clone())), root, words }
    }

    pub fn update(&self, approvals: &[Approval]) {
        self.root.set_visible(!approvals.is_empty());
        let items: Vec<_> = approvals.iter().map(|approval| (approval.id.as_str(), approval)).collect();
        // The engine never changes a question.
        self.cards.borrow_mut().update(&items, |approval| card(self.words, approval), |_, _| {});
    }
}

fn card(words: Words, approval: &Approval) -> gtk::Box {
    let title_text = title(words, approval);
    let title = paragraph(&title_text, &["heading"]);
    title.set_hexpand(true);
    let left = line("", &["numeric", "dim-label"]);
    left.set_valign(gtk::Align::Start);
    count_down(&left, approval.expires_at_ms);

    let details = match approval.kind {
        ApprovalKind::Files => line(&about(words, approval), &["dim-label"]),
        ApprovalKind::Text => paragraph(&about(words, approval), &[]),
        ApprovalKind::Pairing => paragraph(&about(words, approval), &["dim-label"]),
    };
    if approval.kind == ApprovalKind::Text {
        details.set_ellipsize(pango::EllipsizeMode::End);
        details.set_lines(4);
    }
    let code_hint = paragraph(words.approval_code_hint(), &["caption", "dim-label"]);
    let comparison = column(&["tight"], &[&code(&approval.code), &code_hint]);
    comparison.set_visible(!approval.code.is_empty());
    let no_code = paragraph(words.approval_no_code(), &["warning"]);
    no_code.set_visible(approval.code.is_empty());
    let programs = paragraph(words.approval_programs(), &["warning"]);
    programs.set_visible(approval.has_executable);

    let more = gio::Menu::new();
    add_to_menu(&more, words.approval_decline_block(), "app.block", &approval.id);
    let decline = adw::SplitButton::builder().label(words.action_decline()).menu_model(&more).build();
    decline.set_action_name(Some("app.decline"));
    decline.set_action_target_value(Some(&approval.id.to_variant()));
    let accept = text_button(words.action_accept(), "app.accept", Some(&approval.id), &["suggested-action"]);
    accept.set_hexpand(true);
    accept.set_halign(gtk::Align::End);
    let answers = row(&["near"], &[&decline, &accept]);
    answers.set_sensitive(false);
    glib::timeout_add_local_once(
        ACCEPT_DELAY,
        glib::clone!(
            #[weak]
            answers,
            move || answers.set_sensitive(true)
        ),
    );

    let header = row(&["inset"], &[&title, &left]);
    let parts: [&dyn AsRef<gtk::Widget>; 6] = [&header, &details, &comparison, &no_code, &programs, &answers];
    let card = column(&["card", "panel", "inset", "question"], &parts);
    card.set_accessible_role(gtk::AccessibleRole::Group);
    card.update_property(&[Property::Label(&title_text)]);
    card
}

pub fn title(words: Words, approval: &Approval) -> String {
    match approval.kind {
        ApprovalKind::Files => words.approval_files(approval.entries_total, &approval.peer_name),
        ApprovalKind::Text => words.approval_text(&approval.peer_name),
        ApprovalKind::Pairing => words.approval_pairing(&approval.peer_name),
    }
}

/// What it is about, like “Report.pdf and 2 more · 12 MB” or the beginning of a message.
pub fn about(words: Words, approval: &Approval) -> String {
    let names = match (approval.kind, &approval.items[..]) {
        (ApprovalKind::Text, _) => return approval.text.clone().unwrap_or_default(),
        (ApprovalKind::Pairing, _) => return words.approval_pairing_body().to_owned(),
        (ApprovalKind::Files, []) => words.items(approval.entries_total),
        (ApprovalKind::Files, [name]) => name.clone(),
        (ApprovalKind::Files, [name, more @ ..]) => words.items_more(more.len() as u64, name),
    };
    format!("{names} · {}", format_bytes(approval.bytes_total))
}

/// Show the time left, as long as the label exists.
fn count_down(label: &gtk::Label, until_ms: i64) {
    let show = move |label: &gtk::Label| {
        let left = (until_ms - glib::real_time() / 1000).max(0) / 1000;
        label.set_label(&format!("{}:{:02}", left / 60, left % 60));
    };
    show(label);
    glib::timeout_add_seconds_local(
        1,
        glib::clone!(
            #[weak]
            label,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move || {
                show(&label);
                glib::ControlFlow::Continue
            }
        ),
    );
}
