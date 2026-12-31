package com.p2premote.app

import android.app.Notification
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.lang.ref.WeakReference

/**
 * Strips any optional `/prefix` CIDR suffix and surrounding whitespace from an IPv4 string,
 * e.g. `"10.3.2.4/24"` -> `"10.3.2.4"`, `" 10.88.0.2 "` -> `"10.88.0.2"`.
 */
internal fun normalizeVirtualIpv4(rawIp: String): String =
    rawIp.substringBefore('/').trim()

/**
 * Pure IPv4 CIDR route parser returning `(networkAddress, prefixLength)` suitable for
 * `VpnService.Builder.addRoute(address, prefixLength)`. Returns `null` for invalid inputs.
 */
internal fun parseIpv4CidrRoute(rawCidr: String): Pair<String, Int>? {
    val parts = rawCidr.trim().split('/')
    if (parts.size != 2) return null
    val octets = parts[0].trim().split('.').mapNotNull { it.toIntOrNull() }
    if (octets.size != 4 || octets.any { it !in 0..255 }) return null
    val prefix = parts[1].trim().toIntOrNull() ?: return null
    if (prefix !in 1..32) return null
    val ipInt = ((octets[0].toLong() and 0xFFL) shl 24) or
        ((octets[1].toLong() and 0xFFL) shl 16) or
        ((octets[2].toLong() and 0xFFL) shl 8) or
        (octets[3].toLong() and 0xFFL)
    val mask = if (prefix == 32) 0xFFFFFFFFL else (0xFFFFFFFFL shl (32 - prefix)) and 0xFFFFFFFFL
    val net = ipInt and mask
    val formatted = "${(net shr 24) and 0xFFL}.${(net shr 16) and 0xFFL}.${(net shr 8) and 0xFFL}.${net and 0xFFL}"
    return formatted to prefix
}

/**
 * Optional virtual-NIC VPN service.
 *
 * Started when the user toggles virtual NIC mode on OR when the controller network config
 * is set to `tun_overlay` / `both` and VPN permission has been granted.
 * In default No-VPN `port_forward` mode this service is never started, allowing existing
 * proxy/VPN apps to keep operating normally.
 */
class P2pVpnService : VpnService() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val tunMutex = Mutex()

    @Volatile
    private var tunInterface: ParcelFileDescriptor? = null

    @Volatile
    private var activeMtu: Int = DEFAULT_MTU

    @Volatile
    private var destroyed: Boolean = false

    @Volatile
    var lastFecEnabled: Boolean = true
        private set

    override fun onCreate() {
        super.onCreate()
        destroyed = false
        activeServiceRef = WeakReference(this)
        P2pForegroundService.createNotificationChannel(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null) {
            startForegroundCompat("P2P Remote 虚拟网卡已停止")
            ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
            scope.launch {
                tunMutex.withLock {
                    closeTunLocked()
                }
                stopSelf(startId)
            }
            return START_NOT_STICKY
        }
        when (intent.action) {
            ACTION_STOP_VPN -> {
                startForegroundCompat("P2P Remote 虚拟网卡已停止")
                ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
                scope.launch {
                    tunMutex.withLock {
                        closeTunLocked()
                    }
                    stopSelf(startId)
                }
                return START_NOT_STICKY
            }
            ACTION_START_VPN -> {
                val mtu = intent.getIntExtra(EXTRA_MTU, DEFAULT_MTU).coerceIn(576, 1500)
                val rawVirtualIp = intent.getStringExtra(EXTRA_VIRTUAL_IP)?.takeIf { it.isNotBlank() }
                    ?: intent.getStringExtra(EXTRA_ADDRESS)?.takeIf { it.isNotBlank() }
                    ?: DEFAULT_ADDRESS
                val virtualIp = normalizeVirtualIpv4(rawVirtualIp).ifBlank { DEFAULT_ADDRESS }
                val virtualPrefix = intent.getIntExtra(
                    EXTRA_VIRTUAL_PREFIX,
                    intent.getIntExtra(EXTRA_PREFIX, DEFAULT_PREFIX)
                ).coerceIn(1, 32)
                val virtualSubnet = intent.getStringExtra(EXTRA_VIRTUAL_SUBNET)?.takeIf { it.isNotBlank() }
                    ?: "$virtualIp/$virtualPrefix"
                val sharedRoutes = intent.getStringArrayListExtra(EXTRA_SHARED_ROUTES) ?: arrayListOf()
                val enableFec = intent.getBooleanExtra(EXTRA_ENABLE_FEC, true)
                lastFecEnabled = enableFec
                startForegroundCompat("虚拟网卡 VPN 模式运行中 ($virtualIp/$virtualPrefix)")
                scope.launch {
                    establishAndAttach(
                        virtualIp = virtualIp,
                        virtualPrefix = virtualPrefix,
                        virtualSubnet = virtualSubnet,
                        sharedRoutes = sharedRoutes,
                        mtu = mtu
                    )
                }
            }
            else -> {
                startForegroundCompat("虚拟网卡 VPN 模式待命")
            }
        }
        return START_STICKY
    }

    override fun onRevoke() {
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        scope.launch {
            tunMutex.withLock {
                closeTunLocked()
            }
            stopSelf()
        }
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        // Keep optional VPN tunnel alive when task is swiped away.
        super.onTaskRemoved(rootIntent)
    }

    override fun onTimeout(startId: Int) {
        super.onTimeout(startId)
    }

    override fun onDestroy() {
        destroyed = true
        if (activeServiceRef?.get() === this) {
            activeServiceRef = null
        }
        scope.cancel()
        if (tunMutex.isLocked || tunInterface != null || _isVpnRunning.value || _activeVirtualIp.value != null) {
            Thread({
                runBlocking {
                    tunMutex.withLock {
                        closeTunLocked()
                    }
                }
            }, "p2p-vpn-cleanup").start()
        }
        super.onDestroy()
    }

    private fun startForegroundCompat(text: String) {
        val notification = buildNotification(text)
        val fgsType = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        } else {
            0
        }
        runCatching {
            ServiceCompat.startForeground(this, VPN_NOTIFICATION_ID, notification, fgsType)
        }.onFailure {
            runCatching { startForeground(VPN_NOTIFICATION_ID, notification) }
        }
    }

    private fun buildNotification(text: String): Notification {
        val openAppIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openAppPending = PendingIntent.getActivity(
            this,
            10,
            openAppIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val stopIntent = Intent(this, P2pVpnService::class.java).apply {
            action = ACTION_STOP_VPN
        }
        val stopPending = PendingIntent.getService(
            this,
            11,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        return NotificationCompat.Builder(this, P2pForegroundService.CHANNEL_ID)
            .setContentTitle("P2P Remote · 虚拟网卡")
            .setContentText(text)
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setContentIntent(openAppPending)
            .addAction(0, "停止 VPN", stopPending)
            .build()
    }

    private suspend fun establishAndAttach(
        virtualIp: String,
        virtualPrefix: Int,
        virtualSubnet: String,
        sharedRoutes: List<String>,
        mtu: Int
    ) {
        tunMutex.withLock {
            if (destroyed) return
            closeTunLocked()
            val normalizedIp = normalizeVirtualIpv4(virtualIp).ifBlank { DEFAULT_ADDRESS }
            val builder = Builder()
                .setSession("P2P Remote TUN ($normalizedIp/$virtualPrefix)")
                .setMtu(mtu)

            val addressAdded = runCatching {
                builder.addAddress(normalizedIp, virtualPrefix)
                true
            }.getOrDefault(false)
            val effectiveIp = if (addressAdded) {
                normalizedIp
            } else {
                builder.addAddress(DEFAULT_ADDRESS, DEFAULT_PREFIX)
                DEFAULT_ADDRESS
            }
            val effectivePrefix = if (addressAdded) virtualPrefix else DEFAULT_PREFIX

            val addedRoutes = LinkedHashSet<Pair<String, Int>>()
            val primaryRoute = parseIpv4CidrRoute(virtualSubnet)
                ?: parseIpv4CidrRoute("$effectiveIp/$effectivePrefix")
                ?: ("10.88.0.0" to 24)
            addedRoutes.add(primaryRoute)
            for (rawRoute in sharedRoutes) {
                parseIpv4CidrRoute(rawRoute)?.let { addedRoutes.add(it) }
            }
            for ((routeNet, routePrefix) in addedRoutes) {
                runCatching { builder.addRoute(routeNet, routePrefix) }
            }

            // Prevent P2P UDP sockets of our own process from looping back into the TUN interface.
            runCatching { builder.addDisallowedApplication(packageName) }

            val pfd = runCatching { builder.establish() }.getOrNull()
            if (pfd == null) {
                activeMtu = DEFAULT_MTU
                _isVpnRunning.value = false
                _activeVirtualIp.value = null
                ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
                stopSelf()
                return
            }

            // Rust `F_DUPFD_CLOEXEC`-duplicates the fd inside `nativeAttachTunFd`, so Kotlin
            // cleanly owns `pfd` and closes it after `nativeDetachTun`.
            val attachResult = P2pForegroundService.withActiveHandle { h ->
                runCatching { P2pNative.nativeAttachTunFd(h, pfd.fd, mtu) }
                    .getOrDefault(P2pNative.ERR_RUNTIME)
            }
            if (attachResult == null || attachResult == P2pNative.ERR_OK) {
                tunInterface = pfd
                activeMtu = mtu
                _isVpnRunning.value = true
                _activeVirtualIp.value = effectiveIp
            } else {
                runCatching { pfd.close() }
                activeMtu = DEFAULT_MTU
                _isVpnRunning.value = false
                _activeVirtualIp.value = null
                ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
                stopSelf()
            }
        }
    }

    private fun closeTunLocked() {
        val current = tunInterface
        tunInterface = null
        activeMtu = DEFAULT_MTU
        _isVpnRunning.value = false
        _activeVirtualIp.value = null
        P2pForegroundService.withActiveHandle { h ->
            runCatching { P2pNative.nativeDetachTun(h) }
        }
        runCatching { current?.close() }
    }

    private fun reattachTunForHandle(handle: Long) {
        if (handle == 0L || destroyed) return
        scope.launch {
            tunMutex.withLock {
                if (destroyed) return@withLock
                val pfd = tunInterface ?: return@withLock
                val mtu = activeMtu.coerceIn(576, 1500)
                P2pForegroundService.withActiveHandle { active ->
                    if (active == handle) {
                        runCatching { P2pNative.nativeAttachTunFd(active, pfd.fd, mtu) }
                    }
                }
            }
        }
    }

    companion object {
        const val ACTION_START_VPN = "com.p2premote.app.ACTION_START_VPN"
        const val ACTION_STOP_VPN = "com.p2premote.app.ACTION_STOP_VPN"
        const val EXTRA_MTU = "tun_mtu"
        const val EXTRA_ADDRESS = "tun_address"
        const val EXTRA_PREFIX = "tun_prefix"
        const val EXTRA_VIRTUAL_IP = "virtual_ip"
        const val EXTRA_VIRTUAL_PREFIX = "virtual_prefix"
        const val EXTRA_VIRTUAL_SUBNET = "virtual_subnet"
        const val EXTRA_SHARED_ROUTES = "shared_routes"
        const val EXTRA_ENABLE_FEC = "enable_fec"
        const val DEFAULT_MTU = 1280
        const val DEFAULT_ADDRESS = "10.88.0.2"
        const val DEFAULT_PREFIX = 24
        private const val VPN_NOTIFICATION_ID = 1002

        @Volatile
        private var activeServiceRef: WeakReference<P2pVpnService>? = null

        private val _isVpnRunning = MutableStateFlow(false)
        val isVpnRunning: StateFlow<Boolean> = _isVpnRunning.asStateFlow()

        private val _activeVirtualIp = MutableStateFlow<String?>(null)
        val activeVirtualIp: StateFlow<String?> = _activeVirtualIp.asStateFlow()

        fun reattachActiveTunIfAny(handle: Long) {
            if (handle == 0L) return
            activeServiceRef?.get()?.reattachTunForHandle(handle)
        }
    }
}
