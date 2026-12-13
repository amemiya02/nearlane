package app.nearlane.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat

/**
 * Foreground Service (`connectedDevice`) hosting `nearlane-core` during active transfers
 * and opt-in always-on receiving (§4.3).
 *
 * Uses native Android `NsdManager` for L1 DNS-SD discovery (`_nearlane._udp`) (§5.2).
 */
class NearlaneTransferService : Service() {
    companion object {
        const val CHANNEL_ID = "nearlane_transfer"
        const val NOTIFICATION_ID = 1001
        const val SERVICE_TYPE = "_nearlane._udp."
    }

    private var nativeHandle: Long = 0L
    private var nsdManager: NsdManager? = null
    private var discoveryListener: NsdManager.DiscoveryListener? = null

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
        val notif = buildNotification(getString(R.string.transfer_status_transferring))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notif,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
            )
        } else {
            startForeground(NOTIFICATION_ID, notif)
        }

        val dataDir = filesDir.resolve("nearlane").absolutePath
        nativeHandle = runCatching {
            NearlaneFfiBridge.nativeStart(dataDir, Build.MODEL ?: "Android", true)
        }.getOrDefault(0L)

        startNsdDiscovery()
    }

    private fun startNsdDiscovery() {
        val mgr = getSystemService(Context.NSD_SERVICE) as? NsdManager ?: return
        val listener = object : NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(serviceType: String?, errorCode: Int) {}
            override fun onStopDiscoveryFailed(serviceType: String?, errorCode: Int) {}
            override fun onDiscoveryStarted(regType: String?) {}
            override fun onDiscoveryStopped(serviceType: String?) {}
            override fun onServiceFound(serviceInfo: NsdServiceInfo?) {}
            override fun onServiceLost(serviceInfo: NsdServiceInfo?) {}
        }
        runCatching { mgr.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener) }
        nsdManager = mgr
        discoveryListener = listener
    }

    private fun createNotificationChannel() {
        val mgr = getSystemService(NotificationManager::class.java)
        val ch = NotificationChannel(
            CHANNEL_ID,
            getString(R.string.app_name),
            NotificationManager.IMPORTANCE_LOW
        )
        mgr.createNotificationChannel(ch)
    }

    private fun buildNotification(content: String): Notification {
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle(getString(R.string.app_name))
            .setContentText(content)
            .setSmallIcon(android.R.drawable.stat_sys_upload)
            .setOngoing(true)
            .build()
    }

    override fun onDestroy() {
        discoveryListener?.let { l -> runCatching { nsdManager?.stopServiceDiscovery(l) } }
        if (nativeHandle != 0L) {
            runCatching { NearlaneFfiBridge.nativeStop(nativeHandle) }
            nativeHandle = 0L
        }
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
