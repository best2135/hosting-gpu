package dev.hostinggpu.app

import android.graphics.RenderEffect
import android.graphics.RuntimeShader
import android.graphics.Shader
import android.os.Build
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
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
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.asComposeRenderEffect
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.layer.GraphicsLayer
import androidx.compose.ui.graphics.layer.drawLayer
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.rememberGraphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * AGSL (Android Graphics Shading Language, API 33+) optical Liquid Glass shader.
 *
 * Applies curved-bevel SDF refraction, chromatic dispersion (RGB edge splitting),
 * vibrancy boost, directional Fresnel specular rim lighting, and an interactive
 * sliding magnification lens over the live blurred backdrop behind the pill.
 */
private const val LIQUID_GLASS_AGSL = """
uniform shader content;
uniform float2 resolution;
uniform float cornerRadius;
uniform float darkMode;
uniform float lensCenterX;
uniform float lensHalfWidth;
uniform float lensStretch;

float sdRoundRect(float2 p, float2 b, float r) {
    float2 q = abs(p) - b + float2(r);
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

float2 gradRoundRect(float2 p, float2 b, float r) {
    float eps = 1.5;
    float dx = sdRoundRect(p + float2(eps, 0.0), b, r) - sdRoundRect(p - float2(eps, 0.0), b, r);
    float dy = sdRoundRect(p + float2(0.0, eps), b, r) - sdRoundRect(p - float2(0.0, eps), b, r);
    float len = max(length(float2(dx, dy)), 0.0001);
    return float2(dx, dy) / len;
}

half4 main(float2 fragCoord) {
    float2 halfSize = max(resolution * 0.5, float2(1.0));
    float2 p = fragCoord - halfSize;
    float r = min(cornerRadius, min(halfSize.x, halfSize.y));

    float dist = sdRoundRect(p, halfSize, r);
    float2 normal = gradRoundRect(p, halfSize, r);

    // Distance inward from the glass bevel (0 at rim, positive inside).
    float edgeDepth = max(-dist, 0.0);
    float rimWidth = min(r * 0.9, 30.0);
    float rimFactor = clamp(1.0 - edgeDepth / max(rimWidth, 1.0), 0.0, 1.0);
    float bend = rimFactor * rimFactor * (3.0 - 2.0 * rimFactor);

    // Curved-edge Snell-like optical refraction + gentle dome magnification.
    float2 baseUv = fragCoord - normal * (16.0 * bend) - p * (0.04 * (1.0 - rimFactor));

    // Active sliding tab droplet lens: bends & magnifies the backdrop inside the lens.
    float inLens = 0.0;
    float lensRim = 0.0;
    if (lensCenterX >= 0.0 && lensHalfWidth > 0.0) {
        float2 lp = float2(fragCoord.x - lensCenterX * resolution.x, p.y);
        float2 lb = float2(lensHalfWidth * resolution.x * (1.0 + 0.08 * lensStretch), max(halfSize.y - 5.0, 2.0));
        float lr = min(lb.x, lb.y);
        float ld = sdRoundRect(lp, lb, lr);
        inLens = smoothstep(1.5, -1.5, ld);
        float lDepth = max(-ld, 0.0);
        lensRim = clamp(1.0 - lDepth / 14.0, 0.0, 1.0) * inLens;
        float2 lNorm = gradRoundRect(lp, lb, lr);
        baseUv -= lNorm * ((10.0 + 7.0 * lensStretch) * lensRim * lensRim);
    }

    // Prismatic chromatic dispersion (R/G/B offset along curved glass edges).
    float disp = (3.2 * bend) + (2.0 * lensRim * (0.5 + lensStretch));
    float2 uvR = clamp(baseUv - normal * disp, float2(0.0), resolution);
    float2 uvG = clamp(baseUv, float2(0.0), resolution);
    float2 uvB = clamp(baseUv + normal * disp, float2(0.0), resolution);

    half4 sR = content.eval(uvR);
    half4 sG = content.eval(uvG);
    half4 sB = content.eval(uvB);
    half3 refracted = half3(sR.r, sG.g, sB.b);

    // Saturation boost so live content colors glow richly through the glass.
    half luma = dot(refracted, half3(0.2126, 0.7152, 0.0722));
    refracted = clamp(mix(half3(luma), refracted, half(1.28)), half3(0.0), half3(1.0));

    // Frosted glass body tint.
    half3 glassTint = mix(half3(0.97, 0.98, 1.0), half3(0.06, 0.07, 0.09), half(darkMode));
    half tintAlpha = mix(half(0.40), half(0.32), half(darkMode));
    half3 col = mix(refracted, glassTint, tintAlpha);

    // Directional Fresnel specular rim (crisp top-left highlight + subtle bottom bounce).
    float topLight = clamp(dot(normal, normalize(float2(-0.22, -0.97))), 0.0, 1.0);
    float botBounce = clamp(dot(normal, normalize(float2(0.18, 0.98))), 0.0, 1.0);
    float sharpRim = pow(rimFactor, 3.4);
    float softSheen = pow(rimFactor, 1.8);

    half topSpec = half((sharpRim * 0.56 + softSheen * 0.10) * (0.35 + 0.65 * topLight));
    half botSpec = half(sharpRim * 0.18 * botBounce);
    float topCaustic = smoothstep(0.0, -halfSize.y, p.y) * mix(0.07, 0.03, darkMode);

    half specGain = mix(half(0.86), half(0.42), half(darkMode));
    col += half3(1.0) * (topSpec + botSpec) * specGain + half3(topCaustic);

    // Sliding droplet lens specular rim & subtle inner luminosity.
    if (inLens > 0.01) {
        half3 lensFill = mix(half3(0.86, 0.91, 0.98), half3(0.92, 0.97, 1.0), half(darkMode));
        half fillAmt = mix(half(0.30), half(0.07), half(darkMode)) * half(inLens);
        col = mix(col, lensFill, fillAmt);
        col += half3(1.0) * half(pow(lensRim, 2.8) * mix(0.40, 0.18, darkMode));
    }

    return half4(clamp(col, half3(0.0), half3(1.0)), half(1.0));
}
"""

/** Holds the live recorded screen backdrop layer and its root coordinate origin. */
@Stable
class LiquidBackdropState(val layer: GraphicsLayer) {
    var rootOrigin by mutableStateOf(Offset.Zero)
}

@Composable
fun rememberLiquidBackdropState(): LiquidBackdropState {
    val layer = rememberGraphicsLayer()
    return remember(layer) { LiquidBackdropState(layer) }
}

/** Records the wrapped screen content into [backdrop] every frame so floating glass pills can refract it live. */
fun Modifier.liquidBackdropSource(backdrop: LiquidBackdropState): Modifier =
    this
        .onGloballyPositioned { backdrop.rootOrigin = it.boundsInRoot().topLeft }
        .drawWithContent {
            backdrop.layer.record {
                this@drawWithContent.drawContent()
            }
            drawLayer(backdrop.layer)
        }

@Composable
fun isDarkFarmTheme(): Boolean = MaterialTheme.colorScheme.background.luminance() < 0.5f

/**
 * Builds the chained GPU RenderEffect (Gaussian blur -> AGSL refraction & chromatic dispersion)
 * on API 33+, falling back to Gaussian blur on API 31–32 or null on older devices / Robolectric.
 */
private fun buildLiquidGlassRenderEffect(
    size: IntSize,
    cornerRadiusPx: Float,
    dark: Boolean,
    blurRadiusPx: Float,
    lensCenterX: Float = -1f,
    lensHalfWidth: Float = 0f,
    lensStretch: Float = 0f,
): androidx.compose.ui.graphics.RenderEffect? {
    if (size.width <= 0 || size.height <= 0) return null
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return null
    return try {
        val blur = RenderEffect.createBlurEffect(blurRadiusPx, blurRadiusPx, Shader.TileMode.CLAMP)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val shader = RuntimeShader(LIQUID_GLASS_AGSL).apply {
                setFloatUniform("resolution", size.width.toFloat(), size.height.toFloat())
                setFloatUniform("cornerRadius", cornerRadiusPx)
                setFloatUniform("darkMode", if (dark) 1f else 0f)
                setFloatUniform("lensCenterX", lensCenterX)
                setFloatUniform("lensHalfWidth", lensHalfWidth)
                setFloatUniform("lensStretch", lensStretch)
            }
            val refraction = RenderEffect.createRuntimeShaderEffect(shader, "content")
            RenderEffect.createChainEffect(refraction, blur).asComposeRenderEffect()
        } else {
            blur.asComposeRenderEffect()
        }
    } catch (_: Throwable) {
        // Software / Robolectric environments without native RuntimeShader gracefully use the layered glass overlay.
        null
    }
}

/**
 * Floating Liquid Glass surface container. When [backdrop] is provided and the device supports
 * API 33+ AGSL shaders, the live scrolling content behind this container is blurred, optically
 * refracted along the curved rim, and split with subtle chromatic dispersion in real time.
 */
@Composable
fun LiquidGlassSurface(
    modifier: Modifier = Modifier,
    shape: Shape = CircleShape,
    backdrop: LiquidBackdropState? = null,
    elevated: Boolean = true,
    lensCenterX: Float = -1f,
    lensHalfWidth: Float = 0f,
    lensStretch: Float = 0f,
    content: @Composable BoxScope.() -> Unit,
) {
    val dark = isDarkFarmTheme()
    val density = LocalDensity.current
    val blurPx = with(density) { 18.dp.toPx() }
    var boundsInRoot by remember { mutableStateOf(Rect.Zero) }
    var pixelSize by remember { mutableStateOf(IntSize.Zero) }

    val cornerPx = minOf(pixelSize.width, pixelSize.height) * 0.5f
    val glassEffect = if (backdrop != null) {
        remember(pixelSize, dark, lensCenterX, lensHalfWidth, lensStretch) {
            buildLiquidGlassRenderEffect(
                size = pixelSize,
                cornerRadiusPx = cornerPx,
                dark = dark,
                blurRadiusPx = blurPx,
                lensCenterX = lensCenterX,
                lensHalfWidth = lensHalfWidth,
                lensStretch = lensStretch,
            )
        }
    } else {
        null
    }

    val shadowColor = if (dark) Color(0xAA000000) else Color(0x300F172A)
    val rimBrush = if (dark) {
        Brush.verticalGradient(
            0f to Color(0x5EFFFFFF),
            0.35f to Color(0x22FFFFFF),
            0.78f to Color(0x10FFFFFF),
            1f to Color(0x26FFFFFF),
        )
    } else {
        Brush.verticalGradient(
            0f to Color(0xFFFFFFFF),
            0.40f to Color(0x24000000),
            0.85f to Color(0x12000000),
            1f to Color(0x33FFFFFF),
        )
    }

    Box(
        modifier = modifier
            .onGloballyPositioned { coords ->
                boundsInRoot = coords.boundsInRoot()
                pixelSize = coords.size
            }
            .shadow(
                elevation = if (elevated) 16.dp else 6.dp,
                shape = shape,
                ambientColor = shadowColor,
                spotColor = shadowColor,
            )
            .clip(shape),
    ) {
        // Layer 1: Live refracted & blurred backdrop (GPU AGSL shader on API 33+, frosted glass fallback otherwise).
        if (backdrop != null && glassEffect != null) {
            Box(
                Modifier
                    .matchParentSize()
                    .graphicsLayer {
                        renderEffect = glassEffect
                        clip = true
                    }
                    .drawBehind {
                        val dx = boundsInRoot.left - backdrop.rootOrigin.x
                        val dy = boundsInRoot.top - backdrop.rootOrigin.y
                        translate(left = -dx, top = -dy) {
                            drawLayer(backdrop.layer)
                        }
                    },
            )
        } else {
            val fallbackFill = if (dark) {
                Brush.verticalGradient(
                    0f to Color(0xDF2A2E37),
                    0.45f to Color(0xD41B1E24),
                    1f to Color(0xDF13151A),
                )
            } else {
                Brush.verticalGradient(
                    0f to Color(0xF0FFFFFF),
                    0.50f to Color(0xE2F4F7FC),
                    1f to Color(0xE6E9EEF6),
                )
            }
            Box(Modifier.matchParentSize().background(fallbackFill))
        }

        // Layer 2: Subtle specular top-caustic sheen & prismatic hairline rim.
        Box(
            Modifier
                .matchParentSize()
                .background(
                    Brush.verticalGradient(
                        0f to Color.White.copy(alpha = if (dark) 0.12f else 0.36f),
                        0.28f to Color.Transparent,
                        0.82f to Color.Transparent,
                        1f to Color.White.copy(alpha = if (dark) 0.05f else 0.14f),
                    ),
                )
                .border(1.dp, rimBrush, shape),
        )

        // Layer 3: Foreground controls (tabs / icons).
        content()
    }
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
 * Craft-inspired Liquid Glass bottom bar powered by real AGSL backdrop refraction shaders:
 * - Left pill: translucent refracting glass capsule holding 4 tabs with a spring-gliding
 *   and drag-scrubbable optical droplet lens.
 * - Right circle: detached refracting Liquid Glass `+` button for launching a New Job.
 */
@Composable
fun LiquidNavBar(
    tab: Tab,
    onTab: (Tab) -> Unit,
    onNewJob: () -> Unit,
    backdrop: LiquidBackdropState? = null,
    modifier: Modifier = Modifier,
) {
    val dark = isDarkFarmTheme()
    val entries = Tab.entries
    val selectedIndex = entries.indexOf(tab).coerceAtLeast(0)

    // Interactive drag-to-scrub state so dragging a finger across the pill glides the liquid lens live.
    var dragging by remember { mutableStateOf(false) }
    var dragFraction by remember { mutableFloatStateOf(selectedIndex.toFloat()) }
    var dragVelocityBoost by remember { mutableFloatStateOf(0f) }

    val targetFraction = if (dragging) dragFraction else selectedIndex.toFloat()
    val animatedIndex by animateFloatAsState(
        targetValue = targetFraction,
        animationSpec = spring(
            dampingRatio = if (dragging) 0.92f else 0.68f,
            stiffness = if (dragging) 900f else 360f,
        ),
        label = "navLensIndex",
    )
    val lensStretch by animateFloatAsState(
        targetValue = if (dragging) (0.35f + dragVelocityBoost).coerceAtMost(1f)
        else (abs(animatedIndex - selectedIndex) * 1.4f).coerceAtMost(1f),
        animationSpec = spring(dampingRatio = 0.65f, stiffness = 420f),
        label = "navLensStretch",
    )

    val normLensCenterX = (animatedIndex + 0.5f) / entries.size
    val normLensHalfWidth = 0.5f / entries.size

    Row(
        modifier
            .padding(horizontal = 16.dp, vertical = 12.dp)
            .fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        LiquidGlassSurface(
            modifier = Modifier
                .weight(1f)
                .height(62.dp),
            shape = CircleShape,
            backdrop = backdrop,
            elevated = true,
            lensCenterX = normLensCenterX,
            lensHalfWidth = normLensHalfWidth,
            lensStretch = lensStretch,
        ) {
            BoxWithConstraints(
                Modifier
                    .fillMaxSize()
                    .pointerInput(entries.size) {
                        detectHorizontalDragGestures(
                            onDragStart = { offset ->
                                dragging = true
                                dragVelocityBoost = 0.25f
                                dragFraction = ((offset.x / size.width.coerceAtLeast(1)) * entries.size - 0.5f)
                                    .coerceIn(0f, (entries.size - 1).toFloat())
                            },
                            onHorizontalDrag = { change, dragAmount ->
                                change.consume()
                                dragVelocityBoost = (abs(dragAmount) / 28f).coerceAtMost(0.75f)
                                dragFraction = ((change.position.x / size.width.coerceAtLeast(1)) * entries.size - 0.5f)
                                    .coerceIn(0f, (entries.size - 1).toFloat())
                            },
                            onDragEnd = {
                                val landed = dragFraction.roundToInt().coerceIn(0, entries.lastIndex)
                                dragging = false
                                dragVelocityBoost = 0f
                                onTab(entries[landed])
                            },
                            onDragCancel = {
                                dragging = false
                                dragVelocityBoost = 0f
                            },
                        )
                    }
                    .padding(5.dp),
            ) {
                val slotWidth: Dp = maxWidth / entries.size
                val lensOffset by animateDpAsState(
                    targetValue = slotWidth * animatedIndex,
                    animationSpec = spring(dampingRatio = 0.95f, stiffness = 1200f),
                    label = "lensOverlayOffset",
                )

                // Visible frosted droplet lens rim + subtle sheen (pairs with the AGSL shader lens underneath).
                val lensFill = if (dark) {
                    Brush.verticalGradient(0f to Color(0x1AFFFFFF), 1f to Color(0x08FFFFFF))
                } else {
                    Brush.verticalGradient(0f to Color(0x88FFFFFF), 1f to Color(0x5CD8E2F0))
                }
                val lensRim = if (dark) {
                    Brush.verticalGradient(0f to Color(0x3DFFFFFF), 1f to Color(0x10FFFFFF))
                } else {
                    Brush.verticalGradient(0f to Color(0xEEFFFFFF), 1f to Color(0x1E000000))
                }

                Box(
                    Modifier
                        .offset(x = lensOffset)
                        .width(slotWidth)
                        .fillMaxHeight()
                        .graphicsLayer {
                            scaleX = 1f + 0.08f * lensStretch
                            scaleY = 1f - 0.05f * lensStretch
                        }
                        .clip(CircleShape)
                        .background(lensFill)
                        .border(0.85.dp, lensRim, CircleShape),
                )

                Row(Modifier.fillMaxSize().selectableGroup()) {
                    entries.forEachIndexed { idx, entry ->
                        val active = if (dragging) dragFraction.roundToInt() == idx else entry == tab
                        val interaction = remember { MutableInteractionSource() }
                        val pressed by interaction.collectIsPressedAsState()
                        val color by animateColorAsState(
                            targetValue = if (active) {
                                if (dark) farmColors.accent else Color(0xFF0A66C2)
                            } else {
                                farmColors.mutedForeground
                            },
                            animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
                            label = "tabColor",
                        )
                        val iconScale by animateFloatAsState(
                            targetValue = if (pressed) 0.86f else if (active) 1.09f else 1f,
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
                                    selected = active,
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
                                fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
        }

        // Detached circular `+` New Job Liquid Glass button with its own refracting shader surface.
        val fabInteraction = remember { MutableInteractionSource() }
        val fabPressed by fabInteraction.collectIsPressedAsState()
        LiquidGlassSurface(
            modifier = Modifier
                .size(62.dp)
                .springPress(fabPressed, pressedScale = 0.87f)
                .clickable(
                    interactionSource = fabInteraction,
                    indication = null,
                    role = Role.Button,
                    onClick = onNewJob,
                )
                .semantics { contentDescription = "New job" },
            shape = CircleShape,
            backdrop = backdrop,
            elevated = true,
        ) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Icon(
                    painterResource(R.drawable.ic_plus),
                    contentDescription = "New job",
                    modifier = Modifier.size(24.dp),
                    tint = MaterialTheme.colorScheme.onSurface,
                )
            }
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
    LiquidGlassSurface(
        modifier = modifier.height(40.dp),
        shape = CircleShape,
        backdrop = null,
        elevated = false,
    ) {
        Row(
            Modifier.fillMaxHeight().padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            GlassActionIcon(R.drawable.ic_plug, "Connectors", onConnectors)
            GlassActionIcon(R.drawable.ic_settings, "Coordinator settings", onSettings)
        }
    }
}

@Composable
private fun GlassActionIcon(icon: Int, description: String, onClick: () -> Unit) {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    Box(
        Modifier
            .size(34.dp)
            .springPress(pressed, pressedScale = 0.85f)
            .clip(CircleShape)
            .clickable(interactionSource = interaction, indication = null, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            painterResource(icon),
            contentDescription = description,
            modifier = Modifier.size(18.dp),
            tint = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.88f),
        )
    }
}
