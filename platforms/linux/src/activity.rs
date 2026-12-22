//! Transfers and messages, in one list.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::accessible::Property;
use gtk::{gio, glib, pango};
use nearlane_core::{Direction, ReceivedText, Snapshot, Status, Transfer, TransferKind};
use nearlane_ipc::{Words, format_bytes};

use crate::rows::Rows;
use crate::widgets::{add_to_menu, column, icon_button, line, paragraph, row, set_context_menu, spaced, text_button};

pub struct Activity {
    pub root: gtk::Box,
    filled: gtk::Box,
    none: adw::StatusPage,
    rows: RefCell<Rows<gtk::ListBox, TransferRow>>,
    words: Words,
}

impl Activity {
    pub fn new(words: Words) -> Self {
        let title = line(words.activity(), &["heading"]);
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        title.set_hexpand(true);
        let clear = text_button(words.action_clear_finished(), "app.clear", None, &["flat"]);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        list.update_property(&[Property::Label(words.activity())]);
        let filled = column(&["near"], &[&row(&[], &[&title, &clear]), &list]);
        let none = adw::StatusPage::builder().title(words.activity_none()).description(words.activity_none_hint());
        let none = none.css_classes(["compact"]).build();
        let root = column(&[], &[&filled, &none]);
        Self { root, filled, none, rows: RefCell::new(Rows::new(list)), words }
    }

    pub fn update(&self, snapshot: &Snapshot) {
        self.filled.set_visible(!snapshot.transfers.is_empty());
        self.none.set_visible(snapshot.transfers.is_empty() && !snapshot.devices.is_empty());
        let text = |id: &str| snapshot.texts.iter().find(|text| text.id == id);
        let items: Vec<_> = snapshot.transfers.iter().map(|t| (t.id.as_str(), (t, text(&t.id)))).collect();
        let create = |(transfer, _): &(&Transfer, _)| TransferRow::new(self.words, &transfer.id);
        self.rows.borrow_mut().update(&items, create, |row, (transfer, text)| row.update(transfer, *text));
    }
}

/// A transfer and, if it is a message, its text.
type Shown = Rc<RefCell<Option<(Transfer, Option<ReceivedText>)>>>;

/// One transfer, with everything that can be done about it.
struct TransferRow {
    root: gtk::ListBoxRow,
    state: gtk::Image,
    title: gtk::Label,
    message: gtk::Label,
    summary: gtk::Label,
    progress: gtk::ProgressBar,
    detail: gtk::Label,
    compare: gtk::Label,
    remarks: gtk::Label,
    buttons: Vec<(Can, gtk::Button)>,
    shown: Shown,
    words: Words,
}

/// What can be done with a transfer now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Can {
    Open,
    Copy,
    Reveal,
    Retry,
    Cancel,
    Dismiss,
}

impl Can {
    const ALL: [Self; 6] = [Self::Open, Self::Copy, Self::Reveal, Self::Retry, Self::Cancel, Self::Dismiss];

    fn applies(self, transfer: &Transfer, text: Option<&ReceivedText>) -> bool {
        let is_over = transfer.status.is_over();
        match self {
            Self::Open => transfer.saved.len() == 1 || text.is_some_and(|text| link(&text.text).is_some()),
            Self::Copy => text.is_some(),
            Self::Reveal => !transfer.saved.is_empty(),
            Self::Retry => is_over && transfer.can_retry,
            Self::Cancel => !is_over,
            Self::Dismiss => is_over,
        }
    }

    /// The icon, the words and the action.
    fn describe(self, words: Words) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Open => ("adw-external-link-symbolic", words.action_open(), "app.open"),
            Self::Copy => ("edit-copy-symbolic", words.action_copy(), "app.copy"),
            Self::Reveal => ("folder-symbolic", words.action_show_in_folder(), "app.reveal"),
            Self::Retry => ("view-refresh-symbolic", words.action_retry(), "app.retry"),
            Self::Cancel => ("process-stop-symbolic", words.action_cancel(), "app.cancel"),
            Self::Dismiss => ("edit-clear-symbolic", words.action_dismiss(), "app.dismiss"),
        }
    }
}

impl AsRef<gtk::ListBoxRow> for TransferRow {
    fn as_ref(&self) -> &gtk::ListBoxRow {
        &self.root
    }
}

impl TransferRow {
    fn new(words: Words, id: &str) -> Self {
        let state = gtk::Image::builder().valign(gtk::Align::Start).css_classes(["state"]).build();
        let title = line("", &[]);
        let summary = paragraph("", &["dim-label", "caption"]);
        summary.set_ellipsize(pango::EllipsizeMode::End);
        summary.set_lines(2);
        let message = paragraph("", &[]);
        message.set_ellipsize(pango::EllipsizeMode::End);
        message.set_lines(6);
        let progress = gtk::ProgressBar::builder().css_classes(["slim"]).build();
        let detail = paragraph("", &["dim-label", "caption", "numeric"]);
        let (compare, remarks) = (paragraph("", &["caption", "numeric"]), paragraph("", &["caption"]));
        let words_and_progress =
            column(&["tight"], &[&title, &message, &summary, &progress, &detail, &compare, &remarks]);
        words_and_progress.set_hexpand(true);

        let actions = row(&[], &[]);
        let content = row(&["inset", "transfer"], &[&state, &words_and_progress, &actions]);
        // Dismissing is in the menu, because there is a button for all of them.
        let buttons = Can::ALL.into_iter().filter(|can| *can != Can::Dismiss).map(|can| {
            let (icon, label, action) = can.describe(words);
            let button = icon_button(icon, label, action, Some(id));
            actions.append(&button);
            (can, button)
        });
        let buttons = buttons.collect();
        let root = gtk::ListBoxRow::builder().activatable(false).child(&content).build();

        let shown = Shown::default();
        set_context_menu(
            &root,
            glib::clone!(
                #[strong]
                shown,
                move || {
                    let menu = gio::Menu::new();
                    if let Some((transfer, text)) = &*shown.borrow() {
                        for can in Can::ALL.into_iter().filter(|can| can.applies(transfer, text.as_ref())) {
                            let (_, label, action) = can.describe(words);
                            add_to_menu(&menu, label, action, &transfer.id);
                        }
                    }
                    menu
                }
            ),
        );
        Self { root, state, title, message, summary, progress, detail, compare, remarks, buttons, shown, words }
    }

    fn update(&self, transfer: &Transfer, text: Option<&ReceivedText>) {
        if self.shown.borrow().as_ref().is_some_and(|(t, r)| t == transfer && r.as_ref() == text) {
            return;
        }
        let words = self.words;
        let is_running = is_running(transfer);
        let (icon, style) = match (transfer.status, transfer.direction) {
            (Status::Failed, _) => ("dialog-warning-symbolic", "error"),
            (Status::Cancelled, _) => ("action-unavailable-symbolic", ""),
            (Status::Queued, _) => ("document-open-recent-symbolic", ""),
            (status, Direction::Send) => ("go-up-symbolic", if status.is_over() { "success" } else { "accent" }),
            (status, Direction::Receive) => ("go-down-symbolic", if status.is_over() { "success" } else { "accent" }),
        };
        self.state.set_icon_name(Some(icon));
        self.state.set_css_classes(&["state", style]);

        self.title.set_visible(text.is_none());
        self.title.set_label(&words.content(transfer));
        self.message.set_visible(text.is_some());
        // Long ones take time to lay out, and only the beginning shows.
        let beginning = text.map(|text| text.text.chars().take(1000).collect::<String>());
        self.message.set_label(&beginning.unwrap_or_default());
        self.summary.set_label(&summary(words, transfer));
        self.progress.set_visible(is_running);
        self.progress.set_fraction(progress(transfer).unwrap_or(0.0));
        self.progress.update_property(&[Property::Label(words.status(transfer.status, transfer.direction))]);
        self.detail.set_visible(is_running && transfer.kind == TransferKind::Files);
        self.detail.set_label(&progress_words(words, transfer));

        let code = code(transfer).filter(|_| transfer.status == Status::Waiting);
        self.compare.set_visible(code.is_some());
        self.compare.set_label(&code.map(|code| words.transfer_compare(&spaced(code))).unwrap_or_default());
        let remarks = remarks(words, transfer);
        self.remarks.set_visible(!remarks.is_empty());
        self.remarks.set_label(&remarks);
        let style = if transfer.status == Status::Failed { "error" } else { "warning" };
        self.remarks.set_css_classes(&["caption", style]);

        for (can, button) in &self.buttons {
            button.set_visible(can.applies(transfer, text));
        }
        self.shown.replace(Some((transfer.clone(), text.cloned())));
    }
}

/// Not counting transfers that wait for an absent device.
pub fn is_running(transfer: &Transfer) -> bool {
    !transfer.status.is_over() && transfer.status != Status::Queued
}

/// Between 0 and 1, or none while nobody knows.
pub fn progress(transfer: &Transfer) -> Option<f64> {
    let (done, total) = match transfer.status {
        Status::Transferring | Status::Finishing if transfer.bytes_total > 0 => {
            (transfer.bytes_done, transfer.bytes_total)
        }
        Status::Transferring | Status::Finishing => (transfer.entries_done, transfer.entries_total),
        _ => return None,
    };
    (total > 0).then(|| (done as f64 / total as f64).min(1.0))
}

/// Like “To iPhone · Sent · 12 MB · 09:41”.
fn summary(words: Words, transfer: &Transfer) -> String {
    let mut parts = vec![words.peer(transfer), words.status(transfer.status, transfer.direction).to_owned()];
    if !is_running(transfer) && transfer.kind == TransferKind::Files {
        parts.push(format_bytes(transfer.bytes_total));
    }
    if transfer.status.is_over() {
        parts.extend(clock(transfer.created_at_ms));
    }
    parts.join(" · ")
}

/// Like “12 MB of 80 MB · 9 MB/s · 7 seconds left”.
fn progress_words(words: Words, transfer: &Transfer) -> String {
    let total = format_bytes(transfer.bytes_total);
    if transfer.status != Status::Transferring {
        return total;
    }
    let mut parts = vec![words.transfer_progress(&format_bytes(transfer.bytes_done), &total)];
    if transfer.bytes_per_sec > 0 {
        parts.push(words.transfer_rate(&format_bytes(transfer.bytes_per_sec)));
        let seconds = transfer.bytes_total.saturating_sub(transfer.bytes_done) / transfer.bytes_per_sec;
        parts.push(match seconds {
            0..60 => words.transfer_seconds_left(seconds.max(1)),
            60..3600 => words.transfer_minutes_left(seconds / 60),
            _ => words.transfer_hours_left(seconds / 3600),
        });
    }
    parts.join(" · ")
}

/// What a stranger's device has to show too.
fn code(transfer: &Transfer) -> Option<&str> {
    transfer.code.as_deref().filter(|code| !code.is_empty())
}

/// Everything that did not go as planned.
fn remarks(words: Words, transfer: &Transfer) -> String {
    let error = transfer.error.as_ref().map(|error| words.error(error.code).to_owned());
    let is_asking = transfer.direction == Direction::Send && transfer.status == Status::Waiting;
    let no_code = (is_asking && !transfer.trusted && code(transfer).is_none()).then(|| words.approval_no_code().into());
    let skipped = (transfer.skipped > 0).then(|| words.transfer_skipped(transfer.skipped));
    let rejected = (transfer.rejected > 0).then(|| words.transfer_rejected(transfer.rejected));
    [error, no_code, skipped, rejected].into_iter().flatten().collect::<Vec<_>>().join("\n")
}

/// The time, with the day unless it is today.
fn clock(at_ms: i64) -> Option<String> {
    let at = glib::DateTime::from_unix_local(at_ms / 1000).ok()?;
    let is_today = glib::DateTime::now_local().is_ok_and(|now| now.ymd() == at.ymd());
    at.format(if is_today { "%R" } else { "%x %R" }).ok().map(Into::into)
}

/// The address, if a message is nothing but a link to a website.
pub fn link(text: &str) -> Option<&str> {
    let text = text.trim();
    let uri = glib::Uri::parse(text, glib::UriFlags::NONE).ok()?;
    let is_website =
        matches!(uri.scheme().as_str(), "http" | "https") && uri.host().is_some_and(|host| !host.is_empty());
    (is_website && !text.contains(char::is_whitespace)).then_some(text)
}

#[cfg(test)]
pub mod tests {
    use nearlane_core::{ApiError, ErrorCode};

    use super::*;

    pub fn transfer(id: &str, status: Status) -> Transfer {
        Transfer {
            id: id.into(),
            direction: Direction::Send,
            kind: TransferKind::Files,
            peer_id: "2".into(),
            peer_name: "iPad".into(),
            trusted: true,
            status,
            error: None,
            items: vec!["a.txt".into()],
            entries_done: 0,
            entries_total: 1,
            bytes_done: 0,
            bytes_total: 80_000_000,
            bytes_per_sec: 0,
            rejected: 0,
            skipped: 0,
            saved: Vec::new(),
            code: None,
            can_retry: false,
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn progress_is_told_in_words() {
        let transfer =
            |status, bytes_done, bytes_per_sec| Transfer { bytes_done, bytes_per_sec, ..transfer("", status) };
        let words = |status, done, rate| progress_words(Words::En, &transfer(status, done, rate));
        assert_eq!(words(Status::Transferring, 12_000_000, 0), "12.0 MB of 80.0 MB");
        assert_eq!(
            words(Status::Transferring, 12_000_000, 68_000_000),
            "12.0 MB of 80.0 MB · 68.0 MB/s · 1 second left"
        );
        assert!(words(Status::Transferring, 0, 1_000_000).ends_with("1 minute left"));
        assert!(words(Status::Transferring, 0, 10_000).ends_with("2 hours left"));
        // More than announced, for example because a file has grown.
        assert!(words(Status::Transferring, 90_000_000, 1000).ends_with("1 second left"));
        assert_eq!(words(Status::Waiting, 0, 0), "80.0 MB");
        assert_eq!(progress(&transfer(Status::Transferring, 90_000_000, 0)), Some(1.0));
        assert_eq!(progress(&transfer(Status::Connecting, 0, 0)), None);
    }

    #[test]
    fn everything_that_went_wrong_is_told() {
        let mut transfer = transfer("", Status::Failed);
        assert_eq!(remarks(Words::En, &transfer), "");
        transfer.error = Some(ApiError::new(ErrorCode::Declined, "secret detail"));
        transfer.skipped = 1;
        let told = "Declined on the other device.\n1 item could not be read and was not sent";
        assert_eq!(remarks(Words::En, &transfer), told);
    }

    #[test]
    fn strangers_without_a_code_are_a_risk() {
        let mut transfer = Transfer { trusted: false, ..transfer("", Status::Waiting) };
        for missing in [None, Some(String::new())] {
            transfer.code = missing;
            assert_eq!(remarks(Words::En, &transfer), Words::En.approval_no_code());
        }
        transfer.code = Some("482917".into());
        assert_eq!(remarks(Words::En, &transfer), "");
        (transfer.code, transfer.trusted) = (None, true);
        assert_eq!(remarks(Words::En, &transfer), "");
    }

    #[test]
    fn only_links_to_websites_can_be_opened() {
        assert_eq!(link(" https://example.org/a?b=1#c\n"), Some("https://example.org/a?b=1#c"));
        for text in ["", "example.org", "file:///etc/passwd", "javascript:alert(1)", "https://", "https://a.org b"] {
            assert_eq!(link(text), None, "{text}");
        }
    }
}
