package kr.airis.app

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kr.airis.core.ServerAddress

/** The token, encrypted with a key that never leaves the Android Keystore. */
private class TokenVault(context: Context) {
    // noBackupFilesDir is excluded from every backup and device transfer.
    private val file = File(context.noBackupFilesDir, "token.bin")

    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply {
            init(
                KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build(),
            )
        }.generateKey()
    }

    fun read(): String? = runCatching {
        val data = file.readBytes()
        val iv = data.copyOfRange(1, 1 + data[0])
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, iv))
        cipher.doFinal(data, 1 + iv.size, data.size - 1 - iv.size).decodeToString()
    }.getOrNull()

    fun write(token: String) {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val out = byteArrayOf(cipher.iv.size.toByte()) + cipher.iv + cipher.doFinal(token.toByteArray())
        file.writeBytes(out)
    }

    private companion object { const val ALIAS = "airis-token" }
}

class Settings(context: Context) {
    private val prefs = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
    private val vault = TokenVault(context)

    val address: String get() = prefs.getString("address", null) ?: ServerAddress.DEFAULT
    val alwaysConnected: Boolean get() = prefs.getBoolean("always", false)
    fun token(): String? = vault.read()?.takeIf { it.isNotEmpty() }

    /** A null token keeps the stored one. */
    fun saveServer(address: String, token: String?) {
        if (token != null) vault.write(token)
        prefs.edit().putString("address", address).apply()
    }

    fun setAlwaysConnected(on: Boolean) = prefs.edit().putBoolean("always", on).apply()
}
