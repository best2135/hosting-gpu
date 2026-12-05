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
 * Pure, crystal-clear AGSL (API 33+) Liquid Glass optical shader.
 *
 * Keeps the glass center pristine and haze-free while concentrating optical refraction,
 * subtle RGB chromatic dispersion, and razor-sharp 45° diagonal Fresnel specular
 * reflections along the curved rim and sliding droplet lens.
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
    float eps = 1.2;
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

    // Tight optical bevel right at the glass edge (pure & clear in the middle).
    float edgeDepth = max(-dist, 0.0);
    float bevel = clamp(1.0 - edgeDepth / 14.0, 0.0, 1.0);
    float bend = bevel * bevel * bevel;

    // Subtle convex glass refraction along the curved rim.
    float2 baseUv = fragCoord - normal * (13.0 * bend) - p * 0.018;

    // Active sliding droplet lens: tight optical refraction right along the droplet edge.
    float lensBevel = 0.0;
    if (lensCenterX >= 0.0 && lensHalfWidth > 0.0) {
        float2 lp = float2(fragCoord.x - lensCenterX * resolution.x, p.y);
        float2 lb = float2(lensHalfWidth * resolution.x * (1.0 + 0.07 * lensStretch), max(halfSize.y - 5.0, 2.0));
        float lr = min(lb.x, lb.y);
        float ld = sdRoundRect(lp, lb, lr);
        float inLens = smoothstep(1.0, -1.0, ld);
        float lDepth = max(-ld, 0.0);
        lensBevel = clamp(1.0 - lDepth / 9.0, 0.0, 1.0) * inLens;
        float2 lNorm = gradRoundRect(lp, lb, lr);
        baseUv -= lNorm * ((7.5 + 5.5 * lensStretch) * lensBevel * lensBevel);
    }

    // Crisp chromatic dispersion strictly on the curved glass bevel.
    float disp = (2.4 * bend) + (1.4 * lensBevel * lensBevel * (0.5 + lensStretch));
    float2 uvR = clamp(baseUv - normal * disp, float2(0.0), resolution);
    float2 uvG = clamp(baseUv, float2(0.0), resolution);
    float2 uvB = clamp(baseUv + normal * disp, float2(0.0), resolution);

    half4 sR = content.eval(uvR);
    half4 sG = content.eval(uvG);
    half4 sB = content.eval(uvB);
    half3 refracted = half3(sR.r, sG.g, sB.b);

    // Clean vibrancy boost so underlying colors stay jewel-like, never muddy.
    half luma = dot(refracted, half3(0.2126, 0.7152, 0.0722));
    refracted = clamp(mix(half3(luma), refracted, half(1.20)), half3(0.0), half3(1.0));

    // Sheer, crystal-clear glass body tint (no foggy haze).
    half3 glassTint = mix(half3(0.99, 0.995, 1.0), half3(0.07, 0.08, 0.10), half(darkMode));
    half tintAlpha = mix(half(0.40), half(0.24), half(darkMode));
    half3 col = mix(refracted, glassTint, tintAlpha);

    // Razor-sharp 45° opposing diagonal Fresnel specular rim (top-left + bottom-right).
    float razorRim = smoothstep(4.0, 0.0, edgeDepth);
    float diagTopLeft = pow(clamp(dot(normal, normalize(float2(-0.55, -0.83))), 0.0, 1.0), 1.6);
    float diagBotRight = pow(clamp(dot(normal, normalize(float2(0.55, 0.83))), 0.0, 1.0), 2.0);
    half rimHighlight = half(razorRim * (0.08 + 0.55 * diagTopLeft + 0.28 * diagBotRight));
    half rimGain = mix(half(0.95), half(0.45), half(darkMode));
    col += half3(1.0) * rimHighlight * rimGain;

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

/**
 * Records the wrapped screen content into [backdrop] every frame so floating glass pills can refract it live.
 * The layer starts from [background], so glass over empty space samples the page color rather than transparent black.
 */
fun Modifier.liquidBackdropSource(backdrop: LiquidBackdropState, background: Color): Modifier =
    this
        .onGloballyPositioned { backdrop.rootOrigin = it.boundsInRoot().topLeft }
        .drawWithContent {
            backdrop.layer.record {
                drawRect(background)
                this@drawWithContent.drawContent()
            }
            drawLayer(backdrop.layer)
        }

@Composable
fun isDarkFarmTheme(): Boolean = MaterialTheme.colorScheme.background.luminance() < 0.5f

/**
 * Builds the chained GPU RenderEffect (silky micro-blur -> pristine AGSL refraction & dispersion)
 * on API 33+, falling back to micro-blur on API 31–32 or null on older devices / Robolectric.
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
        null
    }
}

/**
 * Pure, crystal-clear Liquid Glass surface. Uses a tight micro-blur + AGSL refraction shader
 * on API 33+ and a crisp 45° diagonal hairline specular rim with zero foggy white haze.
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
    // Tight 7dp blur keeps glass crystal-clear and luminous rather than muddy grey.
    val blurPx = with(density) { 7.dp.toPx() }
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

    val shadowColor = if (dark) Color(0x99000000) else Color(0x1A0F172A)
    // Opposing 45° diagonal specular glass edge: crisp top-left + subtle bottom-right bounce.
    val rimBrush = if (dark) {
        Brush.linearGradient(
            0.0f to Color(0x52FFFFFF),
            0.30f to Color(0x14FFFFFF),
            0.68f to Color(0x0AFFFFFF),
            1.0f to Color(0x36FFFFFF),
        )
    } else {
        // A faint cool edge keeps white glass defined on a white page without reading as a grey outline.
        Brush.linearGradient(
            0.0f to Color(0xFFFFFFFF),
            0.35f to Color(0x140F172A),
            0.70f to Color(0x0D0F172A),
            1.0f to Color(0xE6FFFFFF),
        )
    }

    Box(
        modifier = modifier
            .onGloballyPositioned { coords ->
                boundsInRoot = coords.boundsInRoot()
                pixelSize = coords.size
            }
            .shadow(
                elevation = if (elevated) (if (dark) 14.dp else 10.dp) else 3.dp,
                shape = shape,
                ambientColor = shadowColor,
                spotColor = shadowColor,
            )
            .clip(shape),
    ) {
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
                Color(0xE0141519)
            } else {
                Color(0xF2FFFFFF)
            }
            Box(Modifier.matchParentSize().background(fallbackFill))
        }

        // Crisp 0.85dp diagonal specular border only, no hazy interior fill.
        Box(
            Modifier
                .matchParentSize()
                .border(0.85.dp, rimBrush, shape),
        )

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
 * Pristine Craft / iOS 26-style Liquid Glass bottom bar powered by real AGSL backdrop refraction:
 * - Left pill: crystal-clear refracting glass capsule with 4 tabs and a drag-scrubbable sliding glass pill.
 * - Right circle: detached circular refracting Liquid Glass `+` button for launching a New Job.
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

    var dragging by remember { mutableStateOf(false) }
    var dragFraction by remember { mutableFloatStateOf(selectedIndex.toFloat()) }
    var dragVelocityBoost by remember { mutableFloatStateOf(0f) }

    val targetFraction = if (dragging) dragFraction else selectedIndex.toFloat()
    val animatedIndex by animateFloatAsState(
        targetValue = targetFraction,
        animationSpec = spring(
            dampingRatio = if (dragging) 0.92f else 0.70f,
            stiffness = if (dragging) 900f else 380f,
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
                .height(60.dp),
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

                // Clean, whisper-thin active glass capsule matching Apple / Dribbble Liquid Glass.
                val lensFill = if (dark) Color(0x1CFFFFFF) else Color(0x0F0E1015)
                val lensRim = if (dark) {
                    Brush.linearGradient(
                        0.0f to Color(0x40FFFFFF),
                        0.45f to Color(0x0DFFFFFF),
                        1.0f to Color(0x26FFFFFF),
                    )
                } else {
                    Brush.linearGradient(
                        0.0f to Color(0xB3FFFFFF),
                        0.50f to Color(0x0A0E1015),
                        1.0f to Color(0x99FFFFFF),
                    )
                }

                Box(
                    Modifier
                        .offset(x = lensOffset)
                        .width(slotWidth)
                        .fillMaxHeight()
                        .graphicsLayer {
                            scaleX = 1f + 0.08f * lensStretch
                            scaleY = 1f - 0.04f * lensStretch
                        }
                        .clip(CircleShape)
                        .background(lensFill)
                        .border(0.75.dp, lensRim, CircleShape),
                )

                Row(Modifier.fillMaxSize().selectableGroup()) {
                    entries.forEachIndexed { idx, entry ->
                        val active = if (dragging) dragFraction.roundToInt() == idx else entry == tab
                        val interaction = remember { MutableInteractionSource() }
                        val pressed by interaction.collectIsPressedAsState()
                        val color by animateColorAsState(
                            targetValue = if (active) {
                                if (dark) Color.White else Color(0xFF0E1015)
                            } else {
                                if (dark) Color(0xA6FFFFFF) else Color(0xFF5E636B)
                            },
                            animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
                            label = "tabColor",
                        )
                        val iconScale by animateFloatAsState(
                            targetValue = if (pressed) 0.86f else if (active) 1.07f else 1f,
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
                            verticalArrangement = Arrangement.spacedBy(3.dp, Alignment.CenterVertically),
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Icon(
                                painterResource(entry.icon),
                                contentDescription = null,
                                modifier = Modifier
                                    .size(20.dp)
                                    .graphicsLayer {
                                        scaleX = iconScale
                                        scaleY = iconScale
                                    },
                                tint = color,
                            )
                            Text(
                                entry.label,
                                color = color,
                                fontSize = 10.5.sp,
                                lineHeight = 12.sp,
                                letterSpacing = 0.01.sp,
                                fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
        }

        // Detached circular `+` New Job Liquid Glass button.
        val fabInteraction = remember { MutableInteractionSource() }
        val fabPressed by fabInteraction.collectIsPressedAsState()
        LiquidGlassSurface(
            modifier = Modifier
                .size(60.dp)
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
                    tint = if (dark) Color.White else Color(0xFF0E1015),
                )
            }
        }
    }
}

/**
 * Pristine top-right floating two-action glass capsule for quick access to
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
            Modifier.fillMaxHeight().padding(horizontal = 3.dp),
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
