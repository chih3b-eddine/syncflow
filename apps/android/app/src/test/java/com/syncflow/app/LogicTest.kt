package com.syncflow.app

import com.syncflow.engine.ConflictCopy
import com.syncflow.engine.FailedFile
import com.syncflow.engine.FolderSyncReport
import com.syncflow.engine.PeerSyncException
import com.syncflow.engine.PendingDeletion
import com.syncflow.engine.Side
import com.syncflow.engine.SyncMode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** What the app says; the rest is tested in the engine. */
class LogicTest {
    @Test
    fun conflictsSayWhichVersionIsWhich() {
        val copy = ConflictCopy("docs/a.txt", Side.OTHER_DEVICE, "docs/a.syncflow-conflict-1.txt")
        assertEquals(
            "a.txt changed on this phone and on Mac. It is now the version from Mac; the one from " +
                "this phone is kept too; choose one under Rules.",
            conflictMessage(listOf(copy), "this phone", "Mac"),
        )
        assertTrue(conflictMessage(listOf(copy, copy), "this phone", "Mac").startsWith("2 files"))
    }

    @Test
    fun aFinishedSyncSaysWhatItDid() {
        val nothing = FolderSyncReport(
            emptyList(), emptyList(), emptyList(), emptyList(), emptyList(), emptyList(), emptyList(), emptyList(),
            0uL, false, SyncMode.TWO_WAY, Side.THIS_DEVICE,
        )
        assertEquals("Both already had the same files.", syncSummary(nothing, "this phone", "SSD"))
        assertEquals(
            "2 files copied to SSD.\n1 file copied to this phone.",
            syncSummary(nothing.copy(sent = listOf("a", "b"), received = listOf("c")), "this phone", "SSD"),
        )
    }

    @Test
    fun deletionsSayOnWhichDevice() {
        val here = PendingDeletion("a.txt", 1uL, Side.THIS_DEVICE)
        val there = PendingDeletion("b.txt", 1uL, Side.OTHER_DEVICE)
        assertEquals(
            "1 file was deleted on this phone. Delete it on Mac too?",
            deletionQuestion(listOf(here), "this phone", "Mac"),
        )
        assertTrue(
            deletionQuestion(listOf(there, there), "this phone", "Mac")
                .startsWith("2 files were deleted on Mac. Delete them on this phone too?"),
        )
        assertTrue(deletionQuestion(listOf(here, there), "this phone", "Mac").startsWith("Some files"))
        assertEquals(
            "2 files on this phone are not on Mac. Delete them on this phone?",
            deletionQuestion(listOf(there, there), "this phone", "Mac", SyncMode.MIRROR),
        )
        val full = FailedFile("a.txt", "not enough free space", Side.OTHER_DEVICE)
        assertEquals("Not updated on SSD: not enough free space", failureText(full, "this phone", "SSD"))
        assertEquals("Phone, Mac and SSD", names(listOf("Phone", "Mac", "SSD")))
    }

    @Test
    fun foldersAndModesAreNamedForPeople() {
        assertEquals("DCIM/Camera", shownPath("/storage/emulated/0/DCIM/Camera"))
        assertEquals("~/Pictures/2026", shownPath("/Users/me/Pictures/2026"))
        assertEquals("Photos", shownPath("Photos"))
        assertTrue(
            modeHelp(SyncMode.MIRROR, Side.THIS_DEVICE, "this phone", "Mac")
                .startsWith("The folder on Mac becomes an exact copy of the one on this phone."),
        )
    }

    @Test
    fun errorsReadAsSentences() {
        val lost = PeerSyncException.Unreachable("the connection was lost")
        assertEquals("The connection was lost", explain(lost))
        val old = PeerSyncException.Pairing("the other device needs an update")
        assertEquals("Mac needs an update", explain(old, "Mac"))
        assertEquals("Something went wrong.", explain(IllegalStateException()))
    }
}
