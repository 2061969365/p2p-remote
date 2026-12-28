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
}
