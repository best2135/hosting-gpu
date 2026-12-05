package dev.hostinggpu.app

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
fun isDarkFarmTheme(): Boolean = MaterialTheme.colorScheme.background.luminance() < 0.5f

/**
 * Translucent Liquid Glass chrome: frosted vertical luminosity gradient, specular top rim,
 * and soft floating shadow. Tuned for both dark and light FarmTheme.
 */
fun Modifier.liquidGlass(shape: Shape = CircleShape, elevated: Boolean = true): Modifier = composed {
    val dark = isDarkFarmTheme()
    val fill = if (dark) {
        Brush.verticalGradient(
            0f to Color(0xE8282B32),
            0.45f to Color(0xDC1B1D23),
            1f to Color(0xE614161A),
        )
    } else {
        Brush.verticalGradient(
            0f to Color(0xF5FFFFFF),
            0.55f to Color(0xEBF7F8FA),
            1f to Color(0xE8EFF1F5),
        )
    }
    val rim = if (dark) {
        Brush.verticalGradient(
            0f to Color(0x47FFFFFF),
            0.38f to Color(0x1EFFFFFF),
            1f to Color(0x12FFFFFF),
        )
    } else {
        Brush.verticalGradient(
            0f to Color(0xFFFFFFFF),
            0.45f to Color(0x28000000),
            1f to Color(0x16000000),
        )
    }
    val shadowColor = if (dark) Color(0x99000000) else Color(0x2E0F172A)
    this
        .shadow(
            elevation = if (elevated) 16.dp else 6.dp,
            shape = shape,
            ambientColor = shadowColor,
            spotColor = shadowColor,
        )
        .clip(shape)
        .background(fill)
        .border(1.dp, rim, shape)
}

/** Tactile spring press scale that gives cards and glass buttons responsive physical feel. */
fun Modifier.springPress(pressed: Boolean, pressedScale: Float = 0.94f): Modifier = composed {
    val scale by animateFloatAsState(
        targetValue = if (pressed) pressedScale else 1f,
        animationSpec = spring(
            dampingRatio = Spring.DampingRatioMediumBouncy,
            stiffness = Spring.StiffnessMedium,
        ),
        label = "springPress",
    )
    graphicsLayer {
        scaleX = scale
        scaleY = scale
    }
}

/**
 * Craft-inspired Liquid Glass bottom bar: a floating translucent pill with a spring-sliding
 * active glass lens on the left, paired with a detached circular `+` glass button on the right.
 */
@Composable
fun LiquidNavBar(
    tab: Tab,
    onTab: (Tab) -> Unit,
    onNewJob: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val dark = isDarkFarmTheme()
    val entries = Tab.entries
    val selectedIndex = entries.indexOf(tab).coerceAtLeast(0)

    Row(
        modifier
            .padding(horizontal = 16.dp, vertical = 12.dp)
            .fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        BoxWithConstraints(
            Modifier
                .weight(1f)
                .height(62.dp)
                .liquidGlass(CircleShape, elevated = true)
                .padding(5.dp),
        ) {
            val slotWidth: Dp = maxWidth / entries.size
            val lensOffset by animateDpAsState(
                targetValue = slotWidth * selectedIndex,
                animationSpec = spring(
                    dampingRatio = 0.72f,
                    stiffness = 380f,
                ),
                label = "navLensOffset",
            )

            // Sliding frosted lens behind the selected tab.
            val lensFill = if (dark) {
                Brush.verticalGradient(
                    0f to Color(0x38FFFFFF),
                    1f to Color(0x1CFFFFFF),
                )
            } else {
                Brush.verticalGradient(
                    0f to Color(0xFFE7ECF3),
                    1f to Color(0xFFDDE4EE),
                )
            }
            val lensRim = if (dark) {
                Brush.verticalGradient(0f to Color(0x4DFFFFFF), 1f to Color(0x10FFFFFF))
            } else {
                Brush.verticalGradient(0f to Color(0xCCFFFFFF), 1f to Color(0x14000000))
            }

            Box(
                Modifier
                    .offset(x = lensOffset)
                    .width(slotWidth)
                    .fillMaxHeight()
                    .clip(CircleShape)
                    .background(lensFill)
                    .border(0.75.dp, lensRim, CircleShape),
            )

            Row(Modifier.fillMaxSize().selectableGroup()) {
                entries.forEach { entry ->
                    val selected = entry == tab
                    val interaction = remember { MutableInteractionSource() }
                    val pressed by interaction.collectIsPressedAsState()
                    val color by animateColorAsState(
                        targetValue = if (selected) {
                            if (dark) farmColors.accent else MaterialTheme.colorScheme.onSurface
                        } else {
                            farmColors.mutedForeground
                        },
                        animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
                        label = "tabColor",
                    )
                    val iconScale by animateFloatAsState(
                        targetValue = if (pressed) 0.88f else if (selected) 1.07f else 1f,
                        animationSpec = spring(
                            dampingRatio = Spring.DampingRatioMediumBouncy,
                            stiffness = Spring.StiffnessMedium,
                        ),
                        label = "tabIconScale",
                    )
                    Column(
                        Modifier
                            .weight(1f)
                            .fillMaxHeight()
                            .clip(CircleShape)
                            .selectable(
                                selected = selected,
                                interactionSource = interaction,
                                indication = null,
                                role = Role.Tab,
                            ) { onTab(entry) },
                        verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Icon(
                            painterResource(entry.icon),
                            contentDescription = null,
                            modifier = Modifier
                                .size(19.dp)
                                .graphicsLayer {
                                    scaleX = iconScale
                                    scaleY = iconScale
                                },
                            tint = color,
                        )
                        Text(
                            entry.label,
                            color = color,
                            fontSize = 10.sp,
                            lineHeight = 12.sp,
                            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                            maxLines = 1,
                        )
                    }
                }
            }
        }

        // Detached circular `+` New Job Liquid Glass button.
        val fabInteraction = remember { MutableInteractionSource() }
        val fabPressed by fabInteraction.collectIsPressedAsState()
        Box(
            Modifier
                .size(62.dp)
                .springPress(fabPressed, pressedScale = 0.88f)
                .liquidGlass(CircleShape, elevated = true)
                .clickable(
                    interactionSource = fabInteraction,
                    indication = null,
                    role = Role.Button,
                    onClick = onNewJob,
                )
                .semantics { contentDescription = "New job" },
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                painterResource(R.drawable.ic_plus),
                contentDescription = "New job",
                modifier = Modifier.size(24.dp),
                tint = if (dark) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurface,
            )
        }
    }
}

/**
 * Craft-inspired top-right floating two-action glass capsule for quick access to
 * Connectors and Coordinator Settings.
 */
@Composable
fun TopGlassActions(
    onConnectors: () -> Unit,
    onSettings: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier
            .height(40.dp)
            .liquidGlass(CircleShape, elevated = false)
            .padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        GlassActionIcon(R.drawable.ic_plug, "Connectors", onConnectors)
        GlassActionIcon(R.drawable.ic_settings, "Coordinator settings", onSettings)
    }
}

@Composable
private fun GlassActionIcon(icon: Int, description: String, onClick: () -> Unit) {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    Box(
        Modifier
            .size(34.dp)
            .springPress(pressed, pressedScale = 0.86f)
            .clip(CircleShape)
            .clickable(interactionSource = interaction, indication = null, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            painterResource(icon),
            contentDescription = description,
            modifier = Modifier.size(18.dp),
            tint = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.86f),
        )
    }
}
