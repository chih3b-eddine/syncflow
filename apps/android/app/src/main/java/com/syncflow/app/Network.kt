package com.syncflow.app

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import com.syncflow.engine.*
import java.net.Inet4Address
import java.net.NetworkInterface

/** Where this phone listens for paired devices. */
const val SERVER_PORT = 49320
private const val DISCOVERY_PORT = 49321

fun onWifi(context: Context): Boolean {
    val manager = context.getSystemService(ConnectivityManager::class.java)
    val capabilities = manager.getNetworkCapabilities(manager.activeNetwork) ?: return false
    return capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
        capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
}

/** The address other devices on the network can reach, or null. */
fun localAddress(): String? = NetworkInterface.getNetworkInterfaces()?.asSequence().orEmpty()
    .filter { it.isUp && !it.isLoopback }
    // Wi-Fi before anything else, so mobile data is never advertised.
    .sortedBy { if (it.name.startsWith("wlan")) 0 else 1 }
    .flatMap { it.inetAddresses.asSequence() }
    .filterIsInstance<Inet4Address>()
    .firstOrNull { it.isSiteLocalAddress }
    ?.hostAddress

/** Answers paired devices and discovery. One per app, shared with [ReachableService]. */
class PhoneServer private constructor(context: Context) {
    private val lock = context.applicationContext
        .getSystemService(WifiManager::class.java)
        .createMulticastLock("syncflow")
    private var server: PeerServerHandle? = null
    private var discovery: DiscoveryResponderHandle? = null

    fun start(stateDir: String, name: String) {
        stop()
        server = startDeviceServer(stateDir, SERVER_PORT.toUShort(), name, null)
        // Being found again after an address change is a convenience only.
        discovery = runCatching {
            startDiscoveryResponder(name, SERVER_PORT.toUShort(), "0.0.0.0", DISCOVERY_PORT.toUShort())
        }.getOrNull()
        lock.acquire()
    }

    val running get() = server != null

    /** Whether another device is syncing with this phone right now. */
    val syncing get() = server?.isSyncing() == true

    /** Changes whenever another device paired, changed the rules or synced. */
    val news get() = server?.news() ?: 0uL

    /** Ids of paired devices that connected since the last call: they can be reached again. */
    fun heardFrom(): List<String> = server?.heardFrom().orEmpty()

    /** While a code is set, a device presenting it may pair. */
    fun offerPairing(code: String?) {
        server?.setPairingCode(code)
    }

    fun stop() {
        server?.stop()
        server?.close()
        server = null
        discovery?.stop()
        discovery?.close()
        discovery = null
        if (lock.isHeld) lock.release()
    }

    companion object {
        private var shared: PhoneServer? = null

        @Synchronized
        fun of(context: Context): PhoneServer = shared ?: PhoneServer(context.applicationContext).also { shared = it }
    }
}
