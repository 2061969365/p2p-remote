package com.p2premote.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AbiUpdateSelectionTest {

    @Test
    fun normalizeSupportedAbiAcceptsOnlyAllowedAbis() {
        assertEquals("arm64-v8a", normalizeSupportedAbi("arm64-v8a"))
        assertEquals("armeabi-v7a", normalizeSupportedAbi(" ARMEABI-V7A "))
        assertEquals("x86_64", normalizeSupportedAbi("x86_64"))
        assertNull(normalizeSupportedAbi("mips"))
        assertNull(normalizeSupportedAbi("../etc"))
        assertNull(normalizeSupportedAbi(null))
    }

    @Test
    fun selectAbiUpdateTargetPrefersMatchingAbiUrlAndSha256() {
        val target = selectAbiUpdateTarget(
            preferredAbi = "armeabi-v7a",
            defaultDownloadUrl = "/api/v1/releases/android/latest.apk",
            defaultSha256 = "fallback-sha",
            abiDownloads = mapOf(
                "arm64-v8a" to "/api/v1/releases/android/latest.apk?abi=arm64-v8a",
                "armeabi-v7a" to "/api/v1/releases/android/latest.apk?abi=armeabi-v7a"
            ),
            abiSha256 = mapOf(
                "arm64-v8a" to "sha-arm64",
                "armeabi-v7a" to "sha-armv7"
            )
        )

        assertEquals("/api/v1/releases/android/latest.apk?abi=armeabi-v7a", target.downloadUrl)
        assertEquals("sha-armv7", target.sha256)
    }

    @Test
    fun selectAbiUpdateTargetFallsBackToTopLevelWhenAbiMissingOrUnknown() {
        val missingAbi = selectAbiUpdateTarget(
            preferredAbi = "x86_64",
            defaultDownloadUrl = "/api/v1/releases/android/latest.apk",
            defaultSha256 = "fallback-sha",
            abiDownloads = mapOf("arm64-v8a" to "/api/v1/releases/android/latest.apk?abi=arm64-v8a"),
            abiSha256 = mapOf("arm64-v8a" to "sha-arm64")
        )
        assertEquals("/api/v1/releases/android/latest.apk", missingAbi.downloadUrl)
        assertEquals("fallback-sha", missingAbi.sha256)

        val unknownAbi = selectAbiUpdateTarget(
            preferredAbi = "riscv64",
            defaultDownloadUrl = "https://example.com/latest.apk",
            defaultSha256 = "default-sha",
            abiDownloads = mapOf("arm64-v8a" to "https://example.com/arm64.apk"),
            abiSha256 = mapOf("arm64-v8a" to "sha-arm64")
        )
        assertEquals("https://example.com/latest.apk", unknownAbi.downloadUrl)
        assertEquals("default-sha", unknownAbi.sha256)
    }

    @Test
    fun selectGithubApkAssetUrlPrefersMatchingAbiSuffixAndFallsBack() {
        val assets = listOf(
            "SHA256SUMS.txt" to "https://example.com/SHA256SUMS.txt",
            "p2p-remote-android-arm64-v8a.apk" to "https://example.com/arm64.apk",
            "p2p-remote-android-armeabi-v7a.apk" to "https://example.com/armv7.apk",
            "p2p-remote-android-x86_64.apk" to "https://example.com/x86_64.apk"
        )

        assertEquals(
            "https://example.com/armv7.apk",
            selectGithubApkAssetUrl("armeabi-v7a", assets)
        )
        assertEquals(
            "https://example.com/x86_64.apk",
            selectGithubApkAssetUrl("x86_64", assets)
        )
        assertEquals(
            "https://example.com/arm64.apk",
            selectGithubApkAssetUrl("unknown-abi", assets)
        )
    }
}
