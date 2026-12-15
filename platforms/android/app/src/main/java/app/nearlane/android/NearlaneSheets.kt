package app.nearlane.android

import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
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
import androidx.compose.ui.unit.sp

/**
 * Thumb-zone action sheet when tapping a discovered peer with no pre-staged items.
 * Gives effortless 1-thumb access to all 5 send categories plus 1-tap Fleet trust pairing.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PeerActionBottomSheet(
    peer: PeerUiModel,
    busy: Boolean,
    onDismiss: () -> Unit,
    onSendFiles: () -> Unit,
    onSendFolder: () -> Unit,
    onSendMedia: () -> Unit,
    onSendText: () -> Unit,
    onSendClipboard: () -> Unit,
    onPairAsFleet: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    val haptics = LocalHapticFeedback.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        dragHandle = { BottomSheetDefaults.DragHandle(color = colors.inkTertiary.copy(alpha = 0.4f)) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp)
        ) {
            // Peer identity header
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                Surface(
                    modifier = Modifier.size(48.dp),
                    shape = CircleShape,
                    color = if (peer.isFleet) colors.trustContainer else colors.surfaceSubtle
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        NearlaneIcon(
                            kind = if (peer.isFleet) NearlaneIconKind.SHIELD else NearlaneIconKind.LAPTOP,
                            tint = if (peer.isFleet) colors.trust else colors.inkPrimary,
                            sizeDp = 22.dp
                        )
                    }
                }
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Text(
                            text = "发送至 ${peer.name}",
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.inkPrimary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false)
                        )
                        if (peer.isFleet) {
                            Surface(shape = CircleShape, color = colors.trustContainer) {
                                Text(
                                    text = "自有设备",
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                                    style = MaterialTheme.typography.labelSmall,
                                    color = colors.trust
                                )
                            }
                        }
                    }
                    Text(
                        text = if (peer.isFleet) "${peer.address} · 免确认直传" else "${peer.address} · 访客需确认",
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        color = colors.inkSecondary
                    )
                }
            }

            // 5 Color-coded Category Tiles (Thumb Zone!)
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                SheetCategoryTile(
                    icon = SendCategoryIcon.MEDIA,
                    label = "照片/视频",
                    iconTint = colors.catMedia,
                    iconBg = colors.catMediaBg,
                    enabled = !busy,
                    modifier = Modifier.weight(1f),
                    onClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onSendMedia()
                    }
                )
                SheetCategoryTile(
                    icon = SendCategoryIcon.FILE,
                    label = "文件",
                    iconTint = colors.catFile,
                    iconBg = colors.catFileBg,
                    enabled = !busy,
                    modifier = Modifier.weight(1f),
                    onClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onSendFiles()
                    }
                )
                SheetCategoryTile(
                    icon = SendCategoryIcon.FOLDER,
                    label = "文件夹",
                    iconTint = colors.catFolder,
                    iconBg = colors.catFolderBg,
                    enabled = !busy,
                    modifier = Modifier.weight(1f),
                    onClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onSendFolder()
                    }
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                SheetCategoryTile(
                    icon = SendCategoryIcon.TEXT,
                    label = "输入文本",
                    iconTint = colors.catText,
                    iconBg = colors.catTextBg,
                    enabled = !busy,
                    modifier = Modifier.weight(1f),
                    onClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onSendText()
                    }
                )
                SheetCategoryTile(
                    icon = SendCategoryIcon.CLIPBOARD,
                    label = "发送剪贴板",
                    iconTint = colors.catClip,
                    iconBg = colors.catClipBg,
                    enabled = !busy,
                    modifier = Modifier.weight(1f),
                    onClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onSendClipboard()
                    }
                )
            }

            // Dedicated 1-tap Trust / Pair option for Guest devices (zero clutter on main row!)
            if (!peer.isFleet) {
                Surface(
                    shape = RoundedCornerShape(16.dp),
                    color = colors.trustContainer,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(16.dp))
                        .clickable(enabled = !busy) {
                            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                            onPairAsFleet()
                        }
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp)
                    ) {
                        NearlaneIcon(NearlaneIconKind.SHIELD, colors.trust, 22.dp)
                        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                text = "设为自有设备",
                                style = MaterialTheme.typography.titleSmall,
                                color = colors.trust
                            )
                            Text(
                                text = "双方核对 6 位验证码完成配对，此后互传免弹窗自动接收",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.inkSecondary
                            )
                        }
                        NearlaneIcon(NearlaneIconKind.CHEVRON, colors.trust, 16.dp)
                    }
                }
            }
        }
    }
}

@Composable
private fun SheetCategoryTile(
    icon: SendCategoryIcon,
    label: String,
    iconTint: Color,
    iconBg: Color,
    enabled: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    Surface(
        modifier = modifier
            .height(84.dp)
            .clip(RoundedCornerShape(16.dp))
            .clickable(enabled = enabled, onClick = onClick),
        shape = RoundedCornerShape(16.dp),
        color = colors.surfaceSubtle
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(horizontal = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center
        ) {
            Surface(
                modifier = Modifier.size(38.dp),
                shape = CircleShape,
                color = iconBg
            ) {
                Box(contentAlignment = Alignment.Center) {
                    CategoryVectorIcon(
                        kind = icon,
                        tint = if (enabled) iconTint else colors.inkTertiary,
                        sizeDp = 20.dp
                    )
                }
            }
            Spacer(modifier = Modifier.height(6.dp))
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = if (enabled) colors.inkPrimary else colors.inkTertiary,
                maxLines = 1
            )
        }
    }
}

/**
 * Visibility & Local Identity Sheet — keeps technical IP:Port & visibility explanations
 * cleanly one tap away from the compact header pill without cluttering the radar home.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun VisibilityAndIdentitySheet(
    ui: NearlaneUiState,
    onSelectVisibility: (String) -> Unit,
    onCopyAddress: (String) -> Unit,
    onDismiss: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    val haptics = LocalHapticFeedback.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        dragHandle = { BottomSheetDefaults.DragHandle(color = colors.inkTertiary.copy(alpha = 0.4f)) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp)
        ) {
            Text(
                text = "本机状态与可见性",
                style = MaterialTheme.typography.titleMedium,
                color = colors.inkPrimary
            )

            // Copyable local LAN address pill
            val addrText = if (ui.localIp.isNotEmpty()) "${ui.localIp}:${ui.listenPort}" else "UDP ${ui.listenPort}"
            Surface(
                shape = RoundedCornerShape(16.dp),
                color = colors.surfaceSubtle,
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(16.dp))
                    .clickable(enabled = ui.localIp.isNotEmpty()) {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onCopyAddress(addrText)
                    }
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Box(
                        modifier = Modifier
                            .size(10.dp)
                            .clip(CircleShape)
                            .background(if (ui.running) colors.trust else colors.warning)
                    )
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            text = ui.deviceName.ifBlank { "Android" },
                            style = MaterialTheme.typography.titleSmall,
                            color = colors.inkPrimary
                        )
                        Text(
                            text = if (ui.running) "$addrText · QUIC mTLS 1.3" else "正在启动本地传输引擎…",
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace,
                            color = colors.inkSecondary
                        )
                    }
                    if (ui.localIp.isNotEmpty()) {
                        Surface(shape = CircleShape, color = colors.surface) {
                            Row(
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp)
                            ) {
                                NearlaneIcon(NearlaneIconKind.COPY, colors.inkPrimary, 14.dp)
                                Text("复制", style = MaterialTheme.typography.labelMedium, color = colors.inkPrimary)
                            }
                        }
                    }
                }
            }

            // 3 Clear Visibility Choices with Human Explanations
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val options = listOf(
                    Triple("Everyone", "所有人可见", "同一 Wi-Fi 下的设备均可发现本机；陌生访客传文件需手动确认"),
                    Triple("FleetOnly", "仅自有设备可见", "隐藏设备名，仅已配对自有设备可通过加密标签发现并免弹窗直传"),
                    Triple("Stealth", "隐身模式", "不对外广播，附近设备无法搜到本机（不影响你主动发送）")
                )
                options.forEach { (mode, title, desc) ->
                    val selected = ui.visibility == mode
                    Surface(
                        shape = RoundedCornerShape(16.dp),
                        color = if (selected) colors.infoContainer else colors.surfaceSubtle,
                        border = if (selected) BorderStroke(1.5.dp, colors.info) else null,
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(16.dp))
                            .clickable {
                                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                onSelectVisibility(mode)
                                onDismiss()
                            }
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp)
                        ) {
                            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(
                                    text = title,
                                    style = MaterialTheme.typography.titleSmall,
                                    color = if (selected) colors.info else colors.inkPrimary
                                )
                                Text(
                                    text = desc,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.inkSecondary
                                )
                            }
                            if (selected) {
                                NearlaneIcon(NearlaneIconKind.CHECK, colors.info, 20.dp)
                            }
                        }
                    }
                }
            }
        }
    }
}

/**
 * Global High-Trust SAS Verification Sheet (Guest Transfer OR 1-Tap Fleet Pairing).
 * Replaces centered AlertDialog with a thumb-zone Bottom Sheet.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SasApprovalBottomSheet(
    offer: GuestOfferUiModel,
    onAccept: () -> Unit,
    onDecline: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    val haptics = LocalHapticFeedback.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = { /* require explicit Accept or Decline */ },
        sheetState = sheetState,
        containerColor = colors.surface,
        dragHandle = null
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 24.dp, vertical = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(16.dp)
        ) {
            Surface(
                modifier = Modifier.size(52.dp),
                shape = CircleShape,
                color = if (offer.isPairingRequest) colors.trustContainer else colors.warningContainer
            ) {
                Box(contentAlignment = Alignment.Center) {
                    NearlaneIcon(
                        kind = if (offer.isPairingRequest) NearlaneIconKind.SHIELD else NearlaneIconKind.TAB_INBOX,
                        tint = if (offer.isPairingRequest) colors.trust else colors.warning,
                        sizeDp = 26.dp
                    )
                }
            }

            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                Text(
                    text = if (offer.isPairingRequest) "收到自有设备配对请求" else "收到传入传输请求",
                    style = MaterialTheme.typography.headlineSmall,
                    color = colors.inkPrimary
                )
                Text(
                    text = "来自 ${offer.peerName}",
                    style = MaterialTheme.typography.titleSmall,
                    color = colors.inkSecondary
                )
            }

            // High-legibility 6-digit SAS verification pill
            Surface(
                shape = RoundedCornerShape(18.dp),
                color = colors.surfaceSubtle,
                modifier = Modifier.fillMaxWidth()
            ) {
                Column(
                    modifier = Modifier.padding(vertical = 16.dp, horizontal = 20.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    Text(
                        text = "安全核对码 (SAS)",
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.inkTertiary
                    )
                    Text(
                        text = formatSasCode(offer.sasCode),
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.Bold,
                        fontSize = 30.sp,
                        letterSpacing = 3.sp,
                        color = colors.inkPrimary
                    )
                }
            }

            if (offer.isPairingRequest) {
                Text(
                    text = "请核对对方屏幕显示的 6 位验证码一致。确认后双方互为「自有设备」，此后互传文件与文本将免弹窗自动接收。",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.inkSecondary,
                    textAlign = TextAlign.Center
                )
            } else {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    Text(
                        text = "${offer.totalEntries} 项 · ${formatBytes(offer.totalBytes)}",
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.inkPrimary
                    )
                    if (offer.fileNames.isNotEmpty()) {
                        Text(
                            text = offer.fileNames.joinToString("、"),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.inkSecondary,
                            textAlign = TextAlign.Center,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                    if (offer.hasExecutable) {
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = colors.warningContainer
                        ) {
                            Text(
                                text = "包含可执行文件/安装包，请确认发送方可靠",
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.warning
                            )
                        }
                    }
                }
            }

            // Full-width thumb-zone CTA pair (52dp height >= 48dp touch target)
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                FilledTonalButton(
                    onClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onDecline()
                    },
                    modifier = Modifier
                        .weight(1f)
                        .height(52.dp),
                    shape = CircleShape,
                    colors = ButtonDefaults.filledTonalButtonColors(
                        containerColor = colors.surfaceSubtle,
                        contentColor = colors.inkPrimary
                    )
                ) {
                    Text(stringResource(R.string.guest_decline), style = MaterialTheme.typography.labelLarge)
                }
                Button(
                    onClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        onAccept()
                    },
                    modifier = Modifier
                        .weight(1.3f)
                        .height(52.dp),
                    shape = CircleShape,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = if (offer.isPairingRequest) colors.trust else colors.brand,
                        contentColor = Color.White
                    )
                ) {
                    Text(
                        text = if (offer.isPairingRequest) "确认配对" else stringResource(R.string.guest_accept),
                        style = MaterialTheme.typography.labelLarge
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TextComposerBottomSheet(
    targetPeer: PeerUiModel?,
    busy: Boolean,
    onDismiss: () -> Unit,
    onStage: (String) -> Unit,
    onSendDirect: (PeerUiModel, String) -> Unit
) {
    val colors = LocalNearlaneColors.current
    val context = LocalContext.current
    val haptics = LocalHapticFeedback.current
    var draft by remember { mutableStateOf("") }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        dragHandle = { BottomSheetDefaults.DragHandle(color = colors.inkTertiary.copy(alpha = 0.4f)) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = if (targetPeer != null) "发送文本至 ${targetPeer.name}" else "添加文本到待发队列",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.inkPrimary
                )
                TextButton(
                    onClick = {
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        val clip = cm.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
                        if (clip.isNotBlank()) draft = clip
                    }
                ) {
                    Text("粘贴剪贴板", color = colors.info)
                }
            }

            OutlinedTextField(
                value = draft,
                onValueChange = { draft = it },
                placeholder = { Text("输入文字、代码片段或链接…", color = colors.inkTertiary) },
                minLines = 4,
                maxLines = 8,
                shape = RoundedCornerShape(16.dp),
                modifier = Modifier.fillMaxWidth()
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                FilledTonalButton(
                    enabled = draft.isNotBlank(),
                    onClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onStage(draft.trim())
                    },
                    modifier = Modifier
                        .weight(1f)
                        .height(48.dp),
                    shape = CircleShape,
                    colors = ButtonDefaults.filledTonalButtonColors(
                        containerColor = colors.surfaceSubtle,
                        contentColor = colors.inkPrimary
                    )
                ) {
                    Text("加入队列")
                }
                if (targetPeer != null) {
                    Button(
                        enabled = !busy && draft.isNotBlank(),
                        onClick = {
                            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                            onSendDirect(targetPeer, draft.trim())
                        },
                        modifier = Modifier
                            .weight(1.2f)
                            .height(48.dp),
                        shape = CircleShape,
                        colors = ButtonDefaults.buttonColors(containerColor = colors.brand)
                    ) {
                        Text("立即发送")
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ManualIpBottomSheet(
    initialAddr: String,
    stagedCount: Int,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit
) {
    val colors = LocalNearlaneColors.current
    var addr by remember { mutableStateOf(initialAddr) }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        dragHandle = { BottomSheetDefaults.DragHandle(color = colors.inkTertiary.copy(alpha = 0.4f)) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            Text("手动输入目标地址", style = MaterialTheme.typography.titleMedium, color = colors.inkPrimary)
            Text(
                text = "当路由开启 AP 隔离或跨网段无法自动发现时，可输入对方显示的局域网 IP:端口 直连。",
                style = MaterialTheme.typography.bodySmall,
                color = colors.inkSecondary
            )
            OutlinedTextField(
                value = addr,
                onValueChange = { addr = it },
                placeholder = { Text("例如 192.168.40.214:53318", color = colors.inkTertiary) },
                singleLine = true,
                shape = RoundedCornerShape(16.dp),
                modifier = Modifier.fillMaxWidth()
            )
            Button(
                enabled = addr.trim().contains(':'),
                onClick = { onConfirm(addr.trim()) },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(50.dp),
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand)
            ) {
                Text(if (stagedCount > 0) "立即发送（$stagedCount 项）" else "选择文件并发送")
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PairOpenBottomSheet(
    pairingUri: String,
    onCopy: (String) -> Unit,
    onDismiss: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        dragHandle = { BottomSheetDefaults.DragHandle(color = colors.inkTertiary.copy(alpha = 0.4f)) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            Text("配对链接（120 秒有效）", style = MaterialTheme.typography.titleMedium, color = colors.inkPrimary)
            Text(
                text = "在另一台设备的 Nearlane「设置 → 加入已有配对」粘贴下方链接，完成后双方免弹窗直传：",
                style = MaterialTheme.typography.bodySmall,
                color = colors.inkSecondary
            )
            Surface(
                shape = RoundedCornerShape(14.dp),
                color = colors.surfaceSubtle,
                modifier = Modifier.fillMaxWidth()
            ) {
                Text(
                    text = pairingUri.ifEmpty { "正在生成加密配对链接…" },
                    modifier = Modifier.padding(14.dp),
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = colors.inkPrimary
                )
            }
            Button(
                enabled = pairingUri.isNotEmpty(),
                onClick = { onCopy(pairingUri) },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(50.dp),
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand)
            ) {
                Text("复制配对链接")
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PairJoinBottomSheet(
    busy: Boolean,
    onJoin: (String) -> Unit,
    onDismiss: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    val context = LocalContext.current
    var uri by remember { mutableStateOf("") }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        dragHandle = { BottomSheetDefaults.DragHandle(color = colors.inkTertiary.copy(alpha = 0.4f)) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text("加入已有配对", style = MaterialTheme.typography.titleMedium, color = colors.inkPrimary)
                TextButton(
                    onClick = {
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        val clip = cm.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString()?.trim().orEmpty()
                        if (clip.startsWith("nearlane://")) uri = clip
                    }
                ) {
                    Text("粘贴链接", color = colors.info)
                }
            }
            OutlinedTextField(
                value = uri,
                onValueChange = { uri = it },
                placeholder = { Text("粘贴 nearlane://pair?... 链接", color = colors.inkTertiary) },
                singleLine = true,
                shape = RoundedCornerShape(16.dp),
                modifier = Modifier.fillMaxWidth()
            )
            Button(
                enabled = !busy && uri.trim().startsWith("nearlane://"),
                onClick = { onJoin(uri.trim()) },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(50.dp),
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand)
            ) {
                Text("加入自有设备组")
            }
        }
    }
}

@Composable
fun RevokeFleetConfirmDialog(
    member: FleetMemberUiModel,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit
) {
    val colors = LocalNearlaneColors.current
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.surface,
        shape = RoundedCornerShape(24.dp),
        title = { Text("移除自有设备？", color = colors.inkPrimary, fontWeight = FontWeight.Bold) },
        text = {
            Text(
                text = "移除「${member.deviceName}」后，该设备将立即失去免确认直传权限，恢复为访客模式。",
                style = MaterialTheme.typography.bodyMedium,
                color = colors.inkSecondary
            )
        },
        confirmButton = {
            Button(
                onClick = onConfirm,
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = colors.danger)
            ) {
                Text("确认移除")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = colors.inkSecondary)
            }
        }
    )
}
