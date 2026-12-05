package dev.hostinggpu.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp

/** Whether the app can reach the coordinator, judged by its last `/api/me` answer. */
sealed interface CoordinatorLink {
    data object Checking : CoordinatorLink
    data object Connected : CoordinatorLink
    data class Unreachable(val reason: String) : CoordinatorLink
}

@Composable
fun ProfileScreen(
    me: Polled<Me?>,
    coordinatorUrl: String,
    theme: ThemeMode,
    onTheme: (ThemeMode) -> Unit,
    contentPadding: PaddingValues,
    onBack: () -> Unit,
    onSettings: () -> Unit,
    onConnectors: () -> Unit,
) {
    // Opening Profile is when someone wants to know the connection is live, so ask now rather than in 5 min.
    LaunchedEffect(me) { me.refresh() }
    val error = me.error
    ProfileContent(
        me = me.data,
        link = when {
            error != null -> CoordinatorLink.Unreachable(error)
            me.data != null -> CoordinatorLink.Connected
            else -> CoordinatorLink.Checking
        },
        coordinatorUrl = coordinatorUrl,
        theme = theme,
        onTheme = onTheme,
        contentPadding = contentPadding,
        onBack = onBack,
        onSettings = onSettings,
        onConnectors = onConnectors,
    )
}

@Composable
fun ProfileContent(
    me: Me?,
    link: CoordinatorLink,
    coordinatorUrl: String,
    theme: ThemeMode,
    onTheme: (ThemeMode) -> Unit,
    contentPadding: PaddingValues,
    onBack: () -> Unit,
    onSettings: () -> Unit,
    onConnectors: () -> Unit,
) {
    Column(
        Modifier
            .fillMaxSize()
            .padding(top = contentPadding.calculateTopPadding())
            .verticalScroll(rememberScrollState())
            .padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = contentPadding.calculateBottomPadding() + 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        TitleRow("Profile", leading = { BackBadge(onBack) })
        Identity(me, link)

        SectionLabel("Appearance")
        FarmCard(Modifier.fillMaxWidth(), spacing = 10.dp) {
            Row(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                ThemeMode.entries.forEach { mode ->
                    ChoiceChip(mode.name, mode == theme, { onTheme(mode) }, role = Role.RadioButton)
                }
            }
            Muted(
                if (theme == ThemeMode.System) "Follows your phone's dark mode setting." else "Stays ${theme.name.lowercase()} whatever your phone uses.",
                maxLines = 2,
            )
        }

        SectionLabel("Coordinator")
        FarmCard(padding = PaddingValues(0.dp), spacing = 0.dp) {
            LinkRow(link, coordinatorUrl)
            HorizontalDivider(color = farmColors.border)
            NavRow(R.drawable.ic_settings, "Change coordinator", "Point the app at another server", onSettings)
            HorizontalDivider(color = farmColors.border)
            NavRow(R.drawable.ic_plug, "Connectors", "Phone app, AI agents and engine submitters", onConnectors)
        }
    }
}

@Composable
private fun Identity(me: Me?, link: CoordinatorLink) {
    Column(
        Modifier.fillMaxWidth().padding(top = 8.dp, bottom = 4.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        MeAvatar(me, 88.dp)
        Text(
            me?.displayName?.ifBlank { null } ?: me?.login ?: "Your profile",
            Modifier.padding(top = 10.dp),
            fontSize = 22.sp,
            fontWeight = FontWeight.Bold,
            letterSpacing = (-0.02).em,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        val detail = when {
            me != null -> me.login
            link is CoordinatorLink.Unreachable -> "Your Tailscale profile shows once the coordinator answers."
            else -> "Loading your Tailscale profile…"
        }
        Muted(detail, maxLines = 2, textAlign = TextAlign.Center)
    }
}

@Composable
private fun LinkRow(link: CoordinatorLink, url: String) {
    val (label, dot) = when (link) {
        CoordinatorLink.Checking -> "Checking…" to farmColors.offline
        CoordinatorLink.Connected -> "Connected" to farmColors.idle
        is CoordinatorLink.Unreachable -> "Can't reach the coordinator" to farmColors.failed
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            StatusDot(dot, 7.dp)
            Text(label, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
        }
        Code(url, fontSize = 12.sp, color = farmColors.mutedForeground)
        if (link is CoordinatorLink.Unreachable) Muted(link.reason, maxLines = 3)
    }
}

@Composable
private fun NavRow(icon: Int, title: String, detail: String, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(painterResource(icon), null, Modifier.size(18.dp), tint = farmColors.mutedForeground)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
            Muted(detail)
        }
        Icon(painterResource(R.drawable.ic_chevron_right), null, Modifier.size(16.dp), tint = farmColors.mutedForeground)
    }
}
