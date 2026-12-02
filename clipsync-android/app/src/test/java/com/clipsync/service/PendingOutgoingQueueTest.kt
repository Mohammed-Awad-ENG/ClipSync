package com.clipsync.service

import com.clipsync.protocol.ClipFormat
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class PendingOutgoingQueueTest {
    @get:Rule
    val tmp = TemporaryFolder()

    @Test
    fun persistsAcrossInstancesAndDropsOldestWhenFull() {
        val file = File(tmp.root, "pending_outgoing.json")
        val q1 = PendingOutgoingQueue(file, maxItems = 5)
        for (i in 1..5) {
            assertFalse(q1.enqueue(ClipFormat.TEXT, "text/plain", "clip-$i".toByteArray()))
        }
        assertTrue(q1.enqueue(ClipFormat.TEXT, "text/plain", "clip-6".toByteArray()))
        assertEquals(5, q1.size())

        val q2 = PendingOutgoingQueue(file, maxItems = 5)
        val drained = q2.drainAll()
        assertEquals(5, drained.size)
        assertArrayEquals("clip-2".toByteArray(), drained[0].rawBytes)
        assertArrayEquals("clip-6".toByteArray(), drained[4].rawBytes)

        val q3 = PendingOutgoingQueue(file, maxItems = 5)
        assertEquals(0, q3.size())
    }
}
