package dev.hostinggpu.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ApiTest {
    @Test
    fun keepsOnlySchemeHostAndPort() {
        assertEquals("http://host:7420", normalizeCoordinatorUrl("http://host:7420/jobs?filter=active#top"))
        assertEquals("https://farm.tail.ts.net", normalizeCoordinatorUrl(" https://farm.tail.ts.net/improve/ "))
        assertEquals("http://host:7420", normalizeCoordinatorUrl("http://me:pw@host:7420/"))
    }

    @Test
    fun addsHttpToABareHost() {
        assertEquals("http://omarchy.tailb93eae.ts.net:7420", normalizeCoordinatorUrl("omarchy.tailb93eae.ts.net:7420"))
        assertEquals("http://100.101.12.7:7420", normalizeCoordinatorUrl("100.101.12.7:7420/hosts"))
        assertEquals("http://[fd7a:115c::1]:7420", normalizeCoordinatorUrl("[fd7a:115c::1]:7420"))
    }

    @Test
    fun rejectsWhatIsNotAnHttpUrl() {
        assertNull(normalizeCoordinatorUrl(""))
        assertNull(normalizeCoordinatorUrl("ftp://host"))
        assertNull(normalizeCoordinatorUrl("http://"))
    }

    @Test
    fun retriesBackOffFromThreeToThirtySeconds() {
        assertEquals(listOf(3_000L, 6_000L, 12_000L, 24_000L, 30_000L, 30_000L), (1..6).map(::retryDelayMs))
    }
}
