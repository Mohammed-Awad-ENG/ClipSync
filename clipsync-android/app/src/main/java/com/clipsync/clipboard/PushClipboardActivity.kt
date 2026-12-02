package com.clipsync.clipboard

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.widget.Toast
import com.clipsync.ClipSyncApp
import com.clipsync.net.ConnectionState
import com.clipsync.service.ClipSyncService
import java.io.File
import java.util.UUID

/**
 * Transparent single-shot activity that briefly gains window focus so Android 10+
 * permits reading ClipboardManager, then forwards the clip to ClipSyncService.
 */
class PushClipboardActivity : Activity() {
    private var handled = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || handled) return
        handled = true

        val app = application as ClipSyncApp
        val st = app.wsManager.connectionState.value
        val connected = st == ConnectionState.CONNECTED_LAN || st == ConnectionState.CONNECTED_RELAY
        val handler = ClipboardHandler(this)
        when (val clip = handler.readCurrentClip(includeImages = true)) {
            is LocalClip.Text -> {
                if (!app.prefs.isSendTextEnabled()) {
                    Toast.makeText(this, "ClipSync: Sending text is turned off", Toast.LENGTH_SHORT).show()
                } else {
                    startService(
                        Intent(this, ClipSyncService::class.java).apply {
                            action = ClipSyncService.ACTION_SEND_TEXT
                            putExtra(ClipSyncService.EXTRA_TEXT, clip.text)
                        },
                    )
                    val msg = if (connected) "ClipSync: Pushed text" else "ClipSync: Queued text (connecting...)"
                    Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
                }
            }
            is LocalClip.ImageWebp -> {
                val outFile = File(cacheDir, "outgoing_${UUID.randomUUID()}.webp")
                if (runCatching { outFile.writeBytes(clip.webpBytes) }.isSuccess) {
                    ClipSyncService.sendImageFile(this, outFile.absolutePath)
                    val msg = if (connected) "ClipSync: Pushed image" else "ClipSync: Queued image (connecting...)"
                    Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
                } else {
                    Toast.makeText(this, "ClipSync: Unable to buffer image", Toast.LENGTH_SHORT).show()
                }
            }
            null -> Toast.makeText(this, "ClipSync: Clipboard empty", Toast.LENGTH_SHORT).show()
        }
        finishAndRemoveTask()
        @Suppress("DEPRECATION")
        overridePendingTransition(0, 0)
    }
}
