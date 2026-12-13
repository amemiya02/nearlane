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

data class UpdateInfoUi(
    val checking: Boolean = false,
    val checked: Boolean = false,
    val hasUpdate: Boolean = false,
    val currentVersion: String = "0.1.0",
    val latestVersion: String = "",
    val releaseUrl: String = "https://github.com/amemiya02/nearlane/releases/latest",
    val downloadUrl: String = "",
    val message: String = ""
)

data class NearlaneUiState(
    val running: Boolean = false,
    val nativeLoaded: Boolean = false,
    val deviceName: String = "",
    val deviceId: String = "",
    val listenPort: Int = 53318,
    val localIp: String = "",
    val visibility: String = "Everyone",
    val receiveDir: String = "",
    val peers: List<PeerUiModel> = emptyList(),
    val guestOffers: List<GuestOfferUiModel> = emptyList(),
    val fleetCount: Int = 1,
    val pairingUri: String = "",
    val statusBanner: String? = null,
    val busy: Boolean = false,
    val updateInfo: UpdateInfoUi = UpdateInfoUi()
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

    fun localAllIps(): Set<String> {
        return runCatching {
            NetworkInterface.getNetworkInterfaces()?.toList().orEmpty()
                .flatMap { it.inetAddresses.toList() }
                .mapNotNull { it.hostAddress?.substringBefore('%')?.lowercase() }
                .toSet()
        }.getOrDefault(emptySet())
    }

    private fun extractHostPort(addr: String): Pair<String, Int> {
        val trimmed = addr.trim()
        if (trimmed.startsWith("[")) {
            val close = trimmed.indexOf(']')
            if (close > 1) {
                val host = trimmed.substring(1, close).substringBefore('%').lowercase()
                val port = trimmed.substring(close + 1).removePrefix(":").toIntOrNull() ?: 0
                return host to port
            }
        }
        val idx = trimmed.lastIndexOf(':')
        return if (idx > 0) {
            trimmed.substring(0, idx).lowercase() to (trimmed.substring(idx + 1).toIntOrNull() ?: 0)
        } else {
            trimmed.lowercase() to 0
        }
    }

    private fun isLinkLocalV6(host: String): Boolean {
        val h = host.lowercase()
        return h.startsWith("fe80:") || h.startsWith("fe9") || h.startsWith("fea") || h.startsWith("feb")
    }

    fun checkForUpdatesManual(currentVersion: String) {
        _state.update {
            it.copy(
                updateInfo = it.updateInfo.copy(
                    checking = true,
                    currentVersion = currentVersion,
                    message = "正在检查 GitHub 最新版本…"
                )
            )
        }
        runCatching {
            val url = java.net.URL("https://api.github.com/repos/amemiya02/nearlane/releases/latest")
            val conn = (url.openConnection() as java.net.HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = 10000
                readTimeout = 10000
                setRequestProperty("Accept", "application/vnd.github+json")
                setRequestProperty("User-Agent", "Nearlane-Android/$currentVersion")
            }
            val code = conn.responseCode
            val body = (if (code in 200..299) conn.inputStream else conn.errorStream)
                ?.bufferedReader()?.use { it.readText() }.orEmpty()
            conn.disconnect()
            if (code !in 200..299) {
                throw IllegalStateException("HTTP $code")
            }
            val json = JSONObject(body)
            val tag = json.optString("tag_name", "").removePrefix("v").trim()
            val htmlUrl = json.optString("html_url", "https://github.com/amemiya02/nearlane/releases/latest")
            var apkUrl = ""
            val assets = json.optJSONArray("assets") ?: JSONArray()
            for (i in 0 until assets.length()) {
                val a = assets.optJSONObject(i) ?: continue
                val n = a.optString("name")
                if (n.endsWith(".apk", ignoreCase = true)) {
                    apkUrl = a.optString("browser_download_url", "")
                    break
                }
            }
            val newer = compareSemver(tag, currentVersion) > 0
            _state.update {
                it.copy(
                    updateInfo = UpdateInfoUi(
                        checking = false,
                        checked = true,
                        hasUpdate = newer,
                        currentVersion = currentVersion,
                        latestVersion = tag.ifEmpty { currentVersion },
                        releaseUrl = htmlUrl,
                        downloadUrl = apkUrl.ifEmpty { htmlUrl },
                        message = if (newer) "发现新版本 v$tag（当前 v$currentVersion）" else "当前已是最新版本（v$currentVersion）"
                    )
                )
            }
        }.onFailure { err ->
            _state.update {
                it.copy(
                    updateInfo = it.updateInfo.copy(
                        checking = false,
                        checked = true,
                        hasUpdate = false,
                        currentVersion = currentVersion,
                        message = "检查更新失败：${err.message ?: "网络不可达"}"
                    )
                )
            }
        }
    }

    private fun compareSemver(a: String, b: String): Int {
        val pa = a.removePrefix("v").split('.').map { it.takeWhile(Char::isDigit).toIntOrNull() ?: 0 }
        val pb = b.removePrefix("v").split('.').map { it.takeWhile(Char::isDigit).toIntOrNull() ?: 0 }
        val n = maxOf(pa.size, pb.size)
        for (i in 0 until n) {
            val va = pa.getOrElse(i) { 0 }
            val vb = pb.getOrElse(i) { 0 }
            if (va != vb) return va.compareTo(vb)
        }
        return 0
    }

    fun refreshFromEngine() {
        val handle = nativeHandle
        val localIp = localLanIpv4()
        val allLocalIps = localAllIps()
        if (handle == 0L || !NearlaneFfiBridge.isLoaded) {
            val onlyNsd = nsdPeers.values
                .filter {
                    val (h, _) = extractHostPort(it.address)
                    h !in allLocalIps && !isLinkLocalV6(h)
                }
                .sortedBy { it.name }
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
        val deviceId = obj.optString("device_id", "")
        val selfInstancePrefix = if (deviceId.length >= 8) "nl-${deviceId.take(8)}" else ""

        // Merge Rust mDNS peers + Android NsdManager peers deduplicated by device (preferring IPv4)
        val mergedByKey = LinkedHashMap<String, PeerUiModel>()

        fun considerPeer(peer: PeerUiModel) {
            val (host, pPort) = extractHostPort(peer.address)
            if (host.isEmpty() || pPort <= 0) return
            // Strictly filter out self across ALL local IPv4/IPv6 addresses & self instance ID
            if (pPort == port && (host in allLocalIps || host == "127.0.0.1" || host == "::1")) return
            if (selfInstancePrefix.isNotEmpty() && peer.id.lowercase().startsWith(selfInstancePrefix.lowercase())) return
            if (isLinkLocalV6(host)) return

            val key = "${peer.name.trim().lowercase()}:$pPort"
            val existing = mergedByKey[key]
            if (existing == null) {
                mergedByKey[key] = peer
            } else {
                val existingIsV4 = !existing.address.startsWith("[")
                val newIsV4 = !peer.address.startsWith("[")
                if (!existingIsV4 && newIsV4) {
                    mergedByKey[key] = peer
                }
            }
        }

        val rustPeers = obj.optJSONArray("peers") ?: JSONArray()
        for (i in 0 until rustPeers.length()) {
            val p = rustPeers.optJSONObject(i) ?: continue
            val addrs = p.optJSONArray("addresses") ?: JSONArray()
            val addr = (0 until addrs.length())
                .map { addrs.optString(it) }
                .firstOrNull { !it.startsWith("[fe80:", ignoreCase = true) }
                ?: addrs.optString(0)
            if (addr.isEmpty()) continue
            val name = p.optString("device_name").ifBlank { p.optString("instance_id", "Nearlane") }
            val spki = p.optString("known_spki_hash").ifBlank { null }
            considerPeer(
                PeerUiModel(
                    id = p.optString("instance_id", addr),
                    name = name,
                    address = addr,
                    isFleet = p.optBoolean("is_fleet_hint", false),
                    spkiHex = spki,
                    source = "mDNS"
                )
            )
        }

        for (np in nsdPeers.values) {
            considerPeer(np)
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
                deviceId = deviceId,
                listenPort = port,
                localIp = detectedIp,
                visibility = obj.optString("visibility", "Everyone"),
                receiveDir = obj.optString("receive_dir", ""),
                fleetCount = obj.optInt("fleet_count", 1),
                peers = mergedByKey.values.toList(),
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
