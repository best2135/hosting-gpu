package dev.hostinggpu.app

import android.provider.Settings as SystemSettings
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathOperation
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.acos
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.min
import kotlin.math.sin
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private val Bubble = 44.dp
private val Inset = 2.dp
private val DropRadius = 18.dp
private val IconSize = 20.dp
private const val TailClingMs = 110L

/** The running move, so a second tap cancels the first before its tail wakes up. */
private class MotionHolder {
    var job: Job? = null
}

/** True when the phone's animator duration scale is 0, the system's "remove animations" setting. */
@Composable
fun animationsOff(): Boolean {
    val resolver = LocalContext.current.contentResolver
    return remember(resolver) {
        SystemSettings.Global.getFloat(resolver, SystemSettings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f
    }
}

/**
 * A sun and a moon bubble on a glass capsule. The selection is an ink drop: tapping the other bubble pulls the
 * drop's head across while its tail clings to the old bubble, the two joined by a thinning neck, until the tail
 * lets go and the drop settles. [onDark] fires as the tail lands, so the theme turns under a drop that has arrived.
 */
@Composable
fun ThemeToggle(dark: Boolean, onDark: (Boolean) -> Unit, modifier: Modifier = Modifier) {
    // 0 is the sun bubble, 1 the moon. The head leads every move and the tail trails it.
    val head = remember { Animatable(if (dark) 1f else 0f) }
    val tail = remember { Animatable(if (dark) 1f else 0f) }
    var selectedDark by remember { mutableStateOf(dark) }
    val still = animationsOff()
    val scope = rememberCoroutineScope()
    val commit by rememberUpdatedState(onDark)

    val motion = remember { MotionHolder() }

    fun moveTo(toDark: Boolean, notify: Boolean) {
        selectedDark = toDark
        val target = if (toDark) 1f else 0f
        if (head.targetValue == target && tail.targetValue == target) return
        motion.job?.cancel()
        motion.job = scope.launch {
            if (still) {
                head.snapTo(target)
                tail.snapTo(target)
                if (notify) commit(toDark)
                return@launch
            }
            launch { head.animateTo(target, spring(dampingRatio = 0.68f, stiffness = 420f)) }
            // The tail clings to the old bubble while the head pulls away, stretching the neck, then lets go.
            delay(TailClingMs)
            var landed = !notify
            tail.animateTo(target, spring(dampingRatio = 0.85f, stiffness = 260f)) {
                if (!landed && abs(value - target) < 0.2f) {
                    landed = true
                    commit(toDark)
                }
            }
            if (!landed) commit(toDark)
        }
    }

    // The theme can also change from Profile or the phone; follow it without firing onDark back.
    LaunchedEffect(dark) { moveTo(dark, notify = false) }

    val scheme = MaterialTheme.colorScheme
    val dropColor by animateColorAsState(scheme.primary, tween(160), label = "dropColor")
    val onDrop by animateColorAsState(scheme.onPrimary, tween(160), label = "dropInk")
    val iconColor = scheme.onSurface.copy(alpha = 0.62f)
    val well = scheme.onSurface.copy(alpha = if (isDarkFarmTheme()) 0.07f else 0.05f)
    val sun = painterResource(R.drawable.ic_sun)
    val moon = painterResource(R.drawable.ic_moon)

    LiquidGlassSurface(
        modifier = modifier.size(width = Bubble * 2 + Inset * 2, height = Bubble + Inset * 2),
        shape = CircleShape,
        elevated = false,
    ) {
        Canvas(Modifier.fillMaxSize().padding(Inset)) {
            val r = DropRadius.toPx()
            val left = Offset(Bubble.toPx() / 2, size.height / 2)
            val right = Offset(size.width - Bubble.toPx() / 2, size.height / 2)
            drawCircle(well, r, left)
            drawCircle(well, r, right)

            val drop = liquidDrop(lerp(left, right, head.value), lerp(left, right, tail.value), r, right.x - left.x)
            drawIcon(sun, left, iconColor)
            drawIcon(moon, right, iconColor)
            drawPath(drop, dropColor)
            drawDropHighlight(lerp(left, right, head.value), r)
            clipPath(drop) {
                drawIcon(sun, left, onDrop)
                drawIcon(moon, right, onDrop)
            }
        }
        Row(Modifier.padding(Inset).selectableGroup()) {
            Bubble("Light mode", selected = !selectedDark) { moveTo(false, notify = true) }
            Bubble("Dark mode", selected = selectedDark) { moveTo(true, notify = true) }
        }
    }
}

@Composable
private fun Bubble(label: String, selected: Boolean, onSelect: () -> Unit) {
    Box(
        Modifier
            .size(Bubble)
            .semantics { contentDescription = label }
            .selectable(selected, interactionSource = null, indication = null, role = Role.RadioButton) {
                if (!selected) onSelect()
            },
    )
}

private fun lerp(a: Offset, b: Offset, t: Float) = Offset(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)

private fun DrawScope.drawIcon(icon: Painter, center: Offset, color: Color) {
    val side = IconSize.toPx()
    translate(center.x - side / 2, center.y - side / 2) {
        with(icon) { draw(Size(side, side), colorFilter = ColorFilter.tint(color)) }
    }
}

/** A soft glint on the head's upper left, so the drop reads as wet rather than flat. */
private fun DrawScope.drawDropHighlight(head: Offset, r: Float) {
    drawOval(
        Color.White.copy(alpha = 0.16f),
        topLeft = Offset(head.x - r * 0.62f, head.y - r * 0.78f),
        size = Size(r * 0.62f, r * 0.34f),
    )
}

/**
 * The drop as one outline: a head and a tail circle joined by a metaball neck. The further the tail trails, the
 * smaller it gets and the thinner the neck, as if liquid were draining from the old bubble into the new one.
 */
internal fun liquidDrop(head: Offset, tail: Offset, radius: Float, span: Float): Path {
    val stretch = (abs(head.x - tail.x) / span).coerceIn(0f, 1f)
    val headR = radius * (1f - 0.10f * stretch)
    val tailR = radius * (1f - 0.55f * stretch)
    val shape = Path().apply {
        addOval(Rect(head, headR))
        addOval(Rect(tail, tailR))
    }
    val neck = metaballNeck(head, headR, tail, tailR, spread = 0.5f - 0.2f * stretch) ?: return shape
    return Path().apply { op(shape, neck, PathOperation.Union) }
}

/**
 * The bridge between two circles, after Varun Vachhar's metaball construction: tangent points on each circle,
 * spread by [spread], joined by two cubic curves whose handles pull the neck in. Null when one circle holds the other.
 */
private fun metaballNeck(c1: Offset, r1: Float, c2: Offset, r2: Float, spread: Float = 0.5f, handle: Float = 2.4f): Path? {
    val d = hypot(c2.x - c1.x, c2.y - c1.y)
    if (d <= abs(r1 - r2) || d < 0.5f) return null
    val (u1, u2) = if (d < r1 + r2) {
        acos(((r1 * r1 + d * d - r2 * r2) / (2 * r1 * d)).coerceIn(-1f, 1f)) to
            acos(((r2 * r2 + d * d - r1 * r1) / (2 * r2 * d)).coerceIn(-1f, 1f))
    } else {
        0f to 0f
    }
    val between = atan2(c2.y - c1.y, c2.x - c1.x)
    val maxSpread = acos(((r1 - r2) / d).coerceIn(-1f, 1f))
    val pi = PI.toFloat()
    val a1 = between + u1 + (maxSpread - u1) * spread
    val a2 = between - u1 - (maxSpread - u1) * spread
    val a3 = between + pi - u2 - (pi - u2 - maxSpread) * spread
    val a4 = between - pi + u2 + (pi - u2 - maxSpread) * spread
    val p1 = c1.at(a1, r1)
    val p2 = c1.at(a2, r1)
    val p3 = c2.at(a3, r2)
    val p4 = c2.at(a4, r2)
    val pull = min(spread * handle, (p3 - p1).getDistance() / (r1 + r2)) * min(1f, d * 2 / (r1 + r2))
    val h1 = p1.at(a1 - pi / 2, r1 * pull)
    val h2 = p2.at(a2 + pi / 2, r1 * pull)
    val h3 = p3.at(a3 + pi / 2, r2 * pull)
    val h4 = p4.at(a4 - pi / 2, r2 * pull)
    return Path().apply {
        moveTo(p1.x, p1.y)
        cubicTo(h1.x, h1.y, h3.x, h3.y, p3.x, p3.y)
        lineTo(p4.x, p4.y)
        cubicTo(h4.x, h4.y, h2.x, h2.y, p2.x, p2.y)
        close()
    }
}

private fun Offset.at(angle: Float, length: Float) = Offset(x + cos(angle) * length, y + sin(angle) * length)
