package com.p2premote.app

import android.content.Intent
import android.net.VpnService
import android.os.ParcelFileDescriptor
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

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null) {
            closeTun()
            stopSelf(startId)
            return START_NOT_STICKY
        }
        when (intent.action) {
            ACTION_STOP_VPN -> {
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
                scope.launch {
                    establishAndAttach(address, prefix, mtu)
                }
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        scope.cancel()
        closeTun()
        super.onDestroy()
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
    }
}
