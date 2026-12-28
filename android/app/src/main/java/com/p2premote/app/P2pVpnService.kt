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
import kotlinx.coroutines.launch

/**
 * Optional virtual-NIC VPN service.
 *
 * Started ONLY when the user explicitly toggles virtual NIC mode on.
 * In default No-VPN mode this service is never started, allowing existing
 * proxy/VPN apps to keep operating normally.
 */
class P2pVpnService : VpnService() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @Volatile
    private var tunInterface: ParcelFileDescriptor? = null

    @Volatile
    var lastFecEnabled: Boolean = true
        private set

    override fun onCreate() {
        super.onCreate()
        P2pForegroundService.createNotificationChannel(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null) {
            startForegroundCompat("P2P Remote 虚拟网卡已停止")
            ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
            closeTun()
            stopSelf(startId)
            return START_NOT_STICKY
        }
        when (intent.action) {
            ACTION_STOP_VPN -> {
                ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
                closeTun()
                stopSelf(startId)
                return START_NOT_STICKY
            }
            ACTION_START_VPN -> {
                val mtu = intent.getIntExtra(EXTRA_MTU, DEFAULT_MTU).coerceIn(576, 1500)
                val address = intent.getStringExtra(EXTRA_ADDRESS) ?: DEFAULT_ADDRESS
                val prefix = intent.getIntExtra(EXTRA_PREFIX, DEFAULT_PREFIX)
                val enableFec = intent.getBooleanExtra(EXTRA_ENABLE_FEC, true)
                lastFecEnabled = enableFec
                startForegroundCompat("虚拟网卡 VPN 模式运行中 ($address)")
                scope.launch {
                    establishAndAttach(address, prefix, mtu)
                }
            }
            else -> {
                startForegroundCompat("虚拟网卡 VPN 模式待命")
            }
        }
        return START_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        // Keep optional VPN tunnel alive when task is swiped away.
        super.onTaskRemoved(rootIntent)
    }

    override fun onTimeout(startId: Int) {
        super.onTimeout(startId)
    }

    override fun onDestroy() {
        scope.cancel()
        closeTun()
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

    private fun establishAndAttach(address: String, prefix: Int, mtu: Int) {
        closeTun()
        val builder = Builder()
            .setSession("P2P Remote TUN (FEC=${if (lastFecEnabled) "on" else "off"})")
            .setMtu(mtu)
            .addAddress(address, prefix)
            .addRoute("10.88.0.0", 24)

        val pfd = builder.establish() ?: return
        // Keep ownership of `pfd` in `tunInterface` instead of calling detachFd(),
        // because native P2pHandle::attach_tun_fd only records the descriptor number
        // without taking ownership. That guarantees closeTun() never leaks the fd.
        val attachResult = P2pForegroundService.withActiveHandle { h ->
            P2pNative.nativeAttachTunFd(h, pfd.fd, mtu)
        }
        if (attachResult == null || attachResult == P2pNative.ERR_OK) {
            tunInterface = pfd
        } else {
            runCatching { pfd.close() }
        }
    }

    private fun closeTun() {
        val current = tunInterface
        tunInterface = null
        runCatching { current?.close() }
    }

    companion object {
        const val ACTION_START_VPN = "com.p2premote.app.ACTION_START_VPN"
        const val ACTION_STOP_VPN = "com.p2premote.app.ACTION_STOP_VPN"
        const val EXTRA_MTU = "tun_mtu"
        const val EXTRA_ADDRESS = "tun_address"
        const val EXTRA_PREFIX = "tun_prefix"
        const val EXTRA_ENABLE_FEC = "enable_fec"
        const val DEFAULT_MTU = 1360
        const val DEFAULT_ADDRESS = "10.88.0.2"
        const val DEFAULT_PREFIX = 24
        private const val VPN_NOTIFICATION_ID = 1002
    }
}
