package kr.airis.app

import android.content.Context
import java.io.File
import kr.airis.core.PushRegistration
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

    /** When the update server was last asked (epoch millis), to keep checks to about once an hour. */
    var lastUpdateCheck: Long?
        get() = prefs.getLong("last_update_check", -1L).takeIf { it >= 0 }
        set(value) {
            prefs.edit().apply {
                if (value == null) remove("last_update_check") else putLong("last_update_check", value)
            }.apply()
        }

    /** The token and server address the server last accepted; null when none is registered. */
    var pushRegistration: PushRegistration?
        get() {
            val server = prefs.getString("push_server", null) ?: return null
            val token = prefs.getString("push_token", null) ?: return null
            return PushRegistration(server, token)
        }
        set(value) {
            prefs.edit().apply {
                if (value == null) {
                    remove("push_server")
                    remove("push_token")
                } else {
                    putString("push_server", value.server)
                    putString("push_token", value.token)
                }
            }.apply()
        }
}
