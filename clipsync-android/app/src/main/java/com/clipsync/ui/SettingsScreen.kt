package com.clipsync.ui

import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.clipsync.ClipSyncApp
import com.clipsync.storage.ThemeMode

@Composable
fun SettingsScreen(
    modifier: Modifier = Modifier,
    app: ClipSyncApp,
    onUnpaired: () -> Unit,
) {
    val context = LocalContext.current
    var relayUrl by remember { mutableStateOf(app.prefs.getRelayUrl()) }
    var sendTextEnabled by remember { mutableStateOf(app.prefs.isSendTextEnabled()) }
    var syncImages by remember { mutableStateOf(app.prefs.isSyncImages()) }
    var autoStart by remember { mutableStateOf(app.prefs.isAutoStartOnBoot()) }
    val themeMode by app.prefs.themeModeFlow.collectAsState()

    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Text("Settings", style = MaterialTheme.typography.headlineMedium)

        Text("Appearance", style = MaterialTheme.typography.titleSmall)
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf(
                ThemeMode.SYSTEM to "System",
                ThemeMode.LIGHT to "Light",
                ThemeMode.DARK to "Dark",
            ).forEach { (mode, label) ->
                if (themeMode == mode) {
                    Button(
                        onClick = { app.prefs.setThemeMode(mode) },
                        modifier = Modifier.weight(1f),
                    ) { Text(label) }
                } else {
                    OutlinedButton(
                        onClick = { app.prefs.setThemeMode(mode) },
                        modifier = Modifier.weight(1f),
                    ) { Text(label) }
                }
            }
        }

        OutlinedTextField(
            value = relayUrl,
            onValueChange = { relayUrl = it },
            label = { Text("Internet sync server") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        if (relayUrl.isBlank()) {
            Text(
                "No relay configured. Same-network sync still works.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        OutlinedButton(
            onClick = { app.prefs.setRelayUrl(relayUrl) },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text("Save")
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("Send text from this phone")
            Switch(
                checked = sendTextEnabled,
                onCheckedChange = {
                    sendTextEnabled = it
                    app.prefs.setSendTextEnabled(it)
                },
            )
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("Sync images & screenshots")
            Switch(
                checked = syncImages,
                onCheckedChange = {
                    syncImages = it
                    app.prefs.setSyncImages(it)
                },
            )
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("Auto-Start on Boot")
            Switch(
                checked = autoStart,
                onCheckedChange = {
                    autoStart = it
                    app.prefs.setAutoStartOnBoot(it)
                },
            )
        }

        OutlinedButton(
            onClick = {
                val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
                    data = Uri.parse("package:${context.packageName}")
                }
                runCatching { context.startActivity(intent) }
                    .onFailure {
                        context.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
                    }
            },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text("Disable Battery Optimization")
        }

        Button(
            onClick = {
                app.prefs.clearPairing()
                onUnpaired()
            },
            colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text("Unpair Device & Reset Key")
        }
    }
}
