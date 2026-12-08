package dev.hostinggpu.app

import android.content.ClipboardManager
import android.content.Context
import android.graphics.Color as AndroidColor
import android.os.Bundle
import androidx.activity.SystemBarStyle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.SingletonImageLoader
import kotlinx.coroutines.launch
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        SingletonImageLoader.setSafe(::photoLoader)
        val settings = Settings(applicationContext)
        setContent {
            val saved by settings.coordinatorUrl.collectAsState(initial = null)
            val theme by settings.themeMode.collectAsState(initial = null)
            val scope = rememberCoroutineScope()
            val url = saved ?: return@setContent
            val mode = theme ?: return@setContent
            val dark = mode.isDark(isSystemInDarkTheme())
            // The bars follow the app's theme, not the phone's, so their icons stay legible on a forced theme.
            DisposableEffect(dark) {
                enableEdgeToEdge(
                    statusBarStyle = SystemBarStyle.auto(AndroidColor.TRANSPARENT, AndroidColor.TRANSPARENT) { dark },
                    navigationBarStyle = SystemBarStyle.auto(LIGHT_SCRIM, DARK_SCRIM) { dark },
                )
                onDispose {}
            }
            FarmTheme(mode) {
                val updates = remember(url.url) { url.url?.let(::Api) }
                UpdateGate(updates) {
                    App(
                        url = url.url,
                        theme = mode,
                        onSaveUrl = { scope.launch { settings.setCoordinatorUrl(it) } },
                        onTheme = { scope.launch { settings.setThemeMode(it) } },
                    )
                }
            }
        }
    }
}

/** The scrims `enableEdgeToEdge` draws behind three-button navigation by default. */
private val LIGHT_SCRIM = AndroidColor.argb(0xE6, 0xFF, 0xFF, 0xFF)
private val DARK_SCRIM = AndroidColor.argb(0x80, 0x1B, 0x1B, 0x1B)

enum class Tab(val label: String, @param:DrawableRes val icon: Int) {
    Hosts("Hosts", R.drawable.ic_server),
    Jobs("Jobs", R.drawable.ic_list),
    Services("Services", R.drawable.ic_bot),
    Team("Team", R.drawable.ic_users),
    Chat("Chat", R.drawable.ic_message),
}

@Serializable
private sealed interface ScreenRoute {
    @Serializable data class MainTab(val tab: Tab) : ScreenRoute
    @Serializable data class HostDetail(val hostId: String) : ScreenRoute
    @Serializable data class JobDetail(val jobId: String) : ScreenRoute
    @Serializable data object NewJob : ScreenRoute
    @Serializable data class ServiceDetail(val serviceId: String) : ScreenRoute
    /** Creates a service, or with [editId] redeploys that one. */
    @Serializable data class ServiceForm(val editId: String? = null) : ScreenRoute
    @Serializable data object Connectors : ScreenRoute
    @Serializable data object Settings : ScreenRoute
    @Serializable data object Profile : ScreenRoute
}

/** The selected tab and the screens opened over it, newest last. Back pops one; picking a tab clears them. */
@Serializable
private data class Nav(val tab: Tab = Tab.Hosts, val stack: List<ScreenRoute> = emptyList()) {
    val route: ScreenRoute get() = stack.lastOrNull() ?: ScreenRoute.MainTab(tab)

    fun push(route: ScreenRoute) = copy(stack = stack + route)

    fun pop() = copy(stack = stack.dropLast(1))
}

private val NavSaver = Saver<Nav, String>(save = { Json.encodeToString(it) }, restore = { Json.decodeFromString(it) })

/** `url` is null on first launch, which opens settings until one is saved. */
@Composable
fun App(url: String?, theme: ThemeMode, onSaveUrl: (String) -> Unit, onTheme: (ThemeMode) -> Unit) {
    var nav by rememberSaveable(stateSaver = NavSaver) { mutableStateOf(Nav()) }
    val route = if (url == null) ScreenRoute.Settings else nav.route
    fun open(next: ScreenRoute) {
        nav = nav.push(next)
    }
    fun back() {
        nav = nav.pop()
    }

    BackHandler(url != null && nav.stack.isNotEmpty()) { back() }

    val showNav = route is ScreenRoute.MainTab || route is ScreenRoute.HostDetail || route is ScreenRoute.JobDetail ||
        route is ScreenRoute.ServiceDetail
    val api = remember(url) { url?.let(::Api) }
    val openHost = { id: String -> open(ScreenRoute.HostDetail(id)) }
    val openJob = { id: String -> open(ScreenRoute.JobDetail(id)) }
    val me = rememberPolled(api, intervalMs = { 300_000 }) { api?.me() }
    val topBar = TopBarState(
        me = me.data,
        dark = theme.isDark(isSystemInDarkTheme()),
        onProfile = { open(ScreenRoute.Profile) },
        onDark = { onTheme(if (it) ThemeMode.Dark else ThemeMode.Light) },
    )

    AppFrame(
        tab = if (showNav) nav.tab else null,
        onTab = { nav = Nav(it) },
        onNewJob = { open(ScreenRoute.NewJob) },
    ) { padding ->
        AnimatedContent(
            targetState = route,
            transitionSpec = {
                val to = targetState
                val from = initialState
                val enter = when {
                    to is ScreenRoute.MainTab && from is ScreenRoute.MainTab -> {
                        val forward = to.tab.ordinal >= from.tab.ordinal
                        fadeIn(tween(220)) + slideInHorizontally(tween(240)) { if (forward) it / 14 else -it / 14 }
                    }
                    else -> fadeIn(tween(200)) + scaleIn(tween(220), initialScale = 0.97f)
                }
                val exit = when {
                    to is ScreenRoute.MainTab && from is ScreenRoute.MainTab -> {
                        val forward = to.tab.ordinal >= from.tab.ordinal
                        fadeOut(tween(180)) + slideOutHorizontally(tween(220)) { if (forward) -it / 14 else it / 14 }
                    }
                    else -> fadeOut(tween(150))
                }
                enter togetherWith exit
            },
            label = "screenTransition",
        ) { target ->
            when (target) {
                ScreenRoute.Settings -> SettingsScreen(
                    current = url,
                    contentPadding = padding,
                    onCancel = if (url != null) ::back else null,
                ) {
                    onSaveUrl(it)
                    if (url != null) back()
                }
                ScreenRoute.NewJob -> if (api != null) {
                    NewJobScreen(
                        api = api,
                        contentPadding = padding,
                        onBack = ::back,
                        onSubmitted = { jobId -> nav = Nav(Tab.Jobs, listOf(ScreenRoute.JobDetail(jobId))) },
                    )
                }
                is ScreenRoute.ServiceForm -> if (api != null) {
                    ServiceFormScreen(
                        api = api,
                        editId = target.editId,
                        contentPadding = padding,
                        onBack = ::back,
                        onSaved = { id -> nav = Nav(Tab.Services, listOf(ScreenRoute.ServiceDetail(id))) },
                    )
                }
                is ScreenRoute.ServiceDetail -> if (api != null) {
                    ServiceDetailScreen(
                        api = api,
                        id = target.serviceId,
                        contentPadding = padding,
                        onBack = ::back,
                        onEdit = { open(ScreenRoute.ServiceForm(target.serviceId)) },
                        onOpenHost = openHost,
                    )
                }
                ScreenRoute.Profile -> if (api != null) {
                    ProfileScreen(
                        me = me,
                        coordinatorUrl = api.baseUrl,
                        theme = theme,
                        onTheme = onTheme,
                        contentPadding = padding,
                        onBack = ::back,
                        onSettings = { open(ScreenRoute.Settings) },
                        onConnectors = { open(ScreenRoute.Connectors) },
                    )
                }
                ScreenRoute.Connectors -> if (api != null) {
                    ConnectorsScreen(api, padding, ::back)
                }
                is ScreenRoute.HostDetail -> if (api != null) {
                    HostDetailScreen(api, target.hostId, padding, ::back)
                }
                is ScreenRoute.JobDetail -> if (api != null) {
                    JobDetailScreen(
                        api = api,
                        id = target.jobId,
                        contentPadding = padding,
                        onBack = ::back,
                        onOpenHost = openHost,
                    )
                }
                is ScreenRoute.MainTab -> if (api != null) {
                    when (target.tab) {
                        Tab.Hosts -> HostsScreen(
                            api = api,
                            contentPadding = padding,
                            onOpenHost = openHost,
                            onOpenJob = openJob,
                            topBar = topBar,
                        )
                        Tab.Jobs -> JobsScreen(
                            api = api,
                            contentPadding = padding,
                            onOpen = openJob,
                            topBar = topBar,
                        )
                        Tab.Services -> ServicesScreen(
                            api = api,
                            contentPadding = padding,
                            onOpen = { id -> open(ScreenRoute.ServiceDetail(id)) },
                            onNew = { open(ScreenRoute.ServiceForm()) },
                            topBar = topBar,
                        )
                        Tab.Team -> TeamScreen(
                            api = api,
                            contentPadding = padding,
                            onOpenHost = openHost,
                            topBar = topBar,
                        )
                        Tab.Chat -> ChatScreen(
                            api = api,
                            contentPadding = padding,
                            topBar = topBar,
                        )
                    }
                }
            }
        }
    }
}

/** Height of the Liquid Glass nav plus its gap to the bottom edge, above the system navigation bar. */
private val NavFootprint = 62.dp + 20.dp

/**
 * Draws a screen edge to edge and, when [tab] is set, the Craft-style Liquid Glass nav + detached `+` button
 * over its bottom. [content] gets the status bar height as top padding and everything the nav covers as bottom padding.
 */
@Composable
fun AppFrame(
    tab: Tab?,
    onTab: (Tab) -> Unit,
    onNewJob: () -> Unit = {},
    content: @Composable (PaddingValues) -> Unit,
) {
    val bars = WindowInsets.systemBars.asPaddingValues()
    val background = MaterialTheme.colorScheme.background
    val backdrop = rememberLiquidBackdropState()
    Surface(Modifier.fillMaxSize(), color = background) {
        Box(Modifier.fillMaxSize()) {
            val bottom = bars.calculateBottomPadding() + if (tab != null) NavFootprint else 0.dp
            // Record the scrolling screen into a GraphicsLayer so the floating Liquid Glass nav bar
            // can refract, blur, and apply chromatic dispersion to the live content underneath it.
            Box(
                Modifier
                    .fillMaxSize()
                    .background(background)
                    .then(if (tab != null) Modifier.liquidBackdropSource(backdrop, background) else Modifier),
            ) {
                content(PaddingValues(top = bars.calculateTopPadding(), bottom = bottom))
            }
            if (tab != null) {
                // Keep the bottom fade whisper-light so scrolling cards stay vivid behind the crystal-clear glass.
                Box(
                    Modifier
                        .align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .height(bars.calculateBottomPadding() + 56.dp)
                        .background(
                            Brush.verticalGradient(
                                0f to background.copy(alpha = 0f),
                                1f to background.copy(alpha = 0.32f),
                            ),
                        ),
                )
                LiquidNavBar(
                    tab = tab,
                    onTab = onTab,
                    onNewJob = onNewJob,
                    backdrop = backdrop,
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .padding(bottom = bars.calculateBottomPadding()),
                )
            }
        }
    }
}

private data class SetupStep(val title: String, val detail: String)

private val SETUP_STEPS = listOf(
    SetupStep("Join the tailnet", "Keep the Tailscale app connected on this phone."),
    SetupStep("Copy the coordinator URL", "Find it on the dashboard's Connectors page, including the port."),
    SetupStep("No password required", "The coordinator identifies you from your Tailscale account."),
)

@Composable
fun SettingsScreen(current: String?, contentPadding: PaddingValues, onCancel: (() -> Unit)?, onSave: (String) -> Unit) {
    val input = rememberTextFieldState(current ?: "")
    var invalid by remember { mutableStateOf(false) }
    val context = LocalContext.current

    LaunchedEffect(input.text) { invalid = false }

    fun save() {
        val normalized = normalizeCoordinatorUrl(input.text.toString())
        invalid = normalized == null
        if (normalized != null) onSave(normalized)
    }

    fun paste() {
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        val text = clipboard?.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString()?.trim()
        if (!text.isNullOrEmpty()) {
            input.setTextAndPlaceCursorAtEnd(text)
            invalid = false
        }
    }

    Column(
        Modifier
            .fillMaxSize()
            .padding(top = contentPadding.calculateTopPadding())
            .imePadding()
            .verticalScroll(rememberScrollState())
            .padding(
                start = 16.dp,
                end = 16.dp,
                top = 8.dp,
                bottom = contentPadding.calculateBottomPadding() + 24.dp,
            ),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            TitleRow(
                "Coordinator",
                leading = { if (onCancel != null) BackBadge(onCancel) else BrandMark() },
            )
            Muted("Where the hosting-gpu coordinator listens on your tailnet.", Modifier.padding(start = 2.dp), maxLines = 2)
        }

        SectionLabel("Server address")
        FarmCard(spacing = 12.dp) {
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    "Coordinator URL",
                    color = farmColors.mutedForeground,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                )
                SmallAction("Paste", ::paste)
            }

            FarmTextField(
                input,
                Modifier.semantics { contentDescription = "Coordinator URL" },
                placeholder = "http://omarchy.tailb93eae.ts.net:7420",
                code = true,
                isError = invalid,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done),
                onKeyboardAction = { save() },
            )

            if (invalid) {
                ErrorNote("Enter an http:// or https:// coordinator address.")
            } else {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    StatusDot(farmColors.idle, 6.dp)
                    Muted("Tailscale identifies you automatically, no login needed.", maxLines = 2)
                }
            }

            Button(
                onClick = ::save,
                modifier = Modifier.fillMaxWidth().height(48.dp),
                enabled = input.text.isNotBlank(),
                shape = RoundedCornerShape(14.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.primary,
                    contentColor = MaterialTheme.colorScheme.onPrimary,
                    disabledContainerColor = farmColors.selected,
                    disabledContentColor = farmColors.mutedForeground,
                ),
            ) {
                Text(
                    if (current == null) "Connect" else "Save",
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                )
            }
        }

        SectionLabel("How it connects")
        GroupCard(SETUP_STEPS) { step ->
            val index = SETUP_STEPS.indexOf(step) + 1
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(
                    Modifier
                        .size(22.dp)
                        .clip(CircleShape)
                        .background(farmColors.busy.copy(alpha = 0.14f)),
                    contentAlignment = Alignment.Center,
                ) {
                    Num("$index", fontSize = 11.sp, fontWeight = FontWeight.SemiBold, color = farmColors.busyFg)
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(step.title, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                    Muted(step.detail, maxLines = 3)
                }
            }
        }
    }
}
