@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3AdaptiveApi::class, ExperimentalFoundationApi::class)

package app.nearlane.android

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.border
import androidx.compose.foundation.content.ReceiveContentListener
import androidx.compose.foundation.content.TransferableContent
import androidx.compose.foundation.content.consume
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.recalculateWindowInsets
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.adaptive.ExperimentalMaterial3AdaptiveApi
import androidx.compose.material3.adaptive.layout.AnimatedPane
import androidx.compose.material3.adaptive.layout.ListDetailPaneScaffoldRole
import androidx.compose.material3.adaptive.layout.PaneAdaptedValue
import androidx.compose.material3.adaptive.navigation.NavigableListDetailPaneScaffold
import androidx.compose.material3.adaptive.navigation.ThreePaneScaffoldNavigator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

/** The devices, and next to them or on top of them the one to send to. */
@Composable
fun DevicesScreen(model: AppModel, navigator: ThreePaneScaffoldNavigator<Nothing>) {
    val scope = rememberCoroutineScope()
    val showsBoth = navigator.scaffoldValue.run {
        primary == PaneAdaptedValue.Expanded && secondary == PaneAdaptedValue.Expanded
    }
    var removed by remember { mutableStateOf<Device?>(null) }
    NavigableListDetailPaneScaffold(
        navigator,
        listPane = {
            AnimatedPane(Modifier.recalculateWindowInsets()) {
                DeviceList(model, selected = model.recipient.takeIf { showsBoth }, onRemove = { removed = it }) { device ->
                    model.recipient = device.id
                    scope.launch { navigator.navigateTo(ListDetailPaneScaffoldRole.Detail) }
                }
            }
        },
        detailPane = {
            AnimatedPane(Modifier.recalculateWindowInsets()) {
                val goBack: () -> Unit = { scope.launch { navigator.navigateBack() } }
                DeviceDetail(model, onRemove = { removed = it }, onBack = goBack.takeUnless { showsBoth })
            }
        },
    )
    removed?.let { device -> RemovalDialog(model, device) { removed = null } }
}

@Composable
private fun DeviceList(model: AppModel, selected: String?, onRemove: (Device) -> Unit, onChoose: (Device) -> Unit) {
    val (mine, nearby) = model.devices.partition { it.trusted }
    ListScreen({
        TopAppBar(
            title = { Text(stringResource(R.string.app_name)) },
            navigationIcon = { BrandMark(Modifier.padding(horizontal = Space.inset).size(Size.icon)) },
            actions = { IconAction(R.drawable.ic_add_link, stringResource(R.string.pair_title)) { model.openPairing() } },
        )
    }) {
        attention(model)
        if (!model.draft.isEmpty && selected == null) item(key = "draft") { DraftSummary(model, Modifier.animateItem()) }
        item(key = "mine") { SectionTitle(stringResource(R.string.devices_mine), Modifier.animateItem()) }
        deviceRows(mine, model, selected, onRemove, onChoose)
        if (mine.isEmpty()) {
            item(key = "none") {
                Card(Modifier.animateItem()) {
                    Text(stringResource(R.string.devices_mine_none))
                    TextButton({ model.openPairing() }) { Text(stringResource(R.string.pair_title)) }
                }
            }
        }
        // Without a network nobody can be found, and the notice above says so.
        if (nearby.isEmpty() && !model.canFindDevices) return@ListScreen
        item(key = "nearby") { SectionTitle(stringResource(R.string.devices_nearby), Modifier.animateItem()) }
        deviceRows(nearby, model, selected, onRemove, onChoose)
        if (nearby.isEmpty()) item(key = "looking") { Looking(isAlone = mine.isEmpty(), Modifier.animateItem()) }
    }
}

private fun LazyListScope.deviceRows(
    devices: List<Device>, model: AppModel, selected: String?, onRemove: (Device) -> Unit, onChoose: (Device) -> Unit,
) = itemsIndexed(devices, key = { _, device -> device.id }) { index, device ->
    SegmentedListItem(
        selected = device.id == selected,
        onClick = { onChoose(device) },
        shapes = ListItemDefaults.segmentedShapes(index, devices.size),
        modifier = Modifier.animateItem(),
        colors = ListItemDefaults.segmentedColors(containerColor = MaterialTheme.colorScheme.card),
        leadingContent = { DeviceBadge(device) },
        supportingContent = { DeviceStatus(device, model.activeTransfer(device)) },
        trailingContent = { DeviceMenu(model, device, onRemove) },
        verticalAlignment = Alignment.CenterVertically,
    ) { Text(device.name, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

@Composable
private fun DeviceStatus(device: Device, transfer: Transfer?) {
    if (transfer == null) {
        Text(stringResource(if (device.online) R.string.device_online else R.string.device_offline))
    } else {
        Row(horizontalArrangement = Arrangement.spacedBy(Space.near), verticalAlignment = Alignment.CenterVertically) {
            Text(LocalContext.current.status(transfer), maxLines = 1)
            TransferProgress(transfer, Modifier.weight(1f))
        }
    }
}

@Composable
fun TransferProgress(transfer: Transfer, modifier: Modifier = Modifier) {
    val progress = transfer.progress
    val track = MaterialTheme.colorScheme.surfaceVariant
    if (progress == null) LinearProgressIndicator(modifier, trackColor = track)
    else LinearProgressIndicator({ progress }, modifier, trackColor = track)
}

@Composable
private fun DeviceMenu(model: AppModel, device: Device, onRemove: (Device) -> Unit) {
    val entry = if (device.trusted) MenuEntry(stringResource(R.string.device_remove)) { onRemove(device) }
    else MenuEntry(stringResource(R.string.device_pair)) { model.requestPairing(device.id) }
    MoreMenu(device.name, listOf(entry))
}

@Composable
private fun Looking(isAlone: Boolean, modifier: Modifier) {
    Card(modifier) {
        Row(horizontalArrangement = Arrangement.spacedBy(Space.inset), verticalAlignment = Alignment.CenterVertically) {
            CircularProgressIndicator(Modifier.size(Size.icon), color = MaterialTheme.colorScheme.onSurfaceVariant, strokeWidth = 2.dp)
            Text(
                stringResource(if (isAlone) R.string.devices_nearby_hint else R.string.devices_nearby_none),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

/** What was shared from another app waits here until a device is chosen. */
@Composable
private fun DraftSummary(model: AppModel, modifier: Modifier) {
    val count = model.draft.files.size
    Card(modifier.padding(top = Space.near)) {
        Row(horizontalArrangement = Arrangement.spacedBy(Space.inset), verticalAlignment = Alignment.CenterVertically) {
            Icon(painterResource(R.drawable.ic_send), null, tint = MaterialTheme.colorScheme.primary)
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.compose_choose), style = MaterialTheme.typography.titleMedium)
                Text(
                    if (count > 0) pluralStringResource(R.plurals.items, count, count) else model.draft.message.text.trim().toString(),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            IconAction(R.drawable.ic_close, stringResource(R.string.action_cancel), onClick = model::clearDraft)
        }
    }
}

@Composable
private fun RemovalDialog(model: AppModel, device: Device, onClose: () -> Unit) {
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(stringResource(R.string.device_remove_title, device.name)) },
        text = { Text(stringResource(R.string.device_remove_body)) },
        dismissButton = { QuietButton(stringResource(R.string.action_cancel), onClick = onClose) },
        confirmButton = {
            TextButton({
                model.settle("remove_device", device.id)
                onClose()
            }) { Text(stringResource(R.string.action_remove), color = MaterialTheme.colorScheme.error) }
        },
    )
}

/** Sending to one device, and what went on with it before. */
@Composable
private fun DeviceDetail(model: AppModel, onRemove: (Device) -> Unit, onBack: (() -> Unit)?) {
    val current = model.recipientDevice
    // Somebody nearby may be gone for a moment, while the user writes to them.
    var known by remember(model.recipient) { mutableStateOf(current) }
    if (current != null) known = current
    val device = known?.copy(online = current?.online == true)
    if (device == null) {
        ListScreen({ if (onBack != null) TopAppBar({}, navigationIcon = { BackButton(onBack) }) }) {
            item { EmptyHint(R.drawable.ic_send, stringResource(R.string.compose_choose), stringResource(R.string.compose_choose_hint)) }
        }
        return
    }
    var isDropTarget by remember { mutableStateOf(false) }
    val receiver = remember(model) { FileReceiver(model) { isDropTarget = it } }
    ListScreen({
        TopAppBar(
            title = {
                Row(horizontalArrangement = Arrangement.spacedBy(Space.near), verticalAlignment = Alignment.CenterVertically) {
                    DeviceBadge(device)
                    Text(
                        stringResource(if (isDropTarget) R.string.compose_drop_on else R.string.compose_to, device.name),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            },
            navigationIcon = { if (onBack != null) BackButton(onBack) },
            actions = { if (current != null) DeviceMenu(model, current, onRemove) },
        )
    }, Modifier.contentReceiver(receiver).border(2.dp, if (isDropTarget) MaterialTheme.colorScheme.primary else Color.Transparent)) {
        if (onBack != null) attention(model)
        item(key = "composer") { Composer(model, device, isGone = current == null, Modifier.animateItem()) }
        item(key = "space") { Spacer(Modifier.height(Space.inset)) }
        transferRows(model, model.transfers.filter { it.peerId == model.recipient })
    }
}

@Composable
private fun BackButton(onBack: () -> Unit) {
    IconAction(R.drawable.ic_arrow_back, stringResource(R.string.action_back), onClick = onBack)
}

/** Takes files that are dropped or pasted, or that the keyboard inserts. Text is left to the text field. */
private class FileReceiver(private val model: AppModel, private val onHover: (Boolean) -> Unit) : ReceiveContentListener {
    override fun onDragEnter() = onHover(true)
    override fun onDragExit() = onHover(false)
    override fun onDragEnd() = onHover(false)

    override fun onReceive(transferableContent: TransferableContent): TransferableContent? {
        onHover(false)
        return transferableContent.consume { item -> item.uri?.let { model.add(listOf(it)) } != null }
    }
}
