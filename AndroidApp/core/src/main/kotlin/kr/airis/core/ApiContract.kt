package kr.airis.core

/** The API contract version this app speaks. The server reports its own in GET /v1/health. */
const val API_VERSION = "0.1"

/** Server's answer to GET /v1/health. [api] is null when the server does not send the field (an old server). */
data class Health(val ok: Boolean, val version: String?, val api: String?)

/** Which side should be updated, when the two API versions say so. */
enum class ApiSide { SERVER_OLDER, APP_OLDER, UNKNOWN }

sealed interface ApiVerdict {
    data object Match : ApiVerdict
    /** [serverApi] is null when the server did not send the field. */
    data class Mismatch(val serverApi: String?, val side: ApiSide) : ApiVerdict
}

/**
 * Compares the server's API version with [appApi]. Any difference blocks the app, including a missing
 * field. The side is given only when both values are numeric versions such as "0.1" or "1.2.3".
 */
fun judgeApi(serverApi: String?, appApi: String = API_VERSION): ApiVerdict {
    val server = serverApi?.trim()?.takeIf { it.isNotEmpty() }
    if (server == appApi.trim()) return ApiVerdict.Match
    val order = server?.let { compareApiVersions(it, appApi) }
    val side = when {
        order == null || order == 0 -> ApiSide.UNKNOWN
        order < 0 -> ApiSide.SERVER_OLDER
        else -> ApiSide.APP_OLDER
    }
    return ApiVerdict.Mismatch(server, side)
}

/** Numeric comparison of dotted versions; null when either side is not a version. Missing parts count as 0. */
fun compareApiVersions(a: String, b: String): Int? {
    val x = numbers(a) ?: return null
    val y = numbers(b) ?: return null
    for (i in 0 until maxOf(x.size, y.size)) {
        val p = x.getOrElse(i) { 0 }
        val q = y.getOrElse(i) { 0 }
        if (p != q) return p.compareTo(q)
    }
    return 0
}

private fun numbers(version: String): List<Int>? {
    val text = version.trim()
    if (text.isEmpty()) return null
    val parts = text.split('.').map { it.toIntOrNull() ?: return null }
    return parts
}
