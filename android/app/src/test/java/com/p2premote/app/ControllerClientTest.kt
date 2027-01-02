package com.p2premote.app

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.BufferedInputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.URLDecoder
import java.util.concurrent.CopyOnWriteArrayList

class ControllerClientTest {

    private data class RecordedRequest(
        val method: String,
        val path: String,
        val rawPath: String,
        val authorization: String
    )

    @Test
    fun pruneOfflineDevicesPostsPruneEndpointAndParsesDeletedCount() = runBlocking {
        val server = TinyHttpServer { _, _ ->
            200 to """{"ok":true,"deleted":["dev-1","dev-2"],"deleted_count":2}"""
        }
        try {
            val result = ControllerClient.pruneOfflineDevices(
                controllerUrl = server.baseUrl,
                token = "test-master-token",
                fallbackOfflineIds = listOf("dev-1", "dev-2")
            )

            assertTrue(result.isSuccess)
            assertEquals(2, result.getOrThrow())
            assertEquals(1, server.requests.size)
            assertEquals("POST", server.requests[0].method)
            assertEquals("/api/v1/devices/prune-offline", server.requests[0].path)
            assertEquals("Bearer test-master-token", server.requests[0].authorization)
        } finally {
            server.close()
        }
    }

    @Test
    fun pruneOfflineDevicesFallsBackToPerDeviceDeleteOn404And405() = runBlocking {
        for (pruneStatus in listOf(404, 405)) {
            val server = TinyHttpServer { _, rawPath ->
                if (rawPath == "/api/v1/devices/prune-offline") {
                    pruneStatus to """{"error":"endpoint unavailable"}"""
                } else {
                    200 to """{"ok":true}"""
                }
            }
            try {
                val result = ControllerClient.pruneOfflineDevices(
                    controllerUrl = server.baseUrl,
                    token = "fallback-token",
                    fallbackOfflineIds = listOf("dev 1", "dev-2", "dev 1", " ")
                )

                assertTrue(result.isSuccess)
                assertEquals(2, result.getOrThrow())
                assertEquals(3, server.requests.size)
                assertEquals("POST", server.requests[0].method)
                assertEquals("/api/v1/devices/prune-offline", server.requests[0].path)
                assertEquals("DELETE", server.requests[1].method)
                assertEquals("/api/v1/devices/dev 1", server.requests[1].path)
                assertEquals("/api/v1/devices/dev%201", server.requests[1].rawPath)
                assertEquals("DELETE", server.requests[2].method)
                assertEquals("/api/v1/devices/dev-2", server.requests[2].path)
                assertTrue(server.requests.all { it.authorization == "Bearer fallback-token" })
            } finally {
                server.close()
            }
        }
    }

    @Test
    fun deleteDeviceSendsDeleteWithBearerAuthorization() = runBlocking {
        val server = TinyHttpServer { _, _ -> 200 to """{"ok":true}""" }
        try {
            val result = ControllerClient.deleteDevice(server.baseUrl, "delete-token", "host/01")

            assertTrue(result.isSuccess)
            assertEquals(1, server.requests.size)
            assertEquals("DELETE", server.requests[0].method)
            assertEquals("/api/v1/devices/host/01", server.requests[0].path)
            assertEquals("/api/v1/devices/host%2F01", server.requests[0].rawPath)
            assertEquals("Bearer delete-token", server.requests[0].authorization)
        } finally {
            server.close()
        }
    }

    @Test
    fun localApiUploadAndDownloadSendBearerAuthorizationHeader() = runBlocking {
        val server = TinyHttpServer { method, rawPath ->
            if (method == "POST" && rawPath == "/local-api/fs/upload") {
                200 to """{"ok":true,"sha256":"deadbeef12345678"}"""
            } else if (method == "GET" && rawPath == "/local-api/fs/download") {
                200 to "hello-direct-download"
            } else {
                404 to """{"error":"not found"}"""
            }
        }
        val tmpFile = java.io.File.createTempFile("local-api-dl-test-", ".bin")
        try {
            val payload = "hello-direct-upload".toByteArray(Charsets.UTF_8)
            val upRes = ControllerClient.localApiUploadFile(
                localApiUrl = server.baseUrl,
                peerDeviceId = "win-host-1",
                remotePath = "C:\\Users\\demo\\photo.jpg",
                inputStream = java.io.ByteArrayInputStream(payload),
                totalBytes = payload.size.toLong(),
                token = "local-master-token"
            )
            assertTrue("Expected upload success, got: ${upRes.exceptionOrNull()}", upRes.isSuccess)
            assertEquals("deadbeef12345678", upRes.getOrThrow())

            val dlRes = ControllerClient.localApiDownloadToFile(
                localApiUrl = server.baseUrl,
                peerDeviceId = "win-host-1",
                remotePath = "C:\\Users\\demo\\photo.jpg",
                destFile = tmpFile,
                token = "local-master-token"
            )
            assertTrue("Expected download success, got: ${dlRes.exceptionOrNull()}", dlRes.isSuccess)
            assertEquals("hello-direct-download", tmpFile.readText(Charsets.UTF_8))

            assertEquals(2, server.requests.size)
            assertEquals("POST", server.requests[0].method)
            assertEquals("/local-api/fs/upload", server.requests[0].path)
            assertEquals("Bearer local-master-token", server.requests[0].authorization)
            assertEquals("GET", server.requests[1].method)
            assertEquals("/local-api/fs/download", server.requests[1].path)
            assertEquals("Bearer local-master-token", server.requests[1].authorization)
        } finally {
            tmpFile.delete()
            server.close()
        }
    }

    @Test
    fun tddV0230UploadSucceedsWhenPhotoPickerReportedSizeMismatchesActualStream() = runBlocking {
        val server = TinyHttpServer { method, rawPath ->
            if (method == "POST" && (rawPath == "/local-api/fs/upload" || rawPath == "/api/v1/proxy-fs/upload")) {
                200 to """{"ok":true,"sha256":"feedface12345678"}"""
            } else {
                404 to """{"error":"not found"}"""
            }
        }
        try {
            val payload = "simulated-photo-picker-jpeg-bytes".toByteArray(Charsets.UTF_8)
            // Case 1: Photo Picker reports size = 0 while stream has real bytes
            val directZeroRes = ControllerClient.localApiUploadFile(
                localApiUrl = server.baseUrl,
                peerDeviceId = "win-home-host",
                remotePath = "C:\\Users\\Administrator\\Downloads\\1000028084.jpg",
                inputStream = java.io.ByteArrayInputStream(payload),
                totalBytes = 0L,
                token = "tok"
            )
            assertTrue(
                "Direct upload must succeed even when OpenableColumns.SIZE reports 0, got: ${directZeroRes.exceptionOrNull()}",
                directZeroRes.isSuccess
            )

            // Case 2: Photo Picker EXIF redaction makes actual stream shorter than reported size
            val proxyMismatchRes = ControllerClient.proxyFsUploadFile(
                controllerUrl = server.baseUrl,
                token = "tok",
                deviceId = "win-home-host",
                remotePath = "C:\\Users\\Administrator\\Downloads\\1000028085.jpg",
                inputStream = java.io.ByteArrayInputStream(payload),
                totalBytes = payload.size.toLong() + 64L
            )
            assertTrue(
                "Proxy upload must succeed even when actual stream is shorter than reported size, got: ${proxyMismatchRes.exceptionOrNull()}",
                proxyMismatchRes.isSuccess
            )
        } finally {
            server.close()
        }
    }

    @Test
    fun tddV0230TransferErrorToChineseMapsWindowsLockAndAccessDeniedClearly() {
        val lockedMsg = UserFacingMessages.transferErrorToChinese(
            "HTTP 502: open 'D:\\DumpStack.log' failed: The process cannot access the file because it is being used by another process. (os error 32)",
            null
        )
        assertTrue("Expected locked-file Chinese message, got: $lockedMsg", lockedMsg.contains("占用"))

        val deniedMsg = UserFacingMessages.transferErrorToChinese(
            "HTTP 502: open 'D:\\DumpStack.log' failed: Access is denied. (os error 5)",
            null
        )
        assertTrue("Expected access-denied Chinese message, got: $deniedMsg", deniedMsg.contains("权限"))
    }

    @Test
    fun wave33CheckAppUpdateRespectsControllerAvailableFalseWithoutGithubFallback() = runBlocking {
        val controllerServer = TinyHttpServer { _, rawPath ->
            if (rawPath == "/api/v1/app/version") {
                200 to """{"available":false,"version_name":"0.2.23","version_code":43}"""
            } else {
                404 to """{"error":"not found"}"""
            }
        }
        val githubFallbackServer = TinyHttpServer { _, _ ->
            200 to """{"tag_name":"v9.9.9","assets":[{"name":"p2p-remote-android-arm64-v8a.apk","browser_download_url":"http://127.0.0.1/fake.apk"}]}"""
        }
        try {
            val res = ControllerClient.checkAppUpdate(
                controllerUrl = controllerServer.baseUrl,
                token = "test-token",
                githubFallbackUrl = githubFallbackServer.baseUrl
            )
            assertTrue("Expected success, got: ${res.exceptionOrNull()}", res.isSuccess)
            val info = res.getOrThrow()
            assertEquals(false, info.available)
            assertEquals("controller", info.source)
            assertTrue(
                "Must NOT fall through to GitHub when controller explicitly returns available=false",
                githubFallbackServer.requests.isEmpty()
            )
        } finally {
            controllerServer.close()
            githubFallbackServer.close()
        }
    }

    @Test
    fun wave33DownloadUpdateApkRequiresSha256AndCleansPartFileOnFailure() = runBlocking {
        val payload = "fake-apk-bytes-for-tdd"
        val server = TinyHttpServer { _, _ -> 200 to payload }
        val tmpDir = java.nio.file.Files.createTempDirectory("ota-tdd-").toFile()
        val destFile = java.io.File(tmpDir, "update.apk")
        val partFile = java.io.File(tmpDir, "update.apk.part")
        try {
            // Blank expectedSha256 must fail closed and leave no .part file behind
            val blankRes = ControllerClient.downloadUpdateApk(
                downloadUrl = "${server.baseUrl}/app.apk",
                destFile = destFile,
                expectedSha256 = ""
            )
            assertTrue("Blank SHA-256 must be rejected", blankRes.isFailure)
            assertTrue("destFile must not exist on rejected download", !destFile.exists())
            assertTrue(".part file must be cleaned up on failure", !partFile.exists())
        } finally {
            tmpDir.deleteRecursively()
            server.close()
        }
    }

    @Test
    fun wave33BuildConfigSignatureCoversPskForwardsAndTunFields() {
        val base = """{"signaling_url":"http://127.0.0.1:18080","master_token":"tok","device_id":"and-1","peer_device_id":"win-1","psk_b64":"AAA=","enable_tun":true,"tun_mtu":1280,"tun_cidr":"10.3.1.4/24","forwards":["127.0.0.1:47989->10.3.1.1:47989"]}"""
        val diffPeerDev = base.replace("\"peer_device_id\":\"win-1\"", "\"peer_device_id\":\"win-2\"")
        val diffPsk = base.replace("AAA=", "BBB=")
        val diffTun = base.replace("\"enable_tun\":true", "\"enable_tun\":false")
        val diffMtu = base.replace("1280", "1300")
        val diffCidr = base.replace("10.3.1.4/24", "10.3.1.9/24")
        val diffForwards = base.replace("47989->10.3.1.1:47989", "47990->10.3.1.1:47990")

        val baseSig = P2pForegroundService.buildConfigSignature(base)
        assertTrue("peer_device_id change must change signature", baseSig != P2pForegroundService.buildConfigSignature(diffPeerDev))
        assertTrue("PSK change must change signature", baseSig != P2pForegroundService.buildConfigSignature(diffPsk))
        assertTrue("enable_tun change must change signature", baseSig != P2pForegroundService.buildConfigSignature(diffTun))
        assertTrue("tun_mtu change must change signature", baseSig != P2pForegroundService.buildConfigSignature(diffMtu))
        assertTrue("tun_cidr change must change signature", baseSig != P2pForegroundService.buildConfigSignature(diffCidr))
        assertTrue("forwards change must change signature", baseSig != P2pForegroundService.buildConfigSignature(diffForwards))

        val withFallback = base.dropLast(1) + ""","fallback_controller_urls":["https://cf.example.com"]}"""
        assertTrue("fallback_controller_urls change must change signature", baseSig != P2pForegroundService.buildConfigSignature(withFallback))
    }

    @Test
    fun proxyFsRenamePostsRenameEndpointWithBearerAuthorization() = runBlocking {
        val server = TinyHttpServer { method, rawPath ->
            if (method == "POST" && rawPath == "/api/v1/proxy-fs/rename") {
                200 to """{"ok":true}"""
            } else {
                404 to """{"error":"not found"}"""
            }
        }
        try {
            val res = ControllerClient.proxyFsRename(
                controllerUrl = server.baseUrl,
                token = "rename-token",
                deviceId = "win-host-1",
                from = "C:\\Users\\demo\\old.txt",
                to = "C:\\Users\\demo\\new.txt"
            )
            assertTrue("Expected rename success, got: ${res.exceptionOrNull()}", res.isSuccess)
            assertEquals(1, server.requests.size)
            assertEquals("POST", server.requests[0].method)
            assertEquals("/api/v1/proxy-fs/rename", server.requests[0].path)
            assertEquals("Bearer rename-token", server.requests[0].authorization)
        } finally {
            server.close()
        }
    }

    @Test
    fun controllerClientFailsOverToFallbackUrlOn5xxAndNotOn401() = runBlocking {
        ControllerClient.clearFallbackUrls()
        val failingPrimary = TinyHttpServer { _, _ -> 502 to """{"error":"bad gateway"}""" }
        val healthyFallback = TinyHttpServer { _, rawPath ->
            if (rawPath == "/api/v1/auth/verify") {
                200 to """{"ok":true}"""
            } else {
                200 to """[]"""
            }
        }
        val unauthorizedPrimary = TinyHttpServer { _, _ -> 401 to """{"error":"unauthorized"}""" }
        try {
            val verifyRes = ControllerClient.verifyToken(
                controllerUrl = failingPrimary.baseUrl,
                token = "dual-path-tok",
                fallbackControllerUrl = healthyFallback.baseUrl
            )
            assertTrue("Expected failover verify success, got: ${verifyRes.exceptionOrNull()}", verifyRes.isSuccess)
            assertEquals(true, verifyRes.getOrThrow())
            assertEquals(1, failingPrimary.requests.size)
            assertEquals(1, healthyFallback.requests.size)

            // 401 must NOT fail over to standby
            ControllerClient.clearFallbackUrls()
            val unauthRes = ControllerClient.verifyToken(
                controllerUrl = unauthorizedPrimary.baseUrl,
                token = "bad-tok",
                fallbackControllerUrl = healthyFallback.baseUrl
            )
            assertTrue(unauthRes.isSuccess)
            assertEquals(false, unauthRes.getOrThrow())
            assertEquals(1, unauthorizedPrimary.requests.size)
            assertEquals(1, healthyFallback.requests.size)
        } finally {
            ControllerClient.clearFallbackUrls()
            failingPrimary.close()
            healthyFallback.close()
            unauthorizedPrimary.close()
        }
    }

    private class TinyHttpServer(
        private val respond: (method: String, rawPath: String) -> Pair<Int, String>
    ) : AutoCloseable {

        private val serverSocket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        private val recorded = CopyOnWriteArrayList<RecordedRequest>()

        @Volatile
        private var running = true

        val baseUrl: String get() = "http://127.0.0.1:${serverSocket.localPort}"
        val requests: List<RecordedRequest> get() = recorded.toList()

        private val worker = Thread({ acceptLoop() }, "controller-client-test-server").apply {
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
            val rawPath = parts[1].substringBefore('?')
            val headers = mutableMapOf<String, String>()
            while (true) {
                val line = readLine(input) ?: break
                if (line.isEmpty()) break
                val separator = line.indexOf(':')
                if (separator > 0) {
                    headers[line.substring(0, separator).trim().lowercase()] =
                        line.substring(separator + 1).trim()
                }
            }
            val isChunked = headers["transfer-encoding"]?.contains("chunked", ignoreCase = true) == true
            if (isChunked) {
                while (true) {
                    val sizeLine = readLine(input)?.trim()?.substringBefore(';') ?: break
                    val chunkSize = sizeLine.toIntOrNull(16) ?: break
                    if (chunkSize == 0) {
                        readLine(input) // trailing CRLF
                        break
                    }
                    repeat(chunkSize) { input.read() }
                    readLine(input) // chunk CRLF
                }
            } else {
                val contentLength = headers["content-length"]?.toIntOrNull() ?: 0
                if (contentLength > 0) {
                    repeat(contentLength) { input.read() }
                }
            }
            val path = URLDecoder.decode(rawPath, "UTF-8")
            recorded.add(
                RecordedRequest(
                    method = method,
                    path = path,
                    rawPath = rawPath,
                    authorization = headers["authorization"].orEmpty()
                )
            )
            val (status, body) = respond(method, rawPath)
            val bytes = body.toByteArray(Charsets.UTF_8)
            val reason = when (status) {
                200 -> "OK"
                404 -> "Not Found"
                405 -> "Method Not Allowed"
                else -> "Response"
            }
            val responseHeader = buildString {
                append("HTTP/1.1 ").append(status).append(' ').append(reason).append("\r\n")
                append("Content-Type: application/json\r\n")
                append("Content-Length: ").append(bytes.size).append("\r\n")
                append("Connection: close\r\n\r\n")
            }
            val output = socket.getOutputStream()
            output.write(responseHeader.toByteArray(Charsets.UTF_8))
            output.write(bytes)
            output.flush()
        }

        private fun readLine(input: BufferedInputStream): String? {
            val builder = StringBuilder()
            while (true) {
                val byte = input.read()
                if (byte < 0) return if (builder.isEmpty()) null else builder.toString()
                if (byte == '\n'.code) {
                    if (builder.endsWith("\r")) {
                        builder.setLength(builder.length - 1)
                    }
                    return builder.toString()
                }
                builder.append(byte.toChar())
            }
        }

        override fun close() {
            running = false
            runCatching { serverSocket.close() }
            runCatching { worker.join(1_000) }
        }
    }
}
