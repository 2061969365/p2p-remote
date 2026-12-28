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
import java.util.concurrent.ConcurrentHashMap

object TransferStatus {
    const val RUNNING = "传输中"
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
    val speedText: String = ""
) {
    val canCancel: Boolean
        get() = status == TransferStatus.RUNNING
}

/**
 * Process-level transfer registry. Transfers run on an application-wide
 * [SupervisorJob] scope instead of a composable's `rememberCoroutineScope()`,
 * so switching tabs or leaving the Transfer screen never strands a record in
 * "传输中" or silently drops completion/failure updates.
 */
object TransferManager {

    const val MAX_RECORDS = 20

    private val _transfers = MutableStateFlow<List<TransferRecord>>(emptyList())
    val transfers: StateFlow<List<TransferRecord>> = _transfers.asStateFlow()

    private val managerScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val jobs = ConcurrentHashMap<String, Job>()
    private val canceledIds = ConcurrentHashMap.newKeySet<String>()

    fun add(record: TransferRecord) {
        _transfers.update { current ->
            (listOf(record) + current.filterNot { it.id == record.id }).take(MAX_RECORDS)
        }
    }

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
        speedText: String
    ): Boolean {
        if (id in canceledIds && statusText != TransferStatus.CANCELED) return false
        val existing = _transfers.value.firstOrNull { it.id == id } ?: return false
        if (existing.status != TransferStatus.RUNNING && statusText == TransferStatus.RUNNING) return false
        if (existing.status == TransferStatus.COMPLETED && statusText == TransferStatus.FAILED) return false
        if (existing.status != TransferStatus.RUNNING &&
            existing.status != statusText &&
            existing.status != TransferStatus.CANCELED
        ) return false
        if (existing.status == TransferStatus.CANCELED && statusText != TransferStatus.CANCELED) return false
        var found = false
        _transfers.update { current ->
            current.map { item ->
                if (item.id == id) {
                    found = true
                    item.copy(
                        status = statusText,
                        detail = detail,
                        progressPct = progressPct,
                        speedText = speedText
                    )
                } else {
                    item
                }
            }
        }
        return found
    }

    fun isCanceled(id: String): Boolean = id in canceledIds

    fun cancel(id: String): Boolean {
        val existing = _transfers.value.firstOrNull { it.id == id } ?: return false
        if (!existing.canCancel) return false
        canceledIds.add(id)
        jobs.remove(id)?.cancel()
        val marked = update(id, TransferStatus.CANCELED, "已取消", null, "")
        if (!marked) {
            canceledIds.remove(id)
            return false
        }
        return true
    }

    /**
     * Runs a transfer on the process-level scope and ties its [Job] to [id] so
     * [cancel] can stop it. Cancellation is recorded immediately in the
     * transfer list; any blocking native/HTTP work that returns later is
     * ignored by [update].
     */
    fun launch(id: String, block: suspend CoroutineScope.() -> Unit): Job {
        val job = managerScope.launch(start = CoroutineStart.LAZY) {
            try {
                block()
            } catch (ce: CancellationException) {
                if (id in canceledIds) {
                    update(id, TransferStatus.CANCELED, "已取消", null, "")
                }
                throw ce
            } catch (t: Throwable) {
                val current = _transfers.value.firstOrNull { it.id == id }
                if (id !in canceledIds && current?.status == TransferStatus.RUNNING) {
                    val msg = UserFacingMessages.transferErrorToChinese(t.message, null)
                    update(id, TransferStatus.FAILED, msg, null, "")
                }
            } finally {
                jobs.remove(id)
            }
        }
        jobs[id] = job
        if (id in canceledIds) {
            job.cancel()
        } else {
            job.start()
        }
        return job
    }

    /**
     * Test-only reset. Not used by the app UI.
     */
    internal fun resetForTests() {
        jobs.values.forEach { it.cancel() }
        jobs.clear()
        canceledIds.clear()
        _transfers.value = emptyList()
    }
}
