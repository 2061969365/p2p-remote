package com.p2premote.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class VideoPreviewStartupTest {

    private fun readSource(relativePath: String): String {
        val candidates = listOf(
            File(relativePath),
            File("app/$relativePath"),
            File("../$relativePath")
        )
        val file = candidates.firstOrNull { it.exists() }
            ?: error("Could not locate $relativePath from ${File(".").absolutePath}")
        return file.readText(Charsets.UTF_8)
    }

    @Test
    fun tddHardwareDecoderPreferredOverFfmpegSoftwareExtension() {
        val src = readSource("src/main/java/com/p2premote/app/MediaAndDocPreview.kt")
        assertFalse(
            "ExoVideoPreviewPlayer must NOT use EXTENSION_RENDERER_MODE_PREFER (causes slow FFmpeg SW decode over HW MediaCodec)",
            src.contains("EXTENSION_RENDERER_MODE_PREFER")
        )
        assertTrue(
            "ExoVideoPreviewPlayer should use EXTENSION_RENDERER_MODE_ON (HW MediaCodec first, FFmpeg SW fallback)",
            src.contains("EXTENSION_RENDERER_MODE_ON")
        )
    }

    @Test
    fun tddVideoSeekUsesClosestSyncKeyframeSnapping() {
        val src = readSource("src/main/java/com/p2premote/app/MediaAndDocPreview.kt")
        assertTrue(
            "ExoVideoPreviewPlayer must configure SeekParameters.CLOSEST_SYNC so video+audio lock immediately on seek",
            src.contains("SeekParameters.CLOSEST_SYNC")
        )
    }

    @Test
    fun tddStreamUrlRememberTracksDirectChannelAndLocalApiUrl() {
        val src = readSource("src/main/java/com/p2premote/app/MainActivity.kt")
        val marker = "val streamUrl = remember("
        val start = src.indexOf(marker)
        assertTrue("streamUrl remember block should exist", start >= 0)
        val end = src.indexOf(") {", start)
        assertTrue("streamUrl remember keys block should close", end > start)
        val keysBlock = src.substring(start, end)
        assertTrue(
            "streamUrl remember keys must include activeChannel to switch to direct loopback immediately",
            keysBlock.contains("activeChannel")
        )
        assertTrue(
            "streamUrl remember keys must include status.localApiUrl to track ephemeral loopback port",
            keysBlock.contains("status.localApiUrl")
        )
    }

    @Test
    fun preferredFullscreenOrientationMatchesVideoAspectRatio() {
        assertEquals("landscape", preferredFullscreenOrientation(1920, 1080))
        assertEquals("landscape", preferredFullscreenOrientation(1080, 1080))
        assertEquals("landscape", preferredFullscreenOrientation(0, 0))
        assertEquals("portrait", preferredFullscreenOrientation(1080, 1920))
    }
}
