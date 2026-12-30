package com.p2premote.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HostVirtualIpResolutionTest {

    @Test
    fun prefersHostVirtualIpAndStripsPrefix() {
        val host = DeviceItem(
            deviceId = "host-1",
            name = "Desktop",
            os = "windows",
            virtualIp = " 10.3.2.10/24 "
        )
        val config = NetworkConfig(
            members = listOf(
                MemberConfigItem(deviceId = "host-1", name = "Desktop", virtualIp = "10.3.2.99/24")
            )
        )

        assertEquals("10.3.2.10", resolveHostVirtualIp(host, config))
    }

    @Test
    fun fallsBackToNetworkConfigMemberVirtualIpWhenHostVirtualIpIsNullOrBlank() {
        val config = NetworkConfig(
            members = listOf(
                MemberConfigItem(deviceId = "host-1", name = "Desktop", virtualIp = " 10.3.2.20/24 "),
                MemberConfigItem(deviceId = "host-2", name = "Linux", virtualIp = "10.3.2.21")
            )
        )

        val hostNull = DeviceItem(deviceId = "host-1", name = "Desktop", os = "windows", virtualIp = null)
        val hostBlank = DeviceItem(deviceId = "host-2", name = "Linux", os = "linux", virtualIp = "   ")
        val hostPrefixOnly = DeviceItem(deviceId = "host-1", name = "Desktop", os = "windows", virtualIp = " /24 ")

        assertEquals("10.3.2.20", resolveHostVirtualIp(hostNull, config))
        assertEquals("10.3.2.21", resolveHostVirtualIp(hostBlank, config))
        assertEquals("10.3.2.20", resolveHostVirtualIp(hostPrefixOnly, config))
    }

    @Test
    fun returnsNullWhenNeitherHostNorMemberHasNonBlankVirtualIp() {
        val config = NetworkConfig(
            members = listOf(
                MemberConfigItem(deviceId = "host-1", name = "Desktop", virtualIp = "  "),
                MemberConfigItem(deviceId = "host-2", name = "Linux", virtualIp = "/24")
            )
        )

        assertNull(resolveHostVirtualIp(DeviceItem(deviceId = "host-1", name = "Desktop", os = "windows"), config))
        assertNull(resolveHostVirtualIp(DeviceItem(deviceId = "host-2", name = "Linux", os = "linux"), config))
        assertNull(resolveHostVirtualIp(DeviceItem(deviceId = "host-3", name = "Unknown", os = "linux"), config))
    }
}
