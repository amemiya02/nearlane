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
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.IBinder
import androidx.core.app.NotificationCompat
import java.io.File
import java.net.Inet4Address
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit

/**
 * Foreground Service (`connectedDevice`) hosting `nearlane-core` via JNI (§4.3)
 * plus dual-layer LAN discovery:
 *  1) `WifiManager.MulticastLock` so Rust `MdnsService` receives/sends 224.0.0.251:5353
 *  2) Native Android `NsdManager.registerService` + `discoverServices` + `resolveService`
 */
class NearlaneTransferService : Service() {
    companion object {
        const val CHANNEL_ID = "nearlane_transfer"
        const val NOTIFICATION_ID = 1001
        const val SERVICE_TYPE = "_nearlane._udp."
    }

    private var multicastLock: WifiManager.MulticastLock? = null
    private var nsdManager: NsdManager? = null
    private var discoveryListener: NsdManager.DiscoveryListener? = null
    private var registrationListener: NsdManager.RegistrationListener? = null
    private var registeredServiceName: String? = null
    private var poller: ScheduledExecutorService? = null

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
        val notif = buildNotification(getString(R.string.device_online))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            runCatching {
                startForeground(
                    NOTIFICATION_ID,
                    notif,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
                )
            }.onFailure {
                runCatching { startForeground(NOTIFICATION_ID, notif) }
            }
        } else {
            startForeground(NOTIFICATION_ID, notif)
        }

        acquireMulticastLock()
        val exec = Executors.newSingleThreadScheduledExecutor()
        poller = exec
        exec.execute {
            startRustEngine()
            startNsdRegistrationAndDiscovery()
        }
        exec.scheduleWithFixedDelay(
            { runCatching { NearlaneRuntime.refreshFromEngine() } },
            800,
            1500,
            TimeUnit.MILLISECONDS
        )
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        NearlaneRuntime.refreshFromEngine()
        return START_STICKY
    }

    private fun acquireMulticastLock() {
        val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager ?: return
        runCatching {
            val lock = wm.createMulticastLock("nearlane-mdns")
            lock.setReferenceCounted(false)
            lock.acquire()
            multicastLock = lock
        }
    }

    private fun startRustEngine() {
        if (NearlaneRuntime.nativeHandle != 0L) return
        if (!NearlaneFfiBridge.isLoaded) {
            NearlaneRuntime.setBanner("Native library libnearlane_ffi.so failed to load.")
            return
        }
        val dataDir = File(filesDir, "nearlane").apply { mkdirs() }.absolutePath
        val extDownloads = getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)
        val recvDir = File(extDownloads ?: filesDir, "Nearlane").apply { mkdirs() }.absolutePath
        val deviceName = (Build.MODEL ?: "Android").trim()

        val handle = runCatching {
            NearlaneFfiBridge.nativeStart(dataDir, recvDir, deviceName, true)
        }.getOrDefault(0L)

        NearlaneRuntime.nativeHandle = handle
        NearlaneRuntime.refreshFromEngine()
    }

    private fun startNsdRegistrationAndDiscovery() {
        val mgr = getSystemService(Context.NSD_SERVICE) as? NsdManager ?: return
        nsdManager = mgr

        val st = NearlaneRuntime.state.value
        val listenPort = if (st.listenPort > 0) st.listenPort else 53318
        val deviceName = st.deviceName.ifBlank { Build.MODEL ?: "Android" }

        // 1) Advertise this Android device over OS NsdManager so macOS/iOS/Windows/Linux see it immediately
        val regInfo = NsdServiceInfo().apply {
            serviceName = "nl-android-${(Build.MODEL ?: "device").filter { it.isLetterOrDigit() }.take(12)}"
            serviceType = SERVICE_TYPE
            port = listenPort
            setAttribute("v", "1")
            setAttribute("mode", "e")
            setAttribute("name", deviceName)
        }
        val regListener = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(info: NsdServiceInfo?) {
                registeredServiceName = info?.serviceName
            }
            override fun onRegistrationFailed(info: NsdServiceInfo?, errorCode: Int) {}
            override fun onServiceUnregistered(info: NsdServiceInfo?) {}
            override fun onUnregistrationFailed(info: NsdServiceInfo?, errorCode: Int) {}
        }
        registrationListener = regListener
        runCatching {
            mgr.registerService(regInfo, NsdManager.PROTOCOL_DNS_SD, regListener)
        }

        // 2) Discover nearby Nearlane devices via OS NsdManager + resolve IP/port/TXT
        val discListener = object : NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(serviceType: String?, errorCode: Int) {}
            override fun onStopDiscoveryFailed(serviceType: String?, errorCode: Int) {}
            override fun onDiscoveryStarted(regType: String?) {}
            override fun onDiscoveryStopped(serviceType: String?) {}

            override fun onServiceFound(serviceInfo: NsdServiceInfo?) {
                val info = serviceInfo ?: return
                if (info.serviceName == registeredServiceName) return
                resolveNsdService(mgr, info)
            }

            override fun onServiceLost(serviceInfo: NsdServiceInfo?) {
                val name = serviceInfo?.serviceName ?: return
                NearlaneRuntime.removeNsdPeer(name)
            }
        }
        discoveryListener = discListener
        runCatching {
            mgr.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, discListener)
        }
    }

    @Suppress("DEPRECATION")
    private fun resolveNsdService(mgr: NsdManager, info: NsdServiceInfo) {
        val resolveListener = object : NsdManager.ResolveListener {
            override fun onResolveFailed(serviceInfo: NsdServiceInfo?, errorCode: Int) {}
            override fun onServiceResolved(resolved: NsdServiceInfo?) {
                val r = resolved ?: return
                if (r.serviceName == registeredServiceName) return
                val hostAddr = pickBestAddress(r) ?: return
                val port = r.port
                if (port <= 0) return

                val txtName = r.attributes["name"]?.let { String(it, Charsets.UTF_8) }
                val mode = r.attributes["mode"]?.let { String(it, Charsets.UTF_8) } ?: "e"
                val displayName = txtName?.takeIf { it.isNotBlank() } ?: r.serviceName
                val formattedAddr = if (hostAddr.contains(':')) "[$hostAddr]:$port" else "$hostAddr:$port"

                NearlaneRuntime.updateNsdPeer(
                    r.serviceName,
                    PeerUiModel(
                        id = r.serviceName,
                        name = displayName,
                        address = formattedAddr,
                        isFleet = mode == "f",
                        spkiHex = null,
                        source = "NSD"
                    )
                )
            }
        }
        runCatching { mgr.resolveService(info, resolveListener) }
    }

    @Suppress("DEPRECATION")
    private fun pickBestAddress(info: NsdServiceInfo): String? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val addrs = info.hostAddresses
            val v4 = addrs.filterIsInstance<Inet4Address>().firstOrNull { !it.isLoopbackAddress }
            if (v4 != null) return v4.hostAddress
            val any = addrs.firstOrNull { !it.isLoopbackAddress }
            if (any != null) return any.hostAddress
        }
        return info.host?.hostAddress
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
        poller?.shutdownNow()
        poller = null
        discoveryListener?.let { l -> runCatching { nsdManager?.stopServiceDiscovery(l) } }
        registrationListener?.let { l -> runCatching { nsdManager?.unregisterService(l) } }
        NearlaneRuntime.clearNsdPeers()
        val handle = NearlaneRuntime.nativeHandle
        if (handle != 0L) {
            NearlaneRuntime.nativeHandle = 0L
            runCatching { NearlaneFfiBridge.nativeStop(handle) }
        }
        runCatching { if (multicastLock?.isHeld == true) multicastLock?.release() }
        multicastLock = null
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
