package app.nearlane.android

import android.content.Context
import android.net.Uri
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.annotation.PluralsRes
import androidx.core.net.toUri
import app.nearlane.android.Transfer.Direction
import app.nearlane.android.Transfer.Status

// Words for what the engine tells, for the screens and the notifications.

private fun Context.counted(@PluralsRes words: Int, count: Long, vararg more: Any): String {
    val number = count.coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
    return resources.getQuantityString(words, number, number, *more)
}

fun Context.size(bytes: Long): String = Formatter.formatShortFileSize(this, bytes)

private fun Context.names(items: List<String>, total: Long): String = when (items.size) {
    0 -> counted(R.plurals.items, total)
    1 -> items.first()
    else -> getString(R.string.items_more, items.size - 1, items.first())
}

fun Context.title(approval: Approval): String = when (approval.kind) {
    Approval.Kind.Files -> counted(R.plurals.approval_files, approval.entriesTotal, approval.peerName)
    Approval.Kind.Text -> getString(R.string.approval_text, approval.peerName)
    Approval.Kind.Pairing -> getString(R.string.approval_pairing, approval.peerName)
}

/** What it is about, like “Report.pdf and 2 more · 12 MB”. */
fun Context.details(approval: Approval): String = when (approval.kind) {
    Approval.Kind.Files -> joined(names(approval.items, approval.entriesTotal), size(approval.bytesTotal))
    Approval.Kind.Text -> approval.text.orEmpty()
    Approval.Kind.Pairing -> getString(R.string.approval_pairing_body)
}

fun Context.content(transfer: Transfer): String =
    if (transfer.kind == Transfer.Kind.Text) getString(R.string.transfer_message) else names(transfer.items, transfer.entriesTotal)

fun Context.peer(transfer: Transfer): String =
    getString(if (transfer.direction == Direction.Send) R.string.transfer_to else R.string.transfer_from, transfer.peerName)

fun Context.status(transfer: Transfer): String {
    val sends = transfer.direction == Direction.Send
    return getString(
        when (transfer.status) {
            Status.Queued -> R.string.status_queued
            Status.Connecting -> R.string.status_connecting
            Status.Waiting -> R.string.status_waiting
            Status.Transferring -> if (sends) R.string.status_sending else R.string.status_receiving
            Status.Finishing -> R.string.status_finishing
            Status.Completed -> if (sends) R.string.status_sent else R.string.status_received
            Status.Failed -> R.string.status_failed
            Status.Cancelled -> R.string.status_cancelled
        },
    )
}

/** Like “To iPhone · Sent · 12 MB · 09:41”, without what changes all the time. */
fun Context.summary(transfer: Transfer): String {
    val hasSize = transfer.kind == Transfer.Kind.Files && transfer.bytesTotal > 0 && transfer.status != Status.Transferring
    return joined(
        peer(transfer),
        status(transfer),
        if (hasSize) size(transfer.bytesTotal) else "",
        if (transfer.isOver) time(transfer.createdAtMs) else "",
    )
}

fun Context.amountDone(transfer: Transfer): String =
    getString(R.string.transfer_progress, size(transfer.bytesDone), size(transfer.bytesTotal))

/** Like “9 MB/s · 7 seconds left”, or nothing while nobody knows. */
fun Context.pace(transfer: Transfer): String {
    val seconds = transfer.secondsLeft ?: return ""
    val left = when {
        seconds < 60 -> counted(R.plurals.transfer_seconds_left, seconds.coerceAtLeast(1))
        seconds < 3600 -> counted(R.plurals.transfer_minutes_left, seconds / 60)
        else -> counted(R.plurals.transfer_hours_left, seconds / 3600)
    }
    return joined(getString(R.string.transfer_rate, size(transfer.bytesPerSec)), left)
}

/** Everything about a transfer that is not as it should be. */
fun Context.remarks(transfer: Transfer): List<String> = buildList {
    if (transfer.lacksCode) add(getString(R.string.approval_no_code))
    transfer.error?.let { add(getString(errorWords(it.code))) }
    if (transfer.skipped > 0) add(counted(R.plurals.transfer_skipped, transfer.skipped))
    if (transfer.rejected > 0) add(counted(R.plurals.transfer_rejected, transfer.rejected))
}

fun Context.arrival(transfer: Transfer): String =
    if (transfer.kind == Transfer.Kind.Text) getString(R.string.notify_message, transfer.peerName)
    else counted(R.plurals.notify_received, transfer.items.size.coerceAtLeast(1).toLong(), transfer.peerName)

/** The time, with the day unless it is today. */
private fun Context.time(ms: Long): String {
    val day = if (DateUtils.isToday(ms)) 0 else DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_ALL
    return DateUtils.formatDateTime(this, ms, DateUtils.FORMAT_SHOW_TIME or day)
}

private fun joined(vararg parts: String): String = parts.filter { it.isNotEmpty() }.joinToString(" · ")

/** Two halves are easier to compare than six digits. */
fun codeWords(code: String): String = "${code.take(3)} ${code.drop(3)}"

/** The address, if the message is nothing but a link to a page. */
fun ReceivedText.link(): Uri? {
    val address = text.trim()
    if (address.any(Char::isWhitespace)) return null
    return address.toUri().takeIf { it.scheme?.lowercase() in setOf("http", "https") && !it.host.isNullOrEmpty() }
}
