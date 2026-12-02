package com.clipsync.clipboard

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.widget.Toast
import com.clipsync.ClipSyncApp
import com.clipsync.service.ClipSyncService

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
                    Toast.makeText(this, "ClipSync: Pushed text", Toast.LENGTH_SHORT).show()
                }
            }
            is LocalClip.ImageWebp -> {
                startService(
                    Intent(this, ClipSyncService::class.java).apply {
                        action = ClipSyncService.ACTION_SEND_IMAGE
                        putExtra(ClipSyncService.EXTRA_IMAGE_BYTES, clip.webpBytes)
                    },
                )
                Toast.makeText(this, "ClipSync: Pushed image", Toast.LENGTH_SHORT).show()
            }
            null -> Toast.makeText(this, "ClipSync: Clipboard empty", Toast.LENGTH_SHORT).show()
        }
        finishAndRemoveTask()
        @Suppress("DEPRECATION")
        overridePendingTransition(0, 0)
    }
}
