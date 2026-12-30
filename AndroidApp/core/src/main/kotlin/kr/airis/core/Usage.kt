package kr.airis.core

import java.io.IOException
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** `GET /v1/usage`: 구독 사용량. 세 엔진이 늘 같은 순서로 온다. */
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

/** 80% 이상은 경고, 95% 이상은 위험. */
fun usageLevel(percent: Double): UsageLevel = when {
    percent >= 95.0 -> UsageLevel.DANGER
    percent >= 80.0 -> UsageLevel.WARN
    else -> UsageLevel.NORMAL
}

fun clampPercent(value: Double): Double = if (value.isNaN()) 0.0 else value.coerceIn(0.0, 100.0)

fun usagePercentText(percent: Double): String = "${Math.round(clampPercent(percent))}% 사용"

/** 한국 시간(UTC+9) 기준. 하루 안이면 "3시간 12분 뒤", 그 밖이면 날짜와 시각. */
fun resetText(now: Long, at: Long): String {
    val left = at - now
    if (left <= MINUTE) return "곧 초기화"
    if (left < DAY) {
        val minutes = left / MINUTE
        return when (val hours = minutes / 60) {
            0L -> "${minutes % 60}분 뒤 초기화"
            else -> if (minutes % 60 == 0L) "${hours}시간 뒤 초기화" else "${hours}시간 ${minutes % 60}분 뒤 초기화"
        }
    }
    val t = civil(at + ZONE)
    val prefix = if (t.year == civil(now + ZONE).year) "" else "${t.year}년 "
    return "$prefix${t.month}월 ${t.day}일 ${"%02d".format(t.hour)}:${"%02d".format(t.minute)} 초기화"
}

data class CivilTime(val year: Long, val month: Long, val day: Long, val hour: Long, val minute: Long)

/** 밀리초 → 달력 값. 날짜는 days-from-civil의 역산(Howard Hinnant)으로 구한다. */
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

/** 화면에 그릴 한 줄. */
data class UsageRow(
    val name: String,
    val percent: Double,
    val percentText: String,
    val level: UsageLevel,
    val reset: String?,
)

/** 화면에 그릴 카드 하나. 실패했으면 [error]만 채운다. */
data class UsageCard(
    val engine: Engine?,
    val name: String,
    val plan: String?,
    val error: String?,
    val rows: List<UsageRow>,
)

fun usageCards(response: UsageResponse, now: Long): List<UsageCard> = response.providers.map { p ->
    val engine = Engine.entries.find { it.wire == p.engine }
    UsageCard(
        engine = engine,
        name = engine?.label ?: p.engine,
        plan = p.plan?.takeIf { it.isNotBlank() },
        error = if (p.ok) null else p.error?.takeIf { it.isNotBlank() } ?: "사용량을 가져오지 못했습니다.",
        rows = if (!p.ok) emptyList() else p.limits.map { l ->
            val percent = clampPercent(l.usedPercent)
            UsageRow(
                name = l.name,
                percent = percent,
                percentText = usagePercentText(percent),
                level = usageLevel(percent),
                reset = l.resetsAt?.let { resetText(now, it) },
            )
        },
    )
}

/** 화면 상태. */
sealed interface UsageState {
    data object Loading : UsageState
    data class Ready(val cards: List<UsageCard>) : UsageState
    /** 서버가 /v1/usage를 모른다(404). */
    data object Old : UsageState
    data object Offline : UsageState
    data class Failed(val message: String) : UsageState
}

/** 요청이 실패한 이유를 화면 상태로 바꾼다. */
fun usageFailure(e: Throwable): UsageState = when (e) {
    is ApiException -> when (e.status) {
        404 -> UsageState.Old
        else -> UsageState.Failed(e.message ?: "사용량을 가져오지 못했습니다.")
    }
    is IOException -> UsageState.Offline
    else -> UsageState.Failed("사용량 응답을 읽을 수 없습니다.")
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
