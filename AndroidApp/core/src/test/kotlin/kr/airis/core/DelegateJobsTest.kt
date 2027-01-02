package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Test

class DelegateJobsTest {
    @Test fun filtersAndSummarizesActiveJobs() {
        val body = """{"available":true,"jobs":[
            {"id":"1","task_id":"build","agent":"codex","state":"running","created":1000,"updated":2000},
            {"id":"2","task_id":"review","agent":"claude","state":"queued","created":2000},
            {"id":"3","task_id":"done","agent":"codex","state":"succeeded","created":0}]}"""
        val jobs = parseDelegateJobs(body)
        assertEquals(listOf("build", "review"), jobs.map { it.task_id })
        assertEquals("1 agent running · 1 queued", delegateSummary(jobs))
        assertEquals("1m 5s", jobs.first().elapsed(66000))
        assertEquals(emptyList<DelegateJob>(), parseDelegateJobs(body.replace("true", "false")))
        assertEquals("", delegateSummary(emptyList()))
    }
}
