package com.clipsync.ui

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.core.content.ContextCompat
import com.clipsync.ClipSyncApp
import com.clipsync.clipboard.LocalClip
import com.clipsync.service.ClipSyncService
import com.clipsync.storage.ThemeMode
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.util.UUID

class MainActivity : ComponentActivity() {
    private val notifPermLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { /* status reflected dynamically */ }

    private val imagePickerLauncher = registerForActivityResult(
        ActivityResultContracts.GetContent(),
    ) { uri ->
        if (uri == null) return@registerForActivityResult
        val app = application as ClipSyncApp
        if (!app.prefs.isPaired() || !app.prefs.isSyncEnabled()) {
            Toast.makeText(this, "ClipSync: Connect & enable sync first", Toast.LENGTH_SHORT).show()
            return@registerForActivityResult
        }
        CoroutineScope(Dispatchers.IO).launch {
            val webp = app.clipboardHandler.encodeUriToWebp(uri)
            val outFile = webp?.let { bytes ->
                File(cacheDir, "outgoing_${UUID.randomUUID()}.webp").also {
                    runCatching { it.writeBytes(bytes) }
                }
            }
            withContext(Dispatchers.Main) {
                if (outFile != null && outFile.exists()) {
                    ClipSyncService.sendImageFile(this@MainActivity, outFile.absolutePath)
                    Toast.makeText(this@MainActivity, "Sent image to ClipSync", Toast.LENGTH_SHORT).show()
                } else {
                    Toast.makeText(this@MainActivity, "ClipSync: Unable to read image", Toast.LENGTH_SHORT).show()
                }
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = application as ClipSyncApp

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS)
                != PackageManager.PERMISSION_GRANTED
            ) {
                notifPermLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }

        if (app.prefs.isPaired() && app.prefs.isSyncEnabled()) {
            ClipSyncService.startOrSync(this)
        }

        setContent {
            val themeMode by app.prefs.themeModeFlow.collectAsState()
            val useDark = when (themeMode) {
                ThemeMode.SYSTEM -> isSystemInDarkTheme()
                ThemeMode.DARK -> true
                ThemeMode.LIGHT -> false
            }
            val colors = if (useDark) {
                darkColorScheme(primary = Color(0xFF3B82F6))
            } else {
                lightColorScheme(primary = Color(0xFF2563EB))
            }

            MaterialTheme(colorScheme = colors) {
                ClipSyncMainScaffold(
                    app = app,
                    onPushClipboard = { pushForegroundClipboard(app) },
                    onSendImage = { imagePickerLauncher.launch("image/*") },
                    onToggleSync = { enabled ->
                        app.prefs.setSyncEnabled(enabled)
                        if (enabled) {
                            ClipSyncService.startOrSync(this)
                        } else {
                            startService(
                                Intent(this, ClipSyncService::class.java).apply {
                                    action = ClipSyncService.ACTION_DISABLE
                                },
                            )
                        }
                    },
                )
            }
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            val app = application as ClipSyncApp
            if (app.prefs.isPaired() && app.prefs.isSyncEnabled()) {
                pushForegroundClipboard(app)
            }
        }
    }

    private fun pushForegroundClipboard(app: ClipSyncApp) {
        when (val clip = app.clipboardHandler.readCurrentClip(app.prefs.isSyncImages())) {
            is LocalClip.Text -> {
                if (app.prefs.isSendTextEnabled()) {
                    startService(
                        Intent(this, ClipSyncService::class.java).apply {
                            action = ClipSyncService.ACTION_SEND_TEXT
                            putExtra(ClipSyncService.EXTRA_TEXT, clip.text)
                        },
                    )
                }
            }
            is LocalClip.ImageWebp -> {
                val outFile = File(cacheDir, "outgoing_${UUID.randomUUID()}.webp")
                if (runCatching { outFile.writeBytes(clip.webpBytes) }.isSuccess) {
                    ClipSyncService.sendImageFile(this, outFile.absolutePath)
                }
            }
            null -> {}
        }
    }
}

@Composable
private fun ClipSyncMainScaffold(
    app: ClipSyncApp,
    onPushClipboard: () -> Unit,
    onSendImage: () -> Unit,
    onToggleSync: (Boolean) -> Unit,
) {
    var paired by remember { mutableStateOf(app.prefs.isPaired()) }
    var selectedTab by remember { mutableIntStateOf(if (paired) 0 else 1) }

    val syncEnabled by app.prefs.syncEnabledFlow.collectAsState()
    val connState by app.wsManager.connectionState.collectAsState()
    val devices by app.connectedDevices.collectAsState()
    val logs by app.recentLogs.collectAsState()

    Scaffold(
        bottomBar = {
            NavigationBar {
                NavigationBarItem(
                    selected = selectedTab == 0,
                    onClick = { selectedTab = 0 },
                    icon = { Icon(Icons.Default.Home, contentDescription = "Status") },
                    label = { Text("Status") },
                )
                NavigationBarItem(
                    selected = selectedTab == 1,
                    onClick = { selectedTab = 1 },
                    icon = { Icon(Icons.Default.Link, contentDescription = "Pair") },
                    label = { Text("Pair") },
                )
                NavigationBarItem(
                    selected = selectedTab == 2,
                    onClick = { selectedTab = 2 },
                    icon = { Icon(Icons.Default.Settings, contentDescription = "Settings") },
                    label = { Text("Settings") },
                )
            }
        },
    ) { padding ->
        when (selectedTab) {
            0 -> StatusScreen(
                modifier = Modifier.padding(padding),
                isPaired = paired,
                peerName = app.prefs.getPeerDeviceName(),
                syncEnabled = syncEnabled,
                connectionState = connState,
                devices = devices,
                logs = logs,
                onToggleSync = onToggleSync,
                onPushNow = onPushClipboard,
                onSendImage = onSendImage,
                onGoToPair = { selectedTab = 1 },
            )
            1 -> PairingScreen(
                modifier = Modifier.padding(padding),
                app = app,
                onPaired = {
                    paired = true
                    app.prefs.setSyncEnabled(true)
                    onToggleSync(true)
                    selectedTab = 0
                },
            )
            2 -> SettingsScreen(
                modifier = Modifier.padding(padding),
                app = app,
                onUnpaired = {
                    paired = false
                    onToggleSync(false)
                    selectedTab = 1
                },
            )
        }
    }
}
