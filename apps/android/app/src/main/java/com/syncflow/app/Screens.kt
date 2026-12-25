package com.syncflow.app

import androidx.compose.material3.*
import androidx.compose.runtime.*
import java.io.File

@Composable
fun HomeScreen(model: AppViewModel, access: Access) {
    var picking by remember { mutableStateOf<Side?>(null) }
    picking?.let { side ->
        FolderPicker(
            start = if (side == Side.SSD) model.ssd else model.folder,
            onPick = {
                if (side == Side.SSD) model.chooseSsd(it) else model.chooseFolder(it)
                picking = null
            },
            onDismiss = { picking = null },
        )
    }
    Section("Phone folder") {
        Text(model.folder)
        Button(onClick = { access { picking = Side.PHONE } }) { Text("Choose") }
    }
    Section("SSD folder") {
        Text(model.ssd.ifBlank { "Not chosen" })
        Button(onClick = { access { picking = Side.SSD } }) { Text("Choose") }
        val library = model.library
        if (library != null) {
            Text("SyncFlow library: $library")
        } else if (model.ssd.isNotBlank()) {
            OutlinedButton(onClick = { access { model.createLibrary() } }) {
                Text("Create a SyncFlow library here")
            }
        }
    }
    Section("Drives") {
        if (model.drives.isEmpty()) Text("No removable drive found.")
        model.drives.forEach { drive ->
            val file = File(drive.path)
            val free = file.usableSpace / 1_000_000_000
            val total = file.totalSpace / 1_000_000_000
            Text("${drive.name}: $free GB free of $total GB")
            drive.library?.let { Text("SyncFlow library: $it") }
            TextButton(onClick = { access { model.chooseSsd(drive.path) } }) {
                Text("Use this drive")
            }
        }
        TextButton(onClick = model::refreshDrives) { Text("Refresh") }
    }
    Section("Last activity") {
        Text(model.history.firstOrNull() ?: "Nothing synced yet.")
    }
}

@Composable
fun ActivityScreen(model: AppViewModel, access: Access) {
    Section("SSD conflicts") {
        Button(enabled = !model.busy, onClick = { access { model.loadConflicts() } }) {
            Text("Check")
        }
        model.conflicts.forEach { conflict ->
            HorizontalDivider()
            Text(conflict.originalPath)
            Text(conflict.conflictCopy, style = MaterialTheme.typography.bodySmall)
            TextButton(onClick = { model.resolve(conflict, "keep-both") }) { Text("Keep both") }
            TextButton(onClick = { model.resolve(conflict, "keep-source") }) {
                Text("Keep phone version")
            }
            TextButton(onClick = { model.resolve(conflict, "keep-destination") }) {
                Text("Keep SSD version")
            }
        }
    }
    Section("History") {
        if (model.history.isEmpty()) Text("Nothing synced yet.")
        model.history.forEach { Text(it) }
    }
}
