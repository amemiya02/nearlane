@file:OptIn(ExperimentalMaterial3Api::class)

package app.nearlane.android

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.FirstBaseline
import androidx.compose.ui.layout.LastBaseline
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.sp
import androidx.core.content.getSystemService
import app.nearlane.android.Transfer.Status
import java.io.File
import kotlinx.coroutines.delay

@Composable
fun ActivityScreen(model: AppModel) {
    val context = LocalContext.current
    val received = stringResource(R.string.action_show_received)
    val clear = stringResource(R.string.action_clear_finished)
    ListScreen({
        TopAppBar(
            title = { Text(stringResource(R.string.activity)) },
            actions = {
                IconAction(R.drawable.ic_folder, received) { context.showReceived(model) }
                if (model.transfers.any { it.isOver }) IconAction(R.drawable.ic_ink_eraser, clear) { model.perform("clear_transfers") }
            },
        )
    }) {
        attention(model)
        transferRows(model, model.transfers)
        if (model.transfers.isEmpty()) {
            item { EmptyHint(R.drawable.ic_sync_alt, stringResource(R.string.activity_none), stringResource(R.string.activity_none_hint), Modifier.fillMaxWidth()) }
        }
    }
}

fun LazyListScope.transferRows(model: AppModel, transfers: List<Transfer>) =
    itemsIndexed(transfers, key = { _, transfer -> transfer.id }) { index, transfer ->
        TransferRow(model, transfer, model.texts[transfer.id], index, transfers.size, Modifier.animateItem())
    }

/** One transfer or message, with everything that can be done about it. */
@Composable
private fun TransferRow(model: AppModel, transfer: Transfer, text: ReceivedText?, index: Int, count: Int, modifier: Modifier) {
    val context = LocalContext.current
    val open: (() -> Unit)? = if (transfer.saved.isEmpty()) null else ({ if (!context.open(transfer.saved)) model.failure = "source_unreadable" })
    val openLabel = stringResource(R.string.action_open)
    val shapes = ListItemDefaults.segmentedShapes(index, count)
    val colors = ListItemDefaults.segmentedColors(containerColor = MaterialTheme.colorScheme.card)
    val icon = @Composable { Icon(painterResource(transfer.icon), null, tint = transfer.tint()) }
    val details = @Composable { TransferDetails(model, transfer, text) }
    val action = @Composable { TransferAction(model, transfer, text, open) }
    val title = @Composable {
        if (text != null) Text(text.text, maxLines = 6, overflow = TextOverflow.Ellipsis)
        else Text(context.content(transfer), maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
    }
    if (open == null) {
        SegmentedListItem(shapes, modifier, true, icon, action, null, details, Alignment.Top, colors, content = title)
    } else {
        val labelled = modifier.semantics { onClick(openLabel) { open(); true } }
        SegmentedListItem(open, shapes, labelled, true, icon, action, null, details, Alignment.Top, colors = colors, content = title)
    }
}

@Composable
private fun TransferDetails(model: AppModel, transfer: Transfer, text: ReceivedText?) {
    val context = LocalContext.current
    val numbers = MaterialTheme.typography.bodyMedium.steady
    Column(Modifier.freshBaselines(), Arrangement.spacedBy(Space.tight)) {
        Text(context.summary(transfer), style = numbers)
        if (transfer.isRunning) TransferProgress(transfer, Modifier.fillMaxWidth())
        if (transfer.status == Status.Transferring) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(Space.inset)) {
                Text(context.amountDone(transfer), style = numbers)
                Text(context.pace(transfer), style = numbers)
            }
        }
        if (transfer.status == Status.Waiting && transfer.code != null) {
            Text(stringResource(R.string.transfer_compare, codeWords(transfer.code)), style = numbers, color = MaterialTheme.colorScheme.onSurface)
        }
        val color = if (transfer.status == Status.Failed) MaterialTheme.colorScheme.error else MaterialTheme.signals.warning
        for (remark in context.remarks(transfer)) Text(remark, style = numbers, color = color)

        // The buttons line up with the text although they have space around it.
        FlowRow(Modifier.offset(x = -Space.near - Space.tight)) {
            if (transfer.isOver && transfer.canRetry) {
                QuietButton(stringResource(R.string.action_retry)) { model.settle("retry_transfer", transfer.id) }
            }
            if (text != null) CopyButton(text.text)
            text?.link()?.let { link ->
                QuietButton(stringResource(R.string.action_open)) { context.launch(Intent(Intent.ACTION_VIEW, link)) }
            }
        }
    }
}

/**
 * A list item takes its height from whether the baselines say that there is more than one line. Compose does not
 * update them when a line goes away, so an item that lost its progress or its buttons would stay too high.
 */
private fun Modifier.freshBaselines() = layout { measurable, constraints ->
    val content = measurable.measure(constraints)
    val last = if (content.height > ONE_LINE.roundToPx()) 1 else 0
    layout(content.width, content.height, mapOf(FirstBaseline to 0, LastBaseline to last)) { content.place(0, 0) }
}

private val ONE_LINE = 30.sp

/** Stopping is one tap away. Everything else that can be done is in a menu. */
@Composable
private fun TransferAction(model: AppModel, transfer: Transfer, text: ReceivedText?, open: (() -> Unit)?) {
    val context = LocalContext.current
    if (!transfer.isOver) {
        IconAction(R.drawable.ic_close, stringResource(R.string.action_cancel)) { model.settle("cancel_transfer", transfer.id) }
        return
    }
    val entries = mutableListOf<MenuEntry>()
    if (open != null) {
        entries += MenuEntry(stringResource(R.string.action_open), open)
        entries += MenuEntry(stringResource(R.string.action_show_in_folder)) { context.showFolder(File(transfer.saved.first()).parentFile) }
        entries += MenuEntry(stringResource(R.string.action_share)) { context.share(transfer.saved) }
    }
    if (text != null) entries += MenuEntry(stringResource(R.string.action_copy)) { context.copy(text.text) }
    if (transfer.canRetry) entries += MenuEntry(stringResource(R.string.action_retry)) { model.settle("retry_transfer", transfer.id) }
    entries += MenuEntry(stringResource(R.string.action_dismiss)) { model.settle("dismiss_transfer", transfer.id) }
    MoreMenu(context.content(transfer), entries)
}

@get:DrawableRes
private val Transfer.icon
    get() = when (status) {
        Status.Failed -> R.drawable.ic_error
        Status.Cancelled -> R.drawable.ic_block
        Status.Queued -> R.drawable.ic_schedule
        else -> if (direction == Transfer.Direction.Send) R.drawable.ic_arrow_circle_up else R.drawable.ic_arrow_circle_down
    }

@Composable
private fun Transfer.tint(): Color = when (status) {
    Status.Failed -> MaterialTheme.colorScheme.error
    Status.Completed -> MaterialTheme.signals.success
    else -> MaterialTheme.colorScheme.onSurfaceVariant
}

/** Says that it worked, for a moment. */
@Composable
fun CopyButton(text: String, label: String = stringResource(R.string.action_copy), enabled: Boolean = true) {
    val context = LocalContext.current
    var copies by remember { mutableIntStateOf(0) }
    LaunchedEffect(copies) {
        if (copies == 0) return@LaunchedEffect
        delay(2_000)
        copies = 0
    }
    QuietButton(if (copies > 0) stringResource(R.string.action_copied) else label, enabled = enabled) {
        context.copy(text)
        // The system says it itself since Android 13.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) copies += 1
    }
}

fun Context.copy(text: String) {
    getSystemService<ClipboardManager>()?.setPrimaryClip(ClipData.newPlainText(null, text))
}
