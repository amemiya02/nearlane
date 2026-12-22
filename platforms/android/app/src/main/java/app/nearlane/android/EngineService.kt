package app.nearlane.android

import android.app.ActivityManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.IBinder
import android.os.PowerManager
import androidx.compose.runtime.snapshotFlow
import androidx.core.app.ServiceCompat
import androidx.core.content.getSystemService
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.launch

/** Keeps the engine running while the app is closed, with a notification that says so. */
class EngineService : Service() {
    private val app get() = application as NearlaneApp
    private val scope = MainScope()
    /** Wi-Fi drops the packets by which devices find each other unless somebody asks for them. */
    private lateinit var multicast: WifiManager.MulticastLock
    private lateinit var awake: PowerManager.WakeLock

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val model = app.model
        multicast = getSystemService<WifiManager>()!!.createMulticastLock(TAG).apply { acquire() }
        awake = getSystemService<PowerManager>()!!.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, TAG)
        awake.setReferenceCounted(false)
        model.start()
        scope.launch {
            snapshotFlow { model.transfers.find { it.isRunning } }.conflate().collect { transfer ->
                app.notifier.showOngoing(transfer)
                if (transfer != null) awake.acquire(AWAKE_MS) else if (awake.isHeld) awake.release()
                // The system ignores apps that change notifications too often.
                delay(1_000)
            }
        }
        scope.launch {
            snapshotFlow { model.isVisible || model.receivesInBackground || model.transfers.any { it.isRunning } }.collectLatest { isNeeded ->
                if (!isNeeded) {
                    // The app is also hidden while the user picks a file.
                    delay(LINGER_MS)
                    stopSelf()
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val id = intent?.data?.schemeSpecificPart
        when (intent?.action) {
            ACCEPT -> if (id != null) app.model.answer(id, accept = true)
            DECLINE -> if (id != null) app.model.answer(id, accept = false)
            QUIT -> {
                getSystemService<ActivityManager>()!!.appTasks.forEach { it.finishAndRemoveTask() }
                stopSelf()
                return START_NOT_STICKY
            }
        }
        try {
            val notification = app.notifier.ongoing(app.model.transfers.find { it.isRunning })
            ServiceCompat.startForeground(this, Notifier.ONGOING, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        } catch (_: IllegalStateException) {
            // Android does not let every restart happen in the background. Opening the app starts it again.
            stopSelf()
            return START_NOT_STICKY
        }
        return START_STICKY
    }

    override fun onDestroy() {
        scope.cancel()
        app.model.stop()
        app.notifier.hideOngoing()
        multicast.release()
        if (awake.isHeld) awake.release()
        super.onDestroy()
    }

    companion object {
        private const val TAG = "nearlane:engine"
        private const val AWAKE_MS = 60_000L
        private const val LINGER_MS = 60_000L
        const val ACCEPT = "app.nearlane.android.ACCEPT"
        const val DECLINE = "app.nearlane.android.DECLINE"
        const val QUIT = "app.nearlane.android.QUIT"

        fun intent(context: Context, action: String? = null, id: String? = null): Intent =
            Intent(action, id?.let { Uri.fromParts("nearlane", it, null) }, context, EngineService::class.java)
    }
}
