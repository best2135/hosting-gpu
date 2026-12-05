package dev.hostinggpu.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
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
    Improve("Improve", R.drawable.ic_message),
}

/** `url` is null on first launch, which opens settings until one is saved. */
@Composable
fun App(url: String?, onSaveUrl: (String) -> Unit) {
    var tab by rememberSaveable { mutableStateOf(Tab.Hosts) }
    var openJob by rememberSaveable { mutableStateOf<String?>(null) }
    var editingSettings by rememberSaveable { mutableStateOf(false) }

    BackHandler(editingSettings && url != null) { editingSettings = false }
    BackHandler(!editingSettings && openJob != null) { openJob = null }

    if (url == null || editingSettings) {
        AppFrame(tab = null, onTab = {}) { padding ->
            SettingsScreen(url, padding, onCancel = if (url != null) ({ editingSettings = false }) else null) {
                onSaveUrl(it)
                editingSettings = false
            }
        }
        return
    }
    val api = remember(url) { Api(url) }
    AppFrame(tab, onTab = { tab = it; openJob = null }) { padding ->
        when (tab) {
            Tab.Hosts -> HostsScreen(api, padding) { editingSettings = true }
            Tab.Jobs -> openJob?.let { JobDetailScreen(api, it, padding) { openJob = null } }
                ?: JobsScreen(api, padding) { openJob = it }
            Tab.Improve -> ImproveScreen(api, padding)
        }
    }
}

/** Height of the floating nav plus its gap to the bottom edge, above the system navigation bar. */
private val NavFootprint = 64.dp + 16.dp

/**
 * Draws a screen edge to edge and, when [tab] is set, the floating nav over its bottom. [content] gets the status bar
 * height as top padding and everything the nav covers as bottom padding.
 */
@Composable
fun AppFrame(tab: Tab?, onTab: (Tab) -> Unit, content: @Composable (PaddingValues) -> Unit) {
    val bars = WindowInsets.systemBars.asPaddingValues()
    val background = MaterialTheme.colorScheme.background
    // The Surface gives text its onBackground color.
    Surface(Modifier.fillMaxSize(), color = background) {
        Box {
            val bottom = bars.calculateBottomPadding() + if (tab != null) NavFootprint else 0.dp
            content(PaddingValues(top = bars.calculateTopPadding(), bottom = bottom))
            if (tab != null) {
                Box(
                    Modifier
                        .align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .height(bars.calculateBottomPadding() + 110.dp)
                        .background(Brush.verticalGradient(0f to background.copy(alpha = 0f), 0.45f to background)),
                )
                FloatingNav(tab, onTab, Modifier.align(Alignment.BottomCenter).padding(bottom = bars.calculateBottomPadding()))
            }
        }
    }
}

@Composable
private fun FloatingNav(tab: Tab, onTab: (Tab) -> Unit, modifier: Modifier) {
    val shape = RoundedCornerShape(22.dp)
    Row(
        modifier
            .padding(16.dp)
            .fillMaxWidth()
            .height(64.dp)
            .clip(shape)
            .background(farmColors.raised)
            .border(1.dp, farmColors.border, shape)
            .padding(6.dp)
            .selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Tab.entries.forEach { entry ->
            val selected = tab == entry
            val color = if (selected) MaterialTheme.colorScheme.onSurface else farmColors.mutedForeground
            Column(
                Modifier
                    .weight(1f)
                    .fillMaxHeight()
                    .clip(RoundedCornerShape(16.dp))
                    .background(if (selected) farmColors.selected else Color.Transparent)
                    .selectable(selected, role = Role.Tab) { onTab(entry) },
                verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Icon(painterResource(entry.icon), null, Modifier.size(20.dp), tint = color)
                Text(
                    entry.label,
                    color = color,
                    fontSize = 11.sp,
                    lineHeight = 14.sp,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
fun SettingsScreen(current: String?, contentPadding: PaddingValues, onCancel: (() -> Unit)?, onSave: (String) -> Unit) {
    var input by rememberSaveable { mutableStateOf(current ?: "") }
    var invalid by remember { mutableStateOf(false) }
    fun save() {
        val normalized = normalizeCoordinatorUrl(input)
        invalid = normalized == null
        if (normalized != null) onSave(normalized)
    }
    Column(
        Modifier.fillMaxSize().padding(contentPadding).imePadding().padding(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column {
            TitleRow("Coordinator")
            Muted("Where the hosting-gpu coordinator listens on your tailnet")
        }
        FarmCard {
            OutlinedTextField(
                input,
                { input = it; invalid = false },
                Modifier.fillMaxWidth(),
                label = { Text("Coordinator URL") },
                placeholder = { Text("http://omarchy.tailb93eae.ts.net:7420") },
                singleLine = true,
                isError = invalid,
                supportingText = {
                    Text(if (invalid) "Enter an http:// or https:// address." else "Tailscale identifies you, so there is no login.")
                },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { save() }),
                shape = RoundedCornerShape(12.dp),
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                if (onCancel != null) TextButton(onCancel) { Text("Cancel") }
                Button({ save() }, enabled = input.isNotBlank(), shape = RoundedCornerShape(10.dp)) { Text("Save") }
            }
        }
    }
}
