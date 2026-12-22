//! Making two devices trust each other.
//!
//! By scanning an invitation, which contains the key to expect and a secret that proves the scan.
//! Or by comparing a code on both screens, which differs if somebody sits in between. Each device
//! trusts the other only after its own user agreed.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use nearlane_identity::{
    FleetRoster, PairingWindow, QrPairingPayload, SpkiHash, TrustPolicy, now_unix_ms, sas_commitment,
};
use nearlane_proto::{
    ALPN_PAIR, MAX_CONTROL_FRAME_BYTES, PROTO_MAJOR, PROTO_MINOR, PairConfirm, PairHello, PairProof, WireFrame,
    cancel_reason, pair_mode, read_envelope,
};
use nearlane_transport::{
    CancelHandle, CancelSignal, TransportError, cancellation, local_addresses, peer_key, sas_code,
};
use serde_json::json;
use tokio::sync::watch;

use crate::api::{ApiError, ErrorCode, Invitation, Pairing, PairingAttempt, PairingStatus};
use crate::devices::{Target, label_fits};
use crate::engine::{Engine, clean_name};

/// For the other device to answer by itself.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// For people to compare codes.
const COMPARE_TIMEOUT: Duration = Duration::from_secs(90);
/// For the other device to notice that it is trusted.
const SETTLE_TIME: Duration = Duration::from_secs(1);
/// How a device says that it now trusts the other.
const PAIRED: &[u8] = b"paired";

#[derive(Default)]
pub(crate) struct PairingState {
    window: Option<(PairingWindow, i64)>,
    attempt: Option<Attempt>,
}

struct Attempt {
    number: u64,
    view: PairingAttempt,
    cancel: CancelHandle,
    confirmed: watch::Sender<bool>,
}

impl PairingState {
    pub fn view(&self) -> Pairing {
        let open = self.window.as_ref().filter(|(window, _)| window.is_open());
        Pairing {
            invitation: open.map(|(window, expires_at_ms)| Invitation {
                uri: window.payload.encode_uri(),
                expires_at_ms: *expires_at_ms,
            }),
            attempt: self.attempt.as_ref().map(|attempt| attempt.view.clone()),
        }
    }
}

/// Whom to pair with, and how to be sure it is them.
struct Route {
    name: String,
    addresses: Vec<SocketAddr>,
    label: String,
    invitation: Option<QrPairingPayload>,
}

/// Why this device says yes to another that asked.
#[derive(Clone, Copy, PartialEq)]
enum Consent {
    /// It has the secret of an invitation that a person opened.
    Invitation,
    /// It is an own device already, so nobody was asked.
    Own,
    /// A person compared the codes.
    Person,
}

struct Channel {
    connection: quinn::Connection,
    send: quinn::SendStream,
    recv: quinn::RecvStream,
}

impl Channel {
    async fn send(&mut self, frame: &WireFrame) -> Result<(), ApiError> {
        let sent = self.send.write_all(&frame.encode().map_err(TransportError::from)?).await;
        Ok(sent.map_err(TransportError::from)?)
    }

    async fn recv(&mut self, timeout: Duration) -> Result<WireFrame, ApiError> {
        let read = tokio::time::timeout(timeout, read_envelope(&mut self.recv, MAX_CONTROL_FRAME_BYTES)).await;
        match read.map_err(|_| ApiError::new(ErrorCode::TimedOut, "no answer"))?.map_err(TransportError::from)? {
            Some(raw) => Ok(WireFrame::decode(raw).map_err(TransportError::from)?),
            None => Err(ApiError::new(ErrorCode::ConnectionLost, "the other device ended pairing")),
        }
    }

    async fn recv_hello(&mut self) -> Result<PairHello, ApiError> {
        match self.recv(REPLY_TIMEOUT).await? {
            WireFrame::PairHello(hello) if hello.proto_major == PROTO_MAJOR => Ok(hello),
            WireFrame::PairHello(_) => Err(ApiError::new(ErrorCode::VersionMismatch, "different protocol version")),
            other => Err(unexpected(&other)),
        }
    }
}

fn unexpected(frame: &WireFrame) -> ApiError {
    ApiError::new(ErrorCode::Internal, format!("unexpected {} frame", frame.name()))
}

fn refused() -> ApiError {
    ApiError::new(ErrorCode::Declined, "the other device refused")
}

impl Engine {
    pub(crate) fn open_invitation(&self) -> Invitation {
        let port = self.port();
        let addresses = local_addresses().into_iter().map(|address| SocketAddr::from((address.ip, port))).collect();
        let window = PairingWindow::open(self.key.spki_hash(), addresses);
        let expires_at_ms = now_unix_ms() + window.ttl.as_millis() as i64;
        let uri = window.payload.encode_uri();
        self.update(|state| {
            state.pairing.window = Some((window, expires_at_ms));
            // The result of an earlier attempt would look like that of this invitation.
            let over = |attempt: &Attempt| matches!(attempt.view.status, PairingStatus::Paired | PairingStatus::Failed);
            state.pairing.attempt = state.pairing.attempt.take().filter(|attempt| !over(attempt));
        });
        Invitation { uri, expires_at_ms }
    }

    pub(crate) fn join_invitation(self: &Arc<Self>, uri: &str) -> Result<(), ApiError> {
        let invitation = QrPairingPayload::parse_uri(uri.trim()).map_err(|err| ApiError::invalid(err.to_string()))?;
        if invitation.spki_hash == self.key.spki_hash() {
            return Err(ApiError::invalid("this invitation is from this device"));
        }
        self.start_pairing(Route {
            name: String::new(),
            addresses: invitation.addr_hints.clone(),
            label: String::new(),
            invitation: Some(invitation),
        });
        Ok(())
    }

    pub(crate) fn request_pairing(self: &Arc<Self>, to: &str) -> Result<(), ApiError> {
        let target = match self.target(to)? {
            // Only remembered, so somebody else may have its address by now.
            Target::Own(device) if !self.is_nearby(&device) => Target::at_address(to).unwrap_or(Target::Own(device)),
            target => target,
        };
        match target {
            Target::Own(_) => Err(ApiError::invalid("already one of the user's own devices")),
            Target::Stranger { id, name, addresses } => {
                self.start_pairing(Route { name, addresses, label: id, invitation: None });
                Ok(())
            }
        }
    }

    pub(crate) fn confirm_pairing(&self) -> Result<(), ApiError> {
        self.update(|state| {
            let attempt = state.pairing.attempt.as_mut();
            let attempt = attempt.filter(|attempt| attempt.view.status == PairingStatus::Comparing);
            let attempt = attempt.ok_or_else(|| ApiError::not_found("code to confirm"))?;
            attempt.view.status = PairingStatus::Waiting;
            attempt.confirmed.send_replace(true);
            Ok(())
        })
    }

    pub(crate) fn cancel_pairing(&self) {
        self.update(|state| {
            state.pairing.window = None;
            if let Some(attempt) = state.pairing.attempt.take() {
                attempt.cancel.cancel(cancel_reason::USER_CANCELLED);
            }
        });
    }

    /// Show a new attempt, in place of any earlier one.
    fn show_attempt(&self, view: PairingAttempt) -> (u64, CancelSignal, watch::Receiver<bool>) {
        let ((cancel, cancelled), (confirmed, agreed)) = (cancellation(), watch::channel(false));
        let number = rand::random();
        self.update(|state| {
            if let Some(old) = state.pairing.attempt.replace(Attempt { number, view, cancel, confirmed }) {
                old.cancel.cancel(cancel_reason::USER_CANCELLED);
            }
        });
        (number, cancelled, agreed)
    }

    fn change_attempt(&self, number: u64, change: impl FnOnce(&mut PairingAttempt)) {
        self.update(|state| {
            if let Some(attempt) = state.pairing.attempt.as_mut().filter(|attempt| attempt.number == number) {
                change(&mut attempt.view);
            }
        });
    }

    fn finish_attempt(&self, number: u64, result: Result<(), ApiError>) {
        self.log.add("pairing", json!({ "error": result.as_ref().err().map(|err| err.code) }));
        self.change_attempt(number, |view| match result {
            Ok(()) => view.status = PairingStatus::Paired,
            Err(err) => (view.status, view.error) = (PairingStatus::Failed, Some(err)),
        });
    }

    fn start_pairing(self: &Arc<Self>, route: Route) {
        let view = PairingAttempt {
            peer_name: route.name.clone(),
            code: None,
            status: PairingStatus::Connecting,
            error: None,
        };
        let (number, cancelled, agreed) = self.show_attempt(view);
        self.spawn(|this| async move {
            tokio::select! {
                biased;
                // The other device notices that the connection is gone.
                _ = cancelled.cancelled() => {}
                result = this.pair(number, route, agreed) => this.finish_attempt(number, result),
            }
        });
    }

    async fn pair(
        self: &Arc<Self>,
        number: u64,
        route: Route,
        mut agreed: watch::Receiver<bool>,
    ) -> Result<(), ApiError> {
        let policy = match &route.invitation {
            Some(invitation) => TrustPolicy::PinExact(invitation.spki_hash),
            None => TrustPolicy::AcceptAnyP256,
        };
        let connection = self.dial(&route.addresses, &self.key, policy, ALPN_PAIR).await?;
        let (public_key, device) = peer_key(&connection)?;
        if device == self.key.spki_hash() || !label_fits(&route.label, &device) {
            return Err(TransportError::IdentityMismatch.into());
        }
        let is_blocked = || self.state.lock().blocked.contains(&device);
        let was_blocked = is_blocked();
        let (send, recv) = connection.open_bi().await.map_err(TransportError::from)?;
        let mut channel = Channel { connection: connection.clone(), send, recv };
        let mode = if route.invitation.is_some() { pair_mode::QR_PINNED } else { pair_mode::SAS_NUMERIC };
        let secret = rand::random();
        channel.send(&self.pair_hello(mode, sas_commitment(&secret))).await?;
        let hello = channel.recv_hello().await?;
        let peer_name = clean_name(&hello.device_name);
        let code = match &route.invitation {
            Some(_) => None,
            // Codes of versions up to 0.1.4 can be made to match by somebody in between.
            None if hello.sas == [0; 32] => {
                let detail = "the other device needs a newer version to pair by code";
                return Err(ApiError::new(ErrorCode::VersionMismatch, detail));
            }
            None => Some(sas_code(&channel.connection, &secret, &hello.sas)?),
        };
        self.change_attempt(number, |view| {
            view.peer_name.clone_from(&peer_name);
            view.status = if code.is_some() { PairingStatus::Comparing } else { PairingStatus::Waiting };
            view.code = code;
        });
        let one_time_token = route.invitation.as_ref().map_or([0; 16], |invitation| invitation.one_time_token);
        channel.send(&WireFrame::PairProof(PairProof { one_time_token, accepted: true, sas_reveal: secret })).await?;

        // The answer alone proves nothing: whoever sits in between could send it.
        let accepted = async {
            match channel.recv(COMPARE_TIMEOUT).await? {
                WireFrame::PairConfirm(confirm) if confirm.accepted => Ok(confirm),
                WireFrame::PairConfirm(_) => Err(refused()),
                other => Err(unexpected(&other)),
            }
        };
        // Only a yes counts. If the attempt is gone, waiting ends with an error.
        let confirmed = async {
            if route.invitation.is_some() {
                return Ok(());
            }
            let agreed = tokio::time::timeout(COMPARE_TIMEOUT, agreed.wait_for(|agreed| *agreed));
            tokio::select! {
                biased;
                // The other person cancelled, so only this side would trust the other.
                lost = connection.closed() => Err(TransportError::from(lost).into()),
                agreed = agreed => match agreed {
                    Ok(Ok(_)) => Ok(()),
                    _ => Err(ApiError::new(ErrorCode::PairingExpired, "nobody confirmed the code")),
                },
            }
        };
        let (PairConfirm { roster_update, presence_key, .. }, ()) = tokio::try_join!(accepted, confirmed)?;
        // If this person was first, nobody has looked since.
        if route.invitation.is_none() {
            if let Some(lost) = connection.close_reason() {
                return Err(TransportError::from(lost).into());
            }
            // Asking one that was blocked long ago is fine, blocking it meanwhile is a no.
            if is_blocked() && !was_blocked {
                return Err(refused());
            }
        }
        self.change_roster(|roster| {
            let had_others = roster.active_members().count() > 1;
            if let Some(update) = &roster_update {
                roster.apply_roster_update(update, Some(device));
            }
            roster.ensure_member(&self.key, public_key, peer_name.clone())?;
            if let Some(key) = &presence_key {
                roster.apply_presence_key_update(key, Some(device))?;
            }
            if had_others {
                // Two groups become one. Only a newer key is taken over by all of them.
                roster.rotate_presence_key(&self.key);
            }
            Ok(())
        })?;
        self.remember_as(device, peer_name, channel.connection.remote_address());
        channel.connection.close(0u32.into(), PAIRED);
        // Until now the other device took our list of devices for that of a stranger.
        self.spawn(|this| async move {
            tokio::time::sleep(SETTLE_TIME).await;
            this.state.lock().synced.remove(&device);
            this.sync_own_devices();
        });
        Ok(())
    }

    fn pair_hello(&self, mode: u16, sas: [u8; 32]) -> WireFrame {
        let device_name = self.name();
        WireFrame::PairHello(PairHello { proto_major: PROTO_MAJOR, proto_minor: PROTO_MINOR, mode, device_name, sas })
    }

    /// The side that was asked.
    pub(crate) async fn answer_pairing(
        self: &Arc<Self>,
        connection: quinn::Connection,
        public_key: Vec<u8>,
        device: SpkiHash,
    ) -> Result<(), TransportError> {
        let streams = tokio::time::timeout(REPLY_TIMEOUT, connection.accept_bi()).await;
        let Ok(Ok((send, recv))) = streams else { return Ok(()) };
        let mut channel = Channel { connection, send, recv };
        let Ok(hello) = channel.recv_hello().await else { return Ok(()) };
        // An invitation cannot be guessed, and gives up after three attempts.
        if hello.mode != pair_mode::QR_PINNED && !self.admit(&device) {
            channel.connection.close(1u32.into(), b"busy");
            return Ok(());
        }
        let peer_name = clean_name(&hello.device_name);
        let ours = rand::random();
        let proof = match channel.send(&self.pair_hello(hello.mode, ours)).await {
            Ok(()) => channel.recv(REPLY_TIMEOUT).await,
            Err(err) => Err(err),
        };
        let Ok(WireFrame::PairProof(proof)) = proof else { return Ok(()) };

        let consent = match hello.mode {
            pair_mode::QR_PINNED => self.update(|state| {
                let (window, _) = state.pairing.window.as_mut()?;
                window.verify_token(&proof.one_time_token).is_ok().then_some(Consent::Invitation)
            }),
            // Versions up to 0.1.4 commit to nothing, see `Hello::sas`.
            pair_mode::SAS_NUMERIC if sas_commitment(&proof.sas_reveal) == hello.sas => {
                let code = sas_code(&channel.connection, &proof.sas_reveal, &ours)?;
                let gone = channel.connection.clone();
                let withdrawn = async move { drop(gone.closed().await) };
                if self.is_own(&device) {
                    Some(Consent::Own)
                } else {
                    let asked = self.ask_about_pairing(device, peer_name.clone(), code, COMPARE_TIMEOUT, withdrawn);
                    asked.await.then_some(Consent::Person)
                }
            }
            _ => None,
        };
        let Some(consent) = consent else {
            let refusal = PairConfirm { accepted: false, roster_update: None, presence_key: None };
            let _ = channel.send(&WireFrame::PairConfirm(refusal)).await;
            let _ = channel.send.finish();
            let _ = tokio::time::timeout(REPLY_TIMEOUT, channel.connection.closed()).await;
            return Ok(());
        };
        let view =
            PairingAttempt { peer_name: peer_name.clone(), code: None, status: PairingStatus::Waiting, error: None };
        let (number, cancelled, _) = self.show_attempt(view);
        let result = tokio::select! {
            biased;
            _ = cancelled.cancelled() => return Ok(()),
            result = self.complete_pairing(&mut channel, public_key, device, peer_name, consent) => result,
        };
        self.finish_attempt(number, result);
        Ok(())
    }

    async fn complete_pairing(
        self: &Arc<Self>,
        channel: &mut Channel,
        public_key: Vec<u8>,
        device: SpkiHash,
        peer_name: String,
        consent: Consent,
    ) -> Result<(), ApiError> {
        // Whoever removes a device must not get it back because nobody was asked.
        let is_welcome = |roster: &FleetRoster| consent != Consent::Own || roster.is_trusted_member(&device);
        let introduction = {
            let mut roster = self.roster.read().clone();
            if !is_welcome(&roster) {
                return Err(refused());
            }
            roster.ensure_member(&self.key, public_key.clone(), peer_name.clone())?;
            let (update, key) = (roster.to_wire_update(), roster.current_presence_key_wire());
            PairConfirm { accepted: true, roster_update: Some(update), presence_key: Some(key) }
        };
        channel.send(&WireFrame::PairConfirm(introduction)).await?;
        let _ = channel.send.finish();
        // The other user may still find that the codes differ.
        let closed = tokio::time::timeout(COMPARE_TIMEOUT, channel.connection.closed()).await;
        match closed {
            Ok(quinn::ConnectionError::ApplicationClosed(close)) if close.reason == PAIRED => {}
            Ok(_) => return Err(refused()),
            Err(_) => return Err(ApiError::new(ErrorCode::PairingExpired, "nobody confirmed the code")),
        }
        if consent == Consent::Person && self.state.lock().blocked.contains(&device) {
            return Err(refused());
        }
        self.change_roster(|roster| {
            if !is_welcome(roster) {
                return Err(refused());
            }
            Ok(roster.ensure_member(&self.key, public_key, peer_name.clone())?)
        })?;
        self.remember_as(device, peer_name, channel.connection.remote_address());
        Ok(())
    }
}
