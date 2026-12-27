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
    fun configJsonDefaultsToZeroRelayAndNoVpn() {
        val cfg = P2pConfig(
            pskB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            peerAddr = "10.0.2.2:41000",
            forwards = P2pPresets.sunshineMoonlight().map { it.toForwardSpec() },
            udpFecK = 4
        )
        val obj = JSONObject(cfg.toJson())
        assertFalse(obj.getBoolean("allow_relay"))
        assertFalse(obj.getBoolean("enable_tun"))
        assertEquals(4, obj.getInt("udp_fec_k"))
        assertEquals(9, obj.getJSONArray("forwards").length())
    }

    @Test
    fun sunshinePresetContainsExpectedPorts() {
        val specs = P2pPresets.sunshineMoonlight().map { it.toForwardSpec() }
        assertTrue(specs.contains("tcp:47989=127.0.0.1:47989"))
        assertTrue(specs.contains("udp:47998=127.0.0.1:47998"))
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
    fun switchSunshineTargetReplacesAllSevenRulesAndForbidsRelay() {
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
                    id = "sunshine-tcp-47984",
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
        assertEquals(7, androidSunshine.size)
        assertTrue(androidSunshine.all { it.targetDeviceId == "win-host-b" && it.enabled })
        assertEquals("win-host-b", BindUriParser.activeSunshineTarget(switched, "android-1"))

        // Custom RDP rule preserved
        assertTrue(switched.portMappings.any { it.id == "custom-rdp" && it.targetDeviceId == "win-host-a" })
        // Other client's Sunshine rule preserved
        assertTrue(switched.portMappings.any { it.sourceDeviceId == "laptop-2" && it.targetDeviceId == "win-host-a" })

        // Verify serialized JSON contract
        val serialized = JSONObject(switched.toJson())
        assertFalse(serialized.getBoolean("allow_relay"))
        assertEquals(9, serialized.getJSONArray("port_mappings").length())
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
        assertEquals(4, net.udpFecK)
        assertEquals(1, net.members.size)
    }
}
