package com.deskstream.data.signaling

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

data class AndroidDeviceIdentity(
    val deviceId: String,
    val authToken: String,
    val deviceName: String,
)

class DeviceIdentityManager(private val context: Context) {
    private val prefs = context.getSharedPreferences("deskstream_secure_identity", Context.MODE_PRIVATE)
    private val keyAlias = "deskstream_identity_aes_key"

    fun loadOrCreateIdentity(): Result<AndroidDeviceIdentity> = runCatching {
        val deviceId = prefs.getString("device_id", null) ?: run {
            val id = (100_000_000 + SecureRandom().nextInt(900_000_000)).toString()
            prefs.edit().putString("device_id", id).apply()
            id
        }
        val deviceName = prefs.getString("device_name", null) ?: run {
            val name = "${Build.MANUFACTURER} ${Build.MODEL}".trim()
            prefs.edit().putString("device_name", name).apply()
            name
        }
        val encryptedB64 = prefs.getString("auth_token_enc", null)
        val ivB64 = prefs.getString("auth_token_iv", null)

        val authToken = if (encryptedB64 != null && ivB64 != null) {
            decryptToken(encryptedB64, ivB64)
        } else {
            val rawBytes = ByteArray(32)
            SecureRandom().nextBytes(rawBytes)
            val token = rawBytes.joinToString("") { "%02x".format(it) }
            val (enc, iv) = encryptToken(token)
            prefs.edit()
                .putString("auth_token_enc", enc)
                .putString("auth_token_iv", iv)
                .apply()
            token
        }

        require(authToken.length >= 32) { "Stored authentication token is invalid" }
        AndroidDeviceIdentity(deviceId = deviceId, authToken = authToken, deviceName = deviceName)
    }

    private fun getOrCreateKey(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(keyAlias, null) as? SecretKey)?.let { return it }

        val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        val spec = KeyGenParameterSpec.Builder(
            keyAlias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        keyGen.init(spec)
        return keyGen.generateKey()
    }

    private fun encryptToken(token: String): Pair<String, String> {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey())
        val cipherBytes = cipher.doFinal(token.toByteArray(Charsets.UTF_8))
        return Base64.encodeToString(cipherBytes, Base64.NO_WRAP) to
            Base64.encodeToString(cipher.iv, Base64.NO_WRAP)
    }

    private fun decryptToken(encB64: String, ivB64: String): String {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        val spec = GCMParameterSpec(128, Base64.decode(ivB64, Base64.NO_WRAP))
        cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), spec)
        val plain = cipher.doFinal(Base64.decode(encB64, Base64.NO_WRAP))
        return String(plain, Charsets.UTF_8)
    }
}
