package com.syncflow.app

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/** Runs an action once file access is granted. */
typealias Access = (() -> Unit) -> Unit

@Composable
fun Section(title: String, content: @Composable ColumnScope.() -> Unit) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            content()
        }
    }
}

/** Progress and controls for the running job and the queue. */
@Composable
fun QueuePanel(model: AppViewModel) {
    val running = model.running
    if (running == null && model.queued.isEmpty()) return
    Section("Queue") {
        if (running != null) {
            Text(if (running.paused) "${running.label} (paused)" else running.label)
            val done = running.progress
            if (done == null) LinearProgressIndicator(Modifier.fillMaxWidth())
            else LinearProgressIndicator(progress = { done }, modifier = Modifier.fillMaxWidth())
            if (running.controllable) {
                Row {
                    TextButton(onClick = { model.setPaused(!running.paused) }) {
                        Text(if (running.paused) "Resume" else "Pause")
                    }
                    TextButton(onClick = model::cancelCurrent) { Text("Cancel") }
                }
            }
        }
        model.queued.forEach { Text("Waiting: $it") }
        if (model.queued.isNotEmpty()) {
            TextButton(onClick = model::cancelAll) { Text("Clear queue") }
        }
    }
}
