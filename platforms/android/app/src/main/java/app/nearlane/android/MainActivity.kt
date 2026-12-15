package app.nearlane.android

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.webkit.MimeTypeMap
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID
import java.util.concurrent.Executors

sealed class AndroidStagedPayload {
    data class FileUri(val uri: Uri) : AndroidStagedPayload()
    data class FolderTree(val treeUri: Uri) : AndroidStagedPayload()
    data class MediaUri(val uri: Uri) : AndroidStagedPayload()
    data class TextSnippet(val text: String, val isClipboard: Boolean) : AndroidStagedPayload()
}

data class AndroidStagedEntry(
    val id: String = UUID.randomUUID().toString(),
    val label: String,
    val badge: String,
    val icon: SendCategoryIcon,
    val payload: AndroidStagedPayload
)

class MainActivity : ComponentActivity() {
    private val ioExecutor = Executors.newSingleThreadExecutor()
    private val stagedEntries = mutableStateListOf<AndroidStagedEntry>()
    private val requestedTab = mutableStateOf<NearlaneTab?>(null)
    private var pendingInstallApkPath: String? = null

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) {
        ensureServiceStarted()
    }

    private val unknownSourcesLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult()
    ) {
        val apkPath = pendingInstallApkPath
        pendingInstallApkPath = null
        if (!apkPath.isNullOrBlank()) {
            if (packageManager.canRequestPackageInstalls()) {
                openOrShareReceivedFile(apkPath, shareOnly = false)
            } else {
                NearlaneRuntime.setBanner("未授予「安装未知应用」权限，已同步至「下载/Nearlane」")
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        extractSharedUris(intent)
        requestRuntimePermissionsIfNeeded()
        ensureServiceStarted()

        setContent {
            NearlaneTheme {
                NearlaneAppRoot(
                    requestedTab = requestedTab.value,
                    onTabConsumed = { requestedTab.value = null },
                    stagedEntries = stagedEntries,
                    onStageFiles = { uris -> stageFileUris(uris, isMedia = false) },
                    onStageMedia = { uris -> stageFileUris(uris, isMedia = true) },
                    onStageFolder = { treeUri -> stageFolderUri(treeUri) },
                    onStageText = { text, isClipboard -> stageText(text, isClipboard) },
                    onRemoveStaged = { id -> stagedEntries.removeAll { it.id == id } },
                    onClearStaged = { stagedEntries.clear() },
                    onSendStaged = { targetAddr, spkiHex ->
                        sendStagedBatchAsync(targetAddr, spkiHex)
                    },
                    onSendFilesDirect = { targetAddr, spkiHex, uris ->
                        sendDirectUrisAsync(targetAddr, spkiHex, uris)
                    },
                    onSendFolderDirect = { targetAddr, spkiHex, treeUri ->
                        sendDirectFolderAsync(targetAddr, spkiHex, treeUri)
                    },
                    onSendTextDirect = { targetAddr, spkiHex, text, isClipboard ->
                        sendTextAsync(targetAddr, spkiHex, text, isClipboard)
                    },
                    onDismissReceivedText = { transferIdHex ->
                        ioExecutor.execute {
                            val h = NearlaneRuntime.nativeHandle
                            if (h != 0L) {
                                NearlaneFfiBridge.nativeDismissText(h, transferIdHex)
                                NearlaneRuntime.refreshAndSyncReceived(applicationContext)
                            }
                        }
                    },
                    onDismissTransfer = { transferIdHex ->
                        ioExecutor.execute {
                            val h = NearlaneRuntime.nativeHandle
                            if (h != 0L) {
                                NearlaneFfiBridge.nativeDismissTransfer(h, transferIdHex)
                                NearlaneRuntime.refreshAndSyncReceived(applicationContext)
                            }
                        }
                    },
                    onOpenReceivedFile = { filePath ->
                        openOrShareReceivedFile(filePath, shareOnly = false)
                    },
                    onShareReceivedFile = { filePath ->
                        openOrShareReceivedFile(filePath, shareOnly = true)
                    },
                    onSetVisibility = { mode ->
                        ioExecutor.execute {
                            val h = NearlaneRuntime.nativeHandle
                            if (h != 0L) {
                                NearlaneFfiBridge.nativeSetVisibility(h, mode)
                                NearlaneRuntime.refreshAndSyncReceived(applicationContext)
                            }
                        }
                    },
                    onRespondGuest = { offerId, accept, block, isPairing ->
                        ioExecutor.execute {
                            val h = NearlaneRuntime.nativeHandle
                            if (h != 0L) {
                                NearlaneFfiBridge.nativeGuestRespond(h, offerId, accept, block)
                                NearlaneRuntime.setBanner(
                                    when {
                                        isPairing && accept -> "已确认配对为自有设备（互传免弹窗）"
                                        isPairing -> "已拒绝配对请求"
                                        accept -> "已接受，正在保存至「下载/Nearlane」"
                                        else -> "已拒绝该传入传输"
                                    }
                                )
                                NearlaneRuntime.refreshAndSyncReceived(applicationContext)
                            }
                        }
                    },
                    onOpenPairing = {
                        ioExecutor.execute {
                            val h = NearlaneRuntime.nativeHandle
                            if (h != 0L) {
                                val uri = NearlaneFfiBridge.nativePairOpen(h)
                                NearlaneRuntime.setPairingUri(uri)
                            }
                        }
                    },
                    onJoinPairing = { uri ->
                        ioExecutor.execute {
                            val h = NearlaneRuntime.nativeHandle
                            if (h != 0L) {
                                NearlaneRuntime.setBusy(true)
                                val res = NearlaneFfiBridge.nativePairJoin(h, uri, null)
                                val obj = runCatching { JSONObject(res) }.getOrDefault(JSONObject())
                                NearlaneRuntime.setBusy(false)
                                if (obj.optBoolean("ok", false)) {
                                    NearlaneRuntime.setBanner("已配对：${obj.optString("device_name")}（互传免确认）")
                                } else {
                                    NearlaneRuntime.setBanner("配对失败：${obj.optString("error", res)}")
                                }
                                NearlaneRuntime.refreshAndSyncReceived(applicationContext)
                            }
                        }
                    },
                    onPairPeer = { peer ->
                        ioExecutor.execute {
                            val h = NearlaneRuntime.nativeHandle
                            if (h == 0L) {
                                NearlaneRuntime.setBanner("本地引擎启动中，请稍候")
                                return@execute
                            }
                            NearlaneRuntime.setBanner("已向「${peer.name}」发起配对，请在对方确认 6 位验证码")
                            val res = NearlaneFfiBridge.nativePairRequest(h, peer.address)
                            val obj = runCatching { JSONObject(res) }.getOrDefault(JSONObject())
                            if (obj.optBoolean("ok", false)) {
                                NearlaneRuntime.setBanner("已将「${obj.optString("device_name", peer.name)}」设为自有设备（互传免确认）")
                            } else {
                                NearlaneRuntime.setBanner("配对未完成：${obj.optString("error", res)}")
                            }
                            NearlaneRuntime.refreshAndSyncReceived(applicationContext)
                        }
                    },
                    onRevokeFleet = { member ->
                        ioExecutor.execute {
                            val h = NearlaneRuntime.nativeHandle
                            if (h != 0L) {
                                val res = NearlaneFfiBridge.nativeFleetRevoke(h, member.spkiHex)
                                val obj = runCatching { JSONObject(res) }.getOrDefault(JSONObject())
                                if (obj.optBoolean("ok", false)) {
                                    NearlaneRuntime.setBanner("已移除自有设备「${member.deviceName}」")
                                } else {
                                    NearlaneRuntime.setBanner("移除失败：${obj.optString("error", res)}")
                                }
                                NearlaneRuntime.refreshAndSyncReceived(applicationContext)
                            }
                        }
                    },
                    onRefresh = {
                        ensureServiceStarted()
                        ioExecutor.execute { NearlaneRuntime.refreshAndSyncReceived(applicationContext) }
                    },
                    onCheckUpdates = {
                        val ver = runCatching {
                            packageManager.getPackageInfo(packageName, 0).versionName ?: "0.1.3"
                        }.getOrDefault("0.1.3")
                        ioExecutor.execute { NearlaneRuntime.checkForUpdatesManual(ver) }
                    },
                    onOpenUrl = { url ->
                        runCatching {
                            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                        }
                    }
                )
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        extractSharedUris(intent)
    }

    private fun stageFileUris(uris: List<Uri>, isMedia: Boolean) {
        var added = 0
        for (uri in uris) {
            val name = NearlaneRuntime.resolveDisplayName(this, uri, isTree = false)
            stagedEntries.add(
                AndroidStagedEntry(
                    label = name,
                    badge = if (isMedia) "媒体" else "文件",
                    icon = if (isMedia) SendCategoryIcon.MEDIA else SendCategoryIcon.FILE,
                    payload = if (isMedia) AndroidStagedPayload.MediaUri(uri) else AndroidStagedPayload.FileUri(uri)
                )
            )
            added++
        }
        if (added > 0) {
            NearlaneRuntime.setBanner("已加入 $added 项，点选上方设备发送")
        }
    }

    private fun stageFolderUri(treeUri: Uri) {
        val name = NearlaneRuntime.resolveDisplayName(this, treeUri, isTree = true)
        stagedEntries.add(
            AndroidStagedEntry(
                label = name,
                badge = "文件夹",
                icon = SendCategoryIcon.FOLDER,
                payload = AndroidStagedPayload.FolderTree(treeUri)
            )
        )
        NearlaneRuntime.setBanner("已添加文件夹「$name」，点选上方设备发送")
    }

    private fun stageText(text: String, isClipboard: Boolean) {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return
        val oneLine = trimmed.replace('\n', ' ')
        val preview = if (oneLine.length > 32) oneLine.take(32) + "…" else oneLine
        stagedEntries.add(
            AndroidStagedEntry(
                label = preview,
                badge = if (isClipboard) "剪贴板" else "文本",
                icon = if (isClipboard) SendCategoryIcon.CLIPBOARD else SendCategoryIcon.TEXT,
                payload = AndroidStagedPayload.TextSnippet(trimmed, isClipboard)
            )
        )
        NearlaneRuntime.setBanner(if (isClipboard) "已读取剪贴板，点选上方设备发送" else "已添加文本，点选上方设备发送")
    }

    private fun extractSharedUris(intent: Intent?) {
        if (intent == null) return
        when (intent.action) {
            Intent.ACTION_SEND -> {
                @Suppress("DEPRECATION")
                val uri = intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
                if (uri != null) {
                    val isMedia = intent.type?.startsWith("image/") == true || intent.type?.startsWith("video/") == true
                    stageFileUris(listOf(uri), isMedia = isMedia)
                    requestedTab.value = NearlaneTab.NEARBY
                } else {
                    val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)
                    if (!sharedText.isNullOrBlank()) {
                        stageText(sharedText, isClipboard = false)
                        requestedTab.value = NearlaneTab.NEARBY
                    }
                }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                @Suppress("DEPRECATION")
                val uris = intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)
                if (!uris.isNullOrEmpty()) {
                    val isMedia = intent.type?.startsWith("image/") == true || intent.type?.startsWith("video/") == true
                    stageFileUris(uris, isMedia = isMedia)
                    requestedTab.value = NearlaneTab.NEARBY
                }
            }
        }
    }

    private fun requestRuntimePermissionsIfNeeded() {
        val needed = mutableListOf<String>()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                needed.add(Manifest.permission.POST_NOTIFICATIONS)
            }
            if (ContextCompat.checkSelfPermission(this, Manifest.permission.NEARBY_WIFI_DEVICES) != PackageManager.PERMISSION_GRANTED) {
                needed.add(Manifest.permission.NEARBY_WIFI_DEVICES)
            }
        }
        if (needed.isNotEmpty()) {
            permissionLauncher.launch(needed.toTypedArray())
        }
    }

    private fun ensureServiceStarted() {
        val intent = Intent(this, NearlaneTransferService::class.java)
        runCatching {
            ContextCompat.startForegroundService(this, intent)
        }.onFailure {
            runCatching { startService(intent) }
        }
    }

    private fun sendDirectUrisAsync(targetAddr: String, spkiHex: String?, uris: List<Uri>) {
        if (targetAddr.isBlank() || uris.isEmpty()) return
        ioExecutor.execute {
            val h = NearlaneRuntime.nativeHandle
            if (h == 0L) {
                NearlaneRuntime.setBanner("本地引擎启动中，请稍候")
                return@execute
            }
            NearlaneRuntime.setBusy(true)
            var tempDir: File? = null
            try {
                val (dir, paths) = NearlaneRuntime.stageUrisToTempPaths(this, uris, emptyList())
                tempDir = dir
                if (paths.isNotEmpty()) {
                    val raw = NearlaneFfiBridge.nativeSendFiles(h, targetAddr.trim(), spkiHex, JSONArray(paths).toString())
                    val obj = runCatching { JSONObject(raw) }.getOrDefault(JSONObject())
                    if (obj.optBoolean("ok", false)) {
                        val committed = obj.optLong("committed", paths.size.toLong())
                        val bytes = obj.optLong("bytes_sent", 0L)
                        NearlaneRuntime.setBanner("发送成功：$committed 项 (${formatBytes(bytes)})")
                    } else {
                        NearlaneRuntime.setBanner("发送失败：${obj.optString("error", raw)}")
                    }
                }
            } catch (e: Exception) {
                NearlaneRuntime.setBanner("发送异常：${e.message}")
            } finally {
                tempDir?.deleteRecursively()
                NearlaneRuntime.setBusy(false)
                NearlaneRuntime.refreshAndSyncReceived(applicationContext)
            }
        }
    }

    private fun sendDirectFolderAsync(targetAddr: String, spkiHex: String?, treeUri: Uri) {
        if (targetAddr.isBlank()) return
        ioExecutor.execute {
            val h = NearlaneRuntime.nativeHandle
            if (h == 0L) {
                NearlaneRuntime.setBanner("本地引擎启动中，请稍候")
                return@execute
            }
            NearlaneRuntime.setBusy(true)
            var tempDir: File? = null
            try {
                val (dir, paths) = NearlaneRuntime.stageUrisToTempPaths(this, emptyList(), listOf(treeUri))
                tempDir = dir
                if (paths.isNotEmpty()) {
                    val raw = NearlaneFfiBridge.nativeSendFiles(h, targetAddr.trim(), spkiHex, JSONArray(paths).toString())
                    val obj = runCatching { JSONObject(raw) }.getOrDefault(JSONObject())
                    if (obj.optBoolean("ok", false)) {
                        val committed = obj.optLong("committed", paths.size.toLong())
                        val bytes = obj.optLong("bytes_sent", 0L)
                        NearlaneRuntime.setBanner("文件夹发送成功：$committed 项 (${formatBytes(bytes)})")
                    } else {
                        NearlaneRuntime.setBanner("发送失败：${obj.optString("error", raw)}")
                    }
                }
            } catch (e: Exception) {
                NearlaneRuntime.setBanner("发送异常：${e.message}")
            } finally {
                tempDir?.deleteRecursively()
                NearlaneRuntime.setBusy(false)
                NearlaneRuntime.refreshAndSyncReceived(applicationContext)
            }
        }
    }

    private fun sendStagedBatchAsync(targetAddr: String, spkiHex: String?) {
        val snapshot = stagedEntries.toList()
        if (targetAddr.isBlank() || snapshot.isEmpty()) return
        val sentIds = snapshot.map { it.id }.toSet()

        ioExecutor.execute {
            val h = NearlaneRuntime.nativeHandle
            if (h == 0L) {
                NearlaneRuntime.setBanner("本地引擎启动中，请稍候")
                return@execute
            }
            NearlaneRuntime.setBusy(true)

            val fileUris = mutableListOf<Uri>()
            val folderTrees = mutableListOf<Uri>()
            val textItems = mutableListOf<Pair<String, Boolean>>()
            for (item in snapshot) {
                when (val p = item.payload) {
                    is AndroidStagedPayload.FileUri -> fileUris.add(p.uri)
                    is AndroidStagedPayload.MediaUri -> fileUris.add(p.uri)
                    is AndroidStagedPayload.FolderTree -> folderTrees.add(p.treeUri)
                    is AndroidStagedPayload.TextSnippet -> textItems.add(p.text to p.isClipboard)
                }
            }

            var tempDir: File? = null
            var totalCommitted = 0L
            var totalBytes = 0L
            var errorMsg: String? = null

            try {
                if (fileUris.isNotEmpty() || folderTrees.isNotEmpty()) {
                    val (dir, paths) = NearlaneRuntime.stageUrisToTempPaths(this, fileUris, folderTrees)
                    tempDir = dir
                    if (paths.isNotEmpty()) {
                        val raw = NearlaneFfiBridge.nativeSendFiles(h, targetAddr.trim(), spkiHex, JSONArray(paths).toString())
                        val obj = runCatching { JSONObject(raw) }.getOrDefault(JSONObject())
                        if (obj.optBoolean("ok", false)) {
                            totalCommitted += obj.optLong("committed", paths.size.toLong())
                            totalBytes += obj.optLong("bytes_sent", 0L)
                        } else {
                            errorMsg = obj.optString("error", raw)
                        }
                    }
                }

                if (errorMsg == null) {
                    for ((body, isClip) in textItems) {
                        val raw = NearlaneFfiBridge.nativeSendText(h, targetAddr.trim(), spkiHex, body, isClip)
                        val obj = runCatching { JSONObject(raw) }.getOrDefault(JSONObject())
                        if (obj.optBoolean("ok", false)) {
                            totalCommitted += 1L
                            totalBytes += obj.optLong("bytes_sent", body.toByteArray().size.toLong())
                        } else {
                            errorMsg = obj.optString("error", raw)
                            break
                        }
                    }
                }

                if (errorMsg == null) {
                    runOnUiThread { stagedEntries.removeAll { it.id in sentIds } }
                    NearlaneRuntime.setBanner("已发送 $totalCommitted 项 (${formatBytes(totalBytes)})")
                } else {
                    NearlaneRuntime.setBanner("发送失败：$errorMsg")
                }
            } catch (e: Exception) {
                NearlaneRuntime.setBanner("发送异常：${e.message}")
            } finally {
                tempDir?.deleteRecursively()
                NearlaneRuntime.setBusy(false)
                NearlaneRuntime.refreshAndSyncReceived(applicationContext)
            }
        }
    }

    private fun sendTextAsync(targetAddr: String, spkiHex: String?, text: String, isClipboard: Boolean) {
        if (targetAddr.isBlank() || text.isBlank()) return
        ioExecutor.execute {
            val h = NearlaneRuntime.nativeHandle
            if (h == 0L) return@execute
            NearlaneRuntime.setBusy(true)
            val raw = NearlaneFfiBridge.nativeSendText(h, targetAddr.trim(), spkiHex, text, isClipboard)
            val obj = runCatching { JSONObject(raw) }.getOrDefault(JSONObject())
            NearlaneRuntime.setBusy(false)
            if (obj.optBoolean("ok", false)) {
                NearlaneRuntime.setBanner(if (isClipboard) "剪贴板已发送" else "文本已发送")
            } else {
                NearlaneRuntime.setBanner("发送失败：${obj.optString("error", raw)}")
            }
        }
    }

    private fun openOrShareReceivedFile(filePath: String, shareOnly: Boolean) {
        val file = File(filePath)
        if (!file.exists()) {
            NearlaneRuntime.setBanner("文件不存在或已被移除")
            return
        }
        val ext = file.extension.lowercase()
        val isApk = ext == "apk"
        val mime = if (isApk) {
            "application/vnd.android.package-archive"
        } else {
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "*/*"
        }

        if (!shareOnly && isApk && !packageManager.canRequestPackageInstalls()) {
            pendingInstallApkPath = filePath
            NearlaneRuntime.setBanner("请开启「允许安装未知应用」后返回，将自动打开安装")
            val settingsIntent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:$packageName")
            )
            runCatching {
                unknownSourcesLauncher.launch(settingsIntent)
            }.onFailure {
                pendingInstallApkPath = null
                NearlaneRuntime.setBanner("无法跳转系统授权页，请前往「下载/Nearlane」手动安装")
            }
            return
        }

        val uri = runCatching {
            FileProvider.getUriForFile(this, "$packageName.fileprovider", file)
        }.getOrNull()
        if (uri == null) {
            NearlaneRuntime.setBanner("无法生成文件访问链接，请前往「下载/Nearlane」打开")
            return
        }

        if (shareOnly) {
            val intent = Intent(Intent.ACTION_SEND).apply {
                type = mime
                putExtra(Intent.EXTRA_STREAM, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            runCatching {
                startActivity(Intent.createChooser(intent, file.name))
            }.onFailure {
                NearlaneRuntime.setBanner("未找到可分享此文件的应用，已同步至「下载/Nearlane」")
            }
            return
        }

        val viewIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, mime)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        runCatching {
            // Launch system PackageInstaller or default viewer directly (Chooser breaks APK install on Android 11+)
            startActivity(viewIntent)
        }.onFailure {
            if (isApk) {
                NearlaneRuntime.setBanner("拉起安装器失败，请前往「下载/Nearlane」点击安装")
            } else {
                runCatching {
                    startActivity(Intent.createChooser(viewIntent, file.name))
                }.onFailure {
                    NearlaneRuntime.setBanner("未找到可打开此文件的应用，已同步至「下载/Nearlane」")
                }
            }
        }
    }

    override fun onDestroy() {
        ioExecutor.shutdownNow()
        super.onDestroy()
    }
}

internal fun formatBytes(bytes: Long): String {
    val d = bytes.toDouble()
    return when {
        d >= 1024 * 1024 * 1024 -> String.format("%.2f GiB", d / (1024 * 1024 * 1024))
        d >= 1024 * 1024 -> String.format("%.2f MiB", d / (1024 * 1024))
        d >= 1024 -> String.format("%.1f KiB", d / 1024)
        else -> "$bytes B"
    }
}

internal fun formatSasCode(raw: String): String {
    val clean = raw.filter { it.isDigit() }
    return if (clean.length == 6) "${clean.substring(0, 3)} ${clean.substring(3)}" else raw
}
