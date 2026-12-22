@file:OptIn(ExperimentalSerializationApi::class)

package app.nearlane.android

import androidx.compose.runtime.Immutable
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNamingStrategy
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.encodeToJsonElement

/** The engine in `crates/nearlane-ffi`. It speaks JSON, and every call blocks. */
object NativeEngine {
    init {
        System.loadLibrary("nearlane_ffi")
    }

    @JvmStatic external fun start(config: String): String
    @JvmStatic external fun call(request: String): String
    @JvmStatic external fun stop()
}

/** The reason why the engine could not do something, in words by [errorWords]. */
class EngineException(val code: String, detail: String) : Exception("$code: $detail")

val EngineJson = Json {
    ignoreUnknownKeys = true
    namingStrategy = JsonNamingStrategy.SnakeCase
}

fun json(vararg values: Pair<String, Any>): JsonObject = buildJsonObject {
    for ((key, value) in values) {
        put(
            key,
            when (value) {
                is Boolean -> JsonPrimitive(value)
                is Number -> JsonPrimitive(value)
                is List<*> -> buildJsonArray { value.forEach { add(JsonPrimitive(it.toString())) } }
                is Visibility -> EngineJson.encodeToJsonElement(value)
                else -> JsonPrimitive(value.toString())
            },
        )
    }
}

suspend fun startEngine(config: JsonObject) {
    withContext(Dispatchers.IO) { result(NativeEngine.start(config.toString())) }
}

suspend fun callEngine(method: String, params: JsonObject): JsonElement = withContext(Dispatchers.IO) {
    val request = if (params.isEmpty()) json("method" to method) else JsonObject(json("method" to method) + ("params" to params))
    result(NativeEngine.call(request.toString()))
}

internal fun result(reply: String): JsonElement {
    val answer = EngineJson.decodeFromString<Reply>(reply)
    if (answer.error != null) throw EngineException(answer.error.code, answer.error.detail)
    return answer.ok
}

@Serializable
private class Reply(val ok: JsonElement = JsonNull, val error: Problem? = null)

// What the engine tells, as in crates/nearlane-core/src/api.rs.

@Serializable
data class Snapshot(
    val revision: Long,
    val version: String,
    val thisDevice: ThisDevice,
    val devices: List<Device>,
    val approvals: List<Approval>,
    val transfers: List<Transfer>,
    val texts: List<ReceivedText>,
    val pairing: Pairing,
)

@Immutable
@Serializable
data class Problem(val code: String, val detail: String)

@Immutable
@Serializable
data class ThisDevice(
    val name: String,
    val visibility: Visibility,
    val receiveDir: String,
    val port: Int,
    val addresses: List<Address>,
    val vpnActive: Boolean,
    val discoveryError: Problem?,
)

@Serializable
data class Address(val ip: String)

@Serializable
enum class Visibility {
    @SerialName("everyone") Everyone,
    @SerialName("fleet_only") FleetOnly,
    @SerialName("stealth") Stealth,
}

/** One of the user's own devices if [trusted], otherwise somebody nearby. */
@Immutable
@Serializable
data class Device(val id: String, val name: String, val trusted: Boolean, val online: Boolean)

/**
 * The id of the [chosen] device after it was paired. A nearby device has only the beginning of its
 * id, like `nl-0123abcd`, and pairing reveals the rest.
 */
fun idAfterPairing(chosen: String, devices: List<Device>): String? {
    val start = Regex("nl-([0-9a-f]{8})( .*)?", RegexOption.IGNORE_CASE).matchEntire(chosen)?.groupValues?.get(1) ?: return null
    return devices.filter { it.trusted && it.id.startsWith(start, ignoreCase = true) }.singleOrNull()?.id
}

@Immutable
@Serializable
data class Approval(
    val id: String,
    val kind: Kind,
    val peerName: String,
    val code: String,
    val items: List<String>,
    val entriesTotal: Long,
    val bytesTotal: Long,
    val hasExecutable: Boolean,
    val text: String?,
    val expiresAtMs: Long,
) {
    @Serializable
    enum class Kind {
        @SerialName("files") Files,
        @SerialName("text") Text,
        @SerialName("pairing") Pairing,
    }
}

@Immutable
@Serializable
data class Transfer(
    val id: String,
    val direction: Direction,
    val kind: Kind,
    val peerId: String,
    val peerName: String,
    val trusted: Boolean,
    val status: Status,
    val error: Problem?,
    val items: List<String>,
    val entriesDone: Long,
    val entriesTotal: Long,
    val bytesDone: Long,
    val bytesTotal: Long,
    val bytesPerSec: Long,
    val rejected: Long,
    val skipped: Long,
    val saved: List<String>,
    val code: String?,
    val canRetry: Boolean,
    val createdAtMs: Long,
) {
    @Serializable
    enum class Direction {
        @SerialName("send") Send,
        @SerialName("receive") Receive,
    }

    @Serializable
    enum class Kind {
        @SerialName("files") Files,
        @SerialName("text") Text,
    }

    @Serializable
    enum class Status {
        @SerialName("queued") Queued,
        @SerialName("connecting") Connecting,
        @SerialName("waiting") Waiting,
        @SerialName("transferring") Transferring,
        @SerialName("finishing") Finishing,
        @SerialName("completed") Completed,
        @SerialName("failed") Failed,
        @SerialName("cancelled") Cancelled,
    }

    val isOver get() = status in setOf(Status.Completed, Status.Failed, Status.Cancelled)

    /** Whether a stranger is asked without a code that would show who they are. */
    val lacksCode get() = direction == Direction.Send && status == Status.Waiting && !trusted && code.isNullOrEmpty()

    /** Not counting transfers that wait for an absent device. */
    val isRunning get() = !isOver && status != Status.Queued

    /** Between 0 and 1, or null while nobody knows. */
    val progress: Float?
        get() = when {
            status != Status.Transferring && status != Status.Finishing -> null
            bytesTotal > 0 -> (bytesDone.toFloat() / bytesTotal).coerceIn(0f, 1f)
            entriesTotal > 0 -> (entriesDone.toFloat() / entriesTotal).coerceIn(0f, 1f)
            else -> null
        }

    val secondsLeft: Long?
        get() = if (status == Status.Transferring && bytesPerSec > 0) (bytesTotal - bytesDone).coerceAtLeast(0) / bytesPerSec else null
}

/** The message of the transfer with the same [id]. */
@Immutable
@Serializable
data class ReceivedText(val id: String, val text: String)

@Immutable
@Serializable
data class Pairing(val invitation: Invitation?, val attempt: Attempt?) {
    @Immutable
    @Serializable
    data class Invitation(val uri: String, val expiresAtMs: Long)

    @Immutable
    @Serializable
    data class Attempt(val peerName: String, val code: String?, val status: Status, val error: Problem?) {
        val isOver get() = status == Status.Paired || status == Status.Failed
    }

    @Serializable
    enum class Status {
        @SerialName("connecting") Connecting,
        @SerialName("comparing") Comparing,
        @SerialName("waiting") Waiting,
        @SerialName("paired") Paired,
        @SerialName("failed") Failed,
    }
}
