# Every word Nearlane shows, in English. See i18n/STYLE.md.
# `cargo xtask i18n export` turns this into code for each platform.

app-name = Nearlane

# Actions
action-accept = Accept
action-back = Back
action-cancel = Cancel
action-change = Change…
action-clear-finished = Clear Finished
action-close = Close
action-copy = Copy
action-copied = Copied
action-decline = Decline
action-dismiss = Dismiss
action-done = Done
action-open = Open
action-quit = Quit Nearlane
action-remove = Remove
action-retry = Try Again
action-send = Send
action-settings = Settings
action-share = Share
action-show-in-folder = Show in Folder
action-show-received = Show Received Files

# Devices
devices = Devices
devices-mine = My Devices
devices-mine-none = Pair your other devices to send without asking.
devices-nearby = Nearby
devices-nearby-none = Looking for devices…
devices-nearby-hint = Open Nearlane on another device in the same network.
device-online = Online
device-offline = Offline
device-offline-hint = Files are sent as soon as { $name } is back.
device-pair = Pair…
device-remove = Remove…
device-remove-title = Remove { $name }?
device-remove-body = It will have to ask before sending you anything, on all your devices.

# Composing
compose-to = To { $name }
compose-choose = Choose a device to send to
compose-choose-hint = Select a device, then drop files or write a message.
compose-drop = Drop files or folders here
compose-drop-on = Drop to send to { $name }
compose-add-files = Files
compose-add-folder = Folder
compose-add-photos = Photos
compose-paste = Paste
compose-message = Write a message
compose-remove = Remove { $name }

# Transfers
activity = Activity
activity-none = Nothing sent or received yet
activity-none-hint = Transfers and messages will show up here.
items = { $count ->
    [one] { $count } item
   *[other] { $count } items
}
items-more = { $count ->
    [one] { $name } and { $count } more
   *[other] { $name } and { $count } more
}
transfer-message = Message
transfer-from = From { $name }
transfer-to = To { $name }
transfer-progress = { $done } of { $total }
transfer-rate = { $size }/s
transfer-seconds-left = { $count ->
    [one] { $count } second left
   *[other] { $count } seconds left
}
transfer-minutes-left = { $count ->
    [one] { $count } minute left
   *[other] { $count } minutes left
}
transfer-hours-left = { $count ->
    [one] { $count } hour left
   *[other] { $count } hours left
}
transfer-skipped = { $count ->
    [one] { $count } item could not be read and was not sent
   *[other] { $count } items could not be read and were not sent
}
transfer-rejected = { $count ->
    [one] { $count } item could not be saved
   *[other] { $count } items could not be saved
}
transfer-compare = The other device should show { $code }

# What a transfer is doing
status-queued = Waiting for the device
status-connecting = Connecting…
status-waiting = Waiting to be accepted
status-sending = Sending
status-receiving = Receiving
status-finishing = Saving…
status-sent = Sent
status-received = Received
status-failed = Failed
status-cancelled = Cancelled

# Questions
approval-files = { $count ->
    [one] { $name } wants to send { $count } item
   *[other] { $name } wants to send { $count } items
}
approval-text = { $name } wants to send a message
approval-pairing = { $name } wants to pair
approval-pairing-body = Paired devices send each other files without asking. Accept only your own devices.
approval-code = Code
approval-code-hint = Both devices must show this code. If not, someone is in between.
approval-no-code = There is no code to compare, because the other device runs an older version of Nearlane. Someone could be in between.
approval-programs = Contains programs. Accept only if you trust the sender.
approval-decline-block = Decline and Block

# Notifications
notify-received = { $count ->
    [one] { $count } item from { $name }
   *[other] { $count } items from { $name }
}
notify-message = Message from { $name }
notify-ready = Ready to receive
notify-channel-requests = Requests
notify-channel-transfers = Transfers

# Pairing
pair-title = Pair a Device
pair-intro = Paired devices send each other files without asking, and later if one is away.
pair-show = Show Code
pair-show-hint = Scan this with Nearlane on your other device.
pair-expired = This code is no longer valid.
pair-renew = New Code
pair-copy-link = Copy Link
pair-enter = Enter Link
pair-enter-hint = Paste the link from your other device, or type its address.
pair-enter-field = Link or address
pair-scan = Scan Code
pair-scan-hint = Point the camera at the code on your other device.
pair-camera-denied = Nearlane may not use the camera. Allow it in Settings, or paste the link.
pair-start = Pair
pair-compare = Is { $name } showing the same code?
pair-compare-match = Codes Match
pair-compare-differ = They Differ
pair-connecting = Connecting…
pair-waiting = Confirm on { $name }
pair-done = { $name } is now one of your devices.

# Settings
settings = Settings
settings-name = Name
settings-name-hint = What other devices call this one.
settings-folder = Save received files to
settings-visibility = Who can find this device
visibility-everyone = Everyone Nearby
visibility-fleet-only = Only My Devices
visibility-stealth = Nobody
visibility-stealth-hint = You can still send to others.
settings-login = Open at login
settings-login-hint = Keeps this device ready to receive.
settings-background = Receive while closed
settings-background-hint = A notification shows while this device is ready.
settings-address = Address
settings-report = Export Report…
settings-report-hint = For bug reports. Contains no names, contents or addresses.
settings-report-saved = Report saved
settings-version = Version { $version }

# Things that keep devices apart
problem-network = No network. Connect to the same Wi-Fi or cable as your other devices.
problem-vpn = A VPN is active. It may hide nearby devices.
problem-engine = Nearlane stopped working in the background.
problem-engine-restart = Restart

# Sharing from other apps
share-title = Send with Nearlane
share-open = Open Nearlane to send.

# Why something did not work. Named after the codes of the engine.
error-invalid-request = That does not work here.
error-not-found = The device is not nearby any more.
error-not-running = Nearlane is not running in the background.
error-newer-data = The data was written by a newer version. Update Nearlane.
error-already-running = Nearlane is already running.
error-not-permitted = Nearlane may not use the local network. Allow it in Settings.
error-discovery-failed = Nearby devices cannot be found. Type an address instead.
error-unreachable = The device does not answer. It may be asleep or behind a firewall.
error-connection-lost = The connection was lost.
error-timed-out = The other device stopped answering.
error-identity-mismatch = A different device answered at this address.
error-version-mismatch = The versions do not fit together. Update Nearlane on both devices.
error-declined = Declined on the other device.
error-busy = The other device is busy.
error-blocked = The other device does not accept anything from here.
error-cancelled-by-peer = Stopped on the other device.
error-insufficient-space = Not enough space on the receiving device.
error-file-too-large = A file is too large for the receiving disk.
error-storage-failed = The files could not be saved.
error-source-changed = A file changed while it was being sent.
error-source-unreadable = A file cannot be read. It may have been moved or deleted.
error-nothing-to-send = There is nothing to send.
error-text-too-long = The message is too long. Send it as a file.
error-pairing-expired = Nobody confirmed in time.
error-internal = Something unexpected went wrong.
