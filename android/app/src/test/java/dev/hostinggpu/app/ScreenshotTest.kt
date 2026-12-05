package dev.hostinggpu.app

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.Composable
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onRoot
import com.github.takahirom.roborazzi.captureRoboImage
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Renders each screen from the fixtures. `./gradlew recordRoborazziDebug` writes android/app/screenshots/. */
@RunWith(ParameterizedRobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w411dp-h891dp-xxhdpi")
class ScreenshotTest(private val dark: Boolean) {
    @get:Rule
    val compose = createComposeRule()

    private fun capture(name: String, tab: Tab?, screen: @Composable (PaddingValues) -> Unit) {
        compose.setContent {
            FarmTheme(dark) { AppFrame(tab, onTab = {}, content = screen) }
        }
        compose.onRoot().captureRoboImage("screenshots/${name}-${if (dark) "dark" else "light"}.png")
    }

    @Test
    fun hosts() = capture("hosts", Tab.Hosts) {
        HostsContent(Fleet(Fixtures.hosts, Fixtures.jobs), null, false, {}, it, Fixtures.now) {}
    }

    @Test
    fun jobs() = capture("jobs", Tab.Jobs) {
        JobsContent(Fixtures.jobs, null, false, {}, it, Fixtures.now) {}
    }

    @Test
    fun jobDetail() = capture("job-detail", Tab.Jobs) {
        val detail = Fixtures.details.values.first { it.job.status == JobStatus.Running && it.job.framesTotal > 0 }
        val hostnames = Fixtures.hosts.associate { h -> h.host.id to h.host.spec.hostname }
        JobDetailContent(JobView(detail, hostnames), null, false, {}, it, Fixtures.now, {}, cancelling = false) {}
    }

    @Test
    fun improve() = capture("improve", Tab.Improve) {
        ImproveContent(Fixtures.improve, null, "maya@github", emptyList(), TextFieldState(), false, null, it) {}
    }

    @Test
    fun settings() = capture("settings", null) {
        SettingsScreen("http://omarchy.tailb93eae.ts.net:7420", it, onCancel = {}) {}
    }

    companion object {
        @JvmStatic
        @ParameterizedRobolectricTestRunner.Parameters(name = "dark={0}")
        fun themes() = listOf(arrayOf<Any>(false), arrayOf<Any>(true))
    }
}
