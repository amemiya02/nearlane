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
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import android.webkit.MimeTypeMap
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID
import java.util.concurrent.Executors

private val SignalVermilion = Color(0xFFD93B18)
private val SignalVermilionLight = Color(0xFFF05432)
private val CarbonSurface = Color(0xFF14161A)
private val CarbonCard = Color(0xFF1C1F25)
private val CarbonTile = Color(0xFF232730)
private val OnlineGreen = Color(0xFF22C55E)

enum class SendCategoryIcon {
    FILE, FOLDER, MEDIA, TEXT, CLIPBOARD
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

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) {
        ensureServiceStarted()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        extractSharedUris(intent)
        requestRuntimePermissionsIfNeeded()
        ensureServiceStarted()

        setContent {
            val scheme = darkColorScheme(
                primary = SignalVermilionLight,
                onPrimary = Color.White,
                background = CarbonSurface,
                surface = CarbonCard,
                onBackground = Color(0xFFF3F4F6),
                onSurface = Color(0xFFF3F4F6)
            )
            MaterialTheme(colorScheme = scheme) {
                NearlaneAndroidApp(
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
                                NearlaneRuntime.refreshFromEngine()
                            }
                        }
                    },
                    onRespondGuest = { offerId, accept, block ->
                        ioExecutor.execute {
                            val h = NearlaneRuntime.nativeHandle
                            if (h != 0L) {
                                NearlaneFfiBridge.nativeGuestRespond(h, offerId, accept, block)
                                NearlaneRuntime.refreshFromEngine()
                            }
                        }
                    },
                    onOpenPairing = {
                        ioExecutor.execute {
                            val h = NearlaneRuntime.nativeHandle
                            if (h != 0L) {
                                val uri = NearlaneFfiBridge.nativePairOpen(h)
                                NearlaneRuntime.setPairingUri(uri)
                                NearlaneRuntime.setBanner("配对窗口已开启（120 秒有效）")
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
                                    NearlaneRuntime.setBanner("已配对：${obj.optString("device_name")}")
                                } else {
                                    NearlaneRuntime.setBanner("配对失败：${obj.optString("error", res)}")
                                }
                                NearlaneRuntime.refreshFromEngine()
                            }
                        }
                    },
                    onRefresh = {
                        ensureServiceStarted()
                        ioExecutor.execute { NearlaneRuntime.refreshAndSyncReceived(applicationContext) }
                    },
                    onCheckUpdates = {
                        val ver = runCatching {
                            packageManager.getPackageInfo(packageName, 0).versionName ?: "0.1.1"
                        }.getOrDefault("0.1.1")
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
            NearlaneRuntime.setBanner("已添加 $added 项到待发送队列，请点击下方设备发送")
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
        NearlaneRuntime.setBanner("已添加文件夹「$name」到待发送队列（将保留完整目录结构）")
    }

    private fun stageText(text: String, isClipboard: Boolean) {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return
        val oneLine = trimmed.replace('\n', ' ')
        val preview = if (oneLine.length > 42) oneLine.take(42) + "…" else oneLine
        stagedEntries.add(
            AndroidStagedEntry(
                label = preview,
                badge = if (isClipboard) "剪贴板" else "文本",
                icon = if (isClipboard) SendCategoryIcon.CLIPBOARD else SendCategoryIcon.TEXT,
                payload = AndroidStagedPayload.TextSnippet(trimmed, isClipboard)
            )
        )
        NearlaneRuntime.setBanner(if (isClipboard) "已读取剪贴板并加入待发送队列" else "文本已加入待发送队列")
    }

    private fun extractSharedUris(intent: Intent?) {
        if (intent == null) return
        when (intent.action) {
            Intent.ACTION_SEND -> {
                @Suppress("DEPRECATION")
                val uri = intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
                if (uri != null) {
                    stageFileUris(listOf(uri), isMedia = intent.type?.startsWith("image/") == true || intent.type?.startsWith("video/") == true)
                } else {
                    val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)
                    if (!sharedText.isNullOrBlank()) {
                        stageText(sharedText, isClipboard = false)
                    }
                }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                @Suppress("DEPRECATION")
                val uris = intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)
                if (!uris.isNullOrEmpty()) {
                    stageFileUris(uris, isMedia = intent.type?.startsWith("image/") == true || intent.type?.startsWith("video/") == true)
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

    private fun sendStagedBatchAsync(targetAddr: String, spkiHex: String?) {
        val snapshot = stagedEntries.toList()
        if (targetAddr.isBlank() || snapshot.isEmpty()) return
        val sentIds = snapshot.map { it.id }.toSet()

        ioExecutor.execute {
            val h = NearlaneRuntime.nativeHandle
            if (h == 0L) {
                NearlaneRuntime.setBanner("本地引擎尚未就绪，请稍后重试")
                return@execute
            }
            NearlaneRuntime.setBusy(true)
            NearlaneRuntime.setBanner("正在向 $targetAddr 发送 ${snapshot.size} 个项目…")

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

            var tempDir: java.io.File? = null
            var totalCommitted = 0L
            var totalBytes = 0L
            var errorMsg: String? = null

            try {
                if (fileUris.isNotEmpty() || folderTrees.isNotEmpty()) {
                    val (dir, paths) = NearlaneRuntime.stageUrisToTempPaths(this, fileUris, folderTrees)
                    tempDir = dir
                    if (paths.isNotEmpty()) {
                        val jsonPaths = JSONArray(paths).toString()
                        val raw = NearlaneFfiBridge.nativeSendFiles(h, targetAddr.trim(), spkiHex, jsonPaths)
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
                    NearlaneRuntime.setBanner("发送成功：$totalCommitted 项 (${formatBytes(totalBytes)})")
                } else {
                    NearlaneRuntime.setBanner("发送失败：$errorMsg")
                }
            } catch (e: Exception) {
                NearlaneRuntime.setBanner("发送异常：${e.message}")
            } finally {
                tempDir?.deleteRecursively()
                NearlaneRuntime.setBusy(false)
                NearlaneRuntime.refreshFromEngine()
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
                NearlaneRuntime.setBanner(if (isClipboard) "剪贴板已发送至 $targetAddr" else "文本已发送至 $targetAddr")
            } else {
                NearlaneRuntime.setBanner("文本发送失败：${obj.optString("error", raw)}")
            }
        }
    }

    private fun openOrShareReceivedFile(filePath: String, shareOnly: Boolean) {
        val file = File(filePath)
        if (!file.exists()) {
            NearlaneRuntime.setBanner("文件不存在或已被移除")
            return
        }
        val uri = runCatching {
            FileProvider.getUriForFile(this, "$packageName.fileprovider", file)
        }.getOrNull() ?: return
        val ext = file.extension.lowercase()
        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "*/*"
        val intent = if (shareOnly) {
            Intent(Intent.ACTION_SEND).apply {
                type = mime
                putExtra(Intent.EXTRA_STREAM, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
        } else {
            Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, mime)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
        }
        runCatching {
            startActivity(Intent.createChooser(intent, file.name))
        }.onFailure {
            NearlaneRuntime.setBanner("未找到可打开此文件的应用，文件已同步至系统「下载/Nearlane」")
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

@Composable
private fun CategoryVectorIcon(kind: SendCategoryIcon, tint: Color, modifier: Modifier = Modifier) {
    Canvas(modifier = modifier.size(22.dp)) {
        val w = size.width
        val h = size.height
        val stroke = Stroke(width = w * 0.095f, cap = StrokeCap.Round, join = StrokeJoin.Round)
        when (kind) {
            SendCategoryIcon.FILE -> {
                val p = Path().apply {
                    moveTo(w * 0.22f, h * 0.12f)
                    lineTo(w * 0.60f, h * 0.12f)
                    lineTo(w * 0.80f, h * 0.32f)
                    lineTo(w * 0.80f, h * 0.88f)
                    lineTo(w * 0.22f, h * 0.88f)
                    close()
                }
                drawPath(p, color = tint, style = stroke)
                drawLine(tint, Offset(w * 0.60f, h * 0.12f), Offset(w * 0.60f, h * 0.32f), strokeWidth = stroke.width, cap = StrokeCap.Round)
                drawLine(tint, Offset(w * 0.60f, h * 0.32f), Offset(w * 0.80f, h * 0.32f), strokeWidth = stroke.width, cap = StrokeCap.Round)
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
                    cornerRadius = CornerRadius(w * 0.10f, w * 0.10f),
                    style = stroke
                )
                drawCircle(color = tint, radius = w * 0.08f, center = Offset(w * 0.34f, h * 0.38f))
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
                drawLine(tint, Offset(w * 0.16f, h * 0.28f), Offset(w * 0.84f, h * 0.28f), strokeWidth = stroke.width, cap = StrokeCap.Round)
                drawLine(tint, Offset(w * 0.16f, h * 0.50f), Offset(w * 0.84f, h * 0.50f), strokeWidth = stroke.width, cap = StrokeCap.Round)
                drawLine(tint, Offset(w * 0.16f, h * 0.72f), Offset(w * 0.58f, h * 0.72f), strokeWidth = stroke.width, cap = StrokeCap.Round)
            }
            SendCategoryIcon.CLIPBOARD -> {
                drawRoundRect(
                    color = tint,
                    topLeft = Offset(w * 0.20f, h * 0.22f),
                    size = Size(w * 0.60f, h * 0.68f),
                    cornerRadius = CornerRadius(w * 0.08f, w * 0.08f),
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
private fun CategorySendTile(
    icon: SendCategoryIcon,
    label: String,
    enabled: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit
) {
    Surface(
        modifier = modifier
            .clip(RoundedCornerShape(14.dp))
            .clickable(enabled = enabled, onClick = onClick),
        color = CarbonTile,
        shape = RoundedCornerShape(14.dp),
        border = BorderStroke(1.dp, SignalVermilionLight.copy(alpha = if (enabled) 0.26f else 0.10f))
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 14.dp, horizontal = 6.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(7.dp)
        ) {
            CategoryVectorIcon(
                kind = icon,
                tint = if (enabled) SignalVermilionLight else Color(0xFF6B7280)
            )
            Text(
                text = label,
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold,
                color = if (enabled) Color(0xFFF3F4F6) else Color(0xFF6B7280),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NearlaneAndroidApp(
    stagedEntries: List<AndroidStagedEntry>,
    onStageFiles: (List<Uri>) -> Unit,
    onStageMedia: (List<Uri>) -> Unit,
    onStageFolder: (Uri) -> Unit,
    onStageText: (String, Boolean) -> Unit,
    onRemoveStaged: (String) -> Unit,
    onClearStaged: () -> Unit,
    onSendStaged: (String, String?) -> Unit,
    onSendTextDirect: (String, String?, String, Boolean) -> Unit,
    onDismissReceivedText: (String) -> Unit,
    onDismissTransfer: (String) -> Unit,
    onOpenReceivedFile: (String) -> Unit,
    onShareReceivedFile: (String) -> Unit,
    onSetVisibility: (String) -> Unit,
    onRespondGuest: (String, Boolean, Boolean) -> Unit,
    onOpenPairing: () -> Unit,
    onJoinPairing: (String) -> Unit,
    onRefresh: () -> Unit,
    onCheckUpdates: () -> Unit,
    onOpenUrl: (String) -> Unit
) {
    val ui by NearlaneRuntime.state.collectAsState()
    val context = LocalContext.current

    var manualAddr by remember { mutableStateOf("") }
    var pairInput by remember { mutableStateOf("") }
    var showTextDialog by remember { mutableStateOf(false) }
    var textDraft by remember { mutableStateOf("") }

    val filePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        if (uris.isNotEmpty()) {
            onStageFiles(uris)
        }
    }

    val folderPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocumentTree()
    ) { treeUri ->
        if (treeUri != null) {
            onStageFolder(treeUri)
        }
    }

    val mediaPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickMultipleVisualMedia(50)
    ) { uris ->
        if (uris.isNotEmpty()) {
            onStageMedia(uris)
        }
    }

    if (showTextDialog) {
        AlertDialog(
            onDismissRequest = { showTextDialog = false },
            containerColor = CarbonCard,
            title = { Text("发送文本", fontWeight = FontWeight.Bold) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedTextField(
                        value = textDraft,
                        onValueChange = { textDraft = it },
                        label = { Text("输入文字、代码或链接…") },
                        minLines = 4,
                        maxLines = 8,
                        modifier = Modifier.fillMaxWidth()
                    )
                    TextButton(
                        onClick = {
                            val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                            val clip = cm.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
                            if (clip.isNotBlank()) textDraft = clip
                        }
                    ) {
                        Text("粘贴剪贴板", color = SignalVermilionLight)
                    }
                }
            },
            confirmButton = {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(
                        enabled = textDraft.isNotBlank(),
                        onClick = {
                            onStageText(textDraft, false)
                            textDraft = ""
                            showTextDialog = false
                        }
                    ) {
                        Text("加入队列")
                    }
                    val directTarget = manualAddr.trim().ifBlank { ui.peers.firstOrNull()?.address.orEmpty() }
                    val directSpki = ui.peers.firstOrNull { it.address == directTarget }?.spkiHex
                    Button(
                        enabled = !ui.busy && textDraft.isNotBlank() && directTarget.isNotBlank(),
                        colors = ButtonDefaults.buttonColors(containerColor = SignalVermilion),
                        onClick = {
                            onSendTextDirect(directTarget, directSpki, textDraft.trim(), false)
                            textDraft = ""
                            showTextDialog = false
                        }
                    ) {
                        Text("立即发送")
                    }
                }
            },
            dismissButton = {
                TextButton(onClick = { showTextDialog = false }) {
                    Text("取消", color = Color(0xFF9CA3AF))
                }
            }
        )
    }

    Scaffold(
        containerColor = CarbonSurface,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = CarbonSurface,
                    titleContentColor = Color.White
                ),
                title = {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Box(
                            modifier = Modifier
                                .size(10.dp)
                                .clip(CircleShape)
                                .background(if (ui.running) OnlineGreen else Color(0xFFF59E0B))
                        )
                        Text(stringResource(R.string.app_name), fontWeight = FontWeight.Bold)
                    }
                },
                actions = {
                    TextButton(onClick = onRefresh) {
                        Text("刷新", color = SignalVermilionLight)
                    }
                }
            )
        }
    ) { padding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
            contentPadding = PaddingValues(bottom = 28.dp)
        ) {
            // Status / Feedback Banner
            if (!ui.statusBanner.isNullOrBlank()) {
                item {
                    Card(
                        colors = CardDefaults.cardColors(containerColor = SignalVermilion.copy(alpha = 0.18f)),
                        shape = RoundedCornerShape(12.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Text(ui.statusBanner.orEmpty(), modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodySmall)
                            TextButton(onClick = { NearlaneRuntime.setBanner(null) }) {
                                Text("关闭", color = SignalVermilionLight)
                            }
                        }
                    }
                }
            }

            // 1. Local Device Status Card
            item {
                Card(
                    colors = CardDefaults.cardColors(containerColor = CarbonCard),
                    shape = RoundedCornerShape(16.dp)
                ) {
                    Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = ui.deviceName.ifBlank { Build.MODEL ?: "Android" },
                                    style = MaterialTheme.typography.titleMedium,
                                    fontWeight = FontWeight.Bold
                                )
                                val addrLabel = if (ui.localIp.isNotEmpty()) "${ui.localIp}:${ui.listenPort}" else "UDP ${ui.listenPort}"
                                Text(
                                    text = if (ui.running) "$addrLabel · QUIC mTLS 1.3" else "正在启动本地引擎…",
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                    color = if (ui.running) OnlineGreen else Color(0xFFF59E0B)
                                )
                            }
                            if (ui.localIp.isNotEmpty()) {
                                OutlinedButton(onClick = {
                                    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                    cm.setPrimaryClip(ClipData.newPlainText("Nearlane", "${ui.localIp}:${ui.listenPort}"))
                                    NearlaneRuntime.setBanner("已复制本机地址：${ui.localIp}:${ui.listenPort}")
                                }) {
                                    Text("复制地址")
                                }
                            }
                        }

                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            listOf(
                                "Everyone" to stringResource(R.string.visibility_everyone),
                                "FleetOnly" to stringResource(R.string.visibility_fleet_only),
                                "Stealth" to stringResource(R.string.visibility_stealth)
                            ).forEach { (mode, label) ->
                                FilterChip(
                                    selected = ui.visibility == mode,
                                    onClick = { onSetVisibility(mode) },
                                    label = { Text(label, style = MaterialTheme.typography.labelSmall) }
                                )
                            }
                        }

                        Text(
                            text = "已自动同步至系统「下载/Nearlane」（照片与视频已同步至系统相册）",
                            style = MaterialTheme.typography.labelSmall,
                            color = Color(0xFF9CA3AF)
                        )
                    }
                }
            }

            // 1.5 Live Transfer Progress & Error Cards
            if (ui.transfers.isNotEmpty()) {
                item {
                    Text("实时传输进度", style = MaterialTheme.typography.titleSmall, color = SignalVermilionLight)
                }
                items(ui.transfers.take(4), key = { it.transferIdHex }) { t ->
                    val isFailed = t.status == "failed"
                    val isDone = t.status == "completed"
                    val pct = if (t.totalBytes > 0L) {
                        (t.bytesTransferred.toFloat() / t.totalBytes.toFloat()).coerceIn(0f, 1f)
                    } else if (isDone) 1f else 0f
                    Card(
                        colors = CardDefaults.cardColors(
                            containerColor = if (isFailed) Color(0xFF2B181A) else CarbonCard
                        ),
                        shape = RoundedCornerShape(14.dp),
                        border = BorderStroke(
                            1.dp,
                            when {
                                isFailed -> Color(0xFFEF4444).copy(alpha = 0.55f)
                                isDone -> OnlineGreen.copy(alpha = 0.45f)
                                else -> SignalVermilionLight.copy(alpha = 0.45f)
                            }
                        )
                    ) {
                        Column(
                            modifier = Modifier.fillMaxWidth().padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(
                                    text = "${if (t.direction == "send") "→" else "←"} ${t.peerName} · ${t.status}",
                                    fontWeight = FontWeight.SemiBold,
                                    modifier = Modifier.weight(1f),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                                if (!t.isActive) {
                                    TextButton(
                                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp),
                                        onClick = { onDismissTransfer(t.transferIdHex) }
                                    ) {
                                        Text("关闭", style = MaterialTheme.typography.labelSmall, color = Color(0xFF9CA3AF))
                                    }
                                }
                            }
                            if (t.isActive || isDone) {
                                LinearProgressIndicator(
                                    progress = { pct },
                                    modifier = Modifier.fillMaxWidth().height(6.dp).clip(RoundedCornerShape(99.dp)),
                                    color = if (isDone) OnlineGreen else SignalVermilionLight,
                                    trackColor = Color.White.copy(alpha = 0.10f)
                                )
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.SpaceBetween
                                ) {
                                    Text(
                                        text = "${formatBytes(t.bytesTransferred)} / ${formatBytes(t.totalBytes)} (${t.entriesCompleted}/${t.totalEntries})",
                                        style = MaterialTheme.typography.labelSmall,
                                        fontFamily = FontFamily.Monospace,
                                        color = Color(0xFF9CA3AF)
                                    )
                                    if (t.speedBytesPerSec > 0L && t.isActive) {
                                        Text(
                                            text = "${formatBytes(t.speedBytesPerSec)}/s",
                                            style = MaterialTheme.typography.labelSmall,
                                            fontFamily = FontFamily.Monospace,
                                            color = SignalVermilionLight
                                        )
                                    }
                                }
                            }
                            if (!t.errorMessage.isNullOrBlank()) {
                                Text(
                                    text = t.errorMessage,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = Color(0xFFFCA5A5)
                                )
                            }
                        }
                    }
                }
            }

            // 2. Received Text & Clipboard Inbox
            if (ui.recentTexts.isNotEmpty()) {
                item {
                    Text("收到的文本与剪贴板", style = MaterialTheme.typography.titleSmall, color = SignalVermilionLight)
                }
                items(ui.recentTexts, key = { it.transferIdHex }) { snippet ->
                    Card(
                        colors = CardDefaults.cardColors(containerColor = Color(0xFF241B18)),
                        shape = RoundedCornerShape(14.dp),
                        border = BorderStroke(1.dp, SignalVermilion.copy(alpha = 0.35f))
                    ) {
                        Column(
                            modifier = Modifier.fillMaxWidth().padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Text(snippet.peerName, fontWeight = FontWeight.Bold)
                                    Surface(
                                        color = SignalVermilion.copy(alpha = 0.25f),
                                        shape = RoundedCornerShape(99.dp)
                                    ) {
                                        Text(
                                            text = if (snippet.kind == "clipboard") "剪贴板" else "文本",
                                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                                            style = MaterialTheme.typography.labelSmall,
                                            color = SignalVermilionLight
                                        )
                                    }
                                }
                                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                    Button(
                                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                                        colors = ButtonDefaults.buttonColors(containerColor = SignalVermilion),
                                        onClick = {
                                            val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                            cm.setPrimaryClip(ClipData.newPlainText("Nearlane Text", snippet.text))
                                            NearlaneRuntime.setBanner("已复制到系统剪贴板")
                                        }
                                    ) {
                                        Text("复制", style = MaterialTheme.typography.labelMedium)
                                    }
                                    TextButton(onClick = { onDismissReceivedText(snippet.transferIdHex) }) {
                                        Text("关闭", color = Color(0xFF9CA3AF), style = MaterialTheme.typography.labelMedium)
                                    }
                                }
                            }
                            Text(
                                text = snippet.text,
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = FontFamily.Monospace,
                                color = Color(0xFFE5E7EB),
                                maxLines = 5,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                    }
                }
            }

            // 3. Pending Incoming Guest Offers (6-digit SAS verification)
            if (ui.guestOffers.isNotEmpty()) {
                item {
                    Text("待确认的传入传输", style = MaterialTheme.typography.titleSmall, color = SignalVermilionLight)
                }
                items(ui.guestOffers, key = { it.offerId }) { offer ->
                    Card(
                        colors = CardDefaults.cardColors(containerColor = Color(0xFF2A1D18)),
                        shape = RoundedCornerShape(14.dp)
                    ) {
                        Column(modifier = Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(offer.peerName, fontWeight = FontWeight.Bold)
                                Surface(
                                    color = SignalVermilion.copy(alpha = 0.25f),
                                    shape = RoundedCornerShape(99.dp)
                                ) {
                                    Text(
                                        text = "SAS ${offer.sasCode}",
                                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                                        fontFamily = FontFamily.Monospace,
                                        fontWeight = FontWeight.Bold,
                                        color = SignalVermilionLight
                                    )
                                }
                            }
                            Text(
                                text = "${offer.totalEntries} 项 (${formatBytes(offer.totalBytes)}) · ${offer.fileNames.joinToString(", ")}",
                                style = MaterialTheme.typography.bodySmall,
                                color = Color(0xFFD1D5DB)
                            )
                            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                Button(
                                    onClick = { onRespondGuest(offer.offerId, true, false) },
                                    colors = ButtonDefaults.buttonColors(containerColor = SignalVermilion)
                                ) {
                                    Text(stringResource(R.string.guest_accept))
                                }
                                OutlinedButton(onClick = { onRespondGuest(offer.offerId, false, false) }) {
                                    Text(stringResource(R.string.guest_decline))
                                }
                            }
                        }
                    }
                }
            }

            // 4. 5-Category Send Selector (文件 · 文件夹 · 媒体 · 文本 · 剪贴板)
            item {
                Card(
                    colors = CardDefaults.cardColors(containerColor = CarbonCard),
                    shape = RoundedCornerShape(16.dp)
                ) {
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text("选择要发送的内容", style = MaterialTheme.typography.titleSmall, color = SignalVermilionLight)
                            if (ui.busy) {
                                CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                            }
                        }

                        // Row 1: 文件 / 文件夹 / 媒体
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            CategorySendTile(
                                icon = SendCategoryIcon.FILE,
                                label = "文件",
                                enabled = !ui.busy,
                                modifier = Modifier.weight(1f)
                            ) {
                                filePicker.launch(arrayOf("*/*"))
                            }
                            CategorySendTile(
                                icon = SendCategoryIcon.FOLDER,
                                label = "文件夹",
                                enabled = !ui.busy,
                                modifier = Modifier.weight(1f)
                            ) {
                                folderPicker.launch(null)
                            }
                            CategorySendTile(
                                icon = SendCategoryIcon.MEDIA,
                                label = "媒体",
                                enabled = !ui.busy,
                                modifier = Modifier.weight(1f)
                            ) {
                                mediaPicker.launch(
                                    PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo)
                                )
                            }
                        }

                        // Row 2: 文本 / 剪贴板
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            CategorySendTile(
                                icon = SendCategoryIcon.TEXT,
                                label = "文本",
                                enabled = !ui.busy,
                                modifier = Modifier.weight(1f)
                            ) {
                                showTextDialog = true
                            }
                            CategorySendTile(
                                icon = SendCategoryIcon.CLIPBOARD,
                                label = "剪贴板",
                                enabled = !ui.busy,
                                modifier = Modifier.weight(1f)
                            ) {
                                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                val clip = cm.primaryClip
                                if (clip == null || clip.itemCount == 0) {
                                    NearlaneRuntime.setBanner("当前剪贴板为空")
                                } else {
                                    val first = clip.getItemAt(0)
                                    val clipUri = first.uri
                                    val clipText = first.coerceToText(context)?.toString()?.trim().orEmpty()
                                    if (clipUri != null) {
                                        onStageFiles(listOf(clipUri))
                                    } else if (clipText.isNotEmpty()) {
                                        onStageText(clipText, true)
                                    } else {
                                        NearlaneRuntime.setBanner("当前剪贴板无可用文本或文件")
                                    }
                                }
                            }
                        }

                        // Staged Selection Queue
                        if (stagedEntries.isNotEmpty()) {
                            HorizontalDivider(color = Color.White.copy(alpha = 0.08f))
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(
                                    text = "待发送队列（${stagedEntries.size} 项）",
                                    style = MaterialTheme.typography.labelLarge,
                                    fontWeight = FontWeight.SemiBold
                                )
                                TextButton(onClick = onClearStaged) {
                                    Text("清空", color = Color(0xFF9CA3AF))
                                }
                            }

                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                stagedEntries.forEach { entry ->
                                    Surface(
                                        color = CarbonTile,
                                        shape = RoundedCornerShape(10.dp)
                                    ) {
                                        Row(
                                            modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 8.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                                        ) {
                                            CategoryVectorIcon(kind = entry.icon, tint = SignalVermilionLight, modifier = Modifier.size(18.dp))
                                            Text(
                                                text = entry.label,
                                                modifier = Modifier.weight(1f),
                                                style = MaterialTheme.typography.bodySmall,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis
                                            )
                                            Surface(
                                                color = SignalVermilion.copy(alpha = 0.22f),
                                                shape = RoundedCornerShape(99.dp)
                                            ) {
                                                Text(
                                                    text = entry.badge,
                                                    modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = SignalVermilionLight
                                                )
                                            }
                                            TextButton(
                                                contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                                                onClick = { onRemoveStaged(entry.id) }
                                            ) {
                                                Text("移除", style = MaterialTheme.typography.labelSmall, color = Color(0xFF9CA3AF))
                                            }
                                        }
                                    }
                                }
                            }

                            if (manualAddr.isNotBlank()) {
                                val spki = ui.peers.firstOrNull { it.address == manualAddr.trim() }?.spkiHex
                                Button(
                                    enabled = !ui.busy,
                                    colors = ButtonDefaults.buttonColors(containerColor = SignalVermilion),
                                    modifier = Modifier.fillMaxWidth(),
                                    onClick = { onSendStaged(manualAddr.trim(), spki) }
                                ) {
                                    Text("发送这 ${stagedEntries.size} 项至 ${manualAddr.trim()}")
                                }
                            } else {
                                Text(
                                    text = "点击下方任意在线设备的「发送」按钮即可立即发出。",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = Color(0xFF9CA3AF)
                                )
                            }
                        }
                    }
                }
            }

            // 5. Discovered Nearby LAN Devices (NsdManager + Rust mDNS)
            item {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text("附近设备（局域网自动发现）", style = MaterialTheme.typography.titleSmall)
                    Text("${ui.peers.size} 台在线", style = MaterialTheme.typography.labelSmall, color = Color(0xFF9CA3AF))
                }
            }

            if (ui.peers.isEmpty()) {
                item {
                    Card(
                        colors = CardDefaults.cardColors(containerColor = CarbonCard),
                        shape = RoundedCornerShape(14.dp)
                    ) {
                        Text(
                            text = "暂未发现附近设备。请确认手机与目标设备处于同一 Wi-Fi 局域网，或在下方手动输入 IP:端口 发送。",
                            modifier = Modifier.padding(14.dp),
                            style = MaterialTheme.typography.bodySmall,
                            color = Color(0xFF9CA3AF)
                        )
                    }
                }
            } else {
                items(ui.peers, key = { it.address }) { peer ->
                    val isSelected = manualAddr.trim() == peer.address
                    Card(
                        modifier = Modifier.clickable {
                            manualAddr = peer.address
                            NearlaneRuntime.setBanner("已选择目标设备：${peer.name} (${peer.address})")
                        },
                        colors = CardDefaults.cardColors(containerColor = CarbonCard),
                        shape = RoundedCornerShape(14.dp),
                        border = if (isSelected) BorderStroke(1.5.dp, SignalVermilionLight) else null
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(14.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(peer.name, fontWeight = FontWeight.SemiBold)
                                Text(
                                    text = "${peer.address} · ${peer.source}",
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                    color = Color(0xFF9CA3AF)
                                )
                            }
                            Button(
                                enabled = !ui.busy,
                                colors = ButtonDefaults.buttonColors(containerColor = SignalVermilion),
                                onClick = {
                                    manualAddr = peer.address
                                    if (stagedEntries.isNotEmpty()) {
                                        onSendStaged(peer.address, peer.spkiHex)
                                    } else {
                                        filePicker.launch(arrayOf("*/*"))
                                    }
                                }
                            ) {
                                Text(if (stagedEntries.isNotEmpty()) "发送 (${stagedEntries.size})" else "发文件")
                            }
                        }
                    }
                }
            }

            // 6. Direct IP:Port Input
            item {
                Card(
                    colors = CardDefaults.cardColors(containerColor = CarbonCard),
                    shape = RoundedCornerShape(16.dp)
                ) {
                    Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Text("手动目标地址（IP:端口）", style = MaterialTheme.typography.titleSmall)
                        OutlinedTextField(
                            value = manualAddr,
                            onValueChange = { manualAddr = it },
                            label = { Text("对方 IP:端口（如 192.168.40.214:53318）") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth()
                        )
                    }
                }
            }

            // 6.5 Recently Received Files (with one-tap Open / Share)
            if (ui.receivedFiles.isNotEmpty()) {
                item {
                    Card(
                        colors = CardDefaults.cardColors(containerColor = CarbonCard),
                        shape = RoundedCornerShape(16.dp)
                    ) {
                        Column(
                            modifier = Modifier.fillMaxWidth().padding(16.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text("已接收文件（已同步至下载/相册）", style = MaterialTheme.typography.titleSmall, color = SignalVermilionLight)
                                Text("${ui.receivedFiles.size} 项", style = MaterialTheme.typography.labelSmall, color = Color(0xFF9CA3AF))
                            }
                            ui.receivedFiles.take(8).forEach { rf ->
                                Surface(
                                    color = CarbonTile,
                                    shape = RoundedCornerShape(10.dp)
                                ) {
                                    Row(
                                        modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 8.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                                    ) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(
                                                text = rf.relativePath,
                                                style = MaterialTheme.typography.bodySmall,
                                                fontWeight = FontWeight.Medium,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis
                                            )
                                            Text(
                                                text = formatBytes(rf.sizeBytes),
                                                style = MaterialTheme.typography.labelSmall,
                                                fontFamily = FontFamily.Monospace,
                                                color = Color(0xFF9CA3AF)
                                            )
                                        }
                                        OutlinedButton(
                                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 2.dp),
                                            onClick = { onOpenReceivedFile(rf.absolutePath) }
                                        ) {
                                            Text("打开", style = MaterialTheme.typography.labelSmall)
                                        }
                                        TextButton(
                                            contentPadding = PaddingValues(horizontal = 6.dp, vertical = 2.dp),
                                            onClick = { onShareReceivedFile(rf.absolutePath) }
                                        ) {
                                            Text("分享", style = MaterialTheme.typography.labelSmall, color = SignalVermilionLight)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // 7. Fleet Pairing Card
            item {
                Card(
                    colors = CardDefaults.cardColors(containerColor = CarbonCard),
                    shape = RoundedCornerShape(16.dp)
                ) {
                    Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Text("自有设备配对（免确认直传）", style = MaterialTheme.typography.titleSmall)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            OutlinedButton(onClick = onOpenPairing) {
                                Text("生成配对链接")
                            }
                            if (ui.pairingUri.isNotEmpty()) {
                                OutlinedButton(onClick = {
                                    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                    cm.setPrimaryClip(ClipData.newPlainText("Nearlane Pair", ui.pairingUri))
                                    NearlaneRuntime.setBanner("已复制配对链接")
                                }) {
                                    Text("复制链接")
                                }
                            }
                        }
                        if (ui.pairingUri.isNotEmpty()) {
                            Text(
                                text = ui.pairingUri,
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace,
                                color = Color(0xFF9CA3AF)
                            )
                        }
                        OutlinedTextField(
                            value = pairInput,
                            onValueChange = { pairInput = it },
                            label = { Text("粘贴对方 nearlane://pair?... 链接") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth()
                        )
                        Button(
                            enabled = !ui.busy && pairInput.startsWith("nearlane://"),
                            onClick = {
                                onJoinPairing(pairInput.trim())
                                pairInput = ""
                            }
                        ) {
                            Text("加入配对")
                        }
                    }
                }
            }

            // 8. About & Manual Update Check Card
            item {
                val upd = ui.updateInfo
                Card(
                    colors = CardDefaults.cardColors(containerColor = CarbonCard),
                    shape = RoundedCornerShape(16.dp)
                ) {
                    Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text("应用与更新", style = MaterialTheme.typography.titleSmall)
                            Text(
                                text = "v${upd.currentVersion}",
                                style = MaterialTheme.typography.labelMedium,
                                fontFamily = FontFamily.Monospace,
                                color = Color(0xFF9CA3AF)
                            )
                        }
                        if (upd.message.isNotEmpty()) {
                            Text(
                                text = upd.message,
                                style = MaterialTheme.typography.bodySmall,
                                color = if (upd.hasUpdate) SignalVermilionLight else Color(0xFFD1D5DB)
                            )
                        }
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            OutlinedButton(
                                enabled = !upd.checking,
                                onClick = onCheckUpdates
                            ) {
                                Text(if (upd.checking) "正在检查…" else stringResource(R.string.action_check_updates))
                            }
                            if (upd.checking) {
                                CircularProgressIndicator(modifier = Modifier.size(22.dp), strokeWidth = 2.dp)
                            }
                            if (upd.hasUpdate && upd.downloadUrl.isNotEmpty()) {
                                Button(
                                    colors = ButtonDefaults.buttonColors(containerColor = SignalVermilion),
                                    onClick = { onOpenUrl(upd.downloadUrl) }
                                ) {
                                    Text("下载新版本 APK")
                                }
                            } else if (upd.checked) {
                                TextButton(onClick = { onOpenUrl(upd.releaseUrl) }) {
                                    Text("查看 Release", color = SignalVermilionLight)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
