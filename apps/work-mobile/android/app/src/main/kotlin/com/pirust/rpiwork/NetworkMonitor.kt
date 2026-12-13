package com.pirust.rpiwork

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Handler
import android.os.Looper
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.EventChannel

/** A route hint only. A LAN without validated internet can still reach WorkrPi. */
internal class NetworkMonitor(context: Context, messenger: BinaryMessenger) : EventChannel.StreamHandler {
    private val manager = context.getSystemService(ConnectivityManager::class.java)
    private val channel = EventChannel(messenger, "rpi_work/network")
    private val main = Handler(Looper.getMainLooper())
    private var sink: EventChannel.EventSink? = null
    private var last: String? = null
    private var current: ConnectivityManager.NetworkCallback? = null
    private var local: ConnectivityManager.NetworkCallback? = null
    private val publish = Runnable {
        val listener = sink ?: return@Runnable
        val state = try { path() } catch (_: SecurityException) { "unknown" }
        if (state != last) {
            last = state
            listener.success(state)
        }
    }

    init { channel.setStreamHandler(this) }

    @Suppress("DEPRECATION")
    private fun path(): String {
        val active = manager.activeNetwork
        val lan = manager.allNetworks.firstOrNull { network ->
            val caps = manager.getNetworkCapabilities(network) ?: return@firstOrNull false
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
                caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
        }
        val route = active ?: lan ?: return "offline"
        val caps = manager.getNetworkCapabilities(route) ?: return "unknown"
        val kind = when {
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "mobile"
            else -> "other"
        }
        return "$kind:${route.networkHandle}:${lan?.networkHandle ?: 0}"
    }

    private fun callback() = object : ConnectivityManager.NetworkCallback() {
        private fun changed() {
            main.removeCallbacks(publish)
            main.postDelayed(publish, 180)
        }
        override fun onAvailable(network: Network) = changed()
        override fun onLost(network: Network) = changed()
        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = changed()
    }

    override fun onListen(arguments: Any?, events: EventChannel.EventSink) {
        onCancel(null)
        sink = events
        try {
            current = callback().also { manager.registerDefaultNetworkCallback(it) }
            val lan = NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .addTransportType(NetworkCapabilities.TRANSPORT_ETHERNET)
                .build()
            local = callback().also { manager.registerNetworkCallback(lan, it) }
            publish.run()
        } catch (_: RuntimeException) {
            onCancel(null)
            events.success("unknown")
        }
    }

    override fun onCancel(arguments: Any?) {
        sink = null
        last = null
        listOfNotNull(current, local).forEach { callback ->
            runCatching { manager.unregisterNetworkCallback(callback) }
        }
        current = null
        local = null
        main.removeCallbacks(publish)
    }

    fun close() {
        onCancel(null)
        channel.setStreamHandler(null)
    }
}
