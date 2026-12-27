package com.p2premote.app

import android.content.Intent
import android.net.VpnService
import android.os.ParcelFileDescriptor

/**
 * Optional virtual-NIC VPN service.
 *
 * Started ONLY when the user explicitly toggles virtual NIC mode on.
 * In default No-VPN mode this service is never started, allowing existing
 * proxy/VPN apps to keep operating normally.
 */
class P2pVpnService : VpnService() {

    private var tunInterface: ParcelFileDescriptor? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP_VPN -> {
                closeTun()
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_START_VPN -> {
                val mtu = intent.getIntExtra(EXTRA_MTU, DEFAULT_MTU).coerceIn(576, 1500)
                val address = intent.getStringExtra(EXTRA_ADDRESS) ?: DEFAULT_ADDRESS
                val prefix = intent.getIntExtra(EXTRA_PREFIX, DEFAULT_PREFIX)
                establishAndAttach(address, prefix, mtu)
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        closeTun()
        super.onDestroy()
    }

    private fun establishAndAttach(address: String, prefix: Int, mtu: Int) {
        closeTun()
        val builder = Builder()
            .setSession("P2P Remote TUN")
            .setMtu(mtu)
            .addAddress(address, prefix)
            .addRoute("10.88.0.0", 24)

        val pfd = builder.establish() ?: return
        val handle = P2pForegroundService.activeHandle
        if (handle != 0L) {
            val detachedFd = pfd.detachFd()
            P2pNative.nativeAttachTunFd(handle, detachedFd, mtu)
        } else {
            tunInterface = pfd
        }
    }

    private fun closeTun() {
        runCatching { tunInterface?.close() }
        tunInterface = null
    }

    companion object {
        const val ACTION_START_VPN = "com.p2premote.app.ACTION_START_VPN"
        const val ACTION_STOP_VPN = "com.p2premote.app.ACTION_STOP_VPN"
        const val EXTRA_MTU = "tun_mtu"
        const val EXTRA_ADDRESS = "tun_address"
        const val EXTRA_PREFIX = "tun_prefix"
        const val DEFAULT_MTU = 1360
        const val DEFAULT_ADDRESS = "10.88.0.2"
        const val DEFAULT_PREFIX = 24
    }
}
