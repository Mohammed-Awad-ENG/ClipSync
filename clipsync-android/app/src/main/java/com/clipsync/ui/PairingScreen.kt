package com.clipsync.ui

import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.clipsync.ClipSyncApp
import com.clipsync.protocol.ParsedPairingUri
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions

@Composable
fun PairingScreen(
    modifier: Modifier = Modifier,
    app: ClipSyncApp,
    onPaired: () -> Unit,
) {
    val context = LocalContext.current
    var uriInput by remember { mutableStateOf("") }
    var relayInput by remember { mutableStateOf(app.prefs.getRelayUrl()) }
    var codeInput by remember { mutableStateOf("") }
    var sasCode by remember { mutableStateOf<String?>(null) }
    var pairStatus by remember { mutableStateOf<String?>(null) }

    val qrLauncher = rememberLauncherForActivityResult(ScanContract()) { result ->
        val raw = result.contents ?: return@rememberLauncherForActivityResult
        runCatching { ParsedPairingUri.parse(raw) }
            .onSuccess { parsed ->
                app.prefs.setMasterKey(parsed.masterKey)
                app.prefs.setRelayUrl(parsed.relayUrl)
                app.prefs.setLanHint(parsed.lanHost, parsed.lanPort, parsed.certFp)
                app.prefs.setPeerDeviceName(parsed.deviceName)
                Toast.makeText(context, "Paired with ${parsed.deviceName}", Toast.LENGTH_SHORT).show()
                onPaired()
            }
            .onFailure { err ->
                pairStatus = err.message ?: "Invalid QR code"
            }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text("Connect to Laptop", style = MaterialTheme.typography.headlineMedium)

        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Scan Laptop QR Code", style = MaterialTheme.typography.titleMedium)
                Text("Open ClipSync on your laptop, go to Connect Phone, and scan the QR code.")
                Button(
                    onClick = {
                        qrLauncher.launch(
                            ScanOptions().apply {
                                setCaptureActivity(PortraitCaptureActivity::class.java)
                                setOrientationLocked(true)
                                setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                                setPrompt("Point your camera at the QR code on your laptop")
                                setBeepEnabled(false)
                            },
                        )
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text("Scan QR Code")
                }

                OutlinedTextField(
                    value = uriInput,
                    onValueChange = { uriInput = it },
                    label = { Text("Or paste setup link") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedButton(
                    onClick = {
                        runCatching { ParsedPairingUri.parse(uriInput) }
                            .onSuccess { parsed ->
                                app.prefs.setMasterKey(parsed.masterKey)
                                app.prefs.setRelayUrl(parsed.relayUrl)
                                app.prefs.setLanHint(parsed.lanHost, parsed.lanPort, parsed.certFp)
                                app.prefs.setPeerDeviceName(parsed.deviceName)
                                onPaired()
                            }
                            .onFailure { pairStatus = it.message ?: "Invalid setup link" }
                    },
                    enabled = uriInput.isNotBlank(),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text("Connect with Link")
                }
            }
        }

        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Or Enter a 6-Letter Code", style = MaterialTheme.typography.titleMedium)
                OutlinedTextField(
                    value = relayInput,
                    onValueChange = { relayInput = it },
                    label = { Text("Internet sync server") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = codeInput,
                    onValueChange = { codeInput = it.uppercase() },
                    label = { Text("6-letter code from laptop") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Button(
                    onClick = {
                        val mainHandler = Handler(Looper.getMainLooper())
                        pairStatus = "Connecting..."
                        app.prefs.setRelayUrl(relayInput)
                        app.wsManager.pairWithCode(
                            relayWsUrl = relayInput,
                            code = codeInput,
                            deviceName = app.prefs.getDeviceName(),
                            onSasReady = { sas -> mainHandler.post { sasCode = sas } },
                            onMasterKeyReceived = { key ->
                                mainHandler.post {
                                    sasCode = null
                                    app.prefs.setMasterKey(key)
                                    onPaired()
                                }
                            },
                            onError = { err ->
                                mainHandler.post {
                                    sasCode = null
                                    pairStatus = err
                                }
                            },
                        )
                    },
                    enabled = codeInput.trim().length >= 6,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text("Connect")
                }
            }
        }

        pairStatus?.let {
            Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
        }
    }

    sasCode?.let { sas ->
        AlertDialog(
            onDismissRequest = { sasCode = null },
            title = { Text("Verify Pairing Code") },
            text = {
                Text("Confirm this 6-digit SAS code matches your Linux terminal:\n\n$sas\n\nWaiting for Linux confirmation...")
            },
            confirmButton = {
                Button(onClick = { sasCode = null }) { Text("OK") }
            },
        )
    }
}
