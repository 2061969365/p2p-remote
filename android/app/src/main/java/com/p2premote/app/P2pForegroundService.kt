package com.p2premote.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch

/**
 * Default No-VPN background engine service.
 *
 * Uses a Foreground Service + WakeLock + WiFiLock + NetworkCallback so
 * existing proxy/VPN apps on Android keep working untouched.
 */
class P2pForegroundService : Service() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var lastConfigJson: String? = null

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
        acquireLocks()
        registerNetworkCallback()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopEngine()
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_START -> {
                val cfg = intent.getStringExtra(EXTRA_CONFIG_JSON)
                if (!cfg.isNullOrBlank()) {
                    lastConfigJson = cfg
                    startForeground(NOTIFICATION_ID, buildNotification("正在连接直连隧道…"))
                    scope.launch {
                        startEngine(cfg)
                    }
                }
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        unregisterNetworkCallback()
        stopEngine()
        releaseLocks()
        scope.cancel()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun startEngine(configJson: String) {
        stopEngine()
        val handle = P2pNative.nativeCreate(configJson)
        if (handle == 0L) {
            _statusFlow.value = P2pStatus(state = "error", lastError = "配置无效或创建句柄失败")
            updateNotification("连接失败：配置无效")
            return
        }
        activeHandle = handle
        val code = P2pNative.nativeStart(handle)
        if (code == P2pNative.ERR_OK) {
            refreshStatus()
            updateNotification("已连接直连隧道 (No-VPN)")
        } else {
            refreshStatus()
            updateNotification("连接失败 (code=$code)")
        }
    }

    private fun stopEngine() {
        val h = activeHandle
        activeHandle = 0L
        if (h != 0L) {
            runCatching {
                P2pNative.nativeStop(h)
                P2pNative.nativeDestroy(h)
            }
        }
        _statusFlow.value = P2pStatus(state = "stopped")
    }

    private fun acquireLocks() {
        val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "p2premote:tunnel").apply {
            setReferenceCounted(false)
            acquire(10 * 60 * 60 * 1000L)
        }
        val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
        @Suppress("DEPRECATION")
        wifiLock = wm.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "p2premote:wifi").apply {
            setReferenceCounted(false)
            acquire()
        }
    }

    private fun releaseLocks() {
        runCatching { wakeLock?.takeIf { it.isHeld }?.release() }
        runCatching { wifiLock?.takeIf { it.isHeld }?.release() }
        wakeLock = null
        wifiLock = null
    }

    private fun registerNetworkCallback() {
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                val cfg = lastConfigJson ?: return
                if (activeHandle == 0L) {
                    scope.launch { startEngine(cfg) }
                } else {
                    refreshStatus()
                }
            }

            override fun onLost(network: Network) {
                refreshStatus()
            }
        }
        networkCallback = cb
        runCatching { cm.registerDefaultNetworkCallback(cb) }
    }

    private fun unregisterNetworkCallback() {
        val cb = networkCallback ?: return
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        runCatching { cm.unregisterNetworkCallback(cb) }
        networkCallback = null
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "P2P Remote Service",
                NotificationManager.IMPORTANCE_LOW
            )
            val nm = getSystemService(NotificationManager::class.java)
            nm?.createNotificationChannel(channel)
        }
    }

    private fun buildNotification(text: String): Notification {
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("P2P Remote")
            .setContentText(text)
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setOngoing(true)
            .build()
    }

    private fun updateNotification(text: String) {
        val nm = getSystemService(NotificationManager::class.java)
        nm?.notify(NOTIFICATION_ID, buildNotification(text))
    }

    companion object {
        const val ACTION_START = "com.p2premote.app.ACTION_START"
        const val ACTION_STOP = "com.p2premote.app.ACTION_STOP"
        const val EXTRA_CONFIG_JSON = "config_json"
        private const val CHANNEL_ID = "p2p_remote_channel"
        private const val NOTIFICATION_ID = 1001

        @Volatile
        var activeHandle: Long = 0L
            private set

        private val _statusFlow = MutableStateFlow(P2pStatus())
        val statusFlow: StateFlow<P2pStatus> = _statusFlow

        fun refreshStatus(): P2pStatus {
            val h = activeHandle
            if (h == 0L) {
                return _statusFlow.value
            }
            val parsed = runCatching {
                P2pJsonParser.parseStatus(P2pNative.nativeStatusJson(h))
            }.getOrElse {
                P2pStatus(state = "error", lastError = it.message)
            }
            _statusFlow.value = parsed
            return parsed
        }
    }
}
