package com.clipsync.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import com.clipsync.ClipSyncApp
import com.clipsync.R
import com.clipsync.clipboard.PushClipboardActivity
import com.clipsync.crypto.CryptoHelper
import com.clipsync.crypto.CryptoHelper.toHex
import com.clipsync.net.ConnectionState
import com.clipsync.protocol.ClipFormat
import com.clipsync.protocol.ClockSkewGuard
import com.clipsync.protocol.ForwardFrame
import com.clipsync.protocol.InnerMeta
import com.clipsync.protocol.ProtocolCodec
import com.clipsync.protocol.ProtocolConstants
import com.clipsync.protocol.SkewWarnLimiter
import com.clipsync.ui.MainActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import timber.log.Timber
import java.io.File
import java.util.UUID
import java.util.concurrent.atomic.AtomicLong

class ClipSyncService : Service() {
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val seqCounter = AtomicLong(1)
    private val epoch = System.currentTimeMillis() / 1000L

    private var collectorsJob: Job? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private val pendingQueue by lazy { PendingOutgoingQueue(File(filesDir, "pending_outgoing.json")) }
    private val skewWarnLimiter = SkewWarnLimiter()

    private val app: ClipSyncApp get() = application as ClipSyncApp

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
        pruneStaleOutgoingFiles()
    }

    private fun pruneStaleOutgoingFiles() {
        val cutoff = System.currentTimeMillis() - 3_600_000L
        cacheDir.listFiles { f -> f.name.startsWith("outgoing_") && f.name.endsWith(".webp") }
            ?.filter { it.lastModified() < cutoff }
            ?.forEach { runCatching { it.delete() } }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_DISABLE -> {
                app.prefs.setSyncEnabled(false)
                teardownAndStop()
                return START_NOT_STICKY
            }
            ACTION_TOGGLE -> {
                val next = !app.prefs.isSyncEnabled()
                app.prefs.setSyncEnabled(next)
                if (!next) {
                    teardownAndStop()
                    return START_NOT_STICKY
                }
            }
            ACTION_SEND_TEXT -> {
                val text = intent.getStringExtra(EXTRA_TEXT)
                if (!text.isNullOrEmpty() && app.prefs.isSendTextEnabled()) {
                    sendClip(ClipFormat.TEXT, "text/plain;charset=utf-8", text.toByteArray(Charsets.UTF_8))
                }
            }
            ACTION_SEND_IMAGE -> {
                val bytes = intent.getByteArrayExtra(EXTRA_IMAGE_BYTES)
                if (bytes != null && bytes.isNotEmpty() && app.prefs.isSyncImages()) {
                    sendClip(ClipFormat.IMAGE, "image/webp", bytes)
                }
            }
            ACTION_SEND_IMAGE_FILE -> {
                val path = intent.getStringExtra(EXTRA_IMAGE_PATH)
                if (!path.isNullOrEmpty()) {
                    serviceScope.launch(Dispatchers.IO) {
                        val file = File(path)
                        val bytes = if (file.length() > ProtocolConstants.MAX_DECOMPRESSED_BYTES) {
                            app.appendLog("ERR", "Image too large (${file.length()} B)")
                            runCatching { file.delete() }
                            null
                        } else {
                            runCatching { file.readBytes() }.getOrNull()
                        }
                        if (bytes != null && bytes.isNotEmpty()) {
                            sendClip(ClipFormat.IMAGE, "image/webp", bytes, path)
                        } else {
                            runCatching { file.delete() }
                        }
                    }
                }
            }
        }

        if (!app.prefs.isSyncEnabled() || !app.prefs.isPaired()) {
            teardownAndStop()
            return START_NOT_STICKY
        }

        startForeground(NOTIF_ID, buildNotification(app.wsManager.connectionState.value))
        startSyncIfNeeded()
        return START_STICKY
    }

    private fun startSyncIfNeeded() {
        if (collectorsJob != null) return
        val mk = app.prefs.getMasterKey() ?: return
        val keys = CryptoHelper.deriveKeys(mk)
        val deviceId = app.prefs.getOrCreateDeviceId()
        val deviceSeed = app.prefs.getOrCreateDeviceKeySeed()
        val roomPrefix = keys.roomId.copyOfRange(0, 6).toHex()

        val relayUrl = app.prefs.getRelayUrl().trim()
        if (relayUrl.isNotEmpty()) {
            app.wsManager.startRelay(relayUrl, keys, deviceId, deviceSeed)
        } else {
            app.appendLog("INFO", "No relay configured. Same-network sync still works.")
        }
        app.prefs.getLanHint()?.takeIf { it.certFpPrefix?.length == 64 }?.let { savedPeer ->
            app.wsManager.connectLan(savedPeer, keys, deviceId, deviceSeed)
        }
        app.discoveryManager.startDiscovery(roomPrefix)
        registerNetworkCallback(roomPrefix)

        collectorsJob = serviceScope.launch {
            launch {
                app.wsManager.connectionState.collect { st ->
                    val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
                    nm.notify(NOTIF_ID, buildNotification(st))
                    when (st) {
                        ConnectionState.CONNECTED_LAN -> {
                            app.prefs.getPeerDeviceName()?.let {
                                app.upsertDevice("saved", it, true, "Wi-Fi")
                            }
                            sendHello()
                            flushPendingOutgoing()
                        }
                        ConnectionState.CONNECTED_RELAY -> {
                            app.prefs.getPeerDeviceName()?.let {
                                app.upsertDevice("saved", it, true, "Internet")
                            }
                            sendHello()
                            flushPendingOutgoing()
                        }
                        ConnectionState.RECONNECTING, ConnectionState.DISABLED -> {
                            app.markAllDevicesOffline()
                        }
                        ConnectionState.CONNECTING -> {}
                    }
                }
            }
            launch {
                app.discoveryManager.discoveredPeer.collect { peer ->
                    val savedHint = app.prefs.getLanHint()
                    val pinnedFp = savedHint?.certFpPrefix?.takeIf { it.length == 64 }
                    if (peer != null && pinnedFp != null) {
                        app.wsManager.connectLan(peer.copy(certFpPrefix = pinnedFp), keys, deviceId, deviceSeed)
                    } else {
                        if (peer != null) {
                            app.appendLog("WARN", "LAN skipped — re-pair via QR for cert pin")
                        }
                        app.wsManager.stopLan()
                    }
                }
            }
            launch {
                app.wsManager.incomingFrames.collect { frame ->
                    handleIncomingFrame(keys.clipEncKey, frame)
                }
            }
        }
    }

    private fun handleIncomingFrame(encKey: ByteArray, frame: ForwardFrame) {
        runCatching {
            val (meta, rawBody) = ProtocolCodec.openClip(encKey, frame)
            val transportLabel = if (app.wsManager.connectionState.value == ConnectionState.CONNECTED_LAN) {
                "Wi-Fi"
            } else {
                "Internet"
            }
            app.prefs.setPeerDeviceName(meta.deviceName)
            app.upsertDevice(meta.deviceId, meta.deviceName, online = true, transport = transportLabel)
            val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            nm.notify(NOTIF_ID, buildNotification(app.wsManager.connectionState.value))

            if (meta.format != ClipFormat.LAN_INFO) {
                val nowMs = System.currentTimeMillis()
                if (!ClockSkewGuard.isTsWithinWindow(meta.tsMs, nowMs)) {
                    if (skewWarnLimiter.shouldWarn(meta.deviceId, nowMs)) {
                        val msg = ClockSkewGuard.formatWarning(meta.deviceName)
                        app.appendLog("WARN", msg)
                        showClockSkewNotification(nm, msg)
                    }
                    return
                }
                if (app.prefs.hasAppliedMsgId(meta.msgId)) return
                if (app.prefs.isStaleDeviceSeq(meta.deviceId, meta.epoch, meta.seq)) return
            }
            if (!app.deduplicator.shouldApply(meta.msgId, meta.deviceId, meta.epoch, meta.seq, meta.sha256)) {
                return
            }
            when (meta.format) {
                ClipFormat.TEXT -> {
                    val text = String(rawBody, Charsets.UTF_8)
                    serviceScope.launch(Dispatchers.Main) {
                        app.clipboardHandler.writeText(text)
                    }
                    app.appendLog("IN", "Text (${text.length} chars) from ${meta.deviceName}")
                }
                ClipFormat.IMAGE -> {
                    if (!app.prefs.isSyncImages()) return
                    serviceScope.launch(Dispatchers.Main) {
                        app.clipboardHandler.writeImageWebp(rawBody, meta.sha256.take(12))
                    }
                    app.appendLog("IN", "Image (${rawBody.size / 1024} KiB) from ${meta.deviceName}")
                }
                ClipFormat.LAN_INFO -> return
            }
            app.deduplicator.recordApplied(meta.msgId, meta.deviceId, meta.epoch, meta.seq, meta.sha256)
            app.prefs.recordAppliedMsgId(meta.msgId)
            app.prefs.recordDeviceSeq(meta.deviceId, meta.epoch, meta.seq)
        }.onFailure {
            Timber.d(it, "Ignored incoming frame")
        }
    }

    private fun sendHello() {
        val mk = app.prefs.getMasterKey() ?: return
        val keys = CryptoHelper.deriveKeys(mk)
        val deviceId = app.prefs.getOrCreateDeviceId()
        val rawBytes = app.prefs.getDeviceName().toByteArray(Charsets.UTF_8)
        val meta = InnerMeta(
            msgId = UUID.randomUUID().toString(),
            deviceId = deviceId.toHex(),
            deviceName = app.prefs.getDeviceName(),
            epoch = epoch,
            seq = seqCounter.getAndIncrement(),
            format = ClipFormat.LAN_INFO,
            mime = "text/plain",
            compression = com.clipsync.protocol.PayloadCompression.NONE,
            sha256 = CryptoHelper.sha256Hex(rawBytes),
            tsMs = System.currentTimeMillis(),
        )
        runCatching {
            val frame = ProtocolCodec.sealClip(keys.clipEncKey, keys.roomId, deviceId, meta, rawBytes)
            app.wsManager.sendFrame(frame)
        }.onFailure { err ->
            Timber.w(err, "Failed to send hello")
        }
    }

    private fun flushPendingOutgoing() {
        val toSend = pendingQueue.drainAll()
        for (item in toSend) {
            sendClip(item.format, item.mime, item.rawBytes, item.sourceFilePath)
        }
    }

    private fun sendClip(
        format: ClipFormat,
        mime: String,
        rawBytes: ByteArray,
        sourceFilePath: String? = null,
    ) {
        if (rawBytes.size > ProtocolConstants.MAX_DECOMPRESSED_BYTES) {
            app.appendLog("ERR", "Clip too large (${rawBytes.size} B)")
            if (sourceFilePath != null) runCatching { File(sourceFilePath).delete() }
            return
        }
        val mk = app.prefs.getMasterKey() ?: return
        val keys = CryptoHelper.deriveKeys(mk)
        val deviceId = app.prefs.getOrCreateDeviceId()
        val hash = CryptoHelper.sha256Hex(rawBytes)

        if (!app.deduplicator.shouldSend(hash)) {
            if (sourceFilePath != null) runCatching { File(sourceFilePath).delete() }
            return
        }

        val frame = runCatching {
            val (compression, wireBody) = ProtocolCodec.compressIfNeeded(format, rawBytes)
            val meta = InnerMeta(
                msgId = UUID.randomUUID().toString(),
                deviceId = deviceId.toHex(),
                deviceName = app.prefs.getDeviceName(),
                epoch = epoch,
                seq = seqCounter.getAndIncrement(),
                format = format,
                mime = mime,
                compression = compression,
                sha256 = hash,
                tsMs = System.currentTimeMillis(),
            )
            ProtocolCodec.sealClip(keys.clipEncKey, keys.roomId, deviceId, meta, wireBody)
        }.onFailure { err ->
            Timber.w(err, "Clip could not be packaged (${rawBytes.size} B)")
            app.appendLog("ERR", err.message ?: "Clip too large (${rawBytes.size} B)")
        }.getOrNull() ?: return

        if (app.wsManager.sendFrame(frame)) {
            app.deduplicator.recordSent(hash)
            app.appendLog("OUT", "${format.name} (${rawBytes.size} B)")
            if (sourceFilePath != null) runCatching { File(sourceFilePath).delete() }
        } else {
            val evicted = pendingQueue.enqueue(format, mime, rawBytes, sourceFilePath)
            if (evicted) {
                showQueueDroppedNotification()
            }
            app.appendLog("WAIT", "Queued ${format.name} until connected")
        }
    }

    private fun showQueueDroppedNotification() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val msg = "A queued clip was dropped because the queue is full."
        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val notif = NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_tile_sync)
            .setContentTitle("ClipSync queue full")
            .setContentText(msg)
            .setContentIntent(openIntent)
            .setAutoCancel(true)
            .build()
        nm.notify(NOTIF_ID + 2, notif)
    }

    private fun registerNetworkCallback(roomPrefix: String) {
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        val req = NetworkRequest.Builder()
            .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .build()
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                app.discoveryManager.startDiscovery(roomPrefix)
            }

            override fun onLost(network: Network) {
                app.wsManager.stopLan()
            }
        }
        networkCallback = cb
        runCatching { cm.registerNetworkCallback(req, cb) }
    }

    private fun teardownAndStop() {
        collectorsJob?.cancel()
        collectorsJob = null
        networkCallback?.let {
            val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
            runCatching { cm.unregisterNetworkCallback(it) }
        }
        networkCallback = null
        app.discoveryManager.stopDiscovery()
        app.wsManager.stopAll()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
        stopSelf()
    }

    override fun onDestroy() {
        teardownAndStop()
        serviceScope.cancel()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            val ch = NotificationChannel(
                CHANNEL_ID,
                "ClipSync Always-On Sync",
                NotificationManager.IMPORTANCE_DEFAULT,
            ).apply {
                setSound(null, null)
                enableVibration(false)
                setShowBadge(false)
            }
            nm.createNotificationChannel(ch)
        }
    }

    private fun buildNotification(state: ConnectionState): Notification {
        val targetName = app.prefs.getPeerDeviceName() ?: "laptop"
        val statusText = when (state) {
            ConnectionState.CONNECTED_LAN -> "Connected on Wi-Fi · Tap to send clipboard"
            ConnectionState.CONNECTED_RELAY -> "Connected over internet · Tap to send"
            ConnectionState.CONNECTING -> "Looking for $targetName..."
            ConnectionState.RECONNECTING -> "Reconnecting to $targetName..."
            ConnectionState.DISABLED -> "Paused"
        }

        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val pauseIntent = PendingIntent.getService(
            this,
            1,
            Intent(this, ClipSyncService::class.java).apply { action = ACTION_DISABLE },
            PendingIntent.FLAG_IMMUTABLE,
        )
        val pushIntent = PendingIntent.getActivity(
            this,
            2,
            Intent(this, PushClipboardActivity::class.java).apply {
                addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK or
                        Intent.FLAG_ACTIVITY_CLEAR_TOP or
                        Intent.FLAG_ACTIVITY_NO_ANIMATION,
                )
            },
            PendingIntent.FLAG_IMMUTABLE,
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_tile_sync)
            .setContentTitle("Send to $targetName")
            .setContentText(statusText)
            .setOngoing(true)
            .setSilent(true)
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .setContentIntent(pushIntent)
            .addAction(0, "Open App", openIntent)
            .addAction(0, "Disconnect", pauseIntent)
            .build()
    }

    private fun showClockSkewNotification(nm: NotificationManager, msg: String) {
        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val notif = NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_tile_sync)
            .setContentTitle("ClipSync clock warning")
            .setContentText(msg)
            .setStyle(NotificationCompat.BigTextStyle().bigText(msg))
            .setContentIntent(openIntent)
            .setAutoCancel(true)
            .build()
        nm.notify(NOTIF_ID + 1, notif)
    }

    companion object {
        private const val CHANNEL_ID = "clipsync_sync_v2"
        private const val NOTIF_ID = 1001

        const val ACTION_START = "com.clipsync.ACTION_START"
        const val ACTION_DISABLE = "com.clipsync.ACTION_DISABLE"
        const val ACTION_TOGGLE = "com.clipsync.ACTION_TOGGLE"
        const val ACTION_SEND_TEXT = "com.clipsync.ACTION_SEND_TEXT"
        const val ACTION_SEND_IMAGE = "com.clipsync.ACTION_SEND_IMAGE"
        const val ACTION_SEND_IMAGE_FILE = "com.clipsync.ACTION_SEND_IMAGE_FILE"

        const val EXTRA_TEXT = "extra_text"
        const val EXTRA_IMAGE_BYTES = "extra_image_bytes"
        const val EXTRA_IMAGE_PATH = "extra_image_path"

        fun startOrSync(context: Context) {
            val intent = Intent(context, ClipSyncService::class.java).apply { action = ACTION_START }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun sendImageFile(context: Context, filePath: String) {
            val intent = Intent(context, ClipSyncService::class.java).apply {
                action = ACTION_SEND_IMAGE_FILE
                putExtra(EXTRA_IMAGE_PATH, filePath)
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }
    }
}
