package com.p2premote.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class KeepaliveTest {

    @Test
    fun detectOemIdentifiesMajorAndroidManufacturers() {
        assertEquals("xiaomi", KeepaliveAdvisor.detectOem("Xiaomi", "Redmi").brandKey)
        assertEquals("xiaomi", KeepaliveAdvisor.detectOem("POCO").brandKey)
        assertEquals("oppo", KeepaliveAdvisor.detectOem("OPPO").brandKey)
        assertEquals("oppo", KeepaliveAdvisor.detectOem("OnePlus").brandKey)
        assertEquals("oppo", KeepaliveAdvisor.detectOem("realme").brandKey)
        assertEquals("vivo", KeepaliveAdvisor.detectOem("vivo").brandKey)
        assertEquals("vivo", KeepaliveAdvisor.detectOem("iQOO").brandKey)
        assertEquals("huawei", KeepaliveAdvisor.detectOem("HUAWEI").brandKey)
        assertEquals("huawei", KeepaliveAdvisor.detectOem("HONOR").brandKey)
        assertEquals("samsung", KeepaliveAdvisor.detectOem("samsung").brandKey)

        val generic = KeepaliveAdvisor.detectOem("Google", "Pixel")
        assertEquals("generic", generic.brandKey)
        assertTrue(generic.shortTip.isNotBlank())
        assertTrue(generic.guideSteps.isNotBlank())
    }

    @Test
    fun formatNotificationTextCoversAllTunnelStates() {
        val stopped = KeepaliveAdvisor.formatNotificationText(P2pStatus(state = "stopped"), engineActive = false)
        assertTrue(stopped.title.contains("零中继"))
        assertEquals("直连隧道已停止", stopped.text)

        val connectedWithRtt = KeepaliveAdvisor.formatNotificationText(
            P2pStatus(
                state = "connected",
                controllerConnected = true,
                links = listOf(
                    StatusLink(
                        peerDeviceId = "win-1",
                        state = "connected",
                        pathKind = "direct_ipv6",
                        rttMs = 12.4
                    )
                )
            ),
            engineActive = true
        )
        assertEquals("已直连 1 台主机 · 12 ms（零中继）", connectedWithRtt.text)

        val connectedWithoutRtt = KeepaliveAdvisor.formatNotificationText(
            P2pStatus(
                state = "connected",
                controllerConnected = true,
                links = listOf(
                    StatusLink(peerDeviceId = "win-1", state = "connected", pathKind = "direct_ipv6"),
                    StatusLink(peerDeviceId = "linux-2", state = "connected", pathKind = "punch_ipv4")
                )
            ),
            engineActive = true
        )
        assertEquals("已直连 2 台主机 · IPv6（零中继）", connectedWithoutRtt.text)

        val reconnecting = KeepaliveAdvisor.formatNotificationText(
            P2pStatus(state = "connecting", controllerConnected = false),
            engineActive = true,
            isReconnecting = true
        )
        assertEquals("正在后台重连…", reconnecting.text)

        val punchingV6 = KeepaliveAdvisor.formatNotificationText(
            P2pStatus(
                state = "awaiting_peer",
                controllerConnected = true,
                links = listOf(StatusLink(peerDeviceId = "win-1", state = "punching_ipv6", pathKind = "direct_ipv6"))
            ),
            engineActive = true
        )
        assertEquals("正在后台 IPv6 探测…", punchingV6.text)

        val punchingV4 = KeepaliveAdvisor.formatNotificationText(
            P2pStatus(
                state = "awaiting_peer",
                controllerConnected = true,
                links = listOf(StatusLink(peerDeviceId = "win-1", state = "punching_ipv4", pathKind = "punch_ipv4"))
            ),
            engineActive = true
        )
        assertEquals("正在后台 IPv4 打洞…", punchingV4.text)

        val waiting = KeepaliveAdvisor.formatNotificationText(
            P2pStatus(state = "awaiting_peer", controllerConnected = true),
            engineActive = true
        )
        assertEquals("信令在线 · 等待主机上线", waiting.text)

        val err = KeepaliveAdvisor.formatNotificationText(
            P2pStatus(state = "error", lastError = "socket failed\nline2"),
            engineActive = true
        )
        assertTrue(err.text.startsWith("连接异常："))
        assertFalse(err.text.contains("\n"))

        val connecting = KeepaliveAdvisor.formatNotificationText(
            P2pStatus(state = "connecting", controllerConnected = false),
            engineActive = true
        )
        assertEquals("正在建立零中继直连隧道…", connecting.text)
    }

    @Test
    fun shouldAutoReconnectNeverDisruptsHealthyTunnelAndRespectsCooldown() {
        val healthy = P2pStatus(
            state = "connected",
            controllerConnected = true,
            connectedPeers = listOf("win-1"),
            links = listOf(StatusLink(peerDeviceId = "win-1", state = "connected", pathKind = "direct_ipv4", rttMs = 8.0))
        )
        // Healthy tunnel: NEVER reconnect even long after cooldown.
        assertFalse(
            KeepaliveAdvisor.shouldAutoReconnect(healthy, engineActive = true, explicitlyStopped = false, lastReconnectMs = 0L, nowMs = 60_000L)
        )

        // Connected peer even if controller WS transiently dropped: NEVER disrupt healthy tunnel.
        val healthyPeerWsDown = healthy.copy(controllerConnected = false)
        assertFalse(
            KeepaliveAdvisor.shouldAutoReconnect(healthyPeerWsDown, engineActive = true, explicitlyStopped = false, lastReconnectMs = 0L, nowMs = 60_000L)
        )

        val disconnected = P2pStatus(state = "connecting", controllerConnected = false)
        // Explicit stop: never reconnect.
        assertFalse(
            KeepaliveAdvisor.shouldAutoReconnect(disconnected, engineActive = true, explicitlyStopped = true, lastReconnectMs = 0L, nowMs = 60_000L)
        )
        // Engine inactive: handled by restore, not reconnect.
        assertFalse(
            KeepaliveAdvisor.shouldAutoReconnect(disconnected, engineActive = false, explicitlyStopped = false, lastReconnectMs = 0L, nowMs = 60_000L)
        )
        // Inside cooldown window: skip.
        assertFalse(
            KeepaliveAdvisor.shouldAutoReconnect(disconnected, engineActive = true, explicitlyStopped = false, lastReconnectMs = 10_000L, nowMs = 20_000L)
        )
        // Past cooldown window and disconnected: trigger reconnect.
        assertTrue(
            KeepaliveAdvisor.shouldAutoReconnect(disconnected, engineActive = true, explicitlyStopped = false, lastReconnectMs = 10_000L, nowMs = 25_000L)
        )

        // Active punching with WS connected: let punch finish instead of flapping.
        val punching = P2pStatus(
            state = "awaiting_peer",
            controllerConnected = true,
            links = listOf(StatusLink(peerDeviceId = "win-1", state = "punching_ipv4", pathKind = "punch_ipv4"))
        )
        assertFalse(
            KeepaliveAdvisor.shouldAutoReconnect(punching, engineActive = true, explicitlyStopped = false, lastReconnectMs = 0L, nowMs = 60_000L)
        )
    }

    @Test
    fun isMeaningfulNetworkChangeFiltersNoiseAndVpnFlips() {
        assertFalse(KeepaliveAdvisor.isMeaningfulNetworkChange(null, "100:wifi", false, false))
        assertFalse(KeepaliveAdvisor.isMeaningfulNetworkChange("100:wifi", "100:wifi", false, false))
        assertFalse(KeepaliveAdvisor.isMeaningfulNetworkChange("100:wifi", "100:unknown", false, false))
        assertFalse(KeepaliveAdvisor.isMeaningfulNetworkChange("100:wifi", "", false, false))
        // VPN-only overlay flip on same or separate handle should not disrupt tunnel.
        assertFalse(KeepaliveAdvisor.isMeaningfulNetworkChange("100:wifi", "100:vpn", false, true))
        assertFalse(KeepaliveAdvisor.isMeaningfulNetworkChange("100:wifi", "200:vpn", false, true))
        // Real Wi-Fi -> Cellular or new Wi-Fi handle triggers reconnect.
        assertTrue(KeepaliveAdvisor.isMeaningfulNetworkChange("100:wifi", "101:cell", false, false))
        assertTrue(KeepaliveAdvisor.isMeaningfulNetworkChange("100:wifi", "102:wifi", false, false))
    }

    @Test
    fun persistedEngineRecoveryPredicate() {
        assertTrue(KeepaliveAdvisor.shouldRestorePersistedEngine(explicitlyStopped = false, persistedConfigJson = "{\"a\":1}"))
        assertFalse(KeepaliveAdvisor.shouldRestorePersistedEngine(explicitlyStopped = true, persistedConfigJson = "{\"a\":1}"))
        assertFalse(KeepaliveAdvisor.shouldRestorePersistedEngine(explicitlyStopped = false, persistedConfigJson = null))
        assertFalse(KeepaliveAdvisor.shouldRestorePersistedEngine(explicitlyStopped = false, persistedConfigJson = "   "))
    }

    @Test
    fun buildConfigSignatureIsStableAcrossRootOrderAndSensitiveToChanges() {
        val cfgA = """
            {
              "signaling_url": "https://ctrl.example.com",
              "master_token": "tok-abc",
              "device_id": "android-1",
              "disable_ipv6": false,
              "fs_enabled": true,
              "fs_allowed_roots": ["/sdcard/Download", "/sdcard/DCIM"],
              "udp_fec_k": 4
            }
        """.trimIndent()
        val cfgB = """
            {
              "controller_url": "https://ctrl.example.com",
              "master_token": "tok-abc",
              "device_id": "android-1",
              "disable_ipv6": false,
              "fs_enabled": true,
              "fs_allowed_roots": ["/sdcard/DCIM", "/sdcard/Download"],
              "enable_fec": true
            }
        """.trimIndent()
        val cfgDifferentToken = """
            {
              "controller_url": "https://ctrl.example.com",
              "master_token": "tok-xyz",
              "device_id": "android-1",
              "udp_fec_k": 4
            }
        """.trimIndent()
        val cfgDifferentFec = """
            {
              "controller_url": "https://ctrl.example.com",
              "master_token": "tok-abc",
              "device_id": "android-1",
              "fs_allowed_roots": ["/sdcard/DCIM", "/sdcard/Download"],
              "udp_fec_k": 0
            }
        """.trimIndent()

        val sigA = P2pForegroundService.buildConfigSignature(cfgA)
        val sigB = P2pForegroundService.buildConfigSignature(cfgB)
        assertEquals(sigA, sigB)
        assertNotEquals(sigA, P2pForegroundService.buildConfigSignature(cfgDifferentToken))
        assertNotEquals(sigA, P2pForegroundService.buildConfigSignature(cfgDifferentFec))
        assertEquals("raw-invalid-json", P2pForegroundService.buildConfigSignature("  raw-invalid-json  "))
    }
}
