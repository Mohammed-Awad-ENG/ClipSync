package com.clipsync

import android.app.Application
import com.clipsync.clipboard.ClipboardHandler
import com.clipsync.net.DiscoveryManager
import com.clipsync.net.WebSocketManager
import com.clipsync.protocol.ClipDeduplicator
import com.clipsync.storage.ClipSyncPrefs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import timber.log.Timber

data class RecentClipLog(
    val direction: String,
    val summary: String,
    val tsMs: Long,
)

data class ConnectedDeviceUi(
    val deviceId: String,
    val deviceName: String,
    val online: Boolean,
    val transport: String,
)

class ClipSyncApp : Application() {
    val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    lateinit var prefs: ClipSyncPrefs
        private set
    lateinit var wsManager: WebSocketManager
        private set
    lateinit var discoveryManager: DiscoveryManager
        private set
    lateinit var clipboardHandler: ClipboardHandler
        private set
    val deduplicator = ClipDeduplicator()

    private val _recentLogs = MutableStateFlow<List<RecentClipLog>>(emptyList())
    val recentLogs: StateFlow<List<RecentClipLog>> = _recentLogs.asStateFlow()

    private val _connectedDevices = MutableStateFlow<List<ConnectedDeviceUi>>(emptyList())
    val connectedDevices: StateFlow<List<ConnectedDeviceUi>> = _connectedDevices.asStateFlow()

    override fun onCreate() {
        super.onCreate()
        if (BuildConfig.DEBUG) {
            Timber.plant(Timber.DebugTree())
        }
        prefs = ClipSyncPrefs(this)
        wsManager = WebSocketManager(appScope)
        discoveryManager = DiscoveryManager(this)
        clipboardHandler = ClipboardHandler(this)
        prefs.getPeerDeviceName()?.let { name ->
            _connectedDevices.value = listOf(
                ConnectedDeviceUi("saved", name, online = false, transport = "Saved"),
            )
        }
    }

    fun upsertDevice(deviceId: String, deviceName: String, online: Boolean, transport: String) {
        val current = _connectedDevices.value.toMutableList()
        val idx = current.indexOfFirst { it.deviceId == deviceId || it.deviceId == "saved" || it.deviceName == deviceName }
        val updated = ConnectedDeviceUi(deviceId, deviceName, online, transport)
        if (idx >= 0) current[idx] = updated else current.add(updated)
        _connectedDevices.value = current
    }

    fun markAllDevicesOffline() {
        _connectedDevices.value = _connectedDevices.value.map {
            it.copy(online = false, transport = "Offline")
        }
    }

    fun appendLog(direction: String, summary: String) {
        val entry = RecentClipLog(direction, summary, System.currentTimeMillis())
        _recentLogs.value = (listOf(entry) + _recentLogs.value).take(20)
    }
}
