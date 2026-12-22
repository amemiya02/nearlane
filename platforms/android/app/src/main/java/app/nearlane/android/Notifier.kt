package app.nearlane.android

import android.Manifest.permission.POST_NOTIFICATIONS
import android.app.Notification
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.net.Uri
import android.os.Build
import androidx.annotation.StringRes
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationChannelCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import java.io.File

/** Tells about questions, arrivals and failures while the user looks elsewhere. */
class Notifier(private val app: Context, private val model: AppModel) {
    private val manager = NotificationManagerCompat.from(app)
    private var shownApprovals = emptySet<String>()

    init {
        // Whoever asked an earlier run of the app is gone.
        manager.activeNotifications.filter { it.notification.channelId == REQUESTS }.forEach { manager.cancel(it.tag, it.id) }
        fun channel(id: String, importance: Int, @StringRes name: Int) =
            NotificationChannelCompat.Builder(id, importance).setName(app.getString(name)).build()
        manager.createNotificationChannelsCompat(
            listOf(
                channel(REQUESTS, NotificationManagerCompat.IMPORTANCE_HIGH, R.string.notify_channel_requests),
                channel(ACTIVITY, NotificationManagerCompat.IMPORTANCE_DEFAULT, R.string.activity),
                channel(SERVICE, NotificationManagerCompat.IMPORTANCE_LOW, R.string.notify_channel_transfers),
            ),
        )
    }

    fun update(before: List<Transfer>) {
        val approvals = if (model.isVisible) emptyList() else model.approvals
        (shownApprovals - approvals.mapTo(mutableSetOf()) { it.id }).forEach { manager.cancel(it, EVENT) }
        approvals.filter { it.id !in shownApprovals }.forEach(::show)
        shownApprovals = approvals.mapTo(mutableSetOf()) { it.id }

        if (model.isVisible) return
        val running = before.filterNot { it.isOver }.mapTo(mutableSetOf()) { it.id }
        for (transfer in model.transfers) {
            if (transfer.id !in running) continue
            if (transfer.status == Transfer.Status.Failed) showFailure(transfer)
            if (transfer.status == Transfer.Status.Completed && transfer.direction == Transfer.Direction.Receive) showArrival(transfer)
        }
    }

    private fun show(approval: Approval) {
        val words = question(approval)
        val notification = event(REQUESTS, app.title(approval), words.first(), MainActivity.SHOW_DEVICES)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setStyle(NotificationCompat.BigTextStyle().bigText(words.joinToString("\n")))
            .setTimeoutAfter((approval.expiresAtMs - System.currentTimeMillis()).coerceAtLeast(1))
            .addAction(answer(R.string.action_decline, EngineService.DECLINE, approval))
        // Programs deserve a look at the whole question, which a tap opens. Android 11 would accept from the lock screen.
        if (!approval.hasExecutable && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) notification.addAction(answer(R.string.action_accept, EngineService.ACCEPT, approval))
        post(approval.id, notification.build())
    }

    /** What it is about, and then what to think of before saying yes. */
    private fun question(approval: Approval): List<String> = listOfNotNull(
        // In one short line, so that a stranger can neither imitate the others nor push them out of sight.
        app.details(approval).replace(Regex("\\s+"), " ").let { if (it.length > MAX_DETAILS) it.take(MAX_DETAILS) + "…" else it },
        if (approval.hasExecutable) app.getString(R.string.approval_programs) else null,
        if (approval.code.isEmpty()) app.getString(R.string.approval_no_code)
        else "${app.getString(R.string.approval_code)} ${codeWords(approval.code)}",
    )

    private fun answer(@StringRes title: Int, action: String, approval: Approval) =
        NotificationCompat.Action.Builder(0, app.getString(title), service(action, approval.id))
            // Nobody else may accept while the phone is locked.
            .setAuthenticationRequired(action == EngineService.ACCEPT)
            .build()

    private fun showArrival(transfer: Transfer) {
        val text = model.texts[transfer.id]
        val notification = event(ACTIVITY, app.arrival(transfer), text?.text ?: app.content(transfer), MainActivity.SHOW_ACTIVITY)
        text?.link()?.let { link ->
            notification.addAction(0, app.getString(R.string.action_open), activity(Intent(Intent.ACTION_VIEW, link)))
        }
        if (transfer.saved.isNotEmpty()) {
            val isFile = transfer.saved.size == 1 && File(transfer.saved.first()).isFile
            val title = if (isFile) R.string.action_open else R.string.action_show_in_folder
            // The activity knows what to do if there is no app for the file.
            val open = Intent(MainActivity.OPEN_RECEIVED, Uri.fromParts("nearlane", transfer.id, null), app, MainActivity::class.java)
            notification.addAction(0, app.getString(title), activity(open))
        }
        post(transfer.id, notification.build())
    }

    private fun showFailure(transfer: Transfer) {
        val reason = app.remarks(transfer).firstOrNull() ?: app.status(transfer)
        post(transfer.id, event(ACTIVITY, app.content(transfer), reason, MainActivity.SHOW_ACTIVITY).build())
    }

    private fun event(channel: String, title: String, text: String, target: String) = builder(channel, target)
        .setContentTitle(title)
        .setContentText(text)
        .setStyle(NotificationCompat.BigTextStyle().bigText(text))
        .setAutoCancel(true)

    /** Shows that the engine runs, and what it is busy with. */
    fun ongoing(transfer: Transfer?): Notification {
        val notification = builder(SERVICE, MainActivity.SHOW_ACTIVITY).setOngoing(true).setOnlyAlertOnce(true).setShowWhen(false)
        if (transfer == null) {
            notification.setContentTitle(app.getString(R.string.notify_ready)).setCategory(NotificationCompat.CATEGORY_SERVICE)
        } else {
            val percent = transfer.progress?.let { (it * 100).toInt() }
            notification.setContentTitle(app.content(transfer)).setCategory(NotificationCompat.CATEGORY_PROGRESS)
                .setContentText(app.summary(transfer))
                .setProgress(100, percent ?: 0, percent == null)
        }
        return notification.addAction(0, app.getString(R.string.action_quit), service(EngineService.QUIT)).build()
    }

    fun showOngoing(transfer: Transfer?) = post(null, ongoing(transfer), ONGOING)

    fun hideOngoing() = manager.cancel(ONGOING)

    private fun builder(channel: String, target: String) = NotificationCompat.Builder(app, channel)
        .setSmallIcon(R.drawable.ic_mark)
        .setColor(app.getColor(R.color.accent))
        .setContentIntent(activity(Intent(target, null, app, MainActivity::class.java)))

    private fun post(tag: String?, notification: Notification, id: Int = EVENT) {
        if (ActivityCompat.checkSelfPermission(app, POST_NOTIFICATIONS) == PERMISSION_GRANTED) manager.notify(tag, id, notification)
    }

    private fun activity(intent: Intent) = PendingIntent.getActivity(app, 0, intent, FLAGS)

    private fun service(action: String, id: String? = null) =
        PendingIntent.getService(app, 0, EngineService.intent(app, action, id), FLAGS)

    companion object {
        const val ONGOING = 1
        private const val EVENT = 2
        private const val MAX_DETAILS = 160
        private const val FLAGS = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        private const val REQUESTS = "requests"
        private const val ACTIVITY = "activity"
        private const val SERVICE = "nearlane_transfer"
    }
}
