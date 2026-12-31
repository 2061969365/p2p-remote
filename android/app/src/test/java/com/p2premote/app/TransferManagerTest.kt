package com.p2premote.app

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class TransferManagerTest {

    @Before
    fun setUp() {
        TransferManager.resetForTests()
    }

    @After
    fun tearDown() {
        TransferManager.resetForTests()
    }

    private fun record(id: String, status: String = TransferStatus.RUNNING): TransferRecord {
        return TransferRecord(
            id = id,
            hostId = "win-1",
            hostName = "书房 PC",
            fileName = "$id.bin",
            direction = "up",
            status = status,
            detail = "初始",
            progressPct = 0,
            speedText = ""
        )
    }

    @Test
    fun addAndUpdateTransferProgress() {
        TransferManager.add(record("t1"))
        assertEquals(1, TransferManager.transfers.value.size)

        assertTrue(TransferManager.update("t1", TransferStatus.RUNNING, "1 MB / 4 MB", 25, "1.0 MB/s"))
        val item = TransferManager.transfers.value.single()
        assertEquals(25, item.progressPct)
        assertEquals("1.0 MB/s", item.speedText)
        assertTrue(item.canCancel)
        assertFalse(TransferManager.update("unknown", TransferStatus.RUNNING, "", null, ""))
    }

    @Test
    fun cancelMarksRecordAndSuppressesLateCompletion() {
        TransferManager.add(record("t2"))
        assertTrue(TransferManager.cancel("t2"))
        val canceled = TransferManager.transfers.value.single()
        assertEquals(TransferStatus.CANCELED, canceled.status)
        assertFalse(canceled.canCancel)

        assertFalse(TransferManager.update("t2", TransferStatus.COMPLETED, "done", 100, ""))
        assertFalse(TransferManager.update("t2", TransferStatus.RUNNING, "50%", 50, ""))
        assertEquals(TransferStatus.CANCELED, TransferManager.transfers.value.single().status)
        assertFalse(TransferManager.cancel("t2"))
    }

    @Test
    fun finishedTransferCannotBeCanceled() {
        TransferManager.add(record("t3", TransferStatus.COMPLETED))
        assertFalse(TransferManager.cancel("t3"))
        assertFalse(TransferManager.update("t3", TransferStatus.FAILED, "err", null, ""))
        assertEquals(TransferStatus.COMPLETED, TransferManager.transfers.value.single().status)
    }

    @Test
    fun recordsAreNewestFirstAndCappedAtTwenty() {
        for (i in 0 until 25) {
            TransferManager.add(record("t$i"))
        }
        val list = TransferManager.transfers.value
        assertEquals(TransferManager.MAX_RECORDS, list.size)
        assertEquals("t24", list.first().id)
        assertEquals("t5", list.last().id)
    }

    @Test
    fun pauseAndCancelFromPausedWorkCleanly() {
        TransferManager.add(record("p1"))
        TransferManager.reportProgress("p1", 512_000L, 1_024_000L, nowMs = 1_000L)
        TransferManager.reportProgress("p1", 768_000L, 1_024_000L, nowMs = 1_500L)

        val running = TransferManager.transfers.value.single()
        assertTrue(running.canPause)
        assertEquals(512_000L, running.speedBytesPerSec)

        assertTrue(TransferManager.pause("p1"))
        val paused = TransferManager.transfers.value.single()
        assertEquals(TransferStatus.PAUSED, paused.status)
        assertTrue(paused.canResume)
        assertTrue(paused.canCancel)
        assertEquals(0L, paused.speedBytesPerSec)
        assertEquals(768_000L, paused.bytesDone)

        assertTrue(TransferManager.cancel("p1"))
        val canceled = TransferManager.transfers.value.single()
        assertEquals(TransferStatus.CANCELED, canceled.status)
        assertFalse(canceled.canPause)
        assertFalse(canceled.canResume)
        assertFalse(canceled.canCancel)
    }

    @Test
    fun clearCompletedKeepsRunningAndPausedRecords() {
        TransferManager.add(record("r1", TransferStatus.RUNNING))
        TransferManager.add(record("p1", TransferStatus.PAUSED))
        TransferManager.add(record("c1", TransferStatus.COMPLETED))
        TransferManager.add(record("f1", TransferStatus.FAILED))
        TransferManager.add(record("x1", TransferStatus.CANCELED))

        TransferManager.clearCompleted()
        val remaining = TransferManager.transfers.value.map { it.id }.toSet()
        assertEquals(setOf("r1", "p1"), remaining)
    }

    @Test
    fun reportProgressSuppressesUpdateWhenPausedOrCanceled() {
        TransferManager.add(record("m1"))
        assertTrue(TransferManager.pause("m1"))
        assertFalse(TransferManager.reportProgress("m1", 100L, 1000L, nowMs = 2_000L))
        assertEquals(TransferStatus.PAUSED, TransferManager.transfers.value.single().status)
    }

    @Test
    fun wave33EvictingOldTransfersPrunesCanceledAndPausedFlags() {
        TransferManager.add(record("old-canceled"))
        assertTrue(TransferManager.cancel("old-canceled"))
        TransferManager.add(record("old-paused"))
        assertTrue(TransferManager.pause("old-paused"))
        // Push 25 newer records to evict both old records (MAX_RECORDS = 20)
        for (i in 1..25) {
            TransferManager.add(record("rec-$i", TransferStatus.COMPLETED))
        }
        // Re-adding the same IDs after eviction should NOT be stuck in canceled or paused state
        TransferManager.add(record("old-canceled", TransferStatus.RUNNING))
        assertTrue(
            "Evicted transfer ID must have its canceled flag pruned",
            TransferManager.reportProgress("old-canceled", 128L, 1024L, nowMs = 3_000L)
        )
        TransferManager.add(record("old-paused", TransferStatus.RUNNING))
        assertTrue(
            "Evicted transfer ID must have its paused flag pruned",
            TransferManager.reportProgress("old-paused", 128L, 1024L, nowMs = 3_000L)
        )
    }
}
