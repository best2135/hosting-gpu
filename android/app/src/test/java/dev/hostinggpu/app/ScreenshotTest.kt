package dev.hostinggpu.app

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.Composable
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onRoot
import com.github.takahirom.roborazzi.captureRoboImage
import org.junit.Before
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

    @Before
    fun photos() = FakePhotos.install()

    private val topBar get() = TopBarState(Fixtures.me, dark, onProfile = {}, onDark = {})

    private fun capture(name: String, tab: Tab?, screen: @Composable (PaddingValues) -> Unit) {
        compose.setContent {
            FarmTheme(if (dark) ThemeMode.Dark else ThemeMode.Light) { AppFrame(tab, onTab = {}, content = screen) }
        }
        compose.onRoot().captureRoboImage("screenshots/${name}-${if (dark) "dark" else "light"}.png")
    }

    @Test
    fun hosts() = capture("hosts", Tab.Hosts) {
        HostsContent(Fleet(Fixtures.hosts, Fixtures.jobs), null, false, {}, it, Fixtures.now, topBar = topBar)
    }

    @Test
    fun hostDetail() = capture("host-detail", Tab.Hosts) {
        val entry = Fixtures.hosts.first()
        HostDetailContent(
            view = HostDetailView(entry, emptyList(), entry.host.owner),
            error = null,
            refreshing = false,
            onRefresh = {},
            range = HistoryRange.H1,
            onRange = {},
            contentPadding = it,
            now = Fixtures.now,
            actionBusy = false,
            onBack = {},
            onTogglePause = {},
            onAddEngine = { _, _ -> },
            onRemoveEngine = {},
        )
    }

    @Test
    fun jobs() = capture("jobs", Tab.Jobs) {
        JobsContent(Fixtures.jobs, null, false, {}, it, Fixtures.now, onOpen = {}, topBar = topBar)
    }

    @Test
    fun jobDetail() = capture("job-detail", Tab.Jobs) {
        val detail = Fixtures.details.values.first { it.job.status == JobStatus.Running && it.job.framesTotal > 0 }
        val hostnames = Fixtures.hosts.associate { h -> h.host.id to h.host.spec.hostname }
        JobDetailContent(JobView(detail, hostnames), null, false, {}, it, Fixtures.now, {}, cancelling = false, onCancel = {})
    }

    @Test
    fun services() = capture("services", Tab.Services) {
        val hostnames = Fixtures.hosts.associate { h -> h.host.id to h.host.spec.hostname }
        ServicesContent(ServicesView(Fixtures.services, hostnames), null, false, {}, it, Fixtures.now, {}, {}, topBar)
    }

    @Test
    fun serviceDetail() = capture("service-detail", Tab.Services) {
        ServiceDetailContent(
            view = ServiceDetailView(Fixtures.services.first(), "juniper"),
            logs = Fixtures.serviceLogs,
            logsError = null,
            error = null,
            refreshing = false,
            onRefresh = {},
            contentPadding = it,
            now = Fixtures.now,
            busy = null,
            onAction = {},
            onBack = {},
            onEdit = {},
            zone = java.time.ZoneOffset.UTC,
        )
    }

    @Test
    fun newService() = capture("new-service", null) {
        ServiceFormContent(Fixtures.hosts.map { h -> h.host }, null, it, onBack = {}, submit = { _, _ -> "" }, onSaved = {})
    }

    @Test
    fun newJob() = capture("new-job", null) {
        NewJobContent(Fixtures.hosts.map { h -> h.host }, it, onBack = {}, submit = { _, _ -> "" }, onSubmitted = {})
    }

    @Test
    fun team() = capture("team", Tab.Team) {
        TeamContent(
            view = TeamView(
                members = Fixtures.members,
                hosts = Fixtures.hosts.map { it.host },
                jobs = Fixtures.jobs,
                me = "dhruv@github",
                shareUrl = "http://omarchy.tailb93eae.ts.net:7420",
                agentBuilds = emptyList(),
            ),
            error = null,
            refreshing = false,
            onRefresh = {},
            contentPadding = it,
            now = Fixtures.now,
            topBar = topBar,
        )
    }

    @Test
    fun connectors() = capture("connectors", null) {
        ConnectorsContent(
            view = ConnectorsView(
                coordinatorUrl = "http://omarchy.tailb93eae.ts.net:7420",
                cliBuilds = emptyList(),
                androidBuild = AndroidBuild(15_917_258L, Fixtures.now - 3_600_000L),
            ),
            error = null,
            refreshing = false,
            onRefresh = {},
            contentPadding = it,
            onBack = {},
        )
    }

    @Test
    fun chat() = capture("chat", Tab.Chat) {
        val chat = Fixtures.chat
        ChatContent(
            chat.messages, chat.bot, null, "dhruv@github", Fixtures.members.associateBy { m -> m.login }, emptyList(),
            TextFieldState("Could you sort jobs by GPU? @t"), null, it, topBar, now = chat.messages.maxOf { m -> m.createdAtMs },
            reactions = chat.reactions.groupBy { r -> r.messageId },
        ) {}
    }

    @Test
    fun settings() = capture("settings", null) {
        SettingsScreen("http://omarchy.tailb93eae.ts.net:7420", it, onCancel = {}) {}
    }

    @Test
    fun profile() = capture("profile", null) {
        ProfileContent(
            me = Fixtures.me,
            link = CoordinatorLink.Connected,
            coordinatorUrl = "http://omarchy.tailb93eae.ts.net:7420",
            theme = if (dark) ThemeMode.Dark else ThemeMode.System,
            onTheme = {},
            contentPadding = it,
            onBack = {},
            onSettings = {},
            onConnectors = {},
        )
    }

    companion object {
        @JvmStatic
        @ParameterizedRobolectricTestRunner.Parameters(name = "dark={0}")
        fun themes() = listOf(arrayOf<Any>(false), arrayOf<Any>(true))
    }
}
