package com.p2premote.app

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedReader
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.security.MessageDigest
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

data class AppUpdateInfo(
    val available: Boolean,
    val versionCode: Int,
    val versionName: String,
    val downloadUrl: String,
    val sha256: String = "",
    val changelog: String = "",
    val source: String = ""
)

internal data class AbiUpdateTarget(
    val downloadUrl: String,
    val sha256: String
)

internal fun normalizeSupportedAbi(rawAbi: String?): String? {
    return when (rawAbi?.trim()?.lowercase(Locale.ROOT)) {
        "arm64-v8a" -> "arm64-v8a"
        "armeabi-v7a" -> "armeabi-v7a"
        "x86_64" -> "x86_64"
        else -> null
    }
}

internal fun selectAbiUpdateTarget(
    preferredAbi: String?,
    defaultDownloadUrl: String,
    defaultSha256: String,
    abiDownloads: Map<String, String> = emptyMap(),
    abiSha256: Map<String, String> = emptyMap()
): AbiUpdateTarget {
    val abi = normalizeSupportedAbi(preferredAbi)
    if (abi != null) {
        val abiUrl = abiDownloads[abi]?.trim().orEmpty()
        if (abiUrl.isNotEmpty()) {
            val hash = abiSha256[abi]?.trim().orEmpty()
            return AbiUpdateTarget(downloadUrl = abiUrl, sha256 = hash)
        }
    }
    return AbiUpdateTarget(
        downloadUrl = defaultDownloadUrl.trim(),
        sha256 = defaultSha256.trim()
    )
}

internal fun selectGithubApkAssetUrl(
    preferredAbi: String?,
    assets: List<Pair<String, String>>
): String {
    val abi = normalizeSupportedAbi(preferredAbi)
    val apkAssets = assets.filter { (name, url) ->
        name.endsWith(".apk", ignoreCase = true) && url.isNotBlank()
    }
    if (abi != null) {
        val abiSuffix = "-$abi.apk"
        val matched = apkAssets.firstOrNull { (name, _) ->
            name.endsWith(abiSuffix, ignoreCase = true)
        }
        if (matched != null) {
            return matched.second.trim()
        }
    }
    return apkAssets.firstOrNull()?.second?.trim().orEmpty()
}

internal fun isNewerAppVersion(
    localCode: Int,
    localName: String,
    remoteCode: Int,
    remoteName: String
): Boolean {
    if (remoteCode > 0 && localCode > 0 && remoteCode != localCode) {
        return remoteCode > localCode
    }
    val localParts = parseSemverParts(localName)
    val remoteParts = parseSemverParts(remoteName)
    if (localParts.isEmpty() || remoteParts.isEmpty()) {
        return remoteCode > localCode
    }
    val maxLen = maxOf(localParts.size, remoteParts.size)
    for (i in 0 until maxLen) {
        val l = localParts.getOrElse(i) { 0 }
        val r = remoteParts.getOrElse(i) { 0 }
        if (r != l) return r > l
    }
    return false
}

private fun parseSemverParts(raw: String): List<Int> {
    val cleaned = raw.trim().removePrefix("v").removePrefix("V").substringBefore('-')
    if (cleaned.isBlank()) return emptyList()
    return cleaned.split('.').mapNotNull { it.trim().toIntOrNull() }
}

/**
 * Lightweight zero-bloat controller HTTP client using `HttpURLConnection`.
 *
 * Every call runs on [Dispatchers.IO] and sends `Authorization: Bearer <token>`.
 * Master tokens are never logged.
 */
object ControllerClient {

    private const val CONNECT_TIMEOUT_MS = 5_000
    private const val READ_TIMEOUT_MS = 8_000
    private const val PROXY_READ_TIMEOUT_MS = 60_000
    private const val SUNSHINE_PROBE_TIMEOUT_MS = 1_500
    private const val STREAM_BUFFER_SIZE = 64 * 1024
    private const val PROGRESS_INTERVAL_MS = 120L
    private const val FALLBACK_STICKY_WINDOW_MS = 60_000L
    internal const val PROXY_CHUNKED_UPLOAD_THRESHOLD_BYTES = 16L * 1024L * 1024L
    internal const val PROXY_CHUNKED_UPLOAD_DEFAULT_CHUNK_SIZE = 4 * 1024 * 1024

    private val fallbackUrlMap = ConcurrentHashMap<String, String>()
    private val preferFallbackUntilMap = ConcurrentHashMap<String, Long>()

    fun registerFallbackUrl(primaryUrl: String, fallbackUrl: String?) {
        val cleanPrimary = primaryUrl.trim().trimEnd('/')
        if (cleanPrimary.isEmpty()) return
        val cleanFallback = fallbackUrl?.trim()?.trimEnd('/').orEmpty()
        if (cleanFallback.isEmpty() || cleanFallback.equals(cleanPrimary, ignoreCase = true)) {
            fallbackUrlMap.remove(cleanPrimary)
            preferFallbackUntilMap.remove(cleanPrimary)
        } else {
            fallbackUrlMap[cleanPrimary] = cleanFallback
        }
    }

    fun clearFallbackUrls() {
        fallbackUrlMap.clear()
        preferFallbackUntilMap.clear()
    }

    fun resolveCandidateUrls(
        primaryUrl: String,
        fallbackUrl: String? = null,
        nowMs: Long = System.currentTimeMillis()
    ): List<String> {
        val cleanPrimary = primaryUrl.trim().trimEnd('/')
        if (cleanPrimary.isEmpty()) return emptyList()
        val explicitFallback = fallbackUrl?.trim()?.trimEnd('/')?.takeIf { it.isNotEmpty() }
        val resolvedFallback = (explicitFallback ?: fallbackUrlMap[cleanPrimary])
            ?.takeIf { !it.equals(cleanPrimary, ignoreCase = true) }
            ?: return listOf(cleanPrimary)
        val stickyUntil = preferFallbackUntilMap[cleanPrimary] ?: 0L
        return if (nowMs < stickyUntil) {
            listOf(resolvedFallback, cleanPrimary)
        } else {
            listOf(cleanPrimary, resolvedFallback)
        }
    }

    private fun markFallbackPreferred(primaryUrl: String, preferred: Boolean, nowMs: Long = System.currentTimeMillis()) {
        val cleanPrimary = primaryUrl.trim().trimEnd('/')
        if (cleanPrimary.isEmpty()) return
        if (preferred) {
            preferFallbackUntilMap[cleanPrimary] = nowMs + FALLBACK_STICKY_WINDOW_MS
        } else {
            preferFallbackUntilMap.remove(cleanPrimary)
        }
    }

    suspend fun verifyToken(
        controllerUrl: String,
        token: String,
        fallbackControllerUrl: String? = null
    ): Result<Boolean> =
        withContext(Dispatchers.IO) {
            runCatching {
                val (code, body) = executeRequest(
                    method = "POST",
                    baseUrl = controllerUrl,
                    path = "/api/v1/auth/verify",
                    token = token,
                    jsonBody = "{}",
                    fallbackBaseUrl = fallbackControllerUrl
                )
                if (code == HttpURLConnection.HTTP_UNAUTHORIZED) {
                    return@runCatching false
                }
                if (code !in 200..299) {
                    error("HTTP $code")
                }
                JSONObject(body).optBoolean("ok", true)
            }
        }

    suspend fun fetchDevices(controllerUrl: String, token: String): Result<List<DeviceItem>> =
        withContext(Dispatchers.IO) {
            runCatching {
                val (code, body) = executeRequest(
                    method = "GET",
                    baseUrl = controllerUrl,
                    path = "/api/v1/devices",
                    token = token
                )
                requireSuccess(code, body)
                P2pJsonParser.parseDevices(body)
            }
        }

    suspend fun fetchLinks(controllerUrl: String, token: String): Result<List<LinkItem>> =
        withContext(Dispatchers.IO) {
            runCatching {
                val (code, body) = executeRequest(
                    method = "GET",
                    baseUrl = controllerUrl,
                    path = "/api/v1/links",
                    token = token
                )
                requireSuccess(code, body)
                P2pJsonParser.parseLinks(body)
            }
        }

    suspend fun fetchNetwork(controllerUrl: String, token: String): Result<NetworkJson> =
        withContext(Dispatchers.IO) {
            runCatching {
                val (code, body) = executeRequest(
                    method = "GET",
                    baseUrl = controllerUrl,
                    path = "/api/v1/network",
                    token = token
                )
                requireSuccess(code, body)
                NetworkJson(rawJson = body, config = P2pJsonParser.parseNetwork(body))
            }
        }

    suspend fun saveNetwork(
        controllerUrl: String,
        token: String,
        rawJson: String
    ): Result<Int> = withContext(Dispatchers.IO) {
        runCatching {
            val (code, body) = executeRequest(
                method = "PUT",
                baseUrl = controllerUrl,
                path = "/api/v1/network",
                token = token,
                jsonBody = rawJson
            )
            requireSuccess(code, body)
            JSONObject(body).optInt("pushed_to", 0)
        }
    }

    suspend fun triggerReconnect(
        controllerUrl: String,
        token: String,
        deviceId: String
    ): Result<Unit> = withContext(Dispatchers.IO) {
        runCatching {
            val cleanId = deviceId.trim()
            require(cleanId.isNotEmpty()) { "deviceId must not be blank" }
            val (code, body) = executeRequest(
                method = "POST",
                baseUrl = controllerUrl,
                path = "/api/v1/devices/${encodeQuery(cleanId)}/reconnect",
                token = token,
                jsonBody = "{}"
            )
            requireSuccess(code, body)
        }
    }

    suspend fun deleteDevice(
        controllerUrl: String,
        token: String,
        deviceId: String
    ): Result<Unit> = withContext(Dispatchers.IO) {
        runCatching {
            val cleanId = deviceId.trim()
            require(cleanId.isNotEmpty()) { "deviceId must not be blank" }
            val (code, body) = executeRequest(
                method = "DELETE",
                baseUrl = controllerUrl,
                path = "/api/v1/devices/${encodeQuery(cleanId)}",
                token = token
            )
            requireSuccess(code, body)
        }
    }

    suspend fun pruneOfflineDevices(
        controllerUrl: String,
        token: String,
        fallbackOfflineIds: List<String> = emptyList()
    ): Result<Int> = withContext(Dispatchers.IO) {
        runCatching {
            val (code, body) = executeRequest(
                method = "POST",
                baseUrl = controllerUrl,
                path = "/api/v1/devices/prune-offline",
                token = token,
                jsonBody = "{}"
            )
            if (code in 200..299) {
                return@runCatching parsePruneDeletedCount(body)
            }
            if (code != HttpURLConnection.HTTP_NOT_FOUND && code != 405) {
                requireSuccess(code, body)
                throw IOException("HTTP $code")
            }

            val ids = fallbackOfflineIds
                .map { it.trim() }
                .filter { it.isNotEmpty() }
                .distinct()
            var deletedCount = 0
            var lastError: Throwable? = null
            for (id in ids) {
                deleteDevice(controllerUrl, token, id)
                    .onSuccess { deletedCount += 1 }
                    .onFailure { lastError = it }
            }
            if (ids.isNotEmpty() && deletedCount == 0 && lastError != null) {
                throw lastError!!
            }
            deletedCount
        }
    }

    private fun parsePruneDeletedCount(body: String): Int {
        val obj = runCatching { JSONObject(body) }.getOrNull() ?: return 0
        if (obj.has("deleted_count")) {
            return obj.optInt("deleted_count", 0).coerceAtLeast(0)
        }
        return obj.optJSONArray("deleted")?.length() ?: 0
    }

    suspend fun probeLocalSunshine(): Result<Boolean> =
        withContext(Dispatchers.IO) {
            runCatching {
                val conn = (URL("http://127.0.0.1:47989/serverinfo").openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = SUNSHINE_PROBE_TIMEOUT_MS
                    readTimeout = SUNSHINE_PROBE_TIMEOUT_MS
                    useCaches = false
                }
                try {
                    conn.responseCode == HttpURLConnection.HTTP_OK
                } finally {
                    conn.disconnect()
                }
            }
        }

    suspend fun proxyFsRoots(
        controllerUrl: String,
        token: String,
        deviceId: String
    ): Result<List<String>> = withContext(Dispatchers.IO) {
        runCatching {
            val path = "/api/v1/proxy-fs/roots?device=${encodeQuery(deviceId)}"
            val (code, body) = executeRequest(
                method = "GET",
                baseUrl = controllerUrl,
                path = path,
                token = token,
                readTimeoutMs = PROXY_READ_TIMEOUT_MS
            )
            requireSuccess(code, body)
            val arr = JSONObject(body).optJSONArray("roots")
            val roots = ArrayList<String>(arr?.length() ?: 0)
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val s = arr.optString(i, "")
                    if (s.isNotEmpty()) roots.add(s)
                }
            }
            roots
        }
    }

    suspend fun proxyFsShortcuts(
        controllerUrl: String,
        token: String,
        deviceId: String
    ): Result<ShortcutsResult> = withContext(Dispatchers.IO) {
        runCatching {
            val path = "/api/v1/proxy-fs/shortcuts?device=${encodeQuery(deviceId)}"
            val (code, body) = executeRequest(
                method = "GET",
                baseUrl = controllerUrl,
                path = path,
                token = token,
                readTimeoutMs = PROXY_READ_TIMEOUT_MS
            )
            requireSuccess(code, body)
            val obj = JSONObject(body)
            val rootsArr = obj.optJSONArray("roots")
            val roots = ArrayList<String>(rootsArr?.length() ?: 0)
            if (rootsArr != null) {
                for (i in 0 until rootsArr.length()) {
                    val s = rootsArr.optString(i, "")
                    if (s.isNotEmpty()) roots.add(s)
                }
            }
            val scArr = obj.optJSONArray("shortcuts")
            val shortcuts = ArrayList<ShortcutEntry>(scArr?.length() ?: 0)
            if (scArr != null) {
                for (i in 0 until scArr.length()) {
                    val sc = scArr.getJSONObject(i)
                    shortcuts.add(
                        ShortcutEntry(
                            label = sc.optString("label", ""),
                            path = sc.optString("path", ""),
                            kind = sc.optString("kind", "folder")
                        )
                    )
                }
            }
            ShortcutsResult(roots = roots, shortcuts = shortcuts)
        }
    }

    suspend fun proxyFsList(
        controllerUrl: String,
        token: String,
        deviceId: String,
        path: String
    ): Result<List<FileEntry>> = withContext(Dispatchers.IO) {
        runCatching {
            val reqPath = "/api/v1/proxy-fs/list?device=${encodeQuery(deviceId)}&path=${encodeQuery(path)}"
            val (code, body) = executeRequest(
                method = "GET",
                baseUrl = controllerUrl,
                path = reqPath,
                token = token,
                readTimeoutMs = PROXY_READ_TIMEOUT_MS
            )
            requireSuccess(code, body)
            val arr = JSONObject(body).optJSONArray("entries")
            if (arr != null) P2pJsonParser.parseFileList(arr.toString()) else emptyList()
        }
    }

    suspend fun proxyFsDownloadToFile(
        controllerUrl: String,
        token: String,
        deviceId: String,
        remotePath: String,
        destFile: File,
        resumeFromPart: Boolean = false,
        shouldContinue: () -> Boolean = { true },
        onProgress: (Long, Long, Double) -> Unit = { _, _, _ -> }
    ): Result<Long> = withContext(Dispatchers.IO) {
        runCatching {
            val candidates = resolveCandidateUrls(controllerUrl)
            require(candidates.isNotEmpty()) { "controllerUrl must not be blank" }
            val cleanPrimary = controllerUrl.trim().trimEnd('/')
            val reqPath = "/api/v1/proxy-fs/download?device=${encodeQuery(deviceId)}&path=${encodeQuery(remotePath)}"
            var lastError: Throwable? = null
            for (idx in candidates.indices) {
                val cleanBase = candidates[idx]
                val hasNext = idx + 1 < candidates.size
                val existingOffset = if (resumeFromPart && destFile.exists()) destFile.length().coerceAtLeast(0L) else 0L
                val conn = (URL("$cleanBase$reqPath").openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = CONNECT_TIMEOUT_MS
                    readTimeout = PROXY_READ_TIMEOUT_MS
                    useCaches = false
                    setRequestProperty("Authorization", "Bearer ${token.trim()}")
                    if (existingOffset > 0L) {
                        setRequestProperty("Range", "bytes=$existingOffset-")
                    }
                }
                try {
                    val statusCode = conn.responseCode
                    if (statusCode in 500..599 && hasNext) {
                        val errBody = conn.errorStream?.let { input ->
                            BufferedReader(InputStreamReader(input, Charsets.UTF_8)).use { it.readText() }
                        }.orEmpty()
                        lastError = IOException(if (errBody.isNotBlank()) "HTTP $statusCode: $errBody" else "HTTP $statusCode")
                        continue
                    }
                    if (statusCode == 416 && existingOffset > 0L) {
                        markFallbackPreferred(cleanPrimary, !cleanBase.equals(cleanPrimary, ignoreCase = true))
                        onProgress(existingOffset, existingOffset, 0.0)
                        return@runCatching existingOffset
                    }
                    if (statusCode !in 200..299) {
                        val errBody = conn.errorStream?.let { input ->
                            BufferedReader(InputStreamReader(input, Charsets.UTF_8)).use { it.readText() }
                        }.orEmpty()
                        requireSuccess(statusCode, errBody)
                    }
                    val isPartial = statusCode == HttpURLConnection.HTTP_PARTIAL && existingOffset > 0L
                    val startOffset = if (isPartial) existingOffset else 0L
                    val contentRangeTotal = conn.getHeaderField("Content-Range")
                        ?.substringAfter('/', "")
                        ?.trim()
                        ?.toLongOrNull()
                        ?.takeIf { it > 0L }
                    val expectedLength = conn.contentLengthLong
                    val totalBytes = contentRangeTotal
                        ?: if (expectedLength > 0L) startOffset + expectedLength else 0L

                    destFile.parentFile?.mkdirs()
                    val buffer = ByteArray(STREAM_BUFFER_SIZE)
                    var bytesDone = startOffset
                    val startNs = System.nanoTime()
                    var lastReportNs = startNs
                    if (startOffset > 0L) {
                        onProgress(bytesDone, totalBytes, 0.0)
                    }

                    conn.inputStream.use { input ->
                        FileOutputStream(destFile, isPartial).use { output ->
                            while (true) {
                                if (!shouldContinue()) {
                                    output.flush()
                                    throw TransferInterruptedException()
                                }
                                val read = input.read(buffer)
                                if (read < 0) break
                                if (read == 0) continue
                                output.write(buffer, 0, read)
                                bytesDone += read
                                val nowNs = System.nanoTime()
                                if ((nowNs - lastReportNs) / 1_000_000L >= PROGRESS_INTERVAL_MS) {
                                    val elapsedSec = ((nowNs - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
                                    onProgress(bytesDone, totalBytes, (bytesDone - startOffset) / elapsedSec)
                                    lastReportNs = nowNs
                                }
                            }
                            output.flush()
                        }
                    }
                    if (totalBytes > 0L && bytesDone < totalBytes) {
                        if (!resumeFromPart) {
                            runCatching { destFile.delete() }
                        }
                        throw IOException("下载不完整: 已接收 $bytesDone / $totalBytes 字节")
                    }
                    val finalElapsedSec = ((System.nanoTime() - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
                    onProgress(bytesDone, totalBytes.coerceAtLeast(bytesDone), (bytesDone - startOffset) / finalElapsedSec)
                    markFallbackPreferred(cleanPrimary, !cleanBase.equals(cleanPrimary, ignoreCase = true))
                    return@runCatching bytesDone
                } catch (io: IOException) {
                    lastError = io
                    if (!hasNext) throw io
                } finally {
                    conn.disconnect()
                }
            }
            throw (lastError ?: IOException("下载失败"))
        }
    }

    suspend fun proxyFsUploadFile(
        controllerUrl: String,
        token: String,
        deviceId: String,
        remotePath: String,
        inputStream: InputStream,
        totalBytes: Long,
        shouldContinue: () -> Boolean = { true },
        onProgress: (Long, Long, Double) -> Unit = { _, _, _ -> },
        chunkedThresholdBytes: Long = PROXY_CHUNKED_UPLOAD_THRESHOLD_BYTES
    ): Result<String> = withContext(Dispatchers.IO) {
        runCatching {
            val cleanBase = resolveCandidateUrls(controllerUrl).firstOrNull()
                ?: controllerUrl.trim().trimEnd('/')
            if (totalBytes > chunkedThresholdBytes && chunkedThresholdBytes >= 0L) {
                val initPayload = JSONObject()
                    .put("device", deviceId)
                    .put("path", remotePath)
                    .put("total_size", totalBytes)
                    .toString()
                val (initCode, initBody) = executeSingleRequest(
                    method = "POST",
                    cleanBase = cleanBase,
                    path = "/api/v1/proxy-fs/upload-init",
                    token = token,
                    jsonBody = initPayload,
                    readTimeoutMs = PROXY_READ_TIMEOUT_MS
                )
                if (initCode != HttpURLConnection.HTTP_NOT_FOUND) {
                    requireSuccess(initCode, initBody)
                    val initObj = JSONObject(initBody)
                    val uploadId = initObj.optString("upload_id", "").trim()
                    if (uploadId.isEmpty()) {
                        error("分片上传初始化未返回有效 upload_id")
                    }
                    val rawChunkSize = initObj.optInt("chunk_size", PROXY_CHUNKED_UPLOAD_DEFAULT_CHUNK_SIZE)
                    val chunkSize = if (rawChunkSize > 0) {
                        rawChunkSize.coerceAtMost(16 * 1024 * 1024)
                    } else {
                        PROXY_CHUNKED_UPLOAD_DEFAULT_CHUNK_SIZE
                    }
                    return@runCatching proxyFsUploadChunkedInternal(
                        cleanBase = cleanBase,
                        token = token,
                        deviceId = deviceId,
                        uploadId = uploadId,
                        chunkSize = chunkSize,
                        inputStream = inputStream,
                        totalBytes = totalBytes,
                        shouldContinue = shouldContinue,
                        onProgress = onProgress
                    )
                }
                // Graceful fallback to legacy single-POST ONLY when upload-init returns HTTP 404.
            }
            proxyFsUploadLegacyInternal(
                cleanBase = cleanBase,
                token = token,
                deviceId = deviceId,
                remotePath = remotePath,
                inputStream = inputStream,
                totalBytes = totalBytes,
                shouldContinue = shouldContinue,
                onProgress = onProgress
            )
        }
    }

    private fun proxyFsUploadChunkedInternal(
        cleanBase: String,
        token: String,
        deviceId: String,
        uploadId: String,
        chunkSize: Int,
        inputStream: InputStream,
        totalBytes: Long,
        shouldContinue: () -> Boolean,
        onProgress: (Long, Long, Double) -> Unit
    ): String {
        val chunkBuf = ByteArray(chunkSize)
        val expectedTotal = totalBytes.coerceAtLeast(0L)
        var offset = 0L
        val startNs = System.nanoTime()
        var lastReportNs = startNs

        try {
            while (true) {
                if (!shouldContinue()) {
                    throw TransferInterruptedException()
                }
                var filled = 0
                while (filled < chunkSize) {
                    if (!shouldContinue()) {
                        throw TransferInterruptedException()
                    }
                    val read = inputStream.read(chunkBuf, filled, chunkSize - filled)
                    if (read < 0) break
                    if (read == 0) continue
                    filled += read
                }
                if (filled == 0) break

                val chunkPath = "/api/v1/proxy-fs/upload-chunk" +
                    "?device=${encodeQuery(deviceId)}" +
                    "&upload_id=${encodeQuery(uploadId)}" +
                    "&offset=$offset"
                val conn = (URL("$cleanBase$chunkPath").openConnection() as HttpURLConnection).apply {
                    requestMethod = "POST"
                    connectTimeout = CONNECT_TIMEOUT_MS
                    readTimeout = PROXY_READ_TIMEOUT_MS
                    useCaches = false
                    doOutput = true
                    setRequestProperty("Accept", "application/json")
                    setRequestProperty("Content-Type", "application/octet-stream")
                    setRequestProperty("Authorization", "Bearer ${token.trim()}")
                    setFixedLengthStreamingMode(filled)
                }
                try {
                    conn.outputStream.use { output ->
                        var pos = 0
                        while (pos < filled) {
                            if (!shouldContinue()) {
                                throw TransferInterruptedException()
                            }
                            val toWrite = minOf(STREAM_BUFFER_SIZE, filled - pos)
                            output.write(chunkBuf, pos, toWrite)
                            pos += toWrite
                            val sentSoFar = offset + pos
                            val nowNs = System.nanoTime()
                            if ((nowNs - lastReportNs) / 1_000_000L >= PROGRESS_INTERVAL_MS) {
                                val elapsedSec = ((nowNs - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
                                onProgress(sentSoFar, expectedTotal, sentSoFar / elapsedSec)
                                lastReportNs = nowNs
                            }
                        }
                        output.flush()
                    }
                    val statusCode = conn.responseCode
                    val stream = if (statusCode in 200..299) conn.inputStream else conn.errorStream
                    val body = stream?.let { input ->
                        BufferedReader(InputStreamReader(input, Charsets.UTF_8)).use { it.readText() }
                    }.orEmpty()
                    requireSuccess(statusCode, body)
                } finally {
                    conn.disconnect()
                }
                offset += filled
                val nowNs = System.nanoTime()
                val elapsedSec = ((nowNs - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
                onProgress(offset, expectedTotal.coerceAtLeast(offset), offset / elapsedSec)
                lastReportNs = nowNs
            }

            if (!shouldContinue()) {
                throw TransferInterruptedException()
            }
            val finishPayload = JSONObject()
                .put("device", deviceId)
                .put("upload_id", uploadId)
                .toString()
            val (finishCode, finishBody) = executeSingleRequest(
                method = "POST",
                cleanBase = cleanBase,
                path = "/api/v1/proxy-fs/upload-finish",
                token = token,
                jsonBody = finishPayload,
                readTimeoutMs = PROXY_READ_TIMEOUT_MS
            )
            requireSuccess(finishCode, finishBody)
            val finalElapsedSec = ((System.nanoTime() - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
            onProgress(offset, expectedTotal.coerceAtLeast(offset), offset / finalElapsedSec)
            return JSONObject(finishBody).optString("sha256", "")
        } catch (t: Throwable) {
            runCatching {
                val abortPayload = JSONObject()
                    .put("device", deviceId)
                    .put("upload_id", uploadId)
                    .toString()
                executeSingleRequest(
                    method = "POST",
                    cleanBase = cleanBase,
                    path = "/api/v1/proxy-fs/upload-abort",
                    token = token,
                    jsonBody = abortPayload,
                    readTimeoutMs = READ_TIMEOUT_MS
                )
            }
            throw t
        }
    }

    private fun proxyFsUploadLegacyInternal(
        cleanBase: String,
        token: String,
        deviceId: String,
        remotePath: String,
        inputStream: InputStream,
        totalBytes: Long,
        shouldContinue: () -> Boolean,
        onProgress: (Long, Long, Double) -> Unit
    ): String {
        val reqPath = "/api/v1/proxy-fs/upload?device=${encodeQuery(deviceId)}&path=${encodeQuery(remotePath)}"
        val conn = (URL("$cleanBase$reqPath").openConnection() as HttpURLConnection).apply {
            requestMethod = "POST"
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = PROXY_READ_TIMEOUT_MS
            useCaches = false
            doOutput = true
            setRequestProperty("Accept", "application/json")
            setRequestProperty("Content-Type", "application/octet-stream")
            setRequestProperty("Authorization", "Bearer ${token.trim()}")
            // Always stream with chunked encoding: Android Photo Picker / DocumentProvider
            // frequently reports SIZE=0 or a slightly stale size (e.g. EXIF redaction /
            // transcoding), which causes HttpURLConnection.setFixedLengthStreamingMode to
            // abort with ProtocolException before or mid-stream.
            setChunkedStreamingMode(STREAM_BUFFER_SIZE)
        }
        try {
            val buffer = ByteArray(STREAM_BUFFER_SIZE)
            var bytesDone = 0L
            val expectedTotal = totalBytes.coerceAtLeast(0L)
            val startNs = System.nanoTime()
            var lastReportNs = startNs

            conn.outputStream.use { output ->
                while (true) {
                    if (!shouldContinue()) {
                        throw TransferInterruptedException()
                    }
                    val read = inputStream.read(buffer)
                    if (read < 0) break
                    if (read == 0) continue
                    output.write(buffer, 0, read)
                    bytesDone += read
                    val nowNs = System.nanoTime()
                    if ((nowNs - lastReportNs) / 1_000_000L >= PROGRESS_INTERVAL_MS) {
                        val elapsedSec = ((nowNs - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
                        onProgress(bytesDone, expectedTotal, bytesDone / elapsedSec)
                        lastReportNs = nowNs
                    }
                }
                output.flush()
            }
            val finalElapsedSec = ((System.nanoTime() - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
            onProgress(bytesDone, expectedTotal.coerceAtLeast(bytesDone), bytesDone / finalElapsedSec)

            val statusCode = conn.responseCode
            val stream = if (statusCode in 200..299) conn.inputStream else conn.errorStream
            val body = stream?.let { input ->
                BufferedReader(InputStreamReader(input, Charsets.UTF_8)).use { it.readText() }
            }.orEmpty()
            requireSuccess(statusCode, body)
            return JSONObject(body).optString("sha256", "")
        } finally {
            conn.disconnect()
        }
    }

    suspend fun proxyFsMkdir(
        controllerUrl: String,
        token: String,
        deviceId: String,
        path: String
    ): Result<Unit> = withContext(Dispatchers.IO) {
        runCatching {
            val payload = JSONObject()
                .put("device", deviceId)
                .put("path", path)
                .toString()
            val (code, body) = executeRequest(
                method = "POST",
                baseUrl = controllerUrl,
                path = "/api/v1/proxy-fs/mkdir",
                token = token,
                jsonBody = payload,
                readTimeoutMs = PROXY_READ_TIMEOUT_MS
            )
            requireSuccess(code, body)
        }
    }

    suspend fun proxyFsRename(
        controllerUrl: String,
        token: String,
        deviceId: String,
        from: String,
        to: String
    ): Result<Unit> = withContext(Dispatchers.IO) {
        runCatching {
            val payload = JSONObject()
                .put("device", deviceId)
                .put("from", from)
                .put("to", to)
                .toString()
            val (code, body) = executeRequest(
                method = "POST",
                baseUrl = controllerUrl,
                path = "/api/v1/proxy-fs/rename",
                token = token,
                jsonBody = payload,
                readTimeoutMs = PROXY_READ_TIMEOUT_MS
            )
            requireSuccess(code, body)
        }
    }

    suspend fun proxyFsDelete(
        controllerUrl: String,
        token: String,
        deviceId: String,
        path: String,
        recursive: Boolean = false
    ): Result<Unit> = withContext(Dispatchers.IO) {
        runCatching {
            val payload = JSONObject()
                .put("device", deviceId)
                .put("path", path)
                .put("recursive", recursive)
                .toString()
            val (code, body) = executeRequest(
                method = "POST",
                baseUrl = controllerUrl,
                path = "/api/v1/proxy-fs/delete",
                token = token,
                jsonBody = payload,
                readTimeoutMs = PROXY_READ_TIMEOUT_MS
            )
            requireSuccess(code, body)
        }
    }

    suspend fun localApiDownloadToFile(
        localApiUrl: String,
        peerDeviceId: String,
        remotePath: String,
        destFile: File,
        token: String = "",
        resumeFromPart: Boolean = false,
        shouldContinue: () -> Boolean = { true },
        onProgress: (Long, Long, Double) -> Unit = { _, _, _ -> }
    ): Result<Long> = withContext(Dispatchers.IO) {
        runCatching {
            val cleanBase = localApiUrl.trim().trimEnd('/')
            require(cleanBase.isNotEmpty()) { "localApiUrl must not be blank" }
            val reqPath = "/local-api/fs/download?peer=${encodeQuery(peerDeviceId)}&path=${encodeQuery(remotePath)}"
            val existingOffset = if (resumeFromPart && destFile.exists()) destFile.length().coerceAtLeast(0L) else 0L
            val conn = (URL("$cleanBase$reqPath").openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = CONNECT_TIMEOUT_MS
                readTimeout = PROXY_READ_TIMEOUT_MS
                useCaches = false
                if (token.isNotBlank()) {
                    setRequestProperty("Authorization", "Bearer ${token.trim()}")
                }
                if (existingOffset > 0L) {
                    setRequestProperty("Range", "bytes=$existingOffset-")
                }
            }
            try {
                val statusCode = conn.responseCode
                if (statusCode == 416 && existingOffset > 0L) {
                    onProgress(existingOffset, existingOffset, 0.0)
                    return@runCatching existingOffset
                }
                if (statusCode !in 200..299) {
                    val errBody = conn.errorStream?.let { input ->
                        BufferedReader(InputStreamReader(input, Charsets.UTF_8)).use { it.readText() }
                    }.orEmpty()
                    requireSuccess(statusCode, errBody)
                }
                val isPartial = statusCode == HttpURLConnection.HTTP_PARTIAL && existingOffset > 0L
                val startOffset = if (isPartial) existingOffset else 0L
                val contentRangeTotal = conn.getHeaderField("Content-Range")
                    ?.substringAfter('/', "")
                    ?.trim()
                    ?.toLongOrNull()
                    ?.takeIf { it > 0L }
                val expectedLength = conn.contentLengthLong
                val totalBytes = contentRangeTotal
                    ?: if (expectedLength > 0L) startOffset + expectedLength else 0L

                destFile.parentFile?.mkdirs()
                val buffer = ByteArray(STREAM_BUFFER_SIZE)
                var bytesDone = startOffset
                val startNs = System.nanoTime()
                var lastReportNs = startNs
                if (startOffset > 0L) {
                    onProgress(bytesDone, totalBytes, 0.0)
                }

                conn.inputStream.use { input ->
                    FileOutputStream(destFile, isPartial).use { output ->
                        while (true) {
                            if (!shouldContinue()) {
                                output.flush()
                                throw TransferInterruptedException()
                            }
                            val read = input.read(buffer)
                            if (read < 0) break
                            if (read == 0) continue
                            output.write(buffer, 0, read)
                            bytesDone += read
                            val nowNs = System.nanoTime()
                            if ((nowNs - lastReportNs) / 1_000_000L >= PROGRESS_INTERVAL_MS) {
                                val elapsedSec = ((nowNs - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
                                onProgress(bytesDone, totalBytes, (bytesDone - startOffset) / elapsedSec)
                                lastReportNs = nowNs
                            }
                        }
                        output.flush()
                    }
                }
                if (totalBytes > 0L && bytesDone < totalBytes) {
                    if (!resumeFromPart) {
                        runCatching { destFile.delete() }
                    }
                    throw IOException("下载不完整: 已接收 $bytesDone / $totalBytes 字节")
                }
                val finalElapsedSec = ((System.nanoTime() - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
                onProgress(bytesDone, totalBytes.coerceAtLeast(bytesDone), (bytesDone - startOffset) / finalElapsedSec)
                bytesDone
            } finally {
                conn.disconnect()
            }
        }
    }

    suspend fun localApiUploadFile(
        localApiUrl: String,
        peerDeviceId: String,
        remotePath: String,
        inputStream: InputStream,
        totalBytes: Long,
        token: String = "",
        shouldContinue: () -> Boolean = { true },
        onProgress: (Long, Long, Double) -> Unit = { _, _, _ -> }
    ): Result<String> = withContext(Dispatchers.IO) {
        runCatching {
            val cleanBase = localApiUrl.trim().trimEnd('/')
            require(cleanBase.isNotEmpty()) { "localApiUrl must not be blank" }
            val reqPath = "/local-api/fs/upload?peer=${encodeQuery(peerDeviceId)}&path=${encodeQuery(remotePath)}"
            val conn = (URL("$cleanBase$reqPath").openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                connectTimeout = CONNECT_TIMEOUT_MS
                readTimeout = PROXY_READ_TIMEOUT_MS
                useCaches = false
                doOutput = true
                setRequestProperty("Accept", "application/json")
                setRequestProperty("Content-Type", "application/octet-stream")
                if (token.isNotBlank()) {
                    setRequestProperty("Authorization", "Bearer ${token.trim()}")
                }
                // Always stream with chunked encoding so Photo Picker / DocumentProvider
                // streams with missing or slightly mismatched SIZE never trigger ProtocolException.
                setChunkedStreamingMode(STREAM_BUFFER_SIZE)
            }
            try {
                val buffer = ByteArray(STREAM_BUFFER_SIZE)
                var bytesDone = 0L
                val expectedTotal = totalBytes.coerceAtLeast(0L)
                val startNs = System.nanoTime()
                var lastReportNs = startNs

                conn.outputStream.use { output ->
                    while (true) {
                        if (!shouldContinue()) {
                            throw TransferInterruptedException()
                        }
                        val read = inputStream.read(buffer)
                        if (read < 0) break
                        if (read == 0) continue
                        output.write(buffer, 0, read)
                        bytesDone += read
                        val nowNs = System.nanoTime()
                        if ((nowNs - lastReportNs) / 1_000_000L >= PROGRESS_INTERVAL_MS) {
                            val elapsedSec = ((nowNs - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
                            onProgress(bytesDone, expectedTotal, bytesDone / elapsedSec)
                            lastReportNs = nowNs
                        }
                    }
                    output.flush()
                }
                val finalElapsedSec = ((System.nanoTime() - startNs).coerceAtLeast(1L)) / 1_000_000_000.0
                onProgress(bytesDone, expectedTotal.coerceAtLeast(bytesDone), bytesDone / finalElapsedSec)

                val statusCode = conn.responseCode
                val stream = if (statusCode in 200..299) conn.inputStream else conn.errorStream
                val body = stream?.let { input ->
                    BufferedReader(InputStreamReader(input, Charsets.UTF_8)).use { it.readText() }
                }.orEmpty()
                requireSuccess(statusCode, body)
                JSONObject(body).optString("sha256", "")
            } finally {
                conn.disconnect()
            }
        }
    }

    suspend fun checkAppUpdate(
        controllerUrl: String,
        token: String,
        githubFallbackUrl: String = "https://api.github.com/repos/2061969365/p2p-remote/releases/latest"
    ): Result<AppUpdateInfo> = withContext(Dispatchers.IO) {
        runCatching {
            val deviceAbi = normalizeSupportedAbi(Build.SUPPORTED_ABIS?.firstOrNull())
            val cleanBase = controllerUrl.trim().trimEnd('/')
            if (cleanBase.isNotEmpty()) {
                val controllerAttempt = runCatching {
                    val (code, body) = executeRequest(
                        method = "GET",
                        baseUrl = cleanBase,
                        path = "/api/v1/app/version",
                        token = token
                    )
                    if (code in 200..299) {
                        val obj = JSONObject(body)
                        val available = obj.optBoolean("available", false)
                        val target = selectAbiUpdateTarget(
                            preferredAbi = deviceAbi,
                            defaultDownloadUrl = obj.optString("download_url", ""),
                            defaultSha256 = obj.optString("sha256", ""),
                            abiDownloads = parseJsonStringMap(obj.optJSONObject("abi_downloads")),
                            abiSha256 = parseJsonStringMap(obj.optJSONObject("abi_sha256"))
                        )
                        val dl = target.downloadUrl
                        val vName = obj.optString("version_name", "").trim()
                        val vCode = obj.optInt("version_code", 0)
                        if (!available) {
                            AppUpdateInfo(
                                available = false,
                                versionCode = vCode,
                                versionName = vName,
                                downloadUrl = "",
                                sha256 = "",
                                changelog = obj.optString("changelog", "").trim(),
                                source = "controller"
                            )
                        } else if (dl.isNotEmpty() && (vName.isNotEmpty() || vCode > 0)) {
                            AppUpdateInfo(
                                available = true,
                                versionCode = vCode,
                                versionName = vName,
                                downloadUrl = if (dl.startsWith("http://") || dl.startsWith("https://")) dl else "$cleanBase/${dl.trimStart('/')}",
                                sha256 = target.sha256,
                                changelog = obj.optString("changelog", "").trim(),
                                source = "controller"
                            )
                        } else {
                            null
                        }
                    } else {
                        null
                    }
                }.getOrNull()
                if (controllerAttempt != null) {
                    return@runCatching controllerAttempt
                }
            }

            // Fallback to GitHub Releases
            val conn = (URL(githubFallbackUrl).openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = CONNECT_TIMEOUT_MS
                readTimeout = READ_TIMEOUT_MS
                useCaches = false
                setRequestProperty("Accept", "application/vnd.github+json")
                setRequestProperty("User-Agent", "P2P-Remote-Android")
            }
            try {
                val code = conn.responseCode
                val stream = if (code in 200..299) conn.inputStream else conn.errorStream
                val body = stream?.let { input ->
                    BufferedReader(InputStreamReader(input, Charsets.UTF_8)).use { it.readText() }
                }.orEmpty()
                if (code !in 200..299) {
                    error("检查更新失败 (HTTP $code)")
                }
                val obj = JSONObject(body)
                val tag = obj.optString("tag_name", "").trim()
                val versionName = tag.removePrefix("v").removePrefix("V")
                val assets = obj.optJSONArray("assets")
                val assetPairs = ArrayList<Pair<String, String>>(assets?.length() ?: 0)
                if (assets != null) {
                    for (i in 0 until assets.length()) {
                        val a = assets.optJSONObject(i) ?: continue
                        val name = a.optString("name", "")
                        val url = a.optString("browser_download_url", "").trim()
                        if (name.isNotEmpty() && url.isNotEmpty()) {
                            assetPairs.add(name to url)
                        }
                    }
                }
                val apkUrl = selectGithubApkAssetUrl(deviceAbi, assetPairs)
                AppUpdateInfo(
                    available = apkUrl.isNotEmpty() && versionName.isNotEmpty(),
                    versionCode = 0,
                    versionName = versionName,
                    downloadUrl = apkUrl,
                    sha256 = "",
                    changelog = obj.optString("body", "").trim(),
                    source = "github"
                )
            } finally {
                conn.disconnect()
            }
        }
    }

    suspend fun downloadUpdateApk(
        downloadUrl: String,
        destFile: File,
        expectedSha256: String = "",
        onProgress: (Long, Long) -> Unit = { _, _ -> }
    ): Result<File> = withContext(Dispatchers.IO) {
        runCatching {
            val expectedHash = expectedSha256.trim()
            if (expectedHash.length != 64 || !expectedHash.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) {
                error("安装包缺少有效 SHA-256 校验值，已拒绝安装")
            }
            destFile.parentFile?.mkdirs()
            val partFile = File(destFile.parentFile, "${destFile.name}.part")
            val conn = (URL(downloadUrl).openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = 10_000
                readTimeout = PROXY_READ_TIMEOUT_MS
                instanceFollowRedirects = true
                useCaches = false
                setRequestProperty("Accept-Encoding", "identity")
            }
            try {
                val code = conn.responseCode
                if (code !in 200..299) error("下载安装包失败 (HTTP $code)")
                val total = conn.contentLengthLong.coerceAtLeast(0L)
                val digest = MessageDigest.getInstance("SHA-256")
                val buffer = ByteArray(STREAM_BUFFER_SIZE)
                var done = 0L
                var lastReport = 0L
                conn.inputStream.use { input ->
                    FileOutputStream(partFile).use { output ->
                        while (true) {
                            kotlin.coroutines.coroutineContext.ensureActive()
                            val read = input.read(buffer)
                            if (read < 0) break
                            if (read == 0) continue
                            output.write(buffer, 0, read)
                            digest.update(buffer, 0, read)
                            done += read
                            val now = System.currentTimeMillis()
                            if (now - lastReport >= PROGRESS_INTERVAL_MS) {
                                onProgress(done, total)
                                lastReport = now
                            }
                        }
                        output.flush()
                    }
                }
                val contentEncoding = conn.contentEncoding
                val isIdentityEncoding = contentEncoding.isNullOrBlank() ||
                    contentEncoding.equals("identity", ignoreCase = true)
                if (isIdentityEncoding && total > 0L && done != total) {
                    error("安装包下载不完整 ($done / $total 字节)")
                }
                onProgress(done, total.coerceAtLeast(done))
                val actual = digest.digest().joinToString("") { "%02x".format(it) }
                if (!actual.equals(expectedHash, ignoreCase = true)) {
                    error("安装包 SHA-256 校验失败")
                }
                if (destFile.exists()) destFile.delete()
                if (!partFile.renameTo(destFile)) {
                    partFile.copyTo(destFile, overwrite = true)
                    partFile.delete()
                }
                destFile
            } catch (t: Throwable) {
                runCatching { partFile.delete() }
                throw t
            } finally {
                conn.disconnect()
            }
        }
    }

    fun buildProxyDownloadUrl(
        controllerUrl: String,
        token: String,
        deviceId: String,
        remotePath: String,
        inline: Boolean = false
    ): String {
        val cleanBase = controllerUrl.trim().trimEnd('/')
        val base = "$cleanBase/api/v1/proxy-fs/download" +
            "?device=${encodeQuery(deviceId)}" +
            "&path=${encodeQuery(remotePath)}" +
            "&token=${encodeQuery(token.trim())}"
        return if (inline) "$base&inline=1" else base
    }

    fun localApiThumbUrl(
        localApiUrl: String?,
        peerId: String,
        remotePath: String,
        token: String = "",
        maxDim: Int = 160,
        versionKey: String = ""
    ): String? {
        val cleanBase = localApiUrl?.trim()?.trimEnd('/').orEmpty()
        val cleanPeer = peerId.trim()
        if (cleanBase.isEmpty() || cleanPeer.isEmpty() || remotePath.isBlank()) return null
        val dim = maxDim.coerceIn(32, 1024)
        val sb = StringBuilder()
            .append(cleanBase)
            .append("/local-api/fs/thumb")
            .append("?peer=").append(encodeQuery(cleanPeer))
            .append("&path=").append(encodeQuery(remotePath))
            .append("&w=").append(dim)
        val cleanVersion = versionKey.trim()
        if (cleanVersion.isNotEmpty()) {
            sb.append("&v=").append(encodeQuery(cleanVersion))
        }
        val cleanToken = token.trim()
        if (cleanToken.isNotEmpty()) {
            sb.append("&token=").append(encodeQuery(cleanToken))
        }
        return sb.toString()
    }

    fun proxyFsThumbUrl(
        controllerUrl: String?,
        token: String?,
        deviceId: String,
        remotePath: String,
        maxDim: Int = 160,
        versionKey: String = ""
    ): String? {
        val cleanBase = controllerUrl?.trim()?.trimEnd('/').orEmpty()
        val cleanToken = token?.trim().orEmpty()
        val cleanDevice = deviceId.trim()
        if (cleanBase.isEmpty() || cleanToken.isEmpty() || cleanDevice.isEmpty() || remotePath.isBlank()) {
            return null
        }
        val dim = maxDim.coerceIn(32, 1024)
        val sb = StringBuilder()
            .append(cleanBase)
            .append("/api/v1/proxy-fs/thumb")
            .append("?device=").append(encodeQuery(cleanDevice))
            .append("&path=").append(encodeQuery(remotePath))
            .append("&w=").append(dim)
        val cleanVersion = versionKey.trim()
        if (cleanVersion.isNotEmpty()) {
            sb.append("&v=").append(encodeQuery(cleanVersion))
        }
        sb.append("&token=").append(encodeQuery(cleanToken))
        return sb.toString()
    }

    private fun parseJsonStringMap(obj: JSONObject?): Map<String, String> {
        if (obj == null) return emptyMap()
        val result = LinkedHashMap<String, String>()
        val keys = obj.keys()
        while (keys.hasNext()) {
            val k = keys.next()
            val v = obj.optString(k, "").trim()
            if (v.isNotEmpty()) {
                result[k] = v
            }
        }
        return result
    }

    private fun encodeQuery(value: String): String {
        return URLEncoder.encode(value, "UTF-8").replace("+", "%20")
    }

    private fun requireSuccess(code: Int, body: String) {
        if (code == HttpURLConnection.HTTP_UNAUTHORIZED) {
            error("Token 无效或已过期 (HTTP 401)")
        }
        if (code !in 200..299) {
            val msg = runCatching {
                JSONObject(body).optString("message").ifBlank {
                    JSONObject(body).optString("error")
                }
            }.getOrNull().orEmpty()
            error(if (msg.isNotBlank()) "HTTP $code: $msg" else "HTTP $code")
        }
    }

    private fun executeRequest(
        method: String,
        baseUrl: String,
        path: String,
        token: String,
        jsonBody: String? = null,
        readTimeoutMs: Int = READ_TIMEOUT_MS,
        fallbackBaseUrl: String? = null
    ): Pair<Int, String> {
        val cleanPrimary = baseUrl.trim().trimEnd('/')
        val candidates = resolveCandidateUrls(cleanPrimary, fallbackBaseUrl)
        if (candidates.isEmpty()) {
            throw IOException("Empty controller URL")
        }
        var lastIoError: IOException? = null
        var lastResponse: Pair<Int, String>? = null
        for (idx in candidates.indices) {
            val candidateBase = candidates[idx]
            val hasNext = idx + 1 < candidates.size
            try {
                val resp = executeSingleRequest(
                    method = method,
                    cleanBase = candidateBase,
                    path = path,
                    token = token,
                    jsonBody = jsonBody,
                    readTimeoutMs = readTimeoutMs
                )
                if (resp.first in 500..599 && hasNext) {
                    lastResponse = resp
                    continue
                }
                val usedFallback = !candidateBase.equals(cleanPrimary, ignoreCase = true)
                markFallbackPreferred(cleanPrimary, usedFallback)
                return resp
            } catch (io: IOException) {
                lastIoError = io
                if (!hasNext) {
                    return lastResponse ?: throw io
                }
            }
        }
        return lastResponse ?: throw (lastIoError ?: IOException("Request failed"))
    }

    private fun executeSingleRequest(
        method: String,
        cleanBase: String,
        path: String,
        token: String,
        jsonBody: String? = null,
        readTimeoutMs: Int = READ_TIMEOUT_MS
    ): Pair<Int, String> {
        val conn = (URL("$cleanBase$path").openConnection() as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = readTimeoutMs
            useCaches = false
            setRequestProperty("Accept", "application/json")
            setRequestProperty("Authorization", "Bearer ${token.trim()}")
            if (jsonBody != null) {
                doOutput = true
                setRequestProperty("Content-Type", "application/json; charset=utf-8")
            }
        }

        return try {
            if (jsonBody != null) {
                OutputStreamWriter(conn.outputStream, Charsets.UTF_8).use { writer ->
                    writer.write(jsonBody)
                    writer.flush()
                }
            }
            val statusCode = conn.responseCode
            val stream = if (statusCode in 200..299) conn.inputStream else conn.errorStream
            val body = stream?.let { input ->
                BufferedReader(InputStreamReader(input, Charsets.UTF_8)).use { it.readText() }
            }.orEmpty()
            statusCode to body
        } finally {
            conn.disconnect()
        }
    }
}

/**
 * Private SharedPreferences persistence for controller binding & preferences.
 * `allowBackup="false"` is configured in `AndroidManifest.xml`.
 */
class BindStore(context: Context) {

    private val prefs: SharedPreferences =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    var controllerUrl: String
        get() = prefs.getString(KEY_CONTROLLER_URL, "") ?: ""
        set(value) = prefs.edit().putString(KEY_CONTROLLER_URL, value.trim().trimEnd('/')).apply()

    var fallbackControllerUrl: String?
        get() = prefs.getString(KEY_FALLBACK_CONTROLLER_URL, null)
            ?.trim()
            ?.trimEnd('/')
            ?.takeIf { it.isNotEmpty() }
        set(value) {
            val clean = value?.trim()?.trimEnd('/').orEmpty()
            prefs.edit().apply {
                if (clean.isEmpty()) remove(KEY_FALLBACK_CONTROLLER_URL)
                else putString(KEY_FALLBACK_CONTROLLER_URL, clean)
            }.apply()
        }

    var masterToken: String
        get() = prefs.getString(KEY_MASTER_TOKEN, "") ?: ""
        set(value) = prefs.edit().putString(KEY_MASTER_TOKEN, value.trim()).apply()

    var activeHostId: String
        get() = prefs.getString(KEY_ACTIVE_HOST_ID, "") ?: ""
        set(value) = prefs.edit().putString(KEY_ACTIVE_HOST_ID, value.trim()).apply()

    var deviceId: String
        get() {
            val existing = prefs.getString(KEY_DEVICE_ID, "") ?: ""
            if (existing.isNotBlank()) return existing
            val generated = "android-${UUID.randomUUID().toString().take(8)}"
            prefs.edit().putString(KEY_DEVICE_ID, generated).apply()
            return generated
        }
        set(value) = prefs.edit().putString(KEY_DEVICE_ID, value.trim()).apply()

    var peerAddr: String
        get() = prefs.getString(KEY_PEER_ADDR, "") ?: ""
        set(value) = prefs.edit().putString(KEY_PEER_ADDR, value.trim()).apply()

    var pskB64: String
        get() = prefs.getString(KEY_PSK_B64, "") ?: ""
        set(value) = prefs.edit().putString(KEY_PSK_B64, value.trim()).apply()

    var enableFec: Boolean
        get() = prefs.getBoolean(KEY_ENABLE_FEC, true)
        set(value) = prefs.edit().putBoolean(KEY_ENABLE_FEC, value).apply()

    var enableVpnMode: Boolean
        get() = prefs.getBoolean(KEY_ENABLE_VPN_MODE, false)
        set(value) = prefs.edit().putBoolean(KEY_ENABLE_VPN_MODE, value).apply()

    var fileBrowserGridMode: Boolean
        get() = prefs.getBoolean(KEY_FILE_BROWSER_GRID_MODE, false)
        set(value) = prefs.edit().putBoolean(KEY_FILE_BROWSER_GRID_MODE, value).apply()

    /** "system" | "light" | "dark" (default "system") */
    var themeMode: String
        get() = prefs.getString(KEY_THEME_MODE, "system")?.takeIf {
            it == "system" || it == "light" || it == "dark"
        } ?: "system"
        set(value) {
            val normalized = if (value == "light" || value == "dark") value else "system"
            prefs.edit().putString(KEY_THEME_MODE, normalized).apply()
        }

    fun isBound(): Boolean = controllerUrl.isNotBlank() && masterToken.isNotBlank()

    fun save(
        controllerUrl: String,
        token: String,
        fallbackControllerUrl: String? = null
    ) {
        saveBind(
            BindPayload(
                controllerUrl = controllerUrl,
                token = token,
                fallbackControllerUrl = fallbackControllerUrl
            )
        )
    }

    fun load(): BindPayload? {
        val url = controllerUrl.trim().trimEnd('/')
        val tok = masterToken.trim()
        if (url.isEmpty() || tok.isEmpty()) return null
        return BindPayload(
            controllerUrl = url,
            token = tok,
            fallbackControllerUrl = fallbackControllerUrl
        )
    }

    fun saveBind(payload: BindPayload) {
        val cleanFallback = payload.fallbackControllerUrl?.trim()?.trimEnd('/').orEmpty()
        prefs.edit()
            .putString(KEY_CONTROLLER_URL, payload.controllerUrl.trim().trimEnd('/'))
            .putString(KEY_MASTER_TOKEN, payload.token.trim())
            .apply {
                if (cleanFallback.isEmpty()) {
                    remove(KEY_FALLBACK_CONTROLLER_URL)
                } else {
                    putString(KEY_FALLBACK_CONTROLLER_URL, cleanFallback)
                }
            }
            .apply()
    }

    fun clearBind() {
        prefs.edit()
            .remove(KEY_CONTROLLER_URL)
            .remove(KEY_FALLBACK_CONTROLLER_URL)
            .remove(KEY_MASTER_TOKEN)
            .remove(KEY_ACTIVE_HOST_ID)
            .apply()
    }

    fun loadCustomShortcuts(hostId: String): List<ShortcutEntry> {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return emptyList()
        val raw = prefs.getString("$KEY_CUSTOM_SHORTCUTS_PREFIX$cleanHost", null) ?: return emptyList()
        return runCatching {
            val arr = JSONArray(raw)
            buildList {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val path = obj.optString("path", "").trim()
                    if (path.isNotEmpty()) {
                        val label = obj.optString("label", "").trim().ifBlank {
                            path.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\').ifBlank { path }
                        }
                        add(ShortcutEntry(label = label, path = path, kind = "custom"))
                    }
                }
            }
        }.getOrDefault(emptyList())
    }

    fun saveCustomShortcuts(hostId: String, shortcuts: List<ShortcutEntry>) {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return
        val arr = JSONArray()
        shortcuts.forEach { sc ->
            if (sc.path.isNotBlank()) {
                arr.put(
                    JSONObject()
                        .put("label", sc.label.trim())
                        .put("path", sc.path.trim())
                        .put("kind", "custom")
                )
            }
        }
        prefs.edit()
            .putString("$KEY_CUSTOM_SHORTCUTS_PREFIX$cleanHost", arr.toString())
            .apply()
    }

    fun addCustomShortcut(hostId: String, path: String, label: String): List<ShortcutEntry> {
        val cleanPath = path.trim()
        if (hostId.isBlank() || cleanPath.isEmpty()) return loadCustomShortcuts(hostId)
        val normalizedTarget = normalizeShortcutKey(cleanPath)
        val current = loadCustomShortcuts(hostId)
            .filterNot { normalizeShortcutKey(it.path) == normalizedTarget }
        val resolvedLabel = label.trim().ifBlank {
            cleanPath.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\').ifBlank { cleanPath }
        }
        val next = listOf(ShortcutEntry(label = resolvedLabel, path = cleanPath, kind = "custom")) + current
        saveCustomShortcuts(hostId, next)
        return next
    }

    fun removeCustomShortcut(hostId: String, path: String): List<ShortcutEntry> {
        val normalizedTarget = normalizeShortcutKey(path)
        val next = loadCustomShortcuts(hostId)
            .filterNot { normalizeShortcutKey(it.path) == normalizedTarget }
        saveCustomShortcuts(hostId, next)
        return next
    }

    fun renameCustomShortcut(hostId: String, path: String, newLabel: String): List<ShortcutEntry> {
        val cleanLabel = newLabel.trim()
        if (hostId.isBlank() || cleanLabel.isEmpty()) return loadCustomShortcuts(hostId)
        val normalizedTarget = normalizeShortcutKey(path)
        val next = loadCustomShortcuts(hostId).map { sc ->
            if (normalizeShortcutKey(sc.path) == normalizedTarget) {
                sc.copy(label = cleanLabel)
            } else {
                sc
            }
        }
        saveCustomShortcuts(hostId, next)
        return next
    }

    fun loadShortcutPrefs(hostId: String): HostShortcutPrefs {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return HostShortcutPrefs()
        val raw = prefs.getString("$KEY_SHORTCUT_PREFS_PREFIX$cleanHost", null) ?: return HostShortcutPrefs()
        return runCatching {
            val obj = JSONObject(raw)
            val hiddenArr = obj.optJSONArray("hidden")
            val hidden = LinkedHashSet<String>()
            if (hiddenArr != null) {
                for (i in 0 until hiddenArr.length()) {
                    val key = normalizeShortcutPathKey(hiddenArr.optString(i, ""))
                    if (key.isNotEmpty()) hidden.add(key)
                }
            }
            val labelsObj = obj.optJSONObject("labels")
            val labels = LinkedHashMap<String, String>()
            if (labelsObj != null) {
                val keys = labelsObj.keys()
                while (keys.hasNext()) {
                    val rawKey = keys.next()
                    val normKey = normalizeShortcutPathKey(rawKey)
                    val label = labelsObj.optString(rawKey, "").trim()
                    if (normKey.isNotEmpty() && label.isNotEmpty()) {
                        labels[normKey] = label
                    }
                }
            }
            val orderArr = obj.optJSONArray("order")
            val order = ArrayList<String>()
            if (orderArr != null) {
                for (i in 0 until orderArr.length()) {
                    val key = normalizeShortcutPathKey(orderArr.optString(i, ""))
                    if (key.isNotEmpty() && key !in order) order.add(key)
                }
            }
            HostShortcutPrefs(
                hiddenPaths = hidden,
                labelOverrides = labels,
                orderedPaths = order
            )
        }.getOrDefault(HostShortcutPrefs())
    }

    fun saveShortcutPrefs(hostId: String, prefsModel: HostShortcutPrefs) {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return
        val hiddenArr = JSONArray()
        prefsModel.hiddenPaths
            .map { normalizeShortcutPathKey(it) }
            .filter { it.isNotEmpty() }
            .distinct()
            .forEach { hiddenArr.put(it) }

        val labelsObj = JSONObject()
        prefsModel.labelOverrides.forEach { (rawPath, rawLabel) ->
            val key = normalizeShortcutPathKey(rawPath)
            val label = rawLabel.trim()
            if (key.isNotEmpty() && label.isNotEmpty()) {
                labelsObj.put(key, label)
            }
        }

        val orderArr = JSONArray()
        prefsModel.orderedPaths
            .map { normalizeShortcutPathKey(it) }
            .filter { it.isNotEmpty() }
            .distinct()
            .forEach { orderArr.put(it) }

        val payload = JSONObject()
            .put("hidden", hiddenArr)
            .put("labels", labelsObj)
            .put("order", orderArr)
        prefs.edit()
            .putString("$KEY_SHORTCUT_PREFS_PREFIX$cleanHost", payload.toString())
            .apply()
    }

    fun clearShortcutPrefs(hostId: String) {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return
        prefs.edit().remove("$KEY_SHORTCUT_PREFS_PREFIX$cleanHost").apply()
    }

    private fun normalizeShortcutKey(path: String): String = normalizeShortcutPathKey(path)

    fun loadDefaultHomeDir(hostId: String): String? {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return null
        return prefs.getString("$KEY_DEFAULT_HOME_PREFIX$cleanHost", null)?.trim()?.takeIf { it.isNotEmpty() }
    }

    fun saveDefaultHomeDir(hostId: String, path: String) {
        val cleanHost = hostId.trim()
        val cleanPath = path.trim()
        if (cleanHost.isEmpty() || cleanPath.isEmpty()) return
        prefs.edit().putString("$KEY_DEFAULT_HOME_PREFIX$cleanHost", cleanPath).apply()
    }

    fun clearDefaultHomeDir(hostId: String) {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return
        prefs.edit().remove("$KEY_DEFAULT_HOME_PREFIX$cleanHost").apply()
    }

    fun loadVideoResumePositionMs(key: String): Long {
        val cleanKey = key.trim()
        if (cleanKey.isEmpty()) return 0L
        val map = readVideoResumeMap()
        return map[cleanKey]?.first?.coerceAtLeast(0L) ?: 0L
    }

    fun saveVideoResumePositionMs(key: String, posMs: Long) {
        val cleanKey = key.trim()
        if (cleanKey.isEmpty()) return
        if (posMs <= VIDEO_RESUME_MIN_MS) {
            clearVideoResumePosition(cleanKey)
            return
        }
        val map = readVideoResumeMap()
        map[cleanKey] = posMs to System.currentTimeMillis()
        val pruned = pruneVideoResumeEntries(map, VIDEO_RESUME_MAX_ENTRIES)
        writeVideoResumeMap(pruned)
    }

    fun clearVideoResumePosition(key: String) {
        val cleanKey = key.trim()
        if (cleanKey.isEmpty()) return
        val map = readVideoResumeMap()
        if (map.remove(cleanKey) != null) {
            writeVideoResumeMap(map)
        }
    }

    private fun readVideoResumeMap(): LinkedHashMap<String, Pair<Long, Long>> {
        val raw = prefs.getString(KEY_VIDEO_RESUME_MAP, null) ?: return LinkedHashMap()
        return runCatching {
            val obj = JSONObject(raw)
            val map = LinkedHashMap<String, Pair<Long, Long>>()
            val keys = obj.keys()
            while (keys.hasNext()) {
                val k = keys.next()
                val entryObj = obj.optJSONObject(k)
                if (entryObj != null) {
                    val pos = entryObj.optLong("pos", 0L)
                    val ts = entryObj.optLong("ts", 0L)
                    if (pos > 0L) {
                        map[k] = pos to ts
                    }
                } else {
                    val pos = obj.optLong(k, 0L)
                    if (pos > 0L) {
                        map[k] = pos to 0L
                    }
                }
            }
            map
        }.getOrDefault(LinkedHashMap())
    }

    private fun writeVideoResumeMap(map: Map<String, Pair<Long, Long>>) {
        val obj = JSONObject()
        map.forEach { (k, v) ->
            obj.put(
                k,
                JSONObject()
                    .put("pos", v.first)
                    .put("ts", v.second)
            )
        }
        prefs.edit().putString(KEY_VIDEO_RESUME_MAP, obj.toString()).apply()
    }

    companion object {
        private const val PREFS_NAME = "p2p_remote_bind"
        private const val KEY_CONTROLLER_URL = "controller_url"
        private const val KEY_FALLBACK_CONTROLLER_URL = "fallback_controller_url"
        private const val KEY_MASTER_TOKEN = "master_token"
        private const val KEY_ACTIVE_HOST_ID = "active_host_id"
        private const val KEY_DEVICE_ID = "device_id"
        private const val KEY_PEER_ADDR = "peer_addr"
        private const val KEY_PSK_B64 = "psk_b64"
        private const val KEY_ENABLE_FEC = "enable_fec"
        private const val KEY_ENABLE_VPN_MODE = "enable_vpn_mode"
        private const val KEY_FILE_BROWSER_GRID_MODE = "file_browser_grid_mode"
        private const val KEY_THEME_MODE = "theme_mode"
        private const val KEY_CUSTOM_SHORTCUTS_PREFIX = "custom_shortcuts_"
        private const val KEY_SHORTCUT_PREFS_PREFIX = "shortcut_prefs_"
        private const val KEY_DEFAULT_HOME_PREFIX = "default_home_dir_"
        private const val KEY_VIDEO_RESUME_MAP = "video_resume_positions"
    }
}
