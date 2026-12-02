package com.clipsync.net

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import timber.log.Timber

data class DiscoveredLanPeer(
    val name: String,
    val host: String,
    val port: Int,
    val roomPrefix: String?,
    val certFpPrefix: String?,
)

class DiscoveryManager(context: Context) {
    private val nsdManager = context.getSystemService(Context.NSD_SERVICE) as NsdManager
    private val wifiManager = context.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
    private var multicastLock: WifiManager.MulticastLock? = null
    private var discoveryListener: NsdManager.DiscoveryListener? = null

    private val _discoveredPeer = MutableStateFlow<DiscoveredLanPeer?>(null)
    val discoveredPeer: StateFlow<DiscoveredLanPeer?> = _discoveredPeer.asStateFlow()

    fun startDiscovery(expectedRoomPrefix: String) {
        stopDiscovery()
        try {
            multicastLock = wifiManager.createMulticastLock("ClipSyncMdns").apply {
                setReferenceCounted(false)
                acquire()
            }
        } catch (t: Throwable) {
            Timber.w(t, "Unable to acquire MulticastLock")
        }

        val listener = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(serviceType: String) {
                Timber.d("NSD discovery started for %s", serviceType)
            }

            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                if (!serviceInfo.serviceType.contains("_clipsync._tcp")) return
                resolveService(serviceInfo, expectedRoomPrefix)
            }

            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                if (_discoveredPeer.value?.name == serviceInfo.serviceName) {
                    _discoveredPeer.value = null
                }
            }

            override fun onDiscoveryStopped(serviceType: String) {}
            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
                Timber.w("NSD start failed: %d", errorCode)
            }

            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {}
        }

        discoveryListener = listener
        try {
            nsdManager.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
        } catch (t: Throwable) {
            Timber.w(t, "NSD discoverServices failed")
        }
    }

    @Suppress("DEPRECATION")
    private fun resolveService(serviceInfo: NsdServiceInfo, expectedRoomPrefix: String) {
        nsdManager.resolveService(
            serviceInfo,
            object : NsdManager.ResolveListener {
                override fun onResolveFailed(info: NsdServiceInfo, errorCode: Int) {
                    Timber.d("NSD resolve failed: %d", errorCode)
                }

                override fun onServiceResolved(info: NsdServiceInfo) {
                    val host = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                        info.hostAddresses.firstOrNull()?.hostAddress
                    } else {
                        info.host?.hostAddress
                    } ?: return

                    val attrs = info.attributes
                    val room = attrs["room"]?.toString(Charsets.UTF_8)
                    val fp = attrs["fp"]?.toString(Charsets.UTF_8)
                    if (room != null && room != expectedRoomPrefix) {
                        return
                    }
                    _discoveredPeer.value = DiscoveredLanPeer(
                        name = info.serviceName,
                        host = host,
                        port = info.port,
                        roomPrefix = room,
                        certFpPrefix = fp,
                    )
                }
            },
        )
    }

    fun stopDiscovery() {
        discoveryListener?.let {
            try {
                nsdManager.stopServiceDiscovery(it)
            } catch (_: Throwable) {
            }
        }
        discoveryListener = null
        try {
            if (multicastLock?.isHeld == true) multicastLock?.release()
        } catch (_: Throwable) {
        }
        multicastLock = null
        _discoveredPeer.value = null
    }

    companion object {
        private const val SERVICE_TYPE = "_clipsync._tcp."
    }
}
