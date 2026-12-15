package app.nearlane.android

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

enum class NearlaneTab { NEARBY, INBOX, SETTINGS }
private enum class InboxFilter { ALL, FILES, TEXT }

/**
 * First-principles mobile root shell:
 *  - Tab 1 (附近): Unified live radar — presence pill, above-the-fold Nearby Devices, thumb-zone Quick Send dock
 *  - Tab 2 (记录): Clean filterable inbox for received files (with 1-tap APK install) & received texts/clipboards
 *  - Tab 3 (设置): Device identity, My Fleet roster with safe revoke, storage & manual updates
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NearlaneAppRoot(
    requestedTab: NearlaneTab?,
    onTabConsumed: () -> Unit,
    stagedEntries: List<AndroidStagedEntry>,
    onStageFiles: (List<Uri>) -> Unit,
    onStageMedia: (List<Uri>) -> Unit,
    onStageFolder: (Uri) -> Unit,
    onStageText: (String, Boolean) -> Unit,
    onRemoveStaged: (String) -> Unit,
    onClearStaged: () -> Unit,
    onSendStaged: (String, String?) -> Unit,
    onSendFilesDirect: (String, String?, List<Uri>) -> Unit,
    onSendFolderDirect: (String, String?, Uri) -> Unit,
    onSendTextDirect: (String, String?, String, Boolean) -> Unit,
    onDismissReceivedText: (String) -> Unit,
    onDismissTransfer: (String) -> Unit,
    onOpenReceivedFile: (String) -> Unit,
    onShareReceivedFile: (String) -> Unit,
    onSetVisibility: (String) -> Unit,
    onRespondGuest: (String, Boolean, Boolean, Boolean) -> Unit,
    onOpenPairing: () -> Unit,
    onJoinPairing: (String) -> Unit,
    onPairPeer: (PeerUiModel) -> Unit,
    onRevokeFleet: (FleetMemberUiModel) -> Unit,
    onRefresh: () -> Unit,
    onCheckUpdates: () -> Unit,
    onOpenUrl: (String) -> Unit
) {
    val ui by NearlaneRuntime.state.collectAsState()
    val colors = LocalNearlaneColors.current
    val context = LocalContext.current
    val haptics = LocalHapticFeedback.current
    val snackbarHostState = remember { SnackbarHostState() }

    var selectedTab by rememberSaveable { mutableStateOf(NearlaneTab.NEARBY) }
    LaunchedEffect(requestedTab) {
        if (requestedTab != null) {
            selectedTab = requestedTab
            onTabConsumed()
        }
    }

    // Transient calm snackbar feedback
    LaunchedEffect(ui.statusBanner) {
        val msg = ui.statusBanner
        if (!msg.isNullOrBlank()) {
            snackbarHostState.showSnackbar(message = msg, duration = SnackbarDuration.Short)
            NearlaneRuntime.setBanner(null)
        }
    }

    // Sheet & dialog state (cleanly unified — no scattered booleans fighting each other)
    var actionPeer by remember { mutableStateOf<PeerUiModel?>(null) }
    var textSheetPeer by remember { mutableStateOf<PeerUiModel?>(null) }
    var showTextSheet by remember { mutableStateOf(false) }
    var showVisibilitySheet by remember { mutableStateOf(false) }
    var showManualIpSheet by remember { mutableStateOf(false) }
    var showPairOpenSheet by remember { mutableStateOf(false) }
    var showPairJoinSheet by remember { mutableStateOf(false) }
    var memberToRevoke by remember { mutableStateOf<FleetMemberUiModel?>(null) }
    var manualAddrDraft by rememberSaveable { mutableStateOf("") }

    // Direct target tracking when user initiates send from PeerActionBottomSheet
    var directTarget by remember { mutableStateOf<Pair<String, String?>?>(null) }

    val filePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        val tgt = directTarget
        directTarget = null
        if (uris.isNotEmpty()) {
            if (tgt != null) onSendFilesDirect(tgt.first, tgt.second, uris) else onStageFiles(uris)
        }
    }

    val mediaPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickMultipleVisualMedia(50)
    ) { uris ->
        val tgt = directTarget
        directTarget = null
        if (uris.isNotEmpty()) {
            if (tgt != null) onSendFilesDirect(tgt.first, tgt.second, uris) else onStageMedia(uris)
        }
    }

    val folderPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocumentTree()
    ) { treeUri ->
        val tgt = directTarget
        directTarget = null
        if (treeUri != null) {
            if (tgt != null) onSendFolderDirect(tgt.first, tgt.second, treeUri) else onStageFolder(treeUri)
        }
    }

    fun readAndHandleClipboard(directPeer: PeerUiModel?) {
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val clip = cm.primaryClip
        if (clip == null || clip.itemCount == 0) {
            NearlaneRuntime.setBanner("当前剪贴板为空")
            return
        }
        val first = clip.getItemAt(0)
        val clipUri = first.uri
        val clipText = first.coerceToText(context)?.toString()?.trim().orEmpty()
        when {
            clipUri != null -> {
                if (directPeer != null) onSendFilesDirect(directPeer.address, directPeer.spkiHex, listOf(clipUri))
                else onStageFiles(listOf(clipUri))
            }
            clipText.isNotEmpty() -> {
                if (directPeer != null) onSendTextDirect(directPeer.address, directPeer.spkiHex, clipText, true)
                else onStageText(clipText, true)
            }
            else -> NearlaneRuntime.setBanner("剪贴板暂无可用文本或文件")
        }
    }

    // Global Incoming SAS Verification Sheet (Guest Transfer OR 1-Tap Pairing)
    val pendingOffer = ui.guestOffers.firstOrNull()
    if (pendingOffer != null) {
        SasApprovalBottomSheet(
            offer = pendingOffer,
            onAccept = { onRespondGuest(pendingOffer.offerId, true, false, pendingOffer.isPairingRequest) },
            onDecline = { onRespondGuest(pendingOffer.offerId, false, false, pendingOffer.isPairingRequest) }
        )
    }

    // Contextual Bottom Sheets
    actionPeer?.let { peer ->
        PeerActionBottomSheet(
            peer = peer,
            busy = ui.busy,
            onDismiss = { actionPeer = null },
            onSendFiles = {
                actionPeer = null
                directTarget = peer.address to peer.spkiHex
                filePicker.launch(arrayOf("*/*"))
            },
            onSendFolder = {
                actionPeer = null
                directTarget = peer.address to peer.spkiHex
                folderPicker.launch(null)
            },
            onSendMedia = {
                actionPeer = null
                directTarget = peer.address to peer.spkiHex
                mediaPicker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
            },
            onSendText = {
                actionPeer = null
                textSheetPeer = peer
                showTextSheet = true
            },
            onSendClipboard = {
                actionPeer = null
                readAndHandleClipboard(directPeer = peer)
            },
            onPairAsFleet = {
                actionPeer = null
                onPairPeer(peer)
            }
        )
    }

    if (showVisibilitySheet) {
        VisibilityAndIdentitySheet(
            ui = ui,
            onSelectVisibility = onSetVisibility,
            onCopyAddress = { addr ->
                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                cm.setPrimaryClip(ClipData.newPlainText("Nearlane", addr))
                NearlaneRuntime.setBanner("已复制本机地址：$addr")
            },
            onDismiss = { showVisibilitySheet = false }
        )
    }

    if (showTextSheet) {
        TextComposerBottomSheet(
            targetPeer = textSheetPeer ?: ui.peers.firstOrNull(),
            busy = ui.busy,
            onDismiss = {
                showTextSheet = false
                textSheetPeer = null
            },
            onStage = { text ->
                onStageText(text, false)
                showTextSheet = false
                textSheetPeer = null
            },
            onSendDirect = { peer, text ->
                onSendTextDirect(peer.address, peer.spkiHex, text, false)
                showTextSheet = false
                textSheetPeer = null
            }
        )
    }

    if (showManualIpSheet) {
        ManualIpBottomSheet(
            initialAddr = manualAddrDraft,
            stagedCount = stagedEntries.size,
            onDismiss = { showManualIpSheet = false },
            onConfirm = { addr ->
                manualAddrDraft = addr
                showManualIpSheet = false
                if (stagedEntries.isNotEmpty()) {
                    onSendStaged(addr, null)
                } else {
                    directTarget = addr to null
                    filePicker.launch(arrayOf("*/*"))
                }
            }
        )
    }

    if (showPairOpenSheet) {
        PairOpenBottomSheet(
            pairingUri = ui.pairingUri,
            onCopy = { uri ->
                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                cm.setPrimaryClip(ClipData.newPlainText("Nearlane Pair", uri))
                NearlaneRuntime.setBanner("已复制配对链接")
            },
            onDismiss = { showPairOpenSheet = false }
        )
    }

    if (showPairJoinSheet) {
        PairJoinBottomSheet(
            busy = ui.busy,
            onJoin = { uri ->
                showPairJoinSheet = false
                onJoinPairing(uri)
            },
            onDismiss = { showPairJoinSheet = false }
        )
    }

    memberToRevoke?.let { member ->
        RevokeFleetConfirmDialog(
            member = member,
            onConfirm = {
                memberToRevoke = null
                onRevokeFleet(member)
            },
            onDismiss = { memberToRevoke = null }
        )
    }

    Scaffold(
        containerColor = colors.canvas,
        snackbarHost = {
            SnackbarHost(hostState = snackbarHostState) { data ->
                Snackbar(
                    snackbarData = data,
                    containerColor = colors.inkPrimary,
                    contentColor = colors.canvas,
                    shape = RoundedCornerShape(14.dp)
                )
            }
        },
        topBar = {
            when (selectedTab) {
                NearlaneTab.NEARBY -> NearbyPresenceTopBar(
                    ui = ui,
                    onTapPresence = { showVisibilitySheet = true },
                    onTapManualIp = { showManualIpSheet = true },
                    onRefresh = {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onRefresh()
                    }
                )
                NearlaneTab.INBOX -> TopAppBar(
                    colors = TopAppBarDefaults.topAppBarColors(
                        containerColor = colors.canvas,
                        titleContentColor = colors.inkPrimary
                    ),
                    title = {
                        Text("接收记录", style = MaterialTheme.typography.headlineSmall)
                    },
                    actions = {
                        IconButton(onClick = onRefresh) {
                            NearlaneIcon(NearlaneIconKind.REFRESH, colors.inkSecondary, 20.dp, "刷新记录")
                        }
                    }
                )
                NearlaneTab.SETTINGS -> TopAppBar(
                    colors = TopAppBarDefaults.topAppBarColors(
                        containerColor = colors.canvas,
                        titleContentColor = colors.inkPrimary
                    ),
                    title = {
                        Text("设置", style = MaterialTheme.typography.headlineSmall)
                    }
                )
            }
        },
        bottomBar = {
            Column(modifier = Modifier.fillMaxWidth()) {
                // Global Live Transfer / Pairing Progress Dock (animates cleanly in & out)
                val topTransfer = ui.transfers.firstOrNull()
                AnimatedVisibility(
                    visible = topTransfer != null,
                    enter = slideInVertically { it / 2 } + fadeIn(),
                    exit = slideOutVertically { it / 2 } + fadeOut()
                ) {
                    if (topTransfer != null) {
                        LiveTransferDockCard(
                            transfer = topTransfer,
                            onOpenInbox = { selectedTab = NearlaneTab.INBOX },
                            onDismiss = { onDismissTransfer(topTransfer.transferIdHex) }
                        )
                    }
                }

                // Thumb-zone Quick Send Bar on Nearby Tab (staged tray OR 1-tap category dock!)
                if (selectedTab == NearlaneTab.NEARBY) {
                    ThumbZoneSendDock(
                        stagedEntries = stagedEntries,
                        busy = ui.busy,
                        onPickMedia = {
                            directTarget = null
                            mediaPicker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                        },
                        onPickFiles = {
                            directTarget = null
                            filePicker.launch(arrayOf("*/*"))
                        },
                        onPickFolder = {
                            directTarget = null
                            folderPicker.launch(null)
                        },
                        onOpenText = {
                            textSheetPeer = null
                            showTextSheet = true
                        },
                        onStageClipboard = { readAndHandleClipboard(directPeer = null) },
                        onRemoveStaged = onRemoveStaged,
                        onClearStaged = onClearStaged
                    )
                }

                HorizontalDivider(thickness = 0.5.dp, color = colors.outlineSubtle)
                NavigationBar(
                    containerColor = colors.surface,
                    tonalElevation = 0.dp
                ) {
                    NavigationBarItem(
                        selected = selectedTab == NearlaneTab.NEARBY,
                        onClick = {
                            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            selectedTab = NearlaneTab.NEARBY
                        },
                        icon = {
                            BadgedBox(
                                badge = {
                                    if (ui.peers.isNotEmpty() && selectedTab != NearlaneTab.NEARBY) {
                                        Badge(containerColor = colors.trust)
                                    }
                                }
                            ) {
                                NearlaneIcon(
                                    NearlaneIconKind.TAB_NEARBY,
                                    if (selectedTab == NearlaneTab.NEARBY) colors.brand else colors.inkSecondary,
                                    22.dp,
                                    "附近设备"
                                )
                            }
                        },
                        label = { Text("附近") },
                        colors = NavigationBarItemDefaults.colors(
                            selectedTextColor = colors.brand,
                            unselectedTextColor = colors.inkSecondary,
                            indicatorColor = colors.brandContainer
                        )
                    )

                    val inboxCount = ui.recentTexts.size
                    NavigationBarItem(
                        selected = selectedTab == NearlaneTab.INBOX,
                        onClick = {
                            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            selectedTab = NearlaneTab.INBOX
                        },
                        icon = {
                            BadgedBox(
                                badge = {
                                    if (inboxCount > 0) {
                                        Badge(containerColor = colors.brand, contentColor = Color.White) {
                                            Text(inboxCount.coerceAtMost(99).toString())
                                        }
                                    }
                                }
                            ) {
                                NearlaneIcon(
                                    NearlaneIconKind.TAB_INBOX,
                                    if (selectedTab == NearlaneTab.INBOX) colors.brand else colors.inkSecondary,
                                    22.dp,
                                    "接收记录"
                                )
                            }
                        },
                        label = { Text("记录") },
                        colors = NavigationBarItemDefaults.colors(
                            selectedTextColor = colors.brand,
                            unselectedTextColor = colors.inkSecondary,
                            indicatorColor = colors.brandContainer
                        )
                    )

                    NavigationBarItem(
                        selected = selectedTab == NearlaneTab.SETTINGS,
                        onClick = {
                            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            selectedTab = NearlaneTab.SETTINGS
                        },
                        icon = {
                            BadgedBox(
                                badge = {
                                    if (ui.updateInfo.hasUpdate) {
                                        Badge(containerColor = colors.brand)
                                    }
                                }
                            ) {
                                NearlaneIcon(
                                    NearlaneIconKind.TAB_SETTINGS,
                                    if (selectedTab == NearlaneTab.SETTINGS) colors.brand else colors.inkSecondary,
                                    22.dp,
                                    "设置"
                                )
                            }
                        },
                        label = { Text("设置") },
                        colors = NavigationBarItemDefaults.colors(
                            selectedTextColor = colors.brand,
                            unselectedTextColor = colors.inkSecondary,
                            indicatorColor = colors.brandContainer
                        )
                    )
                }
            }
        }
    ) { innerPadding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
        ) {
            when (selectedTab) {
                NearlaneTab.NEARBY -> NearbyHomeScreen(
                    ui = ui,
                    stagedCount = stagedEntries.size,
                    onTapPeer = { peer ->
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        if (stagedEntries.isNotEmpty()) {
                            onSendStaged(peer.address, peer.spkiHex)
                        } else {
                            actionPeer = peer
                        }
                    },
                    onCopyReceivedText = { text ->
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("Nearlane Text", text))
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        NearlaneRuntime.setBanner("已复制到剪贴板")
                    },
                    onDismissReceivedText = onDismissReceivedText,
                    onTapManualIp = { showManualIpSheet = true },
                    onRefresh = onRefresh
                )

                NearlaneTab.INBOX -> InboxScreen(
                    ui = ui,
                    onCopyReceivedText = { text ->
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("Nearlane Text", text))
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        NearlaneRuntime.setBanner("已复制到剪贴板")
                    },
                    onDismissReceivedText = onDismissReceivedText,
                    onOpenReceivedFile = onOpenReceivedFile,
                    onShareReceivedFile = onShareReceivedFile
                )

                NearlaneTab.SETTINGS -> SettingsScreen(
                    ui = ui,
                    onTapVisibility = { showVisibilitySheet = true },
                    onCopyAddr = { addr ->
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("Nearlane", addr))
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        NearlaneRuntime.setBanner("已复制本机地址：$addr")
                    },
                    onOpenPairing = {
                        onOpenPairing()
                        showPairOpenSheet = true
                    },
                    onOpenJoinPairing = { showPairJoinSheet = true },
                    onRequestRevoke = { member -> memberToRevoke = member },
                    onRefresh = onRefresh,
                    onCheckUpdates = onCheckUpdates,
                    onOpenUrl = onOpenUrl
                )
            }
        }
    }
}

// MARK: - Compact Live Presence Header (Zero Wasted Real Estate)

@Composable
private fun NearbyPresenceTopBar(
    ui: NearlaneUiState,
    onTapPresence: () -> Unit,
    onTapManualIp: () -> Unit,
    onRefresh: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    val visLabel = when (ui.visibility) {
        "FleetOnly" -> "仅自有可见"
        "Stealth" -> "隐身模式"
        else -> "所有人可见"
    }
    val statusColor = when {
        !ui.running -> colors.warning
        ui.visibility == "Stealth" -> colors.inkTertiary
        ui.visibility == "FleetOnly" -> colors.info
        else -> colors.trust
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .statusBarsPadding()
            .padding(start = 20.dp, end = 10.dp, top = 12.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        // Brand emblem + live device presence pill (48dp+ tap target)
        Row(
            modifier = Modifier
                .weight(1f)
                .clip(RoundedCornerShape(16.dp))
                .clickable(onClick = onTapPresence)
                .padding(vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Surface(
                modifier = Modifier.size(40.dp),
                shape = RoundedCornerShape(12.dp),
                color = if (ui.visibility == "Stealth") colors.surfaceHigh else colors.brand
            ) {
                Box(contentAlignment = Alignment.Center) {
                    NearDockLogoMark(
                        tint = if (ui.visibility == "Stealth") colors.inkSecondary else Color.White,
                        modifier = Modifier.size(24.dp),
                        description = "Nearlane"
                    )
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = ui.deviceName.ifBlank { Build.MODEL ?: "Nearlane" },
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.inkPrimary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp)
                ) {
                    Box(
                        modifier = Modifier
                            .size(7.dp)
                            .clip(CircleShape)
                            .background(statusColor)
                    )
                    Text(
                        text = if (ui.running) visLabel else "启动中…",
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.inkSecondary
                    )
                    NearlaneIcon(NearlaneIconKind.CHEVRON_DOWN, colors.inkTertiary, 12.dp)
                }
            }
        }

        // Clean 48dp toolbar icons
        IconButton(onClick = onTapManualIp) {
            NearlaneIcon(NearlaneIconKind.KEYPAD, colors.inkSecondary, 20.dp, "手动输入 IP")
        }
        IconButton(onClick = onRefresh) {
            NearlaneIcon(NearlaneIconKind.REFRESH, colors.inkSecondary, 20.dp, "刷新设备")
        }
    }
}

// MARK: - Destination 1: Unified Nearby Radar & Instant Send Home

@Composable
private fun NearbyHomeScreen(
    ui: NearlaneUiState,
    stagedCount: Int,
    onTapPeer: (PeerUiModel) -> Unit,
    onCopyReceivedText: (String) -> Unit,
    onDismissReceivedText: (String) -> Unit,
    onTapManualIp: () -> Unit,
    onRefresh: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    // Paired Fleet devices ALWAYS float to top for instant muscle-memory access
    val sortedPeers = remember(ui.peers) {
        ui.peers.sortedWith(compareByDescending<PeerUiModel> { it.isFleet }.thenBy { it.name.lowercase() })
    }

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp)
    ) {
        // Inline Incoming Text/Clipboard Spotlight (only when freshly received — zero clutter when idle)
        if (ui.recentTexts.isNotEmpty()) {
            item(key = "latest_text_banner") {
                val latest = ui.recentTexts.first()
                ReceivedTextCard(
                    snippet = latest,
                    onCopy = { onCopyReceivedText(latest.text) },
                    onDismiss = { onDismissReceivedText(latest.transferIdHex) }
                )
            }
        }

        // Nearby Devices Section Header
        item(key = "nearby_header") {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 4.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = if (stagedCount > 0) "点选设备发送（已选 $stagedCount 项）" else "附近设备",
                    style = MaterialTheme.typography.titleSmall,
                    color = if (stagedCount > 0) colors.brand else colors.inkSecondary
                )
                if (sortedPeers.isNotEmpty()) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp)
                    ) {
                        Box(
                            modifier = Modifier
                                .size(7.dp)
                                .clip(CircleShape)
                                .background(colors.trust)
                        )
                        Text(
                            text = "${sortedPeers.size} 台在线",
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.trust
                        )
                    }
                }
            }
        }

        if (sortedPeers.isEmpty()) {
            item(key = "nearby_empty") {
                RadarEmptyStateCard(
                    isStealth = ui.visibility == "Stealth",
                    onManualIp = onTapManualIp,
                    onRefresh = onRefresh
                )
            }
        } else {
            items(sortedPeers, key = { it.id }) { peer ->
                NearbyPeerCard(
                    peer = peer,
                    stagedCount = stagedCount,
                    busy = ui.busy,
                    onClick = { onTapPeer(peer) }
                )
            }
        }
    }
}

@Composable
private fun NearbyPeerCard(
    peer: PeerUiModel,
    stagedCount: Int,
    busy: Boolean,
    onClick: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    val isPhone = remember(peer.name) {
        val n = peer.name.lowercase()
        n.contains("iphone") || n.contains("pixel") || n.contains("android") ||
            n.contains("galaxy") || n.contains("xiaomi") || n.contains("oppo") ||
            n.contains("vivo") || n.contains("oneplus") || n.contains("pkx")
    }

    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .clickable(enabled = !busy, onClick = onClick),
        shape = RoundedCornerShape(20.dp),
        color = colors.surface,
        border = if (stagedCount > 0) BorderStroke(1.2.dp, colors.brand.copy(alpha = 0.45f)) else null,
        shadowElevation = if (colors.isDark) 0.dp else 1.dp
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            // Avatar with semantic Fleet shield OR neutral device icon
            Surface(
                modifier = Modifier.size(48.dp),
                shape = CircleShape,
                color = if (peer.isFleet) colors.trustContainer else colors.surfaceSubtle
            ) {
                Box(contentAlignment = Alignment.Center) {
                    NearlaneIcon(
                        kind = when {
                            peer.isFleet -> NearlaneIconKind.SHIELD
                            isPhone -> NearlaneIconKind.PHONE
                            else -> NearlaneIconKind.LAPTOP
                        },
                        tint = if (peer.isFleet) colors.trust else colors.inkPrimary,
                        sizeDp = 22.dp
                    )
                }
            }

            // Full-width readable device name (never crushed by 3 competing buttons!)
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Text(
                        text = peer.name,
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.inkPrimary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false)
                    )
                    if (peer.isFleet) {
                        Surface(shape = CircleShape, color = colors.trustContainer) {
                            Text(
                                text = "自有",
                                modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.trust
                            )
                        }
                    }
                }
                Text(
                    text = if (peer.isFleet) "免确认直传 · ${peer.address}" else "访客 · ${peer.address}",
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = colors.inkSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }

            // Single clear trailing affordance
            if (stagedCount > 0) {
                Surface(
                    shape = CircleShape,
                    color = colors.brand
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 9.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp)
                    ) {
                        NearlaneIcon(NearlaneIconKind.SEND_ARROW, Color.White, 14.dp)
                        Text("发送", style = MaterialTheme.typography.labelMedium, color = Color.White)
                    }
                }
            } else {
                Surface(
                    modifier = Modifier.size(36.dp),
                    shape = CircleShape,
                    color = colors.surfaceSubtle
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        NearlaneIcon(NearlaneIconKind.CHEVRON, colors.inkSecondary, 16.dp)
                    }
                }
            }
        }
    }
}

@Composable
private fun RadarEmptyStateCard(
    isStealth: Boolean,
    onManualIp: () -> Unit,
    onRefresh: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    val transition = rememberInfiniteTransition(label = "radarEmpty")
    val ringScale by transition.animateFloat(
        initialValue = 0.55f,
        targetValue = 1.0f,
        animationSpec = infiniteRepeatable(tween(2400, easing = FastOutSlowInEasing), RepeatMode.Restart),
        label = "ringScale"
    )
    val ringAlpha by transition.animateFloat(
        initialValue = 0.28f,
        targetValue = 0.0f,
        animationSpec = infiniteRepeatable(tween(2400, easing = FastOutSlowInEasing), RepeatMode.Restart),
        label = "ringAlpha"
    )

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(24.dp),
        color = colors.surface
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 24.dp, vertical = 32.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Box(
                modifier = Modifier.size(92.dp),
                contentAlignment = Alignment.Center
            ) {
                if (!isStealth) {
                    Canvas(modifier = Modifier.fillMaxSize()) {
                        drawCircle(
                            color = colors.info.copy(alpha = ringAlpha),
                            radius = (size.minDimension / 2f) * ringScale
                        )
                    }
                }
                Surface(
                    modifier = Modifier.size(52.dp),
                    shape = CircleShape,
                    color = colors.infoContainer
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        NearlaneIcon(NearlaneIconKind.WIFI, colors.info, 24.dp)
                    }
                }
            }

            Text(
                text = "正在搜寻同一 Wi-Fi 下的设备",
                style = MaterialTheme.typography.titleMedium,
                color = colors.inkPrimary,
                textAlign = TextAlign.Center
            )
            Text(
                text = "在另一台电脑或手机打开 Nearlane 即可自动发现；文件也会静默接收并保存至系统「下载/Nearlane」与相册。",
                style = MaterialTheme.typography.bodySmall,
                color = colors.inkSecondary,
                textAlign = TextAlign.Center
            )

            Spacer(modifier = Modifier.height(4.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                FilledTonalButton(
                    onClick = onRefresh,
                    shape = CircleShape,
                    modifier = Modifier.height(44.dp),
                    colors = ButtonDefaults.filledTonalButtonColors(
                        containerColor = colors.surfaceSubtle,
                        contentColor = colors.inkPrimary
                    )
                ) {
                    Text("重新扫描")
                }
                FilledTonalButton(
                    onClick = onManualIp,
                    shape = CircleShape,
                    modifier = Modifier.height(44.dp),
                    colors = ButtonDefaults.filledTonalButtonColors(
                        containerColor = colors.infoContainer,
                        contentColor = colors.info
                    )
                ) {
                    Text("手动 IP 直连")
                }
            }
        }
    }
}

// MARK: - Thumb-Zone Quick Send Dock (Ergonomic Bottom 1/3 Placement!)

@Composable
private fun ThumbZoneSendDock(
    stagedEntries: List<AndroidStagedEntry>,
    busy: Boolean,
    onPickMedia: () -> Unit,
    onPickFiles: () -> Unit,
    onPickFolder: () -> Unit,
    onOpenText: () -> Unit,
    onStageClipboard: () -> Unit,
    onRemoveStaged: (String) -> Unit,
    onClearStaged: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    val haptics = LocalHapticFeedback.current

    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp),
        shape = RoundedCornerShape(22.dp),
        color = colors.surface,
        border = BorderStroke(0.5.dp, colors.outlineSubtle),
        shadowElevation = if (colors.isDark) 0.dp else 2.dp
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            // Horizontal staged pills strip (only when items are staged)
            if (stagedEntries.isNotEmpty()) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Text(
                        text = "待发队列（${stagedEntries.size} 项）· 点上方设备发送",
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.brand
                    )
                    Text(
                        text = "清空",
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.inkSecondary,
                        modifier = Modifier
                            .clip(RoundedCornerShape(8.dp))
                            .clickable(onClick = onClearStaged)
                            .padding(horizontal = 8.dp, vertical = 4.dp)
                    )
                }
                LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    items(stagedEntries, key = { it.id }) { entry ->
                        Surface(
                            shape = CircleShape,
                            color = colors.surfaceSubtle
                        ) {
                            Row(
                                modifier = Modifier.padding(start = 12.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                CategoryVectorIcon(entry.icon, colors.brand, 14.dp)
                                Text(
                                    text = entry.label,
                                    style = MaterialTheme.typography.labelMedium,
                                    color = colors.inkPrimary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.widthIn(max = 136.dp)
                                )
                                Box(
                                    modifier = Modifier
                                        .size(28.dp)
                                        .clip(CircleShape)
                                        .clickable { onRemoveStaged(entry.id) },
                                    contentAlignment = Alignment.Center
                                ) {
                                    NearlaneIcon(NearlaneIconKind.CLOSE, colors.inkSecondary, 12.dp, "移除")
                                }
                            }
                        }
                    }
                }
            }

            // 5 compact ergonomic thumb buttons
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                DockActionChip(SendCategoryIcon.MEDIA, "媒体", colors.catMedia, colors.catMediaBg, !busy, Modifier.weight(1f)) {
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    onPickMedia()
                }
                DockActionChip(SendCategoryIcon.FILE, "文件", colors.catFile, colors.catFileBg, !busy, Modifier.weight(1f)) {
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    onPickFiles()
                }
                DockActionChip(SendCategoryIcon.FOLDER, "文件夹", colors.catFolder, colors.catFolderBg, !busy, Modifier.weight(1f)) {
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    onPickFolder()
                }
                DockActionChip(SendCategoryIcon.TEXT, "文本", colors.catText, colors.catTextBg, !busy, Modifier.weight(1f)) {
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    onOpenText()
                }
                DockActionChip(SendCategoryIcon.CLIPBOARD, "剪贴板", colors.catClip, colors.catClipBg, !busy, Modifier.weight(1f)) {
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    onStageClipboard()
                }
            }
        }
    }
}

@Composable
private fun DockActionChip(
    icon: SendCategoryIcon,
    label: String,
    tint: Color,
    bg: Color,
    enabled: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    Column(
        modifier = modifier
            .clip(RoundedCornerShape(14.dp))
            .clickable(enabled = enabled, onClick = onClick)
            .padding(vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(4.dp)
    ) {
        Surface(
            modifier = Modifier.size(36.dp),
            shape = CircleShape,
            color = bg
        ) {
            Box(contentAlignment = Alignment.Center) {
                CategoryVectorIcon(icon, if (enabled) tint else colors.inkTertiary, 18.dp, label)
            }
        }
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = if (enabled) colors.inkSecondary else colors.inkTertiary,
            maxLines = 1
        )
    }
}

// MARK: - Destination 2: Clean Filterable Inbox (Received Files & Texts)

@Composable
private fun InboxScreen(
    ui: NearlaneUiState,
    onCopyReceivedText: (String) -> Unit,
    onDismissReceivedText: (String) -> Unit,
    onOpenReceivedFile: (String) -> Unit,
    onShareReceivedFile: (String) -> Unit
) {
    val colors = LocalNearlaneColors.current
    var filter by rememberSaveable { mutableStateOf(InboxFilter.ALL) }

    val showTexts = (filter == InboxFilter.ALL || filter == InboxFilter.TEXT) && ui.recentTexts.isNotEmpty()
    val showFiles = (filter == InboxFilter.ALL || filter == InboxFilter.FILES) && ui.receivedFiles.isNotEmpty()

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp)
    ) {
        item(key = "inbox_filters") {
            val chipColors = FilterChipDefaults.filterChipColors(
                selectedContainerColor = colors.inkPrimary,
                selectedLabelColor = colors.canvas,
                containerColor = colors.surface,
                labelColor = colors.inkSecondary
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(
                    selected = filter == InboxFilter.ALL,
                    onClick = { filter = InboxFilter.ALL },
                    label = { Text("全部") },
                    shape = CircleShape,
                    colors = chipColors,
                    border = FilterChipDefaults.filterChipBorder(
                        enabled = true,
                        selected = filter == InboxFilter.ALL,
                        borderColor = colors.outlineSubtle,
                        selectedBorderColor = Color.Transparent
                    )
                )
                FilterChip(
                    selected = filter == InboxFilter.FILES,
                    onClick = { filter = InboxFilter.FILES },
                    label = { Text("文件 (${ui.receivedFiles.size})") },
                    shape = CircleShape,
                    colors = chipColors,
                    border = FilterChipDefaults.filterChipBorder(
                        enabled = true,
                        selected = filter == InboxFilter.FILES,
                        borderColor = colors.outlineSubtle,
                        selectedBorderColor = Color.Transparent
                    )
                )
                FilterChip(
                    selected = filter == InboxFilter.TEXT,
                    onClick = { filter = InboxFilter.TEXT },
                    label = { Text("文本 (${ui.recentTexts.size})") },
                    shape = CircleShape,
                    colors = chipColors,
                    border = FilterChipDefaults.filterChipBorder(
                        enabled = true,
                        selected = filter == InboxFilter.TEXT,
                        borderColor = colors.outlineSubtle,
                        selectedBorderColor = Color.Transparent
                    )
                )
            }
        }

        if (showTexts) {
            item(key = "inbox_texts_title") {
                Text(
                    text = "收到的文本与剪贴板",
                    style = MaterialTheme.typography.titleSmall,
                    color = colors.inkSecondary,
                    modifier = Modifier.padding(start = 4.dp)
                )
            }
            items(ui.recentTexts, key = { "txt_${it.transferIdHex}" }) { snippet ->
                ReceivedTextCard(
                    snippet = snippet,
                    onCopy = { onCopyReceivedText(snippet.text) },
                    onDismiss = { onDismissReceivedText(snippet.transferIdHex) }
                )
            }
        }

        if (showFiles) {
            item(key = "inbox_files_title") {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 4.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = "已接收文件",
                        style = MaterialTheme.typography.titleSmall,
                        color = colors.inkSecondary
                    )
                    Text(
                        text = "已同步至 下载/Nearlane",
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.inkTertiary
                    )
                }
            }
            item(key = "inbox_files_group") {
                Surface(
                    shape = RoundedCornerShape(20.dp),
                    color = colors.surface
                ) {
                    Column(modifier = Modifier.fillMaxWidth()) {
                        ui.receivedFiles.forEachIndexed { idx, rf ->
                            val isApk = rf.name.endsWith(".apk", ignoreCase = true)
                            val isMedia = remember(rf.name) {
                                val ext = rf.name.substringAfterLast('.', "").lowercase()
                                ext in setOf("jpg", "jpeg", "png", "webp", "heic", "gif", "mp4", "mov", "mkv")
                            }
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { onOpenReceivedFile(rf.absolutePath) }
                                    .padding(horizontal = 16.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp)
                            ) {
                                Surface(
                                    modifier = Modifier.size(42.dp),
                                    shape = RoundedCornerShape(12.dp),
                                    color = when {
                                        isApk -> colors.trustContainer
                                        isMedia -> colors.catMediaBg
                                        else -> colors.catFileBg
                                    }
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        when {
                                            isApk -> NearlaneIcon(NearlaneIconKind.APK, colors.trust, 20.dp)
                                            isMedia -> CategoryVectorIcon(SendCategoryIcon.MEDIA, colors.catMedia, 20.dp)
                                            else -> CategoryVectorIcon(SendCategoryIcon.FILE, colors.catFile, 20.dp)
                                        }
                                    }
                                }
                                Column(
                                    modifier = Modifier.weight(1f),
                                    verticalArrangement = Arrangement.spacedBy(2.dp)
                                ) {
                                    Text(
                                        text = rf.name,
                                        style = MaterialTheme.typography.bodyMedium,
                                        fontWeight = FontWeight.Medium,
                                        color = colors.inkPrimary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                    Text(
                                        text = formatBytes(rf.sizeBytes),
                                        style = MaterialTheme.typography.labelSmall,
                                        fontFamily = FontFamily.Monospace,
                                        color = colors.inkSecondary
                                    )
                                }
                                if (isApk) {
                                    Surface(shape = CircleShape, color = colors.trustContainer) {
                                        Text(
                                            text = "安装",
                                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                            style = MaterialTheme.typography.labelMedium,
                                            color = colors.trust
                                        )
                                    }
                                }
                                IconButton(
                                    onClick = { onShareReceivedFile(rf.absolutePath) }
                                ) {
                                    NearlaneIcon(NearlaneIconKind.SHARE, colors.inkSecondary, 18.dp, "分享文件")
                                }
                            }
                            if (idx < ui.receivedFiles.lastIndex) {
                                HorizontalDivider(
                                    modifier = Modifier.padding(start = 70.dp),
                                    thickness = 0.5.dp,
                                    color = colors.outlineSubtle
                                )
                            }
                        }
                    }
                }
            }
        }

        if (!showTexts && !showFiles) {
            item(key = "inbox_empty") {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(24.dp),
                    color = colors.surface
                ) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 24.dp, vertical = 40.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Surface(
                            modifier = Modifier.size(52.dp),
                            shape = CircleShape,
                            color = colors.surfaceSubtle
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                NearlaneIcon(NearlaneIconKind.TAB_INBOX, colors.inkSecondary, 24.dp)
                            }
                        }
                        Text("还没有收到内容", style = MaterialTheme.typography.titleMedium, color = colors.inkPrimary)
                        Text(
                            text = "其他设备发来的文件、照片和文本都会显示在这里，并自动同步至系统「下载/Nearlane」与相册。",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.inkSecondary,
                            textAlign = TextAlign.Center
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ReceivedTextCard(
    snippet: ReceivedTextUiModel,
    onCopy: () -> Unit,
    onDismiss: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    var copied by remember(snippet.transferIdHex) { mutableStateOf(false) }

    Surface(
        shape = RoundedCornerShape(20.dp),
        color = colors.surface,
        border = BorderStroke(1.dp, colors.info.copy(alpha = 0.25f))
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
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
                        color = colors.inkPrimary
                    )
                    Surface(shape = CircleShape, color = colors.infoContainer) {
                        Text(
                            text = if (snippet.kind == "clipboard") "剪贴板" else "文本",
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.info
                        )
                    }
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    FilledTonalButton(
                        onClick = {
                            copied = true
                            onCopy()
                        },
                        shape = CircleShape,
                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 0.dp),
                        modifier = Modifier.height(36.dp),
                        colors = ButtonDefaults.filledTonalButtonColors(
                            containerColor = if (copied) colors.trustContainer else colors.infoContainer,
                            contentColor = if (copied) colors.trust else colors.info
                        )
                    ) {
                        Text(if (copied) "已复制 ✓" else "复制", style = MaterialTheme.typography.labelMedium)
                    }
                    IconButton(onClick = onDismiss) {
                        NearlaneIcon(NearlaneIconKind.CLOSE, colors.inkTertiary, 16.dp, "关闭")
                    }
                }
            }
            Text(
                text = snippet.text,
                style = MaterialTheme.typography.bodyMedium,
                fontFamily = FontFamily.Monospace,
                color = colors.inkPrimary,
                maxLines = 5,
                overflow = TextOverflow.Ellipsis
            )
        }
    }
}

// MARK: - Destination 3: Settings (Identity, My Fleet, Storage, Updates)

@Composable
private fun SettingsScreen(
    ui: NearlaneUiState,
    onTapVisibility: () -> Unit,
    onCopyAddr: (String) -> Unit,
    onOpenPairing: () -> Unit,
    onOpenJoinPairing: () -> Unit,
    onRequestRevoke: (FleetMemberUiModel) -> Unit,
    onRefresh: () -> Unit,
    onCheckUpdates: () -> Unit,
    onOpenUrl: (String) -> Unit
) {
    val colors = LocalNearlaneColors.current
    val upd = ui.updateInfo

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp)
    ) {
        // 1. Device Identity & Visibility Card
        item(key = "settings_identity") {
            val addrText = if (ui.localIp.isNotEmpty()) "${ui.localIp}:${ui.listenPort}" else "UDP ${ui.listenPort}"
            val visText = when (ui.visibility) {
                "FleetOnly" -> "仅自有设备可见"
                "Stealth" -> "隐身模式"
                else -> "所有人可见"
            }
            SettingsCardGroup(title = "本机与可见性") {
                SettingsListRow(
                    title = ui.deviceName.ifBlank { Build.MODEL ?: "Android" },
                    subtitle = "$addrText · 点击复制本机地址",
                    trailingText = "复制",
                    onClick = { if (ui.localIp.isNotEmpty()) onCopyAddr(addrText) }
                )
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = colors.outlineSubtle)
                SettingsListRow(
                    title = "发现可见性",
                    subtitle = visText,
                    showChevron = true,
                    onClick = onTapVisibility
                )
            }
        }

        // 2. My Fleet & Pairing
        item(key = "settings_fleet") {
            SettingsCardGroup(title = "自有设备与配对") {
                if (ui.fleetMembers.isEmpty()) {
                    SettingsListRow(
                        title = "暂未配对其他设备",
                        subtitle = "在「附近」页点击访客设备，选择「设为自有设备」即可一键核对 6 位验证码配对"
                    )
                } else {
                    ui.fleetMembers.forEachIndexed { idx, member ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp)
                        ) {
                            Surface(
                                modifier = Modifier.size(38.dp),
                                shape = CircleShape,
                                color = colors.trustContainer
                            ) {
                                Box(contentAlignment = Alignment.Center) {
                                    NearlaneIcon(NearlaneIconKind.SHIELD, colors.trust, 18.dp)
                                }
                            }
                            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(
                                    text = member.deviceName,
                                    style = MaterialTheme.typography.bodyMedium,
                                    fontWeight = FontWeight.Medium,
                                    color = colors.inkPrimary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                                Text(
                                    text = "ID ${member.shortId} · 免确认直传",
                                    style = MaterialTheme.typography.labelSmall,
                                    fontFamily = FontFamily.Monospace,
                                    color = colors.inkSecondary
                                )
                            }
                            TextButton(onClick = { onRequestRevoke(member) }) {
                                Text("移除", color = colors.danger)
                            }
                        }
                        if (idx < ui.fleetMembers.lastIndex) {
                            HorizontalDivider(modifier = Modifier.padding(start = 66.dp), thickness = 0.5.dp, color = colors.outlineSubtle)
                        }
                    }
                }
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = colors.outlineSubtle)
                SettingsListRow(
                    title = "生成配对链接（120s）",
                    subtitle = "手动复制链接给另一台设备加入自有设备组",
                    showChevron = true,
                    onClick = onOpenPairing
                )
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = colors.outlineSubtle)
                SettingsListRow(
                    title = "加入已有配对",
                    subtitle = "粘贴对方生成的 nearlane://pair?... 链接",
                    showChevron = true,
                    onClick = onOpenJoinPairing
                )
            }
        }

        // 3. Storage & Transport
        item(key = "settings_storage") {
            SettingsCardGroup(title = "存储与传输") {
                SettingsListRow(
                    title = "接收保存位置",
                    subtitle = "系统「下载/Nearlane」，照片与视频自动同步至相册"
                )
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = colors.outlineSubtle)
                SettingsListRow(
                    title = "局域网传输引擎",
                    subtitle = if (ui.running) "QUIC mTLS 1.3 · UDP ${ui.listenPort} · 零公网连接" else "引擎未运行"
                )
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = colors.outlineSubtle)
                SettingsListRow(
                    title = "重新广播发现并同步记录",
                    subtitle = "刷新局域网 mDNS 与已接收文件索引",
                    showChevron = true,
                    onClick = onRefresh
                )
            }
        }

        // 4. About & Updates
        item(key = "settings_about") {
            SettingsCardGroup(title = "关于与更新") {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Surface(
                        modifier = Modifier.size(42.dp),
                        shape = RoundedCornerShape(12.dp),
                        color = colors.brand
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            NearDockLogoMark(Color.White, Modifier.size(26.dp))
                        }
                    }
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text("Nearlane", style = MaterialTheme.typography.titleSmall, color = colors.inkPrimary)
                        Text(
                            text = "v${upd.currentVersion} · 零账号离线近场直传",
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.inkSecondary
                        )
                    }
                }
                HorizontalDivider(modifier = Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = colors.outlineSubtle)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(enabled = !upd.checking, onClick = onCheckUpdates)
                        .padding(horizontal = 16.dp, vertical = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            text = if (upd.checking) "正在检查 GitHub 最新版本…" else stringResource(R.string.action_check_updates),
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.Medium,
                            color = colors.inkPrimary
                        )
                        if (upd.message.isNotEmpty()) {
                            Text(
                                text = upd.message,
                                style = MaterialTheme.typography.labelSmall,
                                color = when {
                                    upd.hasUpdate -> colors.brand
                                    upd.message.contains("失败") -> colors.warning
                                    upd.checked -> colors.trust
                                    else -> colors.inkSecondary
                                }
                            )
                        }
                    }
                    when {
                        upd.checking -> CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                            color = colors.info
                        )
                        upd.hasUpdate && upd.downloadUrl.isNotEmpty() -> {
                            Button(
                                onClick = { onOpenUrl(upd.downloadUrl) },
                                shape = CircleShape,
                                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 0.dp),
                                modifier = Modifier.height(36.dp),
                                colors = ButtonDefaults.buttonColors(containerColor = colors.brand)
                            ) {
                                Text("下载 APK", style = MaterialTheme.typography.labelMedium)
                            }
                        }
                        upd.checked -> {
                            TextButton(onClick = { onOpenUrl(upd.releaseUrl) }) {
                                Text("Release", color = colors.info)
                            }
                        }
                        else -> NearlaneIcon(NearlaneIconKind.CHEVRON, colors.inkTertiary, 16.dp)
                    }
                }
            }
        }
    }
}

@Composable
private fun SettingsCardGroup(title: String, content: @Composable ColumnScope.() -> Unit) {
    val colors = LocalNearlaneColors.current
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelMedium,
            color = colors.inkSecondary,
            modifier = Modifier.padding(start = 6.dp)
        )
        Surface(
            shape = RoundedCornerShape(20.dp),
            color = colors.surface
        ) {
            Column(modifier = Modifier.fillMaxWidth(), content = content)
        }
    }
}

@Composable
private fun SettingsListRow(
    title: String,
    subtitle: String,
    trailingText: String? = null,
    showChevron: Boolean = false,
    onClick: (() -> Unit)? = null
) {
    val colors = LocalNearlaneColors.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = colors.inkPrimary)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.inkSecondary)
        }
        if (trailingText != null) {
            Text(trailingText, style = MaterialTheme.typography.labelMedium, color = colors.info)
        }
        if (showChevron) {
            NearlaneIcon(NearlaneIconKind.CHEVRON, colors.inkTertiary, 16.dp)
        }
    }
}

// MARK: - Peak-End Celebratory Live Transfer & Pairing Progress Dock

@Composable
private fun LiveTransferDockCard(
    transfer: ActiveTransferUiModel,
    onOpenInbox: () -> Unit,
    onDismiss: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    val haptics = LocalHapticFeedback.current
    val isPair = transfer.direction == "pair"
    val isFailed = transfer.status == "failed"
    val isDone = transfer.status == "completed"
    LaunchedEffect(transfer.transferIdHex, transfer.status) {
        if (isDone) {
            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
        }
    }
    val isDeclined = isFailed && (
        transfer.errorMessage?.contains("拒绝") == true ||
            transfer.errorMessage?.contains("取消") == true ||
            transfer.errorMessage?.contains("declined", ignoreCase = true) == true
        )
    val accent = when {
        isDeclined -> colors.warning
        isFailed -> colors.danger
        isDone -> colors.trust
        else -> colors.info
    }
    val pct = if (transfer.totalBytes > 0L) {
        (transfer.bytesTransferred.toFloat() / transfer.totalBytes.toFloat()).coerceIn(0f, 1f)
    } else if (isDone) 1f else 0f

    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 6.dp),
        shape = RoundedCornerShape(18.dp),
        color = colors.surface,
        border = BorderStroke(1.2.dp, accent.copy(alpha = 0.45f)),
        shadowElevation = if (colors.isDark) 0.dp else 3.dp
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Surface(
                    modifier = Modifier.size(28.dp),
                    shape = CircleShape,
                    color = accent.copy(alpha = 0.14f)
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        NearlaneIcon(
                            kind = when {
                                isDone -> NearlaneIconKind.CHECK
                                isPair -> NearlaneIconKind.SHIELD
                                transfer.direction == "send" -> NearlaneIconKind.SEND_ARROW
                                else -> NearlaneIconKind.TAB_INBOX
                            },
                            tint = accent,
                            sizeDp = 15.dp
                        )
                    }
                }
                Text(
                    text = when {
                        isPair && isDone -> "已将「${transfer.peerName}」设为自有设备"
                        isPair -> "配对 · ${transfer.peerName}"
                        transfer.direction == "send" && isDone -> "已发送至 ${transfer.peerName}"
                        transfer.direction == "send" -> "正在发送至 ${transfer.peerName}"
                        isDone -> "已收到来自 ${transfer.peerName} 的文件"
                        else -> "正在接收自 ${transfer.peerName}"
                    },
                    style = MaterialTheme.typography.titleSmall,
                    color = colors.inkPrimary,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                val meta = when {
                    isDeclined -> "已取消"
                    isFailed -> "失败"
                    isDone -> if (transfer.totalBytes > 0L) formatBytes(transfer.totalBytes) else "完成"
                    transfer.status == "waiting_approval" -> "等待确认"
                    transfer.speedBytesPerSec > 0L -> "${formatBytes(transfer.speedBytesPerSec)}/s"
                    else -> "连接中"
                }
                Text(
                    text = meta,
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                    color = accent
                )
                if (isDone && transfer.direction == "receive") {
                    Text(
                        text = "查看",
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.info,
                        modifier = Modifier
                            .clip(RoundedCornerShape(8.dp))
                            .clickable(onClick = onOpenInbox)
                            .padding(horizontal = 6.dp, vertical = 2.dp)
                    )
                }
                if (!transfer.isActive) {
                    IconButton(
                        onClick = onDismiss,
                        modifier = Modifier.size(40.dp)
                    ) {
                        NearlaneIcon(NearlaneIconKind.CLOSE, colors.inkTertiary, 16.dp, "关闭进度条")
                    }
                }
            }

            if (isPair && transfer.itemNames.isNotEmpty()) {
                Text(
                    text = transfer.itemNames.first(),
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = accent
                )
            } else if (transfer.isActive || isDone) {
                LinearProgressIndicator(
                    progress = { pct },
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(5.dp)
                        .clip(CircleShape),
                    color = accent,
                    trackColor = colors.surfaceSubtle
                )
            }

            if (!transfer.errorMessage.isNullOrBlank()) {
                Text(
                    text = transfer.errorMessage,
                    style = MaterialTheme.typography.bodySmall,
                    color = accent,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis
                )
            }
        }
    }
}
