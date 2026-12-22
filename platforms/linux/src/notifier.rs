//! Tells about questions, arrivals and failures while the user looks elsewhere.

use adw::prelude::*;
use gtk::gio;
use nearlane_core::{Approval, Direction, Snapshot, Status, Transfer};
use nearlane_ipc::Words;

use crate::approvals;
use crate::widgets::spaced;

/// Show what is new since `before`. Withdraw questions that need no answer any more.
pub fn update(gtk: &adw::Application, words: Words, before: Option<&Snapshot>, now: &Snapshot, is_active: bool) {
    let asked = before.map_or(&[][..], |before| &before.approvals);
    for gone in asked.iter().filter(|old| now.approvals.iter().all(|approval| approval.id != old.id)) {
        gtk.withdraw_notification(&gone.id);
    }
    if is_active {
        return;
    }
    for approval in now.approvals.iter().filter(|new| asked.iter().all(|approval| approval.id != new.id)) {
        gtk.send_notification(Some(&approval.id), &question(words, approval));
    }
    // What was over before the app started is old news.
    let Some(before) = before else { return };
    for transfer in just_ended(&before.transfers, &now.transfers) {
        match (transfer.status, transfer.direction) {
            (Status::Completed, Direction::Receive) => {
                gtk.send_notification(Some(&transfer.id), &arrival(words, transfer, now));
            }
            (Status::Failed, _) => gtk.send_notification(Some(&transfer.id), &failure(words, transfer)),
            _ => {}
        }
    }
}

/// Short transfers may be over the first time they show up.
fn just_ended<'a>(before: &'a [Transfer], now: &'a [Transfer]) -> impl Iterator<Item = &'a Transfer> {
    now.iter().filter(|transfer| {
        let old = before.iter().find(|old| old.id == transfer.id);
        transfer.status.is_over() && old.is_none_or(|old| !old.status.is_over())
    })
}

fn question(words: Words, approval: &Approval) -> gio::Notification {
    let notification = notification(&approvals::title(words, approval), &question_body(words, approval));
    let id = approval.id.to_variant();
    notification.set_priority(gio::NotificationPriority::Urgent);
    // Programs deserve a look at the whole question, which a click opens.
    if !approval.has_executable {
        notification.add_button_with_target_value(words.action_accept(), "app.accept", Some(&id));
    }
    notification.add_button_with_target_value(words.action_decline(), "app.decline", Some(&id));
    notification
}

/// What the sender chose comes last, so that it cannot push the warnings out of sight.
fn question_body(words: Words, approval: &Approval) -> String {
    let code = match approval.code.as_str() {
        "" => words.approval_no_code().to_owned(),
        code => format!("{} {}", words.approval_code(), spaced(code)),
    };
    let programs = approval.has_executable.then(|| words.approval_programs().to_owned());
    let lines = [Some(code), programs, Some(approvals::about(words, approval))];
    lines.into_iter().flatten().collect::<Vec<_>>().join("\n")
}

fn arrival(words: Words, transfer: &Transfer, now: &Snapshot) -> gio::Notification {
    if let Some(text) = now.texts.iter().find(|text| text.id == transfer.id) {
        return notification(&words.notify_message(&transfer.peer_name), &text.text);
    }
    let count = transfer.items.len().max(1) as u64;
    let notification = notification(&words.notify_received(count, &transfer.peer_name), &words.content(transfer));
    if !transfer.saved.is_empty() {
        notification.set_default_action_and_target_value("app.reveal", Some(&transfer.id.to_variant()));
    }
    notification
}

fn failure(words: Words, transfer: &Transfer) -> gio::Notification {
    let reason = transfer.error.as_ref().map_or("", |error| words.error(error.code));
    let title = format!("{} · {}", words.peer(transfer), words.status(transfer.status, transfer.direction));
    notification(&title, &format!("{}\n{reason}", words.content(transfer)))
}

/// GLib passes the text on as it is, and some desktops take it for markup, with links and pictures.
fn notification(title: &str, body: &str) -> gio::Notification {
    let notification = gio::Notification::new(title);
    notification.set_body(Some(&body.replace('<', "‹")));
    notification.set_default_action("app.show");
    notification
}

#[cfg(test)]
mod tests {
    use nearlane_core::ApprovalKind;

    use super::*;

    #[test]
    fn questions_name_the_items_and_every_risk() {
        let mut approval = Approval {
            id: String::new(),
            kind: ApprovalKind::Files,
            peer_name: "Sam".into(),
            code: "482917".into(),
            items: vec!["a.txt".into(), "b.txt".into()],
            entries_total: 2,
            bytes_total: 1_000_000,
            has_executable: false,
            text: None,
            expires_at_ms: 0,
        };
        let words = Words::En;
        assert_eq!(question_body(words, &approval), "Code 482 917\na.txt and 1 more · 1.0 MB");
        (approval.code, approval.has_executable) = (String::new(), true);
        let expected = [words.approval_no_code(), words.approval_programs(), "a.txt and 1 more · 1.0 MB"];
        assert_eq!(question_body(words, &approval), expected.join("\n"));
    }

    #[test]
    fn short_transfers_are_not_missed_and_old_ones_not_repeated() {
        let transfers = |all: &[(&str, Status)]| -> Vec<Transfer> {
            all.iter().map(|(id, status)| crate::activity::tests::transfer(id, *status)).collect()
        };
        let before =
            transfers(&[("old", Status::Completed), ("running", Status::Transferring), ("waiting", Status::Queued)]);
        let now = transfers(&[
            ("short", Status::Completed),
            ("old", Status::Completed),
            ("running", Status::Failed),
            ("waiting", Status::Transferring),
        ]);
        let ended: Vec<_> = just_ended(&before, &now).map(|transfer| transfer.id.as_str()).collect();
        assert_eq!(ended, ["short", "running"]);
    }
}
