package com.syncflow.app

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import com.syncflow.engine.loadPeerCredentials
import org.json.JSONObject
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

data class PeerToken(val deviceId: String, val token: String, val serverName: String)

/** Pairing tokens, encrypted with a key that never leaves the Android Keystore. */
class TokenStore(context: Context) {
    private val prefs = context.getSharedPreferences("tokens", Context.MODE_PRIVATE)
    private val filesDir = context.filesDir

    fun save(host: String, port: Int, token: PeerToken) {
        val plain = JSONObject()
            .put("deviceId", token.deviceId)
            .put("token", token.token)
            .put("serverName", token.serverName)
            .toString()
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val sealed = cipher.iv + cipher.doFinal(plain.toByteArray())
        prefs.edit().putString("$host:$port", Base64.encodeToString(sealed, Base64.NO_WRAP)).apply()
    }

    /** Null when the computer was never paired or the key is gone. */
    fun load(host: String, port: Int): PeerToken? {
        val stored = prefs.getString("$host:$port", null) ?: return null
        return runCatching {
            val sealed = Base64.decode(stored, Base64.NO_WRAP)
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, sealed, 0, IV_BYTES))
            val json = JSONObject(String(cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)))
            PeerToken(
                json.getString("deviceId"),
                json.getString("token"),
                json.getString("serverName"),
            )
        }.getOrNull()
    }

    fun remove(host: String, port: Int) {
        prefs.edit().remove("$host:$port").apply()
    }

    /** Moves tokens saved as plain text by earlier builds, then deletes that file. */
    fun migrate(peers: List<Peer>) {
        val plainText = File(filesDir, "peers.json")
        if (!plainText.isFile) return
        runCatching {
            peers.forEach { peer ->
                val old = loadPeerCredentials(filesDir.path, peer.host, peer.port.toUShort())
                if (old != null && old.token.isNotEmpty()) {
                    save(peer.host, peer.port, PeerToken(old.deviceId, old.token, old.serverName))
                }
            }
            plainText.delete()
        }
    }

    private fun key(): SecretKey {
        val store = KeyStore.getInstance(PROVIDER).apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
        generator.init(
            KeyGenParameterSpec.Builder(
                ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .build(),
        )
        return generator.generateKey()
    }

    private companion object {
        const val PROVIDER = "AndroidKeyStore"
        const val ALIAS = "syncflow-tokens"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val IV_BYTES = 12
    }
}
