package com.clipsync.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import com.clipsync.ClipSyncApp

class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED) return
        val app = context.applicationContext as ClipSyncApp
        if (app.prefs.isPaired() && app.prefs.isSyncEnabled() && app.prefs.isAutoStartOnBoot()) {
            ClipSyncService.startOrSync(context)
        }
    }
}
