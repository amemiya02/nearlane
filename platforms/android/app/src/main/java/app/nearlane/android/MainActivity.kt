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
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors

private val SignalVermilion = Color(0xFFD93B18)
private val SignalVermilionLight = Color(0xFFF05432)
private val CarbonSurface = Color(0xFF14161A)
private val CarbonCard = Color(0xFF1C1F25)
private val OnlineGreen = Color(0xFF22C55E)

class MainActivity : ComponentActivity() {
    private val ioExecutor = Executors.newSingleThreadExecutor()
    private val pendingSharedUris = mutableStateListOf<Uri>()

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
                    sharedUris = pendingSharedUris,
                    onClearSharedUris = { pendingSharedUris.clear() },
                    onSendUris = { targetAddr, spkiHex, uris ->
                        sendUrisAsync(targetAddr, spkiHex, uris)
                    },
                    onSendText = { targetAddr, spkiHex, text ->
                        sendTextAsync(targetAddr, spkiHex, text)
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
                        ioExecutor.execute { NearlaneRuntime.refreshFromEngine() }
                    },
                    onCheckUpdates = {
                        val ver = runCatching {
                            packageManager.getPackageInfo(packageName, 0).versionName ?: "0.1.0"
                        }.getOrDefault("0.1.0")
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

    private fun extractSharedUris(intent: Intent?) {
        if (intent == null) return
        when (intent.action) {
            Intent.ACTION_SEND -> {
                @Suppress("DEPRECATION")
                val uri = intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
                if (uri != null) pendingSharedUris.add(uri)
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                @Suppress("DEPRECATION")
                val uris = intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)
                if (uris != null) pendingSharedUris.addAll(uris)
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

    private fun sendUrisAsync(targetAddr: String, spkiHex: String?, uris: List<Uri>) {
        if (targetAddr.isBlank() || uris.isEmpty()) return
        ioExecutor.execute {
            val h = NearlaneRuntime.nativeHandle
            if (h == 0L) {
                NearlaneRuntime.setBanner("本地引擎尚未就绪，请稍后重试")
                return@execute
            }
            NearlaneRuntime.setBusy(true)
            NearlaneRuntime.setBanner("正在向 $targetAddr 发送 ${uris.size} 个文件…")
            var tempDir: java.io.File? = null
            try {
                val (dir, paths) = NearlaneRuntime.stageUrisToTempPaths(this, uris)
                tempDir = dir
                val jsonPaths = JSONArray(paths).toString()
                val raw = NearlaneFfiBridge.nativeSendFiles(h, targetAddr.trim(), spkiHex, jsonPaths)
                val obj = runCatching { JSONObject(raw) }.getOrDefault(JSONObject())
                if (obj.optBoolean("ok", false)) {
                    val committed = obj.optLong("committed", paths.size.toLong())
                    val bytes = obj.optLong("bytes_sent", 0L)
                    NearlaneRuntime.setBanner("发送成功：$committed 项 (${formatBytes(bytes)})")
                } else {
                    NearlaneRuntime.setBanner("发送失败：${obj.optString("error", raw)}")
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

    private fun sendTextAsync(targetAddr: String, spkiHex: String?, text: String) {
        if (targetAddr.isBlank() || text.isBlank()) return
        ioExecutor.execute {
            val h = NearlaneRuntime.nativeHandle
            if (h == 0L) return@execute
            NearlaneRuntime.setBusy(true)
            val raw = NearlaneFfiBridge.nativeSendText(h, targetAddr.trim(), spkiHex, text)
            val obj = runCatching { JSONObject(raw) }.getOrDefault(JSONObject())
            NearlaneRuntime.setBusy(false)
            if (obj.optBoolean("ok", false)) {
                NearlaneRuntime.setBanner("文本已发送至 $targetAddr")
            } else {
                NearlaneRuntime.setBanner("文本发送失败：${obj.optString("error", raw)}")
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NearlaneAndroidApp(
    sharedUris: List<Uri>,
    onClearSharedUris: () -> Unit,
    onSendUris: (String, String?, List<Uri>) -> Unit,
    onSendText: (String, String?, String) -> Unit,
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
    var quickText by remember { mutableStateOf("") }
    var pairInput by remember { mutableStateOf("") }
    var pendingTargetAddr by remember { mutableStateOf("") }
    var pendingTargetSpki by remember { mutableStateOf<String?>(null) }

    val filePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        if (uris.isNotEmpty() && pendingTargetAddr.isNotBlank()) {
            onSendUris(pendingTargetAddr, pendingTargetSpki, uris)
        }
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

            // Shared Files Ready Banner
            if (sharedUris.isNotEmpty()) {
                item {
                    Card(
                        colors = CardDefaults.cardColors(containerColor = SignalVermilion.copy(alpha = 0.25f)),
                        shape = RoundedCornerShape(12.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Text("已待发 ${sharedUris.size} 个分享文件，点击下方任意设备立即发送", modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodySmall)
                            TextButton(onClick = onClearSharedUris) { Text("取消") }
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

                        // Visibility Toggle Chips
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

                        if (ui.receiveDir.isNotEmpty()) {
                            Text(
                                text = "接收目录：${ui.receiveDir}",
                                style = MaterialTheme.typography.labelSmall,
                                color = Color(0xFF9CA3AF)
                            )
                        }
                    }
                }
            }

            // 2. Pending Incoming Guest Offers (6-digit SAS verification!)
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

            // 3. Discovered Nearby LAN Devices (NsdManager + Rust mDNS)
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
                            text = "暂未发现附近设备。请确认手机与 macOS 处于同一 Wi-Fi 局域网（非访客隔离网络），或在下方直接输入 macOS 显示的 IP:端口 发送。",
                            modifier = Modifier.padding(14.dp),
                            style = MaterialTheme.typography.bodySmall,
                            color = Color(0xFF9CA3AF)
                        )
                    }
                }
            } else {
                items(ui.peers, key = { it.address }) { peer ->
                    Card(
                        colors = CardDefaults.cardColors(containerColor = CarbonCard),
                        shape = RoundedCornerShape(14.dp)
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
                                    if (sharedUris.isNotEmpty()) {
                                        onSendUris(peer.address, peer.spkiHex, sharedUris.toList())
                                        onClearSharedUris()
                                    } else {
                                        pendingTargetAddr = peer.address
                                        pendingTargetSpki = peer.spkiHex
                                        filePicker.launch(arrayOf("*/*"))
                                    }
                                }
                            ) {
                                Text(if (sharedUris.isNotEmpty()) "立即发送" else "发送文件")
                            }
                        }
                    }
                }
            }

            // 4. Direct IP:Port Send (Files + Text)
            item {
                Card(
                    colors = CardDefaults.cardColors(containerColor = CarbonCard),
                    shape = RoundedCornerShape(16.dp)
                ) {
                    Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Text("直连发送（IP:端口）", style = MaterialTheme.typography.titleSmall, color = SignalVermilionLight)
                        OutlinedTextField(
                            value = manualAddr,
                            onValueChange = { manualAddr = it },
                            label = { Text("对方 IP:端口（如 192.168.40.214:53318）") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth()
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(
                                enabled = !ui.busy && manualAddr.isNotBlank(),
                                colors = ButtonDefaults.buttonColors(containerColor = SignalVermilion),
                                onClick = {
                                    pendingTargetAddr = manualAddr
                                    pendingTargetSpki = null
                                    filePicker.launch(arrayOf("*/*"))
                                }
                            ) {
                                Text("选择文件发送")
                            }
                            if (ui.busy) {
                                CircularProgressIndicator(modifier = Modifier.size(28.dp), strokeWidth = 2.5.dp)
                            }
                        }
                        OutlinedTextField(
                            value = quickText,
                            onValueChange = { quickText = it },
                            label = { Text("发送快捷文本…") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth()
                        )
                        OutlinedButton(
                            enabled = !ui.busy && manualAddr.isNotBlank() && quickText.isNotBlank(),
                            onClick = {
                                onSendText(manualAddr, null, quickText)
                                quickText = ""
                            }
                        ) {
                            Text("发送文本")
                        }
                    }
                }
            }

            // 5. Fleet Pairing Card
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

            // 6. About & Manual Update Check Card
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
