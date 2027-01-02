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
    fun shouldAutoReconnectDoesNotStormWhenControllerOnlineAndZeroTargetPeersOnline() {
        // Controller online, awaiting peer, 0 peers online (empty links): MUST NOT reconnect storm every 15s.
        val idleZeroPeers = P2pStatus(
            state = "awaiting_peer",
            controllerConnected = true,
            connectedPeers = emptyList(),
            links = emptyList()
        )
        assertFalse(
            KeepaliveAdvisor.shouldAutoReconnect(
                status = idleZeroPeers,
                engineActive = true,
                explicitlyStopped = false,
                lastReconnectMs = 0L,
                nowMs = 60_000L
            )
        )

        // Controller online, only offline peer links: MUST NOT reconnect storm.
        val offlineOnlyPeer = P2pStatus(
            state = "awaiting_peer",
            controllerConnected = true,
            links = listOf(
                StatusLink(peerDeviceId = "win-1", state = "offline", phaseDetail = "peer offline")
            )
        )
        assertFalse(
            KeepaliveAdvisor.shouldAutoReconnect(
                status = offlineOnlyPeer,
                engineActive = true,
                explicitlyStopped = false,
                lastReconnectMs = 0L,
                nowMs = 60_000L
            )
        )

        // Controller online, explicit online target peer exists but neither connected nor punching: SHOULD reconnect.
        assertTrue(
            KeepaliveAdvisor.shouldAutoReconnect(
                status = idleZeroPeers,
                engineActive = true,
                explicitlyStopped = false,
                lastReconnectMs = 0L,
                nowMs = 60_000L,
                hasOnlineTargetPeer = true
            )
        )

        // Controller online, stalled non-offline peer link: SHOULD reconnect.
        val stalledOnlinePeer = P2pStatus(
            state = "awaiting_peer",
            controllerConnected = true,
            links = listOf(
                StatusLink(peerDeviceId = "win-1", state = "disconnected", phaseDetail = "handshake timeout")
            )
        )
        assertTrue(
            KeepaliveAdvisor.shouldAutoReconnect(
                status = stalledOnlinePeer,
                engineActive = true,
                explicitlyStopped = false,
                lastReconnectMs = 0L,
                nowMs = 60_000L
            )
        )

        // Controller online, explicit error state: SHOULD reconnect.
        val errorStatus = P2pStatus(state = "error", controllerConnected = true, lastError = "socket closed")
        assertTrue(
            KeepaliveAdvisor.shouldAutoReconnect(
                status = errorStatus,
                engineActive = true,
                explicitlyStopped = false,
                lastReconnectMs = 0L,
                nowMs = 60_000L
            )
        )
    }

    @Test
    fun highPerfLocksAndWatchdogIntervalAdaptToScreenAndActivity() {
        // Screen OFF + 0 transfers + no VPN + no active traffic + not connecting -> release locks & 15s watchdog.
        assertFalse(
            KeepaliveAdvisor.shouldHoldHighPerfLocks(
                isScreenInteractive = false,
                activeTransferCount = 0,
                hasActiveVpn = false,
                hasActiveTunnelTraffic = false,
                isConnectingOrPunching = false
            )
        )
        assertEquals(
            15_000L,
            KeepaliveAdvisor.computeWatchdogIntervalMs(
                isScreenInteractive = false,
                activeTransferCount = 0,
                isConnectingOrPunching = false
            )
        )

        // Screen ON -> hold locks & 2.5s watchdog.
        assertTrue(
            KeepaliveAdvisor.shouldHoldHighPerfLocks(
                isScreenInteractive = true,
                activeTransferCount = 0,
                hasActiveVpn = false,
                hasActiveTunnelTraffic = false
            )
        )
        assertEquals(
            2_500L,
            KeepaliveAdvisor.computeWatchdogIntervalMs(
                isScreenInteractive = true,
                activeTransferCount = 0,
                isConnectingOrPunching = false
            )
        )

        // Screen OFF but active transfer -> hold locks & 2.5s watchdog.
        assertTrue(
            KeepaliveAdvisor.shouldHoldHighPerfLocks(
                isScreenInteractive = false,
                activeTransferCount = 1,
                hasActiveVpn = false,
                hasActiveTunnelTraffic = false
            )
        )
        assertEquals(
            2_500L,
            KeepaliveAdvisor.computeWatchdogIntervalMs(
                isScreenInteractive = false,
                activeTransferCount = 1,
                isConnectingOrPunching = false
            )
        )

        // Screen OFF but active VPN or recent traffic -> hold locks.
        assertTrue(
            KeepaliveAdvisor.shouldHoldHighPerfLocks(
                isScreenInteractive = false,
                activeTransferCount = 0,
                hasActiveVpn = true,
                hasActiveTunnelTraffic = false
            )
        )
        assertTrue(
            KeepaliveAdvisor.shouldHoldHighPerfLocks(
                isScreenInteractive = false,
                activeTransferCount = 0,
                hasActiveVpn = false,
                hasActiveTunnelTraffic = true
            )
        )

        // Screen OFF but connecting/punching -> 2.5s watchdog.
        assertEquals(
            2_500L,
            KeepaliveAdvisor.computeWatchdogIntervalMs(
                isScreenInteractive = false,
                activeTransferCount = 0,
                isConnectingOrPunching = true
            )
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
    fun linkAddressSignatureNormalizesFiltersAndDeduplicatesAddresses() {
        val sig = KeepaliveAdvisor.linkAddressSignature(
            listOf(
                "fe80::1%wlan0",
                "FE80::ABCD",
                "::",
                "::1",
                "ff02::1",
                "fc00::1",
                "fd12:3456:789a::1",
                "::ffff:192.0.2.1",
                "127.0.0.1",
                "169.254.10.20",
                "192.168.1.5",
                "192.168.1.5",
                "2001:0DB8::1"
            )
        )
        assertEquals("v4:192.168.1.5,v6:2001:db8:0:0::/64", sig)
        assertFalse(sig.contains("fe80"))
        assertFalse(sig.contains("ff02"))
        assertFalse(sig.contains("fc00"))
        assertFalse(sig.contains("fd12"))
        assertFalse(sig.contains("ffff"))
        assertFalse(sig.contains("127.0.0.1"))
        assertFalse(sig.contains("::1"))
        assertFalse(sig.contains("169.254"))

        // Order, duplicates, zone-id/uppercase noise and expanded IPv6 forms are stable.
        val reordered = KeepaliveAdvisor.linkAddressSignature(
            listOf("2001:db8:0:0:0:0:0:1", "192.168.1.5", "[192.168.1.5]")
        )
        assertEquals(sig, reordered)

        assertEquals("", KeepaliveAdvisor.linkAddressSignature(null))
        assertEquals("", KeepaliveAdvisor.linkAddressSignature(emptyList()))
        assertEquals(
            "",
            KeepaliveAdvisor.linkAddressSignature(
                listOf("fe80::1", "::", "::1", "ff02::1", "fc00::1", "fd00::1", "::ffff:10.0.0.1", "127.0.0.1", "not-an-ip")
            )
        )
    }

    @Test
    fun linkAddressSignatureIgnoresIpv6TemporaryAddressChurnWithinSamePrefix() {
        val tempA = KeepaliveAdvisor.linkAddressSignature(
            listOf("192.168.1.5", "2001:db8:1234:5678:1111:2222:3333:4444")
        )
        val tempB = KeepaliveAdvisor.linkAddressSignature(
            listOf("192.168.1.5", "2001:db8:1234:5678:aaaa:bbbb:cccc:dddd")
        )
        val tempBoth = KeepaliveAdvisor.linkAddressSignature(
            listOf(
                "192.168.1.5",
                "2001:db8:1234:5678:1111:2222:3333:4444",
                "2001:db8:1234:5678:aaaa:bbbb:cccc:dddd"
            )
        )
        val differentPrefix = KeepaliveAdvisor.linkAddressSignature(
            listOf("192.168.1.5", "2001:db8:1234:5679:aaaa:bbbb:cccc:dddd")
        )
        val v4Only = KeepaliveAdvisor.linkAddressSignature(listOf("192.168.1.5"))

        assertEquals("v4:192.168.1.5,v6:2001:db8:1234:5678::/64", tempA)
        assertEquals(tempA, tempB)
        assertEquals(tempA, tempBoth)
        assertFalse(KeepaliveAdvisor.isMeaningfulAddressChange(tempA, tempB))
        assertFalse(KeepaliveAdvisor.isMeaningfulAddressChange(tempA, tempBoth))
        assertFalse(KeepaliveAdvisor.isMeaningfulAddressChange(tempBoth, tempB))

        // Changing /64 prefix or losing/gaining IPv6 must trigger a meaningful change.
        assertNotEquals(tempA, differentPrefix)
        assertTrue(KeepaliveAdvisor.isMeaningfulAddressChange(tempA, differentPrefix))
        assertTrue(KeepaliveAdvisor.isMeaningfulAddressChange(tempA, v4Only))
        assertTrue(KeepaliveAdvisor.isMeaningfulAddressChange(v4Only, tempA))
    }

    @Test
    fun linkAddressChangeDetectsAddressFamilyAppearanceDisappearanceAndIpChange() {
        val v4Only = KeepaliveAdvisor.linkAddressSignature(listOf("192.168.1.5"))
        val v4AndV6 = KeepaliveAdvisor.linkAddressSignature(listOf("192.168.1.5", "2001:db8::1"))
        val v4Renumbered = KeepaliveAdvisor.linkAddressSignature(listOf("192.168.1.6"))
        val cellular = KeepaliveAdvisor.linkAddressSignature(listOf("10.20.30.40", "2001:db8::9"))
        val v4WithLinkLocal = KeepaliveAdvisor.linkAddressSignature(
            listOf("192.168.1.5", "fe80::2", "169.254.1.2")
        )

        // First observation only records a baseline.
        assertFalse(KeepaliveAdvisor.isMeaningfulAddressChange(null, v4Only))
        assertFalse(KeepaliveAdvisor.isMeaningfulAddressChange("", v4Only))
        // Same routable address set with link-local churn is not a real change.
        assertFalse(KeepaliveAdvisor.isMeaningfulAddressChange(v4Only, v4Only))
        assertFalse(KeepaliveAdvisor.isMeaningfulAddressChange(v4Only, v4WithLinkLocal))
        // IPv6 appears / disappears on the same interface.
        assertTrue(KeepaliveAdvisor.isMeaningfulAddressChange(v4Only, v4AndV6))
        assertTrue(KeepaliveAdvisor.isMeaningfulAddressChange(v4AndV6, v4Only))
        // IPv4 renumbering.
        assertTrue(KeepaliveAdvisor.isMeaningfulAddressChange(v4Only, v4Renumbered))
        // Wi-Fi -> cellular address switch.
        assertTrue(KeepaliveAdvisor.isMeaningfulAddressChange(v4AndV6, cellular))
        // Empty follow-up is baseline noise, not a real family/IP change.
        assertFalse(KeepaliveAdvisor.isMeaningfulAddressChange(v4Only, ""))
    }

    @Test
    fun shouldSoftProbeOnAddressChangeOnlyWhenSamePhysicalNetworkAndActiveNonLanPeer() {
        assertTrue(
            KeepaliveAdvisor.shouldSoftProbeOnAddressChange(
                samePhysicalNetwork = true,
                hasActiveNonLanPeer = true
            )
        )
        assertFalse(
            KeepaliveAdvisor.shouldSoftProbeOnAddressChange(
                samePhysicalNetwork = true,
                hasActiveNonLanPeer = false
            )
        )
        assertFalse(
            KeepaliveAdvisor.shouldSoftProbeOnAddressChange(
                samePhysicalNetwork = false,
                hasActiveNonLanPeer = true
            )
        )
        assertFalse(
            KeepaliveAdvisor.shouldSoftProbeOnAddressChange(
                samePhysicalNetwork = false,
                hasActiveNonLanPeer = false
            )
        )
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
