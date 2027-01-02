package com.p2premote.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class FriendlyMessagesTest {

    @Test
    fun tokenFingerprintMasksTokenAndShortTokens() {
        val fingerprint = UserFacingMessages.tokenFingerprint("deadbeef01234567")
        assertEquals("••••4567", fingerprint)
        assertFalse(fingerprint.contains("deadbeef"))
        assertEquals("••••", UserFacingMessages.tokenFingerprint("abc"))
        assertEquals("（空）", UserFacingMessages.tokenFingerprint("  "))
    }

    @Test
    fun powerMessagesAreChineseAndActionable() {
        val dry = UserFacingMessages.describePowerResult(
            "重启",
            PowerResult(
                accepted = true,
                dryRun = true,
                executedCommand = "shutdown /r /t 5",
                message = "dry-run only"
            )
        )
        assertTrue(dry.isError)
        assertTrue(dry.text.contains("演练"))
        assertTrue(dry.text.contains("没有真正执行"))
        assertTrue(dry.text.contains("关闭演练模式"))
        assertFalse(dry.text.contains("dry_run"))

        val real = UserFacingMessages.describePowerResult(
            "关机",
            PowerResult(
                accepted = true,
                dryRun = false,
                executedCommand = "shutdown /s /t 5",
                message = "executed"
            )
        )
        assertFalse(real.isError)
        assertTrue(real.text.contains("已发送关机"))
        assertTrue(real.text.contains("Linux"))

        val disabled = UserFacingMessages.describePowerRejection(
            "重启",
            "power control is disabled by policy",
            9
        )
        assertTrue(disabled.isError)
        assertTrue(disabled.text.contains("禁用远程电源"))
        assertTrue(disabled.text.contains("启用远程电源"))

        val noPeer = UserFacingMessages.describePowerRejection(
            "重启",
            "peer 'host-b' is not connected",
            8
        )
        assertTrue(noPeer.text.contains("直连"))
        assertTrue(noPeer.text.contains("下一步"))
        assertFalse(noPeer.text.contains("peer"))
    }

    @Test
    fun phaseDetailNeverLeaksEnglishInternalText() {
        val samples = listOf(
            "no usable peer endpoints",
            "preparing responder candidates",
            "IPv4 hole punch failed (no bidirectional confirmation)",
            "Happy-Eyeballs race failed: all paths failed",
            "punching IPv4 (3 candidates)",
            "probing IPv6 [2001:db8::1]:41000",
            "handshake timeout"
        )
        for (sample in samples) {
            val translated = UserFacingMessages.phaseDetailToChinese(sample, isPunching = true)
            assertTrue("expected Chinese for $sample", translated.any { it.code >= 0x4E00 })
            assertFalse("raw leaked for $sample", translated.contains(sample))
        }
        val unavailable = UserFacingMessages.phaseDetailToChinese("no usable peer endpoints", isPunching = false)
        assertTrue(unavailable.contains("下一步"))
        assertEquals("", UserFacingMessages.phaseDetailToChinese("", isPunching = false))
    }

    @Test
    fun lastErrorAndTransferErrorsAreFriendly() {
        assertTrue(UserFacingMessages.lastErrorToChinese("HTTP 401 unauthorized")!!.contains("Token"))
        assertTrue(UserFacingMessages.lastErrorToChinese("connection refused")!!.contains("连接被拒绝"))
        assertNull(UserFacingMessages.lastErrorToChinese(" "))

        val byCode = UserFacingMessages.transferErrorToChinese(null, P2pNative.ERR_NOT_STARTED)
        assertTrue(byCode.contains("直连隧道未启动"))
        val byRaw = UserFacingMessages.transferErrorToChinese("peer 'host-b' is not connected", 8)
        assertTrue(byRaw.contains("直连"))
        assertFalse(byRaw.contains("not connected"))
        val noSpace = UserFacingMessages.transferErrorToChinese("No space left on device", null)
        assertTrue(noSpace.contains("存储空间不足"))

        assertEquals("Token 无效", UserFacingMessages.failureToChinese("Token 无效"))
        assertTrue(
            UserFacingMessages.failureToChinese("Failed to connect to /127.0.0.1:18080")
                .contains("无法连接目标服务")
        )
        assertTrue(UserFacingMessages.failureToChinese(null).contains("未知错误"))
        assertTrue(UserFacingMessages.failureToChinese("java.net.ConnectException").contains("无法连接目标服务"))
    }

    @Test
    fun natTypeLabelsAreChinese() {
        assertTrue(UserFacingMessages.natTypeLabel("cone").contains("锥型"))
        assertTrue(UserFacingMessages.natTypeLabel("LinearSymmeric").contains("线性对称"))
        assertTrue(UserFacingMessages.natTypeLabel("RandomSymmetric").contains("随机对称"))
        assertEquals("-", UserFacingMessages.natTypeLabel(" "))
        assertEquals("等待主机上线", UserFacingMessages.connectionStateLabel("awaiting_peer"))
        assertEquals("已连接", UserFacingMessages.connectionStateLabel("CONNECTED"))
        assertEquals("未连接", UserFacingMessages.connectionStateLabel("unknown_state"))
    }

    @Test
    fun cloudflareHttp413MapsToClearChineseMessage() {
        val expected = "应急通道单次上传超限（Cloudflare 免费版上限 100 MB），建议切换直连通道或直连域名上传"
        assertEquals(expected, UserFacingMessages.transferErrorToChinese("HTTP 413: Payload Too Large", null))
        assertEquals(expected, UserFacingMessages.transferErrorToChinese("Request Entity Too Large", null))
        assertEquals(expected, UserFacingMessages.lastErrorToChinese("HTTP 413"))
    }
}
