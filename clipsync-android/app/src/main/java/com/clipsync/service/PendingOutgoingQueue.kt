package com.clipsync.service

import com.clipsync.crypto.CryptoHelper.toHex
import com.clipsync.protocol.ClipFormat
import com.clipsync.protocol.ProtocolJson
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import java.io.File

@Serializable
data class QueuedClipRecord(
    val format: String,
    val mime: String,
    val dataHex: String,
    val sourceFilePath: String? = null,
)

data class PendingClip(
    val format: ClipFormat,
    val mime: String,
    val rawBytes: ByteArray,
    val sourceFilePath: String? = null,
)

class PendingOutgoingQueue(
    private val file: File,
    private val maxItems: Int = 5,
) {
    private val items = ArrayDeque<PendingClip>()

    init {
        loadFromDisk()
    }

    @Synchronized
    fun enqueue(
        format: ClipFormat,
        mime: String,
        rawBytes: ByteArray,
        sourceFilePath: String? = null,
    ): Boolean {
        var evicted = false
        while (items.size >= maxItems) {
            items.removeFirst()
            evicted = true
        }
        items.addLast(PendingClip(format, mime, rawBytes, sourceFilePath))
        saveToDisk()
        return evicted
    }

    @Synchronized
    fun drainAll(): List<PendingClip> {
        if (items.isEmpty()) return emptyList()
        val out = items.toList()
        items.clear()
        saveToDisk()
        return out
    }

    @Synchronized
    fun size(): Int = items.size

    private fun loadFromDisk() {
        if (!file.exists()) return
        runCatching {
            val raw = file.readText()
            val records = ProtocolJson.decodeFromString(
                ListSerializer(QueuedClipRecord.serializer()),
                raw,
            )
            for (rec in records.takeLast(maxItems)) {
                val fmt = ClipFormat.valueOf(rec.format)
                items.addLast(
                    PendingClip(
                        format = fmt,
                        mime = rec.mime,
                        rawBytes = hexToBytes(rec.dataHex),
                        sourceFilePath = rec.sourceFilePath,
                    ),
                )
            }
        }
    }

    private fun saveToDisk() {
        runCatching {
            file.parentFile?.mkdirs()
            val records = items.map {
                QueuedClipRecord(
                    format = it.format.name,
                    mime = it.mime,
                    dataHex = it.rawBytes.toHex(),
                    sourceFilePath = it.sourceFilePath,
                )
            }
            val json = ProtocolJson.encodeToString(
                ListSerializer(QueuedClipRecord.serializer()),
                records,
            )
            file.writeText(json)
        }
    }

    companion object {
        private fun hexToBytes(hex: String): ByteArray {
            val clean = hex.trim()
            val out = ByteArray(clean.length / 2)
            for (i in out.indices) {
                out[i] = clean.substring(i * 2, i * 2 + 2).toInt(16).toByte()
            }
            return out
        }
    }
}
