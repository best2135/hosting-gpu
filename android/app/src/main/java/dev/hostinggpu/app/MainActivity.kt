package dev.hostinggpu.app

import android.content.ClipboardManager
import android.content.Context
import android.os.Bundle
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
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val settings = Settings(applicationContext)
        setContent {
            FarmTheme {
                val saved by settings.coordinatorUrl.collectAsState(initial = null)
                val scope = rememberCoroutineScope()
                saved?.let { App(it.url) { url -> scope.launch { settings.setCoordinatorUrl(url) } } }
            }
        }
    }
}

enum class Tab(val label: String, @param:DrawableRes val icon: Int) {
    Hosts("Hosts", R.drawable.ic_server),
    Jobs("Jobs", R.drawable.ic_list),
    Team("Team", R.drawable.ic_users),
    Improve("Improve", R.drawable.ic_message),
}

private sealed interface ScreenRoute {
    data class MainTab(val tab: Tab) : ScreenRoute
    data class HostDetail(val hostId: String) : ScreenRoute
    data class JobDetail(val jobId: String) : ScreenRoute
    data object NewJob : ScreenRoute
    data object Connectors : ScreenRoute
    data object Settings : ScreenRoute
}

/** `url` is null on first launch, which opens settings until one is saved. */
@Composable
fun App(url: String?, onSaveUrl: (String) -> Unit) {
    var tab by rememberSaveable { mutableStateOf(Tab.Hosts) }
    var openHost by rememberSaveable { mutableStateOf<String?>(null) }
    var openJob by rememberSaveable { mutableStateOf<String?>(null) }
    var creatingJob by rememberSaveable { mutableStateOf(false) }
    var viewingConnectors by rememberSaveable { mutableStateOf(false) }
    var editingSettings by rememberSaveable { mutableStateOf(false) }

    val route: ScreenRoute = when {
        url == null || editingSettings -> ScreenRoute.Settings
        creatingJob -> ScreenRoute.NewJob
        viewingConnectors -> ScreenRoute.Connectors
        openHost != null -> ScreenRoute.HostDetail(openHost!!)
        openJob != null -> ScreenRoute.JobDetail(openJob!!)
        else -> ScreenRoute.MainTab(tab)
    }

    BackHandler(route != ScreenRoute.MainTab(tab) && url != null) {
        when (route) {
            ScreenRoute.Settings -> editingSettings = false
            ScreenRoute.NewJob -> creatingJob = false
            ScreenRoute.Connectors -> viewingConnectors = false
            is ScreenRoute.HostDetail -> openHost = null
            is ScreenRoute.JobDetail -> openJob = null
            is ScreenRoute.MainTab -> {}
        }
    }

    val showNav = route is ScreenRoute.MainTab || route is ScreenRoute.HostDetail || route is ScreenRoute.JobDetail
    val api = remember(url) { url?.let(::Api) }

    AppFrame(
        tab = if (showNav) tab else null,
        onTab = { next ->
            tab = next
            openHost = null
            openJob = null
            creatingJob = false
            viewingConnectors = false
        },
        onNewJob = { creatingJob = true },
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
                    onCancel = if (url != null) ({ editingSettings = false }) else null,
                ) {
                    onSaveUrl(it)
                    editingSettings = false
                }
                ScreenRoute.NewJob -> if (api != null) {
                    NewJobScreen(
                        api = api,
                        contentPadding = padding,
                        onBack = { creatingJob = false },
                        onSubmitted = { jobId ->
                            creatingJob = false
                            tab = Tab.Jobs
                            openHost = null
                            openJob = jobId
                        },
                    )
                }
                ScreenRoute.Connectors -> if (api != null) {
                    ConnectorsScreen(api, padding) { viewingConnectors = false }
                }
                is ScreenRoute.HostDetail -> if (api != null) {
                    HostDetailScreen(api, target.hostId, padding) { openHost = null }
                }
                is ScreenRoute.JobDetail -> if (api != null) {
                    JobDetailScreen(
                        api = api,
                        id = target.jobId,
                        contentPadding = padding,
                        onBack = { openJob = null },
                        onOpenHost = { openHost = it },
                    )
                }
                is ScreenRoute.MainTab -> if (api != null) {
                    when (target.tab) {
                        Tab.Hosts -> HostsScreen(
                            api = api,
                            contentPadding = padding,
                            onOpenHost = { openHost = it },
                            onOpenJob = { openJob = it },
                            onConnectors = { viewingConnectors = true },
                            onSettings = { editingSettings = true },
                        )
                        Tab.Jobs -> JobsScreen(
                            api = api,
                            contentPadding = padding,
                            onOpen = { openJob = it },
                            onConnectors = { viewingConnectors = true },
                            onSettings = { editingSettings = true },
                        )
                        Tab.Team -> TeamScreen(
                            api = api,
                            contentPadding = padding,
                            onOpenHost = { openHost = it },
                            onConnectors = { viewingConnectors = true },
                            onSettings = { editingSettings = true },
                        )
                        Tab.Improve -> ImproveScreen(
                            api = api,
                            contentPadding = padding,
                            onConnectors = { viewingConnectors = true },
                            onSettings = { editingSettings = true },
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
                    .then(if (tab != null) Modifier.liquidBackdropSource(backdrop) else Modifier),
            ) {
                content(PaddingValues(top = bars.calculateTopPadding(), bottom = bottom))
            }
            if (tab != null) {
                // Keep the bottom scrim very gentle so live cards remain visible and refract through the glass.
                Box(
                    Modifier
                        .align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .height(bars.calculateBottomPadding() + 92.dp)
                        .background(
                            Brush.verticalGradient(
                                0f to background.copy(alpha = 0f),
                                0.65f to background.copy(alpha = 0.28f),
                                1f to background.copy(alpha = 0.65f),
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
    var focused by remember { mutableStateOf(false) }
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
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            TitleRow(
                "Coordinator",
                leading = {
                    val badgeShape = RoundedCornerShape(8.dp)
                    if (onCancel != null) {
                        Box(
                            Modifier
                                .size(32.dp)
                                .clip(badgeShape)
                                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                                .border(1.dp, farmColors.border, badgeShape)
                                .clickable(role = Role.Button, onClick = onCancel),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(painterResource(R.drawable.ic_arrow_left), "Back", Modifier.size(18.dp))
                        }
                    } else {
                        Box(
                            Modifier
                                .size(28.dp)
                                .clip(badgeShape)
                                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                                .border(1.dp, farmColors.border, badgeShape),
                            contentAlignment = Alignment.Center,
                        ) { Image(painterResource(R.drawable.ic_logo), null, Modifier.size(20.dp)) }
                    }
                },
            )
            Muted("Where the hosting-gpu coordinator listens on your tailnet.", maxLines = 2)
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
                Box(
                    Modifier
                        .clip(RoundedCornerShape(7.dp))
                        .background(farmColors.selected)
                        .clickable(role = Role.Button, onClick = ::paste)
                        .padding(horizontal = 10.dp, vertical = 4.dp),
                ) {
                    Text("Paste", fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
                }
            }

            val fieldShape = RoundedCornerShape(10.dp)
            val borderColor = when {
                invalid -> farmColors.failed
                focused -> farmColors.accent
                else -> MaterialTheme.colorScheme.outline
            }
            val textStyle = Mono.copy(
                fontSize = 13.sp,
                lineHeight = 18.sp,
                color = MaterialTheme.colorScheme.onSurface,
            )
            Box(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = 46.dp)
                    .clip(fieldShape)
                    .background(farmColors.muted)
                    .border(1.dp, borderColor, fieldShape)
                    .padding(horizontal = 12.dp, vertical = 12.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                BasicTextField(
                    state = input,
                    modifier = Modifier
                        .fillMaxWidth()
                        .onFocusChanged { focused = it.isFocused }
                        .semantics { contentDescription = "Coordinator URL" },
                    lineLimits = TextFieldLineLimits.SingleLine,
                    textStyle = textStyle,
                    cursorBrush = SolidColor(farmColors.accent),
                    keyboardOptions = KeyboardOptions(
                        keyboardType = KeyboardType.Uri,
                        imeAction = ImeAction.Done,
                    ),
                    onKeyboardAction = { save() },
                    decorator = { field ->
                        if (input.text.isEmpty()) {
                            Text(
                                "http://omarchy.tailb93eae.ts.net:7420",
                                style = textStyle,
                                color = farmColors.mutedForeground.copy(alpha = 0.7f),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        field()
                    },
                )
            }

            if (invalid) {
                ErrorNote("Enter an http:// or https:// coordinator address.")
            } else {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    StatusDot(farmColors.idle, 6.dp)
                    Muted("Tailscale identifies you automatically — no login.", maxLines = 2)
                }
            }

            Button(
                onClick = ::save,
                modifier = Modifier.fillMaxWidth().height(44.dp),
                enabled = input.text.isNotBlank(),
                shape = RoundedCornerShape(10.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.primary,
                    contentColor = MaterialTheme.colorScheme.onPrimary,
                    disabledContainerColor = farmColors.selected,
                    disabledContentColor = farmColors.mutedForeground,
                ),
            ) {
                Text(
                    if (current == null) "Connect" else "Save",
                    fontSize = 14.sp,
                    fontWeight = FontWeight.SemiBold,
                )
            }
        }

        SectionLabel("How it connects")
        GroupCard(SETUP_STEPS) { step ->
            val index = SETUP_STEPS.indexOf(step) + 1
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(
                    Modifier
                        .padding(top = 1.dp)
                        .size(20.dp)
                        .clip(CircleShape)
                        .background(farmColors.selected),
                    contentAlignment = Alignment.Center,
                ) {
                    Num("$index", fontSize = 11.sp, fontWeight = FontWeight.Medium, color = farmColors.mutedForeground)
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(step.title, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                    Muted(step.detail, maxLines = 3)
                }
            }
        }
    }
}
