package com.p2premote.app

import android.app.ActivityManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.locks.ReentrantReadWriteLock

/**
 * Default No-VPN background engine service.
 *
 * Uses a `specialUse` Foreground Service + renewable WakeLock + low-latency WiFiLock
 * + persisted `START_STICKY` state + anti-flap watchdog + NetworkCallback + interactive
 * notification so switching to Moonlight or other apps never drops the P2P tunnel.
 */
class P2pForegroundService : Service() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val lockGuard = Any()
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var lastWakeLockRenewMs: Long = 0L
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var systemStateReceiver: BroadcastReceiver? = null
    private var reconnectDebounceJob: Job? = null
    private var softProbeJob: Job? = null
    private var watchdogJob: Job? = null
    private var transferObserverJob: Job? = null
    private var hadActiveTransfers: Boolean = false
    private var instanceGen: Long = 0L

    @Volatile
    private var activeTransferCount: Int = 0

    @Volatile
    private var lastTrafficBytes: Long = 0L

    @Volatile
    private var lastTrafficActiveMs: Long = 0L

    @Volatile
    private var lastConfigJson: String? = null

    @Volatile
    private var lastTransportSignature: String? = null

    @Volatile
    private var lastPhysicalNetworkHandle: Long? = null

    @Volatile
    private var lastLinkAddressSignature: String? = null

    @Volatile
    private var lastNetworkIsVpnOnly: Boolean = false

    @Volatile
    private var lastNotificationKey: String? = null

    @Volatile
    private var lastAutoReconnectMs: Long = 0L

    override fun onCreate() {
        super.onCreate()
        instanceGen = serviceGeneration.incrementAndGet()
        createNotificationChannel(this)
        registerNetworkCallback()
        registerSystemStateReceiver()
        observeTransfers()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Android may restart START_STICKY services with a null intent; always call
        // startForeground() before stopSelf() to avoid ForegroundServiceDidNotStartInTimeException.
        if (intent == null) {
            val persistedStopped = isPersistedExplicitlyStopped(this)
            val savedCfg = lastConfigJson?.takeIf { it.isNotBlank() } ?: loadPersistedConfig(this)
            if (KeepaliveAdvisor.shouldRestorePersistedEngine(persistedStopped, savedCfg)) {
                val cfg = savedCfg!!
                startStopGeneration.incrementAndGet()
                lastConfigJson = cfg
                explicitlyStopped = false
                updateLocksForPowerState(isConnectingOrPunching = true)
                startForegroundCompat(
                    KeepaliveNotificationContent("P2P Remote · 零中继保活", "正在后台恢复直连隧道…")
                )
                ensureWatchdogRunning()
                scope.launch { startEngine(cfg) }
                return START_STICKY
            }
            startForegroundCompat(
                KeepaliveNotificationContent("P2P Remote · 零中继保活", "直连隧道已停止")
            )
            ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
            stopSelf(startId)
            return START_NOT_STICKY
        }

        when (intent.action) {
            ACTION_STOP -> {
                startForegroundCompat(
                    KeepaliveNotificationContent("P2P Remote · 零中继保活", "直连隧道已停止")
                )
                val stopGen = startStopGeneration.incrementAndGet()
                explicitlyStopped = true
                clearPersistedState(this)
                lastConfigJson = null
                reconnectDebounceJob?.cancel()
                reconnectDebounceJob = null
                softProbeJob?.cancel()
                softProbeJob = null
                watchdogJob?.cancel()
                watchdogJob = null
                ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
                Thread({
                    synchronized(engineLock) {
                        if (startStopGeneration.get() == stopGen && explicitlyStopped) {
                            stopEngineLocked()
                        }
                    }
                    if (startStopGeneration.get() == stopGen && explicitlyStopped) {
                        releaseLocks()
                        stopSelf(startId)
                    }
                }, "p2p-service-stop").start()
                return START_NOT_STICKY
            }
            ACTION_RECONNECT -> {
                val savedCfg = lastConfigJson?.takeIf { it.isNotBlank() } ?: loadPersistedConfig(this)
                if (!KeepaliveAdvisor.shouldRestorePersistedEngine(explicitlyStopped, savedCfg)) {
                    startForegroundCompat(
                        KeepaliveNotificationContent("P2P Remote · 零中继保活", "直连隧道未启动")
                    )
                    ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
                    stopSelf(startId)
                    return START_NOT_STICKY
                }
                startStopGeneration.incrementAndGet()
                updateLocksForPowerState(isConnectingOrPunching = true)
                startForegroundCompat(
                    KeepaliveAdvisor.formatNotificationText(
                        status = _statusFlow.value,
                        engineActive = isEngineActive(),
                        isReconnecting = true
                    )
                )
                ensureWatchdogRunning()
                scope.launch {
                    val cfg = savedCfg!!
                    lastConfigJson = cfg
                    if (!isEngineActive()) {
                        startEngine(cfg)
                    } else {
                        lastAutoReconnectMs = SystemClock.elapsedRealtime()
                        withActiveHandle { h -> P2pNative.nativeReconnect(h) }
                        delay(600L)
                        val latest = refreshStatus()
                        updateNotificationIfChanged(
                            KeepaliveAdvisor.formatNotificationText(latest, isEngineActive())
                        )
                    }
                }
                return START_STICKY
            }
            ACTION_START -> {
                val cfg = intent.getStringExtra(EXTRA_CONFIG_JSON)
                    ?.takeIf { it.isNotBlank() }
                    ?: lastConfigJson?.takeIf { it.isNotBlank() }
                    ?: loadPersistedConfig(this)
                if (!cfg.isNullOrBlank()) {
                    val sig = buildConfigSignature(cfg)
                    val startGen = startStopGeneration.incrementAndGet()
                    explicitlyStopped = false
                    lastConfigJson = cfg
                    persistActiveConfig(this, cfg)
                    updateLocksForPowerState(isConnectingOrPunching = true)
                    if (sig == lastConfigSignature && isEngineActive()) {
                        val content = KeepaliveAdvisor.formatNotificationText(_statusFlow.value, true)
                        startForegroundCompat(content)
                        ensureWatchdogRunning()
                        scope.launch {
                            if (startStopGeneration.get() != startGen || explicitlyStopped) return@launch
                            val latest = refreshStatus()
                            updateNotificationIfChanged(
                                KeepaliveAdvisor.formatNotificationText(latest, isEngineActive())
                            )
                        }
                        return START_STICKY
                    }
                    startForegroundCompat(
                        KeepaliveNotificationContent("P2P Remote · 零中继保活", "正在建立零中继直连隧道…")
                    )
                    _statusFlow.value = P2pStatus(state = "connecting")
                    ensureWatchdogRunning()
                    scope.launch {
                        if (startStopGeneration.get() == startGen && !explicitlyStopped) {
                            startEngine(cfg)
                        }
                    }
                    return START_STICKY
                }
                startForegroundCompat(
                    KeepaliveNotificationContent("P2P Remote · 零中继保活", "缺少连接配置")
                )
                ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
                stopSelf(startId)
                return START_NOT_STICKY
            }
            else -> {
                val savedCfg = lastConfigJson?.takeIf { it.isNotBlank() } ?: loadPersistedConfig(this)
                if (KeepaliveAdvisor.shouldRestorePersistedEngine(explicitlyStopped, savedCfg)) {
                    updateLocksForPowerState()
                    startForegroundCompat(
                        KeepaliveAdvisor.formatNotificationText(_statusFlow.value, isEngineActive())
                    )
                    ensureWatchdogRunning()
                    return START_STICKY
                }
                startForegroundCompat(
                    KeepaliveNotificationContent("P2P Remote · 零中继保活", "运行中")
                )
                return START_NOT_STICKY
            }
        }
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        // Keep the tunnel alive when the user swipes the task away from Recents.
        val savedCfg = lastConfigJson?.takeIf { it.isNotBlank() } ?: loadPersistedConfig(this)
        if (KeepaliveAdvisor.shouldRestorePersistedEngine(explicitlyStopped, savedCfg)) {
            updateLocksForPowerState()
            ensureWatchdogRunning()
            if (!isEngineActive()) {
                val cfg = savedCfg!!
                scope.launch { startEngine(cfg) }
            } else {
                updateNotificationIfChanged(
                    KeepaliveAdvisor.formatNotificationText(_statusFlow.value, true)
                )
            }
        }
        super.onTaskRemoved(rootIntent)
    }

    override fun onTimeout(startId: Int) {
        // API 34+ (Android 14/15) callback for foreground service timeouts; log and stop cleanly
        // to avoid RemoteServiceException process crashes.
        Log.w(TAG, "Foreground service timeout reached (startId=$startId); stopping gracefully")
        val savedCfg = lastConfigJson?.takeIf { it.isNotBlank() } ?: loadPersistedConfig(this)
        if (KeepaliveAdvisor.shouldRestorePersistedEngine(explicitlyStopped, savedCfg)) {
            updateNotificationIfChanged(
                KeepaliveNotificationContent("P2P Remote · 零中继保活", "系统限制前台时长，服务已优雅暂停")
            )
        }
        releaseLocks()
        runCatching { ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE) }
        stopSelf(startId)
        super.onTimeout(startId)
    }

    override fun onDestroy() {
        reconnectDebounceJob?.cancel()
        reconnectDebounceJob = null
        softProbeJob?.cancel()
        softProbeJob = null
        watchdogJob?.cancel()
        watchdogJob = null
        transferObserverJob?.cancel()
        transferObserverJob = null
        unregisterSystemStateReceiver()
        unregisterNetworkCallback()
        scope.cancel()
        val capturedGen = instanceGen
        val shouldStopEngine = explicitlyStopped
        // Stop native handle off the Main thread so onDestroy never ANRs.
        // Only tear down the shared native handle if explicitly stopped OR no newer
        // service instance has replaced this one, preventing fast-restart kill races.
        Thread({
            if ((shouldStopEngine && explicitlyStopped) || serviceGeneration.get() == capturedGen) {
                stopEngine()
            }
            releaseLocks()
        }, "p2p-service-cleanup").start()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun startForegroundCompat(content: KeepaliveNotificationContent) {
        val notification = buildNotification(content)
        lastNotificationKey = "${content.title}|${content.text}"
        val fgsType = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        } else {
            0
        }
        runCatching {
            ServiceCompat.startForeground(this, NOTIFICATION_ID, notification, fgsType)
        }.onFailure {
            runCatching { startForeground(NOTIFICATION_ID, notification) }
        }
    }

    private fun ensureWatchdogRunning() {
        if (watchdogJob?.isActive == true) return
        watchdogJob = scope.launch {
            while (isActive) {
                val active = isEngineActive()
                val nowMs = SystemClock.elapsedRealtime()

                if (explicitlyStopped) {
                    break
                }

                // 1. Recover engine automatically if it vanished without explicit stop.
                if (!active) {
                    val savedCfg = lastConfigJson?.takeIf { it.isNotBlank() }
                        ?: loadPersistedConfig(this@P2pForegroundService)
                    if (KeepaliveAdvisor.shouldRestorePersistedEngine(explicitlyStopped, savedCfg)) {
                        lastConfigJson = savedCfg
                        updateLocksForPowerState(isConnectingOrPunching = true)
                        startEngine(savedCfg!!)
                    }
                    val sleepMs = KeepaliveAdvisor.computeWatchdogIntervalMs(
                        isScreenInteractive = isScreenInteractive(),
                        activeTransferCount = activeTransferCount,
                        isConnectingOrPunching = false
                    )
                    delay(sleepMs)
                    continue
                }

                // 2. Refresh live status in the service so background (e.g. Moonlight) stays monitored.
                val latest = refreshStatus()
                observeTunnelTraffic(latest, nowMs)

                val isConnectingOrPunching = latest.state.equals("connecting", ignoreCase = true) ||
                    latest.links.any { it.isPunching }

                // 3. Dynamically gate WakeLock & low-latency WiFiLock based on screen/transfer/VPN/traffic.
                updateLocksForPowerState(
                    status = latest,
                    isConnectingOrPunching = isConnectingOrPunching,
                    nowMs = nowMs
                )

                // 4. Smart anti-flap auto-heal: NEVER disturb an already-connected peer tunnel
                // and NEVER loop-reconnect when 0 target peers are online.
                val willReconnect = KeepaliveAdvisor.shouldAutoReconnect(
                    status = latest,
                    engineActive = true,
                    explicitlyStopped = explicitlyStopped,
                    lastReconnectMs = lastAutoReconnectMs,
                    nowMs = nowMs
                )
                if (willReconnect) {
                    lastAutoReconnectMs = nowMs
                    updateNotificationIfChanged(
                        KeepaliveAdvisor.formatNotificationText(latest, true, isReconnecting = true)
                    )
                    withActiveHandle { h -> runCatching { P2pNative.nativeReconnect(h) } }
                } else {
                    updateNotificationIfChanged(
                        KeepaliveAdvisor.formatNotificationText(latest, true, isReconnecting = false)
                    )
                }

                val nextDelayMs = KeepaliveAdvisor.computeWatchdogIntervalMs(
                    isScreenInteractive = isScreenInteractive(),
                    activeTransferCount = activeTransferCount,
                    isConnectingOrPunching = isConnectingOrPunching || willReconnect
                )
                delay(nextDelayMs)
            }
        }
    }

    private fun startEngine(configJson: String) {
        synchronized(engineLock) {
            if (explicitlyStopped) return
            val sig = buildConfigSignature(configJson)
            if (sig == lastConfigSignature && isEngineActive()) {
                val latest = refreshStatus()
                updateNotificationIfChanged(
                    KeepaliveAdvisor.formatNotificationText(latest, true)
                )
                return
            }
            stopEngineLocked()
            _statusFlow.value = P2pStatus(state = "connecting")
            val handle = P2pNative.nativeCreate(configJson)
            if (handle == 0L) {
                val errStatus = P2pStatus(state = "error", lastError = "配置无效或创建句柄失败")
                _statusFlow.value = errStatus
                updateNotificationIfChanged(
                    KeepaliveAdvisor.formatNotificationText(errStatus, true)
                )
                return
            }
            val code = P2pNative.nativeStart(handle)
            if (code != P2pNative.ERR_OK) {
                runCatching { P2pNative.nativeStop(handle) }
                runCatching { P2pNative.nativeDestroy(handle) }
                val errStatus = P2pStatus(state = "error", lastError = "启动失败 (code=$code)")
                _statusFlow.value = errStatus
                updateNotificationIfChanged(
                    KeepaliveAdvisor.formatNotificationText(errStatus, true)
                )
                return
            }
            handleLock.writeLock().lock()
            try {
                activeHandle = handle
                lastConfigSignature = sig
            } finally {
                handleLock.writeLock().unlock()
            }
            P2pVpnService.reattachActiveTunIfAny(handle)
            lastAutoReconnectMs = SystemClock.elapsedRealtime()
            val latest = refreshStatus()
            updateNotificationIfChanged(
                KeepaliveAdvisor.formatNotificationText(latest, true)
            )
        }
    }

    private fun isScreenInteractive(): Boolean {
        val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return true
        return runCatching { pm.isInteractive }.getOrDefault(true)
    }

    private fun observeTunnelTraffic(status: P2pStatus, nowMs: Long) {
        val stats = status.stats ?: return
        val total = (stats.txBytes + stats.rxBytes).coerceAtLeast(0L)
        if (total > lastTrafficBytes && lastTrafficBytes > 0L) {
            lastTrafficActiveMs = nowMs
        }
        lastTrafficBytes = total
    }

    private fun updateLocksForPowerState(
        status: P2pStatus = _statusFlow.value,
        isConnectingOrPunching: Boolean = false,
        nowMs: Long = SystemClock.elapsedRealtime()
    ) {
        if (explicitlyStopped) {
            releaseLocks()
            return
        }
        val hasActiveVpn = P2pVpnService.isVpnRunning.value || status.tunActive
        val hasActiveTraffic = lastTrafficActiveMs > 0L &&
            (nowMs - lastTrafficActiveMs) < TRAFFIC_ACTIVE_WINDOW_MS
        val shouldHold = KeepaliveAdvisor.shouldHoldHighPerfLocks(
            isScreenInteractive = isScreenInteractive(),
            activeTransferCount = activeTransferCount,
            hasActiveVpn = hasActiveVpn,
            hasActiveTunnelTraffic = hasActiveTraffic,
            isConnectingOrPunching = isConnectingOrPunching
        )
        if (shouldHold) {
            val needRenew = wakeLock?.isHeld != true ||
                wifiLock?.isHeld != true ||
                (nowMs - lastWakeLockRenewMs) >= WAKE_LOCK_RENEW_INTERVAL_MS
            if (needRenew) {
                ensureLocksHeld()
            }
        } else {
            releaseLocks()
        }
    }

    private fun ensureLocksHeld() {
        synchronized(lockGuard) {
            val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager
            if (pm != null) {
                val wl = wakeLock ?: pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "p2premote:tunnel").apply {
                    setReferenceCounted(false)
                }.also { wakeLock = it }
                runCatching {
                    // Re-acquiring a non-reference-counted WakeLock cleanly resets its timeout.
                    wl.acquire(WAKE_LOCK_TIMEOUT_MS)
                    lastWakeLockRenewMs = SystemClock.elapsedRealtime()
                }
                _isWakeLockHeldFlow.value = wl.isHeld
            }

            val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
            if (wm != null) {
                val useLowLatency = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                val wifiMode = if (useLowLatency) {
                    WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                } else {
                    @Suppress("DEPRECATION")
                    WifiManager.WIFI_MODE_FULL_HIGH_PERF
                }
                val wfl = wifiLock ?: runCatching {
                    wm.createWifiLock(wifiMode, "p2premote:wifi").apply {
                        setReferenceCounted(false)
                    }
                }.getOrNull().also { wifiLock = it }
                if (wfl != null) {
                    runCatching {
                        if (!wfl.isHeld) wfl.acquire()
                    }
                    _isWifiLockHeldFlow.value = wfl.isHeld
                    _isWifiLockLowLatencyFlow.value = useLowLatency && wfl.isHeld
                }
            }
        }
    }

    private fun releaseLocks() {
        synchronized(lockGuard) {
            runCatching { wakeLock?.takeIf { it.isHeld }?.release() }
            runCatching { wifiLock?.takeIf { it.isHeld }?.release() }
            wakeLock = null
            wifiLock = null
            _isWakeLockHeldFlow.value = false
            _isWifiLockHeldFlow.value = false
            _isWifiLockLowLatencyFlow.value = false
        }
    }

    private fun registerSystemStateReceiver() {
        val filter = IntentFilter().apply {
            addAction(PowerManager.ACTION_DEVICE_IDLE_MODE_CHANGED)
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_SCREEN_OFF)
        }
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                if (explicitlyStopped) return
                val action = intent?.action ?: return
                if (action == Intent.ACTION_SCREEN_OFF) {
                    updateLocksForPowerState()
                    return
                }
                if (action != PowerManager.ACTION_DEVICE_IDLE_MODE_CHANGED && action != Intent.ACTION_SCREEN_ON) {
                    return
                }
                scope.launch {
                    updateLocksForPowerState()
                    val savedCfg = lastConfigJson?.takeIf { it.isNotBlank() }
                        ?: loadPersistedConfig(this@P2pForegroundService)
                    if (!isEngineActive()) {
                        if (KeepaliveAdvisor.shouldRestorePersistedEngine(explicitlyStopped, savedCfg)) {
                            startEngine(savedCfg!!)
                        }
                        return@launch
                    }
                    val latest = refreshStatus()
                    val nowMs = SystemClock.elapsedRealtime()
                    if (KeepaliveAdvisor.shouldAutoReconnect(
                            status = latest,
                            engineActive = true,
                            explicitlyStopped = explicitlyStopped,
                            lastReconnectMs = lastAutoReconnectMs,
                            nowMs = nowMs
                        )
                    ) {
                        lastAutoReconnectMs = nowMs
                        withActiveHandle { h -> runCatching { P2pNative.nativeReconnect(h) } }
                        updateNotificationIfChanged(
                            KeepaliveAdvisor.formatNotificationText(latest, true, isReconnecting = true)
                        )
                    }
                }
            }
        }
        systemStateReceiver = receiver
        runCatching {
            ContextCompat.registerReceiver(this, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
        }
    }

    private fun unregisterSystemStateReceiver() {
        val receiver = systemStateReceiver ?: return
        systemStateReceiver = null
        runCatching { unregisterReceiver(receiver) }
    }

    private fun registerNetworkCallback() {
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return
        val initialNet = runCatching { cm.activeNetwork }.getOrNull()
        val initialCaps = initialNet?.let { runCatching { cm.getNetworkCapabilities(it) }.getOrNull() }
        updateThirdPartyVpnState(initialCaps)
        if (initialNet != null && initialCaps != null) {
            val (label, vpnOnly) = underlyingTransportInfo(initialCaps)
            if (label != "unknown") {
                lastTransportSignature = "${initialNet.networkHandle}:$label"
                lastNetworkIsVpnOnly = vpnOnly
                if (!vpnOnly) {
                    lastPhysicalNetworkHandle = initialNet.networkHandle
                }
            }
        }
        val initialLinkProperties = initialNet?.let {
            runCatching { cm.getLinkProperties(it) }.getOrNull()
        }
        lastLinkAddressSignature = KeepaliveAdvisor.linkAddressSignature(
            linkAddressesOf(initialLinkProperties)
        )

        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                val cfg = lastConfigJson ?: loadPersistedConfig(this@P2pForegroundService) ?: return
                val caps = runCatching { cm.getNetworkCapabilities(network) }.getOrNull() ?: return
                updateThirdPartyVpnState(caps)
                val (label, vpnOnly) = underlyingTransportInfo(caps)
                if (label == "unknown") return
                val nextSig = "${network.networkHandle}:$label"
                val prevSig = lastTransportSignature
                val prevVpnOnly = lastNetworkIsVpnOnly
                val changed = KeepaliveAdvisor.isMeaningfulNetworkChange(prevSig, nextSig, prevVpnOnly, vpnOnly)
                if (!vpnOnly || prevSig == null) {
                    lastTransportSignature = nextSig
                    lastNetworkIsVpnOnly = vpnOnly
                    if (!vpnOnly) {
                        lastPhysicalNetworkHandle = network.networkHandle
                    }
                    lastLinkAddressSignature = KeepaliveAdvisor.linkAddressSignature(
                        linkAddressesOf(runCatching { cm.getLinkProperties(network) }.getOrNull())
                    )
                }
                if (!isEngineActive() && !explicitlyStopped) {
                    scope.launch { startEngine(cfg) }
                } else if (changed && !explicitlyStopped) {
                    scheduleDebouncedReconnect(reasonNetworkSwitch = true)
                }
            }

            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
                updateThirdPartyVpnState(caps)
                val (label, vpnOnly) = underlyingTransportInfo(caps)
                if (label == "unknown") return
                val nextSig = "${network.networkHandle}:$label"
                val prevSig = lastTransportSignature
                val prevVpnOnly = lastNetworkIsVpnOnly
                if (prevSig == null) {
                    lastTransportSignature = nextSig
                    lastNetworkIsVpnOnly = vpnOnly
                    if (!vpnOnly) {
                        lastPhysicalNetworkHandle = network.networkHandle
                    }
                    lastLinkAddressSignature = KeepaliveAdvisor.linkAddressSignature(
                        linkAddressesOf(runCatching { cm.getLinkProperties(network) }.getOrNull())
                    )
                    return
                }
                if (!KeepaliveAdvisor.isMeaningfulNetworkChange(prevSig, nextSig, prevVpnOnly, vpnOnly)) {
                    // Ignore noisy signal-strength / bandwidth / VPN-only updates when switching apps.
                    return
                }
                lastTransportSignature = nextSig
                lastNetworkIsVpnOnly = vpnOnly
                if (!vpnOnly) {
                    lastPhysicalNetworkHandle = network.networkHandle
                }
                lastLinkAddressSignature = KeepaliveAdvisor.linkAddressSignature(
                    linkAddressesOf(runCatching { cm.getLinkProperties(network) }.getOrNull())
                )
                if (!explicitlyStopped) {
                    scheduleDebouncedReconnect(reasonNetworkSwitch = true)
                }
            }

            override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
                val caps = runCatching { cm.getNetworkCapabilities(network) }.getOrNull()
                updateThirdPartyVpnState(caps)
                if (caps != null) {
                    val (label, vpnOnly) = underlyingTransportInfo(caps)
                    if (vpnOnly && label == "vpn") {
                        // Pure VPN overlay address churn must not tear down a healthy tunnel.
                        return
                    }
                }
                val nextAddrSig = KeepaliveAdvisor.linkAddressSignature(linkAddressesOf(linkProperties))
                val prevAddrSig = lastLinkAddressSignature
                lastLinkAddressSignature = nextAddrSig
                if (!KeepaliveAdvisor.isMeaningfulAddressChange(prevAddrSig, nextAddrSig)) {
                    return
                }
                if (!explicitlyStopped) {
                    val samePhysicalNetwork =
                        lastPhysicalNetworkHandle != null &&
                            lastPhysicalNetworkHandle == network.networkHandle
                    val hasActiveNonLanPeer = _statusFlow.value.links.any {
                        it.isConnected && !it.pathKind.equals("direct_lan", ignoreCase = true)
                    }
                    if (KeepaliveAdvisor.shouldSoftProbeOnAddressChange(
                            samePhysicalNetwork = samePhysicalNetwork,
                            hasActiveNonLanPeer = hasActiveNonLanPeer
                        )
                    ) {
                        scheduleSoftPathProbe()
                    } else {
                        scheduleDebouncedReconnect(reasonNetworkSwitch = true)
                    }
                }
            }

            override fun onLost(network: Network) {
                val activeCaps = runCatching { cm.getNetworkCapabilities(cm.activeNetwork) }.getOrNull()
                updateThirdPartyVpnState(activeCaps)
                scope.launch {
                    val latest = refreshStatus()
                    updateNotificationIfChanged(
                        KeepaliveAdvisor.formatNotificationText(latest, isEngineActive())
                    )
                }
            }
        }
        networkCallback = cb
        runCatching { cm.registerDefaultNetworkCallback(cb) }
    }

    private fun scheduleSoftPathProbe() {
        softProbeJob?.cancel()
        softProbeJob = scope.launch {
            delay(SOFT_PROBE_DEBOUNCE_MS)
            if (explicitlyStopped) return@launch
            if (!isEngineActive()) {
                val cfg = lastConfigJson ?: loadPersistedConfig(this@P2pForegroundService) ?: return@launch
                startEngine(cfg)
                return@launch
            }
            withActiveHandle { h -> runCatching { P2pNative.nativeProbePaths(h) } }
            delay(SOFT_PROBE_VERIFY_DELAY_MS)
            if (explicitlyStopped || !isEngineActive()) return@launch
            val after = refreshStatus()
            val hasConnectedPeer = after.links.any { it.isConnected } || after.connectedPeers.isNotEmpty()
            if (!hasConnectedPeer) {
                val nowMs = SystemClock.elapsedRealtime()
                if (nowMs - lastAutoReconnectMs >= NETWORK_RECONNECT_MIN_INTERVAL_MS) {
                    lastAutoReconnectMs = nowMs
                    withActiveHandle { h -> runCatching { P2pNative.nativeNetworkChanged(h) } }
                    val escalated = refreshStatus()
                    updateNotificationIfChanged(
                        KeepaliveAdvisor.formatNotificationText(escalated, true)
                    )
                    return@launch
                }
            }
            updateNotificationIfChanged(
                KeepaliveAdvisor.formatNotificationText(after, true)
            )
        }
    }

    private fun scheduleDebouncedReconnect(reasonNetworkSwitch: Boolean) {
        softProbeJob?.cancel()
        softProbeJob = null
        reconnectDebounceJob?.cancel()
        reconnectDebounceJob = scope.launch {
            delay(RECONNECT_DEBOUNCE_MS)
            if (explicitlyStopped) return@launch
            if (!isEngineActive()) {
                val cfg = lastConfigJson ?: loadPersistedConfig(this@P2pForegroundService) ?: return@launch
                startEngine(cfg)
                return@launch
            }
            val latest = refreshStatus()
            val nowMs = SystemClock.elapsedRealtime()
            val shouldRun = if (reasonNetworkSwitch) {
                nowMs - lastAutoReconnectMs >= NETWORK_RECONNECT_MIN_INTERVAL_MS
            } else {
                KeepaliveAdvisor.shouldAutoReconnect(
                    status = latest,
                    engineActive = true,
                    explicitlyStopped = explicitlyStopped,
                    lastReconnectMs = lastAutoReconnectMs,
                    nowMs = nowMs
                )
            }
            if (shouldRun) {
                lastAutoReconnectMs = nowMs
                if (reasonNetworkSwitch) {
                    withActiveHandle { h -> runCatching { P2pNative.nativeNetworkChanged(h) } }
                } else {
                    withActiveHandle { h -> runCatching { P2pNative.nativeReconnect(h) } }
                }
                val after = refreshStatus()
                updateNotificationIfChanged(
                    KeepaliveAdvisor.formatNotificationText(after, true)
                )
            }
        }
    }

    private fun linkAddressesOf(linkProperties: LinkProperties?): List<String> {
        if (linkProperties == null) return emptyList()
        return runCatching {
            linkProperties.linkAddresses.mapNotNull { linkAddress -> linkAddress.address?.hostAddress }
        }.getOrDefault(emptyList())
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

    private fun underlyingTransportInfo(caps: NetworkCapabilities): Pair<String, Boolean> {
        val hasWifi = caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
        val hasCell = caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
        val hasEth = caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
        val hasVpn = caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
        return when {
            hasWifi -> "wifi" to false
            hasEth -> "eth" to false
            hasCell -> "cell" to false
            hasVpn -> "vpn" to true
            else -> "unknown" to false
        }
    }

    private fun unregisterNetworkCallback() {
        val cb = networkCallback ?: return
        networkCallback = null
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return
        runCatching { cm.unregisterNetworkCallback(cb) }
    }

    private fun buildNotification(content: KeepaliveNotificationContent): Notification {
        val openAppIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openAppPending = PendingIntent.getActivity(
            this,
            0,
            openAppIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val reconnectIntent = Intent(this, P2pForegroundService::class.java).apply {
            action = ACTION_RECONNECT
        }
        val reconnectPending = PendingIntent.getService(
            this,
            1,
            reconnectIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val stopIntent = Intent(this, P2pForegroundService::class.java).apply {
            action = ACTION_STOP
        }
        val stopPending = PendingIntent.getService(
            this,
            2,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle(content.title)
            .setContentText(content.text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(content.text))
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setContentIntent(openAppPending)
            .addAction(0, "立即重连", reconnectPending)
            .addAction(0, "断开", stopPending)
            .build()
    }

    private fun updateNotificationIfChanged(content: KeepaliveNotificationContent) {
        val key = "${content.title}|${content.text}"
        if (key == lastNotificationKey) return
        lastNotificationKey = key
        val nm = getSystemService(NotificationManager::class.java) ?: return
        runCatching { nm.notify(NOTIFICATION_ID, buildNotification(content)) }
    }

    private fun observeTransfers() {
        transferObserverJob?.cancel()
        transferObserverJob = scope.launch {
            TransferManager.transfers.collect { list ->
                val nm = getSystemService(NotificationManager::class.java) ?: return@collect
                val active = list.filter {
                    it.status == TransferStatus.RUNNING || it.status == TransferStatus.QUEUED
                }
                activeTransferCount = active.size
                if (active.isNotEmpty()) {
                    hadActiveTransfers = true
                    updateLocksForPowerState()
                    val first = active.first()
                    val dirArrow = if (first.direction == "up") "↑" else "↓"
                    val pct = first.progressPct ?: -1
                    val title = if (active.size == 1) {
                        "$dirArrow ${first.fileName}"
                    } else {
                        "正在传输 ${active.size} 个文件 · ${first.fileName}"
                    }
                    val speedPart = first.speedText.takeIf { it.isNotBlank() }?.let { " · $it" }.orEmpty()
                    val pctPart = if (pct in 0..100) "$pct%" else "进行中"
                    val text = "$pctPart$speedPart${if (active.size > 1) "（共 ${active.size} 项）" else ""}"
                    val openAppIntent = Intent(this@P2pForegroundService, MainActivity::class.java).apply {
                        flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
                    }
                    val openAppPending = PendingIntent.getActivity(
                        this@P2pForegroundService,
                        10,
                        openAppIntent,
                        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
                    )
                    val notification = NotificationCompat.Builder(this@P2pForegroundService, CHANNEL_ID)
                        .setContentTitle(title)
                        .setContentText(text)
                        .setSmallIcon(android.R.drawable.stat_sys_download)
                        .setOngoing(true)
                        .setOnlyAlertOnce(true)
                        .setProgress(100, pct.coerceIn(0, 100), pct < 0)
                        .setCategory(NotificationCompat.CATEGORY_PROGRESS)
                        .setPriority(NotificationCompat.PRIORITY_LOW)
                        .setContentIntent(openAppPending)
                        .build()
                    runCatching { nm.notify(TRANSFER_NOTIFICATION_ID, notification) }
                } else if (hadActiveTransfers) {
                    hadActiveTransfers = false
                    updateLocksForPowerState()
                    val doneCount = list.count { it.status == TransferStatus.COMPLETED }
                    val failCount = list.count { it.status == TransferStatus.FAILED }
                    if (doneCount == 0 && failCount == 0) {
                        runCatching { nm.cancel(TRANSFER_NOTIFICATION_ID) }
                    } else {
                        val latestCompletedDownload = list.firstOrNull {
                            it.status == TransferStatus.COMPLETED &&
                                it.direction == "down" &&
                                !it.savedUriString.isNullOrBlank()
                        }
                        val summary = when {
                            failCount > 0 && doneCount > 0 -> "已完成 $doneCount 项，失败 $failCount 项"
                            failCount > 0 -> "传输失败 $failCount 项，点击查看或重试"
                            latestCompletedDownload != null && doneCount == 1 ->
                                "已保存 ${latestCompletedDownload.fileName}，点击直接打开"
                            else -> "已完成 $doneCount 项传输"
                        }
                        val contentPending = if (failCount == 0 && latestCompletedDownload != null) {
                            runCatching {
                                val viewUri = android.net.Uri.parse(latestCompletedDownload.savedUriString)
                                val mime = latestCompletedDownload.savedMimeType
                                    ?.takeIf { it.isNotBlank() }
                                    ?: inferMimeTypeFromFileName(latestCompletedDownload.fileName)
                                val viewIntent = Intent(Intent.ACTION_VIEW).apply {
                                    setDataAndType(viewUri, mime)
                                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                                }
                                PendingIntent.getActivity(
                                    this@P2pForegroundService,
                                    12,
                                    viewIntent,
                                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
                                )
                            }.getOrNull()
                        } else {
                            null
                        } ?: run {
                            val openAppIntent = Intent(this@P2pForegroundService, MainActivity::class.java).apply {
                                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
                            }
                            PendingIntent.getActivity(
                                this@P2pForegroundService,
                                11,
                                openAppIntent,
                                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
                            )
                        }
                        val doneNotification = NotificationCompat.Builder(this@P2pForegroundService, CHANNEL_ID)
                            .setContentTitle("P2P Remote · 传输已结束")
                            .setContentText(summary)
                            .setSmallIcon(android.R.drawable.stat_sys_download_done)
                            .setAutoCancel(true)
                            .setOnlyAlertOnce(true)
                            .setPriority(NotificationCompat.PRIORITY_LOW)
                            .setContentIntent(contentPending)
                            .build()
                        runCatching { nm.notify(TRANSFER_NOTIFICATION_ID, doneNotification) }
                    }
                }
            }
        }
    }

    companion object {
        const val ACTION_START = "com.p2premote.app.ACTION_START"
        const val ACTION_STOP = "com.p2premote.app.ACTION_STOP"
        const val ACTION_RECONNECT = "com.p2premote.app.ACTION_RECONNECT"
        const val EXTRA_CONFIG_JSON = "config_json"
        const val CHANNEL_ID = "p2p_remote_channel"
        private const val TAG = "P2pForegroundService"
        private const val NOTIFICATION_ID = 1001
        internal const val TRANSFER_NOTIFICATION_ID = 1003
        private const val PREFS_SERVICE_STATE = "p2p_service_state"
        private const val KEY_PERSISTED_CONFIG = "active_config_json"
        private const val KEY_EXPLICITLY_STOPPED = "explicitly_stopped"
        private const val RECONNECT_DEBOUNCE_MS = 200L
        private const val SOFT_PROBE_DEBOUNCE_MS = 250L
        private const val SOFT_PROBE_VERIFY_DELAY_MS = 2_500L
        private const val NETWORK_RECONNECT_MIN_INTERVAL_MS = 1_000L
        private const val TRAFFIC_ACTIVE_WINDOW_MS = 20_000L
        private const val WAKE_LOCK_TIMEOUT_MS = 30 * 60 * 1000L
        private const val WAKE_LOCK_RENEW_INTERVAL_MS = 10 * 60 * 1000L

        private val engineLock = Any()
        private val handleLock = ReentrantReadWriteLock()
        private val serviceGeneration = AtomicLong(0L)
        private val startStopGeneration = AtomicLong(0L)

        @Volatile
        private var explicitlyStopped: Boolean = false

        @Volatile
        var activeHandle: Long = 0L
            private set

        @Volatile
        private var lastConfigSignature: String? = null

        private val _statusFlow = MutableStateFlow(P2pStatus())
        val statusFlow: StateFlow<P2pStatus> = _statusFlow

        private val _isThirdPartyVpnActive = MutableStateFlow(false)
        val isThirdPartyVpnActive: StateFlow<Boolean> = _isThirdPartyVpnActive

        private val _isWakeLockHeldFlow = MutableStateFlow(false)
        val isWakeLockHeldFlow: StateFlow<Boolean> = _isWakeLockHeldFlow

        private val _isWifiLockHeldFlow = MutableStateFlow(false)
        val isWifiLockHeldFlow: StateFlow<Boolean> = _isWifiLockHeldFlow

        private val _isWifiLockLowLatencyFlow = MutableStateFlow(false)
        val isWifiLockLowLatencyFlow: StateFlow<Boolean> = _isWifiLockLowLatencyFlow

        internal fun createNotificationChannel(context: Context) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val channel = NotificationChannel(
                    CHANNEL_ID,
                    "P2P Remote 后台保活",
                    NotificationManager.IMPORTANCE_LOW
                ).apply {
                    description = "保持零中继 P2P 直连隧道在后台持续运行，防止切换至 Moonlight 等应用时断连"
                    setShowBadge(false)
                }
                val nm = context.getSystemService(NotificationManager::class.java)
                nm?.createNotificationChannel(channel)
            }
        }

        private fun servicePrefs(context: Context) =
            context.applicationContext.getSharedPreferences(PREFS_SERVICE_STATE, Context.MODE_PRIVATE)

        internal fun persistActiveConfig(context: Context, configJson: String) {
            servicePrefs(context).edit()
                .putString(KEY_PERSISTED_CONFIG, configJson)
                .putBoolean(KEY_EXPLICITLY_STOPPED, false)
                .apply()
        }

        internal fun loadPersistedConfig(context: Context): String? {
            return servicePrefs(context).getString(KEY_PERSISTED_CONFIG, null)?.takeIf { it.isNotBlank() }
        }

        internal fun isPersistedExplicitlyStopped(context: Context): Boolean {
            return servicePrefs(context).getBoolean(KEY_EXPLICITLY_STOPPED, false)
        }

        internal fun clearPersistedState(context: Context) {
            servicePrefs(context).edit()
                .remove(KEY_PERSISTED_CONFIG)
                .putBoolean(KEY_EXPLICITLY_STOPPED, true)
                .apply()
        }

        internal fun buildConfigSignature(configJson: String): String {
            return runCatching {
                val obj = JSONObject(configJson)
                val signalingUrl = obj.optString("signaling_url").trim()
                    .ifBlank { obj.optString("controller_url").trim() }
                val fallbackArr = obj.optJSONArray("fallback_controller_urls")
                val fallbackUrls = buildList {
                    if (fallbackArr != null) {
                        for (i in 0 until fallbackArr.length()) {
                            val u = fallbackArr.optString(i).trim().trimEnd('/')
                            if (u.isNotEmpty()) add(u)
                        }
                    }
                }.distinct().joinToString(",")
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
                val peerDeviceId = obj.optString("peer_device_id").trim()
                val pskRaw = obj.optString("psk_b64").trim()
                val pskDigest = if (pskRaw.isEmpty()) {
                    ""
                } else {
                    java.security.MessageDigest.getInstance("SHA-256")
                        .digest(pskRaw.toByteArray(Charsets.UTF_8))
                        .take(8)
                        .joinToString("") { "%02x".format(it) }
                }
                val enableTun = obj.optBoolean("enable_tun", false)
                val tunMtu = obj.optInt("tun_mtu", 1280)
                val tunCidr = obj.optString("tun_cidr").trim()
                val forwardsArr = obj.optJSONArray("forwards")
                val forwards = buildList {
                    if (forwardsArr != null) {
                        for (i in 0 until forwardsArr.length()) {
                            val item = forwardsArr.opt(i)?.toString()?.trim().orEmpty()
                            if (item.isNotEmpty()) add(item)
                        }
                    }
                }.sorted().joinToString(",")
                listOf(
                    "sig=$signalingUrl",
                    "fb=$fallbackUrls",
                    "tok=$masterToken",
                    "dev=$deviceId",
                    "no6=$disableIpv6",
                    "fs=$fsEnabled",
                    "roots=$fsAllowedRoots",
                    "fec=$enableFec",
                    "peer=$peerAddr",
                    "peerDev=$peerDeviceId",
                    "psk=$pskDigest",
                    "tun=$enableTun",
                    "mtu=$tunMtu",
                    "cidr=$tunCidr",
                    "fwd=$forwards"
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
