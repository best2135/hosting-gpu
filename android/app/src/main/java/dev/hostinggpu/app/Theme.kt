package dev.hostinggpu.app

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp

// sRGB conversions of the oklch tokens in the dashboard's web/src/index.css.

/** Dashboard tokens that Material's ColorScheme has no slot for. */
@Immutable
data class FarmColors(
    val border: Color,
    val muted: Color,
    val mutedForeground: Color,
    val idle: Color,
    val idleFg: Color,
    val busy: Color,
    val busyFg: Color,
    val paused: Color,
    val pausedFg: Color,
    val offline: Color,
    val offlineFg: Color,
    val failed: Color,
    val accent: Color,
    /** Bar tracks. */
    val track: Color,
    /** The floating nav, which content scrolls under. */
    val raised: Color,
    /** The selected tab and filter, and your own messages. */
    val selected: Color,
)

private val LightFarm = FarmColors(
    border = Color(0xFFE3E5E9),
    muted = Color(0xFFF3F4F6),
    mutedForeground = Color(0xFF67696C),
    idle = Color(0xFF00AD65),
    idleFg = Color(0xFF006D48),
    busy = Color(0xFF008FDB),
    busyFg = Color(0xFF00609D),
    paused = Color(0xFFF19700),
    pausedFg = Color(0xFF994A00),
    offline = Color(0xFF9E9E9E),
    offlineFg = Color(0xFF555555),
    failed = Color(0xFFE7000B),
    accent = Color(0xFF06B6D4),
    track = Color(0xFFE5E7EB),
    raised = Color(0xEBFFFFFF),
    selected = Color(0xFFE9EBEF),
)

private val DarkFarm = FarmColors(
    border = Color(0x16FFFFFF),
    muted = Color(0xFF181A1C),
    mutedForeground = Color(0xFF999B9F),
    idle = Color(0xFF41CE90),
    idleFg = Color(0xFF7BE3B3),
    busy = Color(0xFF35B0F1),
    busyFg = Color(0xFF81D3FD),
    paused = Color(0xFFF9AD26),
    pausedFg = Color(0xFFF8CF68),
    offline = Color(0xFF717171),
    offlineFg = Color(0xFFA4A4A4),
    failed = Color(0xFFFF6467),
    accent = Color(0xFF22D3EE),
    track = Color(0xFF24262A),
    raised = Color(0xEB1C1D21),
    selected = Color(0xFF2A2C31),
)

private val LightScheme = lightColorScheme(
    primary = Color(0xFF17181B),
    onPrimary = Color(0xFFFAFAFA),
    primaryContainer = Color(0xFFEEF0F3),
    onPrimaryContainer = Color(0xFF17181B),
    secondary = Color(0xFF17181B),
    onSecondary = Color(0xFFFAFAFA),
    secondaryContainer = Color(0xFFEEF0F3),
    onSecondaryContainer = Color(0xFF17181B),
    // A grouped-list canvas a step below white, so white cards read as raised without heavy borders.
    background = Color(0xFFF3F4F6),
    onBackground = Color(0xFF0E0F12),
    surface = Color(0xFFF3F4F6),
    onSurface = Color(0xFF0E0F12),
    surfaceVariant = Color(0xFFF1F2F5),
    onSurfaceVariant = Color(0xFF67696C),
    surfaceContainerLowest = Color(0xFFFFFFFF),
    surfaceContainerLow = Color(0xFFFFFFFF),
    surfaceContainer = Color(0xFFFFFFFF),
    surfaceContainerHigh = Color(0xFFFFFFFF),
    surfaceContainerHighest = Color(0xFFF1F2F5),
    outline = Color(0xFFD5D8DB),
    outlineVariant = Color(0xFFDFE1E5),
    error = Color(0xFFE7000B),
    onError = Color(0xFFFAFAFA),
)

private val DarkScheme = darkColorScheme(
    primary = Color(0xFFE5E8EC),
    onPrimary = Color(0xFF121417),
    primaryContainer = Color(0xFF1C1E21),
    onPrimaryContainer = Color(0xFFF2F3F6),
    secondary = Color(0xFFE5E8EC),
    onSecondary = Color(0xFF121417),
    secondaryContainer = Color(0xFF1C1E21),
    onSecondaryContainer = Color(0xFFF2F3F6),
    background = Color(0xFF07080B),
    onBackground = Color(0xFFF2F3F6),
    surface = Color(0xFF07080B),
    onSurface = Color(0xFFF2F3F6),
    surfaceVariant = Color(0xFF181A1C),
    onSurfaceVariant = Color(0xFF999B9F),
    surfaceContainerLowest = Color(0xFF0E0F12),
    surfaceContainerLow = Color(0xFF0E0F12),
    surfaceContainer = Color(0xFF0E0F12),
    surfaceContainerHigh = Color(0xFF131518),
    surfaceContainerHighest = Color(0xFF1C1E21),
    outline = Color(0x21FFFFFF),
    outlineVariant = Color(0x16FFFFFF),
    error = Color(0xFFFF6467),
    onError = Color(0xFF121417),
)

// Bundled from the rsms/inter and JetBrains/JetBrainsMono releases under the OFL, licenses in assets/licenses/.
val Inter = FontFamily(
    Font(R.font.inter_regular, FontWeight.Normal),
    Font(R.font.inter_medium, FontWeight.Medium),
    Font(R.font.inter_semibold, FontWeight.SemiBold),
    Font(R.font.inter_bold, FontWeight.Bold),
)

private val JetBrainsMono = FontFamily(
    Font(R.font.jetbrainsmono_regular, FontWeight.Normal),
    Font(R.font.jetbrainsmono_medium, FontWeight.Medium),
)

/** Inter is spaced for screens already, so Material's positive tracking goes. Titles tighten slightly. */
private fun TextStyle.inter(tracking: Double = 0.0) = copy(fontFamily = Inter, letterSpacing = tracking.em)

private val FarmTypography = Typography().run {
    copy(
        displayLarge = displayLarge.inter(-0.02),
        displayMedium = displayMedium.inter(-0.02),
        displaySmall = displaySmall.inter(-0.02),
        headlineLarge = headlineLarge.inter(-0.02),
        headlineMedium = headlineMedium.inter(-0.02),
        headlineSmall = headlineSmall.inter(-0.02).copy(fontWeight = FontWeight.Bold, fontSize = 24.sp),
        titleLarge = titleLarge.inter(-0.01).copy(fontWeight = FontWeight.SemiBold, fontSize = 20.sp),
        titleMedium = titleMedium.inter(-0.01).copy(fontWeight = FontWeight.SemiBold, fontSize = 15.sp),
        titleSmall = titleSmall.inter().copy(fontWeight = FontWeight.SemiBold),
        // Text without a style uses bodyLarge, so it sets the default size and line height.
        bodyLarge = bodyLarge.inter().copy(fontSize = 15.sp, lineHeight = 21.sp),
        bodyMedium = bodyMedium.inter().copy(fontSize = 14.sp, lineHeight = 20.sp),
        bodySmall = bodySmall.inter().copy(fontSize = 12.sp, lineHeight = 16.sp),
        labelLarge = labelLarge.inter(),
        labelMedium = labelMedium.inter(),
        labelSmall = labelSmall.inter(),
    )
}

/** Code, paths, URLs and logs, without ligatures so `://` and `->` read as typed. */
val Mono = TextStyle(fontFamily = JetBrainsMono, fontFeatureSettings = "tnum, calt 0, liga 0")

/** Metrics in Inter's tabular figures: they line up and keep their width as they change, without monospace gaps. */
val Tabular = TextStyle(fontFamily = Inter, fontFeatureSettings = "tnum")

val LocalFarmColors = staticCompositionLocalOf { LightFarm }

val farmColors: FarmColors
    @Composable get() = LocalFarmColors.current

/** The saved appearance. [System] follows the phone until the user picks [Light] or [Dark]. */
enum class ThemeMode {
    System,
    Light,
    Dark;

    fun isDark(systemDark: Boolean): Boolean = when (this) {
        System -> systemDark
        Light -> false
        Dark -> true
    }
}

@Composable
fun FarmTheme(mode: ThemeMode, content: @Composable () -> Unit) {
    val dark = mode.isDark(isSystemInDarkTheme())
    val scheme: ColorScheme = if (dark) DarkScheme else LightScheme
    CompositionLocalProvider(LocalFarmColors provides if (dark) DarkFarm else LightFarm) {
        MaterialTheme(colorScheme = scheme, typography = FarmTypography, content = content)
    }
}
