package com.clipsync.net

import com.clipsync.crypto.CryptoHelper
import com.clipsync.crypto.CryptoHelper.hexToBytes
import com.clipsync.crypto.CryptoHelper.toHex
import com.clipsync.crypto.DerivedKeys
import com.clipsync.protocol.AuthResponseEnvelope
import com.clipsync.protocol.ForwardFrame
import com.clipsync.protocol.OuterControlEnvelope
import com.clipsync.protocol.PairControlEnvelope
import com.clipsync.protocol.ProtocolJson
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import timber.log.Timber
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager
import kotlin.random.Random

enum class ConnectionState {
    DISABLED,
    CONNECTING,
    CONNECTED_RELAY,
    CONNECTED_LAN,
    RECONNECTING,
}

class WebSocketManager(private val scope: CoroutineScope) {
    private val relayClient = OkHttpClient.Builder()
        .pingInterval(15, TimeUnit.SECONDS)
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(0, TimeUnit.MILLISECONDS)
        .build()

    private val _connectionState = MutableStateFlow(ConnectionState.DISABLED)
    val connectionState: StateFlow<ConnectionState> = _connectionState.asStateFlow()

    private val _incomingFrames = MutableSharedFlow<ForwardFrame>(extraBufferCapacity = 64)
    val incomingFrames: SharedFlow<ForwardFrame> = _incomingFrames.asSharedFlow()

    private var relayWs: WebSocket? = null
    private var lanWs: WebSocket? = null
    @Volatile
    private var relayReady: Boolean = false
    @Volatile
    private var lanReady: Boolean = false
    private var relayLoopJob: Job? = null
    private var lanLoopJob: Job? = null

    @Volatile
    private var activeKeys: DerivedKeys? = null
    @Volatile
    private var activeDeviceId: ByteArray? = null

    fun startRelay(relayUrl: String, keys: DerivedKeys, deviceId: ByteArray, deviceSeed: ByteArray) {
        stopRelay()
        if (!isAllowedRelayUrl(relayUrl)) {
            Timber.w("Refusing insecure ws:// relay URL for non-LAN host: %s", relayUrl)
            return
        }
        activeKeys = keys
        activeDeviceId = deviceId
        _connectionState.value = ConnectionState.CONNECTING

        relayLoopJob = scope.launch(Dispatchers.IO) {
            var backoffMs = 1_000L
            while (isActive) {
                var authenticated = false
                val done = kotlinx.coroutines.CompletableDeferred<Unit>()
                val request = Request.Builder().url(relayUrl).build()

                val ws = relayClient.newWebSocket(
                    request,
                    object : WebSocketListener() {
                        override fun onMessage(webSocket: WebSocket, text: String) {
                            val env = runCatching {
                                ProtocolJson.decodeFromString(OuterControlEnvelope.serializer(), text)
                            }.getOrNull() ?: return

                            when (env.op) {
                                "auth_challenge" -> {
                                    val nonceHex = env.nonce ?: return
                                    val nonceBytes = nonceHex.hexToBytes()
                                    val sig = CryptoHelper.signAuthChallenge(
                                        keys.ed25519Seed,
                                        nonceBytes,
                                        deviceId,
                                    )
                                    val devicePkHex = CryptoHelper.devicePublicKey(deviceSeed).toHex()
                                    val deviceSigHex = CryptoHelper.signDeviceAuth(deviceSeed, nonceBytes, keys.roomId).toHex()
                                    val resp = AuthResponseEnvelope(
                                        roomId = keys.roomId.toHex(),
                                        roomPk = keys.roomPk.toHex(),
                                        deviceId = deviceId.toHex(),
                                        sig = sig.toHex(),
                                        devicePk = devicePkHex,
                                        deviceSig = deviceSigHex,
                                    )
                                    webSocket.send(ProtocolJson.encodeToString(AuthResponseEnvelope.serializer(), resp))
                                }
                                "auth_ok" -> {
                                    authenticated = true
                                    relayReady = true
                                    backoffMs = 1_000L
                                    if (lanWs == null) {
                                        _connectionState.value = ConnectionState.CONNECTED_RELAY
                                    }
                                    Timber.i("Connected to ClipSync relay")
                                }
                                "auth_err" -> {
                                    Timber.e("Relay auth error: %s %s", env.code, env.message)
                                    webSocket.close(1008, "auth_err")
                                }
                            }
                        }

                        override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                            runCatching { ForwardFrame.decode(bytes.toByteArray()) }
                                .onSuccess { _incomingFrames.tryEmit(it) }
                        }

                        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                            webSocket.close(1000, null)
                            done.complete(Unit)
                        }

                        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                            Timber.w(t, "Relay WS failure")
                            done.complete(Unit)
                        }
                    },
                )
                relayWs = ws
                done.await()
                relayReady = false
                relayWs = null

                if (!isActive) break
                if (lanWs == null) {
                    _connectionState.value = ConnectionState.RECONNECTING
                }
                val jitter = Random.nextLong(0, 500)
                delay(backoffMs + jitter)
                backoffMs = (backoffMs * 2).coerceAtMost(30_000L)
                if (authenticated) backoffMs = 1_000L
            }
        }
    }

    fun connectLan(peer: DiscoveredLanPeer, keys: DerivedKeys, deviceId: ByteArray, deviceSeed: ByteArray) {
        stopLan()
        val fpPrefix = peer.certFpPrefix ?: return
        val client = buildPinnedLanClient(fpPrefix)
        val url = "wss://${peer.host}:${peer.port}/ws"

        if (_connectionState.value == ConnectionState.DISABLED) {
            _connectionState.value = ConnectionState.CONNECTING
        }

        lanLoopJob = scope.launch(Dispatchers.IO) {
            var backoffMs = 2_000L
            while (isActive) {
                var authenticated = false
                val done = kotlinx.coroutines.CompletableDeferred<Unit>()
                val ws = client.newWebSocket(
                    Request.Builder().url(url).build(),
                    object : WebSocketListener() {
                        override fun onMessage(webSocket: WebSocket, text: String) {
                            val env = runCatching {
                                ProtocolJson.decodeFromString(OuterControlEnvelope.serializer(), text)
                            }.getOrNull() ?: return
                            when (env.op) {
                                "auth_challenge" -> {
                                    val nonceHex = env.nonce ?: return
                                    val nonceBytes = nonceHex.hexToBytes()
                                    val sig = CryptoHelper.signAuthChallenge(
                                        keys.ed25519Seed,
                                        nonceBytes,
                                        deviceId,
                                    )
                                    val devicePkHex = CryptoHelper.devicePublicKey(deviceSeed).toHex()
                                    val deviceSigHex = CryptoHelper.signDeviceAuth(deviceSeed, nonceBytes, keys.roomId).toHex()
                                    val resp = AuthResponseEnvelope(
                                        roomId = keys.roomId.toHex(),
                                        roomPk = keys.roomPk.toHex(),
                                        deviceId = deviceId.toHex(),
                                        sig = sig.toHex(),
                                        devicePk = devicePkHex,
                                        deviceSig = deviceSigHex,
                                    )
                                    webSocket.send(ProtocolJson.encodeToString(AuthResponseEnvelope.serializer(), resp))
                                }
                                "auth_ok" -> {
                                    authenticated = true
                                    lanReady = true
                                    backoffMs = 2_000L
                                    _connectionState.value = ConnectionState.CONNECTED_LAN
                                    Timber.i("Connected directly over LAN to %s", peer.name)
                                }
                            }
                        }

                        override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                            runCatching { ForwardFrame.decode(bytes.toByteArray()) }
                                .onSuccess { _incomingFrames.tryEmit(it) }
                        }

                        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                            webSocket.close(1000, null)
                            done.complete(Unit)
                        }

                        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                            Timber.w(t, "LAN WS failure (%s)", url)
                            done.complete(Unit)
                        }
                    },
                )
                lanWs = ws
                done.await()
                lanReady = false
                lanWs = null
                if (!isActive) break
                if (_connectionState.value == ConnectionState.CONNECTED_LAN) {
                    _connectionState.value = if (relayWs != null) ConnectionState.CONNECTED_RELAY else ConnectionState.RECONNECTING
                }
                delay(backoffMs)
                backoffMs = if (authenticated) 2_000L else (backoffMs * 2).coerceAtMost(10_000L)
            }
        }
    }

    fun sendFrame(frame: ForwardFrame): Boolean {
        val bytes = runCatching { frame.encode().toByteString() }
            .onFailure { Timber.w(it, "Failed to encode frame") }
            .getOrNull() ?: return false
        val lan = if (lanReady) lanWs else null
        if (lan != null && lan.send(bytes)) {
            return true
        }
        val relay = if (relayReady) relayWs else null
        return relay?.send(bytes) == true
    }

    fun stopLan() {
        lanLoopJob?.cancel()
        lanLoopJob = null
        lanReady = false
        lanWs?.close(1000, "disabled")
        lanWs = null
    }

    fun stopRelay() {
        relayLoopJob?.cancel()
        relayLoopJob = null
        relayReady = false
        relayWs?.close(1000, "disabled")
        relayWs = null
    }

    fun stopAll() {
        stopLan()
        stopRelay()
        _connectionState.value = ConnectionState.DISABLED
    }

    private fun isAllowedRelayUrl(url: String): Boolean = isAllowedRelayUrlStatic(url)

    companion object {
        fun isAllowedRelayUrlStatic(url: String): Boolean {
            if (url.startsWith("wss://", ignoreCase = true)) return true
            if (!url.startsWith("ws://", ignoreCase = true)) return false
            val host = url.removePrefix("ws://").substringBefore('/').substringBefore(':').lowercase()
            if (host == "localhost" ||
                host == "127.0.0.1" ||
                host == "10.0.2.2" ||
                host == "::1" ||
                host.endsWith(".local") ||
                host.startsWith("192.168.") ||
                host.startsWith("10.")
            ) {
                return true
            }
            val parts = host.split('.')
            if (parts.size == 4 && parts[0] == "172") {
                val second = parts[1].toIntOrNull()
                if (second != null && second in 16..31) return true
            }
            return false
        }
    }

    private fun buildPinnedLanClient(expectedFpPrefix: String): OkHttpClient {
        val trustManager = object : X509TrustManager {
            override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {}
            override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
                val leaf = chain?.firstOrNull() ?: throw CertificateException("Empty cert chain")
                val actualFp = CryptoHelper.sha256Hex(leaf.encoded)
                if (expectedFpPrefix.length != 64 || !actualFp.equals(expectedFpPrefix, ignoreCase = true)) {
                    throw CertificateException("LAN cert fingerprint mismatch")
                }
            }

            override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
        }
        val sslContext = SSLContext.getInstance("TLS").apply {
            init(null, arrayOf(trustManager), SecureRandom())
        }
        return OkHttpClient.Builder()
            .sslSocketFactory(sslContext.socketFactory, trustManager)
            .hostnameVerifier { _, _ -> true }
            .pingInterval(15, TimeUnit.SECONDS)
            .connectTimeout(5, TimeUnit.SECONDS)
            .build()
    }

    fun pairWithCode(
        relayWsUrl: String,
        code: String,
        deviceName: String,
        onSasReady: (sas: String) -> Unit,
        onMasterKeyReceived: (ByteArray) -> Unit,
        onError: (String) -> Unit,
    ): WebSocket {
        val pairUrl = relayWsUrl.trimEnd('/').removeSuffix("/ws") + "/pair"
        if (!isAllowedRelayUrl(relayWsUrl)) {
            onError("Insecure ws:// is only allowed for local LAN relays")
            return relayClient.newWebSocket(
                Request.Builder().url("wss://127.0.0.1:0/pair").build(),
                object : WebSocketListener() {},
            ).also { it.cancel() }
        }
        val (priv, pub) = CryptoHelper.generateX25519KeyPair()
        val pubCommit = CryptoHelper.sha256Hex(pub)
        var peerCommit: String? = null
        var pairingKey: ByteArray? = null

        return relayClient.newWebSocket(
            Request.Builder().url(pairUrl).build(),
            object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) {
                    val join = PairControlEnvelope(
                        op = "join_session",
                        code = code,
                        pkCommit = pubCommit,
                        deviceName = deviceName,
                    )
                    webSocket.send(ProtocolJson.encodeToString(PairControlEnvelope.serializer(), join))
                }

                override fun onMessage(webSocket: WebSocket, text: String) {
                    val env = runCatching {
                        ProtocolJson.decodeFromString(PairControlEnvelope.serializer(), text)
                    }.getOrNull() ?: return

                    when (env.op) {
                        "peer_joined" -> {
                            peerCommit = env.pkCommit ?: return
                            val reveal = PairControlEnvelope(
                                op = "reveal_pk",
                                pk = pub.toHex(),
                            )
                            webSocket.send(ProtocolJson.encodeToString(PairControlEnvelope.serializer(), reveal))
                        }
                        "reveal_pk" -> {
                            val expectedCommit = peerCommit ?: return
                            val peerPk = env.pk?.hexToBytes() ?: return
                            if (!CryptoHelper.sha256Hex(peerPk).equals(expectedCommit, ignoreCase = true)) {
                                onError("Pairing commitment mismatch")
                                webSocket.close(1008, "commit_mismatch")
                                return
                            }
                            val shared = CryptoHelper.x25519SharedSecret(priv, peerPk)
                            pairingKey = CryptoHelper.derivePairingKey(shared, pub, peerPk)
                            val sas = CryptoHelper.computeSas(shared, pub, peerPk)
                            onSasReady(sas)
                        }
                        "key_transfer" -> {
                            val key = pairingKey ?: return
                            val nonce = env.nonce?.hexToBytes() ?: return
                            val ct = env.ciphertext?.hexToBytes() ?: return
                            runCatching {
                                CryptoHelper.decryptAead(
                                    key,
                                    "clipsync/v1/key-transfer".toByteArray(Charsets.UTF_8),
                                    nonce,
                                    ct,
                                )
                            }.onSuccess { masterKey ->
                                onMasterKeyReceived(masterKey)
                                webSocket.close(1000, "paired")
                            }.onFailure {
                                onError("Key decryption failed")
                            }
                        }
                        "pair_error" -> {
                            onError(env.message ?: "Pairing error")
                            webSocket.close(1000, "error")
                        }
                    }
                }

                override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                    onError(t.message ?: "Connection failed")
                }
            },
        )
    }
}
