package com.clipsync.protocol

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ClockSkewGuardTest {
    @Test
    fun tsWindowBoundaries() {
        val now = 1_700_000_000_000L
        assertTrue(ClockSkewGuard.isTsWithinWindow(now + 300_000L, now))
        assertFalse(ClockSkewGuard.isTsWithinWindow(now + 301_000L, now))
        assertTrue(ClockSkewGuard.isTsWithinWindow(now - 86_400_000L, now))
        assertFalse(ClockSkewGuard.isTsWithinWindow(now - 86_401_000L, now))
    }

    @Test
    fun skewWarnRateLimit() {
        val limiter = SkewWarnLimiter()
        val t0 = 1_700_000_000_000L
        assertTrue(limiter.shouldWarn("dev1", t0))
        assertFalse(limiter.shouldWarn("dev1", t0 + 599_999L))
        assertTrue(limiter.shouldWarn("dev2", t0 + 1_000L))
        assertTrue(limiter.shouldWarn("dev1", t0 + 600_000L))
    }
}
