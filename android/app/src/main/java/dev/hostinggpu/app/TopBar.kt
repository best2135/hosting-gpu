package dev.hostinggpu.app

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/** What the corners of every main tab show: who is signed in, and which theme is on. [me] is null until it loads. */
@Immutable
class TopBarState(val me: Me?, val dark: Boolean, val onProfile: () -> Unit, val onDark: (Boolean) -> Unit)

/** A main tab's header: the profile button, the tab's own [middle] controls, then the theme toggle. */
@Composable
fun TopBar(state: TopBarState, middle: @Composable RowScope.() -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        ProfileButton(state.me, state.onProfile)
        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, content = middle)
        ThemeToggle(state.dark, state.onDark)
    }
}

/** The signed-in user's photo, or the app mark until we know who that is. Opens Profile. */
@Composable
fun ProfileButton(me: Me?, onClick: () -> Unit) {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    Box(
        Modifier
            .size(44.dp)
            .springPress(pressed, pressedScale = 0.9f)
            .clip(CircleShape)
            .clickable(interaction, indication = null, onClick = onClick)
            .clearAndSetSemantics {
                contentDescription = "Profile"
                role = Role.Button
            },
        contentAlignment = Alignment.Center,
    ) {
        MeAvatar(me, 44.dp)
    }
}

/** The signed-in user's [Avatar] with a hairline ring, or the app mark on a disc while [me] is unknown. */
@Composable
fun MeAvatar(me: Me?, size: Dp) {
    Box(Modifier.size(size), contentAlignment = Alignment.Center) {
        if (me == null) {
            Box(Modifier.size(size).clip(CircleShape).background(MaterialTheme.colorScheme.surfaceContainerHigh), Alignment.Center) {
                Image(painterResource(R.drawable.ic_logo), null, Modifier.size(size * 0.6f))
            }
        } else {
            Avatar(me.login, me.displayName, me.profilePicUrl, size)
        }
        Box(Modifier.size(size).border(1.dp, farmColors.border, CircleShape))
    }
}
