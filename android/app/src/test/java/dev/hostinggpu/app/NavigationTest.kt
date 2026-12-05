package dev.hostinggpu.app

import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Drives the real App against a coordinator that refuses connections, so only routing and theme are in play. */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w411dp-h891dp")
class NavigationTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private var theme by mutableStateOf(ThemeMode.System)

    private fun showApp() = compose.setContent {
        FarmTheme(theme) { App("http://127.0.0.1:9", theme, onSaveUrl = {}, onTheme = { theme = it }) }
    }

    private fun back() = compose.runOnUiThread { compose.activity.onBackPressedDispatcher.onBackPressed() }

    @Test
    fun profileOpensFromTheAvatarAndLeadsToConnectorsAndSettings() {
        showApp()
        compose.onNodeWithContentDescription("Profile").performClick()
        compose.onNodeWithText("Change coordinator").assertExists()

        compose.onNodeWithText("Connectors").performClick()
        compose.onNodeWithText("Connectors").assertExists()
        compose.onNodeWithText("Change coordinator").assertDoesNotExist()
        back()
        compose.onNodeWithText("Change coordinator").performClick()
        compose.onNodeWithContentDescription("Coordinator URL").assertExists()
        back()
        compose.onNodeWithText("Change coordinator").assertExists()
        back()
        compose.onNodeWithText("Hosts").assertExists()
        compose.onNodeWithText("Change coordinator").assertDoesNotExist()
    }

    @Test
    fun profileThemeChoiceReachesTheToggle() {
        showApp()
        compose.onNodeWithContentDescription("Profile").performClick()
        compose.onNodeWithText("Dark").performClick()
        assertEquals(ThemeMode.Dark, theme)
        back()
        compose.onNodeWithContentDescription("Dark mode").assertIsSelected()
    }
}
