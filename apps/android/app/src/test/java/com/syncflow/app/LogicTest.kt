package com.syncflow.app

import com.syncflow.engine.ConflictCopy
import com.syncflow.engine.FolderSyncReport
import com.syncflow.engine.PeerSyncException
import com.syncflow.engine.Side
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** What the app says; the rest is tested in the engine. */
class LogicTest {
    @Test
    fun conflictsSayWhichVersionIsWhich() {
        val copy = ConflictCopy("docs/a.txt", Side.OTHER_DEVICE, "docs/a.syncflow-conflict-1.txt")
        assertEquals(
            "a.txt changed on both sides. It is now the version from Mac; the one from " +
                "this phone is kept too; choose one under Devices.",
            conflictMessage(listOf(copy), "this phone", "Mac"),
        )
        assertTrue(conflictMessage(listOf(copy, copy), "this phone", "Mac").startsWith("2 files"))
    }

    @Test
    fun aFinishedSyncSaysWhatItDid() {
        val nothing = FolderSyncReport(
            emptyList(), emptyList(), emptyList(), emptyList(), emptyList(), emptyList(), emptyList(), emptyList(),
            0uL, false,
        )
        assertEquals("Nothing had changed.", syncSummary(nothing, "this phone", "SSD"))
        assertEquals(
            "2 files copied to SSD.\n1 file copied to this phone.",
            syncSummary(nothing.copy(sent = listOf("a", "b"), received = listOf("c")), "this phone", "SSD"),
        )
    }

    @Test
    fun errorsReadAsSentences() {
        val lost = PeerSyncException.Unreachable("the connection was lost")
        assertEquals("The connection was lost", explain(lost))
        assertEquals("Something went wrong.", explain(IllegalStateException()))
    }
}
