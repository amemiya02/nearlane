//! Receiving. The user's own devices deliver right away, everybody else needs the user's consent.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nearlane_identity::{SpkiHash, now_unix_ms};
use nearlane_proto::{
    ALPN_PAIR, Cancel, SessionOffer, WireFrame, cancel_reason, preview_kind, transfer_kind, verdict_code,
};
use nearlane_storage::{CommitReport, MetadataPolicy, ReceiveOptions, is_executable_filename};
use nearlane_transport::{
    CancelHandle, Destination, PeerLink, Received, TransportError, peer_key, receive_transfer, reject_offer,
};
use serde_json::json;
use tokio::sync::oneshot;
use tracing::debug;

use crate::api::{ApiError, Approval, ApprovalKind, Direction, ReceivedText, Status, Transfer, TransferKind};
use crate::engine::{Engine, Running, State, clean_name, discard};
use crate::store::Record;

const APPROVAL_TIMEOUT: Duration = Duration::from_secs(60);
/// A connection on which nothing is offered for this long is closed.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_APPROVALS: usize = 8;
const MAX_APPROVALS_PER_DEVICE: usize = 3;
const MAX_TEXTS: usize = 32;
/// Together. Every snapshot contains them.
const MAX_TEXT_BYTES: usize = 8 << 20;

/// What the user accepted from a stranger, who may resume it but not offer something else instead.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Consent {
    device: SpkiHash,
    offer: SessionOffer,
}

/// A question to the user, and the task that waits for the answer.
pub(crate) struct PendingApproval {
    pub approval: Approval,
    device: SpkiHash,
    reply: oneshot::Sender<bool>,
}

/// Limits how often unknown devices may cause a verification code. Without this, somebody between
/// two devices could try connections until one happens to show the same six digits on both.
pub(crate) struct Newcomers {
    allowance: f64,
    updated: Instant,
}

impl Default for Newcomers {
    fn default() -> Self {
        Self { allowance: Self::BURST, updated: Instant::now() }
    }
}

impl Newcomers {
    const BURST: f64 = 20.0;
    const PER_SECOND: f64 = 0.5;

    fn admit(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.updated).as_secs_f64();
        self.allowance = (self.allowance + elapsed * Self::PER_SECOND).min(Self::BURST);
        self.updated = now;
        let admitted = self.allowance >= 1.0;
        self.allowance -= f64::from(u8::from(admitted));
        admitted
    }
}

/// The user's decision about something a stranger wants.
enum Decision {
    Accepted,
    Refused(u16),
    /// The other side gave up before the user answered.
    Withdrawn,
}

impl Engine {
    pub(crate) async fn accept_connections(self: Arc<Self>) {
        while let Some(incoming) = self.endpoint.accept().await {
            self.spawn(|this| async move {
                if let Err(err) = this.serve(incoming).await {
                    debug!("connection ended: {err}");
                }
            });
        }
    }

    /// Whether an unknown device may cause a verification code now.
    pub(crate) fn admit(&self, device: &SpkiHash) -> bool {
        self.is_own(device) || self.newcomers.lock().admit(Instant::now())
    }

    async fn serve(self: &Arc<Self>, incoming: quinn::Incoming) -> Result<(), TransportError> {
        let connection = incoming.await?;
        let (public_key, device) = peer_key(&connection)?;
        let handshake =
            connection.handshake_data().and_then(|data| data.downcast::<quinn::crypto::rustls::HandshakeData>().ok());
        if handshake.and_then(|data| data.protocol).as_deref() == Some(ALPN_PAIR) {
            return self.answer_pairing(connection, public_key, device).await;
        }
        if !self.admit(&device) {
            connection.close(1u32.into(), b"busy");
            return Ok(());
        }
        let link = PeerLink::accept(connection, &self.name()).await?;
        if self.is_own(&device) {
            self.remember(&link);
        }
        while let Ok(Ok(frame)) = tokio::time::timeout(IDLE_TIMEOUT, link.recv()).await {
            match frame {
                WireFrame::SessionOffer(offer) => {
                    if !self.receive(&link, &offer).await {
                        break;
                    }
                }
                WireFrame::RosterUpdate(update) if self.is_own(&device) => {
                    let known = self.roster.read().clone();
                    let mut merged = known.clone();
                    merged.apply_roster_update(&update, None);
                    if merged != known {
                        let _ = self.change_roster(|roster| Ok(roster.apply_roster_update(&update, None)));
                    }
                }
                WireFrame::PresenceKeyUpdate(update) if self.is_own(&device) => {
                    let known = self.roster.read().clone();
                    if known.clone().apply_presence_key_update(&update, None).is_ok_and(|changed| changed) {
                        let _ = self.change_roster(|roster| Ok(roster.apply_presence_key_update(&update, None)?));
                    }
                }
                _ => {}
            }
        }
        link.close().await;
        Ok(())
    }

    /// Returns whether the link may offer more. Otherwise a stranger could ask again and again.
    async fn receive(self: &Arc<Self>, link: &PeerLink, offer: &SessionOffer) -> bool {
        let kind = match offer.kind {
            transfer_kind::FILE => TransferKind::Files,
            transfer_kind::TEXT | transfer_kind::CLIPBOARD => TransferKind::Text,
            _ => {
                let _ = reject_offer(link, offer, verdict_code::DECLINED, 0);
                return false;
            }
        };
        // Two devices could pick the same transfer id, by accident or on purpose.
        let key = blake3::hash(&[link.peer().0.as_slice(), &offer.transfer_id].concat());
        let staging_key: [u8; 16] = key.as_bytes()[..16].try_into().expect("a hash has 32 bytes");
        let id = hex::encode(staging_key);
        if kind == TransferKind::Files {
            tokio::select! {
                () = self.tidied(&id) => {}
                () = link.closed() => return false,
            }
        }

        let consent = Consent { device: link.peer(), offer: SessionOffer { sas_reveal: [0; 32], ..offer.clone() } };
        let known = {
            let state = &mut self.state.lock();
            stored_before(state, &id, offer).is_some() || state.consents.get(&id) == Some(&consent)
        };
        if !known && !self.is_own(&link.peer()) {
            match self.ask_about_offer(link, offer, kind).await {
                Decision::Accepted => drop(self.state.lock().consents.insert(id.clone(), consent.clone())),
                Decision::Refused(code) => {
                    let _ = reject_offer(link, offer, code, 0);
                    return false;
                }
                Decision::Withdrawn => return false,
            }
        }

        let (running, task) = Running::new();
        let mut changes = self.changes();
        let mut earlier: Option<CancelHandle> = None;
        let (trusted, stored) = loop {
            // The sender may have given up on this one too, and be back with another.
            if link.is_closed() {
                return false;
            }
            // All of this may change while an earlier connection comes to its end.
            let trusted = self.is_own(&link.peer());
            {
                let mut state = self.state.lock();
                if let Some(running) = state.running.get(&id) {
                    // The sender has given up on that connection, although it still looks alive here.
                    running.cancel.cancel(cancel_reason::SUPERSEDED);
                    earlier = Some(running.cancel.clone());
                } else if let Some(report) = stored_before(&mut state, &id, offer) {
                    break (trusted, Some(report));
                } else if earlier
                    .as_ref()
                    .is_some_and(|earlier| earlier.reason() == Some(cancel_reason::USER_CANCELLED))
                {
                    let cancel = Cancel { transfer_id: offer.transfer_id, reason: cancel_reason::USER_CANCELLED };
                    let _ = link.send(&WireFrame::Cancel(cancel));
                    return false;
                } else if !trusted
                    && (state.blocked.contains(&link.peer()) || state.consents.get(&id) != Some(&consent))
                {
                    let _ = reject_offer(link, offer, verdict_code::DECLINED, 0);
                    return false;
                } else if state.start(&id, running).is_err() {
                    return false;
                } else {
                    break (trusted, None);
                }
            }
            tokio::select! {
                _ = changes.changed() => {}
                () = link.closed() => {}
            }
        };
        if let Some(report) = stored {
            confirm(link, offer, report).await;
            return true;
        }
        self.follow(task.progress.subscribe());

        let transfer = Transfer {
            id: id.clone(),
            direction: Direction::Receive,
            kind,
            peer_id: link.peer().to_hex(),
            peer_name: clean_name(link.peer_name()),
            trusted,
            status: Status::Transferring,
            items: offer.top_level_names.iter().map(|name| clean_name(name)).collect(),
            entries_total: offer.total_entries,
            bytes_total: offer.total_bytes,
            ..Transfer::new(now_unix_ms())
        };
        let folder = (kind == TransferKind::Files).then(|| self.receive_dir());
        let record = Record { transfer, source: None, root: Some(offer.manifest_root), folder: folder.clone() };
        // Stored now, because after a crash it tells which folder to look into, and what for.
        let storing = folder.is_some().then(|| {
            let (this, record) = (Arc::clone(self), record.clone());
            tokio::task::spawn_blocking(move || this.store_transfer(&record))
        });
        let before = self.update(|state| match state.record(&id) {
            Some(existing) => Some(std::mem::replace(existing, record)),
            None => {
                state.transfers.push(record);
                None
            }
        });
        // The user picked another folder since. Nobody would look at what is left in the old one.
        if let Some(old) = before.and_then(|before| before.folder).filter(|old| Some(old) != folder.as_ref()) {
            let id = id.clone();
            let _ = tokio::task::spawn_blocking(move || discard(&old, &id)).await;
        }
        let destination = match folder {
            None => Destination::Text,
            Some(dest_root) => {
                let metadata = if trusted { MetadataPolicy::FLEET } else { MetadataPolicy::GUEST };
                let space_reserve_bytes = self.config.space_reserve_bytes;
                let options = ReceiveOptions { dest_root, metadata, space_reserve_bytes };
                Destination::Folder { staging_key, options }
            }
        };
        let result = receive_transfer(link, offer, destination, &task.progress, &task.cancelled).await;
        if let Some(storing) = storing {
            let _ = storing.await;
        }
        let unconfirmed = match &result {
            Ok(Received::Before(report)) => Some(report.clone()),
            _ => None,
        };
        self.finish_receiving(&id, result).await;
        if let Some(report) = unconfirmed {
            confirm(link, offer, report).await;
        }
        true
    }

    /// Wait until what the last run left is in its place, where this transfer goes and where it went
    /// before. Until then, it may be there already.
    async fn tidied(&self, id: &str) {
        let before = self.state.lock().record(id).and_then(|record| record.folder.clone());
        let folders = [Some(self.receive_dir()), before];
        let concerns = |left: &Vec<PathBuf>| left.iter().any(|folder| folders.iter().flatten().any(|f| f == folder));
        let _ = self.untidied.subscribe().wait_for(|left| !concerns(left)).await;
    }

    async fn finish_receiving(&self, id: &str, mut result: Result<Received, TransportError>) {
        if let Err(err) = &result {
            // The new connection carries on with the same transfer.
            let goes_on =
                matches!(err, TransportError::Cancelled { reason: cancel_reason::SUPERSEDED, by_peer: false });
            // But the user may have objected while it came to its end for another reason.
            let (is_cancelled, folder) = self.update(|state| {
                let reason = state.running.get(id).and_then(|running| running.cancel.reason());
                let is_cancelled = reason == Some(cancel_reason::USER_CANCELLED);
                if goes_on && !is_cancelled {
                    state.running.remove(id);
                }
                (is_cancelled, state.record(id).and_then(|record| record.folder.clone()))
            });
            if is_cancelled {
                if let Some(folder) = folder {
                    let id = id.to_owned();
                    let _ = tokio::task::spawn_blocking(move || discard(&folder, &id)).await;
                }
                result = Err(TransportError::Cancelled { reason: cancel_reason::USER_CANCELLED, by_peer: false });
            } else if goes_on {
                return;
            }
        }
        if matches!(&result, Ok(_) | Err(TransportError::Cancelled { reason: cancel_reason::USER_CANCELLED, .. })) {
            // Consent was for this one transfer.
            self.state.lock().consents.remove(id);
        }
        let mut text = None;
        self.end_transfer(id, |record| {
            let transfer = &mut record.transfer;
            transfer.bytes_per_sec = 0;
            match result {
                Ok(Received::Files(report) | Received::Before(report)) => set_stored(transfer, report),
                Ok(Received::Text(content)) => {
                    transfer.status = Status::Completed;
                    (transfer.bytes_done, transfer.entries_done) = (transfer.bytes_total, transfer.entries_total);
                    text = Some((transfer.peer_name.clone(), content));
                }
                Err(TransportError::Cancelled { reason: cancel_reason::USER_CANCELLED, by_peer: false }) => {
                    transfer.status = Status::Cancelled;
                }
                Err(err) => (transfer.status, transfer.error) = (Status::Failed, Some(ApiError::from(err))),
            }
        });
        if let Some((peer_name, text)) = text {
            let received = ReceivedText { id: id.to_owned(), peer_name, text, received_at_ms: now_unix_ms() };
            self.update(|state| {
                state.texts.push_front(received);
                state.texts.truncate(MAX_TEXTS);
                while state.texts.len() > 1 && state.texts.iter().map(|t| t.text.len()).sum::<usize>() > MAX_TEXT_BYTES
                {
                    state.texts.pop_back();
                }
            });
        }
        self.log_result("received", id);
    }

    async fn ask_about_offer(&self, link: &PeerLink, offer: &SessionOffer, kind: TransferKind) -> Decision {
        let Ok(code) = link.sas_code(Some(offer)) else { return Decision::Refused(verdict_code::DECLINED) };
        let preview = offer.preview.as_ref().filter(|preview| preview.kind == preview_kind::TEXT_SNIPPET);
        let approval = Approval {
            id: String::new(),
            kind: match kind {
                TransferKind::Files => ApprovalKind::Files,
                TransferKind::Text => ApprovalKind::Text,
            },
            peer_name: clean_name(link.peer_name()),
            code: code.unwrap_or_default(),
            items: offer.top_level_names.iter().map(|name| clean_name(name)).collect(),
            entries_total: offer.total_entries,
            bytes_total: offer.total_bytes,
            has_executable: offer.top_level_names.iter().any(|name| is_executable_filename(name)),
            text: preview.map(|preview| String::from_utf8_lossy(&preview.data).into_owned()),
            expires_at_ms: now_unix_ms() + APPROVAL_TIMEOUT.as_millis() as i64,
        };
        let withdrawn = async {
            loop {
                match link.recv().await {
                    Ok(WireFrame::Cancel(_) | WireFrame::Error(_)) | Err(_) => return,
                    Ok(_) => {}
                }
            }
        };
        self.ask(link.peer(), approval, APPROVAL_TIMEOUT, withdrawn).await
    }

    /// Ask the user, unless this device has asked too much already.
    async fn ask(
        &self,
        device: SpkiHash,
        mut approval: Approval,
        timeout: Duration,
        withdrawn: impl Future<Output = ()>,
    ) -> Decision {
        let (reply, answered) = oneshot::channel();
        let id = hex::encode(rand::random::<[u8; 8]>());
        approval.id.clone_from(&id);
        let refused = self.update(|state| {
            let theirs = state.approvals.iter().filter(|pending| pending.device == device).count();
            if state.blocked.contains(&device) {
                return Some(verdict_code::BLOCKED);
            }
            if theirs >= MAX_APPROVALS_PER_DEVICE || state.approvals.len() >= MAX_APPROVALS {
                return Some(verdict_code::RATE_LIMITED);
            }
            state.approvals.push(PendingApproval { approval, device, reply });
            None
        });
        if let Some(code) = refused {
            return Decision::Refused(code);
        }
        let decision = tokio::select! {
            answer = answered => match answer {
                Ok(true) => Decision::Accepted,
                _ => Decision::Refused(verdict_code::DECLINED),
            },
            () = withdrawn => Decision::Withdrawn,
            () = tokio::time::sleep(timeout) => Decision::Refused(verdict_code::DECLINED),
        };
        self.update(|state| state.approvals.retain(|pending| pending.approval.id != id));
        decision
    }

    /// Ask whether `device` may become one of the user's own.
    pub(crate) async fn ask_about_pairing(
        &self,
        device: SpkiHash,
        peer_name: String,
        code: String,
        timeout: Duration,
        withdrawn: impl Future<Output = ()>,
    ) -> bool {
        let approval = Approval {
            id: String::new(),
            kind: ApprovalKind::Pairing,
            peer_name,
            code,
            items: Vec::new(),
            entries_total: 0,
            bytes_total: 0,
            has_executable: false,
            text: None,
            expires_at_ms: now_unix_ms() + timeout.as_millis() as i64,
        };
        matches!(self.ask(device, approval, timeout, withdrawn).await, Decision::Accepted)
    }

    pub(crate) fn answer(&self, id: &str, accept: bool, block: bool) -> Result<(), ApiError> {
        let (pending, blocked) = self.update(|state| {
            let index = state.approvals.iter().position(|pending| pending.approval.id == id);
            let pending = state.approvals.remove(index.ok_or_else(|| ApiError::not_found("request"))?);
            if block && !accept {
                state.blocked.insert(pending.device);
                // Whoever waits for an answer to one of the others hears a no.
                state.approvals.retain(|other| other.device != pending.device);
                state.consents.retain(|_, consent| consent.device != pending.device);
                state.cancel_all_with(&[pending.device]);
            }
            Ok::<_, ApiError>((pending, state.blocked.clone()))
        })?;
        self.log.add("answered", json!({ "kind": pending.approval.kind, "accept": accept, "block": block }));
        let _ = pending.reply.send(accept);
        if block && !accept { self.store.save_blocked(&blocked) } else { Ok(()) }
    }
}

/// The result of the same transfer, if it was stored but the sender did not hear about it.
fn stored_before(state: &mut State, id: &str, offer: &SessionOffer) -> Option<CommitReport> {
    let record = state.record(id)?;
    let transfer = &record.transfer;
    let same = transfer.status == Status::Completed
        && record.root == Some(offer.manifest_root)
        && (transfer.entries_total, transfer.bytes_total) == (offer.total_entries, offer.total_bytes);
    same.then(|| CommitReport {
        committed_entries: transfer.entries_done,
        rejected_total: transfer.rejected,
        rejected: Vec::new(),
        saved: transfer.saved.clone(),
    })
}

/// Note that everything arrived and where it is.
pub(crate) fn set_stored(transfer: &mut Transfer, report: CommitReport) {
    (transfer.status, transfer.error) = (Status::Completed, None);
    (transfer.bytes_done, transfer.entries_done) = (transfer.bytes_total, report.committed_entries);
    (transfer.rejected, transfer.saved) = (report.rejected_total, report.saved);
}

/// Go through the motions for a sender that never learned that everything arrived.
async fn confirm(link: &PeerLink, offer: &SessionOffer, report: CommitReport) {
    let (_, task) = Running::new();
    let _ = receive_transfer(link, offer, Destination::AlreadyStored(report), &task.progress, &task.cancelled).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strangers_cannot_try_many_codes_but_are_not_locked_out() {
        let (mut newcomers, start) = (Newcomers::default(), Instant::now());
        let admitted = |newcomers: &mut Newcomers, from: u64, to: u64| {
            (from * 1000..to * 1000).filter(|ms| newcomers.admit(start + Duration::from_millis(*ms))).count()
        };
        // A thousand attempts a second, for as long as somebody compares codes.
        let during_pairing = admitted(&mut newcomers, 0, 90);
        assert!((60..=70).contains(&during_pairing), "{during_pairing}");
        assert!(newcomers.admit(start + Duration::from_secs(95)));
    }
}
