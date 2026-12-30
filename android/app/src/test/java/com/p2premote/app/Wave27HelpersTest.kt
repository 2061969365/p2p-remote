package com.p2premote.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class Wave27HelpersTest {

    @Test
    fun normalizePathForComparisonHandlesTrailingSlashesAndRoots() {
        assertEquals("", normalizePathForComparison(null))
        assertEquals("", normalizePathForComparison(""))
        assertEquals("", normalizePathForComparison("   "))
        assertEquals("/", normalizePathForComparison("/"))
        assertEquals("/", normalizePathForComparison("///"))
        assertEquals("/home/user/Photos", normalizePathForComparison("/home/user/Photos/"))
        assertEquals("/home/user/Photos", normalizePathForComparison("/home/user/Photos"))
        assertEquals("C:\\Users\\Alice\\Desktop", normalizePathForComparison("C:\\Users\\Alice\\Desktop\\"))
        assertEquals("C:\\Users\\Alice\\Desktop", normalizePathForComparison("C:\\Users\\Alice\\Desktop"))
        assertEquals(
            normalizePathForComparison("C:\\"),
            normalizePathForComparison("C:")
        )
    }

    @Test
    fun normalizePortEndpointInputValidatesBarePortsAndHostPorts() {
        assertEquals("127.0.0.1:8080", BindUriParser.normalizePortEndpointInput("8080"))
        assertEquals("127.0.0.1:1", BindUriParser.normalizePortEndpointInput(" 1 "))
        assertEquals("127.0.0.1:65535", BindUriParser.normalizePortEndpointInput("65535"))
        assertEquals("127.0.0.1:8080", BindUriParser.normalizePortEndpointInput("127.0.0.1:8080"))
        assertEquals("192.168.1.5:80", BindUriParser.normalizePortEndpointInput("192.168.1.5:80"))
        assertEquals("[::1]:8080", BindUriParser.normalizePortEndpointInput("[::1]:8080"))

        assertNull(BindUriParser.normalizePortEndpointInput(""))
        assertNull(BindUriParser.normalizePortEndpointInput("0"))
        assertNull(BindUriParser.normalizePortEndpointInput("65536"))
        assertNull(BindUriParser.normalizePortEndpointInput("-80"))
        assertNull(BindUriParser.normalizePortEndpointInput("abc"))
        assertNull(BindUriParser.normalizePortEndpointInput("127.0.0.1:"))
        assertNull(BindUriParser.normalizePortEndpointInput(":8080"))
        assertNull(BindUriParser.normalizePortEndpointInput("127.0.0.1:99999"))
        assertNull(BindUriParser.normalizePortEndpointInput("::1:8080"))
        assertNull(BindUriParser.normalizePortEndpointInput("127.0.0.1: 8080"))
    }

    @Test
    fun customPortMappingUpsertToggleDeleteAndConflictDetection() {
        val initial = NetworkConfig(
            mode = "port_forward",
            allowRelay = true,
            portMappings = emptyList()
        )
        val rule1 = PortMappingRule(
            id = "custom-web",
            name = "Web UI",
            sourceDeviceId = "android-1",
            targetDeviceId = "win-host-a",
            proto = "tcp",
            listenAddr = "8080",
            targetAddr = "8080",
            enabled = true
        )
        val added = BindUriParser.upsertCustomPortMapping(initial, rule1).getOrThrow()
        assertFalse(added.allowRelay)
        assertEquals(1, added.portMappings.size)
        assertEquals("127.0.0.1:8080", added.portMappings[0].listenAddr)
        assertEquals("127.0.0.1:8080", added.portMappings[0].targetAddr)

        // Conflicting TCP listen on same sourceDeviceId must fail
        val conflictRule = PortMappingRule(
            id = "custom-conflict",
            name = "Other Web",
            sourceDeviceId = "android-1",
            targetDeviceId = "win-host-a",
            proto = "tcp",
            listenAddr = "127.0.0.1:8080",
            targetAddr = "127.0.0.1:9090",
            enabled = true
        )
        assertTrue(BindUriParser.upsertCustomPortMapping(added, conflictRule).isFailure)

        // Same port on UDP is allowed
        val udpRule = conflictRule.copy(id = "custom-udp", proto = "udp")
        val withUdp = BindUriParser.upsertCustomPortMapping(added, udpRule).getOrThrow()
        assertEquals(2, withUdp.portMappings.size)

        // Toggle off, then toggle back on
        val disabled = BindUriParser.togglePortMappingEnabled(withUdp, "custom-web", false).getOrThrow()
        assertFalse(disabled.portMappings.first { it.id == "custom-web" }.enabled)
        assertFalse(disabled.allowRelay)

        // Now adding conflictRule succeeds while custom-web is disabled
        val withAlt = BindUriParser.upsertCustomPortMapping(disabled, conflictRule).getOrThrow()
        // Re-enabling custom-web now conflicts with custom-conflict
        assertTrue(BindUriParser.togglePortMappingEnabled(withAlt, "custom-web", true).isFailure)

        // Delete removes rule and preserves allowRelay = false
        val afterDelete = BindUriParser.deletePortMapping(withAlt, "custom-conflict")
        assertFalse(afterDelete.allowRelay)
        assertTrue(afterDelete.portMappings.none { it.id == "custom-conflict" })
        // Now custom-web can be re-enabled cleanly
        val reenabled = BindUriParser.togglePortMappingEnabled(afterDelete, "custom-web", true).getOrThrow()
        assertTrue(reenabled.portMappings.first { it.id == "custom-web" }.enabled)
    }

    @Test
    fun parseStatusExtractsTunActiveIpAndError() {
        val json = """
            {
              "state": "connected",
              "enable_tun": true,
              "tun_attached": true,
              "tun_active": true,
              "tun_ip": "10.3.2.5",
              "tun_error": null
            }
        """.trimIndent()
        val status = P2pJsonParser.parseStatus(json)
        assertTrue(status.tunActive)
        assertEquals("10.3.2.5", status.tunIp)
        assertNull(status.tunError)

        val errJson = """
            {
              "state": "connected",
              "tun_active": false,
              "tun_ip": null,
              "tun_error": "permission denied"
            }
        """.trimIndent()
        val errStatus = P2pJsonParser.parseStatus(errJson)
        assertFalse(errStatus.tunActive)
        assertNull(errStatus.tunIp)
        assertEquals("permission denied", errStatus.tunError)
    }

    @Test
    fun parseIpv4CidrRouteMasksHostBitsAndRejectsInvalid() {
        assertEquals("10.3.2.0" to 24, parseIpv4CidrRoute("10.3.2.15/24"))
        assertEquals("192.168.0.0" to 16, parseIpv4CidrRoute("192.168.12.34/16"))
        assertEquals("10.88.0.2" to 32, parseIpv4CidrRoute("10.88.0.2/32"))
        assertNull(parseIpv4CidrRoute("10.3.2.0"))
        assertNull(parseIpv4CidrRoute("10.3.2.0/0"))
        assertNull(parseIpv4CidrRoute("10.3.2.0/33"))
        assertNull(parseIpv4CidrRoute("999.0.0.1/24"))
        assertNull(parseIpv4CidrRoute("not-a-cidr"))
    }

    @Test
    fun normalizeVirtualIpv4StripsPrefixAndWhitespace() {
        assertEquals("10.3.2.4", normalizeVirtualIpv4("10.3.2.4/24"))
        assertEquals("10.88.0.2", normalizeVirtualIpv4(" 10.88.0.2 "))
        assertEquals("10.3.2.4", normalizeVirtualIpv4(" 10.3.2.4 / 24 "))
        assertEquals("10.3.2.4", normalizeVirtualIpv4("10.3.2.4"))
        assertEquals("", normalizeVirtualIpv4("   "))
        assertEquals("", normalizeVirtualIpv4("/24"))
    }
}
