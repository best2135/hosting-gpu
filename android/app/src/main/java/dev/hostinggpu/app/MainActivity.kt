package dev.hostinggpu.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.annotation.DrawableRes
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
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
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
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
        AppFrame(tab = null, onTab = {}, onSettings = null) { padding ->
            SettingsScreen(url, padding, onCancel = if (url != null) ({ editingSettings = false }) else null) {
                onSaveUrl(it)
                editingSettings = false
            }
        }
        return
    }
    val api = remember(url) { Api(url) }
    AppFrame(tab, onTab = { tab = it; openJob = null }, onSettings = { editingSettings = true }) { padding ->
        when (tab) {
            Tab.Hosts -> HostsScreen(api, padding)
            Tab.Jobs -> openJob?.let { JobDetailScreen(api, it, padding) { openJob = null } }
                ?: JobsScreen(api, padding) { openJob = it }
            Tab.Improve -> ImproveScreen(api, padding)
        }
    }
}

/** The top bar and, when [tab] is set, the bottom navigation around a screen. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AppFrame(tab: Tab?, onTab: (Tab) -> Unit, onSettings: (() -> Unit)?, content: @Composable (PaddingValues) -> Unit) {
    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            Column {
                TopAppBar(
                    title = {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            Image(painterResource(R.drawable.ic_logo), null, Modifier.size(28.dp))
                            Text("hosting-gpu", style = MaterialTheme.typography.titleMedium)
                        }
                    },
                    actions = {
                        if (onSettings != null) {
                            IconButton(onSettings) { Icon(painterResource(R.drawable.ic_settings), "Settings") }
                        }
                    },
                    colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background),
                )
                HorizontalDivider(color = farmColors.border)
            }
        },
        bottomBar = {
            if (tab != null) {
                Column {
                    HorizontalDivider(color = farmColors.border)
                    NavigationBar(containerColor = MaterialTheme.colorScheme.surfaceContainer, tonalElevation = 0.dp) {
                        Tab.entries.forEach { entry ->
                            NavigationBarItem(
                                selected = tab == entry,
                                onClick = { onTab(entry) },
                                icon = { Icon(painterResource(entry.icon), null) },
                                label = { Text(entry.label) },
                                colors = NavigationBarItemDefaults.colors(
                                    indicatorColor = MaterialTheme.colorScheme.secondaryContainer,
                                    unselectedIconColor = farmColors.mutedForeground,
                                    unselectedTextColor = farmColors.mutedForeground,
                                ),
                            )
                        }
                    }
                }
            }
        },
        content = content,
    )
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
        Modifier.fillMaxSize().padding(contentPadding).imePadding().padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        ScreenTitle("Coordinator", "Where the hosting-gpu coordinator listens on your tailnet")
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
