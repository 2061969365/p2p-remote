package com.p2premote.app

import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.BufferedInputStream
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.URLDecoder
import java.util.concurrent.CopyOnWriteArrayList

class WaveDTrack3Test {

    @Test
    fun resolveUniqueFileNameHandlesAllCollisionCases() {
        assertEquals("photo.jpg", resolveUniqueFileName(emptySet(), "photo.jpg"))
        assertEquals("photo.jpg", resolveUniqueFileName(setOf("other.jpg"), "photo.jpg"))

        assertEquals(
            "photo (1).jpg",
            resolveUniqueFileName(setOf("photo.jpg"), "photo.jpg")
        )
        assertEquals(
            "photo (3).jpg",
            resolveUniqueFileName(setOf("photo.jpg", "photo (1).jpg", "photo (2).jpg"), "photo.jpg")
        )
        // Case-insensitive collision guard (safe for Windows hosts)
        assertEquals(
            "photo (1).jpg",
            resolveUniqueFileName(setOf("PHOTO.JPG"), "photo.jpg")
        )
        // No extension
        assertEquals(
            "README (1)",
            resolveUniqueFileName(setOf("README"), "README")
        )
        // Dotfile without extension
        assertEquals(
            ".env (1)",
            resolveUniqueFileName(setOf(".env"), ".env")
        )
        // Multi-dot filename
        assertEquals(
            "archive.tar (1).gz",
            resolveUniqueFileName(setOf("archive.tar.gz"), "archive.tar.gz")
        )
    }

    @Test
    fun inferMimeTypeFromFileNameReturnsAccurateMimeTypes() {
        assertEquals("image/jpeg", inferMimeTypeFromFileName("vacation.JPG"))
        assertEquals("image/png", inferMimeTypeFromFileName("screenshot.png"))
        assertEquals("image/webp", inferMimeTypeFromFileName("sticker.webp"))
        assertEquals("video/mp4", inferMimeTypeFromFileName("clip.mp4"))
        assertEquals("video/x-matroska", inferMimeTypeFromFileName("movie.mkv"))
        assertEquals("video/mp2t", inferMimeTypeFromFileName("broadcast.ts"))
        assertEquals("audio/mpeg", inferMimeTypeFromFileName("track.mp3"))
        assertEquals("application/pdf", inferMimeTypeFromFileName("manual.pdf"))
        assertEquals(
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            inferMimeTypeFromFileName("report.docx")
        )
        assertEquals(
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            inferMimeTypeFromFileName("budget.xlsx")
        )
        assertEquals("text/plain", inferMimeTypeFromFileName("notes.txt"))
        assertEquals("application/zip", inferMimeTypeFromFileName("bundle.zip"))
        assertEquals("application/vnd.android.package-archive", inferMimeTypeFromFileName("app.apk"))
        assertEquals("application/octet-stream", inferMimeTypeFromFileName("unknown.custombin"))
        assertEquals("application/octet-stream", inferMimeTypeFromFileName("README"))
    }

    @Test
    fun videoResumeBoundaryLogicAndPruningRespectExactThresholds() {
        // Key format
        assertEquals(
            "win-1|D:\\Movies\\demo.mp4|1048576|1700000000",
            buildVideoResumeKey("win-1", "D:\\Movies\\demo.mp4", 1_048_576L, 1_700_000_000L)
        )

        val oneMinute = 60_000L
        // <= 5s must NOT resume
        assertFalse(shouldResumeVideoPosition(0L, oneMinute))
        assertFalse(shouldResumeVideoPosition(5_000L, oneMinute))
        // > 5s and < duration - 10s MUST resume
        assertTrue(shouldResumeVideoPosition(5_001L, oneMinute))
        assertTrue(shouldResumeVideoPosition(30_000L, oneMinute))
        assertTrue(shouldResumeVideoPosition(49_999L, oneMinute))
        // >= duration - 10s must NOT resume
        assertFalse(shouldResumeVideoPosition(50_000L, oneMinute))
        assertFalse(shouldResumeVideoPosition(58_000L, oneMinute))
        // Very short clip (<= 15s) never has a valid resume window
        assertFalse(shouldResumeVideoPosition(6_000L, 15_000L))
        assertFalse(shouldResumeVideoPosition(6_000L, 0L))

        // Clear rule within 10s of end
        assertFalse(shouldClearVideoResumePosition(49_999L, oneMinute))
        assertTrue(shouldClearVideoResumePosition(50_000L, oneMinute))
        assertTrue(shouldClearVideoResumePosition(60_000L, oneMinute))
        assertFalse(shouldClearVideoResumePosition(10_000L, 0L))

        // Pruning bounds map to 50 newest entries
        val map = LinkedHashMap<String, Pair<Long, Long>>()
        for (i in 1..65) {
            map["video-$i"] = (i * 1000L) to (i * 100L)
        }
        val pruned = pruneVideoResumeEntries(map, VIDEO_RESUME_MAX_ENTRIES)
        assertEquals(50, pruned.size)
        assertFalse(pruned.containsKey("video-1"))
        assertFalse(pruned.containsKey("video-15"))
        assertTrue(pruned.containsKey("video-16"))
        assertTrue(pruned.containsKey("video-65"))
    }

    @Test
    fun plainDirectBlockedReasonReturnsJargonFreeChineseGuidance() {
        val vpnMsg = UserFacingMessages.plainDirectBlockedReason(
            phaseDetail = "",
            natType = "",
            isThirdPartyVpnActive = true,
            isPunching = false
        )
        assertTrue(vpnMsg.contains("VPN"))

        val symMsg = UserFacingMessages.plainDirectBlockedReason(
            phaseDetail = "",
            natType = "symmetric",
            isThirdPartyVpnActive = false,
            isPunching = false
        )
        assertTrue(symMsg.contains("路由器") || symMsg.contains("网络"))

        val fwMsg = UserFacingMessages.plainDirectBlockedReason(
            phaseDetail = "handshake timeout",
            natType = "cone",
            isThirdPartyVpnActive = false,
            isPunching = false
        )
        assertTrue(fwMsg.contains("防火墙"))
    }

    @Test
    fun proxyFsUploadFileUsesChunkedProtocolAboveThresholdAndReassemblesPayload() = runBlocking {
        val payload = ByteArray(10_000) { idx -> ((idx * 31) and 0xFF).toByte() }
        val receivedChunks = ByteArrayOutputStream()
        val seenOffsets = mutableListOf<Long>()

        val server = BodyCaptureHttpServer { req ->
            when (req.path) {
                "/api/v1/proxy-fs/upload-init" -> {
                    val obj = JSONObject(String(req.body, Charsets.UTF_8))
                    assertEquals("win-host", obj.getString("device"))
                    assertEquals("D:\\Uploads\\big.bin", obj.getString("path"))
                    assertEquals(payload.size.toLong(), obj.getLong("total_size"))
                    200 to """{"ok":true,"upload_id":"up-12345","chunk_size":4096}"""
                }
                "/api/v1/proxy-fs/upload-chunk" -> {
                    assertEquals("up-12345", req.query["upload_id"])
                    assertEquals("win-host", req.query["device"])
                    val offset = req.query["offset"]?.toLong() ?: -1L
                    seenOffsets.add(offset)
                    receivedChunks.write(req.body)
                    200 to """{"ok":true,"received_bytes":${offset + req.body.size}}"""
                }
                "/api/v1/proxy-fs/upload-finish" -> {
                    val obj = JSONObject(String(req.body, Charsets.UTF_8))
                    assertEquals("win-host", obj.getString("device"))
                    assertEquals("up-12345", obj.getString("upload_id"))
                    200 to """{"ok":true,"path":"D:\\Uploads\\big.bin","bytes_written":${payload.size},"sha256":"abc123chunkedsha"}"""
                }
                else -> 404 to """{"error":"unexpected path ${req.path}"}"""
            }
        }
        try {
            val res = ControllerClient.proxyFsUploadFile(
                controllerUrl = server.baseUrl,
                token = "chunk-token",
                deviceId = "win-host",
                remotePath = "D:\\Uploads\\big.bin",
                inputStream = ByteArrayInputStream(payload),
                totalBytes = payload.size.toLong(),
                chunkedThresholdBytes = 4096L
            )
            assertTrue("Expected chunked upload success, got: ${res.exceptionOrNull()}", res.isSuccess)
            assertEquals("abc123chunkedsha", res.getOrThrow())
            assertEquals(listOf(0L, 4096L, 8192L), seenOffsets)
            assertArrayEquals(payload, receivedChunks.toByteArray())
            assertEquals(
                listOf(
                    "/api/v1/proxy-fs/upload-init",
                    "/api/v1/proxy-fs/upload-chunk",
                    "/api/v1/proxy-fs/upload-chunk",
                    "/api/v1/proxy-fs/upload-chunk",
                    "/api/v1/proxy-fs/upload-finish"
                ),
                server.requests.map { it.path }
            )
            assertTrue(server.requests.all { it.authorization == "Bearer chunk-token" })
        } finally {
            server.close()
        }
    }

    @Test
    fun proxyFsUploadFileFallsBackToLegacyOnlyWhenUploadInitReturns404() = runBlocking {
        val payload = ByteArray(6_000) { idx -> (idx and 0x7F).toByte() }
        var legacyReceived: ByteArray? = null

        val server = BodyCaptureHttpServer { req ->
            when (req.path) {
                "/api/v1/proxy-fs/upload-init" -> 404 to """{"error":"not found"}"""
                "/api/v1/proxy-fs/upload" -> {
                    legacyReceived = req.body
                    200 to """{"ok":true,"sha256":"legacyfallbacksha"}"""
                }
                else -> 500 to """{"error":"unexpected"}"""
            }
        }
        try {
            val res = ControllerClient.proxyFsUploadFile(
                controllerUrl = server.baseUrl,
                token = "fallback-tok",
                deviceId = "win-host",
                remotePath = "D:\\Uploads\\fallback.bin",
                inputStream = ByteArrayInputStream(payload),
                totalBytes = payload.size.toLong(),
                chunkedThresholdBytes = 2048L
            )
            assertTrue("Expected legacy fallback success, got: ${res.exceptionOrNull()}", res.isSuccess)
            assertEquals("legacyfallbacksha", res.getOrThrow())
            assertArrayEquals(payload, legacyReceived)
            assertEquals(
                listOf("/api/v1/proxy-fs/upload-init", "/api/v1/proxy-fs/upload"),
                server.requests.map { it.path }
            )
        } finally {
            server.close()
        }
    }

    @Test
    fun proxyFsUploadFileAbortsChunkSessionOnMidUploadFailure() = runBlocking {
        val payload = ByteArray(10_000) { 0x42 }
        var chunkCallCount = 0

        val server = BodyCaptureHttpServer { req ->
            when (req.path) {
                "/api/v1/proxy-fs/upload-init" ->
                    200 to """{"ok":true,"upload_id":"up-abort-99","chunk_size":4096}"""
                "/api/v1/proxy-fs/upload-chunk" -> {
                    chunkCallCount += 1
                    if (chunkCallCount == 2) {
                        502 to """{"error":"peer disconnected"}"""
                    } else {
                        200 to """{"ok":true,"received_bytes":4096}"""
                    }
                }
                "/api/v1/proxy-fs/upload-abort" -> {
                    val obj = JSONObject(String(req.body, Charsets.UTF_8))
                    assertEquals("up-abort-99", obj.getString("upload_id"))
                    200 to """{"ok":true}"""
                }
                else -> 404 to """{"error":"unexpected"}"""
            }
        }
        try {
            val res = ControllerClient.proxyFsUploadFile(
                controllerUrl = server.baseUrl,
                token = "abort-tok",
                deviceId = "win-host",
                remotePath = "D:\\Uploads\\fail.bin",
                inputStream = ByteArrayInputStream(payload),
                totalBytes = payload.size.toLong(),
                chunkedThresholdBytes = 2048L
            )
            assertTrue("Expected failure on 502 chunk response", res.isFailure)
            assertEquals(
                listOf(
                    "/api/v1/proxy-fs/upload-init",
                    "/api/v1/proxy-fs/upload-chunk",
                    "/api/v1/proxy-fs/upload-chunk",
                    "/api/v1/proxy-fs/upload-abort"
                ),
                server.requests.map { it.path }
            )
        } finally {
            server.close()
        }
    }

    private data class CapturedRequest(
        val method: String,
        val path: String,
        val query: Map<String, String>,
        val authorization: String,
        val body: ByteArray
    )

    private class BodyCaptureHttpServer(
        private val respond: (CapturedRequest) -> Pair<Int, String>
    ) : AutoCloseable {

        private val serverSocket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        private val recorded = CopyOnWriteArrayList<CapturedRequest>()

        @Volatile
        private var running = true

        val baseUrl: String get() = "http://127.0.0.1:${serverSocket.localPort}"
        val requests: List<CapturedRequest> get() = recorded.toList()

        private val worker = Thread({ acceptLoop() }, "wave-d-track3-test-server").apply {
            isDaemon = true
            start()
        }

        private fun acceptLoop() {
            while (running) {
                try {
                    serverSocket.accept().use(::handle)
                } catch (_: Exception) {
                    if (!running) return
                }
            }
        }

        private fun handle(socket: java.net.Socket) {
            socket.soTimeout = 5_000
            val input = BufferedInputStream(socket.getInputStream())
            val requestLine = readLine(input) ?: return
            val parts = requestLine.split(" ")
            if (parts.size < 3) return
            val method = parts[0]
            val target = parts[1]
            val rawPath = target.substringBefore('?')
            val rawQuery = target.substringAfter('?', "")
            val queryMap = LinkedHashMap<String, String>()
            if (rawQuery.isNotEmpty()) {
                rawQuery.split('&').forEach { kv ->
                    if (kv.isNotEmpty()) {
                        val k = URLDecoder.decode(kv.substringBefore('='), "UTF-8")
                        val v = URLDecoder.decode(kv.substringAfter('=', ""), "UTF-8")
                        queryMap[k] = v
                    }
                }
            }
            val headers = mutableMapOf<String, String>()
            while (true) {
                val line = readLine(input) ?: break
                if (line.isEmpty()) break
                val sep = line.indexOf(':')
                if (sep > 0) {
                    headers[line.substring(0, sep).trim().lowercase()] = line.substring(sep + 1).trim()
                }
            }
            val bodyOut = ByteArrayOutputStream()
            val isChunked = headers["transfer-encoding"]?.contains("chunked", ignoreCase = true) == true
            if (isChunked) {
                while (true) {
                    val sizeLine = readLine(input)?.trim()?.substringBefore(';') ?: break
                    val chunkSize = sizeLine.toIntOrNull(16) ?: break
                    if (chunkSize == 0) {
                        readLine(input)
                        break
                    }
                    val buf = ByteArray(chunkSize)
                    var readTotal = 0
                    while (readTotal < chunkSize) {
                        val r = input.read(buf, readTotal, chunkSize - readTotal)
                        if (r < 0) break
                        readTotal += r
                    }
                    bodyOut.write(buf, 0, readTotal)
                    readLine(input)
                }
            } else {
                val contentLength = headers["content-length"]?.toIntOrNull() ?: 0
                if (contentLength > 0) {
                    val buf = ByteArray(contentLength)
                    var readTotal = 0
                    while (readTotal < contentLength) {
                        val r = input.read(buf, readTotal, contentLength - readTotal)
                        if (r < 0) break
                        readTotal += r
                    }
                    bodyOut.write(buf, 0, readTotal)
                }
            }
            val req = CapturedRequest(
                method = method,
                path = URLDecoder.decode(rawPath, "UTF-8"),
                query = queryMap,
                authorization = headers["authorization"].orEmpty(),
                body = bodyOut.toByteArray()
            )
            recorded.add(req)
            val (status, respBody) = respond(req)
            val respBytes = respBody.toByteArray(Charsets.UTF_8)
            val reason = when (status) {
                200 -> "OK"
                404 -> "Not Found"
                502 -> "Bad Gateway"
                else -> "Response"
            }
            val respHeader = buildString {
                append("HTTP/1.1 ").append(status).append(' ').append(reason).append("\r\n")
                append("Content-Type: application/json\r\n")
                append("Content-Length: ").append(respBytes.size).append("\r\n")
                append("Connection: close\r\n\r\n")
            }
            val out = socket.getOutputStream()
            out.write(respHeader.toByteArray(Charsets.UTF_8))
            out.write(respBytes)
            out.flush()
        }

        private fun readLine(input: BufferedInputStream): String? {
            val sb = StringBuilder()
            while (true) {
                val b = input.read()
                if (b < 0) return if (sb.isEmpty()) null else sb.toString()
                if (b == '\n'.code) {
                    if (sb.endsWith("\r")) sb.setLength(sb.length - 1)
                    return sb.toString()
                }
                sb.append(b.toChar())
            }
        }

        override fun close() {
            running = false
            runCatching { serverSocket.close() }
            runCatching { worker.join(1_000) }
        }
    }
}
