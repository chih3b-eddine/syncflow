package com.syncflow.app

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import com.syncflow.engine.SyncMode

@Composable
private fun ModePicker(model: AppViewModel) {
    listOf(
        SyncMode.BACKUP to "Backup: copy new and changed files",
        SyncMode.TWO_WAY to "Two-way: update both sides",
        SyncMode.MIRROR to "Mirror: also remove extra files at the destination",
    ).forEach { (mode, label) ->
        FilterChip(
            selected = model.mode == mode,
            onClick = { model.mode = mode },
            label = { Text(label) },
        )
    }
}

@Composable
private fun Confirm(title: String, text: String, onConfirm: () -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Text(text) },
        confirmButton = { TextButton(onClick = onConfirm) { Text("Sync") } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
fun SyncScreen(model: AppViewModel, access: Access) {
    var confirmNetwork by remember { mutableStateOf(false) }
    var pairName by remember { mutableStateOf("") }
    model.preview?.let { preview ->
        Confirm(
            title = preview.job.label,
            text = preview.text,
            onConfirm = model::confirmPreview,
            onDismiss = { model.preview = null },
        )
    }
    if (confirmNetwork) {
        Confirm(
            title = "Change files on the computer?",
            text = "Two-way and mirror can replace or remove files there.",
            onConfirm = { confirmNetwork = false; model.peerSync() },
            onDismiss = { confirmNetwork = false },
        )
    }
    Section("Mode") { ModePicker(model) }
    Section("Exclude") {
        OutlinedTextField(
            value = model.exclusions,
            onValueChange = model::updateExclusions,
            label = { Text("Patterns, for example *.tmp, cache/*") },
            modifier = Modifier.fillMaxWidth(),
        )
    }
    Section("SSD") {
        Button(onClick = { access { model.syncSsd() } }) { Text("Sync with SSD") }
        OutlinedButton(onClick = { access { model.scheduleDaily() } }) { Text("Back up daily") }
        TextButton(onClick = model::cancelDaily) { Text("Turn daily backup off") }
    }
    Section("Computer") {
        Text(if (model.host.isBlank()) "Pair on the Devices tab." else model.host)
        Button(
            enabled = model.host.isNotBlank(),
            onClick = {
                access {
                    if (model.mode == SyncMode.BACKUP) model.peerSync() else confirmNetwork = true
                }
            },
        ) { Text("Sync with computer") }
        Text(
            "A sync with a computer cannot be paused or cancelled once it starts.",
            style = MaterialTheme.typography.bodySmall,
        )
    }
    Section("Saved pairs") {
        model.pairs.forEach { pair ->
            Text("${pair.name} (${pair.mode.label()})")
            Text("${pair.source}\n${pair.destination}", style = MaterialTheme.typography.bodySmall)
            Row {
                TextButton(onClick = { access { model.runPair(pair) } }) { Text("Run") }
                TextButton(onClick = { model.usePair(pair) }) { Text("Load") }
                TextButton(onClick = { model.deletePair(pair) }) { Text("Remove") }
            }
            HorizontalDivider()
        }
        OutlinedTextField(pairName, { pairName = it }, label = { Text("Name") })
        TextButton(
            enabled = pairName.isNotBlank(),
            onClick = { model.savePair(pairName); pairName = "" },
        ) { Text("Save current folders and settings") }
    }
}
