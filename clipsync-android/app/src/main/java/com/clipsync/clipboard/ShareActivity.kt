package com.clipsync.clipboard

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import com.clipsync.ClipSyncApp
import com.clipsync.net.ConnectionState
import com.clipsync.service.ClipSyncService
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.util.UUID

class ShareActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val app = application as ClipSyncApp
        if (!app.prefs.isPaired() || !app.prefs.isSyncEnabled()) {
            Toast.makeText(this, "ClipSync: Connect & enable sync first", Toast.LENGTH_SHORT).show()
            finishAndRemoveTask()
            return
        }

        val targetName = app.prefs.getPeerDeviceName() ?: "PC"
        when (intent?.action) {
            Intent.ACTION_SEND -> {
                val text = intent.getStringExtra(Intent.EXTRA_TEXT)
                val streamUri = getParcelableUri(intent, Intent.EXTRA_STREAM)
                    ?: intent.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.uri
                if (!text.isNullOrEmpty() && streamUri == null) {
                    confirmAndRun("Send text to $targetName?") {
                        sendText(app, text)
                        finishAndRemoveTask()
                    }
                } else if (streamUri != null) {
                    confirmAndRun("Send image to $targetName?") {
                        sendImagesAsync(listOf(streamUri))
                    }
                } else {
                    finishAndRemoveTask()
                }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                val uris = getParcelableUriList(intent, Intent.EXTRA_STREAM)
                if (uris.isNotEmpty()) {
                    confirmAndRun("Send ${uris.size} images to $targetName?") {
                        sendImagesAsync(uris)
                    }
                } else {
                    finishAndRemoveTask()
                }
            }
            Intent.ACTION_PROCESS_TEXT -> {
                val selected = intent.getCharSequenceExtra(Intent.EXTRA_PROCESS_TEXT)?.toString()
                if (!selected.isNullOrEmpty()) {
                    confirmAndRun("Send selected text to $targetName?") {
                        sendText(app, selected)
                        finishAndRemoveTask()
                    }
                } else {
                    finishAndRemoveTask()
                }
            }
            else -> finishAndRemoveTask()
        }
    }

    private fun confirmAndRun(title: String, onConfirm: () -> Unit) {
        AlertDialog.Builder(this)
            .setTitle("ClipSync")
            .setMessage(title)
            .setPositiveButton("Send") { _, _ -> onConfirm() }
            .setNegativeButton("Cancel") { _, _ -> finishAndRemoveTask() }
            .setOnCancelListener { finishAndRemoveTask() }
            .show()
    }

    private fun sendText(app: ClipSyncApp, text: String) {
        if (!app.prefs.isSendTextEnabled()) {
            Toast.makeText(this, "ClipSync: Sending text is turned off", Toast.LENGTH_SHORT).show()
            return
        }
        val svcIntent = Intent(this, ClipSyncService::class.java).apply {
            action = ClipSyncService.ACTION_SEND_TEXT
            putExtra(ClipSyncService.EXTRA_TEXT, text)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            startForegroundService(svcIntent)
        } else {
            startService(svcIntent)
        }
        val st = app.wsManager.connectionState.value
        val connected = st == ConnectionState.CONNECTED_LAN || st == ConnectionState.CONNECTED_RELAY
        val msg = if (connected) "Sent to ClipSync" else "Queued for ClipSync (connecting...)"
        Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
    }

    private fun sendImagesAsync(uris: List<Uri>) {
        val handler = ClipboardHandler(this)
        val app = application as ClipSyncApp
        val st = app.wsManager.connectionState.value
        val connected = st == ConnectionState.CONNECTED_LAN || st == ConnectionState.CONNECTED_RELAY
        CoroutineScope(Dispatchers.IO).launch {
            var sentCount = 0
            for (uri in uris) {
                val webp = handler.encodeUriToWebp(uri) ?: continue
                val outFile = File(cacheDir, "outgoing_${UUID.randomUUID()}.webp")
                val wrote = runCatching { outFile.writeBytes(webp) }.isSuccess
                if (wrote) {
                    ClipSyncService.sendImageFile(this@ShareActivity, outFile.absolutePath)
                    sentCount++
                }
            }
            withContext(Dispatchers.Main) {
                val msg = when {
                    sentCount == 0 -> "ClipSync: Unable to read image"
                    sentCount == 1 && connected -> "Sent image to ClipSync"
                    sentCount == 1 -> "Queued image for ClipSync (connecting...)"
                    connected -> "Sent $sentCount images to ClipSync"
                    else -> "Queued $sentCount images for ClipSync (connecting...)"
                }
                Toast.makeText(this@ShareActivity, msg, Toast.LENGTH_SHORT).show()
                finishAndRemoveTask()
            }
        }
    }

    private fun getParcelableUri(intent: Intent, key: String): Uri? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(key, Uri::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra(key)
        }

    private fun getParcelableUriList(intent: Intent, key: String): List<Uri> =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableArrayListExtra(key, Uri::class.java).orEmpty()
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableArrayListExtra<Uri>(key).orEmpty()
        }
}
