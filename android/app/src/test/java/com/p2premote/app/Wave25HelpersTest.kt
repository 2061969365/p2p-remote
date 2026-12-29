package com.p2premote.app

import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.io.BufferedInputStream
import java.net.InetAddress
import java.net.ServerSocket

class Wave25HelpersTest {

    @Before
    fun setUp() {
        TransferManager.resetForTests()
    }

    @After
    fun tearDown() {
        TransferManager.resetForTests()
    }

    @Test
    fun durationAndEtaHelpersFormatAccurately() {
        assertEquals("00:00", TransferManager.formatDurationShort(-500L))
        assertEquals("00:08", TransferManager.formatDurationShort(8_000L))
        assertEquals("01:05", TransferManager.formatDurationShort(65_000L))
        assertEquals("1:01:01", TransferManager.formatDurationShort(3_661_000L))

        assertEquals("12.4s", TransferManager.formatElapsedShort(12_400L))
        assertEquals("01:15", TransferManager.formatElapsedShort(75_000L))

        assertNull(TransferManager.computeEtaMs(0L, 0L, 1_000L))
        assertNull(TransferManager.computeEtaMs(500L, 1_000L, 0L))
        assertNull(TransferManager.computeEtaMs(1_000L, 1_000L, 500L))
        assertEquals(9_000L, TransferManager.computeEtaMs(10_000L, 100_000L, 10_000L))
    }

    @Test
    fun completedTransferRecordsFinishedAtAndElapsedSummary() {
        val start = System.currentTimeMillis() - 2_000L
        TransferManager.add(
            TransferRecord(
                id = "wave25-t1",
                hostId = "h1",
                hostName = "PC",
                fileName = "movie.mp4",
                direction = "down",
                status = TransferStatus.RUNNING,
                totalBytes = 20L * 1024L * 1024L,
                bytesDone = 20L * 1024L * 1024L,
                startedAtMs = start
            )
        )
        assertTrue(TransferManager.update("wave25-t1", TransferStatus.COMPLETED, "", 100, ""))
        val rec = TransferManager.transfers.value.single()
        assertEquals(TransferStatus.COMPLETED, rec.status)
        assertNotNull(rec.finishedAtMs)
        assertTrue(rec.detail.contains("耗时"))
        assertTrue(rec.detail.contains("均速"))
    }

    @Test
    fun fileSortAndFilterKeepFoldersGroupedAndMatchQueries() {
        val entries = listOf(
            FileEntry("zeta.mp4", "/zeta.mp4", isDir = false, size = 500L, modifiedUnix = 100L, readonly = false),
            FileEntry("Alpha", "/Alpha", isDir = true, size = 0L, modifiedUnix = 200L, readonly = false),
            FileEntry("beta.pdf", "/beta.pdf", isDir = false, size = 1200L, modifiedUnix = 300L, readonly = false),
            FileEntry("photo.jpg", "/photo.jpg", isDir = false, size = 300L, modifiedUnix = 150L, readonly = false),
            FileEntry("song.flac", "/song.flac", isDir = false, size = 800L, modifiedUnix = 250L, readonly = false),
            FileEntry("archive.zip", "/archive.zip", isDir = false, size = 900L, modifiedUnix = 50L, readonly = false),
            FileEntry("BetaDir", "/BetaDir", isDir = true, size = 0L, modifiedUnix = 50L, readonly = false)
        )

        // Category classification
        assertEquals(FileTypeFilter.DIR, classifyFileFilterCategory(entries[1]))
        assertEquals(FileTypeFilter.VIDEO, classifyFileFilterCategory(entries[0]))
        assertEquals(FileTypeFilter.DOC, classifyFileFilterCategory(entries[2]))
        assertEquals(FileTypeFilter.IMAGE, classifyFileFilterCategory(entries[3]))
        assertEquals(FileTypeFilter.AUDIO, classifyFileFilterCategory(entries[4]))
        assertEquals(FileTypeFilter.OTHER, classifyFileFilterCategory(entries[5]))

        // Sort by SIZE descending: folders stay first!
        val bySizeDesc = filterAndSortFileEntries(entries, FileTypeFilter.ALL, "", FileSortField.SIZE, ascending = false)
        assertTrue(bySizeDesc[0].isDir)
        assertTrue(bySizeDesc[1].isDir)
        assertEquals("beta.pdf", bySizeDesc[2].name)
        assertEquals("archive.zip", bySizeDesc[3].name)
        assertEquals("photo.jpg", bySizeDesc.last().name)

        // Sort by MODIFIED descending: folders first, sorted by modified desc
        val byModDesc = filterAndSortFileEntries(entries, FileTypeFilter.ALL, "", FileSortField.MODIFIED, ascending = false)
        assertEquals("Alpha", byModDesc[0].name)
        assertEquals("BetaDir", byModDesc[1].name)
        assertEquals("beta.pdf", byModDesc[2].name)

        // Filter by VIDEO
        val videos = filterAndSortFileEntries(entries, FileTypeFilter.VIDEO, "", FileSortField.NAME, ascending = true)
        assertEquals(listOf("zeta.mp4"), videos.map { it.name })

        // Search query (case-insensitive)
        val searched = filterAndSortFileEntries(entries, FileTypeFilter.ALL, "BETA", FileSortField.NAME, ascending = true)
        assertEquals(listOf("BetaDir", "beta.pdf"), searched.map { it.name })
    }

    @Test
    fun versionComparisonHandlesVersionCodeAndSemverTags() {
        assertTrue(isNewerAppVersion(25, "0.2.5", 26, "0.2.6"))
        assertFalse(isNewerAppVersion(25, "0.2.5", 25, "0.2.5"))
        assertFalse(isNewerAppVersion(25, "0.2.5", 24, "0.2.4"))

        // GitHub fallback has remoteCode = 0 -> semver comparison
        assertTrue(isNewerAppVersion(25, "0.2.5", 0, "v0.2.6"))
        assertTrue(isNewerAppVersion(25, "0.2.5", 0, "0.3.0"))
        assertTrue(isNewerAppVersion(25, "0.2.5", 0, "1.0.0"))
        assertFalse(isNewerAppVersion(25, "0.2.5", 0, "v0.2.5"))
        assertFalse(isNewerAppVersion(25, "0.2.5", 0, "v0.2.4"))
    }

    @Test
    fun checkAppUpdatePrefersControllerAndFallsBackToGithub() = runBlocking {
        val controllerServer = LocalMockServer { _, path ->
            if (path == "/api/v1/app/version") {
                200 to """{"available":true,"version_code":26,"version_name":"0.2.6","download_url":"/dl/app.apk","sha256":"abc123","changelog":"Bug fixes"}"""
            } else {
                404 to "{}"
            }
        }
        try {
            val res = ControllerClient.checkAppUpdate(controllerServer.baseUrl, "tok")
            assertTrue(res.isSuccess)
            val info = res.getOrThrow()
            assertTrue(info.available)
            assertEquals(26, info.versionCode)
            assertEquals("0.2.6", info.versionName)
            assertEquals("${controllerServer.baseUrl}/dl/app.apk", info.downloadUrl)
            assertEquals("controller", info.source)
        } finally {
            controllerServer.close()
        }

        val fallbackController = LocalMockServer { _, _ -> 404 to "{}" }
        val githubMock = LocalMockServer { _, _ ->
            200 to """{"tag_name":"v0.2.7","body":"Release notes","assets":[{"name":"p2p-remote-0.2.7.apk","browser_download_url":"https://example.com/app.apk"}]}"""
        }
        try {
            val res = ControllerClient.checkAppUpdate(
                controllerUrl = fallbackController.baseUrl,
                token = "tok",
                githubFallbackUrl = "${githubMock.baseUrl}/releases/latest"
            )
            assertTrue(res.isSuccess)
            val info = res.getOrThrow()
            assertTrue(info.available)
            assertEquals("0.2.7", info.versionName)
            assertEquals("https://example.com/app.apk", info.downloadUrl)
            assertEquals("github", info.source)
        } finally {
            fallbackController.close()
            githubMock.close()
        }
    }

    private class LocalMockServer(
        private val respond: (method: String, path: String) -> Pair<Int, String>
    ) : AutoCloseable {
        private val socket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        @Volatile
        private var running = true
        val baseUrl: String get() = "http://127.0.0.1:${socket.localPort}"

        private val worker = Thread({
            while (running) {
                try {
                    socket.accept().use { client ->
                        val input = BufferedInputStream(client.getInputStream())
                        val headerBytes = ArrayList<Byte>()
                        var prev = -1
                        while (true) {
                            val b = input.read()
                            if (b < 0) break
                            headerBytes.add(b.toByte())
                            val size = headerBytes.size
                            if (size >= 4 &&
                                headerBytes[size - 4] == '\r'.code.toByte() &&
                                headerBytes[size - 3] == '\n'.code.toByte() &&
                                headerBytes[size - 2] == '\r'.code.toByte() &&
                                headerBytes[size - 1] == '\n'.code.toByte()
                            ) {
                                break
                            }
                            prev = b
                        }
                        val reqLine = String(headerBytes.toByteArray(), Charsets.UTF_8)
                            .lineSequence()
                            .firstOrNull()
                            .orEmpty()
                        val parts = reqLine.split(' ')
                        val method = parts.getOrElse(0) { "GET" }
                        val path = parts.getOrElse(1) { "/" }
                        val (code, body) = respond(method, path)
                        val bodyBytes = body.toByteArray(Charsets.UTF_8)
                        val resp = "HTTP/1.1 $code OK\r\nContent-Type: application/json\r\nContent-Length: ${bodyBytes.size}\r\nConnection: close\r\n\r\n"
                        client.getOutputStream().apply {
                            write(resp.toByteArray(Charsets.UTF_8))
                            write(bodyBytes)
                            flush()
                        }
                    }
                } catch (_: Exception) {
                    if (!running) return@Thread
                }
            }
        }, "wave25-mock-server").apply {
            isDaemon = true
            start()
        }

        override fun close() {
            running = false
            runCatching { socket.close() }
            runCatching { worker.join(500) }
        }
    }
}
