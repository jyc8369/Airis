package kr.airis.core

import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/** The push state Settings shows, in the order it is decided. */
enum class PushState(val label: String) {
    AVAILABLE("Available"),
    NO_SERVER("No server set"),
    NO_APP_CONFIG("App config file missing"),
    NO_PERMISSION("Permission denied"),
}

/** GET /v1/push: which push channels the server is set up for. */
data class PushCapabilities(val fcm: Boolean, val apns: Boolean)

/** A device token as the server knows it: the server address it was sent to and the token. */
data class PushRegistration(val server: String, val token: String)

/** What to undo at the old server and what to send to the current one. */
data class PushPlan(val unregister: PushRegistration?, val register: PushRegistration?)

const val PUSH_PLATFORM_FCM = "fcm"

/** Body of POST and DELETE /v1/push/devices. */
fun pushDeviceBody(token: String): String =
    buildJsonObject {
        put("platform", PUSH_PLATFORM_FCM)
        put("token", token)
    }.toString()

fun parsePushCapabilities(text: String): PushCapabilities {
    val o = json.parseToJsonElement(text).jsonObject
    return PushCapabilities(
        fcm = o["fcm"]?.jsonPrimitive?.booleanOrNull == true,
        apns = o["apns"]?.jsonPrimitive?.booleanOrNull == true,
    )
}

/**
 * Decides the push state. The app's Firebase config comes first, then the server; a server that did
 * not answer GET /v1/push counts as not set up.
 */
fun pushState(appConfigured: Boolean, serverAddressSet: Boolean, serverFcm: Boolean, permitted: Boolean): PushState = when {
    !appConfigured -> PushState.NO_APP_CONFIG
    !serverAddressSet || !serverFcm -> PushState.NO_SERVER
    !permitted -> PushState.NO_PERMISSION
    else -> PushState.AVAILABLE
}

/**
 * Registration after a change: [current] is what the server at the old address holds. When the
 * address or the token differs, the old registration is removed and the new one is sent. A missing
 * [server] or [token] means nothing is registered.
 */
fun pushPlan(current: PushRegistration?, server: String?, token: String?): PushPlan {
    val wanted = if (server != null && token != null) PushRegistration(server, token) else null
    if (current == wanted) return PushPlan(unregister = null, register = null)
    return PushPlan(unregister = current, register = wanted)
}

/** The conversation a push refers to, from its data payload; null when there is none. */
fun pushConversation(data: Map<String, String>): Long? = data["conversation"]?.toLongOrNull()
