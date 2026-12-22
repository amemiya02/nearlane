//! What the engine reports, in words.

use nearlane_core::{Direction, ErrorCode, Status, Transfer, TransferKind, Visibility};

use crate::Words;

impl Words {
    /// The language that `chosen` or else the environment asks for.
    pub fn detect(chosen: Option<&str>) -> Self {
        let from_environment = || {
            let variables = ["NEARLANE_LANG", "LC_ALL", "LC_MESSAGES", "LANG"].iter();
            variables.filter_map(|name| std::env::var(name).ok()).find(|value| !value.is_empty())
        };
        let language = chosen.map(str::to_owned).or_else(from_environment).unwrap_or_default();
        if language.to_ascii_lowercase().starts_with("zh") { Self::ZhHans } else { Self::En }
    }

    pub fn error(self, code: ErrorCode) -> &'static str {
        match code {
            ErrorCode::InvalidRequest => self.error_invalid_request(),
            ErrorCode::NotPermitted => self.error_not_permitted(),
            ErrorCode::DiscoveryFailed => self.error_discovery_failed(),
            ErrorCode::NotFound => self.error_not_found(),
            ErrorCode::NotRunning => self.error_not_running(),
            ErrorCode::NewerData => self.error_newer_data(),
            ErrorCode::AlreadyRunning => self.error_already_running(),
            ErrorCode::Unreachable => self.error_unreachable(),
            ErrorCode::ConnectionLost => self.error_connection_lost(),
            ErrorCode::TimedOut => self.error_timed_out(),
            ErrorCode::IdentityMismatch => self.error_identity_mismatch(),
            ErrorCode::VersionMismatch => self.error_version_mismatch(),
            ErrorCode::Declined => self.error_declined(),
            ErrorCode::Busy => self.error_busy(),
            ErrorCode::Blocked => self.error_blocked(),
            ErrorCode::CancelledByPeer => self.error_cancelled_by_peer(),
            ErrorCode::InsufficientSpace => self.error_insufficient_space(),
            ErrorCode::FileTooLarge => self.error_file_too_large(),
            ErrorCode::StorageFailed => self.error_storage_failed(),
            ErrorCode::SourceChanged => self.error_source_changed(),
            ErrorCode::SourceUnreadable => self.error_source_unreadable(),
            ErrorCode::NothingToSend => self.error_nothing_to_send(),
            ErrorCode::TextTooLong => self.error_text_too_long(),
            ErrorCode::PairingExpired => self.error_pairing_expired(),
            ErrorCode::Internal => self.error_internal(),
        }
    }

    pub fn status(self, status: Status, direction: Direction) -> &'static str {
        match (status, direction) {
            (Status::Queued, _) => self.status_queued(),
            (Status::Connecting, _) => self.status_connecting(),
            (Status::Waiting, _) => self.status_waiting(),
            (Status::Transferring, Direction::Send) => self.status_sending(),
            (Status::Transferring, Direction::Receive) => self.status_receiving(),
            (Status::Finishing, _) => self.status_finishing(),
            (Status::Completed, Direction::Send) => self.status_sent(),
            (Status::Completed, Direction::Receive) => self.status_received(),
            (Status::Failed, _) => self.status_failed(),
            (Status::Cancelled, _) => self.status_cancelled(),
        }
    }

    pub fn visibility(self, visibility: Visibility) -> &'static str {
        match visibility {
            Visibility::Everyone => self.visibility_everyone(),
            Visibility::FleetOnly => self.visibility_fleet_only(),
            Visibility::Stealth => self.visibility_stealth(),
        }
    }

    /// What is being transferred, in one line.
    pub fn content(self, transfer: &Transfer) -> String {
        match (transfer.kind, &transfer.items[..]) {
            (TransferKind::Text, _) => self.transfer_message().to_owned(),
            (TransferKind::Files, [name]) => name.clone(),
            (TransferKind::Files, [name, more @ ..]) => self.items_more(more.len() as u64, name),
            (TransferKind::Files, []) => self.items(transfer.entries_total),
        }
    }

    pub fn peer(self, transfer: &Transfer) -> String {
        match transfer.direction {
            Direction::Send => self.transfer_to(&transfer.peer_name),
            Direction::Receive => self.transfer_from(&transfer.peer_name),
        }
    }
}

/// Decimal units, like the file managers of all systems but Windows.
pub fn format_bytes(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["kB", "MB", "GB", "TB"] {
        if value < 999.5 {
            break;
        }
        value /= 1000.0;
        unit = next;
    }
    let decimals = usize::from(unit != "B" && value < 99.95);
    format!("{value:.decimals$} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_short_and_never_round_up_to_a_thousand() {
        let sizes = [(0, "0 B"), (999, "999 B"), (1500, "1.5 kB"), (999_900, "1.0 MB"), (123_456_789, "123 MB")];
        for (bytes, text) in sizes {
            assert_eq!(format_bytes(bytes), text);
        }
    }

    #[test]
    fn the_language_can_be_chosen() {
        assert_eq!(Words::detect(Some("zh_CN.UTF-8")), Words::ZhHans);
        assert_eq!(Words::detect(Some("de")), Words::En);
    }
}
