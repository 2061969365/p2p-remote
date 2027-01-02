package com.p2premote.app

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import java.io.IOException
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

class TransferInterruptedException(message: String = "传输已暂停或取消") : IOException(message)

object TransferStatus {
    const val QUEUED = "等待中"
    const val RUNNING = "传输中"
    const val PAUSED = "已暂停"
    const val COMPLETED = "已完成"
    const val FAILED = "失败"
    const val CANCELED = "已取消"
}

data class TransferRecord(
    val id: String,
    val hostId: String,
    val hostName: String,
    val fileName: String,
    val direction: String,
    val status: String = TransferStatus.RUNNING,
    val detail: String = "",
    val progressPct: Int? = null,
    val speedText: String = "",
    val bytesDone: Long = 0L,
    val totalBytes: Long = 0L,
    val speedBytesPerSec: Long = 0L,
    val errorMessage: String = "",
    val startedAtMs: Long = System.currentTimeMillis(),
    val finishedAtMs: Long? = null,
    val savedUriString: String? = null,
    val savedMimeType: String? = null
) {
    val canCancel: Boolean
        get() = status == TransferStatus.RUNNING ||
            status == TransferStatus.PAUSED ||
            status == TransferStatus.QUEUED

    val canPause: Boolean
        get() = status == TransferStatus.RUNNING

    val canResume: Boolean
        get() = status == TransferStatus.PAUSED

    val canRetry: Boolean
        get() = status == TransferStatus.FAILED || status == TransferStatus.CANCELED
}

/**
 * Process-level transfer registry with pause / resume / retry / clearCompleted
 * and a ~500 ms moving-window transfer speed calculator.
 *
 * Transfers run on an application-wide [SupervisorJob] scope instead of a
 * composable's `rememberCoroutineScope()`, so switching tabs or leaving the
 * Transfer screen never strands a record or drops updates.
 */
object TransferManager {

    const val MAX_RECORDS = 20
    private const val SPEED_WINDOW_MS = 500L

    private val _transfers = MutableStateFlow<List<TransferRecord>>(emptyList())
    val transfers: StateFlow<List<TransferRecord>> = _transfers.asStateFlow()

    private val managerScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val jobs = ConcurrentHashMap<String, Job>()
    private val runners = ConcurrentHashMap<String, suspend CoroutineScope.() -> Unit>()
    private val canceledIds = ConcurrentHashMap.newKeySet<String>()
    private val pausedIds = ConcurrentHashMap.newKeySet<String>()
    private val speedWindows = ConcurrentHashMap<String, SpeedWindow>()

    private class SpeedWindow {
        private val samples = ArrayDeque<Pair<Long, Long>>() // (timestampMs, bytesDone)

        @Synchronized
        fun record(nowMs: Long, bytesDone: Long): Long {
            val safeBytes = bytesDone.coerceAtLeast(0L)
            if (samples.isNotEmpty() && safeBytes < samples.last().second) {
                samples.clear()
            }
            samples.addLast(nowMs to safeBytes)
            val cutoff = nowMs - SPEED_WINDOW_MS
            while (samples.size > 2 && samples.first().first < cutoff) {
                samples.removeFirst()
            }
            if (samples.size < 2) return 0L
            val first = samples.first()
            val last = samples.last()
            val elapsedMs = (last.first - first.first).coerceAtLeast(1L)
            val deltaBytes = (last.second - first.second).coerceAtLeast(0L)
            return ((deltaBytes * 1000L) / elapsedMs).coerceAtLeast(0L)
        }

        @Synchronized
        fun reset() {
            samples.clear()
        }
    }

    fun add(record: TransferRecord) {
        _transfers.update { current ->
            val next = (listOf(record) + current.filterNot { it.id == record.id }).take(MAX_RECORDS)
            val keptIds = next.map { it.id }.toSet()
            runners.keys.retainAll(keptIds)
            speedWindows.keys.retainAll(keptIds)
            canceledIds.retainAll(keptIds)
            pausedIds.retainAll(keptIds)
            next
        }
    }

    /**
     * Backwards-compatible 5-arg update overload.
     */
    fun update(
        id: String,
        statusText: String,
        detail: String,
        progressPct: Int?,
        speedText: String
    ): Boolean = update(
        id = id,
        statusText = statusText,
        detail = detail,
        progressPct = progressPct,
        speedText = speedText,
        bytesDone = null,
        totalBytes = null,
        speedBytesPerSec = null,
        errorMessage = null
    )

    /**
     * Updates a record in place. Returns `false` when the record was canceled
     * by the user (late progress/completion must never overwrite cancellation)
     * or when the id no longer exists.
     */
    fun update(
        id: String,
        statusText: String,
        detail: String,
        progressPct: Int?,
        speedText: String,
        bytesDone: Long?,
        totalBytes: Long?,
        speedBytesPerSec: Long?,
        errorMessage: String? = null,
        savedUriString: String? = null,
        savedMimeType: String? = null
    ): Boolean {
        if (id in canceledIds && statusText != TransferStatus.CANCELED) return false
        if (id in pausedIds && statusText == TransferStatus.RUNNING) return false
        val existing = _transfers.value.firstOrNull { it.id == id } ?: return false
        val activeLike = existing.status == TransferStatus.RUNNING || existing.status == TransferStatus.QUEUED
        if (!activeLike && statusText == TransferStatus.RUNNING) return false
        if (existing.status == TransferStatus.COMPLETED && statusText == TransferStatus.FAILED) return false
        if (existing.status == TransferStatus.PAUSED && statusText == TransferStatus.COMPLETED) return false
        if (existing.status == TransferStatus.PAUSED && statusText == TransferStatus.FAILED) return false
        if (existing.status == TransferStatus.CANCELED && statusText != TransferStatus.CANCELED) return false
        if (!activeLike &&
            existing.status != statusText &&
            existing.status != TransferStatus.PAUSED &&
            existing.status != TransferStatus.CANCELED
        ) return false

        var found = false
        val nowMs = System.currentTimeMillis()
        _transfers.update { current ->
            current.map { item ->
                if (item.id == id) {
                    found = true
                    val nextBytesDone = bytesDone ?: item.bytesDone
                    val nextTotalBytes = totalBytes ?: item.totalBytes
                    val isCompleting = statusText == TransferStatus.COMPLETED
                    val finishedAt = if (isCompleting) (item.finishedAtMs ?: nowMs) else item.finishedAtMs
                    val computedDetail = if (isCompleting) {
                        val elapsedMs = ((finishedAt ?: nowMs) - item.startedAtMs).coerceAtLeast(1L)
                        val transferredBytes = nextBytesDone.takeIf { it > 0L } ?: nextTotalBytes
                        val avgBps = if (transferredBytes > 0L) (transferredBytes * 1000L) / elapsedMs else 0L
                        val summary = buildString {
                            append("耗时 ${formatElapsedShort(elapsedMs)}")
                            if (avgBps > 0L) {
                                append(" · 均速 ${formatSpeedCompact(avgBps)}")
                            }
                        }
                        if (detail.isNotBlank() && !detail.contains("耗时")) {
                            "$summary · $detail"
                        } else if (detail.isNotBlank()) {
                            detail
                        } else {
                            "已完成 · $summary"
                        }
                    } else {
                        detail
                    }
                    item.copy(
                        status = statusText,
                        detail = computedDetail,
                        progressPct = progressPct,
                        speedText = speedText,
                        bytesDone = nextBytesDone,
                        totalBytes = nextTotalBytes,
                        speedBytesPerSec = speedBytesPerSec ?: if (statusText == TransferStatus.RUNNING) item.speedBytesPerSec else 0L,
                        errorMessage = errorMessage ?: if (statusText == TransferStatus.FAILED) detail else "",
                        finishedAtMs = finishedAt,
                        savedUriString = savedUriString ?: item.savedUriString,
                        savedMimeType = savedMimeType ?: item.savedMimeType
                    )
                } else {
                    item
                }
            }
        }
        if (statusText == TransferStatus.COMPLETED) {
            runners.remove(id)
            speedWindows.remove(id)
        }
        return found
    }

    /**
     * Records live byte progress and computes a ~500 ms moving-window speed.
     */
    fun reportProgress(
        id: String,
        bytesDone: Long,
        totalBytes: Long,
        detailOverride: String? = null,
        nowMs: Long = System.currentTimeMillis()
    ): Boolean {
        if (isStopped(id)) return false
        val bps = speedWindows.getOrPut(id) { SpeedWindow() }.record(nowMs, bytesDone)
        val pct = if (totalBytes > 0L) ((bytesDone * 100L) / totalBytes).toInt().coerceIn(0, 100) else null
        val detail = detailOverride ?: if (totalBytes > 0L) {
            "${formatBytesCompact(bytesDone)} / ${formatBytesCompact(totalBytes)}"
        } else {
            formatBytesCompact(bytesDone)
        }
        val speedText = formatSpeedCompact(bps)
        return update(
            id = id,
            statusText = TransferStatus.RUNNING,
            detail = detail,
            progressPct = pct,
            speedText = speedText,
            bytesDone = bytesDone,
            totalBytes = totalBytes,
            speedBytesPerSec = bps
        )
    }

    fun isCanceled(id: String): Boolean = id in canceledIds

    fun isPaused(id: String): Boolean = id in pausedIds

    fun isStopped(id: String): Boolean = id in canceledIds || id in pausedIds

    fun pause(id: String): Boolean {
        val existing = _transfers.value.firstOrNull { it.id == id } ?: return false
        if (!existing.canPause) return false
        pausedIds.add(id)
        jobs.remove(id)?.cancel()
        speedWindows[id]?.reset()
        _transfers.update { current ->
            current.map { item ->
                if (item.id == id) {
                    item.copy(
                        status = TransferStatus.PAUSED,
                        detail = if (item.bytesDone > 0L && item.totalBytes > 0L) {
                            "已暂停 · ${formatBytesCompact(item.bytesDone)} / ${formatBytesCompact(item.totalBytes)}"
                        } else if (item.bytesDone > 0L) {
                            "已暂停 · ${formatBytesCompact(item.bytesDone)}"
                        } else {
                            "已暂停"
                        },
                        speedText = "",
                        speedBytesPerSec = 0L
                    )
                } else {
                    item
                }
            }
        }
        return true
    }

    fun resume(id: String): Boolean {
        val existing = _transfers.value.firstOrNull { it.id == id } ?: return false
        if (!existing.canResume) return false
        val runner = runners[id] ?: return false
        pausedIds.remove(id)
        canceledIds.remove(id)
        speedWindows[id]?.reset()
        _transfers.update { current ->
            current.map { item ->
                if (item.id == id) {
                    item.copy(
                        status = TransferStatus.RUNNING,
                        detail = "正在恢复传输…",
                        speedText = "",
                        speedBytesPerSec = 0L,
                        errorMessage = "",
                        finishedAtMs = null
                    )
                } else {
                    item
                }
            }
        }
        launchInternal(id, runner)
        return true
    }

    fun retry(id: String): Boolean {
        val existing = _transfers.value.firstOrNull { it.id == id } ?: return false
        if (!existing.canRetry) return false
        val runner = runners[id] ?: return false
        pausedIds.remove(id)
        canceledIds.remove(id)
        speedWindows[id]?.reset()
        _transfers.update { current ->
            current.map { item ->
                if (item.id == id) {
                    item.copy(
                        status = TransferStatus.RUNNING,
                        detail = "正在重试…",
                        speedText = "",
                        speedBytesPerSec = 0L,
                        errorMessage = "",
                        startedAtMs = System.currentTimeMillis(),
                        finishedAtMs = null
                    )
                } else {
                    item
                }
            }
        }
        launchInternal(id, runner)
        return true
    }

    fun cancel(id: String): Boolean {
        val existing = _transfers.value.firstOrNull { it.id == id } ?: return false
        if (!existing.canCancel) return false
        pausedIds.remove(id)
        canceledIds.add(id)
        jobs.remove(id)?.cancel()
        speedWindows.remove(id)
        val marked = update(
            id = id,
            statusText = TransferStatus.CANCELED,
            detail = "已取消",
            progressPct = null,
            speedText = "",
            bytesDone = existing.bytesDone,
            totalBytes = existing.totalBytes,
            speedBytesPerSec = 0L
        )
        if (!marked) {
            canceledIds.remove(id)
            return false
        }
        return true
    }

    fun clearCompleted() {
        val removedIds = _transfers.value
            .filter {
                it.status == TransferStatus.COMPLETED ||
                    it.status == TransferStatus.FAILED ||
                    it.status == TransferStatus.CANCELED
            }
            .map { it.id }
            .toSet()
        if (removedIds.isEmpty()) return
        removedIds.forEach { id ->
            runners.remove(id)
            speedWindows.remove(id)
            canceledIds.remove(id)
            pausedIds.remove(id)
        }
        _transfers.update { current -> current.filterNot { it.id in removedIds } }
    }

    fun hasRunner(id: String): Boolean = runners.containsKey(id)

    /**
     * Runs a transfer on the process-level scope, registers [block] so
     * [resume] / [retry] can restart it cleanly across tabs, and ties its
     * [Job] to [id] so [pause] / [cancel] can stop it.
     */
    fun launch(id: String, block: suspend CoroutineScope.() -> Unit): Job {
        runners[id] = block
        return launchInternal(id, block)
    }

    private fun launchInternal(id: String, block: suspend CoroutineScope.() -> Unit): Job {
        jobs.remove(id)?.cancel()
        val job = managerScope.launch(start = CoroutineStart.LAZY) {
            try {
                block()
            } catch (ce: CancellationException) {
                if (id in canceledIds) {
                    update(id, TransferStatus.CANCELED, "已取消", null, "")
                }
                throw ce
            } catch (_: TransferInterruptedException) {
                if (id in canceledIds) {
                    update(id, TransferStatus.CANCELED, "已取消", null, "")
                }
            } catch (t: Throwable) {
                val current = _transfers.value.firstOrNull { it.id == id }
                if (id !in canceledIds && id !in pausedIds && current?.status == TransferStatus.RUNNING) {
                    val msg = UserFacingMessages.transferErrorToChinese(t.message, null)
                    update(
                        id = id,
                        statusText = TransferStatus.FAILED,
                        detail = msg,
                        progressPct = current.progressPct,
                        speedText = "",
                        bytesDone = current.bytesDone,
                        totalBytes = current.totalBytes,
                        speedBytesPerSec = 0L,
                        errorMessage = msg
                    )
                }
            } finally {
                jobs.remove(id)
            }
        }
        jobs[id] = job
        if (id in canceledIds || id in pausedIds) {
            job.cancel()
        } else {
            job.start()
        }
        return job
    }

    internal fun formatBytesCompact(bytes: Long): String = when {
        bytes < 1024L -> "$bytes B"
        bytes < 1024L * 1024L -> String.format(Locale.US, "%.1f KB", bytes / 1024.0)
        bytes < 1024L * 1024L * 1024L -> String.format(Locale.US, "%.1f MB", bytes / (1024.0 * 1024.0))
        else -> String.format(Locale.US, "%.2f GB", bytes / (1024.0 * 1024.0 * 1024.0))
    }

    internal fun formatSpeedCompact(bytesPerSec: Long): String {
        if (bytesPerSec <= 0L) return ""
        return when {
            bytesPerSec < 1024L -> "$bytesPerSec B/s"
            bytesPerSec < 1024L * 1024L -> String.format(Locale.US, "%.1f KB/s", bytesPerSec / 1024.0)
            else -> String.format(Locale.US, "%.2f MB/s", bytesPerSec / (1024.0 * 1024.0))
        }
    }

    internal fun formatDurationShort(ms: Long): String {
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

    internal fun formatElapsedShort(ms: Long): String {
        val safeMs = ms.coerceAtLeast(0L)
        return when {
            safeMs < 60_000L -> String.format(Locale.US, "%.1fs", safeMs / 1000.0)
            else -> formatDurationShort(safeMs)
        }
    }

    internal fun computeEtaMs(bytesDone: Long, totalBytes: Long, speedBytesPerSec: Long): Long? {
        if (totalBytes <= 0L || speedBytesPerSec <= 0L || bytesDone >= totalBytes) return null
        val remaining = (totalBytes - bytesDone).coerceAtLeast(0L)
        return (remaining * 1000L) / speedBytesPerSec
    }

    /**
     * Test-only reset. Not used by the app UI.
     */
    internal fun resetForTests() {
        jobs.values.forEach { it.cancel() }
        jobs.clear()
        runners.clear()
        canceledIds.clear()
        pausedIds.clear()
        speedWindows.clear()
        _transfers.value = emptyList()
    }
}
