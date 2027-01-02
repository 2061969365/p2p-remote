package com.p2premote.app

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.pm.ActivityInfo
import android.graphics.Bitmap
import android.graphics.Color as AndroidColor
import android.graphics.pdf.PdfRenderer
import android.media.AudioManager
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.util.Log
import android.util.LruCache
import android.view.LayoutInflater
import android.view.WindowManager
import androidx.activity.compose.BackHandler
import androidx.annotation.OptIn
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Brightness6
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Download
import androidx.compose.material.icons.rounded.FastForward
import androidx.compose.material.icons.rounded.FastRewind
import androidx.compose.material.icons.rounded.Forward10
import androidx.compose.material.icons.rounded.AspectRatio
import androidx.compose.material.icons.rounded.FitScreen
import androidx.compose.material.icons.rounded.Fullscreen
import androidx.compose.material.icons.rounded.FullscreenExit
import androidx.compose.material.icons.rounded.LockOpen
import androidx.compose.material.icons.rounded.MusicNote
import androidx.compose.material.icons.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Replay10
import androidx.compose.material.icons.rounded.ScreenLockPortrait
import androidx.compose.material.icons.rounded.ScreenRotation
import androidx.compose.material.icons.rounded.SkipNext
import androidx.compose.material.icons.rounded.SkipPrevious
import androidx.compose.material.icons.rounded.Speed
import androidx.compose.material.icons.rounded.TableChart
import androidx.compose.material.icons.rounded.VolumeOff
import androidx.compose.material.icons.rounded.VolumeUp
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.content.FileProvider
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.VideoSize
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.datasource.HttpDataSource
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.SeekParameters
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.extractor.DefaultExtractorsFactory
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.xml.sax.Attributes
import org.xml.sax.InputSource
import org.xml.sax.SAXException
import org.xml.sax.helpers.DefaultHandler
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.Locale
import java.util.zip.ZipInputStream
import javax.xml.parsers.SAXParser
import javax.xml.parsers.SAXParserFactory
import kotlin.math.abs
import kotlin.math.roundToInt

private val PreviewCard: Color @Composable get() = LocalD1Palette.current.card
private val PreviewCanvas: Color @Composable get() = LocalD1Palette.current.canvas
private val PreviewSurfaceElevated: Color @Composable get() = LocalD1Palette.current.surfaceElevated
private val PreviewBorder: Color @Composable get() = LocalD1Palette.current.border
private val PreviewInkPrimary: Color @Composable get() = LocalD1Palette.current.inkPrimary
private val PreviewInkSecondary: Color @Composable get() = LocalD1Palette.current.inkSecondary
private val PreviewInkMuted: Color @Composable get() = LocalD1Palette.current.inkMuted
private val PreviewCobalt: Color @Composable get() = LocalD1Palette.current.cobalt
private val PreviewCobaltSoft: Color @Composable get() = LocalD1Palette.current.cobaltSoft
private val PreviewGreen: Color @Composable get() = LocalD1Palette.current.green
private val PreviewAmber: Color @Composable get() = LocalD1Palette.current.amber
private val PreviewViolet: Color @Composable get() = LocalD1Palette.current.violet
private val PreviewVioletSoft: Color @Composable get() = LocalD1Palette.current.violetSoft
private val PreviewDanger: Color @Composable get() = LocalD1Palette.current.danger
private val PreviewSlate: Color @Composable get() = LocalD1Palette.current.slate
private val PreviewSlateSoft: Color @Composable get() = LocalD1Palette.current.slateSoft
private val PreviewTnumStyle = TextStyle(fontFeatureSettings = "tnum")

/**
 * Chooses default fullscreen orientation from video dimensions:
 * vertical videos (`videoHeight > videoWidth`) open in `"portrait"`;
 * landscape, square, or unknown dimensions open in `"landscape"`.
 */
internal fun preferredFullscreenOrientation(videoWidth: Int, videoHeight: Int): String {
    return if (videoHeight > videoWidth) "portrait" else "landscape"
}

private val VIDEO_EXTENSIONS = setOf(
    "mp4", "mkv", "ts", "m2ts", "mts", "webm", "mov", "flv", "f4v", "m4v",
    "3gp", "3g2", "avi", "wmv", "asf", "rmvb", "rm", "vob", "mpg", "mpeg", "ogv", "mxf"
)
private val AUDIO_EXTENSIONS = setOf(
    "mp3", "wav", "flac", "ogg", "aac", "m4a", "opus", "wma", "amr", "aiff", "aif", "ape"
)
private val IMAGE_EXTENSIONS = setOf(
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "heic", "heif"
)
private val TEXT_FILENAMES = setOf(
    "dockerfile", "makefile", "readme", "license", ".gitignore", ".env", ".editorconfig"
)
private val TEXT_EXTENSIONS = setOf(
    "txt", "md", "markdown", "log", "json", "yaml", "yml", "toml", "ini",
    "cfg", "conf", "xml", "html", "htm", "css", "js", "mjs", "cjs",
    "tsx", "jsx", "py", "rs", "go", "kt", "kts", "java", "c", "h", "cpp",
    "hpp", "cs", "sh", "bat", "ps1", "sql", "csv", "env", "properties", "gradle"
)

/**
 * Classifies remote filenames into preview kinds.
 * Note: `.ts`, `.m2ts`, `.mts` are classified as MPEG-TS video (NOT TypeScript text).
 */
internal fun classifyMediaAndDocPreviewKind(name: String): String {
    val lower = name.trim().lowercase(Locale.US)
    if (lower.isEmpty()) return "none"
    val ext = lower.substringAfterLast('.', "")
    return when {
        ext in VIDEO_EXTENSIONS -> "video"
        ext in AUDIO_EXTENSIONS -> "audio"
        ext in IMAGE_EXTENSIONS -> "image"
        ext == "pdf" -> "pdf"
        ext == "docx" -> "docx"
        ext == "xlsx" -> "xlsx"
        lower in TEXT_FILENAMES || ext in TEXT_EXTENSIONS -> "text"
        else -> "none"
    }
}

private fun Context.findActivity(): Activity? {
    var current: Context? = this
    while (current is ContextWrapper) {
        if (current is Activity) return current
        current = current.baseContext
    }
    return null
}

private fun formatPlaybackDurationMs(ms: Long): String {
    val totalSec = (ms.coerceAtLeast(0L)) / 1000L
    val hours = totalSec / 3600L
    val mins = (totalSec % 3600L) / 60L
    val secs = totalSec % 60L
    return if (hours > 0L) {
        String.format(Locale.US, "%d:%02d:%02d", hours, mins, secs)
    } else {
        String.format(Locale.US, "%02d:%02d", mins, secs)
    }
}

object PreviewCacheManager {
    private val sweepScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private const val TEMP_FILE_MAX_AGE_MS = 2L * 60_000L

    fun previewDir(context: Context): File = File(context.cacheDir, "preview")

    fun sweepPreviewCache(
        context: Context,
        maxAgeMs: Long = 30L * 60_000L,
        maxTotalBytes: Long = 48L * 1024L * 1024L,
        keepPaths: Set<String> = emptySet(),
    ): Int {
        return sweepPreviewDirectory(
            dir = previewDir(context),
            nowMs = System.currentTimeMillis(),
            maxAgeMs = maxAgeMs,
            maxTotalBytes = maxTotalBytes,
            keepPaths = keepPaths,
        )
    }

    fun sweepPreviewDirectory(
        dir: File,
        nowMs: Long = System.currentTimeMillis(),
        maxAgeMs: Long = 30L * 60_000L,
        maxTotalBytes: Long = 48L * 1024L * 1024L,
        keepPaths: Set<String> = emptySet(),
    ): Int {
        if (!dir.exists() || !dir.isDirectory) return 0
        val normalizedKeep = HashSet<String>(keepPaths.size * 2)
        for (raw in keepPaths) {
            if (raw.isBlank()) continue
            normalizedKeep.add(raw)
            val f = File(raw)
            normalizedKeep.add(f.absolutePath)
            runCatching { f.canonicalPath }.getOrNull()?.let { normalizedKeep.add(it) }
        }

        fun isKept(file: File): Boolean {
            if (normalizedKeep.isEmpty()) return false
            if (file.absolutePath in normalizedKeep) return true
            val canonical = runCatching { file.canonicalPath }.getOrNull()
            return canonical != null && canonical in normalizedKeep
        }

        val files = dir.listFiles()?.filter { it.isFile } ?: return 0
        var deletedCount = 0
        val survivors = ArrayList<File>(files.size)

        for (file in files) {
            if (isKept(file)) {
                survivors.add(file)
                continue
            }
            val lowerName = file.name.lowercase(Locale.US)
            val isTemp = lowerName.endsWith(".part") || lowerName.endsWith(".tmp")
            val ageMs = (nowMs - file.lastModified()).coerceAtLeast(0L)
            if (isTemp && (maxAgeMs <= 0L || ageMs > TEMP_FILE_MAX_AGE_MS)) {
                if (runCatching { file.delete() }.getOrDefault(false)) {
                    deletedCount += 1
                }
                continue
            }
            if (ageMs > maxAgeMs) {
                if (runCatching { file.delete() }.getOrDefault(false)) {
                    deletedCount += 1
                }
                continue
            }
            survivors.add(file)
        }

        var totalBytes = survivors.sumOf { it.length().coerceAtLeast(0L) }
        if (totalBytes > maxTotalBytes) {
            val evictable = survivors
                .filterNot { isKept(it) }
                .sortedBy { it.lastModified() }
            for (file in evictable) {
                if (totalBytes <= maxTotalBytes) break
                val fileSize = file.length().coerceAtLeast(0L)
                if (runCatching { file.delete() }.getOrDefault(false)) {
                    deletedCount += 1
                    totalBytes -= fileSize
                }
            }
        }
        return deletedCount
    }

    fun sweepAsync(context: Context, maxAgeMs: Long = 10L * 60_000L) {
        val appContext = context.applicationContext ?: context
        sweepScope.launch {
            runCatching {
                sweepPreviewCache(context = appContext, maxAgeMs = maxAgeMs)
            }
        }
    }

    fun deleteFileQuietly(file: File?) {
        if (file == null) return
        runCatching {
            if (file.exists()) file.delete()
        }
        val parent = file.parentFile
        if (parent != null) {
            val siblingPart = File(parent, "${file.name}.part")
            runCatching {
                if (siblingPart.exists()) siblingPart.delete()
            }
        }
    }
}

private const val OFFICE_IN_MEMORY_MAX_BYTES = 8L * 1024L * 1024L

private val TextPreviewMemoryCache = object : LruCache<String, String>(4 * 1024 * 1024) {
    override fun sizeOf(key: String, value: String): Int {
        return (value.length * 2).coerceAtLeast(1)
    }
}

private val OfficeMemoryCache = object : LruCache<String, ByteArray>(12 * 1024 * 1024) {
    override fun sizeOf(key: String, value: ByteArray): Int {
        return value.size.coerceAtLeast(1)
    }
}

private class PreviewSizeLimitExceededException : Exception("文件体积超过内存预览上限")

private fun safePreviewCacheFile(
    context: Context,
    remotePath: String,
    fileName: String,
    modifiedUnix: Long = 0L
): File {
    val dir = PreviewCacheManager.previewDir(context).apply { mkdirs() }
    val digest = MessageDigest.getInstance("SHA-256")
        .digest("$remotePath|$modifiedUnix".toByteArray(Charsets.UTF_8))
        .joinToString("") { "%02x".format(it) }
        .take(12)
    val safeName = fileName
        .replace(Regex("[^A-Za-z0-9._-]"), "_")
        .ifBlank { "file.bin" }
        .takeLast(80)
    return File(dir, "${digest}_$safeName")
}

private fun openWithSystemApp(
    context: Context,
    file: File,
    mimeType: String,
    chooserTitle: String,
    onNotify: (String, Boolean) -> Unit
) {
    runCatching {
        val uri = FileProvider.getUriForFile(
            context,
            "${context.packageName}.fileprovider",
            file
        )
        val intent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, mimeType)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(Intent.createChooser(intent, chooserTitle))
    }.onFailure { err ->
        onNotify("未能打开外部应用：${err.message ?: "未找到支持的应用"}", true)
    }
}

private fun openStreamWithExternalPlayer(
    context: Context,
    streamUrl: String,
    isAudioOnly: Boolean,
    onNotify: (String, Boolean) -> Unit
) {
    runCatching {
        val mime = if (isAudioOnly) "audio/*" else "video/*"
        val intent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(Uri.parse(streamUrl), mime)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(Intent.createChooser(intent, "选择外部播放器"))
    }.onFailure { err ->
        onNotify("未找到可用的外部播放器：${err.message ?: "请先安装播放器"}", true)
    }
}

internal fun isLoopbackUrl(url: String?): Boolean {
    if (url.isNullOrBlank()) return false
    return url.startsWith("http://127.0.0.1") || url.startsWith("http://localhost")
}

internal fun inferredPreviewMimeType(fileName: String): String? {
    val ext = fileName.substringAfterLast('.', "").lowercase(Locale.US)
    return when (ext) {
        "mp4", "m4v" -> "video/mp4"
        "webm" -> "video/webm"
        "mov" -> "video/quicktime"
        "mkv" -> "video/x-matroska"
        "avi" -> "video/x-msvideo"
        "ogv" -> "video/ogg"
        "ts", "m2ts", "mts" -> "video/mp2t"
        "flv", "f4v" -> "video/x-flv"
        "wmv" -> "video/x-ms-wmv"
        "asf" -> "video/x-ms-asf"
        "rmvb", "rm" -> "application/vnd.rn-realmedia-vbr"
        "vob", "mpg", "mpeg" -> "video/mpeg"
        "3gp" -> "video/3gpp"
        "3g2" -> "video/3gpp2"
        "mxf" -> "application/mxf"
        "mp3" -> "audio/mpeg"
        "m4a" -> "audio/mp4"
        "aac" -> "audio/aac"
        "ogg", "opus" -> "audio/ogg"
        "wav" -> "audio/wav"
        "flac" -> "audio/flac"
        "wma" -> "audio/x-ms-wma"
        "amr" -> "audio/amr"
        "aiff", "aif" -> "audio/aiff"
        "ape" -> "audio/x-ape"
        else -> null
    }
}

@OptIn(UnstableApi::class)
internal fun describePlaybackError(error: PlaybackException, isAudio: Boolean): String {
    val label = if (isAudio) "音频" else "视频"
    val cause = error.cause
    val httpCode = (cause as? HttpDataSource.InvalidResponseCodeException)?.responseCode
    Log.e(
        "P2pPreview",
        "Media3 playback failed: code=${error.errorCodeName} (${error.errorCode}) httpCode=${httpCode ?: -1} cause=${cause?.javaClass?.simpleName}"
    )
    return when {
        httpCode == 401 -> "${label}流鉴权失败（HTTP 401），请重新绑定或检查访问令牌"
        httpCode == 403 -> "${label}代理通道未开启（HTTP 403），请在网络设置开启文件代理或等待直连恢复"
        httpCode == 404 -> "远端文件不存在或已被移动（HTTP 404）"
        httpCode == 502 || httpCode == 504 -> "主机连接超时或暂不可达（HTTP $httpCode），请重试或下载后查看"
        httpCode != null -> "${label}流加载失败（HTTP $httpCode），请重试或下载后查看"
        error.errorCode == PlaybackException.ERROR_CODE_IO_CLEARTEXT_NOT_PERMITTED ->
            "系统阻止了明文流连接，请检查应用网络权限或下载后查看"
        error.errorCode in PlaybackException.ERROR_CODE_IO_UNSPECIFIED..PlaybackException.ERROR_CODE_IO_READ_POSITION_OUT_OF_RANGE ->
            "网络读取超时或连接中断（${error.errorCodeName}），请重试或下载后查看"
        error.errorCode in PlaybackException.ERROR_CODE_PARSING_CONTAINER_MALFORMED..PlaybackException.ERROR_CODE_PARSING_MANIFEST_UNSUPPORTED ->
            "当前${label}封装格式暂不支持流式解析，可尝试「外部播放器打开」或下载后查看"
        error.errorCode in PlaybackException.ERROR_CODE_DECODER_INIT_FAILED..PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED ->
            "当前设备不支持该${label}编码硬解，建议点「外部播放器打开」或下载后播放"
        else -> "${label}暂时无法播放（${error.errorCodeName}），可重试、用外部播放器打开或下载后查看"
    }
}

internal suspend fun downloadBytesForPreview(
    streamUrl: String?,
    fallbackStreamUrl: String? = null,
    authToken: String,
    maxBytes: Long,
    onProgress: (done: Long, total: Long) -> Unit
): Result<ByteArray> = try {
    val candidateUrls = listOfNotNull(
        streamUrl?.takeIf { it.isNotBlank() },
        fallbackStreamUrl?.takeIf { it.isNotBlank() && it != streamUrl }
    )
    if (candidateUrls.isEmpty()) {
        Result.failure(IllegalStateException("无可用预览流地址"))
    } else {
        var lastResult: Result<ByteArray> = Result.failure(IllegalStateException("无可用预览流地址"))
        for (candidateUrl in candidateUrls) {
            lastResult = try {
                val conn = (URL(candidateUrl).openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = if (isLoopbackUrl(candidateUrl)) 2_500 else 10_000
                    readTimeout = 45_000
                    useCaches = false
                    if (authToken.isNotBlank()) {
                        setRequestProperty("Authorization", "Bearer ${authToken.trim()}")
                    }
                }
                try {
                    val code = conn.responseCode
                    if (code !in 200..299) {
                        error("HTTP $code")
                    }
                    val contentLen = conn.contentLengthLong
                    if (contentLen > maxBytes) {
                        throw PreviewSizeLimitExceededException()
                    }
                    val expected = contentLen.takeIf { it > 0L } ?: 0L
                    val initialCapacity = if (expected in 1L..maxBytes) expected.toInt() else 64 * 1024
                    val out = ByteArrayOutputStream(initialCapacity)
                    val buf = ByteArray(64 * 1024)
                    var done = 0L
                    var lastReport = 0L
                    conn.inputStream.use { input ->
                        while (true) {
                            currentCoroutineContext().ensureActive()
                            val read = input.read(buf)
                            if (read < 0) break
                            if (read == 0) continue
                            done += read
                            if (done > maxBytes) {
                                throw PreviewSizeLimitExceededException()
                            }
                            out.write(buf, 0, read)
                            val now = System.currentTimeMillis()
                            if (now - lastReport >= 100L) {
                                onProgress(done, expected)
                                lastReport = now
                            }
                        }
                    }
                    onProgress(done, expected.coerceAtLeast(done))
                    Result.success(out.toByteArray())
                } finally {
                    conn.disconnect()
                }
            } catch (ce: kotlinx.coroutines.CancellationException) {
                throw ce
            } catch (limitEx: PreviewSizeLimitExceededException) {
                lastResult = Result.failure(limitEx)
                break
            } catch (t: Throwable) {
                Result.failure(t)
            }
            if (lastResult.isSuccess) break
        }
        lastResult
    }
} catch (ce: kotlinx.coroutines.CancellationException) {
    throw ce
} catch (t: Throwable) {
    Result.failure(t)
}

internal suspend fun downloadFileForPreview(
    context: Context,
    entry: FileEntry,
    streamUrl: String?,
    authToken: String,
    activeChannel: String,
    hostId: String,
    onProgress: (done: Long, total: Long) -> Unit,
    fallbackStreamUrl: String? = null
): Result<File> = try {
    val targetFile = safePreviewCacheFile(context, entry.path, entry.name, entry.modifiedUnix)
    if (targetFile.exists() && entry.size > 0L && targetFile.length() == entry.size) {
        onProgress(entry.size, entry.size)
        Result.success(targetFile)
    } else if (targetFile.exists() && entry.size <= 0L && targetFile.length() > 0L) {
        onProgress(targetFile.length(), targetFile.length())
        Result.success(targetFile)
    } else {
        val partFile = File(targetFile.parentFile, "${targetFile.name}.part")
        val candidateUrls = listOfNotNull(
            streamUrl?.takeIf { it.isNotBlank() },
            fallbackStreamUrl?.takeIf { it.isNotBlank() && it != streamUrl }
        )
        var httpAttempt: Result<File> = Result.failure(IllegalStateException("无可用预览流地址"))
        for (candidateUrl in candidateUrls) {
            httpAttempt = try {
                val conn = (URL(candidateUrl).openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = if (isLoopbackUrl(candidateUrl)) 2_500 else 10_000
                    readTimeout = 45_000
                    useCaches = false
                    if (authToken.isNotBlank()) {
                        setRequestProperty("Authorization", "Bearer ${authToken.trim()}")
                    }
                }
                try {
                    val code = conn.responseCode
                    if (code !in 200..299) {
                        error("HTTP $code")
                    }
                    val expected = conn.contentLengthLong.takeIf { it > 0L } ?: entry.size.coerceAtLeast(0L)
                    val buf = ByteArray(128 * 1024)
                    var done = 0L
                    var lastReport = 0L
                    conn.inputStream.use { input ->
                        FileOutputStream(partFile).use { output ->
                            while (true) {
                                kotlinx.coroutines.currentCoroutineContext().ensureActive()
                                val read = input.read(buf)
                                if (read < 0) break
                                if (read == 0) continue
                                output.write(buf, 0, read)
                                done += read
                                val now = System.currentTimeMillis()
                                if (now - lastReport >= 100L) {
                                    onProgress(done, expected)
                                    lastReport = now
                                }
                            }
                            output.flush()
                        }
                    }
                    onProgress(done, expected.coerceAtLeast(done))
                    if (targetFile.exists()) targetFile.delete()
                    if (!partFile.renameTo(targetFile)) {
                        partFile.copyTo(targetFile, overwrite = true)
                        partFile.delete()
                    }
                    Result.success(targetFile)
                } finally {
                    conn.disconnect()
                }
            } catch (ce: kotlinx.coroutines.CancellationException) {
                runCatching { partFile.delete() }
                throw ce
            } catch (t: Throwable) {
                runCatching { partFile.delete() }
                Result.failure(t)
            }
            if (httpAttempt.isSuccess) break
        }

        if (httpAttempt.isSuccess) {
            httpAttempt
        } else if (activeChannel == "direct" && hostId.isNotBlank() && P2pForegroundService.isEngineActive()) {
            try {
                kotlinx.coroutines.currentCoroutineContext().ensureActive()
                val raw = P2pForegroundService.withActiveHandle { h ->
                    P2pNative.nativeFsDownloadPeer(h, hostId, entry.path, partFile.absolutePath)
                } ?: error("直连隧道已断开")
                val tr = P2pJsonParser.parseTransfer(raw)
                if (!tr.ok || !partFile.exists()) {
                    error(UserFacingMessages.transferErrorToChinese(tr.error, tr.errorCode))
                }
                val size = partFile.length()
                if (targetFile.exists()) targetFile.delete()
                if (!partFile.renameTo(targetFile)) {
                    partFile.copyTo(targetFile, overwrite = true)
                    partFile.delete()
                }
                onProgress(size, size)
                Result.success(targetFile)
            } catch (ce: kotlinx.coroutines.CancellationException) {
                runCatching { partFile.delete() }
                throw ce
            } catch (t: Throwable) {
                runCatching { partFile.delete() }
                Result.failure(t)
            }
        } else {
            Result.failure(httpAttempt.exceptionOrNull() ?: IllegalStateException("下载预览文件失败"))
        }
    }
} catch (ce: kotlinx.coroutines.CancellationException) {
    throw ce
} catch (t: Throwable) {
    Result.failure(t)
}

private fun formatPreviewSize(bytes: Long): String {
    return when {
        bytes < 1024L -> "$bytes B"
        bytes < 1024L * 1024L -> String.format(Locale.US, "%.1f KB", bytes / 1024.0)
        bytes < 1024L * 1024L * 1024L -> String.format(Locale.US, "%.1f MB", bytes / (1024.0 * 1024.0))
        else -> String.format(Locale.US, "%.2f GB", bytes / (1024.0 * 1024.0 * 1024.0))
    }
}

internal fun configurePreviewDialogWindow(
    win: android.view.Window,
    fullscreen: Boolean
) {
    WindowCompat.setDecorFitsSystemWindows(win, !fullscreen)
    if (fullscreen) {
        win.setLayout(
            android.view.ViewGroup.LayoutParams.MATCH_PARENT,
            android.view.ViewGroup.LayoutParams.MATCH_PARENT
        )
        win.setGravity(android.view.Gravity.FILL)
        win.setBackgroundDrawable(android.graphics.drawable.ColorDrawable(AndroidColor.BLACK))
        win.setDimAmount(1f)
        win.addFlags(android.view.WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS)
    } else {
        win.clearFlags(android.view.WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS)
        win.setLayout(
            android.view.ViewGroup.LayoutParams.MATCH_PARENT,
            android.view.ViewGroup.LayoutParams.WRAP_CONTENT
        )
        win.setGravity(android.view.Gravity.CENTER)
        win.setBackgroundDrawable(android.graphics.drawable.ColorDrawable(AndroidColor.TRANSPARENT))
        win.setDimAmount(0.5f)
    }
    if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.P) {
        val lp = win.attributes
        lp.layoutInDisplayCutoutMode = if (fullscreen) {
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R) {
                android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            } else {
                android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        } else {
            android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT
        }
        win.attributes = lp
    }
}

private fun appendCompatTranscodeQuery(url: String): String {
    if (url.contains("compat=")) return url
    return if (url.contains("?")) "$url&compat=1" else "$url?compat=1"
}

internal fun setSystemBarsHidden(
    activityWindow: android.view.Window?,
    dialogWindow: android.view.Window?,
    hidden: Boolean
) {
    listOfNotNull(activityWindow, dialogWindow).distinct().forEach { win ->
        if (win === dialogWindow || hidden) {
            WindowCompat.setDecorFitsSystemWindows(win, !hidden)
        }
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.P) {
            val lp = win.attributes
            lp.layoutInDisplayCutoutMode = if (hidden) {
                if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R) {
                    android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                } else {
                    android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
                }
            } else {
                android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT
            }
            win.attributes = lp
        }
        val controller = WindowCompat.getInsetsController(win, win.decorView)
        controller.systemBarsBehavior =
            WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        if (hidden) {
            controller.hide(WindowInsetsCompat.Type.systemBars())
        } else {
            controller.show(WindowInsetsCompat.Type.systemBars())
        }
    }
}

/**
 * Media3 ExoPlayer-based preview player for video streams.
 * Uses a single unified translucent Compose overlay controller (`useController = false` on PlayerView),
 * tuned 96 MB buffer for 4K playback, single unified seek + buffer progress bar,
 * 0.5x–3.0x speed popover, portrait/landscape fullscreen, and 3.5s auto-hide.
 */
@OptIn(UnstableApi::class)
@Composable
internal fun ExoVideoPreviewPlayer(
    streamUrl: String?,
    authToken: String,
    isAudioOnly: Boolean,
    fileName: String,
    fullscreenMode: String, // "none" | "portrait" | "landscape"
    onFullscreenModeChange: (String) -> Unit,
    onDownload: () -> Unit,
    onNotify: (String, Boolean) -> Unit,
    onClose: (() -> Unit)? = null,
    fallbackStreamUrl: String? = null,
    resumeKey: String? = null,
    loadResumePositionMs: ((String) -> Long)? = null,
    saveResumePositionMs: ((String, Long) -> Unit)? = null,
    clearResumePosition: ((String) -> Unit)? = null,
    onPrevVideo: (() -> Unit)? = null,
    onNextVideo: (() -> Unit)? = null,
    videoIndexLabel: String? = null
) {
    val context = LocalContext.current
    val view = LocalView.current
    val activity = remember(context) { context.findActivity() }
    val dialogWindow = remember(view) { (view.parent as? DialogWindowProvider)?.window }
    val audioManager = remember(context) { context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager }
    val touchSlop = LocalViewConfiguration.current.touchSlop

    if (streamUrl.isNullOrBlank()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Icon(
                Icons.Rounded.WarningAmber,
                contentDescription = null,
                tint = PreviewAmber,
                modifier = Modifier.size(32.dp)
            )
            Text(
                text = "当前通道暂不支持流式预览，可直接下载到本地播放。",
                fontSize = 13.sp,
                color = if (isAudioOnly) PreviewInkPrimary else Color.White,
                textAlign = TextAlign.Center
            )
            Button(
                onClick = onDownload,
                colors = ButtonDefaults.buttonColors(containerColor = PreviewCobalt),
                shape = RoundedCornerShape(10.dp)
            ) {
                Text("下载到本地")
            }
        }
        return
    }

    var useFallbackUrl by remember(streamUrl, fallbackStreamUrl) { mutableStateOf(false) }
    var useCompatTranscode by remember(streamUrl, fallbackStreamUrl) { mutableStateOf(false) }
    var fillScreenMode by remember(streamUrl) { mutableStateOf(false) }
    val baseStreamUrl = if (useFallbackUrl && !fallbackStreamUrl.isNullOrBlank()) fallbackStreamUrl else streamUrl
    val activeStreamUrl = if (useCompatTranscode && isLoopbackUrl(baseStreamUrl)) {
        appendCompatTranscodeQuery(baseStreamUrl)
    } else {
        baseStreamUrl
    }
    var retryTick by remember(activeStreamUrl) { mutableIntStateOf(0) }
    var playbackSpeed by remember(streamUrl) { mutableFloatStateOf(1.0f) }
    var bufferedPct by remember(activeStreamUrl, retryTick) { mutableIntStateOf(0) }
    var bufferedAheadSec by remember(activeStreamUrl, retryTick) { mutableFloatStateOf(0f) }
    var currentPosMs by remember(activeStreamUrl, retryTick) { mutableStateOf(0L) }
    var bufferedPosMs by remember(activeStreamUrl, retryTick) { mutableStateOf(0L) }
    var durationMs by remember(activeStreamUrl, retryTick) { mutableStateOf(0L) }
    var isPlaying by remember(activeStreamUrl, retryTick) { mutableStateOf(true) }
    var isBuffering by remember(activeStreamUrl, retryTick) { mutableStateOf(true) }
    var hasRenderedFirstFrame by remember(activeStreamUrl, retryTick) { mutableStateOf(false) }
    var playerError by remember(activeStreamUrl, retryTick) { mutableStateOf<String?>(null) }
    var videoWidth by remember(activeStreamUrl, retryTick) { mutableIntStateOf(0) }
    var videoHeight by remember(activeStreamUrl, retryTick) { mutableIntStateOf(0) }
    var noVideoPlayingMs by remember(activeStreamUrl, retryTick) { mutableStateOf(0L) }

    var controlsVisible by remember(activeStreamUrl, retryTick) { mutableStateOf(true) }
    var isScreenLocked by remember(activeStreamUrl, retryTick) { mutableStateOf(false) }
    var showUnlockPill by remember(activeStreamUrl, retryTick) { mutableStateOf(false) }
    var unlockPillTick by remember(activeStreamUrl, retryTick) { mutableIntStateOf(0) }
    var isScrubbing by remember(activeStreamUrl, retryTick) { mutableStateOf(false) }
    var scrubPositionMs by remember(activeStreamUrl, retryTick) { mutableStateOf(0L) }
    var showSpeedPicker by remember(activeStreamUrl, retryTick) { mutableStateOf(false) }
    var interactionTick by remember(activeStreamUrl, retryTick) { mutableIntStateOf(0) }
    var stageSize by remember { mutableStateOf(IntSize.Zero) }

    // Resume playback state
    var hasAppliedResume by remember(activeStreamUrl, retryTick, resumeKey) { mutableStateOf(false) }
    var resumeChipPosMs by remember(activeStreamUrl, retryTick, resumeKey) { mutableStateOf<Long?>(null) }

    // Mobile gesture HUD state
    var isTempSpeedActive by remember(activeStreamUrl, retryTick) { mutableStateOf(false) }
    var gestureHudText by remember(activeStreamUrl, retryTick) { mutableStateOf<String?>(null) }
    var gestureHudSubText by remember(activeStreamUrl, retryTick) { mutableStateOf<String?>(null) }
    var gestureHudKind by remember(activeStreamUrl, retryTick) { mutableStateOf("") } // "brightness" | "volume" | "seek" | "tap_back" | "tap_fwd" | "tap_play" | "tap_pause"
    var gestureHudFraction by remember(activeStreamUrl, retryTick) { mutableStateOf<Float?>(null) }
    var gestureHudTick by remember(activeStreamUrl, retryTick) { mutableIntStateOf(0) }
    var isGestureDragging by remember(activeStreamUrl, retryTick) { mutableStateOf(false) }
    var hasModifiedBrightness by remember { mutableStateOf(false) }
    val initialWindowBrightness = remember(activity) {
        activity?.window?.attributes?.screenBrightness ?: WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
    }

    val persistResumeNow: (Long, Long) -> Unit = { pos, dur ->
        val key = resumeKey?.takeIf { it.isNotBlank() }
        if (key != null && dur > 0L) {
            if (shouldClearVideoResumePosition(pos, dur)) {
                clearResumePosition?.invoke(key)
            } else if (pos > VIDEO_RESUME_MIN_MS) {
                saveResumePositionMs?.invoke(key, pos)
            }
        }
    }

    val exoPlayer = remember(activeStreamUrl, retryTick) {
        val loadControl = DefaultLoadControl.Builder()
            .setBufferDurationsMs(15_000, 60_000, 250, 1_200)
            .setTargetBufferBytes(48 * 1024 * 1024)
            .setPrioritizeTimeOverSizeThresholds(true)
            .setBackBuffer(5_000, true)
            .build()

        val httpFactory = DefaultHttpDataSource.Factory()
            .setConnectTimeoutMs(if (isLoopbackUrl(activeStreamUrl)) 3_000 else 10_000)
            .setReadTimeoutMs(45_000)
            .setAllowCrossProtocolRedirects(true)
        if (authToken.isNotBlank()) {
            httpFactory.setDefaultRequestProperties(
                mapOf("Authorization" to "Bearer ${authToken.trim()}")
            )
        }
        val extractorsFactory = DefaultExtractorsFactory().setConstantBitrateSeekingEnabled(true)
        val mediaSourceFactory = DefaultMediaSourceFactory(httpFactory, extractorsFactory)
        val renderersFactory = DefaultRenderersFactory(context)
            .setEnableDecoderFallback(true)
            .setExtensionRendererMode(DefaultRenderersFactory.EXTENSION_RENDERER_MODE_ON)

        val mediaItemBuilder = MediaItem.Builder().setUri(Uri.parse(activeStreamUrl))
        val effectiveMime = if (useCompatTranscode && isLoopbackUrl(baseStreamUrl)) {
            "video/mp4"
        } else {
            inferredPreviewMimeType(fileName)
        }
        effectiveMime?.let { mediaItemBuilder.setMimeType(it) }

        ExoPlayer.Builder(context, renderersFactory)
            .setSeekParameters(SeekParameters.CLOSEST_SYNC)
            .setLoadControl(loadControl)
            .setMediaSourceFactory(mediaSourceFactory)
            .build()
            .apply {
                setMediaItem(mediaItemBuilder.build())
                playbackParameters = PlaybackParameters(playbackSpeed)
                playWhenReady = true
                prepare()
            }
    }

    LaunchedEffect(exoPlayer, playbackSpeed, isTempSpeedActive) {
        exoPlayer.playbackParameters = PlaybackParameters(if (isTempSpeedActive) 2.0f else playbackSpeed)
    }

    LaunchedEffect(resumeChipPosMs) {
        if (resumeChipPosMs != null) {
            delay(5_000L)
            resumeChipPosMs = null
        }
    }

    LaunchedEffect(gestureHudTick, isGestureDragging) {
        if (!isGestureDragging && gestureHudText != null) {
            delay(900L)
            gestureHudText = null
            gestureHudSubText = null
            gestureHudFraction = null
            gestureHudKind = ""
        }
    }

    LaunchedEffect(controlsVisible, isPlaying, isScrubbing, interactionTick) {
        if (controlsVisible && isPlaying && !isScrubbing) {
            delay(3_500L)
            controlsVisible = false
            showSpeedPicker = false
        }
    }

    LaunchedEffect(fullscreenMode, activity, dialogWindow) {
        when (fullscreenMode) {
            "portrait" -> {
                activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
                setSystemBarsHidden(activity?.window, dialogWindow, true)
            }
            "landscape" -> {
                activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                setSystemBarsHidden(activity?.window, dialogWindow, true)
            }
            else -> {
                activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
                setSystemBarsHidden(activity?.window, dialogWindow, false)
            }
        }
    }

    LaunchedEffect(fullscreenMode) {
        if (fullscreenMode == "none") {
            isScreenLocked = false
            showUnlockPill = false
        }
    }

    LaunchedEffect(showUnlockPill, unlockPillTick) {
        if (showUnlockPill) {
            delay(2_500L)
            showUnlockPill = false
        }
    }

    BackHandler(enabled = fullscreenMode != "none") {
        if (isScreenLocked) {
            showUnlockPill = true
            unlockPillTick += 1
        } else {
            onFullscreenModeChange("none")
        }
    }

    DisposableEffect(exoPlayer) {
        val listener = object : Player.Listener {
            override fun onPlaybackStateChanged(playbackState: Int) {
                isBuffering = playbackState == Player.STATE_BUFFERING
                if (playbackState == Player.STATE_READY) {
                    playerError = null
                    val dur = exoPlayer.duration.takeIf { it != C.TIME_UNSET && it > 0L } ?: 0L
                    durationMs = dur
                    if (!hasAppliedResume && dur > 0L) {
                        hasAppliedResume = true
                        val key = resumeKey?.takeIf { it.isNotBlank() }
                        val savedPos = key?.let { loadResumePositionMs?.invoke(it) } ?: 0L
                        if (shouldResumeVideoPosition(savedPos, dur)) {
                            exoPlayer.seekTo(savedPos)
                            currentPosMs = savedPos
                            resumeChipPosMs = savedPos
                        }
                    }
                }
                if (playbackState == Player.STATE_ENDED) {
                    isPlaying = false
                    controlsVisible = true
                    resumeKey?.takeIf { it.isNotBlank() }?.let { clearResumePosition?.invoke(it) }
                }
            }

            override fun onIsPlayingChanged(playing: Boolean) {
                isPlaying = playing
                if (!playing) {
                    controlsVisible = true
                    val pos = exoPlayer.currentPosition.coerceAtLeast(0L)
                    val dur = exoPlayer.duration.takeIf { it != C.TIME_UNSET && it > 0L } ?: 0L
                    persistResumeNow(pos, dur)
                }
            }

            override fun onRenderedFirstFrame() {
                hasRenderedFirstFrame = true
            }

            override fun onVideoSizeChanged(videoSize: VideoSize) {
                videoWidth = videoSize.width
                videoHeight = videoSize.height
                if (videoSize.width > 0) {
                    noVideoPlayingMs = 0L
                }
            }

            override fun onPlayerError(error: PlaybackException) {
                val isIoError = error.errorCode in PlaybackException.ERROR_CODE_IO_UNSPECIFIED..PlaybackException.ERROR_CODE_IO_READ_POSITION_OUT_OF_RANGE
                if (isIoError && !useFallbackUrl && !fallbackStreamUrl.isNullOrBlank() && fallbackStreamUrl != baseStreamUrl) {
                    Log.w("P2pPreview", "Video primary stream failed (${error.errorCodeName}), switching to fallback stream")
                    useFallbackUrl = true
                    return
                }
                if (!isIoError && !useCompatTranscode && isLoopbackUrl(baseStreamUrl)) {
                    Log.w("P2pPreview", "Video decode/container failed (${error.errorCodeName}), auto-switching to compat=1")
                    useCompatTranscode = true
                    return
                }
                isBuffering = false
                isPlaying = false
                controlsVisible = true
                playerError = describePlaybackError(error, isAudio = isAudioOnly)
            }
        }
        exoPlayer.addListener(listener)

        onDispose {
            val finalPos = runCatching { exoPlayer.currentPosition.coerceAtLeast(0L) }.getOrDefault(0L)
            val finalDur = runCatching { exoPlayer.duration.takeIf { it != C.TIME_UNSET && it > 0L } ?: 0L }.getOrDefault(0L)
            persistResumeNow(finalPos, finalDur)
            exoPlayer.removeListener(listener)
            runCatching { exoPlayer.release() }
        }
    }

    DisposableEffect(activity, dialogWindow) {
        onDispose {
            activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
            setSystemBarsHidden(activity?.window, dialogWindow, false)
            if (hasModifiedBrightness) {
                activity?.window?.let { win ->
                    val lp = win.attributes
                    lp.screenBrightness = initialWindowBrightness
                    win.attributes = lp
                }
            }
        }
    }

    LaunchedEffect(exoPlayer, resumeKey) {
        var lastResumeSavedMs = 0L
        while (true) {
            val pos = exoPlayer.currentPosition.coerceAtLeast(0L)
            val dur = exoPlayer.duration.takeIf { it != C.TIME_UNSET && it > 0L } ?: 0L
            val bufPos = exoPlayer.bufferedPosition.coerceAtLeast(pos)
            currentPosMs = pos
            bufferedPosMs = bufPos
            durationMs = dur
            bufferedPct = exoPlayer.bufferedPercentage.coerceIn(0, 100)
            bufferedAheadSec = ((bufPos - pos).coerceAtLeast(0L)) / 1000f
            isPlaying = exoPlayer.isPlaying
            isBuffering = exoPlayer.playbackState == Player.STATE_BUFFERING
            if (dur > 0L && exoPlayer.playbackState == Player.STATE_READY) {
                val nowWall = System.currentTimeMillis()
                if (nowWall - lastResumeSavedMs >= 5_000L) {
                    persistResumeNow(pos, dur)
                    lastResumeSavedMs = nowWall
                }
            }
            if (!isAudioOnly &&
                videoWidth == 0 &&
                exoPlayer.playbackState == Player.STATE_READY &&
                exoPlayer.isPlaying
            ) {
                noVideoPlayingMs += 250L
                if (noVideoPlayingMs >= 2_500L && !useCompatTranscode && isLoopbackUrl(baseStreamUrl)) {
                    useCompatTranscode = true
                }
            } else if (videoWidth > 0) {
                noVideoPlayingMs = 0L
            }
            delay(if (isPlaying || isBuffering) 250L else 1000L)
        }
    }

    val isFullscreen = fullscreenMode != "none"
    val speedOptions = remember { listOf(0.5f, 0.75f, 1.0f, 1.25f, 1.5f, 2.0f, 3.0f) }
    val displayPosMs = if (isScrubbing) scrubPositionMs else currentPosMs
    val playedFraction = if (durationMs > 0L) (displayPosMs.toFloat() / durationMs.toFloat()).coerceIn(0f, 1f) else 0f
    val bufferedFraction = if (durationMs > 0L) {
        (bufferedPosMs.toFloat() / durationMs.toFloat()).coerceIn(0f, 1f)
    } else {
        (bufferedPct / 100f).coerceIn(0f, 1f)
    }
    val bumpControls: () -> Unit = {
        controlsVisible = true
        interactionTick += 1
    }

    Box(
        modifier = (if (isFullscreen) {
            Modifier.fillMaxSize()
        } else {
            Modifier
                .fillMaxWidth()
                .height(if (isAudioOnly) 220.dp else 320.dp)
        })
            .background(Color.Black)
            .onSizeChanged { stageSize = it }
            .pointerInput(exoPlayer, isFullscreen, isScreenLocked, isAudioOnly, durationMs, playbackSpeed) {
                detectTapGestures(
                    onTap = {
                        if (isFullscreen && isScreenLocked) {
                            showUnlockPill = !showUnlockPill
                            if (showUnlockPill) {
                                unlockPillTick += 1
                            }
                        } else if (controlsVisible) {
                            controlsVisible = false
                            showSpeedPicker = false
                        } else {
                            controlsVisible = true
                            interactionTick += 1
                        }
                    },
                    onDoubleTap = { offset ->
                        if (isScreenLocked || isAudioOnly) return@detectTapGestures
                        val width = stageSize.width.toFloat().coerceAtLeast(1f)
                        val ratio = offset.x / width
                        when {
                            ratio < 0.33f -> {
                                val nextPos = (exoPlayer.currentPosition - 10_000L).coerceAtLeast(0L)
                                exoPlayer.seekTo(nextPos)
                                currentPosMs = nextPos
                                gestureHudKind = "tap_back"
                                gestureHudText = "-10s"
                                gestureHudSubText = formatPlaybackDurationMs(nextPos)
                                gestureHudFraction = null
                                gestureHudTick += 1
                            }
                            ratio > 0.67f -> {
                                val maxDur = if (durationMs > 0L) durationMs else Long.MAX_VALUE
                                val nextPos = (exoPlayer.currentPosition + 10_000L).coerceAtMost(maxDur)
                                exoPlayer.seekTo(nextPos)
                                currentPosMs = nextPos
                                gestureHudKind = "tap_fwd"
                                gestureHudText = "+10s"
                                gestureHudSubText = formatPlaybackDurationMs(nextPos)
                                gestureHudFraction = null
                                gestureHudTick += 1
                            }
                            else -> {
                                if (exoPlayer.playbackState == Player.STATE_ENDED) {
                                    exoPlayer.seekTo(0L)
                                    exoPlayer.playWhenReady = true
                                    gestureHudKind = "tap_play"
                                    gestureHudText = "播放"
                                } else if (exoPlayer.isPlaying) {
                                    exoPlayer.pause()
                                    gestureHudKind = "tap_pause"
                                    gestureHudText = "暂停"
                                } else {
                                    exoPlayer.play()
                                    gestureHudKind = "tap_play"
                                    gestureHudText = "播放"
                                }
                                gestureHudSubText = null
                                gestureHudFraction = null
                                gestureHudTick += 1
                            }
                        }
                    },
                    onPress = {
                        tryAwaitRelease()
                        if (isTempSpeedActive) {
                            isTempSpeedActive = false
                            exoPlayer.playbackParameters = PlaybackParameters(playbackSpeed)
                        }
                    },
                    onLongPress = {
                        if (!isScreenLocked && !isAudioOnly && exoPlayer.isPlaying) {
                            isTempSpeedActive = true
                            exoPlayer.playbackParameters = PlaybackParameters(2.0f)
                        }
                    }
                )
            }
            .pointerInput(exoPlayer, isScreenLocked, isAudioOnly, durationMs, touchSlop) {
                if (isScreenLocked || isAudioOnly) return@pointerInput
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    val startX = down.position.x
                    val startY = down.position.y
                    var mode = 0 // 0=undecided, 1=horizontal scrub, 2=left brightness, 3=right volume
                    var accumDx = 0f
                    var accumDy = 0f
                    val width = stageSize.width.toFloat().coerceAtLeast(1f)
                    val height = stageSize.height.toFloat().coerceAtLeast(1f)

                    val startPosMs = exoPlayer.currentPosition.coerceAtLeast(0L)
                    var targetScrubMs = startPosMs
                    val win = activity?.window
                    var curBrightness = win?.attributes?.screenBrightness?.takeIf { it >= 0f } ?: 0.5f
                    val maxVol = audioManager?.getStreamMaxVolume(AudioManager.STREAM_MUSIC)?.coerceAtLeast(1) ?: 15
                    var curVolFrac = if (audioManager != null) {
                        audioManager.getStreamVolume(AudioManager.STREAM_MUSIC).toFloat() / maxVol.toFloat()
                    } else {
                        0.5f
                    }

                    try {
                        while (true) {
                            val event = awaitPointerEvent()
                            val change = event.changes.firstOrNull { it.id == down.id } ?: break
                            if (!change.pressed) break
                            val delta = change.position - change.previousPosition
                            accumDx += delta.x
                            accumDy += delta.y

                            if (mode == 0) {
                                if (abs(accumDx) > touchSlop || abs(accumDy) > touchSlop) {
                                    mode = if (abs(accumDx) >= abs(accumDy)) {
                                        if (durationMs > 0L) 1 else 0
                                    } else if (startX < width * 0.5f) {
                                        2
                                    } else {
                                        3
                                    }
                                    if (mode != 0) {
                                        isGestureDragging = true
                                    }
                                }
                            }

                            when (mode) {
                                1 -> {
                                    change.consume()
                                    val fullSwipeMs = durationMs.coerceIn(30_000L, 120_000L)
                                    val deltaMs = ((accumDx / width) * fullSwipeMs).toLong()
                                    targetScrubMs = (startPosMs + deltaMs).coerceIn(0L, durationMs)
                                    val actualDeltaSec = ((targetScrubMs - startPosMs) / 1000L)
                                    val deltaLabel = if (actualDeltaSec >= 0L) "+${actualDeltaSec}s" else "${actualDeltaSec}s"
                                    gestureHudKind = "seek"
                                    gestureHudText = "${formatPlaybackDurationMs(targetScrubMs)} / ${formatPlaybackDurationMs(durationMs)}"
                                    gestureHudSubText = deltaLabel
                                    gestureHudFraction = if (durationMs > 0L) (targetScrubMs.toFloat() / durationMs.toFloat()).coerceIn(0f, 1f) else null
                                    isScrubbing = true
                                    scrubPositionMs = targetScrubMs
                                }
                                2 -> {
                                    change.consume()
                                    val step = -delta.y / (height * 0.7f)
                                    curBrightness = (curBrightness + step).coerceIn(0.05f, 1.0f)
                                    if (win != null) {
                                        val lp = win.attributes
                                        lp.screenBrightness = curBrightness
                                        win.attributes = lp
                                        hasModifiedBrightness = true
                                    }
                                    gestureHudKind = "brightness"
                                    gestureHudText = "亮度 ${(curBrightness * 100f).roundToInt()}%"
                                    gestureHudSubText = null
                                    gestureHudFraction = curBrightness
                                }
                                3 -> {
                                    change.consume()
                                    val step = -delta.y / (height * 0.7f)
                                    curVolFrac = (curVolFrac + step).coerceIn(0f, 1f)
                                    audioManager?.let { am ->
                                        val targetVol = (curVolFrac * maxVol).roundToInt().coerceIn(0, maxVol)
                                        runCatching { am.setStreamVolume(AudioManager.STREAM_MUSIC, targetVol, 0) }
                                    }
                                    gestureHudKind = "volume"
                                    gestureHudText = "音量 ${(curVolFrac * 100f).roundToInt()}%"
                                    gestureHudSubText = null
                                    gestureHudFraction = curVolFrac
                                }
                            }
                        }
                        if (mode == 1) {
                            exoPlayer.seekTo(targetScrubMs)
                            currentPosMs = targetScrubMs
                        }
                    } finally {
                        if (mode == 1) {
                            isScrubbing = false
                        }
                        if (mode != 0) {
                            isGestureDragging = false
                            gestureHudTick += 1
                        }
                    }
                }
            },
        contentAlignment = Alignment.Center
    ) {
        if (playerError == null) {
            AndroidView(
                modifier = Modifier.fillMaxSize(),
                factory = { ctx ->
                    (LayoutInflater.from(ctx).inflate(R.layout.exo_texture_player_view, null) as PlayerView).apply {
                        player = exoPlayer
                        useController = false
                        setShowBuffering(PlayerView.SHOW_BUFFERING_NEVER)
                        setShutterBackgroundColor(AndroidColor.TRANSPARENT)
                        resizeMode = if (fillScreenMode) AspectRatioFrameLayout.RESIZE_MODE_ZOOM else AspectRatioFrameLayout.RESIZE_MODE_FIT
                        keepScreenOn = true
                    }
                },
                update = { playerView ->
                    if (playerView.player !== exoPlayer) {
                        playerView.player = exoPlayer
                    }
                    if (playerView.useController) {
                        playerView.useController = false
                    }
                    val targetResize = if (fillScreenMode) AspectRatioFrameLayout.RESIZE_MODE_ZOOM else AspectRatioFrameLayout.RESIZE_MODE_FIT
                    if (playerView.resizeMode != targetResize) {
                        playerView.resizeMode = targetResize
                    }
                }
            )

            if (!isAudioOnly && videoWidth == 0 && noVideoPlayingMs >= 2_500L && !isBuffering) {
                Surface(
                    shape = RoundedCornerShape(14.dp),
                    color = Color(0xD90F172A),
                    border = BorderStroke(0.75.dp, Color(0x44FFFFFF)),
                    modifier = Modifier
                        .align(Alignment.Center)
                        .padding(horizontal = 20.dp)
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Text(
                            text = "当前视频编码暂不支持画面解码（如 4K 10-bit HEVC）",
                            fontSize = 12.sp,
                            color = Color.White,
                            textAlign = TextAlign.Center
                        )
                        Button(
                            onClick = {
                                openStreamWithExternalPlayer(context, streamUrl, false, onNotify)
                            },
                            colors = ButtonDefaults.buttonColors(containerColor = PreviewCobalt),
                            shape = RoundedCornerShape(10.dp),
                            contentPadding = PaddingValues(horizontal = 14.dp, vertical = 6.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.OpenInNew,
                                contentDescription = null,
                                modifier = Modifier.size(15.dp)
                            )
                            Spacer(Modifier.width(6.dp))
                            Text("外部播放器打开", fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                        }
                    }
                }
            }

            if (isBuffering) {
                if (!hasRenderedFirstFrame) {
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = Color(0xCC0F172A),
                        border = BorderStroke(0.75.dp, Color(0x44FFFFFF))
                    ) {
                        Column(
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(22.dp),
                                strokeWidth = 2.5.dp,
                                color = Color(0xFF0071E3)
                            )
                            Text(
                                text = "加载首帧… ${bufferedPct}%",
                                fontSize = 11.sp,
                                color = Color.White,
                                style = PreviewTnumStyle
                            )
                        }
                    }
                } else {
                    Surface(
                        modifier = Modifier
                            .align(Alignment.TopCenter)
                            .then(if (isFullscreen) Modifier.displayCutoutPadding() else Modifier)
                            .padding(top = 56.dp),
                        shape = RoundedCornerShape(999.dp),
                        color = Color(0xB80F172A),
                        border = BorderStroke(0.75.dp, Color(0x33FFFFFF))
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(14.dp),
                                strokeWidth = 2.dp,
                                color = Color(0xFF0071E3)
                            )
                            Text(
                                text = "缓冲中 ${bufferedPct}% · +${bufferedAheadSec.roundToInt()}s",
                                fontSize = 11.sp,
                                color = Color.White,
                                style = PreviewTnumStyle
                            )
                        }
                    }
                }
            }

            // Temporary 2x long-press speed pill
            AnimatedVisibility(
                visible = isTempSpeedActive,
                enter = fadeIn(),
                exit = fadeOut(),
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .then(if (isFullscreen) Modifier.displayCutoutPadding() else Modifier)
                    .padding(top = 14.dp)
            ) {
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = Color(0xCC0071E3),
                    border = BorderStroke(0.75.dp, Color(0x66FFFFFF))
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp)
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Speed,
                            contentDescription = null,
                            tint = Color.White,
                            modifier = Modifier.size(14.dp)
                        )
                        Text(
                            text = "2x 倍速播放中",
                            fontSize = 11.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = Color.White
                        )
                    }
                }
            }

            // Gesture HUD overlay (brightness / volume / scrub seek / double-tap feedback)
            AnimatedVisibility(
                visible = gestureHudText != null,
                enter = fadeIn(),
                exit = fadeOut(),
                modifier = Modifier.align(Alignment.Center)
            ) {
                Surface(
                    shape = RoundedCornerShape(14.dp),
                    color = Color(0xCC0F172A),
                    border = BorderStroke(0.75.dp, Color(0x44FFFFFF))
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 18.dp, vertical = 12.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        val hudIcon = when (gestureHudKind) {
                            "brightness" -> Icons.Rounded.Brightness6
                            "volume" -> if ((gestureHudFraction ?: 1f) <= 0.01f) Icons.Rounded.VolumeOff else Icons.Rounded.VolumeUp
                            "tap_back" -> Icons.Rounded.Replay10
                            "tap_fwd" -> Icons.Rounded.Forward10
                            "tap_play" -> Icons.Rounded.PlayArrow
                            "tap_pause" -> Icons.Rounded.Pause
                            else -> Icons.Rounded.FastForward
                        }
                        Icon(
                            imageVector = hudIcon,
                            contentDescription = null,
                            tint = Color.White,
                            modifier = Modifier.size(24.dp)
                        )
                        Text(
                            text = gestureHudText.orEmpty(),
                            fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = Color.White,
                            style = PreviewTnumStyle
                        )
                        gestureHudSubText?.takeIf { it.isNotBlank() }?.let { sub ->
                            Text(
                                text = sub,
                                fontSize = 11.sp,
                                color = Color(0xFF93C5FD),
                                style = PreviewTnumStyle
                            )
                        }
                        gestureHudFraction?.let { frac ->
                            LinearProgressIndicator(
                                progress = { frac.coerceIn(0f, 1f) },
                                modifier = Modifier
                                    .width(110.dp)
                                    .height(4.dp)
                                    .clip(RoundedCornerShape(999.dp)),
                                color = Color(0xFF0071E3),
                                trackColor = Color(0x44FFFFFF)
                            )
                        }
                    }
                }
            }

            // Auto-resume playback overlay chip
            AnimatedVisibility(
                visible = resumeChipPosMs != null && !(isFullscreen && isScreenLocked),
                enter = fadeIn(),
                exit = fadeOut(),
                modifier = Modifier
                    .align(Alignment.BottomStart)
                    .then(if (isFullscreen) Modifier.displayCutoutPadding() else Modifier)
                    .padding(start = 14.dp, bottom = 74.dp)
            ) {
                val resumedMs = resumeChipPosMs ?: 0L
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = Color(0xD90F172A),
                    border = BorderStroke(0.75.dp, Color(0x55FFFFFF)),
                    modifier = Modifier.clickable {
                        exoPlayer.seekTo(0L)
                        currentPosMs = 0L
                        resumeChipPosMs = null
                        resumeKey?.takeIf { it.isNotBlank() }?.let { clearResumePosition?.invoke(it) }
                    }
                ) {
                    Text(
                        text = "已续播至 ${formatPlaybackDurationMs(resumedMs)} · 从头播放",
                        fontSize = 11.sp,
                        fontWeight = FontWeight.Medium,
                        color = Color.White,
                        style = PreviewTnumStyle,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp)
                    )
                }
            }

            // Fullscreen Screen-Lock Unlock Pill (when locked, all other controls stay hidden)
            AnimatedVisibility(
                visible = isFullscreen && isScreenLocked && showUnlockPill,
                enter = fadeIn(),
                exit = fadeOut(),
                modifier = Modifier
                    .align(Alignment.CenterStart)
                    .displayCutoutPadding()
                    .padding(start = 20.dp)
            ) {
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = Color(0xCC0F172A),
                    border = BorderStroke(1.dp, Color(0x66FFFFFF)),
                    modifier = Modifier.clickable {
                        isScreenLocked = false
                        showUnlockPill = false
                        controlsVisible = true
                        interactionTick += 1
                    }
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.LockOpen,
                            contentDescription = "解锁屏幕",
                            tint = Color.White,
                            modifier = Modifier.size(18.dp)
                        )
                        Text(
                            text = "解锁屏幕",
                            color = Color.White,
                            fontSize = 12.sp,
                            fontWeight = FontWeight.SemiBold
                        )
                    }
                }
            }

            // Unified Translucent Overlay Controller
            AnimatedVisibility(
                visible = controlsVisible && !(isFullscreen && isScreenLocked),
                enter = fadeIn(),
                exit = fadeOut(),
                modifier = Modifier.fillMaxSize()
            ) {
                Box(modifier = Modifier.fillMaxSize()) {
                    // Top scrim + bar
                    Row(
                        modifier = Modifier
                            .align(Alignment.TopCenter)
                            .fillMaxWidth()
                            .background(
                                Brush.verticalGradient(
                                    colors = listOf(Color(0xCC000000), Color(0x00000000))
                                )
                            )
                            .then(if (isFullscreen) Modifier.displayCutoutPadding() else Modifier)
                            .padding(
                                horizontal = if (isFullscreen) 18.dp else 10.dp,
                                vertical = if (isFullscreen) 12.dp else 8.dp
                            ),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Text(
                            text = fileName,
                            color = Color.White,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.Medium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f)
                        )
                        if (!videoIndexLabel.isNullOrBlank()) {
                            Surface(
                                shape = RoundedCornerShape(999.dp),
                                color = Color(0x44FFFFFF)
                            ) {
                                Text(
                                    text = videoIndexLabel,
                                    color = Color.White,
                                    fontSize = 10.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    style = PreviewTnumStyle,
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp)
                                )
                            }
                        }
                        IconButton(
                            onClick = {
                                bumpControls()
                                openStreamWithExternalPlayer(context, streamUrl, isAudioOnly, onNotify)
                            },
                            modifier = Modifier.size(32.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.OpenInNew,
                                contentDescription = "外部播放器打开",
                                tint = Color.White,
                                modifier = Modifier.size(18.dp)
                            )
                        }
                        if (isFullscreen || onClose != null) {
                            IconButton(
                                onClick = {
                                    if (isFullscreen) {
                                        onFullscreenModeChange("none")
                                    } else {
                                        onClose?.invoke()
                                    }
                                },
                                modifier = Modifier.size(32.dp)
                            ) {
                                Icon(
                                    imageVector = if (isFullscreen) Icons.Rounded.FullscreenExit else Icons.Rounded.Close,
                                    contentDescription = if (isFullscreen) "退出全屏" else "关闭",
                                    tint = Color.White,
                                    modifier = Modifier.size(19.dp)
                                )
                            }
                        }
                    }

                    // Center transport controls: [Prev] / -10s / Play-Pause / +10s / [Next]
                    if (!isBuffering) {
                        Row(
                            modifier = Modifier.align(Alignment.Center),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(if (onPrevVideo != null || onNextVideo != null) 16.dp else 26.dp)
                        ) {
                            if (onPrevVideo != null || onNextVideo != null) {
                                Surface(
                                    shape = CircleShape,
                                    color = if (onPrevVideo != null) Color(0x66000000) else Color(0x22000000),
                                    modifier = Modifier
                                        .size(40.dp)
                                        .clickable(enabled = onPrevVideo != null) {
                                            val pos = exoPlayer.currentPosition.coerceAtLeast(0L)
                                            val dur = exoPlayer.duration.takeIf { it != C.TIME_UNSET && it > 0L } ?: 0L
                                            persistResumeNow(pos, dur)
                                            onPrevVideo?.invoke()
                                        }
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Icon(
                                            imageVector = Icons.Rounded.SkipPrevious,
                                            contentDescription = "上一个视频",
                                            tint = if (onPrevVideo != null) Color.White else Color(0x66FFFFFF),
                                            modifier = Modifier.size(22.dp)
                                        )
                                    }
                                }
                            }
                            Surface(
                                shape = CircleShape,
                                color = Color(0x66000000),
                                modifier = Modifier
                                    .size(44.dp)
                                    .clickable {
                                        val nextPos = (exoPlayer.currentPosition - 10_000L).coerceAtLeast(0L)
                                        exoPlayer.seekTo(nextPos)
                                        currentPosMs = nextPos
                                        bumpControls()
                                    }
                            ) {
                                Box(contentAlignment = Alignment.Center) {
                                    Icon(
                                        imageVector = Icons.Rounded.Replay10,
                                        contentDescription = "后退 10 秒",
                                        tint = Color.White,
                                        modifier = Modifier.size(24.dp)
                                    )
                                }
                            }

                            Surface(
                                shape = CircleShape,
                                color = Color(0x88000000),
                                border = BorderStroke(1.dp, Color(0x44FFFFFF)),
                                modifier = Modifier
                                    .size(56.dp)
                                    .clickable {
                                        if (exoPlayer.playbackState == Player.STATE_ENDED) {
                                            exoPlayer.seekTo(0L)
                                            exoPlayer.playWhenReady = true
                                        } else if (exoPlayer.isPlaying) {
                                            exoPlayer.pause()
                                        } else {
                                            exoPlayer.play()
                                        }
                                        bumpControls()
                                    }
                            ) {
                                Box(contentAlignment = Alignment.Center) {
                                    Icon(
                                        imageVector = if (isPlaying) Icons.Rounded.Pause else Icons.Rounded.PlayArrow,
                                        contentDescription = if (isPlaying) "暂停" else "播放",
                                        tint = Color.White,
                                        modifier = Modifier.size(32.dp)
                                    )
                                }
                            }

                            Surface(
                                shape = CircleShape,
                                color = Color(0x66000000),
                                modifier = Modifier
                                    .size(44.dp)
                                    .clickable {
                                        val maxDur = if (durationMs > 0L) durationMs else Long.MAX_VALUE
                                        val nextPos = (exoPlayer.currentPosition + 10_000L).coerceAtMost(maxDur)
                                        exoPlayer.seekTo(nextPos)
                                        currentPosMs = nextPos
                                        bumpControls()
                                    }
                            ) {
                                Box(contentAlignment = Alignment.Center) {
                                    Icon(
                                        imageVector = Icons.Rounded.Forward10,
                                        contentDescription = "快进 10 秒",
                                        tint = Color.White,
                                        modifier = Modifier.size(24.dp)
                                    )
                                }
                            }

                            if (onPrevVideo != null || onNextVideo != null) {
                                Surface(
                                    shape = CircleShape,
                                    color = if (onNextVideo != null) Color(0x66000000) else Color(0x22000000),
                                    modifier = Modifier
                                        .size(40.dp)
                                        .clickable(enabled = onNextVideo != null) {
                                            val pos = exoPlayer.currentPosition.coerceAtLeast(0L)
                                            val dur = exoPlayer.duration.takeIf { it != C.TIME_UNSET && it > 0L } ?: 0L
                                            persistResumeNow(pos, dur)
                                            onNextVideo?.invoke()
                                        }
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Icon(
                                            imageVector = Icons.Rounded.SkipNext,
                                            contentDescription = "下一个视频",
                                            tint = if (onNextVideo != null) Color.White else Color(0x66FFFFFF),
                                            modifier = Modifier.size(22.dp)
                                        )
                                    }
                                }
                            }
                        }
                    }

                    // Bottom scrim + inline speed popover + single unified seek/buffer bar + controls
                    Column(
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .fillMaxWidth()
                            .background(
                                Brush.verticalGradient(
                                    colors = listOf(Color(0x00000000), Color(0xD9000000))
                                )
                            )
                            .then(if (isFullscreen) Modifier.displayCutoutPadding() else Modifier)
                            .padding(
                                horizontal = if (isFullscreen) 18.dp else 12.dp,
                                vertical = if (isFullscreen) 12.dp else 8.dp
                            ),
                        verticalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        if (showSpeedPicker) {
                            LazyRow(
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                items(speedOptions.size) { idx ->
                                    val speed = speedOptions[idx]
                                    val selected = playbackSpeed == speed
                                    Surface(
                                        shape = RoundedCornerShape(999.dp),
                                        color = if (selected) Color(0xFF0071E3) else Color(0x66000000),
                                        border = BorderStroke(
                                            0.75.dp,
                                            if (selected) Color(0xFF60A5FA) else Color(0x33FFFFFF)
                                        ),
                                        modifier = Modifier.clickable {
                                            playbackSpeed = speed
                                            exoPlayer.playbackParameters = PlaybackParameters(speed)
                                            showSpeedPicker = false
                                            bumpControls()
                                        }
                                    ) {
                                        Text(
                                            text = formatPlaybackSpeedLabel(speed),
                                            fontSize = 11.sp,
                                            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                            color = Color.White,
                                            style = PreviewTnumStyle,
                                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)
                                        )
                                    }
                                }
                            }
                        }

                        // ONE single unified seek + buffer progress bar
                        UnifiedVideoSeekBar(
                            playedFraction = playedFraction,
                            bufferedFraction = bufferedFraction,
                            enabled = durationMs > 0L,
                            onScrubStart = { fraction ->
                                isScrubbing = true
                                scrubPositionMs = (fraction * durationMs).toLong().coerceIn(0L, durationMs)
                                bumpControls()
                            },
                            onScrubMove = { fraction ->
                                scrubPositionMs = (fraction * durationMs).toLong().coerceIn(0L, durationMs)
                            },
                            onScrubEnd = { fraction ->
                                val targetMs = (fraction * durationMs).toLong().coerceIn(0L, durationMs)
                                exoPlayer.seekTo(targetMs)
                                currentPosMs = targetMs
                                isScrubbing = false
                                bumpControls()
                            }
                        )

                        // Compact bottom dock: time + speed toggle + fullscreen buttons
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Text(
                                text = "${formatPlaybackDurationMs(displayPosMs)} / ${if (durationMs > 0L) formatPlaybackDurationMs(durationMs) else "--:--"}",
                                fontSize = 11.sp,
                                color = Color(0xFFE2E8F0),
                                style = PreviewTnumStyle
                            )
                            Spacer(Modifier.weight(1f))
                            Surface(
                                shape = RoundedCornerShape(8.dp),
                                color = if (showSpeedPicker || playbackSpeed != 1.0f) Color(0xFF0071E3) else Color(0x33FFFFFF),
                                modifier = Modifier.clickable {
                                    showSpeedPicker = !showSpeedPicker
                                    bumpControls()
                                }
                            ) {
                                Text(
                                    text = formatPlaybackSpeedLabel(playbackSpeed),
                                    color = Color.White,
                                    fontSize = 11.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    style = PreviewTnumStyle,
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
                                )
                            }
                            if (!isAudioOnly) {
                                if (isFullscreen) {
                                    IconButton(
                                        onClick = {
                                            isScreenLocked = true
                                            controlsVisible = false
                                            showSpeedPicker = false
                                            showUnlockPill = true
                                            unlockPillTick += 1
                                        },
                                        modifier = Modifier.size(32.dp)
                                    ) {
                                        Icon(
                                            imageVector = Icons.Rounded.ScreenLockPortrait,
                                            contentDescription = "锁屏防误触",
                                            tint = Color.White,
                                            modifier = Modifier.size(18.dp)
                                        )
                                    }
                                    IconButton(
                                        onClick = {
                                            fillScreenMode = !fillScreenMode
                                            bumpControls()
                                        },
                                        modifier = Modifier.size(32.dp)
                                    ) {
                                        Icon(
                                            imageVector = if (fillScreenMode) Icons.Rounded.FitScreen else Icons.Rounded.AspectRatio,
                                            contentDescription = if (fillScreenMode) "适应屏幕" else "铺满屏幕",
                                            tint = if (fillScreenMode) Color(0xFF60A5FA) else Color.White,
                                            modifier = Modifier.size(18.dp)
                                        )
                                    }
                                }
                                IconButton(
                                    onClick = {
                                        showSpeedPicker = false
                                        val nextMode = when (fullscreenMode) {
                                            "landscape" -> "portrait"
                                            "portrait" -> "landscape"
                                            else -> "landscape"
                                        }
                                        onFullscreenModeChange(nextMode)
                                        bumpControls()
                                    },
                                    modifier = Modifier.size(32.dp)
                                ) {
                                    Icon(
                                        imageVector = Icons.Rounded.ScreenRotation,
                                        contentDescription = "横竖屏切换",
                                        tint = Color.White,
                                        modifier = Modifier.size(18.dp)
                                    )
                                }
                                IconButton(
                                    onClick = {
                                        showSpeedPicker = false
                                        onFullscreenModeChange(
                                            if (isFullscreen) {
                                                "none"
                                            } else {
                                                preferredFullscreenOrientation(videoWidth, videoHeight)
                                            }
                                        )
                                        if (!isFullscreen) bumpControls()
                                    },
                                    modifier = Modifier.size(32.dp)
                                ) {
                                    Icon(
                                        imageVector = if (isFullscreen) Icons.Rounded.FullscreenExit else Icons.Rounded.Fullscreen,
                                        contentDescription = if (isFullscreen) "退出全屏" else "全屏",
                                        tint = Color.White,
                                        modifier = Modifier.size(20.dp)
                                    )
                                }
                            }
                        }
                    }
                }
            }
        } else {
            Column(
                modifier = Modifier.padding(24.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Icon(
                    Icons.Rounded.WarningAmber,
                    contentDescription = null,
                    tint = PreviewAmber,
                    modifier = Modifier.size(30.dp)
                )
                Text(
                    text = playerError.orEmpty(),
                    fontSize = 12.sp,
                    color = Color.White,
                    textAlign = TextAlign.Center
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(
                        onClick = { retryTick += 1 },
                        border = BorderStroke(1.dp, Color(0x66FFFFFF)),
                        shape = RoundedCornerShape(10.dp)
                    ) {
                        Text("重试", color = Color.White, fontSize = 12.sp)
                    }
                    Button(
                        onClick = { openStreamWithExternalPlayer(context, streamUrl, isAudioOnly, onNotify) },
                        colors = ButtonDefaults.buttonColors(containerColor = PreviewCobalt),
                        shape = RoundedCornerShape(10.dp)
                    ) {
                        Text("外部播放器打开", fontSize = 12.sp)
                    }
                }
            }
        }
    }
}

private fun formatPlaybackSpeedLabel(speed: Float): String {
    return if (speed == speed.toInt().toFloat()) {
        String.format(Locale.US, "%.1fx", speed)
    } else {
        "${speed}x"
    }
}

@Composable
private fun UnifiedVideoSeekBar(
    playedFraction: Float,
    bufferedFraction: Float,
    enabled: Boolean,
    onScrubStart: (Float) -> Unit,
    onScrubMove: (Float) -> Unit,
    onScrubEnd: (Float) -> Unit
) {
    var trackWidthPx by remember { mutableFloatStateOf(1f) }
    var dragFraction by remember { mutableFloatStateOf(playedFraction) }

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(26.dp)
            .onSizeChanged { size ->
                if (size.width > 0) trackWidthPx = size.width.toFloat()
            }
            .pointerInput(enabled, trackWidthPx) {
                if (!enabled) return@pointerInput
                detectTapGestures { offset ->
                    val frac = (offset.x / trackWidthPx).coerceIn(0f, 1f)
                    onScrubStart(frac)
                    onScrubEnd(frac)
                }
            }
            .pointerInput(enabled, trackWidthPx) {
                if (!enabled) return@pointerInput
                detectHorizontalDragGestures(
                    onDragStart = { offset ->
                        dragFraction = (offset.x / trackWidthPx).coerceIn(0f, 1f)
                        onScrubStart(dragFraction)
                    },
                    onHorizontalDrag = { change, _ ->
                        change.consume()
                        dragFraction = (change.position.x / trackWidthPx).coerceIn(0f, 1f)
                        onScrubMove(dragFraction)
                    },
                    onDragEnd = {
                        onScrubEnd(dragFraction)
                    },
                    onDragCancel = {
                        onScrubEnd(dragFraction)
                    }
                )
            },
        contentAlignment = Alignment.Center
    ) {
        Canvas(
            modifier = Modifier
                .fillMaxWidth()
                .height(14.dp)
        ) {
            val barHeight = 4.dp.toPx()
            val yCenter = size.height / 2f
            val yTop = yCenter - barHeight / 2f
            val radius = CornerRadius(barHeight / 2f, barHeight / 2f)

            // 1. Gray track
            drawRoundRect(
                color = Color(0x4DFFFFFF),
                topLeft = Offset(0f, yTop),
                size = Size(size.width, barHeight),
                cornerRadius = radius
            )

            // 2. Soft white buffered range
            val bufWidth = (size.width * bufferedFraction.coerceIn(0f, 1f)).coerceAtLeast(0f)
            if (bufWidth > 0f) {
                drawRoundRect(
                    color = Color(0x88FFFFFF),
                    topLeft = Offset(0f, yTop),
                    size = Size(bufWidth, barHeight),
                    cornerRadius = radius
                )
            }

            // 3. #0071E3 played progress
            val playWidth = (size.width * playedFraction.coerceIn(0f, 1f)).coerceAtLeast(0f)
            if (playWidth > 0f) {
                drawRoundRect(
                    color = Color(0xFF0071E3),
                    topLeft = Offset(0f, yTop),
                    size = Size(playWidth, barHeight),
                    cornerRadius = radius
                )
            }

            // 4. Thumb
            val thumbRadius = 6.dp.toPx()
            val thumbX = playWidth.coerceIn(thumbRadius, (size.width - thumbRadius).coerceAtLeast(thumbRadius))
            drawCircle(
                color = Color(0xFF0071E3),
                radius = thumbRadius + 1.5.dp.toPx(),
                center = Offset(thumbX, yCenter)
            )
            drawCircle(
                color = Color.White,
                radius = thumbRadius,
                center = Offset(thumbX, yCenter)
            )
        }
    }
}

@Composable
private fun PlayerControlChip(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    label: String,
    active: Boolean,
    onClick: () -> Unit
) {
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = if (active) PreviewCobalt else Color(0x1FFFFFFF),
        border = BorderStroke(0.75.dp, if (active) PreviewCobalt else Color(0x33FFFFFF)),
        modifier = Modifier.clickable(onClick = onClick)
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 9.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            Icon(
                imageVector = icon,
                contentDescription = label,
                tint = Color.White,
                modifier = Modifier.size(14.dp)
            )
            Text(
                text = label,
                color = Color.White,
                fontSize = 11.sp,
                fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal
            )
        }
    }
}

/**
 * Dedicated Media3 ExoPlayer audio preview card with Play/Pause, -15s/+15s seek,
 * interactive progress Slider, live buffered % badge, playback speed pills,
 * and external player fallback. Releases exoPlayer cleanly on dispose.
 */
@OptIn(UnstableApi::class)
@Composable
internal fun ExoAudioPreviewPlayer(
    fileName: String,
    streamUrl: String?,
    authToken: String,
    onDownload: () -> Unit,
    onNotify: (String, Boolean) -> Unit,
    fallbackStreamUrl: String? = null
) {
    val context = LocalContext.current
    if (streamUrl.isNullOrBlank()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Surface(
                shape = CircleShape,
                color = PreviewVioletSoft,
                modifier = Modifier.size(64.dp)
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = Icons.Rounded.MusicNote,
                        contentDescription = null,
                        tint = PreviewViolet,
                        modifier = Modifier.size(32.dp)
                    )
                }
            }
            Text(
                text = "当前通道暂不支持音频流预览，请下载到本地播放。",
                fontSize = 13.sp,
                color = PreviewInkSecondary,
                textAlign = TextAlign.Center
            )
            Button(
                onClick = onDownload,
                colors = ButtonDefaults.buttonColors(containerColor = PreviewCobalt),
                shape = RoundedCornerShape(10.dp)
            ) {
                Text("下载到本地")
            }
        }
        return
    }

    var useFallbackUrl by remember(streamUrl, fallbackStreamUrl) { mutableStateOf(false) }
    val activeStreamUrl = if (useFallbackUrl && !fallbackStreamUrl.isNullOrBlank()) fallbackStreamUrl else streamUrl
    var retryTick by remember(activeStreamUrl) { mutableIntStateOf(0) }
    var playbackSpeed by remember(streamUrl) { mutableFloatStateOf(1.0f) }
    var isPlaying by remember(activeStreamUrl, retryTick) { mutableStateOf(false) }
    var isBuffering by remember(activeStreamUrl, retryTick) { mutableStateOf(true) }
    var bufferedPct by remember(activeStreamUrl, retryTick) { mutableIntStateOf(0) }
    var bufferedAheadSec by remember(activeStreamUrl, retryTick) { mutableFloatStateOf(0f) }
    var currentPosMs by remember(activeStreamUrl, retryTick) { mutableStateOf(0L) }
    var durationMs by remember(activeStreamUrl, retryTick) { mutableStateOf(0L) }
    var isDraggingSlider by remember(activeStreamUrl, retryTick) { mutableStateOf(false) }
    var dragFraction by remember(activeStreamUrl, retryTick) { mutableFloatStateOf(0f) }
    var playerError by remember(activeStreamUrl, retryTick) { mutableStateOf<String?>(null) }

    val exoPlayer = remember(activeStreamUrl, retryTick) {
        val loadControl = DefaultLoadControl.Builder()
            .setBufferDurationsMs(15_000, 50_000, 250, 500)
            .setTargetBufferBytes(16 * 1024 * 1024)
            .setPrioritizeTimeOverSizeThresholds(true)
            .build()

        val httpFactory = DefaultHttpDataSource.Factory()
            .setConnectTimeoutMs(if (isLoopbackUrl(activeStreamUrl)) 3_000 else 10_000)
            .setReadTimeoutMs(45_000)
            .setAllowCrossProtocolRedirects(true)
        if (authToken.isNotBlank()) {
            httpFactory.setDefaultRequestProperties(
                mapOf("Authorization" to "Bearer ${authToken.trim()}")
            )
        }
        val extractorsFactory = DefaultExtractorsFactory().setConstantBitrateSeekingEnabled(true)
        val mediaSourceFactory = DefaultMediaSourceFactory(httpFactory, extractorsFactory)
        val mediaItemBuilder = MediaItem.Builder().setUri(Uri.parse(activeStreamUrl))
        inferredPreviewMimeType(fileName)?.let { mediaItemBuilder.setMimeType(it) }

        ExoPlayer.Builder(context)
            .setLoadControl(loadControl)
            .setMediaSourceFactory(mediaSourceFactory)
            .build()
            .apply {
                setMediaItem(mediaItemBuilder.build())
                playbackParameters = PlaybackParameters(playbackSpeed)
                playWhenReady = true
                prepare()
            }
    }

    LaunchedEffect(exoPlayer, playbackSpeed) {
        exoPlayer.playbackParameters = PlaybackParameters(playbackSpeed)
    }

    DisposableEffect(exoPlayer) {
        val listener = object : Player.Listener {
            override fun onIsPlayingChanged(playing: Boolean) {
                isPlaying = playing
            }

            override fun onPlaybackStateChanged(playbackState: Int) {
                isBuffering = playbackState == Player.STATE_BUFFERING
                if (playbackState == Player.STATE_READY) {
                    playerError = null
                    durationMs = exoPlayer.duration.takeIf { it != C.TIME_UNSET && it > 0L } ?: 0L
                }
                if (playbackState == Player.STATE_ENDED) {
                    isPlaying = false
                }
            }

            override fun onPlayerError(error: PlaybackException) {
                val isIoError = error.errorCode in PlaybackException.ERROR_CODE_IO_UNSPECIFIED..PlaybackException.ERROR_CODE_IO_READ_POSITION_OUT_OF_RANGE
                if (isIoError && !useFallbackUrl && !fallbackStreamUrl.isNullOrBlank() && fallbackStreamUrl != activeStreamUrl) {
                    Log.w("P2pPreview", "Audio primary stream failed (${error.errorCodeName}), switching to fallback stream")
                    useFallbackUrl = true
                    return
                }
                isBuffering = false
                isPlaying = false
                playerError = describePlaybackError(error, isAudio = true)
            }
        }
        exoPlayer.addListener(listener)
        onDispose {
            exoPlayer.removeListener(listener)
            runCatching { exoPlayer.release() }
        }
    }

    LaunchedEffect(exoPlayer) {
        while (true) {
            val pos = exoPlayer.currentPosition.coerceAtLeast(0L)
            val dur = exoPlayer.duration.takeIf { it != C.TIME_UNSET && it > 0L } ?: 0L
            val bufPos = exoPlayer.bufferedPosition.coerceAtLeast(pos)
            if (!isDraggingSlider) {
                currentPosMs = pos
            }
            durationMs = dur
            bufferedPct = exoPlayer.bufferedPercentage.coerceIn(0, 100)
            bufferedAheadSec = ((bufPos - pos).coerceAtLeast(0L)) / 1000f
            isPlaying = exoPlayer.isPlaying
            isBuffering = exoPlayer.playbackState == Player.STATE_BUFFERING
            delay(if (isPlaying || isBuffering) 250L else 1000L)
        }
    }

    val speedOptions = remember { listOf(0.75f, 1.0f, 1.25f, 1.5f, 2.0f) }
    val displayFraction = when {
        isDraggingSlider -> dragFraction
        durationMs > 0L -> (currentPosMs.toFloat() / durationMs.toFloat()).coerceIn(0f, 1f)
        else -> 0f
    }
    val displayPosMs = if (isDraggingSlider && durationMs > 0L) {
        (dragFraction * durationMs).toLong()
    } else {
        currentPosMs
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(PreviewCard)
            .padding(horizontal = 20.dp, vertical = 22.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(14.dp)
    ) {
        // Music card artwork emblem
        Surface(
            shape = CircleShape,
            color = PreviewVioletSoft,
            border = BorderStroke(1.dp, PreviewViolet.copy(alpha = 0.28f)),
            modifier = Modifier.size(76.dp)
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = Icons.Rounded.MusicNote,
                    contentDescription = null,
                    tint = PreviewViolet,
                    modifier = Modifier.size(38.dp)
                )
            }
        }

        Text(
            text = fileName,
            fontSize = 15.sp,
            fontWeight = FontWeight.SemiBold,
            color = PreviewInkPrimary,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            textAlign = TextAlign.Center
        )

        // Live buffer % badge
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = PreviewVioletSoft,
            border = BorderStroke(0.75.dp, PreviewViolet.copy(alpha = 0.28f))
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                if (isBuffering && playerError == null) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(11.dp),
                        strokeWidth = 1.8.dp,
                        color = PreviewViolet
                    )
                }
                Text(
                    text = if (isBuffering && playerError == null) {
                        "缓冲中 $bufferedPct% (+${String.format(Locale.US, "%.1f", bufferedAheadSec)}s)"
                    } else {
                        "已缓冲 $bufferedPct%"
                    },
                    fontSize = 11.sp,
                    fontWeight = FontWeight.Medium,
                    color = PreviewViolet,
                    style = PreviewTnumStyle
                )
            }
        }

        if (playerError != null) {
            Text(
                text = playerError.orEmpty(),
                fontSize = 12.sp,
                color = PreviewDanger,
                textAlign = TextAlign.Center
            )
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedButton(
                    onClick = { retryTick += 1 },
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(1.dp, PreviewBorder)
                ) {
                    Text("重试", fontSize = 12.sp, color = PreviewInkPrimary)
                }
                Button(
                    onClick = { openStreamWithExternalPlayer(context, streamUrl, true, onNotify) },
                    colors = ButtonDefaults.buttonColors(containerColor = PreviewCobalt),
                    shape = RoundedCornerShape(10.dp)
                ) {
                    Text("外部播放器打开", fontSize = 12.sp)
                }
            }
        } else {
            // Interactive progress slider + timestamps
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(2.dp)
            ) {
                Slider(
                    value = displayFraction,
                    onValueChange = { fraction ->
                        isDraggingSlider = true
                        dragFraction = fraction.coerceIn(0f, 1f)
                    },
                    onValueChangeFinished = {
                        if (durationMs > 0L) {
                            val targetMs = (dragFraction * durationMs).toLong().coerceIn(0L, durationMs)
                            exoPlayer.seekTo(targetMs)
                            currentPosMs = targetMs
                        }
                        isDraggingSlider = false
                    },
                    enabled = durationMs > 0L,
                    colors = SliderDefaults.colors(
                        thumbColor = PreviewViolet,
                        activeTrackColor = PreviewViolet,
                        inactiveTrackColor = PreviewVioletSoft
                    ),
                    modifier = Modifier.fillMaxWidth()
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Text(
                        text = formatPlaybackDurationMs(displayPosMs),
                        fontSize = 11.sp,
                        color = PreviewInkSecondary,
                        style = PreviewTnumStyle
                    )
                    Text(
                        text = if (durationMs > 0L) formatPlaybackDurationMs(durationMs) else "--:--",
                        fontSize = 11.sp,
                        color = PreviewInkMuted,
                        style = PreviewTnumStyle
                    )
                }
            }

            // Transport controls: -15s / Play-Pause / +15s
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(20.dp)
            ) {
                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    IconButton(
                        onClick = {
                            val target = (exoPlayer.currentPosition - 15_000L).coerceAtLeast(0L)
                            exoPlayer.seekTo(target)
                            currentPosMs = target
                        }
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.FastRewind,
                            contentDescription = "快退 15 秒",
                            tint = PreviewInkPrimary,
                            modifier = Modifier.size(28.dp)
                        )
                    }
                    Text("-15s", fontSize = 10.sp, color = PreviewInkMuted, style = PreviewTnumStyle)
                }

                Button(
                    onClick = {
                        if (exoPlayer.playbackState == Player.STATE_ENDED) {
                            exoPlayer.seekTo(0L)
                            exoPlayer.playWhenReady = true
                            exoPlayer.play()
                        } else if (exoPlayer.isPlaying) {
                            exoPlayer.pause()
                        } else {
                            exoPlayer.play()
                        }
                    },
                    shape = CircleShape,
                    colors = ButtonDefaults.buttonColors(containerColor = PreviewViolet),
                    contentPadding = PaddingValues(0.dp),
                    modifier = Modifier.size(58.dp)
                ) {
                    if (isBuffering && !isPlaying) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(24.dp),
                            strokeWidth = 2.5.dp,
                            color = Color.White
                        )
                    } else {
                        Icon(
                            imageVector = if (isPlaying) Icons.Rounded.Pause else Icons.Rounded.PlayArrow,
                            contentDescription = if (isPlaying) "暂停" else "播放",
                            tint = Color.White,
                            modifier = Modifier.size(32.dp)
                        )
                    }
                }

                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    IconButton(
                        onClick = {
                            val maxPos = durationMs.takeIf { it > 0L } ?: (exoPlayer.currentPosition + 15_000L)
                            val target = (exoPlayer.currentPosition + 15_000L).coerceAtMost(maxPos)
                            exoPlayer.seekTo(target)
                            currentPosMs = target
                        }
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.FastForward,
                            contentDescription = "快进 15 秒",
                            tint = PreviewInkPrimary,
                            modifier = Modifier.size(28.dp)
                        )
                    }
                    Text("+15s", fontSize = 10.sp, color = PreviewInkMuted, style = PreviewTnumStyle)
                }
            }

            // Playback speed selector pills
            LazyRow(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                item {
                    Text(
                        text = "倍速",
                        fontSize = 11.sp,
                        color = PreviewInkMuted,
                        modifier = Modifier.padding(end = 2.dp)
                    )
                }
                items(speedOptions.size) { idx ->
                    val speed = speedOptions[idx]
                    val selected = playbackSpeed == speed
                    Surface(
                        shape = RoundedCornerShape(8.dp),
                        color = if (selected) PreviewViolet else PreviewSlateSoft,
                        modifier = Modifier.clickable {
                            playbackSpeed = speed
                            exoPlayer.playbackParameters = PlaybackParameters(speed)
                        }
                    ) {
                        Text(
                            text = "${speed}x",
                            fontSize = 11.sp,
                            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                            color = if (selected) Color.White else PreviewInkPrimary,
                            style = PreviewTnumStyle,
                            modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp)
                        )
                    }
                }
            }

            // External player fallback button
            OutlinedButton(
                onClick = { openStreamWithExternalPlayer(context, streamUrl, true, onNotify) },
                shape = RoundedCornerShape(10.dp),
                border = BorderStroke(1.dp, PreviewBorder),
                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 7.dp)
            ) {
                Icon(
                    imageVector = Icons.Rounded.OpenInNew,
                    contentDescription = null,
                    tint = PreviewCobalt,
                    modifier = Modifier.size(15.dp)
                )
                Spacer(Modifier.width(6.dp))
                Text("外部播放器打开", fontSize = 12.sp, color = PreviewCobalt, fontWeight = FontWeight.Medium)
            }
        }
    }
}

/**
 * Native PdfRenderer preview with cache reuse, progress bar, page counter,
 * zoom controls (1x / 1.5x / 2x), and system-app opening via FileProvider.
 */
@Composable
internal fun PdfDocumentPreview(
    entry: FileEntry,
    streamUrl: String?,
    authToken: String,
    activeChannel: String,
    hostId: String,
    onDownload: () -> Unit,
    onNotify: (String, Boolean) -> Unit,
    fallbackStreamUrl: String? = null
) {
    val context = LocalContext.current
    var pdfFile by remember(entry.path) { mutableStateOf<File?>(null) }
    var isLoading by remember(entry.path) { mutableStateOf(true) }
    var loadError by remember(entry.path) { mutableStateOf<String?>(null) }
    var bytesDone by remember(entry.path) { mutableStateOf(0L) }
    var totalBytes by remember(entry.path) { mutableStateOf(entry.size.coerceAtLeast(0L)) }
    var zoomScale by remember(entry.path) { mutableFloatStateOf(1.0f) }

    LaunchedEffect(entry.path, streamUrl, fallbackStreamUrl) {
        isLoading = true
        loadError = null
        pdfFile = null
        val res = withContext(Dispatchers.IO) {
            val downloaded = downloadFileForPreview(
                context = context.applicationContext,
                entry = entry,
                streamUrl = streamUrl,
                authToken = authToken,
                activeChannel = activeChannel,
                hostId = hostId,
                onProgress = { done, total ->
                    bytesDone = done
                    totalBytes = total
                },
                fallbackStreamUrl = fallbackStreamUrl
            )
            downloaded.onSuccess { file ->
                if (!currentCoroutineContext().isActive) {
                    PreviewCacheManager.deleteFileQuietly(file)
                } else {
                    PreviewCacheManager.sweepPreviewCache(
                        context = context.applicationContext,
                        keepPaths = setOf(file.absolutePath)
                    )
                }
            }
            downloaded
        }
        res.onSuccess { file ->
            pdfFile = file
        }.onFailure { err ->
            loadError = err.message ?: "下载 PDF 失败"
        }
        isLoading = false
    }

    val activeFile = pdfFile
    when {
        isLoading -> {
            PreviewDownloadProgressBody(
                label = "正在加载 PDF 文档…",
                bytesDone = bytesDone,
                totalBytes = totalBytes
            )
        }
        loadError != null || activeFile == null -> {
            PreviewErrorBody(
                message = loadError ?: "无法读取 PDF 文档",
                onDownload = onDownload
            )
        }
        else -> {
            val renderLock = remember(activeFile.absolutePath) { Any() }
            var renderer by remember(activeFile.absolutePath) { mutableStateOf<PdfRenderer?>(null) }
            var pfd by remember(activeFile.absolutePath) { mutableStateOf<ParcelFileDescriptor?>(null) }
            var pageCount by remember(activeFile.absolutePath) { mutableIntStateOf(0) }
            var openError by remember(activeFile.absolutePath) { mutableStateOf<String?>(null) }
            val closed = remember(activeFile.absolutePath) { java.util.concurrent.atomic.AtomicBoolean(false) }
            var handedOffToExternalApp by remember(activeFile.absolutePath) { mutableStateOf(false) }
            val handedOffRef = remember(activeFile.absolutePath) { java.util.concurrent.atomic.AtomicBoolean(false) }

            LaunchedEffect(activeFile.absolutePath) {
                val opened = withContext(Dispatchers.IO) {
                    var localPfd: ParcelFileDescriptor? = null
                    var localRenderer: PdfRenderer? = null
                    try {
                        localPfd = ParcelFileDescriptor.open(activeFile, ParcelFileDescriptor.MODE_READ_ONLY)
                        localRenderer = PdfRenderer(localPfd)
                        val count = localRenderer.pageCount
                        if (closed.get()) {
                            synchronized(renderLock) {
                                runCatching { localRenderer.close() }
                                runCatching { localPfd.close() }
                            }
                            if (!handedOffRef.get()) {
                                PreviewCacheManager.deleteFileQuietly(activeFile)
                            }
                            Result.failure(kotlinx.coroutines.CancellationException("PDF preview disposed"))
                        } else {
                            Result.success(Triple(localPfd, localRenderer, count))
                        }
                    } catch (t: Throwable) {
                        runCatching { localRenderer?.close() }
                        runCatching { localPfd?.close() }
                        Result.failure(t)
                    }
                }
                opened.onSuccess { (openedPfd, openedRenderer, count) ->
                    if (closed.get()) {
                        CoroutineScope(Dispatchers.IO).launch {
                            synchronized(renderLock) {
                                runCatching { openedRenderer.close() }
                                runCatching { openedPfd.close() }
                            }
                            if (!handedOffRef.get()) {
                                PreviewCacheManager.deleteFileQuietly(activeFile)
                            }
                        }
                    } else {
                        pfd = openedPfd
                        renderer = openedRenderer
                        pageCount = count
                    }
                }.onFailure { err ->
                    if (err !is kotlinx.coroutines.CancellationException) {
                        openError = "无法解析 PDF：${err.message ?: "文件可能已损坏"}"
                    }
                }
            }

            DisposableEffect(activeFile.absolutePath) {
                onDispose {
                    closed.set(true)
                    val rendererToClose = renderer
                    val pfdToClose = pfd
                    renderer = null
                    pfd = null
                    val shouldDelete = !handedOffToExternalApp && !handedOffRef.get()
                    CoroutineScope(Dispatchers.IO).launch {
                        synchronized(renderLock) {
                            runCatching { rendererToClose?.close() }
                            runCatching { pfdToClose?.close() }
                        }
                        if (shouldDelete) {
                            PreviewCacheManager.deleteFileQuietly(activeFile)
                        }
                    }
                }
            }

            if (openError != null) {
                PreviewErrorBody(message = openError.orEmpty(), onDownload = onDownload)
            } else {
                val listState = rememberLazyListState()
                val currentPage by remember(pageCount) {
                    derivedStateOf {
                        if (pageCount <= 0) 0 else (listState.firstVisibleItemIndex + 1).coerceIn(1, pageCount)
                    }
                }
                val activeRenderer = renderer

                Column(modifier = Modifier.fillMaxWidth()) {
                    // Toolbar: page counter + zoom + open in system app
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(PreviewSlateSoft)
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Text(
                            text = if (pageCount > 0) "第 $currentPage / $pageCount 页" else "加载中…",
                            fontSize = 11.sp,
                            color = PreviewSlate,
                            fontWeight = FontWeight.SemiBold,
                            style = PreviewTnumStyle
                        )
                        Spacer(Modifier.weight(1f))
                        listOf(1.0f to "1x", 1.5f to "1.5x", 2.0f to "2x").forEach { (scale, label) ->
                            val selected = zoomScale == scale
                            Surface(
                                shape = RoundedCornerShape(6.dp),
                                color = if (selected) PreviewCobalt else PreviewCard,
                                border = if (selected) null else BorderStroke(0.75.dp, PreviewBorder),
                                modifier = Modifier.clickable { zoomScale = scale }
                            ) {
                                Text(
                                    text = label,
                                    fontSize = 10.sp,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                    color = if (selected) Color.White else PreviewInkPrimary,
                                    style = PreviewTnumStyle,
                                    modifier = Modifier.padding(horizontal = 7.dp, vertical = 4.dp)
                                )
                            }
                        }
                        TextButton(
                            onClick = {
                                handedOffToExternalApp = true
                                handedOffRef.set(true)
                                openWithSystemApp(
                                    context = context,
                                    file = activeFile,
                                    mimeType = "application/pdf",
                                    chooserTitle = "选择 PDF 阅读器",
                                    onNotify = onNotify
                                )
                            },
                            contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp)
                        ) {
                            Icon(
                                Icons.Rounded.OpenInNew,
                                contentDescription = "系统应用打开",
                                tint = PreviewCobalt,
                                modifier = Modifier.size(14.dp)
                            )
                            Spacer(Modifier.width(3.dp))
                            Text("系统应用打开", fontSize = 11.sp, color = PreviewCobalt, fontWeight = FontWeight.SemiBold)
                        }
                    }
                    HorizontalDivider(color = PreviewBorder, thickness = 0.5.dp)

                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 260.dp, max = 520.dp)
                            .background(PreviewSurfaceElevated)
                    ) {
                        val hScroll = rememberScrollState()
                        val pageWidthDp = (360f * zoomScale).dp
                        LazyColumn(
                            state = listState,
                            modifier = Modifier
                                .fillMaxSize()
                                .let { if (zoomScale > 1.0f) it.horizontalScroll(hScroll) else it },
                            contentPadding = PaddingValues(10.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                            horizontalAlignment = Alignment.CenterHorizontally
                        ) {
                            if (activeRenderer != null && pageCount > 0) {
                                items(pageCount, key = { it }) { pageIdx ->
                                    PdfPageItem(
                                        renderer = activeRenderer,
                                        renderLock = renderLock,
                                        pageIndex = pageIdx,
                                        isClosed = { closed.get() },
                                        renderWidthPx = (1080f * zoomScale).roundToInt().coerceIn(720, 2200),
                                        modifier = if (zoomScale > 1.0f) {
                                            Modifier.width(pageWidthDp)
                                        } else {
                                            Modifier.fillMaxWidth()
                                        }
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PdfPageItem(
    renderer: PdfRenderer,
    renderLock: Any,
    pageIndex: Int,
    isClosed: () -> Boolean,
    renderWidthPx: Int,
    modifier: Modifier = Modifier
) {
    var pageBitmap by remember(renderer, pageIndex, renderWidthPx) { mutableStateOf<Bitmap?>(null) }

    LaunchedEffect(renderer, pageIndex, renderWidthPx) {
        val rendered = withContext(Dispatchers.IO) {
            synchronized(renderLock) {
                if (isClosed()) return@synchronized null
                var page: PdfRenderer.Page? = null
                try {
                    page = renderer.openPage(pageIndex)
                    val scale = renderWidthPx.toFloat() / page.width.coerceAtLeast(1).toFloat()
                    val bmpW = renderWidthPx
                    val bmpH = (page.height * scale).roundToInt().coerceIn(1, 3200)
                    val bmp = Bitmap.createBitmap(bmpW, bmpH, Bitmap.Config.ARGB_8888)
                    bmp.eraseColor(AndroidColor.WHITE)
                    page.render(bmp, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                    bmp
                } catch (_: Throwable) {
                    null
                } finally {
                    runCatching { page?.close() }
                }
            }
        }
        pageBitmap = rendered
    }

    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(6.dp),
        color = Color.White,
        shadowElevation = 2.dp
    ) {
        val bmp = pageBitmap
        if (bmp != null) {
            val imageBitmap = remember(bmp) { bmp.asImageBitmap() }
            val ratio = (bmp.width.toFloat() / bmp.height.coerceAtLeast(1).toFloat()).coerceIn(0.3f, 3.0f)
            Image(
                bitmap = imageBitmap,
                contentDescription = "PDF 第 ${pageIndex + 1} 页",
                contentScale = ContentScale.Fit,
                modifier = Modifier
                    .fillMaxWidth()
                    .aspectRatio(ratio)
            )
        } else {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(220.dp),
                contentAlignment = Alignment.Center
            ) {
                CircularProgressIndicator(
                    modifier = Modifier.size(20.dp),
                    strokeWidth = 2.dp,
                    color = PreviewCobalt
                )
            }
        }
    }
}

// ============================================================
// Pure-Kotlin Zero-Dependency Office (.docx / .xlsx) Preview
// ============================================================

internal sealed class DocxBlock {
    data class Paragraph(val text: String) : DocxBlock()
    data class Table(val rows: List<List<String>>) : DocxBlock()
}

internal data class XlsxSheet(
    val name: String,
    val rows: List<List<String>>,
    val maxColumns: Int,
    val truncated: Boolean
)

private const val MAX_DOCX_XML_BYTES = 16 * 1024 * 1024

private class StopXmlParsingException : SAXException()

private fun newSafeSaxParser(): SAXParser {
    val factory = SAXParserFactory.newInstance()
    factory.isNamespaceAware = false
    runCatching { factory.setFeature("http://xml.org/sax/features/external-general-entities", false) }
    runCatching { factory.setFeature("http://xml.org/sax/features/external-parameter-entities", false) }
    runCatching { factory.setFeature("http://apache.org/xml/features/disallow-doctype-decl", true) }
    return factory.newSAXParser()
}

private fun saxLocalName(localName: String?, qName: String?): String {
    val raw = if (!qName.isNullOrEmpty()) qName else localName.orEmpty()
    return raw.substringAfter(':')
}

private fun saxAttr(attributes: Attributes?, name: String): String? {
    if (attributes == null) return null
    attributes.getValue(name)?.let { return it }
    for (i in 0 until attributes.length) {
        val qn = attributes.getQName(i)
        val ln = attributes.getLocalName(i)
        if (qn == name || ln == name || qn.substringAfter(':') == name) {
            return attributes.getValue(i)
        }
    }
    return null
}

internal fun trimIncompleteTrailingUtf8(bytes: ByteArray): ByteArray {
    if (bytes.isEmpty()) return bytes
    var i = bytes.size - 1
    var contCount = 0
    while (i >= 0 && contCount < 3 && (bytes[i].toInt() and 0xC0) == 0x80) {
        i--
        contCount++
    }
    if (i < 0) return bytes
    val lead = bytes[i].toInt() and 0xFF
    val expectedLen = when {
        (lead and 0x80) == 0x00 -> 1
        (lead and 0xE0) == 0xC0 -> 2
        (lead and 0xF0) == 0xE0 -> 3
        (lead and 0xF8) == 0xF0 -> 4
        else -> 1
    }
    val actualLen = bytes.size - i
    return if (actualLen < expectedLen) bytes.copyOfRange(0, i) else bytes
}

private fun readZipEntryBounded(zis: ZipInputStream, maxBytes: Int): ByteArray {
    val out = ByteArrayOutputStream()
    val buf = ByteArray(16 * 1024)
    var total = 0
    while (true) {
        val read = zis.read(buf)
        if (read <= 0) break
        total += read
        if (total > maxBytes) {
            error("文档正文体积超过安全上限（${maxBytes / (1024 * 1024)} MB），请使用外部应用打开")
        }
        out.write(buf, 0, read)
    }
    return out.toByteArray()
}

internal fun parseDocxBlocks(bytes: ByteArray): List<DocxBlock> =
    parseDocxBlocks(ByteArrayInputStream(bytes))

internal fun parseDocxBlocks(file: File): List<DocxBlock> =
    file.inputStream().buffered().use { parseDocxBlocks(it) }

internal fun parseDocxBlocks(input: InputStream): List<DocxBlock> {
    var docXmlBytes: ByteArray? = null
    ZipInputStream(input).use { zis ->
        var entry = zis.nextEntry
        while (entry != null) {
            if (!entry.isDirectory && entry.name.equals("word/document.xml", ignoreCase = true)) {
                docXmlBytes = readZipEntryBounded(zis, MAX_DOCX_XML_BYTES)
                break
            }
            entry = zis.nextEntry
        }
    }
    val xml = docXmlBytes ?: return emptyList()

    val blocks = ArrayList<DocxBlock>()
    val currentPara = StringBuilder()
    var inParagraph = false
    var inTable = false
    var inCell = false
    var inText = false
    var currentTableRows = ArrayList<List<String>>()
    var currentRow = ArrayList<String>()
    val currentCell = StringBuilder()

    val handler = object : DefaultHandler() {
        override fun startElement(uri: String?, localName: String?, qName: String?, attributes: Attributes?) {
            when (saxLocalName(localName, qName)) {
                "tbl" -> {
                    inTable = true
                    currentTableRows = ArrayList()
                }
                "tr" -> if (inTable) currentRow = ArrayList()
                "tc" -> if (inTable) {
                    inCell = true
                    currentCell.setLength(0)
                }
                "p" -> {
                    inParagraph = true
                    currentPara.setLength(0)
                }
                "t" -> inText = true
                "tab" -> if (inParagraph) currentPara.append('\t')
                "br" -> if (inParagraph) currentPara.append('\n')
            }
        }

        override fun characters(ch: CharArray?, start: Int, length: Int) {
            if (inText && inParagraph && ch != null && length > 0) {
                currentPara.append(ch, start, length)
            }
        }

        override fun endElement(uri: String?, localName: String?, qName: String?) {
            when (saxLocalName(localName, qName)) {
                "t" -> inText = false
                "p" -> {
                    val line = currentPara.toString().trim()
                    if (inCell) {
                        if (line.isNotEmpty()) {
                            if (currentCell.isNotEmpty()) currentCell.append('\n')
                            currentCell.append(line)
                        }
                    } else if (!inTable && line.isNotEmpty()) {
                        blocks.add(DocxBlock.Paragraph(line))
                    }
                    inParagraph = false
                }
                "tc" -> {
                    if (inTable) {
                        currentRow.add(currentCell.toString().trim())
                        inCell = false
                    }
                }
                "tr" -> {
                    if (inTable && currentRow.isNotEmpty()) {
                        currentTableRows.add(currentRow.toList())
                    }
                }
                "tbl" -> {
                    if (currentTableRows.isNotEmpty()) {
                        blocks.add(DocxBlock.Table(currentTableRows.toList()))
                    }
                    inTable = false
                }
            }
        }
    }

    val source = InputSource(ByteArrayInputStream(xml)).apply { encoding = "UTF-8" }
    newSafeSaxParser().parse(source, handler)
    return blocks
}

private fun parseXlsxSharedStrings(xmlBytes: ByteArray): List<String> {
    val result = ArrayList<String>()
    var inItem = false
    var inText = false
    val sb = StringBuilder()

    val handler = object : DefaultHandler() {
        override fun startElement(uri: String?, localName: String?, qName: String?, attributes: Attributes?) {
            val local = saxLocalName(localName, qName)
            if (local == "si") {
                inItem = true
                sb.setLength(0)
            } else if (local == "t" && inItem) {
                inText = true
            }
        }

        override fun characters(ch: CharArray?, start: Int, length: Int) {
            if (inText && inItem && ch != null && length > 0) {
                sb.append(ch, start, length)
            }
        }

        override fun endElement(uri: String?, localName: String?, qName: String?) {
            val local = saxLocalName(localName, qName)
            if (local == "t") {
                inText = false
            } else if (local == "si") {
                result.add(sb.toString())
                inItem = false
            }
        }
    }

    val source = InputSource(ByteArrayInputStream(xmlBytes)).apply { encoding = "UTF-8" }
    newSafeSaxParser().parse(source, handler)
    return result
}

private fun parseXlsxWorkbookSheets(xmlBytes: ByteArray): List<Pair<String, String>> {
    val sheets = ArrayList<Pair<String, String>>() // name to r:id
    val handler = object : DefaultHandler() {
        override fun startElement(uri: String?, localName: String?, qName: String?, attributes: Attributes?) {
            if (saxLocalName(localName, qName) == "sheet") {
                val name = saxAttr(attributes, "name").orEmpty()
                val rid = attributes?.getValue("r:id")
                    ?: saxAttr(attributes, "id")
                    ?: ""
                if (name.isNotBlank()) {
                    sheets.add(name to rid)
                }
            }
        }
    }
    val source = InputSource(ByteArrayInputStream(xmlBytes)).apply { encoding = "UTF-8" }
    newSafeSaxParser().parse(source, handler)
    return sheets
}

private fun parseXlsxRels(xmlBytes: ByteArray): Map<String, String> {
    val map = HashMap<String, String>()
    val handler = object : DefaultHandler() {
        override fun startElement(uri: String?, localName: String?, qName: String?, attributes: Attributes?) {
            if (saxLocalName(localName, qName) == "Relationship") {
                val id = saxAttr(attributes, "Id").orEmpty()
                val target = saxAttr(attributes, "Target").orEmpty()
                if (id.isNotBlank() && target.isNotBlank()) {
                    val normalized = when {
                        target.startsWith("/") -> target.trimStart('/')
                        target.startsWith("xl/") -> target
                        else -> "xl/${target.trimStart('.', '/')}"
                    }
                    map[id] = normalized
                }
            }
        }
    }
    val source = InputSource(ByteArrayInputStream(xmlBytes)).apply { encoding = "UTF-8" }
    newSafeSaxParser().parse(source, handler)
    return map
}

private fun excelColToIndex(cellRef: String): Int? {
    var col = 0
    var hasLetter = false
    for (ch in cellRef) {
        if (ch in 'A'..'Z') {
            hasLetter = true
            col = col * 26 + (ch - 'A' + 1)
        } else if (ch in 'a'..'z') {
            hasLetter = true
            col = col * 26 + (ch - 'a' + 1)
        } else {
            break
        }
    }
    return if (hasLetter) col - 1 else null
}

private fun excelColLabel(index: Int): String {
    var n = index + 1
    val sb = StringBuilder()
    while (n > 0) {
        val rem = (n - 1) % 26
        sb.append(('A'.code + rem).toChar())
        n = (n - 1) / 26
    }
    return sb.reverse().toString()
}

private fun parseXlsxWorksheet(
    name: String,
    xmlBytes: ByteArray,
    sharedStrings: List<String>,
    maxRows: Int = 500,
    maxCols: Int = 60
): XlsxSheet {
    val rows = ArrayList<List<String>>()
    var maxColSeen = 0
    var truncated = false

    var inRow = false
    var inCell = false
    var inValue = false
    var inInlineText = false
    var cellType = ""
    var cellColIdx = -1
    var nextColIdx = 0
    val cellText = StringBuilder()
    var rowMap = HashMap<Int, String>()

    val handler = object : DefaultHandler() {
        override fun startElement(uri: String?, localName: String?, qName: String?, attributes: Attributes?) {
            when (saxLocalName(localName, qName)) {
                "row" -> {
                    if (rows.size >= maxRows) {
                        truncated = true
                        throw StopXmlParsingException()
                    }
                    inRow = true
                    rowMap = HashMap()
                    nextColIdx = 0
                }
                "c" -> if (inRow) {
                    inCell = true
                    cellType = saxAttr(attributes, "t").orEmpty()
                    val ref = saxAttr(attributes, "r").orEmpty()
                    cellColIdx = excelColToIndex(ref) ?: nextColIdx
                    nextColIdx = cellColIdx + 1
                    cellText.setLength(0)
                }
                "v" -> if (inCell) inValue = true
                "t" -> if (inCell && cellType == "inlineStr") inInlineText = true
            }
        }

        override fun characters(ch: CharArray?, start: Int, length: Int) {
            if ((inValue || inInlineText) && ch != null && length > 0) {
                cellText.append(ch, start, length)
            }
        }

        override fun endElement(uri: String?, localName: String?, qName: String?) {
            when (saxLocalName(localName, qName)) {
                "v" -> inValue = false
                "t" -> inInlineText = false
                "c" -> if (inCell) {
                    val raw = cellText.toString()
                    val resolved = when (cellType) {
                        "s" -> raw.toIntOrNull()?.let { sharedStrings.getOrNull(it) } ?: raw
                        "b" -> if (raw == "1" || raw.equals("true", true)) "TRUE" else "FALSE"
                        else -> raw
                    }
                    if (cellColIdx in 0 until maxCols) {
                        rowMap[cellColIdx] = resolved
                        if (cellColIdx + 1 > maxColSeen) maxColSeen = cellColIdx + 1
                    } else if (cellColIdx >= maxCols) {
                        truncated = true
                    }
                    inCell = false
                }
                "row" -> if (inRow) {
                    if (rows.size < maxRows) {
                        val width = ((rowMap.keys.maxOrNull() ?: -1) + 1).coerceIn(0, maxCols)
                        val rowList = List(width) { col -> rowMap[col].orEmpty() }
                        if (rowList.any { it.isNotEmpty() }) {
                            rows.add(rowList)
                        }
                    } else {
                        truncated = true
                    }
                    inRow = false
                }
            }
        }
    }

    try {
        val source = InputSource(ByteArrayInputStream(xmlBytes)).apply { encoding = "UTF-8" }
        newSafeSaxParser().parse(source, handler)
    } catch (_: StopXmlParsingException) {
        // Reached maxRows cap cleanly
    }

    val finalCols = maxColSeen.coerceAtLeast(1)
    return XlsxSheet(name = name, rows = rows, maxColumns = finalCols, truncated = truncated)
}

internal fun parseXlsxWorkbook(bytes: ByteArray): List<XlsxSheet> =
    parseXlsxWorkbook(ByteArrayInputStream(bytes))

internal fun parseXlsxWorkbook(file: File): List<XlsxSheet> =
    file.inputStream().buffered().use { parseXlsxWorkbook(it) }

internal fun parseXlsxWorkbook(input: InputStream): List<XlsxSheet> {
    var sharedStringsBytes: ByteArray? = null
    var workbookBytes: ByteArray? = null
    var relsBytes: ByteArray? = null
    val sheetEntries = HashMap<String, ByteArray>()

    var totalXlsxBytes = 0
    val maxTotalXlsxBytes = 32 * 1024 * 1024

    fun readXlsxPart(zis: ZipInputStream): ByteArray {
        val remaining = (maxTotalXlsxBytes - totalXlsxBytes).coerceAtLeast(0)
        val bytes = readZipEntryBounded(zis, minOf(MAX_DOCX_XML_BYTES, remaining))
        totalXlsxBytes += bytes.size
        return bytes
    }

    ZipInputStream(input).use { zis ->
        var entry = zis.nextEntry
        while (entry != null) {
            if (!entry.isDirectory) {
                val lower = entry.name.lowercase(Locale.US)
                when {
                    lower == "xl/sharedstrings.xml" -> sharedStringsBytes = readXlsxPart(zis)
                    lower == "xl/workbook.xml" -> workbookBytes = readXlsxPart(zis)
                    lower == "xl/_rels/workbook.xml.rels" -> relsBytes = readXlsxPart(zis)
                    lower.startsWith("xl/worksheets/") && lower.endsWith(".xml") -> {
                        sheetEntries[entry.name] = readXlsxPart(zis)
                    }
                }
            }
            entry = zis.nextEntry
        }
    }

    val sharedStrings = sharedStringsBytes?.let { parseXlsxSharedStrings(it) }.orEmpty()
    val workbookSheets = workbookBytes?.let { parseXlsxWorkbookSheets(it) }.orEmpty()
    val relsMap = relsBytes?.let { parseXlsxRels(it) }.orEmpty()

    if (workbookSheets.isNotEmpty()) {
        val parsed = ArrayList<XlsxSheet>(workbookSheets.size)
        workbookSheets.forEachIndexed { idx, (name, rid) ->
            val targetPath = relsMap[rid] ?: "xl/worksheets/sheet${idx + 1}.xml"
            val matchedBytes = sheetEntries.entries.firstOrNull {
                it.key.equals(targetPath, ignoreCase = true)
            }?.value
            if (matchedBytes != null) {
                parsed.add(parseXlsxWorksheet(name, matchedBytes, sharedStrings))
            }
        }
        if (parsed.isNotEmpty()) return parsed
    }

    // Fallback: sort xl/worksheets/sheet*.xml naturally
    return sheetEntries.entries
        .sortedBy {
            Regex("(\\d+)\\.xml$", RegexOption.IGNORE_CASE)
                .find(it.key)?.groupValues?.getOrNull(1)?.toIntOrNull() ?: Int.MAX_VALUE
        }
        .mapIndexed { idx, (_, bytes) ->
            parseXlsxWorksheet("Sheet ${idx + 1}", bytes, sharedStrings)
        }
}

private class OfficeLoadOutcome(
    val file: File?,
    val bytes: ByteArray?,
    val blocks: List<DocxBlock>,
    val sheets: List<XlsxSheet>
)

@Composable
internal fun OfficeDocumentPreview(
    entry: FileEntry,
    kind: String, // "docx" | "xlsx"
    streamUrl: String?,
    authToken: String,
    activeChannel: String,
    hostId: String,
    onDownload: () -> Unit,
    onNotify: (String, Boolean) -> Unit,
    fallbackStreamUrl: String? = null
) {
    val context = LocalContext.current
    val coroutineScope = rememberCoroutineScope()
    val cacheKey = remember(entry.path, entry.size, entry.modifiedUnix) {
        "${entry.path}|${entry.size}|${entry.modifiedUnix}"
    }
    var cachedFile by remember(entry.path) { mutableStateOf<File?>(null) }
    var inMemoryBytes by remember(entry.path) { mutableStateOf<ByteArray?>(null) }
    var handedOffToExternalApp by remember(entry.path) { mutableStateOf(false) }
    var docxBlocks by remember(entry.path) { mutableStateOf<List<DocxBlock>>(emptyList()) }
    var xlsxSheets by remember(entry.path) { mutableStateOf<List<XlsxSheet>>(emptyList()) }
    var selectedSheetIdx by remember(entry.path) { mutableIntStateOf(0) }
    var isLoading by remember(entry.path) { mutableStateOf(true) }
    var loadError by remember(entry.path) { mutableStateOf<String?>(null) }
    var bytesDone by remember(entry.path) { mutableStateOf(0L) }
    var totalBytes by remember(entry.path) { mutableStateOf(entry.size.coerceAtLeast(0L)) }

    val mimeType = if (kind == "docx") {
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    } else {
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    }

    DisposableEffect(cachedFile) {
        val fileToClean = cachedFile
        onDispose {
            if (fileToClean != null && !handedOffToExternalApp) {
                PreviewCacheManager.deleteFileQuietly(fileToClean)
            }
        }
    }

    LaunchedEffect(entry.path, streamUrl, fallbackStreamUrl, kind) {
        isLoading = true
        loadError = null
        cachedFile = null
        inMemoryBytes = null
        handedOffToExternalApp = false
        docxBlocks = emptyList()
        xlsxSheets = emptyList()
        selectedSheetIdx = 0

        val res = withContext(Dispatchers.IO) {
            try {
                // 1. Check in-memory LRU cache first (zero disk I/O, zero network)
                val cachedBytes = OfficeMemoryCache.get(cacheKey)
                if (cachedBytes != null) {
                    val outcome = if (kind == "docx") {
                        OfficeLoadOutcome(
                            file = null,
                            bytes = cachedBytes,
                            blocks = parseDocxBlocks(cachedBytes),
                            sheets = emptyList()
                        )
                    } else {
                        OfficeLoadOutcome(
                            file = null,
                            bytes = cachedBytes,
                            blocks = emptyList(),
                            sheets = parseXlsxWorkbook(cachedBytes)
                        )
                    }
                    return@withContext Result.success(outcome)
                }

                // 2. Pure in-memory HTTP loading for small files (<= 8 MiB) or unknown size staying <= 8 MiB
                val hasHttpUrl = !streamUrl.isNullOrBlank() || !fallbackStreamUrl.isNullOrBlank()
                val tryInMemory = hasHttpUrl && entry.size <= OFFICE_IN_MEMORY_MAX_BYTES
                var fellBackToDisk = false
                if (tryInMemory) {
                    val memResult = downloadBytesForPreview(
                        streamUrl = streamUrl,
                        fallbackStreamUrl = fallbackStreamUrl,
                        authToken = authToken,
                        maxBytes = OFFICE_IN_MEMORY_MAX_BYTES,
                        onProgress = { done, total ->
                            bytesDone = done
                            totalBytes = if (total > 0L) total else entry.size.coerceAtLeast(0L)
                        }
                    )
                    if (memResult.isSuccess) {
                        val bytes = memResult.getOrThrow()
                        if (bytes.size.toLong() <= OFFICE_IN_MEMORY_MAX_BYTES) {
                            OfficeMemoryCache.put(cacheKey, bytes)
                        }
                        val outcome = if (kind == "docx") {
                            OfficeLoadOutcome(
                                file = null,
                                bytes = bytes,
                                blocks = parseDocxBlocks(bytes),
                                sheets = emptyList()
                            )
                        } else {
                            OfficeLoadOutcome(
                                file = null,
                                bytes = bytes,
                                blocks = emptyList(),
                                sheets = parseXlsxWorkbook(bytes)
                            )
                        }
                        return@withContext Result.success(outcome)
                    }
                    val err = memResult.exceptionOrNull()
                    val canUseJniFallback = activeChannel == "direct" &&
                        hostId.isNotBlank() &&
                        P2pForegroundService.isEngineActive()
                    if (err is PreviewSizeLimitExceededException || canUseJniFallback) {
                        fellBackToDisk = true
                    } else {
                        return@withContext Result.failure(err ?: IllegalStateException("下载预览文档失败"))
                    }
                }

                // 3. Disk-backed download for large files (> 8 MiB), size overflow, or JNI fallback
                if (!tryInMemory || fellBackToDisk) {
                    val file = downloadFileForPreview(
                        context = context.applicationContext,
                        entry = entry,
                        streamUrl = streamUrl,
                        authToken = authToken,
                        activeChannel = activeChannel,
                        hostId = hostId,
                        onProgress = { done, total ->
                            bytesDone = done
                            totalBytes = total
                        },
                        fallbackStreamUrl = fallbackStreamUrl
                    ).getOrThrow()

                    if (!currentCoroutineContext().isActive) {
                        PreviewCacheManager.deleteFileQuietly(file)
                        throw kotlinx.coroutines.CancellationException("Office preview cancelled")
                    }
                    PreviewCacheManager.sweepPreviewCache(
                        context = context.applicationContext,
                        keepPaths = setOf(file.absolutePath)
                    )

                    val outcome = if (kind == "docx") {
                        OfficeLoadOutcome(
                            file = file,
                            bytes = null,
                            blocks = parseDocxBlocks(file),
                            sheets = emptyList()
                        )
                    } else {
                        OfficeLoadOutcome(
                            file = file,
                            bytes = null,
                            blocks = emptyList(),
                            sheets = parseXlsxWorkbook(file)
                        )
                    }
                    return@withContext Result.success(outcome)
                }
                Result.failure(IllegalStateException("无可用预览流地址"))
            } catch (ce: kotlinx.coroutines.CancellationException) {
                throw ce
            } catch (t: Throwable) {
                Result.failure(t)
            }
        }
        res.onSuccess { outcome ->
            cachedFile = outcome.file
            inMemoryBytes = outcome.bytes
            docxBlocks = outcome.blocks
            xlsxSheets = outcome.sheets
        }.onFailure { err ->
            loadError = err.message ?: "解析 Office 文档失败"
        }
        isLoading = false
    }

    when {
        isLoading -> {
            PreviewDownloadProgressBody(
                label = if (kind == "docx") "正在下载并解析 Word 文档…" else "正在下载并解析 Excel 表格…",
                bytesDone = bytesDone,
                totalBytes = totalBytes
            )
        }
        loadError != null || (cachedFile == null && inMemoryBytes == null) -> {
            PreviewErrorBody(
                message = loadError ?: "无法解析文档",
                onDownload = onDownload
            )
        }
        else -> {
            val activeCachedFile = cachedFile
            val activeInMemoryBytes = inMemoryBytes
            Column(modifier = Modifier.fillMaxWidth()) {
                // Action header
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(PreviewSlateSoft)
                        .padding(horizontal = 10.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Icon(
                        imageVector = if (kind == "docx") Icons.Rounded.Description else Icons.Rounded.TableChart,
                        contentDescription = null,
                        tint = if (kind == "docx") PreviewCobalt else PreviewGreen,
                        modifier = Modifier.size(16.dp)
                    )
                    Text(
                        text = if (kind == "docx") {
                            "共 ${docxBlocks.size} 段/表"
                        } else {
                            "共 ${xlsxSheets.size} 个工作表"
                        },
                        fontSize = 11.sp,
                        color = PreviewSlate,
                        style = PreviewTnumStyle,
                        modifier = Modifier.weight(1f)
                    )
                    TextButton(
                        onClick = onDownload,
                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp)
                    ) {
                        Icon(
                            Icons.Rounded.Download,
                            contentDescription = "下载保存到手机",
                            tint = PreviewInkSecondary,
                            modifier = Modifier.size(14.dp)
                        )
                        Spacer(Modifier.width(3.dp))
                        Text("下载保存到手机", fontSize = 11.sp, color = PreviewInkSecondary)
                    }
                }
                HorizontalDivider(color = PreviewBorder, thickness = 0.5.dp)

                // Prominent "用系统应用打开 (WPS / Office)" bar
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(PreviewCobaltSoft)
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Button(
                        onClick = {
                            if (activeCachedFile != null) {
                                handedOffToExternalApp = true
                                openWithSystemApp(
                                    context = context,
                                    file = activeCachedFile,
                                    mimeType = mimeType,
                                    chooserTitle = "用 WPS / Office 打开",
                                    onNotify = onNotify
                                )
                            } else if (activeInMemoryBytes != null) {
                                coroutineScope.launch {
                                    val written = withContext(Dispatchers.IO) {
                                        runCatching {
                                            val target = safePreviewCacheFile(
                                                context = context.applicationContext,
                                                remotePath = entry.path,
                                                fileName = entry.name,
                                                modifiedUnix = entry.modifiedUnix
                                            )
                                            target.writeBytes(activeInMemoryBytes)
                                            PreviewCacheManager.sweepPreviewCache(
                                                context = context.applicationContext,
                                                keepPaths = setOf(target.absolutePath)
                                            )
                                            target
                                        }
                                    }
                                    written.onSuccess { outFile ->
                                        handedOffToExternalApp = true
                                        cachedFile = outFile
                                        openWithSystemApp(
                                            context = context,
                                            file = outFile,
                                            mimeType = mimeType,
                                            chooserTitle = "用 WPS / Office 打开",
                                            onNotify = onNotify
                                        )
                                    }.onFailure { err ->
                                        onNotify("准备外部打开文件失败：${err.message ?: "写入缓存失败"}", true)
                                    }
                                }
                            }
                        },
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(10.dp),
                        colors = ButtonDefaults.buttonColors(containerColor = PreviewCobalt),
                        contentPadding = PaddingValues(vertical = 8.dp)
                    ) {
                        Icon(Icons.Rounded.OpenInNew, contentDescription = null, modifier = Modifier.size(15.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("用系统应用打开 (WPS / Office)", fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                    }
                }
                HorizontalDivider(color = PreviewBorder, thickness = 0.5.dp)

                if (kind == "docx") {
                    SelectionContainer {
                        LazyColumn(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 200.dp, max = 460.dp)
                                .background(PreviewCard),
                            contentPadding = PaddingValues(14.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            if (docxBlocks.isEmpty()) {
                                item {
                                    Text(
                                        text = "（未能提取文本内容，可能包含纯图片或受保护格式，可点击上方用系统应用打开）",
                                        fontSize = 12.sp,
                                        color = PreviewInkMuted
                                    )
                                }
                            } else {
                                itemsIndexed(docxBlocks) { _, block ->
                                    when (block) {
                                        is DocxBlock.Paragraph -> {
                                            Text(
                                                text = block.text,
                                                fontSize = 13.sp,
                                                lineHeight = 20.sp,
                                                color = PreviewInkPrimary
                                            )
                                        }
                                        is DocxBlock.Table -> {
                                            val hScroll = rememberScrollState()
                                            Column(
                                                modifier = Modifier
                                                    .fillMaxWidth()
                                                    .horizontalScroll(hScroll)
                                                    .border(0.75.dp, PreviewBorder, RoundedCornerShape(6.dp))
                                            ) {
                                                block.rows.forEachIndexed { rIdx, row ->
                                                    Row(
                                                        modifier = Modifier.background(
                                                            if (rIdx == 0) PreviewSlateSoft else PreviewCard
                                                        )
                                                    ) {
                                                        row.forEach { cell ->
                                                            Box(
                                                                modifier = Modifier
                                                                    .width(128.dp)
                                                                    .border(0.5.dp, PreviewBorder)
                                                                    .padding(horizontal = 8.dp, vertical = 6.dp)
                                                            ) {
                                                                Text(
                                                                    text = cell,
                                                                    fontSize = 12.sp,
                                                                    fontWeight = if (rIdx == 0) FontWeight.SemiBold else FontWeight.Normal,
                                                                    color = PreviewInkPrimary
                                                                )
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else {
                    // XLSX Sheet Tabs + Grid
                    if (xlsxSheets.isEmpty()) {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(24.dp),
                            contentAlignment = Alignment.Center
                        ) {
                            Text(
                                text = "未能提取工作表内容，请点击上方用系统应用打开。",
                                fontSize = 12.sp,
                                color = PreviewInkMuted,
                                textAlign = TextAlign.Center
                            )
                        }
                    } else {
                        LazyRow(
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(PreviewCard)
                        ) {
                            itemsIndexed(xlsxSheets) { idx, sheet ->
                                val selected = idx == selectedSheetIdx
                                Surface(
                                    shape = RoundedCornerShape(8.dp),
                                    color = if (selected) PreviewGreen else PreviewSlateSoft,
                                    modifier = Modifier.clickable { selectedSheetIdx = idx }
                                ) {
                                    Text(
                                        text = sheet.name,
                                        fontSize = 11.sp,
                                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                        color = if (selected) Color.White else PreviewInkPrimary,
                                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp)
                                    )
                                }
                            }
                        }
                        HorizontalDivider(color = PreviewBorder, thickness = 0.5.dp)

                        val activeSheet = xlsxSheets.getOrElse(selectedSheetIdx) { xlsxSheets.first() }
                        val hScroll = rememberScrollState()
                        val colCount = activeSheet.maxColumns.coerceAtLeast(1)

                        SelectionContainer {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 200.dp, max = 440.dp)
                                    .background(PreviewCard)
                            ) {
                                if (activeSheet.truncated) {
                                    Text(
                                        text = "工作表较大，仅展示前 500 行 × 60 列（完整内容请用 WPS / Office 打开）",
                                        fontSize = 10.sp,
                                        color = PreviewAmber,
                                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)
                                    )
                                }
                                LazyColumn(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .weight(1f, fill = false)
                                        .horizontalScroll(hScroll)
                                ) {
                                    item(key = "__header__") {
                                        Row(modifier = Modifier.background(PreviewSlateSoft)) {
                                            Box(
                                                modifier = Modifier
                                                    .width(42.dp)
                                                    .border(0.5.dp, PreviewBorder)
                                                    .padding(vertical = 6.dp),
                                                contentAlignment = Alignment.Center
                                            ) {
                                                Text("#", fontSize = 10.sp, fontWeight = FontWeight.SemiBold, color = PreviewSlate)
                                            }
                                            for (c in 0 until colCount) {
                                                Box(
                                                    modifier = Modifier
                                                        .width(104.dp)
                                                        .border(0.5.dp, PreviewBorder)
                                                        .padding(horizontal = 6.dp, vertical = 6.dp),
                                                    contentAlignment = Alignment.Center
                                                ) {
                                                    Text(
                                                        text = excelColLabel(c),
                                                        fontSize = 10.sp,
                                                        fontWeight = FontWeight.SemiBold,
                                                        color = PreviewSlate
                                                    )
                                                }
                                            }
                                        }
                                    }
                                    itemsIndexed(activeSheet.rows) { rIdx, row ->
                                        Row(
                                            modifier = Modifier.background(
                                                if (rIdx % 2 == 0) PreviewCard else PreviewCanvas
                                            )
                                        ) {
                                            Box(
                                                modifier = Modifier
                                                    .width(42.dp)
                                                    .border(0.5.dp, PreviewBorder)
                                                    .padding(vertical = 6.dp),
                                                contentAlignment = Alignment.Center
                                            ) {
                                                Text(
                                                    text = "${rIdx + 1}",
                                                    fontSize = 10.sp,
                                                    color = PreviewInkMuted,
                                                    style = PreviewTnumStyle
                                                )
                                            }
                                            for (c in 0 until colCount) {
                                                Box(
                                                    modifier = Modifier
                                                        .width(104.dp)
                                                        .border(0.5.dp, PreviewBorder)
                                                        .padding(horizontal = 6.dp, vertical = 6.dp)
                                                ) {
                                                    Text(
                                                        text = row.getOrElse(c) { "" },
                                                        fontSize = 11.sp,
                                                        color = PreviewInkPrimary,
                                                        maxLines = 3,
                                                        overflow = TextOverflow.Ellipsis
                                                    )
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/**
 * Selectable text/code preview wrapped in native Android SelectionContainer
 * with a prominent "复制全部" button.
 */
@Composable
internal fun SelectableTextPreview(
    entry: FileEntry,
    streamUrl: String?,
    authToken: String,
    activeChannel: String,
    hostId: String,
    onDownload: () -> Unit,
    onNotify: (String, Boolean) -> Unit,
    fallbackStreamUrl: String? = null
) {
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val cacheKey = remember(entry.path, entry.size, entry.modifiedUnix) {
        "${entry.path}|${entry.size}|${entry.modifiedUnix}"
    }
    var content by remember(entry.path, streamUrl, fallbackStreamUrl) { mutableStateOf("") }
    var truncated by remember(entry.path, streamUrl, fallbackStreamUrl) { mutableStateOf(false) }
    var isLoading by remember(entry.path, streamUrl, fallbackStreamUrl) { mutableStateOf(true) }
    var loadError by remember(entry.path, streamUrl, fallbackStreamUrl) { mutableStateOf<String?>(null) }

    val maxPreviewBytes = 256 * 1024

    LaunchedEffect(entry.path, streamUrl, fallbackStreamUrl) {
        isLoading = true
        loadError = null
        content = ""
        truncated = false
        val loaded = withContext(Dispatchers.IO) {
            // Pure in-memory LRU cache hit (zero disk I/O)
            val cachedText = TextPreviewMemoryCache.get(cacheKey)
            if (cachedText != null) {
                val isCut = entry.size > maxPreviewBytes.toLong() ||
                    (entry.size <= 0L && cachedText.toByteArray(Charsets.UTF_8).size >= maxPreviewBytes)
                return@withContext Result.success(cachedText to isCut)
            }

            val candidateUrls = listOfNotNull(
                streamUrl?.takeIf { it.isNotBlank() },
                fallbackStreamUrl?.takeIf { it.isNotBlank() && it != streamUrl }
            )
            var httpAttempt: Result<Pair<String, Boolean>> =
                Result.failure(IllegalStateException("无可用预览流地址"))
            for (candidateUrl in candidateUrls) {
                httpAttempt = try {
                    val conn = (URL(candidateUrl).openConnection() as HttpURLConnection).apply {
                        requestMethod = "GET"
                        connectTimeout = if (isLoopbackUrl(candidateUrl)) 2_500 else 8_000
                        readTimeout = 30_000
                        useCaches = false
                        if (authToken.isNotBlank()) {
                            setRequestProperty("Authorization", "Bearer ${authToken.trim()}")
                        }
                        setRequestProperty("Range", "bytes=0-${maxPreviewBytes - 1}")
                    }
                    try {
                        val code = conn.responseCode
                        if (code !in 200..299) error("HTTP $code")
                        val contentRange = conn.getHeaderField("Content-Range").orEmpty()
                        val totalFromRange = contentRange.substringAfter('/', "").toLongOrNull() ?: -1L
                        val contentLen = conn.contentLengthLong
                        val out = ByteArrayOutputStream()
                        val buf = ByteArray(64 * 1024)
                        var totalRead = 0
                        var hitCap = false
                        conn.inputStream.use { input ->
                            while (true) {
                                currentCoroutineContext().ensureActive()
                                val remaining = (maxPreviewBytes + 1) - totalRead
                                if (remaining <= 0) {
                                    hitCap = true
                                    break
                                }
                                val read = input.read(buf, 0, minOf(buf.size, remaining))
                                if (read <= 0) break
                                val toWrite = minOf(read, maxPreviewBytes - totalRead)
                                if (toWrite > 0) {
                                    out.write(buf, 0, toWrite)
                                    totalRead += toWrite
                                }
                                if (read > toWrite) {
                                    hitCap = true
                                    break
                                }
                            }
                        }
                        val isCut = hitCap || (totalFromRange > maxPreviewBytes.toLong()) ||
                            (contentLen > maxPreviewBytes.toLong())
                        val rawBytes = out.toByteArray()
                        val safeBytes = if (isCut) trimIncompleteTrailingUtf8(rawBytes) else rawBytes
                        val text = safeBytes.toString(Charsets.UTF_8)
                        TextPreviewMemoryCache.put(cacheKey, text)
                        Result.success(text to isCut)
                    } finally {
                        conn.disconnect()
                    }
                } catch (ce: kotlinx.coroutines.CancellationException) {
                    throw ce
                } catch (t: Throwable) {
                    Result.failure(t)
                }
                if (httpAttempt.isSuccess) break
            }

            if (httpAttempt.isSuccess) {
                httpAttempt
            } else if (
                activeChannel == "direct" &&
                hostId.isNotBlank() &&
                P2pForegroundService.isEngineActive() &&
                entry.size <= 16L * 1024L * 1024L
            ) {
                val tempFile = File(
                    PreviewCacheManager.previewDir(context.applicationContext).apply { mkdirs() },
                    "txt_${System.currentTimeMillis()}.tmp"
                )
                try {
                    runCatching {
                        val raw = P2pForegroundService.withActiveHandle { h ->
                            P2pNative.nativeFsDownloadPeer(h, hostId, entry.path, tempFile.absolutePath)
                        } ?: error("直连隧道已断开")
                        val tr = P2pJsonParser.parseTransfer(raw)
                        if (!tr.ok || !tempFile.exists()) {
                            error(UserFacingMessages.transferErrorToChinese(tr.error, tr.errorCode))
                        }
                        val len = tempFile.length()
                        val toRead = minOf(len, maxPreviewBytes.toLong()).toInt()
                        val buf = ByteArray(toRead)
                        var off = 0
                        tempFile.inputStream().use { input ->
                            while (off < toRead) {
                                val r = input.read(buf, off, toRead - off)
                                if (r <= 0) break
                                off += r
                            }
                        }
                        val isCut = len > maxPreviewBytes.toLong()
                        val rawBytes = if (off < buf.size) buf.copyOfRange(0, off) else buf
                        val safeBytes = if (isCut) trimIncompleteTrailingUtf8(rawBytes) else rawBytes
                        val text = safeBytes.toString(Charsets.UTF_8)
                        TextPreviewMemoryCache.put(cacheKey, text)
                        text to isCut
                    }
                } finally {
                    PreviewCacheManager.deleteFileQuietly(tempFile)
                }
            } else {
                httpAttempt
            }
        }
        loaded.onSuccess { (text, isCut) ->
            content = text
            truncated = isCut
        }.onFailure { err ->
            loadError = err.message ?: "读取文本失败"
        }
        isLoading = false
    }

    Column(modifier = Modifier.fillMaxWidth()) {
        when {
            isLoading -> {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(24.dp),
                    horizontalArrangement = Arrangement.Center,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(22.dp),
                        strokeWidth = 2.5.dp,
                        color = PreviewCobalt
                    )
                    Spacer(Modifier.width(10.dp))
                    Text("正在读取文本预览…", fontSize = 12.sp, color = PreviewInkSecondary)
                }
            }
            loadError != null -> {
                PreviewErrorBody(message = loadError.orEmpty(), onDownload = onDownload)
            }
            else -> {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(PreviewSlateSoft)
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = if (truncated) {
                            "仅显示前 256 KiB 内容 · 可长按选中复制"
                        } else {
                            "UTF-8 · ${formatPreviewSize(content.toByteArray(Charsets.UTF_8).size.toLong())} · 可长按选中复制"
                        },
                        fontSize = 11.sp,
                        color = PreviewSlate,
                        style = PreviewTnumStyle,
                        modifier = Modifier.weight(1f)
                    )
                    TextButton(
                        onClick = {
                            clipboard.setText(AnnotatedString(content))
                            onNotify("已复制全部文本内容", false)
                        },
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp)
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.ContentCopy,
                            contentDescription = "复制全部",
                            tint = PreviewCobalt,
                            modifier = Modifier.size(14.dp)
                        )
                        Spacer(Modifier.width(4.dp))
                        Text("复制全部", fontSize = 11.sp, color = PreviewCobalt, fontWeight = FontWeight.SemiBold)
                    }
                }
                HorizontalDivider(color = PreviewBorder, thickness = 0.5.dp)
                Surface(
                    color = PreviewCanvas,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 180.dp, max = 460.dp)
                ) {
                    SelectionContainer {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .verticalScroll(rememberScrollState())
                                .horizontalScroll(rememberScrollState())
                                .padding(12.dp)
                        ) {
                            Text(
                                text = content.ifEmpty { "（空文件）" },
                                fontFamily = FontFamily.Monospace,
                                fontSize = 12.sp,
                                lineHeight = 17.sp,
                                color = PreviewInkPrimary
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PreviewDownloadProgressBody(
    label: String,
    bytesDone: Long,
    totalBytes: Long
) {
    val pct = if (totalBytes > 0L) ((bytesDone * 100L) / totalBytes).toInt().coerceIn(0, 100) else null
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        CircularProgressIndicator(
            modifier = Modifier.size(28.dp),
            strokeWidth = 2.5.dp,
            color = PreviewCobalt
        )
        Text(text = label, fontSize = 13.sp, color = PreviewInkPrimary, fontWeight = FontWeight.Medium)
        if (pct != null) {
            LinearProgressIndicator(
                progress = { pct / 100f },
                modifier = Modifier
                    .fillMaxWidth(0.75f)
                    .height(5.dp)
                    .clip(RoundedCornerShape(999.dp)),
                color = PreviewCobalt,
                trackColor = PreviewCobaltSoft
            )
            Text(
                text = "$pct% · ${formatPreviewSize(bytesDone)} / ${formatPreviewSize(totalBytes)}",
                fontSize = 11.sp,
                color = PreviewInkMuted,
                style = PreviewTnumStyle
            )
        } else if (bytesDone > 0L) {
            Text(
                text = formatPreviewSize(bytesDone),
                fontSize = 11.sp,
                color = PreviewInkMuted,
                style = PreviewTnumStyle
            )
        }
    }
}

@Composable
private fun PreviewErrorBody(
    message: String,
    onDownload: () -> Unit
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        Icon(
            Icons.Rounded.WarningAmber,
            contentDescription = null,
            tint = PreviewAmber,
            modifier = Modifier.size(30.dp)
        )
        Text(
            text = message,
            fontSize = 12.sp,
            color = PreviewDanger,
            textAlign = TextAlign.Center
        )
        Button(
            onClick = onDownload,
            colors = ButtonDefaults.buttonColors(containerColor = PreviewCobalt),
            shape = RoundedCornerShape(10.dp)
        ) {
            Text("下载到本地", fontSize = 12.sp)
        }
    }
}
