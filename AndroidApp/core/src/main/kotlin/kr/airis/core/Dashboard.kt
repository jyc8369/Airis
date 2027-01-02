package kr.airis.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.SerialName
import kotlinx.serialization.json.*

@Serializable
data class DashboardSummary(val id: String, val title: String, val rev: Long)

@Serializable
data class Dashboard(val id: String, val title: String, val rev: Long, val blocks: Map<String, DashboardBlock> = emptyMap())

@Serializable
data class DashboardBlock(
    val title: String, val kind: String, val x: Int, val y: Int, val w: Int, val h: Int,
    @SerialName("stale_after_ms") val staleAfter: Long = 0,
    @SerialName("updated_at") val updatedAt: Long? = null,
    val error: String? = null, val stale: Boolean = false,
    private val value: JsonElement = JsonNull,
) {
    fun isStale(now: Long) = stale || updatedAt == null || (staleAfter > 0 && now - updatedAt >= staleAfter)
    val text get() = (value as? JsonPrimitive)?.contentOrNull.orEmpty()
    val number get() = (value as? JsonPrimitive)?.doubleOrNull
    val table get() = (value as? JsonArray).orEmpty().map { row ->
        (row as? JsonArray).orEmpty().map { (it as? JsonPrimitive)?.contentOrNull.orEmpty() }
    }
    val points get() = (value as? JsonArray).orEmpty().mapNotNull { row ->
        val pair = row as? JsonArray ?: return@mapNotNull null
        val time = (pair.getOrNull(0) as? JsonPrimitive)?.longOrNull ?: return@mapNotNull null
        val number = (pair.getOrNull(1) as? JsonPrimitive)?.doubleOrNull ?: return@mapNotNull null
        time to number
    }
}
