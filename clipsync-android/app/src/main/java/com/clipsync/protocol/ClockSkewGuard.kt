package com.clipsync.protocol

object ClockSkewGuard {
    const val MAX_FUTURE_SKEW_MS: Long = 300_000L
    const val MAX_PAST_AGE_MS: Long = 86_400_000L
    const val WARN_COOLDOWN_MS: Long = 600_000L

    fun isTsWithinWindow(tsMs: Long, nowMs: Long): Boolean {
        return tsMs <= nowMs + MAX_FUTURE_SKEW_MS && (nowMs - tsMs) <= MAX_PAST_AGE_MS
    }

    fun formatWarning(deviceName: String): String {
        return "Clip from $deviceName was ignored: the clocks on your devices differ by more than 5 minutes. Check the date and time on both devices."
    }
}

class SkewWarnLimiter {
    private val lastWarnByDevice = mutableMapOf<String, Long>()

    @Synchronized
    fun shouldWarn(deviceId: String, nowMs: Long): Boolean {
        val prev = lastWarnByDevice[deviceId]
        if (prev != null && (nowMs - prev) < ClockSkewGuard.WARN_COOLDOWN_MS) {
            return false
        }
        lastWarnByDevice[deviceId] = nowMs
        return true
    }
}
