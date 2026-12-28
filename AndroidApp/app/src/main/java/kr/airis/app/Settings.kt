package kr.airis.app

import android.content.Context
import java.io.File
import kr.airis.core.ServerAddress

class Settings(context: Context) {
    private val prefs = context.getSharedPreferences("settings", Context.MODE_PRIVATE)

    init {
        // Versions before 0.2.0 kept a token here. It is no longer used, so remove it.
        File(context.noBackupFilesDir, "token.bin").delete()
    }

    val address: String get() = prefs.getString("address", null) ?: ServerAddress.DEFAULT
    val alwaysConnected: Boolean get() = prefs.getBoolean("always", false)

    fun saveServer(address: String) {
        prefs.edit().putString("address", address).apply()
    }

    fun setAlwaysConnected(on: Boolean) = prefs.edit().putBoolean("always", on).apply()
}
