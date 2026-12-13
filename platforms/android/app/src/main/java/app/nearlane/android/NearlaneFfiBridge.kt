package app.nearlane.android

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.net.Inet4Address
import java.net.NetworkInterface
import java.util.concurrent.ConcurrentHashMap

data class PeerUiModel(
    val id: String,
    val name: String,
    val address: String,
    val isFleet: Boolean,
    val spkiHex: String?,
    val source: String
)

data class GuestOfferUiModel(
    val offerId: String,
    val peerName: String,
    val sasCode: String,
    val totalEntries: Long,
    val totalBytes: Long,
    val fileNames: List<String>,
    val hasExecutable: Boolean
)

data class NearlaneUiState(
    val running: Boolean = false,
    val nativeLoaded: Boolean = false,
    val deviceName: String = "",
    val listenPort: Int = 53318,
    val localIp: String = "",
    val visibility: String = "Everyone",
    val receiveDir: String = "",
    val peers: List<PeerUiModel> = emptyList(),
    val guestOffers: List<GuestOfferUiModel> = emptyList(),
    val fleetCount: Int = 1,
    val pairingUri: String = "",
    val statusBanner: String? = null,
    val busy: Boolean = false
)

/**
 * JNI bridge to the Rust `nearlane-ffi` native library (`libnearlane_ffi.so`) (§4.3, §7.2).
 */
object NearlaneFfiBridge {
    val isLoaded: Boolean = runCatching {
        System.loadLibrary("nearlane_ffi")
        true
    }.getOrDefault(false)

    @JvmStatic
    external fun nativeStart(
        dataDir: String,
        receiveDir: String,
        deviceName: String,
        enableMdns: Boolean
    ): Long

    @JvmStatic
    external fun nativeStop(handle: Long)

    @JvmStatic
    external fun nativeStatusJson(handle: Long): String

    @JvmStatic
    external fun nativeSetVisibility(handle: Long, mode: String): Boolean

    @JvmStatic
    external fun nativePairOpen(handle: Long): String

    @JvmStatic
    external fun nativePairJoin(handle: Long, qrUri: String, overrideAddr: String?): String

    @JvmStatic
    external fun nativeGuestRespond(
        handle: Long,
        offerId: String,
        accept: Boolean,
        blockPeer: Boolean
    ): Boolean

    @JvmStatic
    external fun nativeSendFiles(
        handle: Long,
        targetAddr: String,
        fleetSpkiHex: String?,
        pathsJson: String
    ): String

    @JvmStatic
    external fun nativeSendText(
        handle: Long,
        targetAddr: String,
        fleetSpkiHex: String?,
        text: String
    ): String

    fun detachFdOrNull(resolver: ContentResolver, uri: Uri): Int? {
        val pfd: ParcelFileDescriptor = resolver.openFileDescriptor(uri, "r") ?: return null
        return if (pfd.statSize >= 0) {
            pfd.detachFd()
        } else {
            pfd.close()
            null
        }
    }
}

/**
 * Shared process-wide engine controller merging Rust mDNS + Android native NsdManager peers.
 */
object NearlaneRuntime {
    @Volatile
    var nativeHandle: Long = 0L

    private val nsdPeers = ConcurrentHashMap<String, PeerUiModel>()
    private val _state = MutableStateFlow(
        NearlaneUiState(nativeLoaded = NearlaneFfiBridge.isLoaded)
    )
    val state: StateFlow<NearlaneUiState> = _state.asStateFlow()

    fun updateNsdPeer(key: String, peer: PeerUiModel) {
        nsdPeers[key] = peer
        refreshFromEngine()
    }

    fun removeNsdPeer(key: String) {
        nsdPeers.remove(key)
        refreshFromEngine()
    }

    fun clearNsdPeers() {
        nsdPeers.clear()
    }

    fun setBanner(msg: String?) {
        _state.update { it.copy(statusBanner = msg) }
    }

    fun setBusy(busy: Boolean) {
        _state.update { it.copy(busy = busy) }
    }

    fun setPairingUri(uri: String) {
        _state.update { it.copy(pairingUri = uri) }
    }

    fun localLanIpv4(): String {
        return runCatching {
            val interfaces = NetworkInterface.getNetworkInterfaces()?.toList().orEmpty()
            interfaces
                .filter { it.isUp && !it.isLoopback && !it.name.startsWith("tun") && !it.name.startsWith("ppp") }
                .flatMap { it.inetAddresses.toList() }
                .filterIsInstance<Inet4Address>()
                .firstOrNull { !it.isLoopbackAddress && it.isSiteLocalAddress }
                ?.hostAddress.orEmpty()
        }.getOrDefault("")
    }

    fun refreshFromEngine() {
        val handle = nativeHandle
        val localIp = localLanIpv4()
        if (handle == 0L || !NearlaneFfiBridge.isLoaded) {
            val onlyNsd = nsdPeers.values.sortedBy { it.name }
            _state.update {
                it.copy(
                    running = false,
                    nativeLoaded = NearlaneFfiBridge.isLoaded,
                    localIp = localIp,
                    peers = onlyNsd
                )
            }
            return
        }

        val raw = runCatching { NearlaneFfiBridge.nativeStatusJson(handle) }.getOrDefault("{}")
        val obj = runCatching { JSONObject(raw) }.getOrDefault(JSONObject())
        val running = obj.optBoolean("running", false)
        val port = obj.optInt("listen_port", 53318)
        val selfAddr = if (localIp.isNotEmpty()) "$localIp:$port" else ""

        // Merge Rust mDNS peers + Android NsdManager peers deduplicated by address
        val mergedByAddr = LinkedHashMap<String, PeerUiModel>()

        val rustPeers = obj.optJSONArray("peers") ?: JSONArray()
        for (i in 0 until rustPeers.length()) {
            val p = rustPeers.optJSONObject(i) ?: continue
            val addrs = p.optJSONArray("addresses") ?: JSONArray()
            val addr = if (addrs.length() > 0) addrs.optString(0) else ""
            if (addr.isEmpty() || addr == selfAddr) continue
            val name = p.optString("device_name").ifBlank { p.optString("instance_id", "Nearlane") }
            val spki = p.optString("known_spki_hash").ifBlank { null }
            mergedByAddr[addr] = PeerUiModel(
                id = p.optString("instance_id", addr),
                name = name,
                address = addr,
                isFleet = p.optBoolean("is_fleet_hint", false),
                spkiHex = spki,
                source = "mDNS"
            )
        }

        for (np in nsdPeers.values) {
            if (np.address.isEmpty() || np.address == selfAddr) continue
            mergedByAddr.putIfAbsent(np.address, np)
        }

        val offers = mutableListOf<GuestOfferUiModel>()
        val rawOffers = obj.optJSONArray("pending_guest_offers") ?: JSONArray()
        for (i in 0 until rawOffers.length()) {
            val o = rawOffers.optJSONObject(i) ?: continue
            val namesArr = o.optJSONArray("top_level_names") ?: JSONArray()
            val names = (0 until namesArr.length()).map { namesArr.optString(it) }
            offers.add(
                GuestOfferUiModel(
                    offerId = o.optString("offer_id"),
                    peerName = o.optString("peer_name", "Guest"),
                    sasCode = o.optString("sas_code", "------"),
                    totalEntries = o.optLong("total_entries", 0),
                    totalBytes = o.optLong("total_bytes", 0),
                    fileNames = names,
                    hasExecutable = o.optBoolean("has_executable", false)
                )
            )
        }

        // Prefer IPv4 reported by Rust interfaces if available
        var detectedIp = localIp
        if (detectedIp.isEmpty()) {
            val ifaces = obj.optJSONArray("interfaces") ?: JSONArray()
            for (i in 0 until ifaces.length()) {
                val iface = ifaces.optJSONObject(i) ?: continue
                val ip = iface.optString("ip")
                if (ip.contains('.') && !ip.startsWith("127.")) {
                    detectedIp = ip
                    break
                }
            }
        }

        _state.update {
            it.copy(
                running = running,
                nativeLoaded = true,
                deviceName = obj.optString("device_name", android.os.Build.MODEL ?: "Android"),
                listenPort = port,
                localIp = detectedIp,
                visibility = obj.optString("visibility", "Everyone"),
                receiveDir = obj.optString("receive_dir", ""),
                fleetCount = obj.optInt("fleet_count", 1),
                peers = mergedByAddr.values.toList(),
                guestOffers = offers
            )
        }
    }

    /**
     * Materialize Android ContentProvider URIs into a clean temporary directory preserving filenames
     * so `nearlane-core` can stream them via QUIC mTLS 1.3 and clean them up immediately after.
     */
    fun stageUrisToTempPaths(context: Context, uris: List<Uri>): Pair<File, List<String>> {
        val dir = File(context.cacheDir, "nearlane-send-${System.currentTimeMillis()}")
        dir.mkdirs()
        val paths = mutableListOf<String>()
        val resolver = context.contentResolver
        for ((idx, uri) in uris.withIndex()) {
            val displayName = queryDisplayName(resolver, uri) ?: "file_$idx"
            val safeName = displayName.replace(Regex("[/\\\\:*?\"<>|]"), "_")
            val outFile = File(dir, safeName)
            resolver.openInputStream(uri)?.use { input ->
                FileOutputStream(outFile).use { output ->
                    input.copyTo(output, bufferSize = 64 * 1024)
                }
            }
            if (outFile.exists()) {
                paths.add(outFile.absolutePath)
            }
        }
        return dir to paths
    }

    private fun queryDisplayName(resolver: ContentResolver, uri: Uri): String? {
        return runCatching {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        }.getOrNull() ?: uri.lastPathSegment
    }
}
