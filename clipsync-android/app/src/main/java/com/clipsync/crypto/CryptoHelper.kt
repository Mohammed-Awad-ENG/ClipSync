package com.clipsync.crypto

import org.bouncycastle.crypto.agreement.X25519Agreement
import org.bouncycastle.crypto.digests.SHA256Digest
import org.bouncycastle.crypto.generators.HKDFBytesGenerator
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.params.Ed25519PublicKeyParameters
import org.bouncycastle.crypto.params.HKDFParameters
import org.bouncycastle.crypto.params.X25519PrivateKeyParameters
import org.bouncycastle.crypto.params.X25519PublicKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

data class DerivedKeys(
    val ed25519Seed: ByteArray,
    val roomPk: ByteArray,
    val roomId: ByteArray,
    val clipEncKey: ByteArray,
    val lanToken: ByteArray,
)

object CryptoHelper {
    private val INFO_ROOM_ED25519 = "clipsync/v1/room-ed25519".toByteArray(Charsets.UTF_8)
    private val INFO_CLIP_ENC = "clipsync/v1/clip-aes-256-gcm".toByteArray(Charsets.UTF_8)
    private val INFO_LAN_TOKEN = "clipsync/v1/lan-token".toByteArray(Charsets.UTF_8)
    private val INFO_SAS = "clipsync/v1/sas".toByteArray(Charsets.UTF_8)
    private val INFO_PAIR_KEY = "clipsync/v1/pair-key".toByteArray(Charsets.UTF_8)
    private val AUTH_DOMAIN = "clipsync/v1/auth".toByteArray(Charsets.UTF_8)
    private val DEVICE_ID_DOMAIN = "clipsync/v1/device-id".toByteArray(Charsets.UTF_8)
    private val DEVICE_AUTH_DOMAIN = "clipsync/v1/device-auth".toByteArray(Charsets.UTF_8)

    private val secureRandom = SecureRandom()

    fun hkdfExpand(ikm: ByteArray, info: ByteArray, outLen: Int): ByteArray {
        val hkdf = HKDFBytesGenerator(SHA256Digest())
        hkdf.init(HKDFParameters(ikm, null, info))
        val out = ByteArray(outLen)
        hkdf.generateBytes(out, 0, outLen)
        return out
    }

    fun deriveKeys(masterKey: ByteArray): DerivedKeys {
        require(masterKey.size == 32) { "masterKey must be 32 bytes" }
        val edSeed = hkdfExpand(masterKey, INFO_ROOM_ED25519, 32)
        val priv = Ed25519PrivateKeyParameters(edSeed, 0)
        val roomPk = priv.generatePublicKey().encoded
        val roomId = sha256(roomPk)
        val clipEncKey = hkdfExpand(masterKey, INFO_CLIP_ENC, 32)
        val lanToken = hkdfExpand(masterKey, INFO_LAN_TOKEN, 32)
        return DerivedKeys(
            ed25519Seed = edSeed,
            roomPk = roomPk,
            roomId = roomId,
            clipEncKey = clipEncKey,
            lanToken = lanToken,
        )
    }

    fun signAuthChallenge(edSeed: ByteArray, nonce: ByteArray, deviceId: ByteArray): ByteArray {
        val priv = Ed25519PrivateKeyParameters(edSeed, 0)
        val signer = Ed25519Signer()
        signer.init(true, priv)
        signer.update(AUTH_DOMAIN, 0, AUTH_DOMAIN.size)
        signer.update(nonce, 0, nonce.size)
        signer.update(deviceId, 0, deviceId.size)
        return signer.generateSignature()
    }

    fun devicePublicKey(deviceSeed: ByteArray): ByteArray {
        val priv = Ed25519PrivateKeyParameters(deviceSeed, 0)
        return priv.generatePublicKey().encoded
    }

    fun deriveDeviceId(devicePk: ByteArray): ByteArray {
        val md = MessageDigest.getInstance("SHA-256")
        md.update(DEVICE_ID_DOMAIN)
        md.update(devicePk)
        return md.digest().copyOfRange(0, 16)
    }

    fun signDeviceAuth(deviceSeed: ByteArray, nonce: ByteArray, roomId: ByteArray): ByteArray {
        val priv = Ed25519PrivateKeyParameters(deviceSeed, 0)
        val signer = Ed25519Signer()
        signer.init(true, priv)
        signer.update(DEVICE_AUTH_DOMAIN, 0, DEVICE_AUTH_DOMAIN.size)
        signer.update(nonce, 0, nonce.size)
        signer.update(roomId, 0, roomId.size)
        return signer.generateSignature()
    }

    fun verifyAuthChallenge(
        roomPk: ByteArray,
        nonce: ByteArray,
        deviceId: ByteArray,
        sig: ByteArray,
    ): Boolean {
        val pub = Ed25519PublicKeyParameters(roomPk, 0)
        val verifier = Ed25519Signer()
        verifier.init(false, pub)
        verifier.update(AUTH_DOMAIN, 0, AUTH_DOMAIN.size)
        verifier.update(nonce, 0, nonce.size)
        verifier.update(deviceId, 0, deviceId.size)
        return verifier.verifySignature(sig)
    }

    fun encryptAead(
        key: ByteArray,
        aad: ByteArray,
        nonce: ByteArray,
        plaintext: ByteArray,
    ): ByteArray {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce))
        cipher.updateAAD(aad)
        return cipher.doFinal(plaintext)
    }

    fun decryptAead(
        key: ByteArray,
        aad: ByteArray,
        nonce: ByteArray,
        ciphertext: ByteArray,
    ): ByteArray {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce))
        cipher.updateAAD(aad)
        return cipher.doFinal(ciphertext)
    }

    fun generateX25519KeyPair(): Pair<ByteArray, ByteArray> {
        val priv = X25519PrivateKeyParameters(secureRandom)
        val pub = priv.generatePublicKey()
        return priv.encoded to pub.encoded
    }

    fun x25519PublicFromPrivate(privBytes: ByteArray): ByteArray {
        return X25519PrivateKeyParameters(privBytes, 0).generatePublicKey().encoded
    }

    fun x25519SharedSecret(privBytes: ByteArray, peerPubBytes: ByteArray): ByteArray {
        val priv = X25519PrivateKeyParameters(privBytes, 0)
        val pub = X25519PublicKeyParameters(peerPubBytes, 0)
        val agreement = X25519Agreement()
        agreement.init(priv)
        val out = ByteArray(agreement.agreementSize)
        agreement.calculateAgreement(pub, out, 0)
        return out
    }

    private fun orderedPks(pkA: ByteArray, pkB: ByteArray): Pair<ByteArray, ByteArray> {
        for (i in pkA.indices) {
            val a = pkA[i].toInt() and 0xFF
            val b = pkB[i].toInt() and 0xFF
            if (a < b) return pkA to pkB
            if (a > b) return pkB to pkA
        }
        return pkA to pkB
    }

    fun computeSas(sharedSecret: ByteArray, pkA: ByteArray, pkB: ByteArray): String {
        val (minPk, maxPk) = orderedPks(pkA, pkB)
        val info = INFO_SAS + minPk + maxPk
        val out = hkdfExpand(sharedSecret, info, 4)
        val unsigned = ByteBuffer.wrap(out).int.toLong() and 0xFFFFFFFFL
        val code = (unsigned % 1_000_000L).toInt()
        return String.format("%06d", code)
    }

    fun derivePairingKey(sharedSecret: ByteArray, pkA: ByteArray, pkB: ByteArray): ByteArray {
        val (minPk, maxPk) = orderedPks(pkA, pkB)
        return hkdfExpand(sharedSecret, INFO_PAIR_KEY + minPk + maxPk, 32)
    }

    fun randomBytes(len: Int): ByteArray = ByteArray(len).also { secureRandom.nextBytes(it) }

    fun sha256(data: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(data)

    fun sha256Hex(data: ByteArray): String = sha256(data).toHex()

    fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it) }

    fun String.hexToBytes(): ByteArray {
        require(length % 2 == 0) { "Hex string must have even length" }
        return ByteArray(length / 2) { i ->
            substring(i * 2, i * 2 + 2).toInt(16).toByte()
        }
    }
}
