package com.p2premote.app

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class P2pModelsTest {

    @Test
    fun configJsonDefaultsToZeroRelayNoVpnAndFsEnabled() {
        val cfg = P2pConfig(
            pskB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            peerAddr = "10.0.2.2:41000",
            forwards = P2pPresets.sunshineMoonlight().map { it.toForwardSpec() },
            udpFecK = 4
        )
        val obj = JSONObject(cfg.toJson())
        assertFalse(obj.getBoolean("allow_relay"))
        assertFalse(obj.getBoolean("enable_tun"))
        assertTrue(obj.getBoolean("fs_enabled"))
        assertEquals(0, obj.getJSONArray("fs_allowed_roots").length())
        assertEquals(4, obj.getInt("udp_fec_k"))
        assertEquals(9, obj.getJSONArray("forwards").length())

        val customFs = P2pConfig(
            pskB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            fsEnabled = false,
            fsAllowedRoots = listOf("/sdcard/Download", "/sdcard/DCIM")
        )
        val customObj = JSONObject(customFs.toJson())
        assertFalse(customObj.getBoolean("fs_enabled"))
        val roots = customObj.getJSONArray("fs_allowed_roots")
        assertEquals(2, roots.length())
        assertEquals("/sdcard/Download", roots.getString(0))
        assertEquals("/sdcard/DCIM", roots.getString(1))
    }

    @Test
    fun sunshinePresetContainsAllNinePortsAndSourceScopedIds() {
        val specs = P2pPresets.sunshineMoonlight().map { it.toForwardSpec() }
        val expectedSpecs = listOf(
            "tcp:47984=127.0.0.1:47984",
            "tcp:47989=127.0.0.1:47989",
            "tcp:47990=127.0.0.1:47990",
            "tcp:48010=127.0.0.1:48010",
            "udp:47998=127.0.0.1:47998",
            "udp:47999=127.0.0.1:47999",
            "udp:48000=127.0.0.1:48000",
            "udp:48002=127.0.0.1:48002",
            "udp:48010=127.0.0.1:48010"
        )
        assertEquals(9, specs.size)
        expectedSpecs.forEach { assertTrue("Missing preset $it", specs.contains(it)) }

        val rules = BindUriParser.sunshinePresetRules("android-1", "win-host-a")
        assertEquals(9, rules.size)
        assertTrue(rules.all { it.id == "sunshine-android-1-${it.proto}-${it.listenAddr.substringAfter(':')}" })
        assertTrue(rules.any { it.proto == "udp" && it.listenAddr == "127.0.0.1:48002" })
        assertTrue(rules.any { it.proto == "udp" && it.listenAddr == "127.0.0.1:48010" })
    }

    @Test
    fun parseStatusExtractsMetricsWithoutSecrets() {
        val json = """
            {
              "version": "0.1.0",
              "state": "connected",
              "role": "initiator",
              "peer_addr": "[::1]:42000",
              "local_addr": "[::1]:51000",
              "has_psk": true,
              "has_master_token": true,
              "allow_relay": false,
              "enable_tun": false,
              "tun_attached": false,
              "rpc_connected": true,
              "forwards_count": 2,
              "udp_fec_k": 4,
              "tunnel_stats": {
                "established": true,
                "rtt_ms": 12.5,
                "current_rto_ms": 65.0,
                "tx_bytes": 1024,
                "rx_bytes": 2048,
                "retransmits": 1,
                "udp_fec_sent": 40,
                "udp_fec_recovered": 2
              }
            }
        """.trimIndent()
        val status = P2pJsonParser.parseStatus(json)
        assertEquals("connected", status.state)
        assertFalse(status.allowRelay)
        assertEquals(12.5, status.stats?.rttMs ?: -1.0, 0.001)
        assertEquals(2L, status.stats?.udpFecRecovered)
    }

    @Test
    fun parseFileListAndPowerResult() {
        val files = P2pJsonParser.parseFileList(
            """[{"name":"demo.bin","path":"/tmp/demo.bin","is_dir":false,"size":128,"modified_unix":100,"readonly":false}]"""
        )
        assertEquals(1, files.size)
        assertEquals("demo.bin", files[0].name)

        val power = P2pJsonParser.parsePowerResult(
            """{"accepted":true,"dry_run":true,"executed_command":"shutdown -r +1","message":"dry run"}"""
        )
        assertTrue(power.accepted)
        assertTrue(power.dryRun)
        assertEquals("shutdown -r +1", power.executedCommand)
    }

    @Test
    fun bindUriParserAcceptsValidDeepLinkAndJson() {
        val uri = "p2p-remote://bind?controller=https%3A%2F%2Fctrl.example.com%3A8443%2F&token=deadbeef01234567"
        val parsedUri = BindUriParser.parse(uri)
        assertNotNull(parsedUri)
        assertEquals("https://ctrl.example.com:8443", parsedUri!!.controllerUrl)
        assertEquals("deadbeef01234567", parsedUri.token)

        val json = """{"controller_url":"http://192.168.1.10:8080/","token":"tok_abc123"}"""
        val parsedJson = BindUriParser.parse(json)
        assertNotNull(parsedJson)
        assertEquals("http://192.168.1.10:8080", parsedJson!!.controllerUrl)
        assertEquals("tok_abc123", parsedJson.token)
        assertNull(parsedJson.fallbackControllerUrl)
    }

    @Test
    fun bindUriParserParsesOptionalFallbackControllerUrlSafely() {
        val uriWithFallback =
            "p2p-remote://bind?controller=https%3A%2F%2Fdirect.example.com%2F&token=tok123&fallback=https%3A%2F%2Fcf.example.com%2F"
        val parsed = BindUriParser.parse(uriWithFallback)
        assertNotNull(parsed)
        assertEquals("https://direct.example.com", parsed!!.controllerUrl)
        assertEquals("tok123", parsed.token)
        assertEquals("https://cf.example.com", parsed.fallbackControllerUrl)

        val jsonWithFallback =
            """{"controller_url":"https://direct.example.com/","token":"tok123","fallback_controller_url":"https://cf.example.com/"}"""
        val parsedJson = BindUriParser.parse(jsonWithFallback)
        assertNotNull(parsedJson)
        assertEquals("https://cf.example.com", parsedJson!!.fallbackControllerUrl)

        // Unsafe or identical fallback is dropped cleanly without breaking primary bind.
        val uriUnsafeFallback =
            "p2p-remote://bind?controller=https%3A%2F%2Fdirect.example.com&token=tok123&fallback=javascript:alert(1)"
        val parsedUnsafe = BindUriParser.parse(uriUnsafeFallback)
        assertNotNull(parsedUnsafe)
        assertNull(parsedUnsafe!!.fallbackControllerUrl)

        val uriDuplicateFallback =
            "p2p-remote://bind?controller=https%3A%2F%2Fdirect.example.com&token=tok123&fallback=https%3A%2F%2Fdirect.example.com%2F"
        val parsedDup = BindUriParser.parse(uriDuplicateFallback)
        assertNotNull(parsedDup)
        assertNull(parsedDup!!.fallbackControllerUrl)

        // P2pConfig serializes fallback_controller_urls into FfiConfig JSON
        val cfg = P2pConfig(
            pskB64 = "",
            signalingUrl = "https://direct.example.com",
            fallbackControllerUrls = listOf("https://cf.example.com/", "https://cf.example.com"),
            masterToken = "tok123"
        )
        val cfgObj = JSONObject(cfg.toJson())
        val fbArr = cfgObj.getJSONArray("fallback_controller_urls")
        assertEquals(1, fbArr.length())
        assertEquals("https://cf.example.com", fbArr.getString(0))
    }

    @Test
    fun bindUriParserRejectsMalformedAndUnsafeInputs() {
        assertNull(BindUriParser.parse(""))
        assertNull(BindUriParser.parse("p2p-remote://other?controller=https://a.com&token=123"))
        assertNull(BindUriParser.parse("p2p-remote://bind?controller=https://a.com"))
        assertNull(BindUriParser.parse("p2p-remote://bind?token=123"))
        assertNull(BindUriParser.parse("p2p-remote://bind?controller=ftp://a.com&token=123"))
        assertNull(BindUriParser.parse("p2p-remote://bind?controller=javascript:alert(1)&token=123"))
        assertNull(BindUriParser.parse("p2p-remote://bind?controller=http://&token=123"))
        assertNull(BindUriParser.parse("""{"controller_url":"https://a.com","token":""}"""))
        assertNull(BindUriParser.parse("""{"controller_url":"ftp://a.com","token":"abc"}"""))
        assertNull(BindUriParser.parse("{not-json"))
    }

    @Test
    fun switchSunshineTargetReplacesAllNineRulesAndForbidsRelay() {
        val initialRules = BindUriParser.sunshinePresetRules("android-1", "win-host-a") +
            listOf(
                PortMappingRule(
                    id = "custom-rdp",
                    name = "RDP",
                    preset = null,
                    sourceDeviceId = "android-1",
                    targetDeviceId = "win-host-a",
                    proto = "tcp",
                    listenAddr = "127.0.0.1:3389",
                    targetAddr = "127.0.0.1:3389",
                    enabled = true
                ),
                PortMappingRule(
                    id = "sunshine-laptop-2-tcp-47984",
                    name = "Other Client Sunshine",
                    preset = "sunshine",
                    sourceDeviceId = "laptop-2",
                    targetDeviceId = "win-host-a",
                    proto = "tcp",
                    listenAddr = "127.0.0.1:47984",
                    targetAddr = "127.0.0.1:47984",
                    enabled = true
                )
            )
        val initial = NetworkConfig(
            mode = "port_forward",
            allowRelay = true,
            portMappings = initialRules
        )

        val switched = BindUriParser.switchSunshineTarget(initial, "android-1", "win-host-b")
        assertFalse(switched.allowRelay)

        val androidSunshine = switched.portMappings.filter {
            it.sourceDeviceId == "android-1" && it.preset == "sunshine"
        }
        assertEquals(9, androidSunshine.size)
        assertTrue(androidSunshine.all { it.targetDeviceId == "win-host-b" && it.enabled })
        assertTrue(androidSunshine.all { it.id.startsWith("sunshine-android-1-") })
        assertEquals("win-host-b", BindUriParser.activeSunshineTarget(switched, "android-1"))
        assertEquals("win-host-a", BindUriParser.activeSunshineTarget(switched, "laptop-2"))

        // Custom RDP rule preserved
        assertTrue(switched.portMappings.any { it.id == "custom-rdp" && it.targetDeviceId == "win-host-a" })
        // Other client's Sunshine rule preserved
        assertTrue(switched.portMappings.any { it.sourceDeviceId == "laptop-2" && it.targetDeviceId == "win-host-a" })

        // Verify serialized JSON contract
        val serialized = JSONObject(switched.toJson())
        assertFalse(serialized.getBoolean("allow_relay"))
        assertEquals(11, serialized.getJSONArray("port_mappings").length())
    }

    @Test
    fun activeSunshineTargetDoesNotFallbackAcrossDevices() {
        val otherDeviceOnly = NetworkConfig(
            portMappings = BindUriParser.sunshinePresetRules("laptop-2", "win-host-a")
        )
        assertEquals("win-host-a", BindUriParser.activeSunshineTarget(otherDeviceOnly, "laptop-2"))
        assertNull(BindUriParser.activeSunshineTarget(otherDeviceOnly, "android-1"))
        assertNull(BindUriParser.activeSunshineTarget(otherDeviceOnly, ""))
    }

    @Test
    fun parseDevicesLinksAndNetworkMatchesRustSchema() {
        val devicesJson = """
            [
              {
                "device_id": "win-desk-01",
                "name": "Gaming PC",
                "os": "windows",
                "arch": "x86_64",
                "version": "0.1.0",
                "online": true,
                "nat_type": "cone",
                "port_step": 0,
                "ipv4_candidates": ["203.0.113.10:41000"],
                "ipv6_candidates": ["[2001:db8::1]:41000"],
                "virtual_ip": "10.3.2.10",
                "last_seen_unix": 1700000000,
                "capabilities": {"file_manager": true, "power_control": true, "tun_supported": true}
              }
            ]
        """.trimIndent()
        val devices = P2pJsonParser.parseDevices(devicesJson)
        assertEquals(1, devices.size)
        assertEquals("win-desk-01", devices[0].deviceId)
        assertTrue(devices[0].online)
        assertTrue(devices[0].isWindows)
        assertEquals("[2001:db8::1]:41000", devices[0].preferredPeerAddr)

        val linksJson = """
            [
              {
                "from_device_id": "android-1",
                "to_device_id": "win-desk-01",
                "state": "connected",
                "path_kind": "direct_ipv6",
                "peer_endpoint": "[2001:db8::1]:41000",
                "rtt_ms": 14.2,
                "loss_pct": 0.1,
                "tx_bytes": 4096,
                "rx_bytes": 8192,
                "retransmits": 0,
                "udp_fec_sent": 120,
                "udp_fec_recovered": 3,
                "updated_at_unix": 1700000001
              }
            ]
        """.trimIndent()
        val links = P2pJsonParser.parseLinks(linksJson)
        assertEquals(1, links.size)
        assertTrue(links[0].isIpv6)
        assertTrue(links[0].isConnected)
        assertEquals(14.2, links[0].rttMs, 0.001)

        val networkJson = """
            {
              "mode": "port_forward",
              "virtual_cidr": "10.3.2.0/24",
              "transport_pref": "ipv6_first",
              "udp_fec_k": 4,
              "dense_large_step_window": 256,
              "allow_relay": false,
              "members": [{"device_id":"win-desk-01","name":"Gaming PC","virtual_ip":"10.3.2.10","shared_routes":[],"role_hint":"host"}],
              "port_mappings": [],
              "updated_at_unix": 1700000002
            }
        """.trimIndent()
        val net = P2pJsonParser.parseNetwork(networkJson)
        assertEquals("port_forward", net.mode)
        assertFalse(net.allowRelay)
        assertFalse(net.allowFileProxy)
        assertEquals(4, net.udpFecK)
        assertEquals(1, net.members.size)
    }

    @Test
    fun allowFileProxyDefaultsFalseAndRoundTripsWhileRelayStaysFalse() {
        val omittedJson = """
            {
              "mode": "port_forward",
              "allow_relay": false,
              "members": [],
              "port_mappings": []
            }
        """.trimIndent()
        val parsedDefault = P2pJsonParser.parseNetwork(omittedJson)
        assertFalse(parsedDefault.allowFileProxy)
        assertFalse(parsedDefault.allowRelay)

        val enabledJson = """
            {
              "mode": "port_forward",
              "allow_relay": false,
              "allow_file_proxy": true,
              "members": [],
              "port_mappings": []
            }
        """.trimIndent()
        val parsedEnabled = P2pJsonParser.parseNetwork(enabledJson)
        assertTrue(parsedEnabled.allowFileProxy)
        assertFalse(parsedEnabled.allowRelay)

        val serialized = JSONObject(parsedEnabled.toJson())
        assertTrue(serialized.getBoolean("allow_file_proxy"))
        assertFalse(serialized.getBoolean("allow_relay"))
    }

    @Test
    fun parseStatusExtractsControllerConnectedAndConnectedPeers() {
        val json = """
            {
              "version": "0.1.0",
              "state": "connected",
              "controller_connected": true,
              "connected_peers": ["win-desk-01", "linux-box-02"]
            }
        """.trimIndent()
        val status = P2pJsonParser.parseStatus(json)
        assertTrue(status.controllerConnected)
        assertEquals(listOf("win-desk-01", "linux-box-02"), status.connectedPeers)

        val minimal = P2pJsonParser.parseStatus("""{"state":"disconnected"}""")
        assertFalse(minimal.controllerConnected)
        assertTrue(minimal.connectedPeers.isEmpty())
    }

    @Test
    fun switchSunshineTargetEnsuresSourceAndTargetMembersWithoutDuplicates() {
        val initial = NetworkConfig(
            mode = "port_forward",
            allowRelay = true,
            allowFileProxy = true,
            members = listOf(
                MemberConfigItem(deviceId = "android-1", name = "My Phone", roleHint = "client")
            ),
            portMappings = emptyList()
        )
        val switched = BindUriParser.switchSunshineTarget(initial, "android-1", "win-host-b")
        assertFalse(switched.allowRelay)
        assertTrue(switched.allowFileProxy)
        assertEquals(2, switched.members.size)
        assertEquals(1, switched.members.count { it.deviceId == "android-1" })
        assertEquals("My Phone", switched.members.first { it.deviceId == "android-1" }.name)
        assertEquals(1, switched.members.count { it.deviceId == "win-host-b" })
        assertEquals("win-host-b", BindUriParser.activeSunshineTarget(switched, "android-1"))
    }

    @Test
    fun parseStatusLinksAndPerPeerConnectionCheck() {
        val json = """
            {
              "version": "0.1.0",
              "state": "connected",
              "controller_connected": true,
              "connected_peers": ["win-host-a"],
              "links": [
                {
                  "peer_device_id": "win-host-a",
                  "state": "connected",
                  "path_kind": "direct_ipv6",
                  "rtt_ms": 11.4,
                  "peer_addr": "[2001:db8::1]:41000",
                  "local_addr": "[::]:51000"
                },
                {
                  "peer_device_id": "win-host-b",
                  "state": "connecting",
                  "path_kind": "direct_ipv4",
                  "rtt_ms": null,
                  "peer_addr": null,
                  "local_addr": null
                }
              ]
            }
        """.trimIndent()
        val status = P2pJsonParser.parseStatus(json)
        assertEquals(2, status.links.size)
        assertTrue(status.isPeerConnected("win-host-a"))
        assertFalse(status.isPeerConnected("win-host-b"))
        assertFalse(status.isPeerConnected("unknown-host"))
        assertFalse(status.isPeerConnected(""))
        assertEquals(11.4, status.links[0].rttMs ?: -1.0, 0.001)
        assertNull(status.links[1].rttMs)
    }

    @Test
    fun ensureMemberRegisteredAssignsUnusedVirtualIpAndPreservesExisting() {
        val initial = NetworkConfig(
            virtualCidr = "10.3.2.0/24",
            allowRelay = true,
            members = listOf(
                MemberConfigItem(deviceId = "host-1", name = "PC", virtualIp = "10.3.2.2", roleHint = "host"),
                MemberConfigItem(deviceId = "host-2", name = "Linux", virtualIp = "10.3.2.3", roleHint = "host")
            )
        )
        val registered = BindUriParser.ensureMemberRegistered(initial, "android-9", "Pixel 9", "client")
        assertFalse(registered.allowRelay)
        assertEquals(3, registered.members.size)
        val mobile = registered.members.first { it.deviceId == "android-9" }
        assertEquals("Pixel 9", mobile.name)
        assertEquals("10.3.2.4", mobile.virtualIp)
        assertEquals("client", mobile.roleHint)

        // Calling again must not duplicate the member.
        val idempotent = BindUriParser.ensureMemberRegistered(registered, "android-9", "Other Name", "client")
        assertEquals(3, idempotent.members.size)
        assertEquals("10.3.2.4", idempotent.members.first { it.deviceId == "android-9" }.virtualIp)
    }

    @Test
    fun parseTransferAndPowerErrors() {
        val trErr = P2pJsonParser.parseTransfer("""{"ok":false,"error_code":8,"error":"peer 'host-b' is not connected"}""")
        assertFalse(trErr.ok)
        assertEquals(8, trErr.errorCode)
        assertEquals("peer 'host-b' is not connected", trErr.error)

        val pwrErr = P2pJsonParser.parsePowerResult("""{"ok":false,"error_code":9,"error":"explicit peer_device_id is required"}""")
        assertFalse(pwrErr.accepted)
        assertEquals(9, pwrErr.errorCode)
        assertEquals("explicit peer_device_id is required", pwrErr.error)
    }

    @Test
    fun statusLinkAndLinkItemRecognizePunchingPhasesAndDetails() {
        val punchingStates = listOf(
            "discovering",
            "probing",
            "punching",
            "punching_lan",
            "punching_ipv6",
            "punching_ipv4",
            "handshaking"
        )
        val linksJson = punchingStates.mapIndexed { idx, state ->
            """
            {
              "peer_device_id": "peer-$idx",
              "state": "$state",
              "path_kind": "punch_ipv4",
              "phase_detail": "attempt ${idx + 1} UDP punch",
              "attempt_count": ${idx + 1},
              "rtt_ms": null,
              "peer_addr": "203.0.113.10:41000",
              "local_addr": "0.0.0.0:51000"
            }
            """.trimIndent()
        }.joinToString(",")
        val status = P2pJsonParser.parseStatus(
            """
            {
              "state": "awaiting_peer",
              "controller_connected": true,
              "links": [
                $linksJson,
                {
                  "peer_device_id": "peer-ok",
                  "state": "connected",
                  "path_kind": "direct_lan",
                  "phase_detail": "established",
                  "attempt_count": 2,
                  "rtt_ms": 1.8
                },
                {
                  "peer_device_id": "peer-down",
                  "state": "disconnected",
                  "path_kind": "unknown"
                }
              ]
            }
            """.trimIndent()
        )
        assertEquals(9, status.links.size)
        for (i in punchingStates.indices) {
            val link = status.links[i]
            assertTrue("Expected isPunching=true for ${link.state}", link.isPunching)
            assertFalse("Expected isConnected=false for ${link.state}", link.isConnected)
            assertEquals("punch_ipv4", link.pathKind)
            assertEquals("attempt ${i + 1} UDP punch", link.phaseDetail)
            assertEquals(i + 1, link.attemptCount)
        }
        val okLink = status.links[7]
        assertTrue(okLink.isConnected)
        assertFalse(okLink.isPunching)
        assertEquals("direct_lan", okLink.pathKind)
        assertEquals("established", okLink.phaseDetail)
        assertEquals(2, okLink.attemptCount)

        val downLink = status.links[8]
        assertFalse(downLink.isConnected)
        assertFalse(downLink.isPunching)
        assertEquals("", downLink.phaseDetail)
        assertEquals(0, downLink.attemptCount)

        val linkItems = P2pJsonParser.parseLinks(
            """
            [
              {
                "from_device_id": "android-1",
                "to_device_id": "win-desk-01",
                "state": "punching_ipv6",
                "path_kind": "direct_ipv6",
                "peer_endpoint": "[2001:db8::1]:41000",
                "rtt_ms": 0.0,
                "loss_pct": 0.0,
                "tx_bytes": 0,
                "rx_bytes": 0,
                "retransmits": 0,
                "udp_fec_sent": 0,
                "udp_fec_recovered": 0,
                "updated_at_unix": 1700000005,
                "phase_detail": "probing v6",
                "attempt_count": 3
              }
            ]
            """.trimIndent()
        )
        assertEquals(1, linkItems.size)
        assertTrue(linkItems[0].isPunching)
        assertFalse(linkItems[0].isConnected)
        assertEquals("probing v6", linkItems[0].phaseDetail)
        assertEquals(3, linkItems[0].attemptCount)
    }
}
