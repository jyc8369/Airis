package kr.airis.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.decodeFromJsonElement

@Serializable
data class DelegateJob(val id: String, val task_id: String, val agent: String, val state: String, val created: Long) {
    fun elapsed(now: Long): String {
        val seconds = ((now - created) / 1000).coerceAtLeast(0)
        return if (seconds < 60) "${seconds}s" else "${seconds / 60}m ${seconds % 60}s"
    }
}

@Serializable
private data class DelegateResponse(val available: Boolean, val jobs: List<DelegateJob>)

fun parseDelegateJobs(body: String): List<DelegateJob> {
    val response = json.decodeFromJsonElement<DelegateResponse>(json.parseToJsonElement(body))
    return if (response.available) response.jobs.filter { it.state == "running" || it.state == "queued" } else emptyList()
}

fun delegateSummary(jobs: List<DelegateJob>): String = listOfNotNull(
    jobs.count { it.state == "running" }.takeIf { it > 0 }?.let { if (it == 1) "1 agent running" else "$it agents running" },
    jobs.count { it.state == "queued" }.takeIf { it > 0 }?.let { "$it queued" },
).joinToString(" · ")
