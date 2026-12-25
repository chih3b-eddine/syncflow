package com.syncflow.app

import android.content.Context
import com.syncflow.engine.SyncMode
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID

/** The computer a network job talks to. Its token is looked up when the job runs. */
data class PeerTarget(val host: String, val port: Int, val useTls: Boolean)

/**
 * One sync to run. A job with a [peer] syncs [source] with that computer;
 * otherwise it syncs [source] into the local folder [destination].
 */
data class SyncJob(
    val label: String,
    val source: String,
    val destination: String = "",
    val mode: SyncMode = SyncMode.BACKUP,
    val exclusions: List<String> = emptyList(),
    /** Relative paths to limit a local sync to; empty means everything. */
    val selection: List<String> = emptyList(),
    val peer: PeerTarget? = null,
) {
    /**
     * Jobs are stored as files because WorkManager input data is limited to
     * 10 KB, which a long file selection would exceed.
     */
    fun save(context: Context, name: String = UUID.randomUUID().toString()): File {
        val json = JSONObject()
            .put("label", label)
            .put("source", source)
            .put("destination", destination)
            .put("mode", mode.name)
            .put("exclusions", JSONArray(exclusions))
            .put("selection", JSONArray(selection))
        peer?.let {
            json.put("host", it.host).put("port", it.port).put("useTls", it.useTls)
        }
        val directory = File(context.filesDir, "jobs").apply { mkdirs() }
        return File(directory, "$name.json").apply { writeText(json.toString()) }
    }

    companion object {
        fun load(file: File): SyncJob {
            val json = JSONObject(file.readText())
            fun strings(key: String): List<String> {
                val array = json.getJSONArray(key)
                return List(array.length()) { array.getString(it) }
            }
            return SyncJob(
                label = json.getString("label"),
                source = json.getString("source"),
                destination = json.getString("destination"),
                mode = SyncMode.valueOf(json.getString("mode")),
                exclusions = strings("exclusions"),
                selection = strings("selection"),
                peer = if (json.has("host")) {
                    PeerTarget(json.getString("host"), json.getInt("port"), json.getBoolean("useTls"))
                } else {
                    null
                },
            )
        }
    }
}
