package dev.hostinggpu.app

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdateTest {
    private fun build(versionCode: Long?) = AndroidBuild(sizeBytes = 1, modifiedAt = 0, versionCode = versionCode)

    @Test
    fun updatesOnlyToANewerKnownBuild() {
        assertTrue(needsUpdate(5, build(6)))
        assertFalse(needsUpdate(6, build(6)))
        assertFalse(needsUpdate(7, build(6)))
        assertFalse(needsUpdate(5, build(null)))
        assertFalse(needsUpdate(5, null))
    }

    @Test
    fun localBuildsNeverUpdate() {
        assertFalse(needsUpdate(0, build(99)))
    }
}
