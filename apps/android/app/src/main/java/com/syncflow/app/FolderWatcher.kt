package com.syncflow.app

import android.os.FileObserver
import java.io.File

/**
 * Tells when something below a sync folder changes, for as long as the app runs. [changed] gets
 * the sync folder, and whether folders came or went below it; it is called on another thread.
 */
class FolderWatcher(private val changed: (folder: String, folders: Boolean) -> Unit) {
    private val observers = mutableMapOf<String, FileObserver>()

    /** Watch exactly these sync folders. Walks through them, so not for the main thread. */
    @Synchronized
    fun watch(folders: Set<String>) {
        (observers.keys - folders).forEach { observers.remove(it)?.stopWatching() }
        (folders - observers.keys).forEach(::start)
    }

    /** Folders came or went below this one: each is watched by itself. */
    @Synchronized
    fun rewatch(folder: String) {
        observers.remove(folder)?.stopWatching() ?: return
        start(folder)
    }

    fun stop() = watch(emptySet())

    private fun start(top: String) {
        // Very many folders are not all watched; the check now and then finds the rest.
        val folders = File(top).walkTopDown().onEnter { it.name != ".syncflow" }
            .filter { it.isDirectory }.take(MAX_FOLDERS).toList()
        if (folders.isEmpty()) return
        val observer = object : FileObserver(folders, EVENTS) {
            override fun onEvent(event: Int, path: String?) {
                // SyncFlow's own records are not news.
                if (path == null || path.startsWith(".syncflow")) return
                changed(top, event and IS_FOLDER != 0)
            }
        }
        observer.startWatching()
        observers[top] = observer
    }

    private companion object {
        const val EVENTS = FileObserver.CLOSE_WRITE or FileObserver.CREATE or FileObserver.DELETE or
            FileObserver.MOVED_FROM or FileObserver.MOVED_TO
        const val IS_FOLDER = 0x40000000
        const val MAX_FOLDERS = 2000
    }
}
