package com.syncflow.app

import com.syncflow.engine.isNewer
import java.net.HttpURLConnection
import java.net.URL
import org.json.JSONObject

private const val LATEST = "https://api.github.com/repos/chih3b-eddine/syncflow/releases/latest"

/** A newer published release than the one installed. */
data class Update(val version: String, val page: String)

/** Null when up to date or nothing has been released. Blocks on the network. */
fun findUpdate(installed: String): Update? {
    val connection = URL(LATEST).openConnection() as HttpURLConnection
    connection.connectTimeout = 10_000
    connection.readTimeout = 10_000
    try {
        if (connection.responseCode == HttpURLConnection.HTTP_NOT_FOUND) return null
        check(connection.responseCode == HttpURLConnection.HTTP_OK) {
            "GitHub answered ${connection.responseCode}"
        }
        val release = JSONObject(connection.inputStream.bufferedReader().use { it.readText() })
        val tag = release.getString("tag_name")
        if (!isNewer(tag, installed)) return null
        return Update(tag.removePrefix("v"), release.getString("html_url"))
    } finally {
        connection.disconnect()
    }
}
