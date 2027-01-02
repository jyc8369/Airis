package kr.airis.core

import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/** The time under a reply, like the desktop: "Jan 1, 3:05 PM". English whatever the device language. */
fun replyTimeText(ms: Long, zone: TimeZone = TimeZone.getDefault()): String =
    SimpleDateFormat("MMM d, h:mm a", Locale.US).apply { timeZone = zone }.format(Date(ms))

/**
 * Relative time for the conversation list, in English whatever the device language:
 * "Just now", "5 min ago", "3 hr ago", "Yesterday", "4 days ago", then a date. Times in the future count as now.
 */
fun relativeTimeText(then: Long, now: Long, zone: TimeZone = TimeZone.getDefault()): String {
    val ago = now - then
    val minute = 60_000L
    val hour = 60 * minute
    // Calendar days in the zone, so "Yesterday" means the day before, not 24 hours back.
    val days = dayNumber(now, zone) - dayNumber(then, zone)
    return when {
        ago < minute -> "Just now"
        ago < hour -> "${ago / minute} min ago"
        days <= 0 -> "${ago / hour} hr ago"
        days == 1L -> "Yesterday"
        days < 7 -> "$days days ago"
        else -> SimpleDateFormat(if (yearOf(then, zone) == yearOf(now, zone)) "MMM d" else "MMM d, yyyy", Locale.US)
            .apply { timeZone = zone }.format(Date(then))
    }
}

private fun dayNumber(ms: Long, zone: TimeZone): Long = (ms + zone.getOffset(ms)) / (24 * 60 * 60 * 1000L)

private fun yearOf(ms: Long, zone: TimeZone): Int = Calendar.getInstance(zone).apply { timeInMillis = ms }.get(Calendar.YEAR)
