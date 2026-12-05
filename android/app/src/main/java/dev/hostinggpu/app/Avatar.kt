package dev.hostinggpu.app

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImagePainter
import coil3.compose.rememberAsyncImagePainter

/** Up to two initials from a display name or login, e.g. "Maya Chen" → "MC", "dhruv@github" → "DG". */
fun initials(name: String): String =
    name.split(' ', '@', '.').filter { it.isNotEmpty() }.take(2).joinToString("") { it.take(1).uppercase() }

/**
 * A person's Tailscale photo, cropped to a circle. A muted disc stands in while it loads, and their initials on a
 * color picked from [login] show when there is no photo or it fails to load.
 */
@Composable
fun Avatar(login: String, displayName: String, photoUrl: String?, size: Dp, modifier: Modifier = Modifier) {
    val (fill, ink) = avatarColors(login)
    val painter = photoUrl?.let { rememberAsyncImagePainter(it) }
    val state = painter?.state?.collectAsState()?.value
    val showPhoto = state is AsyncImagePainter.State.Success || state is AsyncImagePainter.State.Loading
    Box(
        modifier
            .size(size)
            .clip(CircleShape)
            .background(if (showPhoto) farmColors.selected else fill),
        contentAlignment = Alignment.Center,
    ) {
        if (!showPhoto) {
            Text(
                initials(displayName.ifBlank { login }),
                color = ink,
                fontSize = (size.value * 0.34f).sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
            )
        }
        // Drawn even while loading, since Coil sizes the request from the first draw.
        if (painter != null) Image(painter, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
    }
}

@Composable
private fun avatarColors(login: String): Pair<Color, Color> {
    val c = farmColors
    val palette = listOf(c.busy to c.busyFg, c.idle to c.idleFg, c.paused to c.pausedFg)
    val (dot, ink) = palette[Math.floorMod(login.hashCode(), palette.size)]
    return dot.copy(alpha = 0.16f) to ink
}
