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
            val contentLength = headers["content-length"]?.toIntOrNull() ?: 0
            if (contentLength > 0) {
                repeat(contentLength) { input.read() }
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
