package com.syncflow.app

import com.syncflow.engine.ConflictCopy
import com.syncflow.engine.OverviewFile
import com.syncflow.engine.PeerSyncException
import com.syncflow.engine.Side
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The screens' logic; the same cases as the Mac app's tests. */
class LogicTest {
    private fun file(
        path: String, hash: String, size: Int = 1, mtime: Double = 0.0, syncedTo: List<String> = emptyList(),
    ) = OverviewFile(path, size.toULong(), mtime, hash, syncedTo)

    @Test
    fun newerVersions() {
        assertTrue(isNewer("v1.2.0", "1.1.9"))
        assertTrue(isNewer("1.10.0", "1.9.0"))
        assertFalse(isNewer("1.0.0", "1.0.0"))
        assertFalse(isNewer("0.9.0", "1.0.0"))
    }

    @Test
    fun prereleasesComeBeforeTheirRelease() {
        assertTrue(isNewer("1.0.0", "1.0.0-rc.1"))
        assertFalse(isNewer("1.0.0-rc.1", "1.0.0"))
        assertTrue(isNewer("1.0.0-rc.10", "1.0.0-rc.9"))
        assertTrue(isNewer("1.0.0-rc.1", "1.0.0-beta.4"))
        assertFalse(isNewer("1.0.0-rc.1", "1.0.0-rc.1"))
    }

    @Test
    fun listingGroupsFoldersFirst() {
        val files = listOf(file("b.txt", "1"), file("docs/a.txt", "2"), file("docs/sub/c.txt", "3"))
        assertEquals(listOf("docs", "b.txt"), entries(files, FileView()).map { it.name })
        assertEquals(listOf("sub", "a.txt"), entries(files, FileView(directory = "docs")).map { it.name })
        assertEquals(listOf("docs/sub/c.txt"), entries(files, FileView(query = "C.T")).map { it.path })
    }

    @Test
    fun listingFiltersAndSorts() {
        val files = listOf(
            file("a.txt", "1", mtime = 1.0), file("b.mp3", "2", mtime = 2.0),
            file("c.txt", "3", mtime = 3.0, syncedTo = listOf("ssd")),
        )
        assertEquals(listOf("c.txt"), entries(files, FileView(device = DeviceFilter.On("ssd"))).map { it.name })
        assertEquals(
            listOf("a.txt", "b.mp3"),
            entries(files, FileView(device = DeviceFilter.NotOn("ssd"))).map { it.name },
        )
        assertEquals(listOf("c.txt", "b.mp3", "a.txt"), entries(files, FileView(sort = SortBy.DATE)).map { it.name })
        assertEquals(listOf("txt", "mp3"), extensions(files))
    }

    @Test
    fun keepRulesAlwaysKeepOneCopy() {
        val groups = duplicateGroups(
            listOf(file("a.txt", "same", mtime = 1.0), file("copies/a.txt", "same", mtime = 2.0)),
        )
        assertEquals(setOf("copies/a.txt"), removals(groups, KeepRule.Shortest))
        assertEquals(setOf("a.txt"), removals(groups, KeepRule.Newest))
        assertEquals(setOf("copies/a.txt"), removals(groups, KeepRule.Outside("copies")))
        assertEquals(emptySet<String>(), removals(groups, KeepRule.Everything))
    }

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
    fun errorsReadAsSentences() {
        val lost = PeerSyncException.Unreachable("the connection was lost")
        assertEquals("The connection was lost", explain(lost))
        assertEquals("Something went wrong.", explain(IllegalStateException()))
    }
}
