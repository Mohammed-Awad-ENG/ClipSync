package com.clipsync.protocol

import com.clipsync.crypto.CryptoHelper
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.net.URI
import java.net.URLDecoder
import java.nio.ByteBuffer
import java.util.Base64
import java.util.zip.GZIPInputStream
import java.util.zip.GZIPOutputStream

object ProtocolConstants {
    const val VERSION: Byte = 1
    const val FRAME_KIND_CLIP: Byte = 0x10
    const val HEADER_LEN = 62
    const val MAX_FRAME_BYTES = 8 * 1024 * 1024 + 65_536
    const val MAX_DECOMPRESSED_BYTES = 8 * 1024 * 1024
    const val GZIP_THRESHOLD_BYTES = 16 * 1024
}

val ProtocolJson = Json {
    ignoreUnknownKeys = true
    encodeDefaults = true
}

@Serializable
enum class ClipFormat {
    @SerialName("text") TEXT,
    @SerialName("image") IMAGE,
    @SerialName("lan_info") LAN_INFO,
}

@Serializable
enum class PayloadCompression {
    @SerialName("none") NONE,
    @SerialName("gzip") GZIP,
}

@Serializable
data class InnerMeta(
    @SerialName("msg_id") val msgId: String,
    @SerialName("device_id") val deviceId: String,
    @SerialName("device_name") val deviceName: String,
    val epoch: Long,
    val seq: Long,
    val format: ClipFormat,
    val mime: String,
    val compression: PayloadCompression,
    val sha256: String,
    @SerialName("ts_ms") val tsMs: Long,
)

@Serializable
data class OuterControlEnvelope(
    val op: String,
    val nonce: String? = null,
    @SerialName("server_ts_ms") val serverTsMs: Long? = null,
    @SerialName("room_id") val roomId: String? = null,
    @SerialName("room_pk") val roomPk: String? = null,
    @SerialName("device_id") val deviceId: String? = null,
    val sig: String? = null,
    @SerialName("peer_count") val peerCount: Int? = null,
    val code: String? = null,
    val message: String? = null,
    @SerialName("ts_ms") val tsMs: Long? = null,
)

@Serializable
data class AuthResponseEnvelope(
    val op: String = "auth_response",
    @SerialName("room_id") val roomId: String,
    @SerialName("room_pk") val roomPk: String,
    @SerialName("device_id") val deviceId: String,
    val sig: String,
    @SerialName("device_pk") val devicePk: String,
    @SerialName("device_sig") val deviceSig: String,
)

@Serializable
data class PairControlEnvelope(
    val op: String,
    val code: String? = null,
    val pk: String? = null,
    @SerialName("pk_commit") val pkCommit: String? = null,
    @SerialName("device_name") val deviceName: String? = null,
    @SerialName("expires_in_secs") val expiresInSecs: Long? = null,
    val nonce: String? = null,
    val ciphertext: String? = null,
    val message: String? = null,
)

data class ForwardFrame(
    val version: Byte,
    val kind: Byte,
    val roomId: ByteArray,
    val senderId: ByteArray,
    val nonce: ByteArray,
    val ciphertext: ByteArray,
) {
    fun aad(): ByteArray {
        val buf = ByteBuffer.allocate(ProtocolConstants.HEADER_LEN)
        buf.put(version)
        buf.put(kind)
        buf.put(roomId)
        buf.put(senderId)
        buf.put(nonce)
        return buf.array()
    }

    fun encode(): ByteArray {
        val total = ProtocolConstants.HEADER_LEN + ciphertext.size
        require(total <= ProtocolConstants.MAX_FRAME_BYTES) { "Frame too large: $total" }
        val buf = ByteBuffer.allocate(total)
        buf.put(aad())
        buf.put(ciphertext)
        return buf.array()
    }

    companion object {
        fun decode(bytes: ByteArray): ForwardFrame {
            require(bytes.size <= ProtocolConstants.MAX_FRAME_BYTES) { "Frame too large" }
            require(bytes.size >= ProtocolConstants.HEADER_LEN + 16) { "Frame too short" }
            val version = bytes[0]
            require(version == ProtocolConstants.VERSION) { "Unsupported version: $version" }
            val kind = bytes[1]
            require(kind == ProtocolConstants.FRAME_KIND_CLIP) { "Unexpected frame kind: $kind" }
            return ForwardFrame(
                version = version,
                kind = kind,
                roomId = bytes.copyOfRange(2, 34),
                senderId = bytes.copyOfRange(34, 50),
                nonce = bytes.copyOfRange(50, 62),
                ciphertext = bytes.copyOfRange(62, bytes.size),
            )
        }
    }
}

object ProtocolCodec {
    fun encodeInnerPayload(meta: InnerMeta, body: ByteArray): ByteArray {
        val metaBytes = ProtocolJson.encodeToString(InnerMeta.serializer(), meta).toByteArray(Charsets.UTF_8)
        val buf = ByteBuffer.allocate(4 + metaBytes.size + body.size)
        buf.putInt(metaBytes.size)
        buf.put(metaBytes)
        buf.put(body)
        return buf.array()
    }

    fun decodeInnerPayload(raw: ByteArray): Pair<InnerMeta, ByteArray> {
        require(raw.size >= 4) { "Inner payload too short" }
        val metaLen = ByteBuffer.wrap(raw, 0, 4).int
        require(metaLen >= 0 && raw.size >= 4 + metaLen) { "Invalid inner meta length" }
        val metaJson = String(raw, 4, metaLen, Charsets.UTF_8)
        val meta = ProtocolJson.decodeFromString(InnerMeta.serializer(), metaJson)
        val body = raw.copyOfRange(4 + metaLen, raw.size)
        return meta to body
    }

    fun compressIfNeeded(format: ClipFormat, rawBody: ByteArray): Pair<PayloadCompression, ByteArray> {
        if (format == ClipFormat.TEXT && rawBody.size > ProtocolConstants.GZIP_THRESHOLD_BYTES) {
            val baos = ByteArrayOutputStream()
            GZIPOutputStream(baos).use { it.write(rawBody) }
            val compressed = baos.toByteArray()
            if (compressed.size < rawBody.size) {
                return PayloadCompression.GZIP to compressed
            }
        }
        return PayloadCompression.NONE to rawBody
    }

    fun decompressIfNeeded(compression: PayloadCompression, body: ByteArray): ByteArray {
        return when (compression) {
            PayloadCompression.NONE -> {
                require(body.size <= ProtocolConstants.MAX_DECOMPRESSED_BYTES) { "Payload too large" }
                body
            }
            PayloadCompression.GZIP -> {
                val baos = ByteArrayOutputStream()
                GZIPInputStream(ByteArrayInputStream(body)).use { gzip ->
                    val buf = ByteArray(8192)
                    var total = 0
                    while (true) {
                        val read = gzip.read(buf)
                        if (read <= 0) break
                        total += read
                        require(total <= ProtocolConstants.MAX_DECOMPRESSED_BYTES) { "Decompressed payload too large" }
                        baos.write(buf, 0, read)
                    }
                }
                baos.toByteArray()
            }
        }
    }

    fun sealClip(
        encKey: ByteArray,
        roomId: ByteArray,
        senderId: ByteArray,
        meta: InnerMeta,
        wireBody: ByteArray,
    ): ForwardFrame {
        val plaintext = encodeInnerPayload(meta, wireBody)
        val nonce = CryptoHelper.randomBytes(12)
        val placeholder = ForwardFrame(
            version = ProtocolConstants.VERSION,
            kind = ProtocolConstants.FRAME_KIND_CLIP,
            roomId = roomId,
            senderId = senderId,
            nonce = nonce,
            ciphertext = ByteArray(0),
        )
        val ct = CryptoHelper.encryptAead(encKey, placeholder.aad(), nonce, plaintext)
        return placeholder.copy(ciphertext = ct)
    }

    fun openClip(encKey: ByteArray, frame: ForwardFrame): Pair<InnerMeta, ByteArray> {
        val plaintext = CryptoHelper.decryptAead(encKey, frame.aad(), frame.nonce, frame.ciphertext)
        val (meta, wireBody) = decodeInnerPayload(plaintext)
        val rawBody = decompressIfNeeded(meta.compression, wireBody)
        val actualHash = CryptoHelper.sha256Hex(rawBody)
        require(actualHash == meta.sha256) { "Hash mismatch: expected=${meta.sha256} actual=$actualHash" }
        return meta to rawBody
    }
}

data class ParsedPairingUri(
    val masterKey: ByteArray,
    val relayUrl: String,
    val deviceName: String,
    val lanHost: String? = null,
    val lanPort: Int? = null,
    val certFp: String? = null,
) {
    companion object {
        fun parse(raw: String): ParsedPairingUri {
            val uri = URI(raw.trim())
            require(uri.scheme == "clipsync" && uri.host == "pair") { "Invalid pairing URI" }
            val params = (uri.rawQuery ?: "").split("&").mapNotNull { part ->
                val idx = part.indexOf('=')
                if (idx <= 0) null
                else URLDecoder.decode(part.substring(0, idx), "UTF-8") to
                    URLDecoder.decode(part.substring(idx + 1), "UTF-8")
            }.toMap()

            require(params["v"] == "1") { "Unsupported pairing version" }
            val k = params["k"] ?: error("Missing pairing key")
            val r = params["r"] ?: error("Missing relay URL")
            val keyBytes = Base64.getUrlDecoder().decode(k)
            require(keyBytes.size == 32) { "Invalid master key size" }

            var lanHost: String? = null
            var lanPort: Int? = null
            val l = params["l"]
            if (!l.isNullOrBlank()) {
                val colon = l.lastIndexOf(':')
                if (colon > 0) {
                    lanHost = l.substring(0, colon)
                    lanPort = l.substring(colon + 1).toIntOrNull()
                }
            }

            return ParsedPairingUri(
                masterKey = keyBytes,
                relayUrl = r,
                deviceName = params["n"] ?: "ClipSync Peer",
                lanHost = lanHost,
                lanPort = lanPort,
                certFp = params["fp"],
            )
        }
    }
}

class ClipDeduplicator {
    private var lastSentHash: String? = null
    private val recentApplied = ArrayDeque<Pair<String, Long>>()
    private val seenOrder = ArrayDeque<String>()
    private val seenSet = HashSet<String>()
    private val lastSeqBySender = HashMap<String, Pair<Long, Long>>()

    private fun isRecentlyApplied(sha256: String): Boolean {
        val now = System.currentTimeMillis()
        while (recentApplied.isNotEmpty() && now - recentApplied.first().second > 5_000L) {
            recentApplied.removeFirst()
        }
        return recentApplied.any { it.first == sha256 }
    }

    @Synchronized
    fun shouldSend(sha256: String): Boolean {
        if (lastSentHash == sha256) return false
        if (isRecentlyApplied(sha256)) return false
        return true
    }

    @Synchronized
    fun recordSent(sha256: String) {
        lastSentHash = sha256
    }

    @Synchronized
    fun shouldApply(msgId: String, senderId: String, epoch: Long, seq: Long, sha256: String): Boolean {
        if (seenSet.contains(msgId)) return false
        if (isRecentlyApplied(sha256)) return false
        val prev = lastSeqBySender[senderId]
        if (prev != null) {
            if (epoch < prev.first || (epoch == prev.first && seq <= prev.second)) return false
        }
        return true
    }

    @Synchronized
    fun recordApplied(msgId: String, senderId: String, epoch: Long, seq: Long, sha256: String) {
        if (seenSet.add(msgId)) {
            seenOrder.addLast(msgId)
            if (seenOrder.size > 256) {
                seenSet.remove(seenOrder.removeFirst())
            }
        }
        lastSeqBySender[senderId] = epoch to seq
        while (recentApplied.size >= 16) recentApplied.removeFirst()
        recentApplied.addLast(sha256 to System.currentTimeMillis())
    }
}
