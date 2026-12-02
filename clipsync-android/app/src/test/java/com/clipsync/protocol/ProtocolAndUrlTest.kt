package com.clipsync.protocol

import com.clipsync.net.WebSocketManager
import kotlinx.serialization.encodeToString
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ProtocolAndUrlTest {
    @Test
    fun authResponseEnvelopeRequiresDevicePkAndSig() {
        val env = AuthResponseEnvelope(
            roomId = "aa",
            roomPk = "bb",
            deviceId = "cc",
            sig = "dd",
            devicePk = "ee",
            deviceSig = "ff",
        )
        val json = ProtocolJson.encodeToString(env)
        assertTrue(json.contains("\"device_pk\":\"ee\""))
        assertTrue(json.contains("\"device_sig\":\"ff\""))
    }

    @Test
    fun allowedRelayUrlIncludes172PrivateRange() {
        assertTrue(WebSocketManager.isAllowedRelayUrlStatic("wss://relay.example.com/ws"))
        assertTrue(WebSocketManager.isAllowedRelayUrlStatic("ws://192.168.1.10:8080/ws"))
        assertTrue(WebSocketManager.isAllowedRelayUrlStatic("ws://10.0.0.5:8080/ws"))
        assertTrue(WebSocketManager.isAllowedRelayUrlStatic("ws://172.16.0.1:8080/ws"))
        assertTrue(WebSocketManager.isAllowedRelayUrlStatic("ws://172.31.255.254:8080/ws"))
        assertFalse(WebSocketManager.isAllowedRelayUrlStatic("ws://172.15.0.1:8080/ws"))
        assertFalse(WebSocketManager.isAllowedRelayUrlStatic("ws://172.32.0.1:8080/ws"))
        assertFalse(WebSocketManager.isAllowedRelayUrlStatic("ws://8.8.8.8:8080/ws"))
        assertFalse(WebSocketManager.isAllowedRelayUrlStatic(""))
    }
}
