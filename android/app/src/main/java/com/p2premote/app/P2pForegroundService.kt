package com.p2premote.app

import android.app.ActivityManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.concurrent.locks.ReentrantReadWriteLock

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
    private var reconnectDebounceJob: Job? = null

    @Volatile
    private var lastConfigJson: String? = null

    @Volatile
    private var lastTransportSignature: String? = null

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
        acquireLocks()
        registerNetworkCallback()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Android may restart START_STICKY services with a null intent; always call
        // startForeground() before stopSelf() to avoid ForegroundServiceDidNotStartInTimeException.
        if (intent == null) {
            val savedCfg = lastConfigJson
            if (!savedCfg.isNullOrBlank()) {
                startForeground(NOTIFICATION_ID, buildNotification("正在恢复直连隧道…"))
                scope.launch { startEngine(savedCfg) }
                return START_STICKY
            }
            startForeground(NOTIFICATION_ID, buildNotification("P2P Remote 服务已停止"))
            stopSelf(startId)
            return START_NOT_STICKY
        }

        when (intent.action) {
            ACTION_STOP -> {
                scope.launch {
                    stopEngine()
                    stopSelf(startId)
                }
                return START_NOT_STICKY
            }
            ACTION_START -> {
                val cfg = intent.getStringExtra(EXTRA_CONFIG_JSON)
                if (!cfg.isNullOrBlank()) {
                    val sig = buildConfigSignature(cfg)
                    lastConfigJson = cfg
                    if (sig == lastConfigSignature && isEngineActive()) {
                        startForeground(NOTIFICATION_ID, buildNotification("已连接直连隧道 (No-VPN)"))
                        scope.launch { refreshStatus() }
                        return START_STICKY
                    }
                    startForeground(NOTIFICATION_ID, buildNotification("正在连接直连隧道…"))
                    scope.launch {
                        startEngine(cfg)
                    }
                    return START_STICKY
                }
                startForeground(NOTIFICATION_ID, buildNotification("缺少连接配置"))
                stopSelf(startId)
                return START_NOT_STICKY
            }
            else -> {
                startForeground(NOTIFICATION_ID, buildNotification("P2P Remote 运行中"))
                return START_NOT_STICKY
            }
        }
    }

    override fun onDestroy() {
        reconnectDebounceJob?.cancel()
        reconnectDebounceJob = null
        unregisterNetworkCallback()
        scope.cancel()
        // Stop native handle off the Main thread so onDestroy never ANRs.
        // engineLock guarantees any subsequent startEngine waits for cleanup to finish.
        Thread({
            stopEngine()
            releaseLocks()
        }, "p2p-service-cleanup").start()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun startEngine(configJson: String) {
        synchronized(engineLock) {
            val sig = buildConfigSignature(configJson)
            if (sig == lastConfigSignature && isEngineActive()) {
                refreshStatus()
                updateNotification("已连接直连隧道 (No-VPN)")
                return
            }
            stopEngineLocked()
            val handle = P2pNative.nativeCreate(configJson)
            if (handle == 0L) {
                _statusFlow.value = P2pStatus(state = "error", lastError = "配置无效或创建句柄失败")
                updateNotification("连接失败：配置无效")
                return
            }
            val code = P2pNative.nativeStart(handle)
            if (code != P2pNative.ERR_OK) {
                runCatching { P2pNative.nativeStop(handle) }
                runCatching { P2pNative.nativeDestroy(handle) }
                _statusFlow.value = P2pStatus(state = "error", lastError = "启动失败 (code=$code)")
                updateNotification("连接失败 (code=$code)")
                return
            }
            handleLock.writeLock().lock()
            try {
                activeHandle = handle
                lastConfigSignature = sig
            } finally {
                handleLock.writeLock().unlock()
            }
            refreshStatus()
            updateNotification("已连接直连隧道 (No-VPN)")
        }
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
        val initialCaps = runCatching { cm.getNetworkCapabilities(cm.activeNetwork) }.getOrNull()
        updateThirdPartyVpnState(initialCaps)
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                val cfg = lastConfigJson ?: return
                val caps = runCatching { cm.getNetworkCapabilities(network) }.getOrNull()
                updateThirdPartyVpnState(caps)
                val sig = buildTransportSignature(cm, network)
                val prev = lastTransportSignature
                lastTransportSignature = sig
                if (!isEngineActive()) {
                    scope.launch {
                        startEngine(cfg)
                    }
                } else if (prev != null && prev != sig) {
                    scheduleDebouncedReconnect()
                }
            }

            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
                updateThirdPartyVpnState(caps)
                val sig = "${network.networkHandle}:${transportLabel(caps)}"
                val prev = lastTransportSignature
                if (prev == null) {
                    lastTransportSignature = sig
                    return
                }
                if (prev == sig) {
                    // Ignore noisy signal-strength / bandwidth capability updates.
                    return
                }
                lastTransportSignature = sig
                scheduleDebouncedReconnect()
            }

            override fun onLost(network: Network) {
                val activeCaps = runCatching { cm.getNetworkCapabilities(cm.activeNetwork) }.getOrNull()
                updateThirdPartyVpnState(activeCaps)
                scope.launch {
                    refreshStatus()
                }
            }
        }
        networkCallback = cb
        runCatching { cm.registerDefaultNetworkCallback(cb) }
    }

    private fun scheduleDebouncedReconnect() {
        reconnectDebounceJob?.cancel()
        reconnectDebounceJob = scope.launch {
            delay(RECONNECT_DEBOUNCE_MS)
            if (!isEngineActive()) {
                val cfg = lastConfigJson ?: return@launch
                startEngine(cfg)
            } else {
                withActiveHandle { h -> P2pNative.nativeReconnect(h) }
                refreshStatus()
            }
        }
    }

    private fun updateThirdPartyVpnState(caps: NetworkCapabilities?) {
        val hasVpn = caps?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true
        _isThirdPartyVpnActive.value = hasVpn && !isOwnVpnServiceActive()
    }

    private fun isOwnVpnServiceActive(): Boolean {
        val st = _statusFlow.value
        if (st.tunAttached || st.enableTun) return true
        val am = getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager ?: return false
        @Suppress("DEPRECATION")
        return runCatching {
            am.getRunningServices(50).any { it.service.className == P2pVpnService::class.java.name }
        }.getOrDefault(false)
    }

    private fun buildTransportSignature(cm: ConnectivityManager, network: Network): String {
        val caps = cm.getNetworkCapabilities(network) ?: return network.networkHandle.toString()
        return "${network.networkHandle}:${transportLabel(caps)}"
    }

    private fun transportLabel(caps: NetworkCapabilities): String {
        return when {
            caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) -> "vpn"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cell"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "eth"
            else -> "other"
        }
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
        private const val RECONNECT_DEBOUNCE_MS = 1500L

        private val engineLock = Any()
        private val handleLock = ReentrantReadWriteLock()

        @Volatile
        var activeHandle: Long = 0L
            private set

        @Volatile
        private var lastConfigSignature: String? = null

        private val _statusFlow = MutableStateFlow(P2pStatus())
        val statusFlow: StateFlow<P2pStatus> = _statusFlow

        private val _isThirdPartyVpnActive = MutableStateFlow(false)
        val isThirdPartyVpnActive: StateFlow<Boolean> = _isThirdPartyVpnActive

        internal fun buildConfigSignature(configJson: String): String {
            return runCatching {
                val obj = JSONObject(configJson)
                val signalingUrl = obj.optString("signaling_url").trim()
                    .ifBlank { obj.optString("controller_url").trim() }
                val masterToken = obj.optString("master_token").trim()
                val deviceId = obj.optString("device_id").trim()
                val disableIpv6 = obj.optBoolean("disable_ipv6", false)
                val fsEnabled = obj.optBoolean("fs_enabled", true)
                val rootsArr = obj.optJSONArray("fs_allowed_roots")
                val fsAllowedRoots = buildList {
                    if (rootsArr != null) {
                        for (i in 0 until rootsArr.length()) {
                            val r = rootsArr.optString(i).trim()
                            if (r.isNotEmpty()) add(r)
                        }
                    }
                }.sorted().joinToString(",")
                val enableFec = if (obj.has("enable_fec")) {
                    obj.optBoolean("enable_fec", false)
                } else {
                    obj.optInt("udp_fec_k", 0) > 0
                }
                val peerAddr = obj.optString("peer_addr").trim()
                listOf(
                    "sig=$signalingUrl",
                    "tok=$masterToken",
                    "dev=$deviceId",
                    "no6=$disableIpv6",
                    "fs=$fsEnabled",
                    "roots=$fsAllowedRoots",
                    "fec=$enableFec",
                    "peer=$peerAddr"
                ).joinToString("|")
            }.getOrElse {
                configJson.trim()
            }
        }

        fun isEngineActive(): Boolean {
            handleLock.readLock().lock()
            return try {
                activeHandle != 0L
            } finally {
                handleLock.readLock().unlock()
            }
        }

        /**
         * Safely executes [block] with the active native handle under the read lock,
         * preventing UAF/double-free races with start/stop/destroy.
         * Always call from `Dispatchers.IO`, never from the Android Main thread.
         */
        fun <T> withActiveHandle(block: (Long) -> T): T? {
            handleLock.readLock().lock()
            return try {
                val h = activeHandle
                if (h == 0L) null else block(h)
            } finally {
                handleLock.readLock().unlock()
            }
        }

        private fun stopEngine() {
            synchronized(engineLock) {
                stopEngineLocked()
            }
        }

        private fun stopEngineLocked() {
            handleLock.writeLock().lock()
            try {
                val h = activeHandle
                activeHandle = 0L
                lastConfigSignature = null
                if (h != 0L) {
                    runCatching { P2pNative.nativeStop(h) }
                    runCatching { P2pNative.nativeDestroy(h) }
                }
            } finally {
                handleLock.writeLock().unlock()
            }
            _statusFlow.value = P2pStatus(state = "stopped")
        }

        /**
         * Refreshes the status snapshot via JNI. Must be called from a background thread (`Dispatchers.IO`).
         */
        fun refreshStatus(): P2pStatus {
            val raw = withActiveHandle { h ->
                runCatching { P2pNative.nativeStatusJson(h) }
            } ?: return _statusFlow.value

            val parsed = raw.mapCatching { json ->
                P2pJsonParser.parseStatus(json)
            }.getOrElse {
                P2pStatus(state = "error", lastError = it.message)
            }
            _statusFlow.value = parsed
            return parsed
        }
    }
}
