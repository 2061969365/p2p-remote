package com.p2premote.app

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap
import kotlin.math.roundToInt

private const val THUMB_CACHE_MAX_BYTES = 8 * 1024 * 1024
private const val THUMB_NEGATIVE_TTL_MS = 60_000L
private const val THUMB_NEGATIVE_PRUNE_THRESHOLD = 1024
private const val MAX_THUMB_RESPONSE_BYTES = 256 * 1024
private const val MAX_THUMB_EDGE_PX = 360

private val directThumbSemaphore = Semaphore(permits = 3)
private val proxyThumbSemaphore = Semaphore(permits = 2)

object ThumbnailMemoryCache {
    private val cache = object : LruCache<String, Bitmap>(THUMB_CACHE_MAX_BYTES) {
        override fun sizeOf(key: String, value: Bitmap): Int {
            return value.allocationByteCount.coerceAtLeast(1)
        }
    }

    private val negativeCache = ConcurrentHashMap<String, Long>()

    fun get(key: String): Bitmap? {
        val bmp = cache.get(key) ?: return null
        if (bmp.isRecycled) {
            cache.remove(key)
            return null
        }
        return bmp
    }

    fun put(key: String, bitmap: Bitmap) {
        if (bitmap.isRecycled) return
        negativeCache.remove(key)
        cache.put(key, bitmap)
    }

    fun clearForHost(hostId: String) {
        if (hostId.isBlank()) return
        val prefix = "$hostId|"
        val matchingKeys = cache.snapshot()?.keys?.filter { it.startsWith(prefix) }.orEmpty()
        matchingKeys.forEach { cache.remove(it) }
        negativeCache.keys.removeIf { it.startsWith(prefix) }
    }

    fun clearAll() {
        cache.evictAll()
        negativeCache.clear()
    }

    internal fun isNegativelyCached(
        key: String,
        nowMs: Long = System.currentTimeMillis(),
    ): Boolean {
        val expiresAt = negativeCache[key] ?: return false
        if (nowMs >= expiresAt) {
            negativeCache.remove(key, expiresAt)
            return false
        }
        return true
    }

    internal fun markNegative(
        key: String,
        nowMs: Long = System.currentTimeMillis(),
    ) {
        if (negativeCache.size >= THUMB_NEGATIVE_PRUNE_THRESHOLD) {
            negativeCache.entries.removeIf { (_, expiresAt) -> nowMs >= expiresAt }
        }
        negativeCache[key] = nowMs + THUMB_NEGATIVE_TTL_MS
    }
}

private sealed class ThumbFetchOutcome {
    class Ok(val bytes: ByteArray) : ThumbFetchOutcome()
    data object Unsupported : ThumbFetchOutcome()
    data object TransientFailure : ThumbFetchOutcome()
}

private suspend fun fetchSingleThumbnailUrl(
    url: String,
    authToken: String?,
    useProxyTimeouts: Boolean,
): ThumbFetchOutcome {
    currentCoroutineContext().ensureActive()
    val conn = (URL(url).openConnection() as HttpURLConnection).apply {
        requestMethod = "GET"
        connectTimeout = if (useProxyTimeouts) 5_000 else 2_500
        readTimeout = if (useProxyTimeouts) 8_000 else 4_000
        useCaches = false
        if (!authToken.isNullOrBlank()) {
            setRequestProperty("Authorization", "Bearer ${authToken.trim()}")
        }
    }
    val cancelHandle = currentCoroutineContext()[Job]?.invokeOnCompletion { cause ->
        if (cause != null) {
            runCatching { conn.disconnect() }
        }
    }
    return try {
        val code = conn.responseCode
        when {
            code in 200..299 -> {
                val contentLen = conn.contentLengthLong
                if (contentLen > MAX_THUMB_RESPONSE_BYTES.toLong()) {
                    return ThumbFetchOutcome.TransientFailure
                }
                val initialCap = if (contentLen in 1L..MAX_THUMB_RESPONSE_BYTES.toLong()) {
                    contentLen.toInt()
                } else {
                    16 * 1024
                }
                val out = ByteArrayOutputStream(initialCap)
                val buf = ByteArray(16 * 1024)
                var total = 0
                conn.inputStream.use { input ->
                    while (true) {
                        currentCoroutineContext().ensureActive()
                        val read = input.read(buf)
                        if (read < 0) break
                        if (read == 0) continue
                        total += read
                        if (total > MAX_THUMB_RESPONSE_BYTES) {
                            return ThumbFetchOutcome.TransientFailure
                        }
                        out.write(buf, 0, read)
                    }
                }
                val bytes = out.toByteArray()
                if (bytes.isEmpty()) ThumbFetchOutcome.TransientFailure else ThumbFetchOutcome.Ok(bytes)
            }
            code == 404 || code == 415 || code == 501 -> ThumbFetchOutcome.Unsupported
            else -> ThumbFetchOutcome.TransientFailure
        }
    } catch (ce: CancellationException) {
        throw ce
    } catch (_: Throwable) {
        currentCoroutineContext().ensureActive()
        ThumbFetchOutcome.TransientFailure
    } finally {
        cancelHandle?.dispose()
        runCatching { conn.disconnect() }
    }
}

private suspend fun fetchThumbnailBytes(
    primaryUrl: String,
    fallbackUrl: String?,
    authToken: String?,
    isProxyChannel: Boolean,
): ThumbFetchOutcome {
    val primarySlow = isProxyChannel || !isLoopbackUrl(primaryUrl)
    val primaryResult = fetchSingleThumbnailUrl(
        url = primaryUrl,
        authToken = authToken,
        useProxyTimeouts = primarySlow,
    )
    if (primaryResult !is ThumbFetchOutcome.TransientFailure) {
        return primaryResult
    }
    if (!fallbackUrl.isNullOrBlank() && fallbackUrl != primaryUrl) {
        val fallbackSlow = isProxyChannel || !isLoopbackUrl(fallbackUrl)
        return fetchSingleThumbnailUrl(
            url = fallbackUrl,
            authToken = authToken,
            useProxyTimeouts = fallbackSlow,
        )
    }
    return primaryResult
}

private fun decodeBoundedThumbnail(
    bytes: ByteArray,
    maxEdgePx: Int = MAX_THUMB_EDGE_PX,
): Bitmap? {
    if (bytes.isEmpty()) return null
    val bounds = BitmapFactory.Options().apply {
        inJustDecodeBounds = true
    }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    val outW = bounds.outWidth
    val outH = bounds.outHeight
    if (outW <= 0 || outH <= 0) return null

    var sampleSize = 1
    while ((outW / sampleSize) > maxEdgePx * 2 || (outH / sampleSize) > maxEdgePx * 2) {
        sampleSize *= 2
    }

    val decodeOpts = BitmapFactory.Options().apply {
        inSampleSize = sampleSize
        inPreferredConfig = Bitmap.Config.ARGB_8888
    }
    val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, decodeOpts) ?: return null
    val w = decoded.width
    val h = decoded.height
    if (w <= maxEdgePx && h <= maxEdgePx) {
        return decoded
    }
    val scale = maxEdgePx.toFloat() / maxOf(w, h).toFloat()
    val targetW = (w * scale).roundToInt().coerceAtLeast(1)
    val targetH = (h * scale).roundToInt().coerceAtLeast(1)
    val scaled = Bitmap.createScaledBitmap(decoded, targetW, targetH, true)
    if (scaled !== decoded) {
        decoded.recycle()
    }
    return scaled
}

@Composable
fun FileThumbnailBadge(
    hostId: String,
    entry: FileEntry,
    previewKind: String,
    badgeBg: Color,
    badgeIcon: ImageVector,
    badgeTint: Color,
    thumbUrl: String?,
    fallbackThumbUrl: String?,
    authToken: String?,
    isProxyChannel: Boolean,
    isPaused: Boolean,
    modifier: Modifier = Modifier.size(40.dp),
    cornerRadius: Dp = 10.dp,
    placeholderIconSize: Dp = 20.dp,
    videoPlayBadgeSize: Dp = 16.dp,
) {
    val isEligible = (previewKind == "image" || previewKind == "video") && !entry.isDir
    val thumbKey = remember(hostId, entry.path, entry.size, entry.modifiedUnix) {
        "$hostId|${entry.path}|${entry.size}|${entry.modifiedUnix}"
    }
    var bitmap by remember(thumbKey) {
        mutableStateOf(if (isEligible) ThumbnailMemoryCache.get(thumbKey) else null)
    }

    LaunchedEffect(thumbKey, thumbUrl, fallbackThumbUrl, isPaused, isProxyChannel) {
        if (!isEligible || isPaused || thumbUrl.isNullOrBlank()) return@LaunchedEffect

        val instant = ThumbnailMemoryCache.get(thumbKey)
        if (instant != null) {
            bitmap = instant
            return@LaunchedEffect
        }
        if (ThumbnailMemoryCache.isNegativelyCached(thumbKey)) {
            return@LaunchedEffect
        }

        val loaded = withContext(Dispatchers.IO) {
            val semaphore = if (isProxyChannel) proxyThumbSemaphore else directThumbSemaphore
            semaphore.withPermit {
                currentCoroutineContext().ensureActive()
                ThumbnailMemoryCache.get(thumbKey)?.let { return@withPermit it }
                if (ThumbnailMemoryCache.isNegativelyCached(thumbKey)) {
                    return@withPermit null
                }
                when (
                    val outcome = fetchThumbnailBytes(
                        primaryUrl = thumbUrl,
                        fallbackUrl = fallbackThumbUrl,
                        authToken = authToken,
                        isProxyChannel = isProxyChannel,
                    )
                ) {
                    is ThumbFetchOutcome.Ok -> {
                        currentCoroutineContext().ensureActive()
                        val decoded = runCatching { decodeBoundedThumbnail(outcome.bytes) }.getOrNull()
                        if (decoded != null) {
                            ThumbnailMemoryCache.put(thumbKey, decoded)
                        }
                        decoded
                    }
                    ThumbFetchOutcome.Unsupported -> {
                        ThumbnailMemoryCache.markNegative(thumbKey)
                        null
                    }
                    ThumbFetchOutcome.TransientFailure -> null
                }
            }
        }
        if (loaded != null && !loaded.isRecycled) {
            bitmap = loaded
        }
    }

    val activeBitmap = bitmap?.takeUnless { it.isRecycled }
    Box(
        modifier = modifier
            .clip(RoundedCornerShape(cornerRadius)),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            color = badgeBg,
            shape = RoundedCornerShape(cornerRadius),
            modifier = Modifier.fillMaxSize(),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = badgeIcon,
                    contentDescription = null,
                    tint = badgeTint,
                    modifier = Modifier.size(placeholderIconSize),
                )
            }
        }
        if (activeBitmap != null) {
            val imageBitmap = remember(activeBitmap) { activeBitmap.asImageBitmap() }
            Image(
                bitmap = imageBitmap,
                contentDescription = entry.name,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
            )
            if (previewKind == "video") {
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(if (videoPlayBadgeSize >= 22.dp) 6.dp else 3.dp)
                        .size(videoPlayBadgeSize)
                        .clip(CircleShape)
                        .background(Color(0xB3000000)),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.PlayArrow,
                        contentDescription = null,
                        tint = Color.White,
                        modifier = Modifier.size((videoPlayBadgeSize.value * 0.68f).dp),
                    )
                }
            }
        }
    }
}
