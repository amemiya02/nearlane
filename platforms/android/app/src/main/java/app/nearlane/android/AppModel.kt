package app.nearlane.android

import android.content.ClipData
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot as StateSnapshot
import androidx.core.content.edit
import java.io.File
import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

enum class Screen { Devices, Activity, Settings }

/** Which part of the devices to bring to the front where only one fits. */
enum class Pane { List, Device }

/** Everything the interface shows and does. The engine owns the truth, this follows it. */
class AppModel(
    private val app: Context,
    private val scope: CoroutineScope,
    private val callEngine: suspend (method: String, params: JsonObject) -> JsonElement = ::callEngine,
) {
    sealed interface Connection {
        data object Starting : Connection
        data object Running : Connection
        data class Failed(val code: String) : Connection
    }

    var connection by mutableStateOf<Connection>(Connection.Starting)
        private set
    var version by mutableStateOf("")
        private set
    var thisDevice by mutableStateOf<ThisDevice?>(null)
        private set
    var devices by mutableStateOf(emptyList<Device>())
        private set
    var approvals by mutableStateOf(emptyList<Approval>())
        private set
    var transfers by mutableStateOf(emptyList<Transfer>())
        private set
    var texts by mutableStateOf(emptyMap<String, ReceivedText>())
        private set
    var pairing by mutableStateOf(Pairing(null, null))
        private set

    val draft = Draft()
    var screen by mutableStateOf(Screen.Devices)
    /** Set to move there, for example after something was shared. The interface clears it. */
    var wantedPane by mutableStateOf<Pane?>(null)
    var showsPairing by mutableStateOf(false)
        private set
    /** What pairing was opened with. Every time counts as new, even with the same link. */
    class PairingStart(val link: String)
    var pairingStart by mutableStateOf(PairingStart(""))
        private set
    /** The user has agreed to pair with a device that asked, and wants to see how it goes. */
    private var expectsAttempt = false
    /** The error code of something the user asked for that did not work. */
    var failure by mutableStateOf<String?>(null)
    /** Whether the user can see the app. */
    var isVisible by mutableStateOf(false)

    /** Told about changes that people should hear about while they look elsewhere. */
    var onChange: ((before: List<Transfer>) -> Unit)? = null

    private val choices = app.getSharedPreferences("choices", Context.MODE_PRIVATE)
    private val outgoing = Outgoing(app, scope)

    private var recipientId by mutableStateOf(choices.getString("recipient", null))
    /** The id of the device that the draft goes to, at first the last one that was chosen. */
    var recipient: String?
        get() = recipientId
        set(value) {
            recipientId = value
            choices.edit { putString("recipient", value) }
        }

    private var receives by mutableStateOf(choices.getBoolean("receives", true))
    /** Whether to stay ready while the app is closed. */
    var receivesInBackground: Boolean
        get() = receives
        set(value) {
            receives = value
            choices.edit { putBoolean("receives", value) }
        }

    val recipientDevice get() = devices.find { it.id == recipient }
    /** The device whose composer is on the screen. Shortcuts send to no other. */
    var composedFor by mutableStateOf<String?>(null)

    /** The transfer to show next to a device. */
    fun activeTransfer(device: Device) = transfers.find { it.peerId == device.id && it.isRunning }

    // Following the engine

    private var following: Job? = null
    private val engineLock = Mutex()

    fun start() {
        if (following?.isActive == true) return
        connection = Connection.Starting
        following = scope.launch { follow() }
    }

    fun stop() {
        following?.cancel()
        // Nobody can answer them any more.
        approvals = emptyList()
        onChange?.invoke(transfers)
        // This also ends the request that `follow` still waits for.
        scope.launch { engineLock.withLock { withContext(Dispatchers.IO + NonCancellable) { NativeEngine.stop() } } }
    }

    private suspend fun follow() {
        var revision: Long? = null
        while (true) {
            try {
                if (revision == null) engineLock.withLock { startEngine(config()) }
                val reply = if (revision == null) callEngine("snapshot", json()) else callEngine("wait", json("revision" to revision))
                val snapshot = EngineJson.decodeFromJsonElement<Snapshot>(reply)
                revision = snapshot.revision
                show(snapshot)
            } catch (err: EngineException) {
                revision = null
                connection = Connection.Failed(err.code)
                delay(2_000)
            }
        }
    }

    private suspend fun config() = withContext(Dispatchers.IO) {
        // Files that the app made itself need no permission, not even in shared folders.
        val downloads = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "Nearlane")
        val own = File(app.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), "Nearlane")
        json(
            "data_dir" to File(app.filesDir, "nearlane"),
            "receive_dir" to if (downloads.isDirectory || downloads.mkdirs()) downloads else own,
            "device_name" to (Settings.Global.getString(app.contentResolver, Settings.Global.DEVICE_NAME) ?: Build.MODEL),
        )
    }

    internal fun show(snapshot: Snapshot) {
        val before = transfers
        connection = Connection.Running
        version = snapshot.version
        thisDevice = snapshot.thisDevice
        devices = snapshot.devices
        approvals = snapshot.approvals
        transfers = snapshot.transfers
        texts = snapshot.texts.associateBy { it.id }
        pairing = snapshot.pairing
        if (expectsAttempt && pairing.attempt != null) {
            expectsAttempt = false
            showsPairing = true
        }
        recipient?.let { chosen -> idAfterPairing(chosen, devices) }?.let { recipient = it }
        // Only as long as nobody was chosen. Devices come and go, but the user means the one they see.
        if (recipient == null && draft.isEmpty) recipient = devices.firstOrNull()?.id
        outgoing.clean(before, transfers)
        onChange?.invoke(before)
        // The service waits for changes, and without a window nobody else announces them.
        StateSnapshot.sendApplyNotifications()
    }

    // Asking the engine

    /** Asks the engine for something, and shows the reason if it does not work. */
    suspend fun ask(method: String, vararg params: Pair<String, Any>): JsonElement? =
        try {
            callEngine(method, json(*params))
        } catch (err: EngineException) {
            failure = err.code
            null
        }

    fun perform(method: String, vararg params: Pair<String, Any>) {
        scope.launch { ask(method, *params) }
    }

    /** For a transfer that may be gone by now, which is what the user wanted. */
    fun settle(method: String, id: String) {
        scope.launch { settleNow(method, json("id" to id)) }
    }

    private suspend fun settleNow(method: String, params: JsonObject): Boolean = try {
        callEngine(method, params)
        true
    } catch (err: EngineException) {
        if (err.code != "not_found") failure = err.code
        false
    }

    fun answer(id: String, accept: Boolean, block: Boolean = false) {
        // Notifications can outlive their question, and even the engine that asked it.
        val approval = approvals.find { it.id == id } ?: return
        scope.launch {
            if (accept && approval.kind == Approval.Kind.Pairing) {
                endFinishedPairing()
                expectsAttempt = true
            }
            if (!settleNow("answer", json("id" to id, "accept" to accept, "block" to block))) expectsAttempt = false
        }
    }

    // Pairing

    /** Joining the invitation of a link takes a tap, because any page can have links. */
    fun openPairing(link: String = "") {
        scope.launch {
            endFinishedPairing()
            pairingStart = PairingStart(link)
            showsPairing = true
        }
    }

    /** Pairs with a nearby device, by comparing a code. */
    fun requestPairing(device: String) {
        scope.launch {
            endFinishedPairing()
            showsPairing = true
            ask("pair_request", "to" to device)
        }
    }

    /** The engine keeps the outcome until then, and it would look like that of what comes next. */
    private suspend fun endFinishedPairing() {
        // The engine tells only a moment later.
        if (pairing.attempt?.isOver == true && ask("pair_cancel") != null) pairing = Pairing(null, null)
    }

    fun closePairing() {
        showsPairing = false
        pairingStart = PairingStart("")
        if (connection == Connection.Running) perform("pair_cancel")
    }

    // Sending

    fun add(sources: List<Uri>) {
        for (source in sources) {
            val file = DraftFile()
            draft.files += file
            file.job = scope.launch {
                try {
                    if (!outgoing.copy(source, file)) failure = "source_unreadable"
                } catch (err: IOException) {
                    remove(file)
                    failure = if (err.isStorageFull) "storage_failed" else "source_unreadable"
                }
            }
        }
    }

    /** Adds what was copied in another app. */
    fun paste(clip: ClipData) {
        val items = List(clip.itemCount, clip::getItemAt)
        add(items.mapNotNull { it.uri })
        items.filter { it.uri == null }.mapNotNull { it.text }.forEach(draft::write)
    }

    fun remove(file: DraftFile) {
        draft.files -= file
        outgoing.discard(file)
    }

    fun clearDraft() {
        draft.files.toList().forEach(::remove)
        draft.message.edit { replace(0, length, "") }
    }

    /** Sends the draft. What could not even be started returns to it, next to what was added meanwhile. */
    fun send(to: String) {
        if (!draft.isReady) return
        val files = draft.files.toList()
        val message = draft.message.text.toString()
        draft.files.clear()
        draft.message.edit { replace(0, length, "") }
        scope.launch {
            if (files.isNotEmpty()) {
                val started = ask("send", "to" to to, "paths" to files.mapNotNull { it.copy })
                if (started == null) draft.files.addAll(0, files)
                else outgoing.transferUses(started.jsonObject.getValue("id").jsonPrimitive.content, files)
            }
            if (message.isNotBlank() && ask("send_text", "to" to to, "text" to message.trim()) == null) draft.write(message)
        }
    }
}
