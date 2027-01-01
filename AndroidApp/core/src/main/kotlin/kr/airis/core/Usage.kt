package kr.airis.core

import java.io.IOException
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

/** Based on Korea Standard Time (UTC+9). Within one day: "in 3h 12m"; otherwise the date and time. */
fun resetText(now: Long, at: Long): String {
    val left = at - now
    if (left <= MINUTE) return "Resets soon"
    if (left < DAY) {
        val minutes = left / MINUTE
        return when (val hours = minutes / 60) {
            0L -> "Resets in ${minutes % 60}m"
            else -> if (minutes % 60 == 0L) "Resets in ${hours}h" else "Resets in ${hours}h ${minutes % 60}m"
        }
    }
    val t = civil(at + ZONE)
    val prefix = if (t.year == civil(now + ZONE).year) "" else "${t.year}/"
    return "Resets $prefix${t.month}/${t.day} ${"%02d".format(t.hour)}:${"%02d".format(t.minute)}"
}

data class CivilTime(val year: Long, val month: Long, val day: Long, val hour: Long, val minute: Long)

/** Milliseconds to calendar values. The date is computed by inverting days-from-civil (Howard Hinnant). */
private fun civil(ms: Long): CivilTime {
    val secs = Math.floorDiv(ms, 1000L)
    val days = Math.floorDiv(secs, 86_400L)
    val rem = Math.floorMod(secs, 86_400L)
    val z = days + 719_468
    val era = Math.floorDiv(z, 146_097L)
    val doe = z - era * 146_097
    val yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365
    val doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
    val mp = (5 * doy + 2) / 153
    val day = doy - (153 * mp + 2) / 5 + 1
    val month = if (mp < 10) mp + 3 else mp - 9
    val year = yoe + era * 400 + if (month <= 2) 1 else 0
    return CivilTime(year, month, day, rem / 3600, rem % 3600 / 60)
}

private const val MINUTE = 60_000L
private const val DAY = 86_400_000L
private const val ZONE = 9 * 3_600_000L

/** One line to draw. */
data class UsageRow(
    val name: String,
    val percent: Double,
    val percentText: String,
    val level: UsageLevel,
    val reset: String?,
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

fun usageCards(response: UsageResponse, now: Long): List<UsageCard> = response.providers.map { p ->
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
                reset = l.resetsAt?.let { resetText(now, it) },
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

/** Bars for Claude, Codex and Grok in that order. Unknown or failed engines have no percent. */
fun usageBars(state: UsageState): List<UsageBar> {
    val cards = (state as? UsageState.Ready)?.cards.orEmpty()
    return Engine.entries.map { engine ->
        val card = cards.find { it.engine == engine }
        UsageBar(engine, card?.rows?.maxOfOrNull { it.percent })
    }
}
