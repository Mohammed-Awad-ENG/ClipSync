package com.clipsync.storage

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey
import com.clipsync.crypto.CryptoHelper
import com.clipsync.crypto.CryptoHelper.hexToBytes
import com.clipsync.crypto.CryptoHelper.toHex
import com.clipsync.net.DiscoveredLanPeer
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

enum class ThemeMode {
    SYSTEM,
    LIGHT,
    DARK,
}

class ClipSyncPrefs(context: Context) {
    private val masterKey = MasterKey.Builder(context)
        .setKeyScheme(MasterKey.KeyScheme.AES256_GCM)
        .build()

    private val prefs: SharedPreferences = EncryptedSharedPreferences.create(
        context,
        "clipsync_secure_prefs",
        masterKey,
        EncryptedSharedPreferences.PrefKeyEncryptionScheme.AES256_SIV,
        EncryptedSharedPreferences.PrefValueEncryptionScheme.AES256_GCM,
    )

    private val _syncEnabledFlow = MutableStateFlow(isSyncEnabled())
    val syncEnabledFlow: StateFlow<Boolean> = _syncEnabledFlow.asStateFlow()

    private val _themeModeFlow = MutableStateFlow(getThemeMode())
    val themeModeFlow: StateFlow<ThemeMode> = _themeModeFlow.asStateFlow()

    fun getOrCreateDeviceKeySeed(): ByteArray {
        val existing = prefs.getString(KEY_DEVICE_KEY_SEED, null)
        if (existing != null && existing.length == 64) {
            return existing.hexToBytes()
        }
        val seed = CryptoHelper.randomBytes(32)
        val pk = CryptoHelper.devicePublicKey(seed)
        val derivedId = CryptoHelper.deriveDeviceId(pk)
        prefs.edit()
            .putString(KEY_DEVICE_KEY_SEED, seed.toHex())
            .putString(KEY_DEVICE_ID, derivedId.toHex())
            .apply()
        return seed
    }

    fun getOrCreateDeviceId(): ByteArray {
        val seed = getOrCreateDeviceKeySeed()
        val pk = CryptoHelper.devicePublicKey(seed)
        val derived = CryptoHelper.deriveDeviceId(pk)
        val existing = prefs.getString(KEY_DEVICE_ID, null)
        if (existing != derived.toHex()) {
            prefs.edit().putString(KEY_DEVICE_ID, derived.toHex()).apply()
        }
        return derived
    }

    fun getDeviceName(): String =
        prefs.getString(KEY_DEVICE_NAME, null) ?: "${Build.MANUFACTURER} ${Build.MODEL}"

    fun getRelayUrl(): String =
        prefs.getString(KEY_RELAY_URL, null) ?: "wss://relay.clipsync.example/ws"

    fun setRelayUrl(url: String) {
        prefs.edit().putString(KEY_RELAY_URL, url.trim()).apply()
    }

    fun getMasterKey(): ByteArray? {
        val hex = prefs.getString(KEY_MASTER_KEY, null) ?: return null
        return hex.hexToBytes()
    }

    fun setMasterKey(key: ByteArray) {
        require(key.size == 32)
        prefs.edit().putString(KEY_MASTER_KEY, key.toHex()).apply()
    }

    fun clearPairing() {
        prefs.edit()
            .remove(KEY_MASTER_KEY)
            .remove(KEY_LAN_HOST)
            .remove(KEY_LAN_PORT)
            .remove(KEY_LAN_FP)
            .remove(KEY_PEER_NAME)
            .apply()
    }

    fun setPeerDeviceName(name: String?) {
        if (name.isNullOrBlank()) {
            prefs.edit().remove(KEY_PEER_NAME).apply()
        } else {
            prefs.edit().putString(KEY_PEER_NAME, name.trim()).apply()
        }
    }

    fun getPeerDeviceName(): String? = prefs.getString(KEY_PEER_NAME, null)

    fun getThemeMode(): ThemeMode {
        val raw = prefs.getString(KEY_THEME_MODE, ThemeMode.SYSTEM.name)
        return runCatching { ThemeMode.valueOf(raw ?: ThemeMode.SYSTEM.name) }
            .getOrDefault(ThemeMode.SYSTEM)
    }

    fun setThemeMode(mode: ThemeMode) {
        prefs.edit().putString(KEY_THEME_MODE, mode.name).apply()
        _themeModeFlow.value = mode
    }

    fun setLanHint(host: String?, port: Int?, certFp: String?) {
        val ed = prefs.edit()
        if (host != null && port != null && certFp != null) {
            ed.putString(KEY_LAN_HOST, host)
                .putInt(KEY_LAN_PORT, port)
                .putString(KEY_LAN_FP, certFp)
        } else {
            ed.remove(KEY_LAN_HOST).remove(KEY_LAN_PORT).remove(KEY_LAN_FP)
        }
        ed.apply()
    }

    fun getLanHint(): DiscoveredLanPeer? {
        val host = prefs.getString(KEY_LAN_HOST, null) ?: return null
        val port = prefs.getInt(KEY_LAN_PORT, -1)
        val fp = prefs.getString(KEY_LAN_FP, null) ?: return null
        if (port <= 0) return null
        return DiscoveredLanPeer(
            name = "Saved Laptop",
            host = host,
            port = port,
            roomPrefix = null,
            certFpPrefix = fp,
        )
    }

    fun isPaired(): Boolean = getMasterKey() != null

    fun isSyncEnabled(): Boolean = prefs.getBoolean(KEY_SYNC_ENABLED, true)

    fun setSyncEnabled(enabled: Boolean) {
        prefs.edit().putBoolean(KEY_SYNC_ENABLED, enabled).apply()
        _syncEnabledFlow.value = enabled
    }

    fun isWifiOnly(): Boolean = prefs.getBoolean(KEY_WIFI_ONLY, false)

    fun setWifiOnly(wifiOnly: Boolean) {
        prefs.edit().putBoolean(KEY_WIFI_ONLY, wifiOnly).apply()
    }

    fun isAutoStartOnBoot(): Boolean = prefs.getBoolean(KEY_AUTO_START_BOOT, true)

    fun setAutoStartOnBoot(enabled: Boolean) {
        prefs.edit().putBoolean(KEY_AUTO_START_BOOT, enabled).apply()
    }

    fun isSyncImages(): Boolean = prefs.getBoolean(KEY_SYNC_IMAGES, true)

    fun setSyncImages(enabled: Boolean) {
        prefs.edit().putBoolean(KEY_SYNC_IMAGES, enabled).apply()
    }

    fun isSendTextEnabled(): Boolean = prefs.getBoolean(KEY_SEND_TEXT, true)

    fun setSendTextEnabled(enabled: Boolean) {
        prefs.edit().putBoolean(KEY_SEND_TEXT, enabled).apply()
    }

    fun hasAppliedMsgId(msgId: String): Boolean {
        val raw = prefs.getString(KEY_RECENT_MSG_IDS, null) ?: return false
        return raw.split('\n').contains(msgId)
    }

    fun recordAppliedMsgId(msgId: String) {
        val list = prefs.getString(KEY_RECENT_MSG_IDS, null)
            ?.split('\n')
            ?.filter { it.isNotBlank() }
            ?.toMutableList()
            ?: mutableListOf()
        if (!list.contains(msgId)) {
            list.add(msgId)
            while (list.size > 256) list.removeAt(0)
            prefs.edit().putString(KEY_RECENT_MSG_IDS, list.joinToString("\n")).apply()
        }
    }

    fun isStaleDeviceSeq(deviceId: String, epoch: Long, seq: Long): Boolean {
        val raw = prefs.getString("${KEY_DEVICE_SEQ_PREFIX}$deviceId", null) ?: return false
        val parts = raw.split(':')
        if (parts.size != 2) return false
        val lastEpoch = parts[0].toLongOrNull() ?: return false
        val lastSeq = parts[1].toLongOrNull() ?: return false
        return epoch < lastEpoch || (epoch == lastEpoch && seq <= lastSeq)
    }

    fun recordDeviceSeq(deviceId: String, epoch: Long, seq: Long) {
        if (!isStaleDeviceSeq(deviceId, epoch, seq)) {
            prefs.edit().putString("${KEY_DEVICE_SEQ_PREFIX}$deviceId", "$epoch:$seq").apply()
        }
    }

    companion object {
        private const val KEY_MASTER_KEY = "master_key_hex"
        private const val KEY_DEVICE_ID = "device_id_hex"
        private const val KEY_DEVICE_KEY_SEED = "device_key_seed_hex"
        private const val KEY_DEVICE_NAME = "device_name"
        private const val KEY_RELAY_URL = "relay_url"
        private const val KEY_SYNC_ENABLED = "sync_enabled"
        private const val KEY_WIFI_ONLY = "wifi_only"
        private const val KEY_AUTO_START_BOOT = "auto_start_boot"
        private const val KEY_SYNC_IMAGES = "sync_images"
        private const val KEY_SEND_TEXT = "send_text_enabled"
        private const val KEY_LAN_HOST = "lan_host"
        private const val KEY_LAN_PORT = "lan_port"
        private const val KEY_LAN_FP = "lan_fp"
        private const val KEY_PEER_NAME = "peer_name"
        private const val KEY_THEME_MODE = "theme_mode"
        private const val KEY_RECENT_MSG_IDS = "recent_msg_ids"
        private const val KEY_DEVICE_SEQ_PREFIX = "device_seq_"
    }
}
