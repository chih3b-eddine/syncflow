package com.syncflow.app

import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File

/** Browses real paths (the engine needs them) within [root]; can create folders. */
@Composable
fun FolderPicker(start: String, root: String, onPick: (String) -> Unit) {
    val palette = LocalPalette.current
    var current by remember {
        mutableStateOf(File(start).takeIf { it.isDirectory } ?: File(root))
    }
    var newName by remember { mutableStateOf("") }
    var failed by remember { mutableStateOf(false) }
    val folders = remember(current) {
        current.listFiles()
            ?.filter { it.isDirectory && !it.name.startsWith(".") }
            ?.sortedBy { it.name.lowercase() }
            .orEmpty()
    }
    val atRoot = current.path == root
    Note("Everything inside the folder you choose is synced, subfolders included.")
    // The phone's storage is a folder called "0".
    val top = File(root).name.takeIf { it != "0" } ?: "Internal storage"
    Note(if (atRoot) top else shownPath(current.path), color = palette.text)
    if (!atRoot) {
        ItemRow(onClick = { current.parentFile?.let { current = it } }, linger = true) { Label("‹ Back") }
    }
    folders.forEach { folder ->
        // Keyed, so a new row never inherits the glow of the one it replaced.
        key(folder.path) {
            ItemRow(onClick = { current = folder }, linger = true) {
                Symbol(Glyphs.folder, size = 18.dp)
                Label(folder.name, Modifier.weight(1f))
            }
        }
    }
    Field(newName, "New folder name") {
        newName = it
        failed = false
    }
    if (newName.isNotBlank()) {
        PillButton("Create “${newName.trim()}”", Modifier.fillMaxWidth(), primary = false) {
            val folder = File(current, newName.trim())
            if (folder.parentFile == current && (folder.mkdir() || folder.isDirectory)) {
                current = folder
                newName = ""
            } else {
                failed = true
            }
        }
    }
    if (failed) Note("That folder could not be created.", color = palette.bad)
    // The whole phone or drive is never a sync folder.
    PillButton(
        if (atRoot) "Open or create a folder to use" else "Use “${current.name}”",
        Modifier.fillMaxWidth(),
        enabled = !atRoot,
    ) { onPick(current.path) }
}
