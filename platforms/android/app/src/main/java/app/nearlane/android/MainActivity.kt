package app.nearlane.android

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.webkit.MimeTypeMap
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID
import java.util.concurrent.Executors

// MARK: - Brand Palette Tokens (Near Dock Light & Dark)

private data class NearlanePalette(
    val background: Color,
    val surface: Color,
    val surfaceElevated: Color,
    val accent: Color,
    val accentSoft: Color,
    val textPrimary: Color,
    val textSecondary: Color,
    val divider: Color,
    val online: Color,
    val danger: Color,
    val dangerSoft: Color
)

private val LightPalette = NearlanePalette(
    background = Color(0xFFF6F5F0),      // Warm Porcelain
    surface = Color(0xFFFFFFFF),         // Pure White
    surfaceElevated = Color(0xFFECEAE3), // Warm Stone
    accent = Color(0xFFD93B18),          // Signal Vermilion
    accentSoft = Color(0x1AD93B18),
    textPrimary = Color(0xFF14161A),     // Carbon Ink
    textSecondary = Color(0xFF636973),
    divider = Color(0xFFE5E3DC),
    online = Color(0xFF16A34A),
    danger = Color(0xFFDC2626),
    dangerSoft = Color(0x1ADC2626)
)

private val DarkPalette = NearlanePalette(
    background = Color(0xFF111317),      // Deep Carbon
    surface = Color(0xFF1A1D24),
    surfaceElevated = Color(0xFF242934),
    accent = Color(0xFFF05432),          // Vermilion Light
    accentSoft = Color(0x26F05432),
    textPrimary = Color(0xFFF3F4F6),
    textSecondary = Color(0xFF949BA6),
    divider = Color(0xFF282D38),
    online = Color(0xFF22C55E),
    danger = Color(0xFFEF4444),
    dangerSoft = Color(0x28EF4444)
)

private val LocalNearlanePalette = staticCompositionLocalOf { DarkPalette }

enum class MobileTab { RECEIVE, SEND, SETTINGS }

enum class SendCategoryIcon { FILE, FOLDER, MEDIA, TEXT, CLIPBOARD }

private enum class SmallIconKind {
    TAB_RECEIVE, TAB_SEND, TAB_SETTINGS,
    LAPTOP, SHIELD, COPY, REFRESH, KEYPAD, CLOSE, SHARE, OPEN, CHEVRON, WIFI
}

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
    private val requestedTab = mutableStateOf(MobileTab.RECEIVE)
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
            val dark = isSystemInDarkTheme()
            val palette = if (dark) DarkPalette else LightPalette
            val scheme = if (dark) {
                darkColorScheme(
                    primary = palette.accent,
                    onPrimary = Color.White,
                    background = palette.background,
                    surface = palette.surface,
                    surfaceVariant = palette.surfaceElevated,
                    onBackground = palette.textPrimary,
                    onSurface = palette.textPrimary,
                    onSurfaceVariant = palette.textSecondary,
                    outline = palette.divider
                )
            } else {
                lightColorScheme(
                    primary = palette.accent,
                    onPrimary = Color.White,
                    background = palette.background,
                    surface = palette.surface,
                    surfaceVariant = palette.surfaceElevated,
                    onBackground = palette.textPrimary,
                    onSurface = palette.textPrimary,
                    onSurfaceVariant = palette.textSecondary,
                    outline = palette.divider
                )
            }

            CompositionLocalProvider(LocalNearlanePalette provides palette) {
                MaterialTheme(colorScheme = scheme) {
                    NearlaneAndroidApp(
                        selectedTab = requestedTab.value,
                        onSelectTab = { requestedTab.value = it },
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
                        onRespondGuest = { offerId, accept, block ->
                            ioExecutor.execute {
                                val h = NearlaneRuntime.nativeHandle
                                if (h != 0L) {
                                    NearlaneFfiBridge.nativeGuestRespond(h, offerId, accept, block)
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
                                packageManager.getPackageInfo(packageName, 0).versionName ?: "0.1.2"
                            }.getOrDefault("0.1.2")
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
            NearlaneRuntime.setBanner("已加入 $added 项，点选下方设备发送")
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
        NearlaneRuntime.setBanner("已添加文件夹「$name」")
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
        NearlaneRuntime.setBanner(if (isClipboard) "已读取剪贴板，点选设备发送" else "已添加文本，点选设备发送")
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
                    requestedTab.value = MobileTab.SEND
                } else {
                    val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)
                    if (!sharedText.isNullOrBlank()) {
                        stageText(sharedText, isClipboard = false)
                        requestedTab.value = MobileTab.SEND
                    }
                }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                @Suppress("DEPRECATION")
                val uris = intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)
                if (!uris.isNullOrEmpty()) {
                    val isMedia = intent.type?.startsWith("image/") == true || intent.type?.startsWith("video/") == true
                    stageFileUris(uris, isMedia = isMedia)
                    requestedTab.value = MobileTab.SEND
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

private fun formatBytes(bytes: Long): String {
    val d = bytes.toDouble()
    return when {
        d >= 1024 * 1024 * 1024 -> String.format("%.2f GiB", d / (1024 * 1024 * 1024))
        d >= 1024 * 1024 -> String.format("%.2f MiB", d / (1024 * 1024))
        d >= 1024 -> String.format("%.1f KiB", d / 1024)
        else -> "$bytes B"
    }
}

private fun formatSasCode(raw: String): String {
    val clean = raw.filter { it.isDigit() }
    return if (clean.length == 6) "${clean.substring(0, 3)} ${clean.substring(3)}" else raw
}

// MARK: - Canonical Near Dock Geometric Mark & Custom Minimalist Icons

@Composable
private fun NearDockLogoMark(tint: Color, modifier: Modifier = Modifier) {
    Canvas(modifier = modifier) {
        val s = minOf(size.width, size.height) / 256f
        val ox = (size.width - 256f * s) / 2f
        val oy = (size.height - 256f * s) / 2f
        fun px(x: Float) = ox + x * s
        fun py(y: Float) = oy + y * s
        fun arcRect(cx: Float, cy: Float, r: Float) = Rect(
            left = px(cx - r), top = py(cy - r),
            right = px(cx + r), bottom = py(cy + r)
        )
        val path = Path().apply {
            moveTo(px(46f), py(124f))
            lineTo(px(98f), py(124f))
            arcTo(arcRect(98f, 98f, 26f), 90f, -90f, false)
            lineTo(px(124f), py(46f))
            arcTo(arcRect(144f, 46f, 20f), 180f, 90f, false)
            lineTo(px(210f), py(26f))
            arcTo(arcRect(210f, 46f, 20f), 270f, 90f, false)
            lineTo(px(230f), py(112f))
            arcTo(arcRect(210f, 112f, 20f), 0f, 90f, false)
            lineTo(px(158f), py(132f))
            arcTo(arcRect(158f, 158f, 26f), 270f, -90f, false)
            lineTo(px(132f), py(210f))
            arcTo(arcRect(112f, 210f, 20f), 0f, 90f, false)
            lineTo(px(46f), py(230f))
            arcTo(arcRect(46f, 210f, 20f), 90f, 90f, false)
            lineTo(px(26f), py(144f))
            arcTo(arcRect(46f, 144f, 20f), 180f, 90f, false)
            close()
        }
        drawPath(path, color = tint)
    }
}

@Composable
private fun CategoryVectorIcon(kind: SendCategoryIcon, tint: Color, sizeDp: Dp = 24.dp) {
    Canvas(modifier = Modifier.size(sizeDp)) {
        val w = size.width
        val h = size.height
        val stroke = Stroke(width = w * 0.088f, cap = StrokeCap.Round, join = StrokeJoin.Round)
        when (kind) {
            SendCategoryIcon.FILE -> {
                val p = Path().apply {
                    moveTo(w * 0.22f, h * 0.12f)
                    lineTo(w * 0.58f, h * 0.12f)
                    lineTo(w * 0.78f, h * 0.32f)
                    lineTo(w * 0.78f, h * 0.88f)
                    lineTo(w * 0.22f, h * 0.88f)
                    close()
                }
                drawPath(p, color = tint, style = stroke)
                drawLine(tint, Offset(w * 0.58f, h * 0.12f), Offset(w * 0.58f, h * 0.32f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.58f, h * 0.32f), Offset(w * 0.78f, h * 0.32f), stroke.width, StrokeCap.Round)
            }
            SendCategoryIcon.FOLDER -> {
                val p = Path().apply {
                    moveTo(w * 0.12f, h * 0.24f)
                    lineTo(w * 0.42f, h * 0.24f)
                    lineTo(w * 0.52f, h * 0.34f)
                    lineTo(w * 0.88f, h * 0.34f)
                    lineTo(w * 0.88f, h * 0.82f)
                    lineTo(w * 0.12f, h * 0.82f)
                    close()
                }
                drawPath(p, color = tint, style = stroke)
            }
            SendCategoryIcon.MEDIA -> {
                drawRoundRect(
                    color = tint,
                    topLeft = Offset(w * 0.12f, h * 0.18f),
                    size = Size(w * 0.76f, h * 0.64f),
                    cornerRadius = CornerRadius(w * 0.12f, w * 0.12f),
                    style = stroke
                )
                drawCircle(color = tint, radius = w * 0.075f, center = Offset(w * 0.34f, h * 0.38f))
                val m = Path().apply {
                    moveTo(w * 0.18f, h * 0.74f)
                    lineTo(w * 0.44f, h * 0.52f)
                    lineTo(w * 0.58f, h * 0.64f)
                    lineTo(w * 0.72f, h * 0.48f)
                    lineTo(w * 0.84f, h * 0.74f)
                }
                drawPath(m, color = tint, style = stroke)
            }
            SendCategoryIcon.TEXT -> {
                drawLine(tint, Offset(w * 0.16f, h * 0.28f), Offset(w * 0.84f, h * 0.28f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.16f, h * 0.50f), Offset(w * 0.84f, h * 0.50f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.16f, h * 0.72f), Offset(w * 0.56f, h * 0.72f), stroke.width, StrokeCap.Round)
            }
            SendCategoryIcon.CLIPBOARD -> {
                drawRoundRect(
                    color = tint,
                    topLeft = Offset(w * 0.20f, h * 0.22f),
                    size = Size(w * 0.60f, h * 0.68f),
                    cornerRadius = CornerRadius(w * 0.09f, w * 0.09f),
                    style = stroke
                )
                drawRoundRect(
                    color = tint,
                    topLeft = Offset(w * 0.34f, h * 0.12f),
                    size = Size(w * 0.32f, h * 0.16f),
                    cornerRadius = CornerRadius(w * 0.06f, w * 0.06f),
                    style = stroke
                )
            }
        }
    }
}

@Composable
private fun SmallVectorIcon(kind: SmallIconKind, tint: Color, sizeDp: Dp = 20.dp) {
    Canvas(modifier = Modifier.size(sizeDp)) {
        val w = size.width
        val h = size.height
        val stroke = Stroke(width = w * 0.092f, cap = StrokeCap.Round, join = StrokeJoin.Round)
        when (kind) {
            SmallIconKind.TAB_RECEIVE -> {
                drawLine(tint, Offset(w * 0.5f, h * 0.16f), Offset(w * 0.5f, h * 0.64f), stroke.width, StrokeCap.Round)
                val arrow = Path().apply {
                    moveTo(w * 0.30f, h * 0.46f)
                    lineTo(w * 0.50f, h * 0.66f)
                    lineTo(w * 0.70f, h * 0.46f)
                }
                drawPath(arrow, tint, style = stroke)
                val tray = Path().apply {
                    moveTo(w * 0.16f, h * 0.64f)
                    lineTo(w * 0.16f, h * 0.82f)
                    lineTo(w * 0.84f, h * 0.82f)
                    lineTo(w * 0.84f, h * 0.64f)
                }
                drawPath(tray, tint, style = stroke)
            }
            SmallIconKind.TAB_SEND -> {
                val p = Path().apply {
                    moveTo(w * 0.14f, h * 0.46f)
                    lineTo(w * 0.86f, h * 0.16f)
                    lineTo(w * 0.58f, h * 0.86f)
                    lineTo(w * 0.46f, h * 0.54f)
                    close()
                }
                drawPath(p, tint, style = stroke)
            }
            SmallIconKind.TAB_SETTINGS -> {
                drawLine(tint, Offset(w * 0.16f, h * 0.28f), Offset(w * 0.84f, h * 0.28f), stroke.width, StrokeCap.Round)
                drawCircle(tint, w * 0.10f, Offset(w * 0.36f, h * 0.28f))
                drawLine(tint, Offset(w * 0.16f, h * 0.52f), Offset(w * 0.84f, h * 0.52f), stroke.width, StrokeCap.Round)
                drawCircle(tint, w * 0.10f, Offset(w * 0.66f, h * 0.52f))
                drawLine(tint, Offset(w * 0.16f, h * 0.76f), Offset(w * 0.84f, h * 0.76f), stroke.width, StrokeCap.Round)
                drawCircle(tint, w * 0.10f, Offset(w * 0.42f, h * 0.76f))
            }
            SmallIconKind.LAPTOP -> {
                drawRoundRect(tint, Offset(w * 0.18f, h * 0.20f), Size(w * 0.64f, h * 0.46f), CornerRadius(w * 0.07f), style = stroke)
                drawLine(tint, Offset(w * 0.10f, h * 0.76f), Offset(w * 0.90f, h * 0.76f), stroke.width, StrokeCap.Round)
            }
            SmallIconKind.SHIELD -> {
                val p = Path().apply {
                    moveTo(w * 0.50f, h * 0.14f)
                    lineTo(w * 0.82f, h * 0.26f)
                    lineTo(w * 0.82f, h * 0.54f)
                    quadraticTo(w * 0.82f, h * 0.76f, w * 0.50f, h * 0.88f)
                    quadraticTo(w * 0.18f, h * 0.76f, w * 0.18f, h * 0.54f)
                    lineTo(w * 0.18f, h * 0.26f)
                    close()
                }
                drawPath(p, tint, style = stroke)
            }
            SmallIconKind.COPY -> {
                drawRoundRect(tint, Offset(w * 0.34f, h * 0.30f), Size(w * 0.48f, h * 0.54f), CornerRadius(w * 0.08f), style = stroke)
                val back = Path().apply {
                    moveTo(w * 0.66f, h * 0.30f)
                    lineTo(w * 0.66f, h * 0.16f)
                    lineTo(w * 0.20f, h * 0.16f)
                    lineTo(w * 0.20f, h * 0.68f)
                    lineTo(w * 0.34f, h * 0.68f)
                }
                drawPath(back, tint, style = stroke)
            }
            SmallIconKind.REFRESH -> {
                drawArc(tint, startAngle = 35f, sweepAngle = 290f, useCenter = false, topLeft = Offset(w * 0.18f, h * 0.18f), size = Size(w * 0.64f, h * 0.64f), style = stroke)
                val tip = Path().apply {
                    moveTo(w * 0.72f, h * 0.14f)
                    lineTo(w * 0.84f, h * 0.30f)
                    lineTo(w * 0.64f, h * 0.32f)
                }
                drawPath(tip, tint, style = stroke)
            }
            SmallIconKind.KEYPAD -> {
                drawRoundRect(tint, Offset(w * 0.14f, h * 0.22f), Size(w * 0.72f, h * 0.56f), CornerRadius(w * 0.10f), style = stroke)
                drawLine(tint, Offset(w * 0.30f, h * 0.44f), Offset(w * 0.70f, h * 0.44f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.30f, h * 0.60f), Offset(w * 0.54f, h * 0.60f), stroke.width, StrokeCap.Round)
            }
            SmallIconKind.CLOSE -> {
                drawLine(tint, Offset(w * 0.24f, h * 0.24f), Offset(w * 0.76f, h * 0.76f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.76f, h * 0.24f), Offset(w * 0.24f, h * 0.76f), stroke.width, StrokeCap.Round)
            }
            SmallIconKind.SHARE -> {
                drawLine(tint, Offset(w * 0.5f, h * 0.62f), Offset(w * 0.5f, h * 0.18f), stroke.width, StrokeCap.Round)
                val up = Path().apply {
                    moveTo(w * 0.32f, h * 0.36f)
                    lineTo(w * 0.50f, h * 0.18f)
                    lineTo(w * 0.68f, h * 0.36f)
                }
                drawPath(up, tint, style = stroke)
                val box = Path().apply {
                    moveTo(w * 0.20f, h * 0.52f)
                    lineTo(w * 0.20f, h * 0.82f)
                    lineTo(w * 0.80f, h * 0.82f)
                    lineTo(w * 0.80f, h * 0.52f)
                }
                drawPath(box, tint, style = stroke)
            }
            SmallIconKind.OPEN -> {
                val p = Path().apply {
                    moveTo(w * 0.54f, h * 0.20f)
                    lineTo(w * 0.80f, h * 0.20f)
                    lineTo(w * 0.80f, h * 0.46f)
                }
                drawPath(p, tint, style = stroke)
                drawLine(tint, Offset(w * 0.44f, h * 0.56f), Offset(w * 0.78f, h * 0.22f), stroke.width, StrokeCap.Round)
                val box = Path().apply {
                    moveTo(w * 0.44f, h * 0.24f)
                    lineTo(w * 0.20f, h * 0.24f)
                    lineTo(w * 0.20f, h * 0.80f)
                    lineTo(w * 0.76f, h * 0.80f)
                    lineTo(w * 0.76f, h * 0.56f)
                }
                drawPath(box, tint, style = stroke)
            }
            SmallIconKind.CHEVRON -> {
                val p = Path().apply {
                    moveTo(w * 0.36f, h * 0.24f)
                    lineTo(w * 0.64f, h * 0.50f)
                    lineTo(w * 0.36f, h * 0.76f)
                }
                drawPath(p, tint, style = stroke)
            }
            SmallIconKind.WIFI -> {
                drawArc(tint, 225f, 90f, false, Offset(w * 0.14f, h * 0.26f), Size(w * 0.72f, h * 0.72f), style = stroke)
                drawArc(tint, 225f, 90f, false, Offset(w * 0.28f, h * 0.42f), Size(w * 0.44f, h * 0.44f), style = stroke)
                drawCircle(tint, w * 0.06f, Offset(w * 0.50f, h * 0.74f))
            }
        }
    }
}

// MARK: - Root 3-Tab Mobile Shell

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NearlaneAndroidApp(
    selectedTab: MobileTab,
    onSelectTab: (MobileTab) -> Unit,
    stagedEntries: List<AndroidStagedEntry>,
    onStageFiles: (List<Uri>) -> Unit,
    onStageMedia: (List<Uri>) -> Unit,
    onStageFolder: (Uri) -> Unit,
    onStageText: (String, Boolean) -> Unit,
    onRemoveStaged: (String) -> Unit,
    onClearStaged: () -> Unit,
    onSendStaged: (String, String?) -> Unit,
    onSendFilesDirect: (String, String?, List<Uri>) -> Unit,
    onSendTextDirect: (String, String?, String, Boolean) -> Unit,
    onDismissReceivedText: (String) -> Unit,
    onDismissTransfer: (String) -> Unit,
    onOpenReceivedFile: (String) -> Unit,
    onShareReceivedFile: (String) -> Unit,
    onSetVisibility: (String) -> Unit,
    onRespondGuest: (String, Boolean, Boolean) -> Unit,
    onOpenPairing: () -> Unit,
    onJoinPairing: (String) -> Unit,
    onPairPeer: (PeerUiModel) -> Unit,
    onRevokeFleet: (FleetMemberUiModel) -> Unit,
    onRefresh: () -> Unit,
    onCheckUpdates: () -> Unit,
    onOpenUrl: (String) -> Unit
) {
    val ui by NearlaneRuntime.state.collectAsState()
    val palette = LocalNearlanePalette.current
    val context = LocalContext.current
    val snackbarHostState = remember { SnackbarHostState() }

    // Transient feedback snackbar instead of permanent stacked banner
    LaunchedEffect(ui.statusBanner) {
        val msg = ui.statusBanner
        if (!msg.isNullOrBlank()) {
            snackbarHostState.showSnackbar(message = msg, duration = SnackbarDuration.Short)
            NearlaneRuntime.setBanner(null)
        }
    }

    // Dialog states
    var showTextComposer by remember { mutableStateOf(false) }
    var showManualIpDialog by remember { mutableStateOf(false) }
    var showPairOpenDialog by remember { mutableStateOf(false) }
    var showPairJoinDialog by remember { mutableStateOf(false) }
    var manualAddrDraft by remember { mutableStateOf("") }
    var directPickTarget by remember { mutableStateOf<Pair<String, String?>?>(null) }

    val filePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        if (uris.isNotEmpty()) {
            val target = directPickTarget
            directPickTarget = null
            if (target != null) {
                onSendFilesDirect(target.first, target.second, uris)
            } else {
                onStageFiles(uris)
            }
        } else {
            directPickTarget = null
        }
    }

    val folderPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocumentTree()
    ) { treeUri ->
        if (treeUri != null) onStageFolder(treeUri)
    }

    val mediaPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickMultipleVisualMedia(50)
    ) { uris ->
        if (uris.isNotEmpty()) onStageMedia(uris)
    }

    // Global Incoming Guest SAS Approval Modal (appears cleanly over ANY tab!)
    val activeOffer = ui.guestOffers.firstOrNull()
    if (activeOffer != null) {
        GuestApprovalModal(
            offer = activeOffer,
            onAccept = { onRespondGuest(activeOffer.offerId, true, false) },
            onDecline = { onRespondGuest(activeOffer.offerId, false, false) }
        )
    }

    // Text Composer Dialog
    if (showTextComposer) {
        TextComposerDialog(
            peers = ui.peers,
            busy = ui.busy,
            onDismiss = { showTextComposer = false },
            onStage = { text ->
                onStageText(text, false)
                showTextComposer = false
            },
            onSendDirect = { peer, text ->
                onSendTextDirect(peer.address, peer.spkiHex, text, false)
                showTextComposer = false
            }
        )
    }

    // Manual IP:Port Direct Send Dialog
    if (showManualIpDialog) {
        ManualTargetDialog(
            initialAddr = manualAddrDraft,
            stagedCount = stagedEntries.size,
            onDismiss = { showManualIpDialog = false },
            onConfirm = { addr ->
                manualAddrDraft = addr
                showManualIpDialog = false
                if (stagedEntries.isNotEmpty()) {
                    onSendStaged(addr, null)
                } else {
                    directPickTarget = addr to null
                    filePicker.launch(arrayOf("*/*"))
                }
            }
        )
    }

    // Pairing Share Dialog
    if (showPairOpenDialog) {
        PairOpenDialog(
            pairingUri = ui.pairingUri,
            onCopy = { uri ->
                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                cm.setPrimaryClip(ClipData.newPlainText("Nearlane Pair", uri))
                NearlaneRuntime.setBanner("已复制配对链接")
            },
            onDismiss = { showPairOpenDialog = false }
        )
    }

    // Pairing Join Dialog
    if (showPairJoinDialog) {
        PairJoinDialog(
            busy = ui.busy,
            onJoin = { uri ->
                onJoinPairing(uri)
                showPairJoinDialog = false
            },
            onDismiss = { showPairJoinDialog = false }
        )
    }

    Scaffold(
        containerColor = palette.background,
        snackbarHost = {
            SnackbarHost(hostState = snackbarHostState) { data ->
                Snackbar(
                    snackbarData = data,
                    containerColor = palette.textPrimary,
                    contentColor = palette.background,
                    shape = RoundedCornerShape(14.dp)
                )
            }
        },
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = palette.background,
                    titleContentColor = palette.textPrimary
                ),
                title = {
                    Text(
                        text = when (selectedTab) {
                            MobileTab.RECEIVE -> "接收"
                            MobileTab.SEND -> "发送"
                            MobileTab.SETTINGS -> "设置"
                        },
                        style = MaterialTheme.typography.titleLarge,
                        fontWeight = FontWeight.Bold
                    )
                },
                actions = {
                    if (selectedTab == MobileTab.SEND) {
                        TextButton(onClick = { showManualIpDialog = true }) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(5.dp)
                            ) {
                                SmallVectorIcon(SmallIconKind.KEYPAD, palette.accent, 16.dp)
                                Text("手动 IP", color = palette.accent, fontWeight = FontWeight.Medium)
                            }
                        }
                    }
                    IconButton(onClick = onRefresh) {
                        SmallVectorIcon(SmallIconKind.REFRESH, palette.textSecondary, 20.dp)
                    }
                }
            )
        },
        bottomBar = {
            Column(modifier = Modifier.fillMaxWidth()) {
                // Floating Live Transfer Pill docked seamlessly above bottom navigation
                val topTransfer = ui.transfers.firstOrNull()
                if (topTransfer != null) {
                    FloatingTransferPill(
                        transfer = topTransfer,
                        onDismiss = { onDismissTransfer(topTransfer.transferIdHex) }
                    )
                }

                HorizontalDivider(thickness = 0.5.dp, color = palette.divider)
                NavigationBar(
                    containerColor = palette.surface,
                    tonalElevation = 0.dp
                ) {
                    NavigationBarItem(
                        selected = selectedTab == MobileTab.RECEIVE,
                        onClick = { onSelectTab(MobileTab.RECEIVE) },
                        icon = {
                            Box {
                                SmallVectorIcon(
                                    SmallIconKind.TAB_RECEIVE,
                                    if (selectedTab == MobileTab.RECEIVE) palette.accent else palette.textSecondary,
                                    22.dp
                                )
                                if (ui.recentTexts.isNotEmpty() || ui.guestOffers.isNotEmpty()) {
                                    Box(
                                        modifier = Modifier
                                            .align(Alignment.TopEnd)
                                            .size(7.dp)
                                            .clip(CircleShape)
                                            .background(palette.accent)
                                    )
                                }
                            }
                        },
                        label = { Text("接收", fontWeight = if (selectedTab == MobileTab.RECEIVE) FontWeight.SemiBold else FontWeight.Normal) },
                        colors = NavigationBarItemDefaults.colors(
                            selectedTextColor = palette.accent,
                            unselectedTextColor = palette.textSecondary,
                            indicatorColor = palette.accentSoft
                        )
                    )
                    NavigationBarItem(
                        selected = selectedTab == MobileTab.SEND,
                        onClick = { onSelectTab(MobileTab.SEND) },
                        icon = {
                            Box {
                                SmallVectorIcon(
                                    SmallIconKind.TAB_SEND,
                                    if (selectedTab == MobileTab.SEND) palette.accent else palette.textSecondary,
                                    22.dp
                                )
                                if (stagedEntries.isNotEmpty()) {
                                    Box(
                                        modifier = Modifier
                                            .align(Alignment.TopEnd)
                                            .size(7.dp)
                                            .clip(CircleShape)
                                            .background(palette.accent)
                                    )
                                }
                            }
                        },
                        label = {
                            Text(
                                if (stagedEntries.isNotEmpty()) "发送 (${stagedEntries.size})" else "发送",
                                fontWeight = if (selectedTab == MobileTab.SEND) FontWeight.SemiBold else FontWeight.Normal
                            )
                        },
                        colors = NavigationBarItemDefaults.colors(
                            selectedTextColor = palette.accent,
                            unselectedTextColor = palette.textSecondary,
                            indicatorColor = palette.accentSoft
                        )
                    )
                    NavigationBarItem(
                        selected = selectedTab == MobileTab.SETTINGS,
                        onClick = { onSelectTab(MobileTab.SETTINGS) },
                        icon = {
                            Box {
                                SmallVectorIcon(
                                    SmallIconKind.TAB_SETTINGS,
                                    if (selectedTab == MobileTab.SETTINGS) palette.accent else palette.textSecondary,
                                    22.dp
                                )
                                if (ui.updateInfo.hasUpdate) {
                                    Box(
                                        modifier = Modifier
                                            .align(Alignment.TopEnd)
                                            .size(7.dp)
                                            .clip(CircleShape)
                                            .background(palette.accent)
                                    )
                                }
                            }
                        },
                        label = { Text("设置", fontWeight = if (selectedTab == MobileTab.SETTINGS) FontWeight.SemiBold else FontWeight.Normal) },
                        colors = NavigationBarItemDefaults.colors(
                            selectedTextColor = palette.accent,
                            unselectedTextColor = palette.textSecondary,
                            indicatorColor = palette.accentSoft
                        )
                    )
                }
            }
        }
    ) { padding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
        ) {
            when (selectedTab) {
                MobileTab.RECEIVE -> ReceiveTabScreen(
                    ui = ui,
                    onCopyAddr = { addr ->
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("Nearlane", addr))
                        NearlaneRuntime.setBanner("已复制本机地址：$addr")
                    },
                    onSetVisibility = onSetVisibility,
                    onCopyReceivedText = { text ->
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("Nearlane Text", text))
                        NearlaneRuntime.setBanner("已复制到剪贴板")
                    },
                    onDismissReceivedText = onDismissReceivedText,
                    onOpenReceivedFile = onOpenReceivedFile,
                    onShareReceivedFile = onShareReceivedFile
                )

                MobileTab.SEND -> SendTabScreen(
                    ui = ui,
                    stagedEntries = stagedEntries,
                    onPickFiles = {
                        directPickTarget = null
                        filePicker.launch(arrayOf("*/*"))
                    },
                    onPickFolder = { folderPicker.launch(null) },
                    onPickMedia = {
                        mediaPicker.launch(
                            PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo)
                        )
                    },
                    onOpenTextComposer = { showTextComposer = true },
                    onReadClipboard = {
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        val clip = cm.primaryClip
                        if (clip == null || clip.itemCount == 0) {
                            NearlaneRuntime.setBanner("当前剪贴板为空")
                        } else {
                            val first = clip.getItemAt(0)
                            val clipUri = first.uri
                            val clipText = first.coerceToText(context)?.toString()?.trim().orEmpty()
                            when {
                                clipUri != null -> onStageFiles(listOf(clipUri))
                                clipText.isNotEmpty() -> onStageText(clipText, true)
                                else -> NearlaneRuntime.setBanner("剪贴板无可用文本或文件")
                            }
                        }
                    },
                    onRemoveStaged = onRemoveStaged,
                    onClearStaged = onClearStaged,
                    onTapPeer = { peer ->
                        if (stagedEntries.isNotEmpty()) {
                            onSendStaged(peer.address, peer.spkiHex)
                        } else {
                            directPickTarget = peer.address to peer.spkiHex
                            filePicker.launch(arrayOf("*/*"))
                        }
                    },
                    onPairPeer = onPairPeer,
                    onRefresh = onRefresh
                )

                MobileTab.SETTINGS -> SettingsTabScreen(
                    ui = ui,
                    onOpenPairing = {
                        onOpenPairing()
                        showPairOpenDialog = true
                    },
                    onOpenJoinPairing = { showPairJoinDialog = true },
                    onRevokeFleet = onRevokeFleet,
                    onRefresh = onRefresh,
                    onCheckUpdates = onCheckUpdates,
                    onOpenUrl = onOpenUrl
                )
            }
        }
    }
}

// MARK: - Tab 1: Receive (Calm AirDrop-Style Presence & Clean Inbox)

@Composable
private fun ReceiveTabScreen(
    ui: NearlaneUiState,
    onCopyAddr: (String) -> Unit,
    onSetVisibility: (String) -> Unit,
    onCopyReceivedText: (String) -> Unit,
    onDismissReceivedText: (String) -> Unit,
    onOpenReceivedFile: (String) -> Unit,
    onShareReceivedFile: (String) -> Unit
) {
    val palette = LocalNearlanePalette.current
    val pulseTransition = rememberInfiniteTransition(label = "radar")
    val pulseScale by pulseTransition.animateFloat(
        initialValue = 1.0f,
        targetValue = 1.48f,
        animationSpec = infiniteRepeatable(
            animation = tween(2200, easing = FastOutSlowInEasing),
            repeatMode = RepeatMode.Restart
        ),
        label = "pulseScale"
    )
    val pulseAlpha by pulseTransition.animateFloat(
        initialValue = 0.24f,
        targetValue = 0.0f,
        animationSpec = infiniteRepeatable(
            animation = tween(2200, easing = FastOutSlowInEasing),
            repeatMode = RepeatMode.Restart
        ),
        label = "pulseAlpha"
    )

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp)
    ) {
        // 1. Calm Hero Presence Stage
        item {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = 12.dp, bottom = 4.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(14.dp)
            ) {
                Box(
                    modifier = Modifier.size(116.dp),
                    contentAlignment = Alignment.Center
                ) {
                    if (ui.running && ui.visibility != "Stealth") {
                        Canvas(modifier = Modifier.fillMaxSize()) {
                            drawCircle(
                                color = palette.accent.copy(alpha = pulseAlpha),
                                radius = (size.minDimension / 2f) * (pulseScale / 1.48f)
                            )
                        }
                    }
                    Surface(
                        modifier = Modifier.size(68.dp),
                        shape = RoundedCornerShape(20.dp),
                        color = if (ui.visibility == "Stealth") palette.surfaceElevated else palette.accent
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            NearDockLogoMark(
                                tint = if (ui.visibility == "Stealth") palette.textSecondary else Color.White,
                                modifier = Modifier.size(40.dp)
                            )
                        }
                    }
                }

                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    Text(
                        text = ui.deviceName.ifBlank { Build.MODEL ?: "Android" },
                        style = MaterialTheme.typography.headlineSmall,
                        fontWeight = FontWeight.Bold,
                        color = palette.textPrimary
                    )

                    val addrText = if (ui.localIp.isNotEmpty()) "${ui.localIp}:${ui.listenPort}" else "UDP ${ui.listenPort}"
                    Surface(
                        shape = CircleShape,
                        color = palette.surface,
                        border = BorderStroke(0.5.dp, palette.divider),
                        modifier = Modifier
                            .clip(CircleShape)
                            .clickable(enabled = ui.localIp.isNotEmpty()) { onCopyAddr(addrText) }
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 7.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(8.dp)
                                    .clip(CircleShape)
                                    .background(if (ui.running) palette.online else Color(0xFFF59E0B))
                            )
                            Text(
                                text = if (ui.running) addrText else "正在启动本地引擎…",
                                style = MaterialTheme.typography.labelMedium,
                                fontFamily = FontFamily.Monospace,
                                color = palette.textPrimary
                            )
                            if (ui.localIp.isNotEmpty()) {
                                SmallVectorIcon(SmallIconKind.COPY, palette.textSecondary, 14.dp)
                            }
                        }
                    }
                }

                // Clean 3-Segment Visibility Pill Switcher
                Surface(
                    shape = CircleShape,
                    color = palette.surfaceElevated,
                    modifier = Modifier.fillMaxWidth(0.88f)
                ) {
                    Row(
                        modifier = Modifier.padding(4.dp),
                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        listOf(
                            "Everyone" to "所有人",
                            "FleetOnly" to "仅自有",
                            "Stealth" to "隐身"
                        ).forEach { (mode, label) ->
                            val selected = ui.visibility == mode
                            Surface(
                                shape = CircleShape,
                                color = if (selected) palette.surface else Color.Transparent,
                                shadowElevation = if (selected) 1.dp else 0.dp,
                                modifier = Modifier
                                    .weight(1f)
                                    .clip(CircleShape)
                                    .clickable { onSetVisibility(mode) }
                            ) {
                                Text(
                                    text = label,
                                    modifier = Modifier.padding(vertical = 8.dp),
                                    textAlign = TextAlign.Center,
                                    style = MaterialTheme.typography.labelMedium,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                    color = if (selected) palette.textPrimary else palette.textSecondary
                                )
                            }
                        }
                    }
                }
            }
        }

        // 2. Received Texts & Clipboard (shown cleanly only when present)
        if (ui.recentTexts.isNotEmpty()) {
            item {
                Text(
                    text = "收到的文本与剪贴板",
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = palette.textSecondary,
                    modifier = Modifier.padding(start = 4.dp)
                )
            }
            items(ui.recentTexts, key = { it.transferIdHex }) { snippet ->
                Surface(
                    shape = RoundedCornerShape(18.dp),
                    color = palette.surface,
                    border = BorderStroke(1.dp, palette.accent.copy(alpha = 0.28f))
                ) {
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Text(
                                    text = snippet.peerName,
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = FontWeight.SemiBold,
                                    color = palette.textPrimary
                                )
                                Surface(
                                    shape = CircleShape,
                                    color = palette.accentSoft
                                ) {
                                    Text(
                                        text = if (snippet.kind == "clipboard") "剪贴板" else "文本",
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                                        style = MaterialTheme.typography.labelSmall,
                                        color = palette.accent
                                    )
                                }
                            }
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp)
                            ) {
                                Button(
                                    onClick = { onCopyReceivedText(snippet.text) },
                                    shape = CircleShape,
                                    contentPadding = PaddingValues(horizontal = 14.dp, vertical = 0.dp),
                                    modifier = Modifier.height(32.dp),
                                    colors = ButtonDefaults.buttonColors(containerColor = palette.accent)
                                ) {
                                    Text("复制", style = MaterialTheme.typography.labelMedium)
                                }
                                IconButton(
                                    onClick = { onDismissReceivedText(snippet.transferIdHex) },
                                    modifier = Modifier.size(32.dp)
                                ) {
                                    SmallVectorIcon(SmallIconKind.CLOSE, palette.textSecondary, 16.dp)
                                }
                            }
                        }
                        Text(
                            text = snippet.text,
                            style = MaterialTheme.typography.bodyMedium,
                            fontFamily = FontFamily.Monospace,
                            color = palette.textPrimary,
                            maxLines = 5,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
            }
        }

        // 3. Recently Received Files (single grouped surface with hairline dividers)
        if (ui.receivedFiles.isNotEmpty()) {
            item {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = "最近接收",
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.SemiBold,
                        color = palette.textSecondary
                    )
                    Text(
                        text = "已同步至系统下载与相册",
                        style = MaterialTheme.typography.labelSmall,
                        color = palette.textSecondary
                    )
                }
            }
            item {
                Surface(
                    shape = RoundedCornerShape(18.dp),
                    color = palette.surface,
                    border = BorderStroke(0.5.dp, palette.divider)
                ) {
                    Column(modifier = Modifier.fillMaxWidth()) {
                        val shown = ui.receivedFiles.take(10)
                        shown.forEachIndexed { idx, rf ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { onOpenReceivedFile(rf.absolutePath) }
                                    .padding(horizontal = 16.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp)
                            ) {
                                Surface(
                                    modifier = Modifier.size(38.dp),
                                    shape = RoundedCornerShape(10.dp),
                                    color = palette.surfaceElevated
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        CategoryVectorIcon(SendCategoryIcon.FILE, palette.accent, 18.dp)
                                    }
                                }
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = rf.name,
                                        style = MaterialTheme.typography.bodyMedium,
                                        fontWeight = FontWeight.Medium,
                                        color = palette.textPrimary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                    Text(
                                        text = formatBytes(rf.sizeBytes),
                                        style = MaterialTheme.typography.labelSmall,
                                        color = palette.textSecondary
                                    )
                                }
                                if (rf.name.endsWith(".apk", ignoreCase = true)) {
                                    Surface(
                                        shape = CircleShape,
                                        color = palette.accentSoft
                                    ) {
                                        Text(
                                            text = "安装",
                                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                                            style = MaterialTheme.typography.labelSmall,
                                            fontWeight = FontWeight.SemiBold,
                                            color = palette.accent
                                        )
                                    }
                                }
                                IconButton(
                                    onClick = { onShareReceivedFile(rf.absolutePath) },
                                    modifier = Modifier.size(34.dp)
                                ) {
                                    SmallVectorIcon(SmallIconKind.SHARE, palette.textSecondary, 18.dp)
                                }
                            }
                            if (idx < shown.lastIndex) {
                                HorizontalDivider(
                                    modifier = Modifier.padding(start = 66.dp),
                                    thickness = 0.5.dp,
                                    color = palette.divider
                                )
                            }
                        }
                    }
                }
            }
        } else if (ui.recentTexts.isEmpty()) {
            item {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 18.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    Text(
                        text = if (ui.visibility == "Stealth") "当前处于隐身模式，局域网设备无法发现本机" else "等待同一局域网内的设备发送…",
                        style = MaterialTheme.typography.bodyMedium,
                        color = palette.textSecondary,
                        textAlign = TextAlign.Center
                    )
                    Text(
                        text = "接收的文件会自动同步至系统「下载/Nearlane」与相册",
                        style = MaterialTheme.typography.labelSmall,
                        color = palette.textSecondary.copy(alpha = 0.75f),
                        textAlign = TextAlign.Center
                    )
                }
            }
        }
    }
}

// MARK: - Tab 2: Send (Clean 5-Category Bento + Horizontal Queue + Nearby Peers)

@Composable
private fun SendTabScreen(
    ui: NearlaneUiState,
    stagedEntries: List<AndroidStagedEntry>,
    onPickFiles: () -> Unit,
    onPickFolder: () -> Unit,
    onPickMedia: () -> Unit,
    onOpenTextComposer: () -> Unit,
    onReadClipboard: () -> Unit,
    onRemoveStaged: (String) -> Unit,
    onClearStaged: () -> Unit,
    onTapPeer: (PeerUiModel) -> Unit,
    onPairPeer: (PeerUiModel) -> Unit,
    onRefresh: () -> Unit
) {
    val palette = LocalNearlanePalette.current

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(18.dp)
    ) {
        // 1. Clean 5-Category Bento Selector
        item {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    text = "选择内容",
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = palette.textSecondary,
                    modifier = Modifier.padding(start = 4.dp)
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    SendCategoryBentoTile(SendCategoryIcon.FILE, "文件", !ui.busy, Modifier.weight(1f), onPickFiles)
                    SendCategoryBentoTile(SendCategoryIcon.FOLDER, "文件夹", !ui.busy, Modifier.weight(1f), onPickFolder)
                    SendCategoryBentoTile(SendCategoryIcon.MEDIA, "媒体", !ui.busy, Modifier.weight(1f), onPickMedia)
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    SendCategoryBentoTile(SendCategoryIcon.TEXT, "文本", !ui.busy, Modifier.weight(1f), onOpenTextComposer)
                    SendCategoryBentoTile(SendCategoryIcon.CLIPBOARD, "剪贴板", !ui.busy, Modifier.weight(1f), onReadClipboard)
                }
            }
        }

        // 2. Compact Horizontal Staged Selection Strip (never pushes devices off-screen!)
        if (stagedEntries.isNotEmpty()) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "已选 ${stagedEntries.size} 项 · 点下方设备发送",
                            style = MaterialTheme.typography.labelLarge,
                            fontWeight = FontWeight.SemiBold,
                            color = palette.accent
                        )
                        Text(
                            text = "清空",
                            style = MaterialTheme.typography.labelMedium,
                            color = palette.textSecondary,
                            modifier = Modifier
                                .clip(RoundedCornerShape(6.dp))
                                .clickable { onClearStaged() }
                                .padding(horizontal = 6.dp, vertical = 2.dp)
                        )
                    }
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        items(stagedEntries, key = { it.id }) { entry ->
                            Surface(
                                shape = CircleShape,
                                color = palette.surface,
                                border = BorderStroke(0.5.dp, palette.divider)
                            ) {
                                Row(
                                    modifier = Modifier.padding(start = 12.dp, end = 6.dp, top = 7.dp, bottom = 7.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                                ) {
                                    CategoryVectorIcon(entry.icon, palette.accent, 15.dp)
                                    Text(
                                        text = entry.label,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = palette.textPrimary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.widthIn(max = 150.dp)
                                    )
                                    Box(
                                        modifier = Modifier
                                            .size(22.dp)
                                            .clip(CircleShape)
                                            .clickable { onRemoveStaged(entry.id) },
                                        contentAlignment = Alignment.Center
                                    ) {
                                        SmallVectorIcon(SmallIconKind.CLOSE, palette.textSecondary, 12.dp)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3. Nearby Discovered Devices
        item {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = "附近设备",
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = palette.textSecondary
                )
                Text(
                    text = "${ui.peers.size} 台在线",
                    style = MaterialTheme.typography.labelSmall,
                    color = if (ui.peers.isNotEmpty()) palette.online else palette.textSecondary
                )
            }
        }

        if (ui.peers.isEmpty()) {
            item {
                Surface(
                    shape = RoundedCornerShape(20.dp),
                    color = palette.surface,
                    border = BorderStroke(0.5.dp, palette.divider)
                ) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 24.dp, vertical = 28.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        SmallVectorIcon(SmallIconKind.WIFI, palette.textSecondary, 28.dp)
                        Text(
                            text = "暂未发现附近设备",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                            color = palette.textPrimary
                        )
                        Text(
                            text = "请确保对方已打开 Nearlane 并连接同一 Wi-Fi，或点击右上角「手动 IP」直连。",
                            style = MaterialTheme.typography.bodySmall,
                            color = palette.textSecondary,
                            textAlign = TextAlign.Center
                        )
                        Spacer(modifier = Modifier.height(4.dp))
                        OutlinedButton(
                            onClick = onRefresh,
                            shape = CircleShape,
                            border = BorderStroke(0.8.dp, palette.divider)
                        ) {
                            Text("重新扫描", color = palette.textPrimary)
                        }
                    }
                }
            }
        } else {
            item {
                Surface(
                    shape = RoundedCornerShape(20.dp),
                    color = palette.surface,
                    border = BorderStroke(0.5.dp, palette.divider)
                ) {
                    Column(modifier = Modifier.fillMaxWidth()) {
                        ui.peers.forEachIndexed { idx, peer ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable(enabled = !ui.busy) { onTapPeer(peer) }
                                    .padding(horizontal = 16.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp)
                            ) {
                                Surface(
                                    modifier = Modifier.size(44.dp),
                                    shape = CircleShape,
                                    color = if (peer.isFleet) palette.accentSoft else palette.surfaceElevated
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        SmallVectorIcon(
                                            if (peer.isFleet) SmallIconKind.SHIELD else SmallIconKind.LAPTOP,
                                            if (peer.isFleet) palette.accent else palette.textPrimary,
                                            20.dp
                                        )
                                    }
                                }
                                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(
                                        text = peer.name,
                                        style = MaterialTheme.typography.titleSmall,
                                        fontWeight = FontWeight.SemiBold,
                                        color = palette.textPrimary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                    Text(
                                        text = "${peer.address} · ${if (peer.isFleet) "自有设备" else "访客"}",
                                        style = MaterialTheme.typography.labelSmall,
                                        fontFamily = FontFamily.Monospace,
                                        color = palette.textSecondary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                }
                                if (!peer.isFleet) {
                                    Surface(
                                        shape = CircleShape,
                                        color = palette.accentSoft,
                                        modifier = Modifier
                                            .clip(CircleShape)
                                            .clickable(enabled = !ui.busy) { onPairPeer(peer) }
                                    ) {
                                        Text(
                                            text = "设为自有",
                                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                                            style = MaterialTheme.typography.labelMedium,
                                            fontWeight = FontWeight.Medium,
                                            color = palette.accent
                                        )
                                    }
                                }
                                if (stagedEntries.isNotEmpty()) {
                                    Button(
                                        enabled = !ui.busy,
                                        onClick = { onTapPeer(peer) },
                                        shape = CircleShape,
                                        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 0.dp),
                                        modifier = Modifier.height(36.dp),
                                        colors = ButtonDefaults.buttonColors(containerColor = palette.accent)
                                    ) {
                                        Text("发送", style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold)
                                    }
                                } else {
                                    Surface(
                                        shape = CircleShape,
                                        color = palette.surfaceElevated
                                    ) {
                                        Text(
                                            text = "发文件",
                                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                                            style = MaterialTheme.typography.labelMedium,
                                            color = palette.textPrimary
                                        )
                                    }
                                }
                            }
                            if (idx < ui.peers.lastIndex) {
                                HorizontalDivider(
                                    modifier = Modifier.padding(start = 72.dp),
                                    thickness = 0.5.dp,
                                    color = palette.divider
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SendCategoryBentoTile(
    icon: SendCategoryIcon,
    label: String,
    enabled: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit
) {
    val palette = LocalNearlanePalette.current
    Surface(
        modifier = modifier
            .height(82.dp)
            .clip(RoundedCornerShape(18.dp))
            .clickable(enabled = enabled, onClick = onClick),
        shape = RoundedCornerShape(18.dp),
        color = palette.surface,
        border = BorderStroke(0.5.dp, palette.divider)
    ) {
        Column(
            modifier = Modifier.fillMaxSize().padding(horizontal = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center
        ) {
            CategoryVectorIcon(
                kind = icon,
                tint = if (enabled) palette.accent else palette.textSecondary.copy(alpha = 0.5f),
                sizeDp = 24.dp
            )
            Spacer(modifier = Modifier.height(8.dp))
            Text(
                text = label,
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.Medium,
                color = if (enabled) palette.textPrimary else palette.textSecondary,
                maxLines = 1
            )
        }
    }
}

// MARK: - Tab 3: Settings (Grouped Native List — Zero Visual Noise)

@Composable
private fun SettingsTabScreen(
    ui: NearlaneUiState,
    onOpenPairing: () -> Unit,
    onOpenJoinPairing: () -> Unit,
    onRevokeFleet: (FleetMemberUiModel) -> Unit,
    onRefresh: () -> Unit,
    onCheckUpdates: () -> Unit,
    onOpenUrl: (String) -> Unit
) {
    val palette = LocalNearlanePalette.current
    val upd = ui.updateInfo

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp)
    ) {
        // Group 1: My Fleet & Pairing
        item {
            SettingsGroup(title = "自有设备与配对") {
                SettingsRow(
                    title = "已配对自有设备",
                    subtitle = if (ui.fleetMembers.isEmpty()) {
                        "暂未配对其他设备 · 可在「发送」页点访客旁「设为自有」一键配对"
                    } else {
                        "共 ${ui.fleetMembers.size} 台已信任设备 · 互传免确认自动接收"
                    }
                )
                ui.fleetMembers.forEach { member ->
                    HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = palette.divider)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp)
                    ) {
                        Surface(
                            modifier = Modifier.size(34.dp),
                            shape = CircleShape,
                            color = palette.accentSoft
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                SmallVectorIcon(SmallIconKind.SHIELD, palette.accent, 16.dp)
                            }
                        }
                        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
                            Text(
                                text = member.deviceName,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium,
                                color = palette.textPrimary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                            Text(
                                text = "ID ${member.shortId} · 免确认直传",
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace,
                                color = palette.textSecondary
                            )
                        }
                        TextButton(onClick = { onRevokeFleet(member) }) {
                            Text("移除", color = palette.danger, style = MaterialTheme.typography.labelMedium)
                        }
                    }
                }
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = palette.divider)
                SettingsRow(
                    title = "生成配对链接",
                    subtitle = "开启 120 秒配对窗口，供电脑或其他手机加入",
                    showChevron = true,
                    onClick = onOpenPairing
                )
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = palette.divider)
                SettingsRow(
                    title = "加入已有配对",
                    subtitle = "粘贴对方的 nearlane://pair?... 链接",
                    showChevron = true,
                    onClick = onOpenJoinPairing
                )
            }
        }

        // Group 2: Storage & Network
        item {
            SettingsGroup(title = "存储与传输") {
                SettingsRow(
                    title = "接收保存位置",
                    subtitle = "系统「下载/Nearlane」，照片与视频自动同步至相册"
                )
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = palette.divider)
                SettingsRow(
                    title = "传输通道",
                    subtitle = if (ui.running) "QUIC mTLS 1.3 · UDP ${ui.listenPort} · 零公网连接" else "引擎未运行"
                )
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = palette.divider)
                SettingsRow(
                    title = "刷新本地引擎与发现",
                    subtitle = "重新广播 mDNS 并同步已接收文件",
                    showChevron = true,
                    onClick = onRefresh
                )
            }
        }

        // Group 3: About & Updates
        item {
            SettingsGroup(title = "关于与更新") {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Surface(
                        modifier = Modifier.size(42.dp),
                        shape = RoundedCornerShape(12.dp),
                        color = palette.accent
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            NearDockLogoMark(Color.White, Modifier.size(26.dp))
                        }
                    }
                    Column(modifier = Modifier.weight(1f)) {
                        Text("Nearlane", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Bold, color = palette.textPrimary)
                        Text("v${upd.currentVersion} · 零账号离线近场直传", style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
                    }
                }
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = palette.divider)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(enabled = !upd.checking) { onCheckUpdates() }
                        .padding(16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            text = if (upd.checking) "正在检查更新…" else stringResource(R.string.action_check_updates),
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.Medium,
                            color = palette.textPrimary
                        )
                        if (upd.message.isNotEmpty()) {
                            Text(
                                text = upd.message,
                                style = MaterialTheme.typography.labelSmall,
                                color = if (upd.hasUpdate) palette.accent else palette.textSecondary
                            )
                        }
                    }
                    when {
                        upd.checking -> CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp, color = palette.accent)
                        upd.hasUpdate && upd.downloadUrl.isNotEmpty() -> {
                            Button(
                                onClick = { onOpenUrl(upd.downloadUrl) },
                                shape = CircleShape,
                                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 0.dp),
                                modifier = Modifier.height(32.dp),
                                colors = ButtonDefaults.buttonColors(containerColor = palette.accent)
                            ) {
                                Text("下载 APK", style = MaterialTheme.typography.labelMedium)
                            }
                        }
                        upd.checked -> {
                            TextButton(onClick = { onOpenUrl(upd.releaseUrl) }) {
                                Text("Release", color = palette.accent)
                            }
                        }
                        else -> SmallVectorIcon(SmallIconKind.CHEVRON, palette.textSecondary, 16.dp)
                    }
                }
            }
        }
    }
}

@Composable
private fun SettingsGroup(title: String, content: @Composable ColumnScope.() -> Unit) {
    val palette = LocalNearlanePalette.current
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.SemiBold,
            color = palette.textSecondary,
            modifier = Modifier.padding(start = 6.dp)
        )
        Surface(
            shape = RoundedCornerShape(18.dp),
            color = palette.surface,
            border = BorderStroke(0.5.dp, palette.divider)
        ) {
            Column(modifier = Modifier.fillMaxWidth(), content = content)
        }
    }
}

@Composable
private fun SettingsRow(
    title: String,
    subtitle: String,
    showChevron: Boolean = false,
    onClick: (() -> Unit)? = null
) {
    val palette = LocalNearlanePalette.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween
    ) {
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = palette.textPrimary)
            Text(subtitle, style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
        }
        if (showChevron) {
            SmallVectorIcon(SmallIconKind.CHEVRON, palette.textSecondary, 16.dp)
        }
    }
}

// MARK: - Global Overlays: Floating Transfer Pill & Focused Modal Dialogs

@Composable
private fun FloatingTransferPill(
    transfer: ActiveTransferUiModel,
    onDismiss: () -> Unit
) {
    val palette = LocalNearlanePalette.current
    val isFailed = transfer.status == "failed"
    val isDone = transfer.status == "completed"
    val pct = if (transfer.totalBytes > 0L) {
        (transfer.bytesTransferred.toFloat() / transfer.totalBytes.toFloat()).coerceIn(0f, 1f)
    } else if (isDone) 1f else 0f

    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp),
        shape = RoundedCornerShape(16.dp),
        color = if (isFailed) palette.dangerSoft else palette.surface,
        border = BorderStroke(
            1.dp,
            when {
                isFailed -> palette.danger.copy(alpha = 0.5f)
                isDone -> palette.online.copy(alpha = 0.5f)
                else -> palette.accent.copy(alpha = 0.4f)
            }
        ),
        shadowElevation = 4.dp
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Text(
                    text = when (transfer.direction) {
                        "pair" -> "配对 · ${transfer.peerName}"
                        "send" -> "发送至 ${transfer.peerName}"
                        else -> "接收自 ${transfer.peerName}"
                    },
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = palette.textPrimary,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                val rightMeta = when {
                    isFailed -> "失败"
                    isDone -> if (transfer.direction == "pair") "已配对" else "已完成"
                    transfer.status == "waiting_approval" -> "等待确认"
                    transfer.speedBytesPerSec > 0L -> "${formatBytes(transfer.speedBytesPerSec)}/s"
                    else -> transfer.status
                }
                Text(
                    text = rightMeta,
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    color = when {
                        isFailed -> palette.danger
                        isDone -> palette.online
                        else -> palette.accent
                    }
                )
                if (!transfer.isActive) {
                    Spacer(modifier = Modifier.width(6.dp))
                    Box(
                        modifier = Modifier
                            .size(24.dp)
                            .clip(CircleShape)
                            .clickable(onClick = onDismiss),
                        contentAlignment = Alignment.Center
                    ) {
                        SmallVectorIcon(SmallIconKind.CLOSE, palette.textSecondary, 14.dp)
                    }
                }
            }

            if (transfer.direction == "pair" && transfer.itemNames.isNotEmpty()) {
                Text(
                    text = transfer.itemNames.first(),
                    style = MaterialTheme.typography.labelMedium,
                    fontFamily = FontFamily.Monospace,
                    color = if (isDone) palette.online else palette.accent,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis
                )
            } else if (transfer.isActive || isDone) {
                LinearProgressIndicator(
                    progress = { pct },
                    modifier = Modifier.fillMaxWidth().height(5.dp).clip(CircleShape),
                    color = if (isDone) palette.online else palette.accent,
                    trackColor = palette.surfaceElevated
                )
            }
            if (!transfer.errorMessage.isNullOrBlank()) {
                Text(
                    text = transfer.errorMessage,
                    style = MaterialTheme.typography.labelSmall,
                    color = palette.danger,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis
                )
            }
        }
    }
}

@Composable
private fun GuestApprovalModal(
    offer: GuestOfferUiModel,
    onAccept: () -> Unit,
    onDecline: () -> Unit
) {
    val palette = LocalNearlanePalette.current
    AlertDialog(
        onDismissRequest = {},
        containerColor = palette.surface,
        shape = RoundedCornerShape(24.dp),
        title = {
            Column(
                modifier = Modifier.fillMaxWidth(),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Text(
                    text = if (offer.isPairingRequest) "收到配对请求" else "收到传输请求",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.Bold,
                    color = palette.textPrimary
                )
                Surface(
                    shape = CircleShape,
                    color = palette.accentSoft
                ) {
                    Text(
                        text = "SAS  ${formatSasCode(offer.sasCode)}",
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.Bold,
                        fontSize = 18.sp,
                        color = palette.accent
                    )
                }
            }
        },
        text = {
            Column(
                modifier = Modifier.fillMaxWidth(),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                Text(
                    text = "来自 ${offer.peerName}",
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = palette.textPrimary
                )
                if (offer.isPairingRequest) {
                    Text(
                        text = "请核对双方 6 位验证码一致。确认后将互相加入「自有设备」，此后互传免弹窗自动接收。",
                        style = MaterialTheme.typography.bodySmall,
                        color = palette.textSecondary,
                        textAlign = TextAlign.Center
                    )
                } else {
                    Text(
                        text = "${offer.totalEntries} 项 · ${formatBytes(offer.totalBytes)}",
                        style = MaterialTheme.typography.labelMedium,
                        color = palette.textSecondary
                    )
                    if (offer.fileNames.isNotEmpty()) {
                        Text(
                            text = offer.fileNames.joinToString("、"),
                            style = MaterialTheme.typography.bodySmall,
                            color = palette.textSecondary,
                            textAlign = TextAlign.Center,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
            }
        },
        confirmButton = {
            Button(
                onClick = onAccept,
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = palette.accent)
            ) {
                Text(
                    if (offer.isPairingRequest) "确认配对" else stringResource(R.string.guest_accept),
                    fontWeight = FontWeight.SemiBold
                )
            }
        },
        dismissButton = {
            OutlinedButton(
                onClick = onDecline,
                shape = CircleShape,
                border = BorderStroke(0.8.dp, palette.divider)
            ) {
                Text(stringResource(R.string.guest_decline), color = palette.textPrimary)
            }
        }
    )
}

@Composable
private fun TextComposerDialog(
    peers: List<PeerUiModel>,
    busy: Boolean,
    onDismiss: () -> Unit,
    onStage: (String) -> Unit,
    onSendDirect: (PeerUiModel, String) -> Unit
) {
    val palette = LocalNearlanePalette.current
    val context = LocalContext.current
    var draft by remember { mutableStateOf("") }
    val firstPeer = peers.firstOrNull()

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = palette.surface,
        shape = RoundedCornerShape(22.dp),
        title = { Text("发送文本", fontWeight = FontWeight.Bold, color = palette.textPrimary) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    placeholder = { Text("输入文字、代码片段或链接…") },
                    minLines = 4,
                    maxLines = 8,
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier.fillMaxWidth()
                )
                TextButton(
                    onClick = {
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        val clip = cm.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
                        if (clip.isNotBlank()) draft = clip
                    }
                ) {
                    Text("粘贴剪贴板", color = palette.accent)
                }
            }
        },
        confirmButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(
                    enabled = draft.isNotBlank(),
                    shape = CircleShape,
                    onClick = { onStage(draft) }
                ) {
                    Text("加入队列")
                }
                if (firstPeer != null) {
                    Button(
                        enabled = !busy && draft.isNotBlank(),
                        shape = CircleShape,
                        colors = ButtonDefaults.buttonColors(containerColor = palette.accent),
                        onClick = { onSendDirect(firstPeer, draft.trim()) }
                    ) {
                        Text("发给 ${firstPeer.name.take(8)}")
                    }
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = palette.textSecondary)
            }
        }
    )
}

@Composable
private fun ManualTargetDialog(
    initialAddr: String,
    stagedCount: Int,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit
) {
    val palette = LocalNearlanePalette.current
    var addr by remember { mutableStateOf(initialAddr) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = palette.surface,
        shape = RoundedCornerShape(22.dp),
        title = { Text("手动输入目标地址", fontWeight = FontWeight.Bold, color = palette.textPrimary) },
        text = {
            OutlinedTextField(
                value = addr,
                onValueChange = { addr = it },
                placeholder = { Text("如 192.168.40.214:53318") },
                singleLine = true,
                shape = RoundedCornerShape(14.dp),
                modifier = Modifier.fillMaxWidth()
            )
        },
        confirmButton = {
            Button(
                enabled = addr.trim().contains(':'),
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = palette.accent),
                onClick = { onConfirm(addr.trim()) }
            ) {
                Text(if (stagedCount > 0) "发送 ($stagedCount 项)" else "选择文件发送")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = palette.textSecondary)
            }
        }
    )
}

@Composable
private fun PairOpenDialog(
    pairingUri: String,
    onCopy: (String) -> Unit,
    onDismiss: () -> Unit
) {
    val palette = LocalNearlanePalette.current
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = palette.surface,
        shape = RoundedCornerShape(22.dp),
        title = { Text("生成配对链接（120s）", fontWeight = FontWeight.Bold, color = palette.textPrimary) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    text = "在另一台设备的 Nearlane「设置 → 加入配对」中粘贴下方链接，完成后互传免确认：",
                    style = MaterialTheme.typography.bodySmall,
                    color = palette.textSecondary
                )
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = palette.surfaceElevated
                ) {
                    Text(
                        text = pairingUri.ifEmpty { "正在生成配对链接…" },
                        modifier = Modifier.padding(12.dp),
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = palette.textPrimary
                    )
                }
            }
        },
        confirmButton = {
            Button(
                enabled = pairingUri.isNotEmpty(),
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = palette.accent),
                onClick = { onCopy(pairingUri) }
            ) {
                Text("复制链接")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("关闭", color = palette.textSecondary)
            }
        }
    )
}

@Composable
private fun PairJoinDialog(
    busy: Boolean,
    onJoin: (String) -> Unit,
    onDismiss: () -> Unit
) {
    val palette = LocalNearlanePalette.current
    var uri by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = palette.surface,
        shape = RoundedCornerShape(22.dp),
        title = { Text("加入自有设备配对", fontWeight = FontWeight.Bold, color = palette.textPrimary) },
        text = {
            OutlinedTextField(
                value = uri,
                onValueChange = { uri = it },
                placeholder = { Text("粘贴 nearlane://pair?... 链接") },
                singleLine = true,
                shape = RoundedCornerShape(14.dp),
                modifier = Modifier.fillMaxWidth()
            )
        },
        confirmButton = {
            Button(
                enabled = !busy && uri.trim().startsWith("nearlane://"),
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = palette.accent),
                onClick = { onJoin(uri.trim()) }
            ) {
                Text("加入配对")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = palette.textSecondary)
            }
        }
    )
}
