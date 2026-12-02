package com.clipsync.service

import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import com.clipsync.ClipSyncApp

class ClipSyncTileService : TileService() {
    override fun onStartListening() {
        super.onStartListening()
        refreshTile()
    }

    override fun onClick() {
        super.onClick()
        val app = application as ClipSyncApp
        if (!app.prefs.isPaired()) {
            refreshTile()
            return
        }
        val next = !app.prefs.isSyncEnabled()
        app.prefs.setSyncEnabled(next)
        if (next) {
            ClipSyncService.startOrSync(this)
        } else {
            startService(
                Intent(this, ClipSyncService::class.java).apply {
                    action = ClipSyncService.ACTION_DISABLE
                },
            )
        }
        refreshTile()
    }

    private fun refreshTile() {
        val tile = qsTile ?: return
        val app = application as ClipSyncApp
        val enabled = app.prefs.isPaired() && app.prefs.isSyncEnabled()
        tile.state = if (enabled) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            tile.subtitle = if (!app.prefs.isPaired()) {
                "Not paired"
            } else if (enabled) {
                "Always-On"
            } else {
                "Paused"
            }
        }
        tile.updateTile()
    }
}
