package com.p2premote.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class KeepaliveReadinessTest {

    private fun state(
        battery: Boolean,
        notifications: Boolean,
        oemConfirmed: Boolean
    ): KeepaliveState {
        return KeepaliveState(
            batteryOptimizationIgnored = battery,
            notificationsEnabled = notifications,
            notificationPermissionRequired = true,
            lowLatencyWifiLockSupported = true,
            oemInfo = KeepaliveAdvisor.detectOem("Google", "Pixel"),
            oemBackgroundConfirmed = oemConfirmed
        )
    }

    @Test
    fun systemItemsGateReadiness() {
        val missing = state(battery = false, notifications = true, oemConfirmed = true)
        assertFalse(missing.systemVerified)
        assertEquals(KeepaliveReadiness.SYSTEM_NOT_READY, KeepaliveAdvisor.evaluateReadiness(missing))
        assertFalse(missing.isFullyConfigured)
    }

    @Test
    fun oemUnconfirmedIsNotReportedAsReady() {
        val unconfirmed = state(battery = true, notifications = true, oemConfirmed = false)
        assertTrue(unconfirmed.systemVerified)
        assertFalse(unconfirmed.isFullyConfigured)
        assertEquals(KeepaliveReadiness.OEM_UNCONFIRMED, KeepaliveAdvisor.evaluateReadiness(unconfirmed))
    }

    @Test
    fun confirmedOemIsReady() {
        val ready = state(battery = true, notifications = true, oemConfirmed = true)
        assertTrue(ready.isFullyConfigured)
        assertEquals(KeepaliveReadiness.READY, KeepaliveAdvisor.evaluateReadiness(ready))
    }

    @Test
    fun manuallyConfirmedBatteryWhitelistAndOemIsReady() {
        val ready = KeepaliveState(
            batteryOptimizationIgnored = false,
            notificationsEnabled = true,
            notificationPermissionRequired = true,
            lowLatencyWifiLockSupported = true,
            oemInfo = KeepaliveAdvisor.detectOem("Google", "Pixel"),
            oemBackgroundConfirmed = true,
            batteryWhitelistConfirmed = true
        )
        assertTrue(ready.effectiveBatteryReady)
        assertTrue(ready.systemVerified)
        assertTrue(ready.isFullyConfigured)
        assertEquals(KeepaliveReadiness.READY, KeepaliveAdvisor.evaluateReadiness(ready))
    }
}
