package kr.airis.core

import okhttp3.HttpUrl.Companion.toHttpUrlOrNull

/**
 * Server address policy. Android's network security config cannot express IP ranges, so the rule
 * "cleartext only inside Tailscale (100.64.0.0/10)" is enforced here; everything else needs https.
 */
object ServerAddress {
    /** No server is assumed: the user enters their own. */
    const val DEFAULT = ""

    const val EXAMPLE = "http://100.64.0.1:8788"

    sealed interface Result {
        data class Ok(val url: String) : Result
        data class Rejected(val reason: String) : Result
    }

    fun parse(input: String): Result {
        var text = input.trim()
        if (text.isEmpty()) return Result.Rejected("서버 주소를 입력하세요.")
        if ("://" !in text) text = "http://$text"
        val url = text.toHttpUrlOrNull() ?: return Result.Rejected("주소 형식이 올바르지 않습니다.")
        if (url.username.isNotEmpty() || url.password.isNotEmpty() || url.encodedPath != "/" ||
            url.query != null || url.fragment != null
        ) return Result.Rejected("주소에는 호스트와 포트만 넣으세요.")
        if (!url.isHttps && !isTailscale(url.host)) {
            return Result.Rejected("암호화되지 않은 http는 Tailscale 주소(100.64.0.0/10)에만 쓸 수 있습니다. 다른 주소는 https를 쓰세요.")
        }
        return Result.Ok(url.toString().removeSuffix("/"))
    }

    fun isTailscale(host: String): Boolean {
        val parts = host.split('.')
        if (parts.size != 4) return false
        val n = parts.map { p -> p.toIntOrNull()?.takeIf { it in 0..255 && it.toString() == p } ?: return false }
        return n[0] == 100 && n[1] in 64..127
    }
}
