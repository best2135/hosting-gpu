package dev.hostinggpu.app

import android.graphics.Bitmap
import android.provider.Settings as SystemSettings
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Frames land in app/build/theme-toggle-frames/ so the drop can be looked at, not only asserted on. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "xxxhdpi")
class ThemeToggleTest {
    @get:Rule
    val compose = createComposeRule()

    private var dark by mutableStateOf(false)
    private val commits = mutableListOf<Boolean>()

    private fun showToggle() {
        compose.mainClock.autoAdvance = false
        compose.setContent {
            FarmTheme(if (dark) ThemeMode.Dark else ThemeMode.Light) {
                Box(Modifier.background(MaterialTheme.colorScheme.background).padding(16.dp)) {
                    ThemeToggle(dark, onDark = {
                        commits += it
                        dark = it
                    })
                }
            }
        }
        compose.mainClock.advanceTimeByFrame()
    }

    private fun frame(name: String): Bitmap {
        val bitmap = compose.onRoot().captureToImage().asAndroidBitmap()
        val dir = File("build/theme-toggle-frames").apply { mkdirs() }
        File(dir, "$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        return bitmap
    }

    /** True when the pixel is the light theme's ink drop rather than glass. */
    private fun Bitmap.inkAt(xDp: Float): Boolean {
        val density = RuntimeEnvironment.getApplication().resources.displayMetrics.density
        // The capsule starts 16dp in, and its bubbles 2dp inside that.
        val pixel = getPixel(((16 + 2 + xDp) * density).toInt(), height / 2)
        val luma = (0.2126 * android.graphics.Color.red(pixel) + 0.7152 * android.graphics.Color.green(pixel) +
            0.0722 * android.graphics.Color.blue(pixel)) / 255
        return luma < 0.25
    }

    @Test
    fun dropStretchesAcrossBothBubblesBeforeSettling() {
        showToggle()
        // Points inside each icon's open middle, so they show the drop, not the glyph.
        val sun = 22f
        val moon = 63f
        val gap = 44f
        val start = frame("0-rest")
        assertTrue(start.inkAt(sun))
        assertTrue(!start.inkAt(moon))

        compose.onNodeWithContentDescription("Dark mode").performClick()
        var stretched = false
        for (ms in listOf(16, 48, 80, 112, 144, 176, 208, 256)) {
            compose.mainClock.advanceTimeBy(if (ms == 16) 16 else 32)
            val f = frame("$ms-ms")
            // Before the theme turns, a slide would never cover both bubbles at once; a stretched drop does.
            if (commits.isEmpty() && f.inkAt(sun) && f.inkAt(gap) && f.inkAt(moon)) stretched = true
        }
        compose.mainClock.advanceTimeBy(900)
        frame("settled")
        assertTrue("the drop never spanned both bubbles", stretched)
        assertEquals(listOf(true), commits)
        compose.onNodeWithContentDescription("Dark mode").assertIsSelected()

        compose.onNodeWithContentDescription("Light mode").performClick()
        for (ms in listOf(48, 112, 176, 256)) {
            compose.mainClock.advanceTimeBy(if (ms == 48) 48 else 64)
            frame("back-$ms-ms")
        }
        compose.mainClock.advanceTimeBy(900)
        frame("back-settled")
        assertEquals(listOf(true, false), commits)
    }

    @Test
    fun withAnimationsOffTheThemeTurnsAtOnce() {
        SystemSettings.Global.putFloat(
            RuntimeEnvironment.getApplication().contentResolver,
            SystemSettings.Global.ANIMATOR_DURATION_SCALE,
            0f,
        )
        showToggle()
        compose.onNodeWithContentDescription("Dark mode").performClick()
        compose.mainClock.advanceTimeByFrame()
        assertEquals(listOf(true), commits)
    }
}
