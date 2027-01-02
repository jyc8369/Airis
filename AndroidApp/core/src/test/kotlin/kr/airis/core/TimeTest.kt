package kr.airis.core

import java.util.TimeZone
import org.junit.Assert.assertEquals
import org.junit.Test

class TimeTest {
    private val utc = TimeZone.getTimeZone("UTC")
    private val noon = 1_767_268_800_000L // 2026-01-01 12:00 UTC
    private val minute = 60_000L
    private val hour = 60 * minute
    private val day = 24 * hour

    @Test fun replyTimeIsShortEnglish() {
        val t = 1_767_268_800_000L + 5 * minute + 7 * hour // 2026-01-01 19:05 UTC
        assertEquals("Jan 1, 7:05 PM", replyTimeText(t, utc))
        assertEquals("Jan 1, 12:00 PM", replyTimeText(noon, utc))
    }

    @Test fun relativeTimeStepsAreEnglish() {
        assertEquals("Just now", relativeTimeText(noon - 30_000, noon, utc))
        assertEquals("Just now", relativeTimeText(noon + 5 * minute, noon, utc))
        assertEquals("5 min ago", relativeTimeText(noon - 5 * minute, noon, utc))
        assertEquals("3 hr ago", relativeTimeText(noon - 3 * hour, noon, utc))
        assertEquals("Yesterday", relativeTimeText(noon - 20 * hour, noon, utc))
        assertEquals("4 days ago", relativeTimeText(noon - 4 * day, noon, utc))
    }

    @Test fun oldTimesShowADate() {
        val lastYear = noon - 400 * day
        assertEquals("Nov 27, 2024", relativeTimeText(lastYear, noon, utc))
        assertEquals("Dec 20, 2025", relativeTimeText(noon - 12 * day, noon, utc))
        // Same year, more than a week back: no year in the date.
        assertEquals("Jan 31", relativeTimeText(noon + 30 * day, noon + 60 * day, utc))
    }
}
