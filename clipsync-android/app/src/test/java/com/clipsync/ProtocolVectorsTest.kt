package com.clipsync

import com.clipsync.crypto.CryptoHelper
import com.clipsync.crypto.CryptoHelper.hexToBytes
import com.clipsync.crypto.CryptoHelper.toHex
import com.clipsync.protocol.ClipDeduplicator
import com.clipsync.protocol.ClipFormat
import com.clipsync.protocol.ForwardFrame
import com.clipsync.protocol.ParsedPairingUri
import com.clipsync.protocol.PayloadCompression
import com.clipsync.protocol.ProtocolCodec
import com.clipsync.protocol.ProtocolJson
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

@Serializable
data class TestVectors(
    @SerialName("master_key_hex") val masterKeyHex: String,
    @SerialName("room_pk_hex") val roomPkHex: String,
    @SerialName("room_id_hex") val roomIdHex: String,
    @SerialName("clip_enc_key_hex") val clipEncKeyHex: String,
    @SerialName("lan_token_hex") val lanTokenHex: String,
    @SerialName("auth_nonce_hex") val authNonceHex: String,
    @SerialName("device_id_hex") val deviceIdHex: String,
    @SerialName("auth_sig_hex") val authSigHex: String,
    @SerialName("ecdh_secret_a_hex") val ecdhSecretAHex: String,
    @SerialName("ecdh_secret_b_hex") val ecdhSecretBHex: String,
    @SerialName("ecdh_pk_a_hex") val ecdhPkAHex: String,
    @SerialName("ecdh_pk_b_hex") val ecdhPkBHex: String,
    @SerialName("ecdh_shared_hex") val ecdhSharedHex: String,
    @SerialName("sas_code") val sasCode: String,
    @SerialName("pairing_key_hex") val pairingKeyHex: String,
    @SerialName("frame_nonce_hex") val frameNonceHex: String,
    @SerialName("sample_text") val sampleText: String,
    @SerialName("sealed_frame_hex") val sealedFrameHex: String,
)

class ProtocolVectorsTest {
    private fun loadVectors(): TestVectors {
        val candidates = listOf(
            File("../docs/protocol-test-vectors.json"),
            File("../../docs/protocol-test-vectors.json"),
            File("docs/protocol-test-vectors.json"),
        )
        val file = candidates.firstOrNull { it.exists() }
            ?: error("Could not locate docs/protocol-test-vectors.json from ${File(".").absolutePath}")
        return ProtocolJson.decodeFromString(TestVectors.serializer(), file.readText())
    }

    @Test
    fun verifyCrossPlatformVectorsWithRust() {
        val v = loadVectors()
        val keys = CryptoHelper.deriveKeys(v.masterKeyHex.hexToBytes())

        assertEquals(v.roomPkHex, keys.roomPk.toHex())
        assertEquals(v.roomIdHex, keys.roomId.toHex())
        assertEquals(v.clipEncKeyHex, keys.clipEncKey.toHex())
        assertEquals(v.lanTokenHex, keys.lanToken.toHex())

        val sig = CryptoHelper.signAuthChallenge(
            keys.ed25519Seed,
            v.authNonceHex.hexToBytes(),
            v.deviceIdHex.hexToBytes(),
        )
        assertEquals(v.authSigHex, sig.toHex())
        assertTrue(
            CryptoHelper.verifyAuthChallenge(
                keys.roomPk,
                v.authNonceHex.hexToBytes(),
                v.deviceIdHex.hexToBytes(),
                sig,
            ),
        )

        val pkA = CryptoHelper.x25519PublicFromPrivate(v.ecdhSecretAHex.hexToBytes())
        val pkB = CryptoHelper.x25519PublicFromPrivate(v.ecdhSecretBHex.hexToBytes())
        assertEquals(v.ecdhPkAHex, pkA.toHex())
        assertEquals(v.ecdhPkBHex, pkB.toHex())

        val sharedAB = CryptoHelper.x25519SharedSecret(v.ecdhSecretAHex.hexToBytes(), pkB)
        val sharedBA = CryptoHelper.x25519SharedSecret(v.ecdhSecretBHex.hexToBytes(), pkA)
        assertEquals(v.ecdhSharedHex, sharedAB.toHex())
        assertEquals(v.ecdhSharedHex, sharedBA.toHex())

        assertEquals(v.sasCode, CryptoHelper.computeSas(sharedAB, pkA, pkB))
        assertEquals(v.sasCode, CryptoHelper.computeSas(sharedBA, pkB, pkA))
        assertEquals(v.pairingKeyHex, CryptoHelper.derivePairingKey(sharedAB, pkA, pkB).toHex())

        val rustFrame = ForwardFrame.decode(v.sealedFrameHex.hexToBytes())
        val (meta, body) = ProtocolCodec.openClip(keys.clipEncKey, rustFrame)
        assertEquals(ClipFormat.TEXT, meta.format)
        assertEquals(PayloadCompression.NONE, meta.compression)
        assertEquals(v.sampleText, String(body, Charsets.UTF_8))
    }

    @Test
    fun verifyGzipCompressionAndDedup() {
        val large = "ClipSync Android gzip test line.\n".repeat(1000).toByteArray(Charsets.UTF_8)
        val (comp, wire) = ProtocolCodec.compressIfNeeded(ClipFormat.TEXT, large)
        assertEquals(PayloadCompression.GZIP, comp)
        assertTrue(wire.size < large.size / 2)
        val decompressed = ProtocolCodec.decompressIfNeeded(comp, wire)
        assertEquals(large.toList(), decompressed.toList())

        val dedup = ClipDeduplicator()
        val h1 = CryptoHelper.sha256Hex("hello".toByteArray())
        assertTrue(dedup.shouldSend(h1))
        dedup.recordSent(h1)
        assertFalse(dedup.shouldSend(h1))

        val h2 = CryptoHelper.sha256Hex("from-linux".toByteArray())
        assertTrue(dedup.shouldApply("m1", "linux", 1, 1, h2))
        dedup.recordApplied("m1", "linux", 1, 1, h2)
        assertFalse(dedup.shouldSend(h2))
        assertFalse(dedup.shouldApply("m1", "linux", 1, 1, h2))
    }

    @Test
    fun verifyPairingUriParse() {
        val uri = "clipsync://pair?v=1&k=AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8&r=wss%3A%2F%2Frelay.example.com%2Fws&n=Fedora"
        val parsed = ParsedPairingUri.parse(uri)
        assertEquals(32, parsed.masterKey.size)
        assertEquals("wss://relay.example.com/ws", parsed.relayUrl)
        assertEquals("Fedora", parsed.deviceName)
    }
}
