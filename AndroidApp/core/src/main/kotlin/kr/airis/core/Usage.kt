package kr.airis.core

import java.io.IOException
import java.time.Instant
import java.time.ZoneId
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** `GET /v1/usage`: subscription usage. The three engines always arrive in the same order. */
@Serializable
data class UsageResponse(val time: Long = 0, val providers: List<UsageProvider> = emptyList())

@Serializable
data class UsageProvider(
    val engine: String,
    val ok: Boolean = false,
    val error: String? = null,
    val plan: String? = null,
    val limits: List<UsageLimit> = emptyList(),
)

@Serializable
data class UsageLimit(
    val name: String,
    @SerialName("used_percent") val usedPercent: Double = 0.0,
    @SerialName("resets_at") val resetsAt: Long? = null,
)

enum class UsageLevel { NORMAL, WARN, DANGER }

/** 80% or more is a warning, 95% or more is danger. */
fun usageLevel(percent: Double): UsageLevel = when {
    percent >= 95.0 -> UsageLevel.DANGER
    percent >= 80.0 -> UsageLevel.WARN
    else -> UsageLevel.NORMAL
}

fun clampPercent(value: Double): Double = if (value.isNaN()) 0.0 else value.coerceIn(0.0, 100.0)

fun usagePercentText(percent: Double): String = "${Math.round(clampPercent(percent))}% used"

private val MONTHS = listOf("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec")

/**
 * "Resets 22:00 · in 1h 29m" in the device's time zone. The date comes first when the reset is not today:
 * "Resets Jan 8 at 10:14 · in 6d 12h", and with the year when it is another year.
 */
fun resetLabel(now: Long, at: Long, zone: ZoneId = ZoneId.systemDefault()): String {
    val clock = Instant.ofEpochMilli(at).atZone(zone)
    val day = clock.toLocalDate()
    val today = Instant.ofEpochMilli(now).atZone(zone).toLocalDate()
    val time = "%02d:%02d".format(clock.hour, clock.minute)
    val whenText = when {
        day == today -> time
        day.year == today.year -> "${MONTHS[day.monthValue - 1]} ${day.dayOfMonth} at $time"
        else -> "${MONTHS[day.monthValue - 1]} ${day.dayOfMonth}, ${day.year} at $time"
    }
    return "Resets $whenText · ${remainingLabel(at - now)}"
}

/** "in 1h 29m", "in 6d 12h", "in <1m"; "Resetting…" once the time has passed. */
fun remainingLabel(left: Long): String {
    if (left <= 0) return "Resetting…"
    if (left < MINUTE) return "in <1m"
    val minutes = left / MINUTE
    val days = minutes / (24 * 60)
    val hours = minutes % (24 * 60) / 60
    val rest = minutes % 60
    return when {
        days > 0 -> if (hours == 0L) "in ${days}d" else "in ${days}d ${hours}h"
        hours > 0 -> if (rest == 0L) "in ${hours}h" else "in ${hours}h ${rest}m"
        else -> "in ${rest}m"
    }
}

private const val MINUTE = 60_000L

/** One line to draw. */
data class UsageRow(
    val name: String,
    val percent: Double,
    val percentText: String,
    val level: UsageLevel,
    /** Unix milliseconds; the screen formats it against the current time, so it keeps counting down. */
    val resetsAt: Long?,
)

/** One card to draw. If the request failed, only [error] is filled. */
data class UsageCard(
    val engine: Engine?,
    val name: String,
    val plan: String?,
    val error: String?,
    val rows: List<UsageRow>,
)

/** The server sends limit names and some messages in Korean; show them in English. Old servers send the Korean text. */
fun englishLimitName(name: String): String = name.replace("5시간", "5-hour").replace("주간", "Weekly")

fun englishServerText(text: String): String = text.replace("로그인이 필요합니다.", "Login required.")

fun usageCards(response: UsageResponse): List<UsageCard> = response.providers.map { p ->
    val engine = Engine.entries.find { it.wire == p.engine }
    UsageCard(
        engine = engine,
        name = engine?.label ?: p.engine,
        plan = p.plan?.takeIf { it.isNotBlank() },
        error = if (p.ok) null else p.error?.takeIf { it.isNotBlank() }?.let(::englishServerText) ?: "Couldn't load usage.",
        rows = if (!p.ok) emptyList() else p.limits.map { l ->
            val percent = clampPercent(l.usedPercent)
            UsageRow(
                name = englishLimitName(l.name),
                percent = percent,
                percentText = usagePercentText(percent),
                level = usageLevel(percent),
                resetsAt = l.resetsAt,
            )
        },
    )
}

/** Screen state. */
sealed interface UsageState {
    data object Loading : UsageState
    data class Ready(val cards: List<UsageCard>) : UsageState
    /** The server does not know /v1/usage (404). */
    data object Old : UsageState
    data object Offline : UsageState
    data class Failed(val message: String) : UsageState
}

/** Converts the reason a request failed into a screen state. */
fun usageFailure(e: Throwable): UsageState = when (e) {
    is ApiException -> when (e.status) {
        404 -> UsageState.Old
        else -> UsageState.Failed(e.message ?: "Couldn't load usage.")
    }
    is IOException -> UsageState.Offline
    else -> UsageState.Failed("Couldn't read the usage response.")
}

/** One engine's bar in the chat header. [percent] is the highest limit; null when unknown. */
data class UsageBar(val engine: Engine, val percent: Double?)

/**
 * Bars for the engines the server reports in its usage, in engine order. Grok has a bar only when the server reports it.
 * Before the usage loads, or when it fails, Claude and Codex show without a percent.
 */
fun usageBars(state: UsageState): List<UsageBar> {
    val ready = state as? UsageState.Ready
    val cards = ready?.cards.orEmpty()
    val engines = if (ready == null) listOf(Engine.CLAUDE, Engine.CODEX) else Engine.entries.filter { e -> cards.any { it.engine == e } }
    return engines.map { engine ->
        val card = cards.find { it.engine == engine }
        UsageBar(engine, card?.rows?.maxOfOrNull { it.percent })
    }
}
