package app.nearlane.android

import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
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
    val hasExecutable: Boolean,
    val isPairingRequest: Boolean = false
)

data class FleetMemberUiModel(
    val spkiHex: String,
    val deviceName: String,
    val shortId: String
)

data class ReceivedTextUiModel(
    val transferIdHex: String,
    val peerName: String,
    val kind: String,
    val text: String,
    val timestampMs: Long
)

data class ActiveTransferUiModel(
    val transferIdHex: String,
    val direction: String,
    val peerName: String,
    val itemNames: List<String>,
    val status: String,
    val bytesTransferred: Long,
    val totalBytes: Long,
    val entriesCompleted: Long,
    val totalEntries: Long,
    val speedBytesPerSec: Long,
    val errorMessage: String?
) {
    val isActive: Boolean
        get() = status == "connecting" || status == "waiting_approval" || status == "transferring" || status == "committing"
}

data class ReceivedFileUiModel(
    val absolutePath: String,
    val relativePath: String,
    val name: String,
    val sizeBytes: Long,
    val modifiedMs: Long
)

data class UpdateInfoUi(
    val checking: Boolean = false,
    val checked: Boolean = false,
    val hasUpdate: Boolean = false,
    val currentVersion: String = "0.1.2",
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
    val recentTexts: List<ReceivedTextUiModel> = emptyList(),
    val transfers: List<ActiveTransferUiModel> = emptyList(),
    val receivedFiles: List<ReceivedFileUiModel> = emptyList(),
    val fleetCount: Int = 1,
    val fleetMembers: List<FleetMemberUiModel> = emptyList(),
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
    external fun nativePairRequest(handle: Long, targetAddr: String): String

    @JvmStatic
    external fun nativeFleetRevoke(handle: Long, spkiHex: String): String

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
        text: String,
        isClipboard: Boolean
    ): String

    @JvmStatic
    external fun nativeDismissText(
        handle: Long,
        transferIdHex: String
    )

    @JvmStatic
    external fun nativeDismissTransfer(
        handle: Long,
        transferIdHex: String
    )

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
                val mergedFleet = existing.isFleet || peer.isFleet
                val mergedSpki = existing.spkiHex ?: peer.spkiHex
                val base = if (!existingIsV4 && newIsV4) peer else existing
                mergedByKey[key] = base.copy(isFleet = mergedFleet, spkiHex = mergedSpki)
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
                    hasExecutable = o.optBoolean("has_executable", false),
                    isPairingRequest = o.optBoolean("is_pairing_request", false)
                )
            )
        }

        val selfSpki = obj.optString("spki_hash", "").lowercase()
        val fleetMembers = mutableListOf<FleetMemberUiModel>()
        val rawFleet = obj.optJSONArray("fleet_members") ?: JSONArray()
        for (i in 0 until rawFleet.length()) {
            val fm = rawFleet.optJSONObject(i) ?: continue
            val spki = fm.optString("spki_hash", "")
            if (spki.isBlank() || spki.lowercase() == selfSpki) continue
            fleetMembers.add(
                FleetMemberUiModel(
                    spkiHex = spki,
                    deviceName = fm.optString("device_name", "Nearlane").ifBlank { "Nearlane" },
                    shortId = spki.take(8)
                )
            )
        }

        val recentTexts = mutableListOf<ReceivedTextUiModel>()
        val rawTexts = obj.optJSONArray("recent_texts") ?: JSONArray()
        for (i in 0 until rawTexts.length()) {
            val t = rawTexts.optJSONObject(i) ?: continue
            recentTexts.add(
                ReceivedTextUiModel(
                    transferIdHex = t.optString("transfer_id_hex"),
                    peerName = t.optString("peer_name", "Peer"),
                    kind = t.optString("kind", "text"),
                    text = t.optString("text", ""),
                    timestampMs = t.optLong("timestamp_ms", 0L)
                )
            )
        }

        val transfers = mutableListOf<ActiveTransferUiModel>()
        val rawTransfers = obj.optJSONArray("transfers") ?: JSONArray()
        for (i in 0 until rawTransfers.length()) {
            val tr = rawTransfers.optJSONObject(i) ?: continue
            val namesArr = tr.optJSONArray("item_names") ?: JSONArray()
            val names = (0 until namesArr.length()).map { namesArr.optString(it) }
            val errRaw = tr.optString("error_message", "").takeIf { it.isNotBlank() && it != "null" }
            transfers.add(
                ActiveTransferUiModel(
                    transferIdHex = tr.optString("transfer_id_hex"),
                    direction = tr.optString("direction", "receive"),
                    peerName = tr.optString("peer_name", "Peer"),
                    itemNames = names,
                    status = tr.optString("status", "transferring"),
                    bytesTransferred = tr.optLong("bytes_transferred", 0L),
                    totalBytes = tr.optLong("total_bytes", 0L),
                    entriesCompleted = tr.optLong("entries_completed", 0L),
                    totalEntries = tr.optLong("total_entries", 0L),
                    speedBytesPerSec = tr.optLong("speed_bytes_per_sec", 0L),
                    errorMessage = errRaw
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
                fleetMembers = fleetMembers,
                peers = mergedByKey.values.toList(),
                guestOffers = offers,
                recentTexts = recentTexts,
                transfers = transfers
            )
        }
    }

    private val exportedLock = Any()

    /**
     * Refresh engine snapshot AND mirror newly received files from app-private receiveDir into
     * public Android `Download/Nearlane` / `Pictures/Nearlane` / `Movies/Nearlane` via MediaStore
     * (zero storage permissions needed on Android 11+ / API 30+).
     */
    fun refreshAndSyncReceived(context: Context) {
        refreshFromEngine()
        val recvPath = _state.value.receiveDir
        if (recvPath.isBlank()) return
        val recvDir = File(recvPath)
        if (!recvDir.isDirectory) return

        val collected = mutableListOf<ReceivedFileUiModel>()
        fun walk(dir: File, prefix: String, depth: Int) {
            if (depth > 12) return
            val children = dir.listFiles() ?: return
            for (child in children) {
                val name = child.name
                if (name.startsWith(".")) continue // skip staging dirs & hidden tmp files
                val rel = if (prefix.isEmpty()) name else "$prefix/$name"
                if (child.isDirectory) {
                    walk(child, rel, depth + 1)
                } else if (child.isFile) {
                    collected.add(
                        ReceivedFileUiModel(
                            absolutePath = child.absolutePath,
                            relativePath = rel,
                            name = name,
                            sizeBytes = child.length(),
                            modifiedMs = child.lastModified()
                        )
                    )
                }
            }
        }
        walk(recvDir, "", 0)
        collected.sortByDescending { it.modifiedMs }

        synchronized(exportedLock) {
            val manifestFile = File(context.filesDir, "exported_media_v1.txt")
            val exported = runCatching {
                if (manifestFile.exists()) manifestFile.readLines().toMutableSet() else mutableSetOf()
            }.getOrDefault(mutableSetOf())

            var changed = false
            for (item in collected) {
                val key = "${item.relativePath}|${item.sizeBytes}|${item.modifiedMs}"
                if (key in exported) continue
                if (exportFileToPublicMediaStore(context, File(item.absolutePath), item.relativePath)) {
                    exported.add(key)
                    changed = true
                }
            }
            if (changed) {
                runCatching {
                    manifestFile.writeText(exported.toList().takeLast(500).joinToString("\n"))
                }
            }
        }

        _state.update { it.copy(receivedFiles = collected.take(25)) }
    }

    private fun exportFileToPublicMediaStore(context: Context, file: File, relPath: String): Boolean {
        if (!file.isFile) return false
        val ext = file.extension.lowercase()
        val mime = if (ext == "apk") {
            "application/vnd.android.package-archive"
        } else {
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
        }
        val isImage = mime.startsWith("image/")
        val isVideo = mime.startsWith("video/")
        val parentRel = relPath.substringBeforeLast('/', "").trim('/')

        val collection: Uri
        val targetRelPath: String
        when {
            isImage && parentRel.isEmpty() -> {
                collection = MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
                targetRelPath = "${Environment.DIRECTORY_PICTURES}/Nearlane"
            }
            isVideo && parentRel.isEmpty() -> {
                collection = MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
                targetRelPath = "${Environment.DIRECTORY_MOVIES}/Nearlane"
            }
            else -> {
                collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
                targetRelPath = if (parentRel.isEmpty()) {
                    "${Environment.DIRECTORY_DOWNLOADS}/Nearlane"
                } else {
                    "${Environment.DIRECTORY_DOWNLOADS}/Nearlane/$parentRel"
                }
            }
        }

        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, file.name)
            put(MediaStore.MediaColumns.MIME_TYPE, mime)
            put(MediaStore.MediaColumns.RELATIVE_PATH, targetRelPath)
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val resolver = context.contentResolver
        return runCatching {
            val uri = resolver.insert(collection, values)
                ?: if (ext == "apk") {
                    // Fallback on OEM ROMs whose MediaStore rejects package-archive MIME inserts
                    values.put(MediaStore.MediaColumns.MIME_TYPE, "application/octet-stream")
                    resolver.insert(collection, values)
                } else {
                    null
                }
                ?: return false
            try {
                resolver.openOutputStream(uri)?.use { out ->
                    file.inputStream().use { input ->
                        input.copyTo(out, bufferSize = 64 * 1024)
                    }
                } ?: throw IllegalStateException("openOutputStream returned null")
                val done = ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }
                resolver.update(uri, done, null, null)
                true
            } catch (e: Exception) {
                resolver.delete(uri, null, null)
                false
            }
        }.getOrDefault(false)
    }

    /**
     * Materialize Android ContentProvider file/media URIs and DocumentTree folder URIs into
     * a temporary staging directory preserving filenames and full nested folder structure
     * so `nearlane-core` can stream them via QUIC mTLS 1.3 and clean them up immediately after.
     */
    fun stageUrisToTempPaths(
        context: Context,
        fileUris: List<Uri>,
        folderTreeUris: List<Uri> = emptyList()
    ): Pair<File, List<String>> {
        val dir = File(context.cacheDir, "nearlane-send-${System.currentTimeMillis()}")
        dir.mkdirs()
        val paths = mutableListOf<String>()
        val resolver = context.contentResolver
        for ((idx, uri) in fileUris.withIndex()) {
            val displayName = queryDisplayName(resolver, uri) ?: "file_$idx"
            val safeName = sanitizeFilename(displayName, "file_$idx")
            val outFile = uniqueFile(dir, safeName)
            runCatching {
                resolver.openInputStream(uri)?.use { input ->
                    FileOutputStream(outFile).use { output ->
                        input.copyTo(output, bufferSize = 64 * 1024)
                    }
                }
            }
            if (outFile.exists()) {
                paths.add(outFile.absolutePath)
            }
        }
        for ((idx, treeUri) in folderTreeUris.withIndex()) {
            val stagedFolder = stageDocumentTree(resolver, treeUri, dir, idx)
            if (stagedFolder != null && stagedFolder.exists()) {
                paths.add(stagedFolder.absolutePath)
            }
        }
        return dir to paths
    }

    fun resolveDisplayName(context: Context, uri: Uri, isTree: Boolean = false): String {
        val resolver = context.contentResolver
        if (isTree) {
            return runCatching {
                val rootId = DocumentsContract.getTreeDocumentId(uri)
                val docUri = DocumentsContract.buildDocumentUriUsingTree(uri, rootId)
                resolver.query(docUri, arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME), null, null, null)?.use { c ->
                    if (c.moveToFirst()) c.getString(0) else null
                } ?: rootId.substringAfterLast(':').substringAfterLast('/')
            }.getOrNull()?.ifBlank { null } ?: "folder"
        }
        return queryDisplayName(resolver, uri)?.ifBlank { null } ?: "file"
    }

    private fun stageDocumentTree(
        resolver: ContentResolver,
        treeUri: Uri,
        parentDir: File,
        fallbackIndex: Int
    ): File? {
        return runCatching {
            val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
            val rootDocUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, rootDocId)
            val rawRootName = resolver.query(
                rootDocUri,
                arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME),
                null,
                null,
                null
            )?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            } ?: rootDocId.substringAfterLast(':').substringAfterLast('/')
            val safeRoot = sanitizeFilename(rawRootName, "folder_$fallbackIndex")
            val destRoot = uniqueFile(parentDir, safeRoot)
            destRoot.mkdirs()
            copyDocumentChildren(resolver, treeUri, rootDocId, destRoot, depth = 0)
            destRoot
        }.getOrNull()
    }

    private fun copyDocumentChildren(
        resolver: ContentResolver,
        treeUri: Uri,
        parentDocId: String,
        destDir: File,
        depth: Int
    ) {
        if (depth > 32) return
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
        val projection = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE
        )
        resolver.query(childrenUri, projection, null, null, null)?.use { cursor ->
            val idCol = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
            val nameCol = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
            val mimeCol = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_MIME_TYPE)
            var counter = 0
            while (cursor.moveToNext()) {
                val childId = if (idCol >= 0) cursor.getString(idCol) else continue
                val childName = if (nameCol >= 0) cursor.getString(nameCol) else null
                val mime = if (mimeCol >= 0) cursor.getString(mimeCol) else ""
                val safeName = sanitizeFilename(childName ?: "item_$counter", "item_$counter")
                counter++
                if (mime == DocumentsContract.Document.MIME_TYPE_DIR) {
                    val subDir = File(destDir, safeName)
                    subDir.mkdirs()
                    copyDocumentChildren(resolver, treeUri, childId, subDir, depth + 1)
                } else {
                    val childDocUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, childId)
                    val outFile = uniqueFile(destDir, safeName)
                    runCatching {
                        resolver.openInputStream(childDocUri)?.use { input ->
                            FileOutputStream(outFile).use { output ->
                                input.copyTo(output, bufferSize = 64 * 1024)
                            }
                        }
                    }
                }
            }
        }
    }

    private fun sanitizeFilename(raw: String, fallback: String): String {
        val cleaned = raw.trim().replace(Regex("[/\\\\:*?\"<>|]"), "_")
        return if (cleaned.isEmpty() || cleaned == "." || cleaned == "..") fallback else cleaned
    }

    private fun uniqueFile(dir: File, name: String): File {
        var candidate = File(dir, name)
        if (!candidate.exists()) return candidate
        val dot = name.lastIndexOf('.')
        val stem = if (dot > 0) name.substring(0, dot) else name
        val ext = if (dot > 0) name.substring(dot) else ""
        var i = 1
        while (candidate.exists()) {
            candidate = File(dir, "${stem}_$i$ext")
            i++
        }
        return candidate
    }

    private fun queryDisplayName(resolver: ContentResolver, uri: Uri): String? {
        return runCatching {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        }.getOrNull() ?: uri.lastPathSegment
    }
}
