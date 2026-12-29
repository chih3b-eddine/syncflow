package com.syncflow.app

import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

private const val LATEST = "https://api.github.com/repos/chih3b-eddine/syncflow/releases/latest"

/** A newer published release than the one installed. */
data class Update(val version: String, val page: String)

private fun parts(version: String) =
    version.removePrefix("v").substringBefore('-').split('.').map { it.toIntOrNull() ?: 0 }

fun isNewer(candidate: String, installed: String): Boolean {
    val new = parts(candidate)
    val old = parts(installed)
    for (index in 0 until maxOf(new.size, old.size)) {
        val difference = new.getOrElse(index) { 0 } - old.getOrElse(index) { 0 }
        if (difference != 0) return difference > 0
    }
    // Same numbers: 1.0.0 is newer than 1.0.0-rc.1, and rc.2 newer than rc.1.
    val newTag = candidate.substringAfter('-', "").split('.')
    val oldTag = installed.substringAfter('-', "").split('.')
    if (newTag == oldTag || oldTag == listOf("")) return false
    if (newTag == listOf("")) return true
    for (index in 0 until minOf(newTag.size, oldTag.size)) {
        val (a, b) = newTag[index] to oldTag[index]
        if (a == b) continue
        val (x, y) = a.toIntOrNull() to b.toIntOrNull()
        return if (x != null && y != null) x > y else a > b
    }
    return newTag.size > oldTag.size
}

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
