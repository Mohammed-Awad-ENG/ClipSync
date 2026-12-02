package com.clipsync.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import com.clipsync.ConnectedDeviceUi
import com.clipsync.RecentClipLog
import com.clipsync.net.ConnectionState

@Composable
fun StatusScreen(
    modifier: Modifier = Modifier,
    isPaired: Boolean,
    peerName: String?,
    syncEnabled: Boolean,
    connectionState: ConnectionState,
    devices: List<ConnectedDeviceUi>,
    logs: List<RecentClipLog>,
    onToggleSync: (Boolean) -> Unit,
    onPushNow: () -> Unit,
    onSendImage: () -> Unit,
    onGoToPair: () -> Unit,
) {
    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text("ClipSync", style = MaterialTheme.typography.headlineMedium)

        if (!isPaired) {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Not Paired Yet", style = MaterialTheme.typography.titleMedium)
                    Text("Pair with your Linux desktop via QR code or pairing code to start syncing.")
                    Button(onClick = onGoToPair) { Text("Pair Device") }
                }
            }
            return
        }

        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(
                containerColor = if (syncEnabled) {
                    MaterialTheme.colorScheme.primaryContainer
                } else {
                    MaterialTheme.colorScheme.surfaceVariant
                },
            ),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = if (syncEnabled) "Clipboard Sync is On" else "Clipboard Sync is Paused",
                        style = MaterialTheme.typography.titleMedium,
                    )
                    Text(
                        text = when (connectionState) {
                            ConnectionState.CONNECTED_LAN -> "Connected on your Wi-Fi"
                            ConnectionState.CONNECTED_RELAY -> "Connected over internet"
                            ConnectionState.CONNECTING -> "Looking for your laptop..."
                            ConnectionState.RECONNECTING -> "Looking for your laptop..."
                            ConnectionState.DISABLED -> "Paused"
                        },
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    if (!peerName.isNullOrBlank()) {
                        Text(
                            text = "Saved laptop: $peerName",
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
                Switch(
                    checked = syncEnabled,
                    onCheckedChange = onToggleSync,
                )
            }
        }

        OutlinedButton(
            onClick = onPushNow,
            enabled = syncEnabled,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text("Push Current Clipboard Now")
        }

        OutlinedButton(
            onClick = onSendImage,
            enabled = syncEnabled && isPaired,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text("Send Image to PC")
        }

        Text("Connected Devices", style = MaterialTheme.typography.titleSmall)
        if (devices.isEmpty()) {
            Text("No devices connected yet.", style = MaterialTheme.typography.bodySmall)
        } else {
            devices.forEach { dev ->
                Card(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(10.dp)
                                .clip(CircleShape)
                                .background(if (dev.online) Color(0xFF16A34A) else Color(0xFF94A3B8)),
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            Text(dev.deviceName, style = MaterialTheme.typography.bodyMedium)
                            Text(
                                if (dev.online) "Online (${dev.transport})" else "Offline",
                                style = MaterialTheme.typography.bodySmall,
                            )
                        }
                    }
                }
            }
        }

        Spacer(modifier = Modifier.height(4.dp))
        Text("Recent Sync Activity", style = MaterialTheme.typography.titleSmall)

        if (logs.isEmpty()) {
            Text("No clips synced in this session yet.", style = MaterialTheme.typography.bodySmall)
        } else {
            LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                items(logs) { item ->
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(12.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text("[${item.direction}] ${item.summary}", style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                }
            }
        }
    }
}
