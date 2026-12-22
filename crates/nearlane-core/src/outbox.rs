//! Sending. Files for one of the user's own devices wait until it is back, across restarts.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use nearlane_identity::{SpkiHash, now_unix_ms};
use nearlane_proto::{SessionCommitAck, cancel_reason};
use nearlane_transport::{CancelSignal, OutgoingTransfer, TransferProgress, TransportError, send_transfer};
use serde_json::json;
use tokio::sync::watch;

use crate::api::{ApiError, ErrorCode, Status, Transfer, TransferKind};
use crate::devices::Target;
use crate::engine::{Engine, Running, State, Task, clean_name, closed};
use crate::store::{Record, Source};

/// A queued transfer is given up after this long.
pub(crate) const MAX_QUEUED_MS: i64 = 7 * 24 * 3600 * 1000;
const FIRST_RETRY: Duration = Duration::from_secs(5);
const LAST_RETRY: Duration = Duration::from_secs(10 * 60);

impl Engine {
    pub(crate) fn send_files(
        self: &Arc<Self>,
        to: &str,
        paths: Vec<PathBuf>,
        follow_symlinks: bool,
    ) -> Result<String, ApiError> {
        if paths.is_empty() {
            return Err(ApiError::new(ErrorCode::NothingToSend, "no files given"));
        }
        for path in &paths {
            if !path.is_absolute() {
                return Err(ApiError::invalid("files need absolute paths"));
            }
            path.metadata()
                .map_err(|err| ApiError::new(ErrorCode::SourceUnreadable, format!("{}: {err}", path.display())))?;
        }
        self.send(to, Source::Files { paths, follow_symlinks })
    }

    pub(crate) fn send_text(self: &Arc<Self>, to: &str, text: String) -> Result<String, ApiError> {
        if text.trim().is_empty() {
            return Err(ApiError::new(ErrorCode::NothingToSend, "the message is empty"));
        }
        self.send(to, Source::Text(text))
    }

    fn send(self: &Arc<Self>, to: &str, source: Source) -> Result<String, ApiError> {
        let target = self.target(to)?;
        let id = hex::encode(rand::random::<[u8; 16]>());
        let (kind, items) = match &source {
            Source::Files { paths, .. } => {
                let names = paths.iter().filter_map(|path| Some(path.file_name()?.to_string_lossy().into_owned()));
                (TransferKind::Files, names.take(nearlane_proto::MAX_TOP_LEVEL_NAMES).collect())
            }
            Source::Text(_) => (TransferKind::Text, Vec::new()),
        };
        let transfer = Transfer {
            id: id.clone(),
            kind,
            items,
            peer_id: target.id(),
            peer_name: self.name_of(&target),
            trusted: matches!(target, Target::Own(_)),
            can_retry: true,
            ..Transfer::new(now_unix_ms())
        };
        let record = Record { transfer, source: Some(source.clone()), root: None, folder: None };
        // Sending the same files again after a failure picks up where that left off.
        let same = |before: &&Record| {
            matches!(source, Source::Files { .. })
                && before.transfer.status != Status::Completed
                && before.transfer.peer_id == record.transfer.peer_id
                && before.source == record.source
        };
        let (running, task) = Running::new();
        let before = self.update(|state| {
            if let Some(before) = state.transfers.iter().find(same) {
                return Ok(Some(before.transfer.clone()));
            }
            state.start(&id, running)?;
            state.transfers.push(record.clone());
            Ok::<_, ApiError>(None)
        })?;
        if let Some(before) = before {
            if before.status.is_over()
                && let Err(err) = self.retry_transfer(&before.id)
                && !self.state.lock().running.contains_key(&before.id)
            {
                return Err(err);
            }
            return Ok(before.id);
        }
        if let Err(err) = self.store.save_transfer(&record) {
            self.update(|state| {
                state.running.remove(&id);
                state.transfers.retain(|record| record.transfer.id != id);
            });
            return Err(err);
        }
        self.start_sending(&id, target, source, task);
        Ok(id)
    }

    fn name_of(&self, target: &Target) -> String {
        match target {
            Target::Stranger { name, .. } => name.clone(),
            Target::Own(hash) => {
                let id = hash.to_hex();
                self.devices().into_iter().find(|device| device.id == id).map(|device| device.name).unwrap_or_default()
            }
        }
    }

    pub(crate) fn retry_transfer(self: &Arc<Self>, id: &str) -> Result<(), ApiError> {
        let find = |state: &mut State| {
            let record = state.record(id).ok_or_else(|| ApiError::not_found("transfer to repeat"))?;
            let source = record.source.clone().ok_or_else(|| ApiError::not_found("transfer to repeat"))?;
            Ok::<_, ApiError>((record.transfer.peer_id.clone(), source))
        };
        let (to, _) = find(&mut self.state.lock())?;
        let target = self.target(&to)?;
        let (running, task) = Running::new();
        let source = self.update(|state| {
            let (_, source) = find(state)?;
            state.start(id, running)?;
            Ok::<_, ApiError>(source)
        })?;
        self.change_transfer(id, true, |record| {
            let transfer = &mut record.transfer;
            (transfer.status, transfer.error, transfer.created_at_ms) = (Status::Queued, None, now_unix_ms());
        });
        self.start_sending(id, target, source, task);
        Ok(())
    }

    /// Continue what the last run could not finish.
    pub(crate) fn resume_queued(self: &Arc<Self>) {
        let queued: Vec<_> = {
            let state = self.state.lock();
            let open = state.transfers.iter().filter(|record| !record.transfer.status.is_over());
            open.map(|record| (record.transfer.id.clone(), record.transfer.peer_id.clone())).collect()
        };
        for (id, peer) in queued {
            let own = SpkiHash::from_hex(&peer).ok().filter(|hash| self.is_own(hash));
            let source = self.state.lock().record(&id).and_then(|record| record.source.clone());
            let (running, task) = Running::new();
            match own.zip(source).filter(|_| self.state.lock().start(&id, running).is_ok()) {
                Some((hash, source)) => self.start_sending(&id, Target::Own(hash), source, task),
                None => self.change_transfer(&id, true, |record| {
                    record.transfer.status = Status::Failed;
                    record.transfer.error = Some(closed());
                }),
            }
        }
    }

    pub(crate) fn cancel_transfer(&self, id: &str) -> Result<(), ApiError> {
        let state = self.state.lock();
        let running = state.running.get(id).ok_or_else(|| ApiError::not_found("running transfer"))?;
        running.cancel.cancel(cancel_reason::USER_CANCELLED);
        Ok(())
    }

    fn start_sending(self: &Arc<Self>, id: &str, target: Target, source: Source, task: Task) {
        let Task { cancelled, progress } = task;
        self.follow(progress.subscribe());
        let id = id.to_owned();
        // Not `spawn`: shutting down cancels transfers and waits for them.
        let this = Arc::clone(self);
        tokio::spawn(async move { this.deliver(id, target, source, progress, cancelled).await });
    }

    async fn deliver(
        self: Arc<Self>,
        id: String,
        target: Target,
        source: Source,
        progress: watch::Sender<TransferProgress>,
        cancel: CancelSignal,
    ) {
        let mut failures = 0;
        let queued_at = self.state.lock().record(&id).map_or(0, |record| record.transfer.created_at_ms);
        let result = loop {
            if now_unix_ms() - queued_at > MAX_QUEUED_MS {
                break Err(TransportError::Unreachable("the device was not there for a week".into()));
            }
            let before = progress.borrow().bytes_done;
            let result = self.attempt(&id, &target, &source, &progress, &cancel).await;
            let Err(err) = &result else { break result };
            let Target::Own(device) = &target else { break result };
            if matches!(source, Source::Text(_)) || !may_succeed_later(err) {
                break result;
            }
            // It may not have seen the latest list of devices after all.
            self.state.lock().synced.remove(device);
            let error = ApiError::from(err);
            self.log.add("send_waits", json!({ "id": id[..8], "error": error.code, "failures": failures }));
            self.change_transfer(&id, true, |record| {
                (record.transfer.status, record.transfer.error) = (Status::Queued, Some(error));
            });
            failures = if progress.borrow().bytes_done > before { 0 } else { failures + 1 };
            tokio::select! {
                () = self.worth_another_try(device, failures) => {}
                reason = cancel.cancelled() => break Err(TransportError::Cancelled { reason, by_peer: false }),
            }
        };
        self.finish_sending(&id, result);
    }

    /// Wait until the device comes back, or a while if it is there but does not answer.
    async fn worth_another_try(&self, device: &SpkiHash, failures: u32) {
        let mut changes = self.changes();
        let comes_back = async {
            while self.is_nearby(device) && changes.changed().await.is_ok() {}
            while !self.is_nearby(device) && changes.changed().await.is_ok() {}
        };
        let delay = FIRST_RETRY.saturating_mul(3u32.saturating_pow(failures.saturating_sub(1))).min(LAST_RETRY);
        let _ = tokio::time::timeout(delay, comes_back).await;
    }

    async fn attempt(
        &self,
        id: &str,
        target: &Target,
        source: &Source,
        progress: &watch::Sender<TransferProgress>,
        cancel: &CancelSignal,
    ) -> Result<SessionCommitAck, TransportError> {
        let mut transfer_id = [0; 16];
        hex::decode_to_slice(id, &mut transfer_id).map_err(|_| TransportError::NothingToSend)?;
        let prepare = async {
            let slot = match source {
                Source::Files { .. } => self.send_slots.acquire().await.ok(),
                Source::Text(_) => None,
            };
            self.change_transfer(id, false, |record| {
                (record.transfer.status, record.transfer.error) = (Status::Connecting, None);
            });
            let source = source.clone();
            let read = tokio::task::spawn_blocking(move || match source {
                Source::Files { paths, follow_symlinks } => {
                    OutgoingTransfer::files(transfer_id, &paths, follow_symlinks)
                }
                Source::Text(text) => OutgoingTransfer::text(transfer_id, text),
            });
            let mut outgoing = read.await.map_err(|err| TransportError::Io(std::io::Error::other(err)))??;
            self.change_transfer(id, false, |record| {
                let transfer = &mut record.transfer;
                if transfer.kind == TransferKind::Files {
                    transfer.items = outgoing.top_level_names().to_vec();
                }
                (transfer.entries_total, transfer.bytes_total) = (outgoing.total_entries(), outgoing.total_bytes());
                transfer.skipped = outgoing.skipped().total();
            });
            let link = self.connect(target).await?;
            if link.peer_is_old() {
                outgoing.bind_id_to_contents()?;
            }
            Ok::<_, TransportError>((slot, Arc::new(outgoing), link))
        };
        let (_slot, outgoing, link) = tokio::select! {
            biased;
            reason = cancel.cancelled() => return Err(TransportError::Cancelled { reason, by_peer: false }),
            ready = prepare => ready?,
        };
        progress.send_replace(TransferProgress::default());
        self.change_transfer(id, false, |record| {
            record.transfer.status = Status::Transferring;
            let stranger = matches!(target, Target::Stranger { .. });
            record.transfer.code = link.sas_code(None).ok().flatten().filter(|_| stranger);
            let name = clean_name(link.peer_name());
            if !name.is_empty() {
                record.transfer.peer_name = name;
            }
        });
        let result = send_transfer(&link, outgoing, progress, cancel).await;
        link.close().await;
        result
    }

    fn finish_sending(&self, id: &str, result: Result<SessionCommitAck, TransportError>) {
        self.end_transfer(id, |record| {
            let transfer = &mut record.transfer;
            transfer.bytes_per_sec = 0;
            transfer.error = None;
            match &result {
                Ok(ack) => {
                    transfer.status = Status::Completed;
                    (transfer.bytes_done, transfer.entries_done) = (transfer.bytes_total, ack.committed_entries);
                    transfer.rejected = ack.rejected_total;
                    transfer.can_retry = false;
                    // Repeating it is a new transfer.
                    record.source = None;
                }
                Err(TransportError::Cancelled { reason: cancel_reason::USER_CANCELLED, by_peer: false }) => {
                    transfer.status = Status::Cancelled;
                }
                // Continues at the next start.
                Err(TransportError::Cancelled { by_peer: false, .. }) => transfer.status = Status::Queued,
                Err(err) => (transfer.status, transfer.error) = (Status::Failed, Some(err.into())),
            }
        });
        self.log_result("sent", id);
    }

    pub(crate) fn log_result(&self, event: &str, id: &str) {
        let transfer = self.state.lock().record(id).map(|record| record.transfer.clone());
        if let Some(t) = transfer {
            let fields = json!({
                "id": id[..8], "direction": t.direction, "status": t.status, "error": t.error.map(|err| err.code),
                "entries": t.entries_total, "bytes": t.bytes_total, "ms": now_unix_ms() - t.created_at_ms,
            });
            self.log.add(event, fields);
        }
    }
}

/// Whether the same transfer may work once the device is back or less busy.
fn may_succeed_later(err: &TransportError) -> bool {
    let waiting_helps = [
        ErrorCode::Unreachable,
        ErrorCode::ConnectionLost,
        ErrorCode::TimedOut,
        ErrorCode::IdentityMismatch,
        ErrorCode::Busy,
    ];
    let own_decision = matches!(err, TransportError::Cancelled { by_peer: false, .. });
    !own_decision && waiting_helps.contains(&ApiError::from(err).code)
}
