package com.syncflow.app

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.hardware.usb.UsbManager
import com.syncflow.engine.UsbLinkHandle
import com.syncflow.engine.startUsbLink

/** The USB cable to a computer running SyncFlow. */
class Cable(context: Context) {
    private val app = context.applicationContext
    private var link: UsbLinkHandle? = null
    private var asked = false

    /** Open the tunnel if a computer is offering one. Call every few seconds. */
    fun check() {
        link?.let {
            if (it.isOpen()) return
            it.close()
            link = null
        }
        val manager = app.getSystemService(UsbManager::class.java) ?: return
        val accessory = manager.accessoryList?.firstOrNull { it.manufacturer == "SyncFlow" }
        if (accessory == null) {
            asked = false
            return
        }
        // Opening SyncFlow from the plug-in prompt grants this already.
        if (!manager.hasPermission(accessory)) {
            if (!asked) {
                asked = true
                val answer = Intent("com.syncflow.app.USB").setPackage(app.packageName)
                manager.requestPermission(
                    accessory,
                    PendingIntent.getBroadcast(app, 0, answer, PendingIntent.FLAG_IMMUTABLE),
                )
            }
            return
        }
        link = runCatching {
            manager.openAccessory(accessory)?.let { startUsbLink(it.detachFd(), SERVER_PORT.toUShort()) }
        }.getOrNull()
    }

    fun stop() {
        link?.stop()
        link?.close()
        link = null
    }
}
