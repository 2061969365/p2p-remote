package com.p2premote.app

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
}
