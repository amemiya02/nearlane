# Nearlane Shared Localization Catalog — English (en)
# Allowed Fluent subset: named placeholders and single numeric plural selectors.

app-name = Nearlane
app-tagline = Zero-account, offline near-field file transfer

# Trust modes & visibility
mode-fleet = My Fleet
mode-guest = Nearby Guest
mode-webportal = Web Portal
visibility-everyone = Everyone
visibility-fleet-only = Fleet Only
visibility-stealth = Stealth

# Device status
device-online = Online
device-offline-staged = Offline Staged
device-ios-open-required = Open Nearlane to receive
device-key-hardware = Hardware-backed key
device-key-software-warning = Software key fallback (no hardware keystore)

# Transfer states
transfer-status-offered = Waiting for acceptance
transfer-status-transferring = Transferring
transfer-status-verifying = Verifying integrity
transfer-status-syncing = Syncing to disk
transfer-status-completed = Completed
transfer-status-paused = Paused — resumable
transfer-status-queued = Queued for offline delivery
transfer-status-cancelled = Cancelled
transfer-status-failed = Failed
transfer-progress-summary = { $count ->
    [one] Sending { $count } item ({ $bytes }) to { $peer }
   *[other] Sending { $count } items ({ $bytes }) to { $peer }
}
transfer-receive-summary = { $count ->
    [one] Receiving { $count } item ({ $bytes }) from { $peer }
   *[other] Receiving { $count } items ({ $bytes }) from { $peer }
}
transfer-completed-report = { $committed ->
    [one] { $committed } item saved ({ $rejected } rejected, { $skipped } skipped)
   *[other] { $committed } items saved ({ $rejected } rejected, { $skipped } skipped)
}

# Guest notifications & verification
guest-offer-title = Incoming transfer from { $peer }
guest-offer-body = { $count ->
    [one] { $count } item, { $bytes }. Verification code: { $code }
   *[other] { $count } items, { $bytes }. Verification code: { $code }
}
guest-verify-warning = If you skip comparing the 6-digit verification code, active network interception is not prevented.
guest-executable-warning = This file has an executable extension ({ $ext }) and will remain quarantined.
guest-accept = Accept
guest-decline = Decline
guest-block = Block Device

# Pairing & Fleet roster
pair-title = Pair New Device
pair-qr-hint = Scan this QR code on another Nearlane device within { $seconds } seconds.
pair-sas-hint = Compare this 6-digit verification code on both devices: { $code }
pair-window-expired = Pairing window expired. Reopen pairing to try again.
pair-window-locked = Pairing closed after too many failed attempts.
fleet-member-added-title = New device added to My Fleet
fleet-member-added-body = { $device } was introduced by { $introducer }.
fleet-member-revoked-title = Device removed from My Fleet
fleet-member-revoked-body = { $device } has been revoked and can no longer connect automatically.

# Storage & error codes
err-insufficient-space = Not enough disk space on target volume (missing { $missing }).
err-file-too-large = A file exceeds the destination filesystem maximum file size limit.
err-declined = Transfer was declined by the receiver.
err-busy = Receiver is busy or rate-limited. Try again shortly.
err-protocol-version = Protocol version mismatch. Please update { $side } to the latest Nearlane version.
err-unauthorized = Device identity could not be verified.
err-quota-exceeded = Transfer exceeded safety limits and was stopped.
err-storage-io = Storage write or sync failed on the receiving volume.
err-path-rejected = File path was rejected for safety reasons.
err-source-changed = Queued source file changed or disappeared before delivery: { $name }
err-db-newer-version = Database was created by a newer version of Nearlane and cannot be opened by this version.
storage-non-native-warning = This destination does not support atomic commit or power-loss durability guarantees.

# Link Doctor
doctor-title = Link Doctor
doctor-path-active = Active path via { $iface } ({ $kind }) at { $rate }
doctor-no-peers = No nearby devices detected on local interfaces.
doctor-issue-ap-isolation = Devices may be on a network with client isolation enabled (guest Wi-Fi).
doctor-issue-firewall = Local firewall may be blocking UDP port { $port } or mDNS (UDP 5353).
doctor-issue-vpn = An active VPN interface may be intercepting local subnet routes.
doctor-issue-local-network-permission = Local Network permission has not been granted to Nearlane.
doctor-action-open-permission = Open Local Network Settings

# Web Portal & Phase 4 notices
webportal-security-banner = Guest Web Mode — lower security level (protects against passive sniffing only, not active attackers).
webportal-expires = One-time link expires in { $minutes } minutes or after one transfer.
localsend-guest-notice = LocalSend v2.1 compatibility handles transfers under Guest rules only.

# Actions & UI labels
action-send = Send
action-cancel = Cancel
action-retry = Retry
action-open-folder = Show in Folder
action-export-diag = Export Diagnostics Bundle
action-check-updates = Check for Updates
action-open-nearlane = Open Nearlane to continue transfer
a11y-drop-dock = Nearlane Drop Dock
a11y-peer-card = Target device { $peer }, status { $status }
