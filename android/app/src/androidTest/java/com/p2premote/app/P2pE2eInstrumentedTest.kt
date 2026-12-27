package com.p2premote.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.security.MessageDigest

/**
 * Emulator E2E instrumented test running against host `10.0.2.2` when
 * instrumentation arguments `peer_addr` and `psk_b64` are supplied.
 */
@RunWith(AndroidJUnit4::class)
class P2pE2eInstrumentedTest {

    @Test
    fun nativeLibraryLoadsAndLifecycleWorks() {
        val version = P2pNative.nativeVersion()
        assertTrue("nativeVersion must be non-empty", version.isNotBlank())

        val cfg = P2pConfig(
            pskB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            allowRelay = false,
            enableTun = false
        )
        val handle = P2pNative.nativeCreate(cfg.toJson())
        assertNotEquals("nativeCreate must return valid handle", 0L, handle)
        try {
            assertEquals(P2pNative.ERR_OK, P2pNative.nativeStart(handle))
            val status = P2pJsonParser.parseStatus(P2pNative.nativeStatusJson(handle))
            assertFalse(status.allowRelay)
            assertTrue(status.hasPsk)
            assertEquals(P2pNative.ERR_OK, P2pNative.nativeStop(handle))
        } finally {
            P2pNative.nativeDestroy(handle)
        }
    }

    @Test
    fun directTunnelFileAndPowerDryRunAgainstHost() {
        val args = InstrumentationRegistry.getArguments()
        val peerAddr = args.getString("peer_addr") ?: return
        val pskB64 = args.getString("psk_b64") ?: return
        val remoteDir = args.getString("remote_dir") ?: "/tmp"

        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val srcFile = File(context.cacheDir, "android_e2e_src.bin")
        val dstFile = File(context.cacheDir, "android_e2e_dst.bin")
        val payload = ByteArray(128 * 1024) { i -> ((i * 17 + 3) and 0xFF).toByte() }
        srcFile.writeBytes(payload)
        val expectedSha = sha256Hex(payload)

        val cfg = P2pConfig(
            pskB64 = pskB64,
            peerAddr = peerAddr,
            allowRelay = false,
            enableTun = false
        )
        val handle = P2pNative.nativeCreate(cfg.toJson())
        assertNotEquals(0L, handle)
        try {
            assertEquals(P2pNative.ERR_OK, P2pNative.nativeStart(handle))

            val remoteFile = "$remoteDir/android_e2e.bin"
            val up = P2pJsonParser.parseTransfer(
                P2pNative.nativeFsUpload(handle, srcFile.absolutePath, remoteFile)
            )
            assertTrue(up.ok)
            assertEquals(expectedSha, up.sha256)

            val dl = P2pJsonParser.parseTransfer(
                P2pNative.nativeFsDownload(handle, remoteFile, dstFile.absolutePath)
            )
            assertTrue(dl.ok)
            assertEquals(expectedSha, dl.sha256)
            assertEquals(expectedSha, sha256Hex(dstFile.readBytes()))

            val power = P2pJsonParser.parsePowerResult(
                P2pNative.nativePowerAction(handle, "reboot", 5, "ok")
            )
            assertTrue(power.accepted)
            assertTrue(power.dryRun)
            assertTrue(power.executedCommand.contains("shutdown"))

            assertEquals(P2pNative.ERR_OK, P2pNative.nativeStop(handle))
        } finally {
            P2pNative.nativeDestroy(handle)
            srcFile.delete()
            dstFile.delete()
        }
    }

    private fun sha256Hex(bytes: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
        return digest.joinToString("") { "%02x".format(it) }
    }
}
