package dev.hostinggpu.app

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.test.junit4.v2.createComposeRule
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
class ThemeModeTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun savedChoiceRoundTrips() = runBlocking {
        val settings = Settings(RuntimeEnvironment.getApplication())
        assertEquals(ThemeMode.System, settings.themeMode.first())
        settings.setThemeMode(ThemeMode.Dark)
        assertEquals(ThemeMode.Dark, settings.themeMode.first())
        settings.setThemeMode(ThemeMode.Light)
        assertEquals(ThemeMode.Light, Settings(RuntimeEnvironment.getApplication()).themeMode.first())
    }

    private fun rendersDark(mode: ThemeMode): Boolean {
        var dark: Boolean? = null
        compose.setContent { FarmTheme(mode) { dark = MaterialTheme.colorScheme.background.luminance() < 0.5f } }
        compose.waitForIdle()
        return checkNotNull(dark)
    }

    @Test
    @Config(qualifiers = "night")
    fun lightOverridesADarkPhone() = assertEquals(false, rendersDark(ThemeMode.Light))

    @Test
    @Config(qualifiers = "night")
    fun systemFollowsADarkPhone() = assertEquals(true, rendersDark(ThemeMode.System))

    @Test
    @Config(qualifiers = "notnight")
    fun darkOverridesALightPhone() = assertEquals(true, rendersDark(ThemeMode.Dark))

    @Test
    @Config(qualifiers = "notnight")
    fun systemFollowsALightPhone() = assertEquals(false, rendersDark(ThemeMode.System))
}
