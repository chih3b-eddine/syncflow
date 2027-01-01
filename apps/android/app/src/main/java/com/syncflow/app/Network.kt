package com.syncflow.app

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import com.syncflow.engine.*
import java.net.Inet4Address
import java.net.NetworkInterface
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update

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

    private var name = ""

    /** [visible] says whether the app is on screen, see [show]. */
    fun start(stateDir: String, name: String, visible: Boolean = true) {
        stop()
        this.name = name
        server = startDeviceServer(stateDir, SERVER_PORT.toUShort(), name, null).also {
            it.setListener(object : ServerListener {
                override fun onNews() = events.update { count -> count + 1 }
            })
        }
        if (visible) show()
    }

    /**
     * Lets other devices search for this phone after its address changed. That keeps the Wi-Fi
     * chip listening, so only while the app is on screen.
     */
    fun show() {
        if (server == null || discovery != null) return
        // Being found again is a convenience only.
        discovery = runCatching {
            startDiscoveryResponder(name, SERVER_PORT.toUShort(), "0.0.0.0", DISCOVERY_PORT.toUShort())
        }.getOrNull()
        if (!lock.isHeld) lock.acquire()
    }

    /** The app is hidden: paired devices still reach the phone at its last address. */
    fun hide() {
        discovery?.stop()
        discovery?.close()
        discovery = null
        if (lock.isHeld) lock.release()
    }

    /** What paired devices said has changed there since the last call. */
    fun toldChanges(): List<DeviceChanges> = server?.toldChanges().orEmpty()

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
        hide()
    }

    companion object {
        private var shared: PhoneServer? = null

        /** Changes whenever a paired device did something that [news], [heardFrom] or [toldChanges] tells. */
        val events = MutableStateFlow(0L)

        @Synchronized
        fun of(context: Context): PhoneServer = shared ?: PhoneServer(context.applicationContext).also { shared = it }
    }
}
