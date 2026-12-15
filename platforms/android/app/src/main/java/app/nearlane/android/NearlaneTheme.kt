package app.nearlane.android

import androidx.compose.foundation.isSystemInDarkTheme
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * Nearlane Mobile Design System (Material Design 3 + Strict 60/30/10 Hierarchy)
 *
 * - 60% Calm neutral base canvas (Warm Porcelain / Obsidian)
 * - 30% Crisp elevated tonal surfaces & high-contrast ink typography
 * - 10% Signal Vermilion reserved STRICTLY for primary CTA & brand signature
 * - Semantic colors separated from brand accent:
 *     - Emerald: online presence, verified My Fleet, completed transfers
 *     - Cobalt: informational states, active file/media categories, in-progress motion
 *     - Amber: pending approvals, warnings, manual attention
 *     - Crimson: genuine failures & destructive actions only
 */
@Immutable
data class NearlaneColors(
    val canvas: Color,
    val surface: Color,
    val surfaceSubtle: Color,
    val surfaceHigh: Color,
    val outlineSubtle: Color,
    val inkPrimary: Color,
    val inkSecondary: Color,
    val inkTertiary: Color,
    // 10% Brand Primary (CTAs & Near Dock mark only)
    val brand: Color,
    val brandContainer: Color,
    val onBrand: Color,
    // Semantic roles
    val trust: Color,
    val trustContainer: Color,
    val info: Color,
    val infoContainer: Color,
    val warning: Color,
    val warningContainer: Color,
    val danger: Color,
    val dangerContainer: Color,
    // Category subtle tint containers
    val catFile: Color,
    val catFileBg: Color,
    val catFolder: Color,
    val catFolderBg: Color,
    val catMedia: Color,
    val catMediaBg: Color,
    val catText: Color,
    val catTextBg: Color,
    val catClip: Color,
    val catClipBg: Color,
    val isDark: Boolean
)

val NearlaneLightColors = NearlaneColors(
    canvas = Color(0xFFF6F5F0),           // Warm Porcelain
    surface = Color(0xFFFFFFFF),          // Pure White Card
    surfaceSubtle = Color(0xFFEFEDE7),    // Tonal container (M3 surfaceContainerLow)
    surfaceHigh = Color(0xFFE7E4DC),      // Tonal pressed/chip (M3 surfaceContainerHigh)
    outlineSubtle = Color(0x1814161A),    // 9% hairline when needed
    inkPrimary = Color(0xFF14161A),       // 100% Carbon Ink
    inkSecondary = Color(0xFF5A606A),     // ~70% readable secondary
    inkTertiary = Color(0xFF8A909B),      // ~48% metadata / hints
    brand = Color(0xFFD93B18),            // Signal Vermilion (10% CTA only)
    brandContainer = Color(0x18D93B18),
    onBrand = Color(0xFFFFFFFF),
    trust = Color(0xFF15803D),            // Calm Emerald (Online / Fleet / Done)
    trustContainer = Color(0x1815803D),
    info = Color(0xFF2563EB),             // Cobalt Blue (Active / Info)
    infoContainer = Color(0x162563EB),
    warning = Color(0xFFD97706),          // Warm Amber (SAS / Pending / Warn)
    warningContainer = Color(0x1AD97706),
    danger = Color(0xFFDC2626),           // True Red (Failures / Revoke only)
    dangerContainer = Color(0x18DC2626),
    catFile = Color(0xFF2563EB),
    catFileBg = Color(0x142563EB),
    catFolder = Color(0xFFD97706),
    catFolderBg = Color(0x14D97706),
    catMedia = Color(0xFF7C3AED),
    catMediaBg = Color(0x147C3AED),
    catText = Color(0xFF0D9488),
    catTextBg = Color(0x140D9488),
    catClip = Color(0xFF475569),
    catClipBg = Color(0x14475569),
    isDark = false
)

val NearlaneDarkColors = NearlaneColors(
    canvas = Color(0xFF0E1014),           // Deep Obsidian
    surface = Color(0xFF171A21),          // Elevated Dark Card
    surfaceSubtle = Color(0xFF20242E),    // Tonal container
    surfaceHigh = Color(0xFF2A2F3C),      // Tonal chip/control
    outlineSubtle = Color(0x1FF3F4F6),    // Subtle 12% border
    inkPrimary = Color(0xFFF3F4F6),
    inkSecondary = Color(0xFFA0A7B4),
    inkTertiary = Color(0xFF6B7280),
    brand = Color(0xFFF05432),            // Vermilion Light
    brandContainer = Color(0x28F05432),
    onBrand = Color(0xFFFFFFFF),
    trust = Color(0xFF22C55E),
    trustContainer = Color(0x2222C55E),
    info = Color(0xFF60A5FA),
    infoContainer = Color(0x2260A5FA),
    warning = Color(0xFFFBBF24),
    warningContainer = Color(0x24FBBF24),
    danger = Color(0xFFF87171),
    dangerContainer = Color(0x26F87171),
    catFile = Color(0xFF60A5FA),
    catFileBg = Color(0x2060A5FA),
    catFolder = Color(0xFFFBBF24),
    catFolderBg = Color(0x20FBBF24),
    catMedia = Color(0xFFA78BFA),
    catMediaBg = Color(0x20A78BFA),
    catText = Color(0xFF2DD4BF),
    catTextBg = Color(0x202DD4BF),
    catClip = Color(0xFF94A3B8),
    catClipBg = Color(0x2094A3B8),
    isDark = true
)

/** 8-point spacing rhythm */
object Spacing {
    val xs = 4.dp
    val sm = 8.dp
    val md = 12.dp
    val base = 16.dp
    val lg = 24.dp
    val xl = 32.dp
}

val LocalNearlaneColors = staticCompositionLocalOf { NearlaneLightColors }

private val NearlaneTypography = Typography(
    headlineSmall = TextStyle(
        fontSize = 22.sp,
        lineHeight = 28.sp,
        fontWeight = FontWeight.Bold,
        letterSpacing = (-0.2).sp
    ),
    titleMedium = TextStyle(
        fontSize = 16.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.SemiBold
    ),
    titleSmall = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold
    ),
    bodyMedium = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.Normal
    ),
    bodySmall = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Normal
    ),
    labelLarge = TextStyle(
        fontSize = 14.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.SemiBold
    ),
    labelMedium = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Medium
    ),
    labelSmall = TextStyle(
        fontSize = 11.sp,
        lineHeight = 14.sp,
        fontWeight = FontWeight.Medium
    )
)

@Composable
fun NearlaneTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit
) {
    val colors = if (darkTheme) NearlaneDarkColors else NearlaneLightColors
    val m3Scheme = if (darkTheme) {
        darkColorScheme(
            primary = colors.brand,
            onPrimary = colors.onBrand,
            primaryContainer = colors.brandContainer,
            onPrimaryContainer = colors.brand,
            secondary = colors.info,
            onSecondary = Color.White,
            secondaryContainer = colors.surfaceSubtle,
            onSecondaryContainer = colors.inkPrimary,
            background = colors.canvas,
            onBackground = colors.inkPrimary,
            surface = colors.surface,
            onSurface = colors.inkPrimary,
            surfaceVariant = colors.surfaceSubtle,
            onSurfaceVariant = colors.inkSecondary,
            outline = colors.outlineSubtle,
            error = colors.danger,
            onError = Color.White
        )
    } else {
        lightColorScheme(
            primary = colors.brand,
            onPrimary = colors.onBrand,
            primaryContainer = colors.brandContainer,
            onPrimaryContainer = colors.brand,
            secondary = colors.info,
            onSecondary = Color.White,
            secondaryContainer = colors.surfaceSubtle,
            onSecondaryContainer = colors.inkPrimary,
            background = colors.canvas,
            onBackground = colors.inkPrimary,
            surface = colors.surface,
            onSurface = colors.inkPrimary,
            surfaceVariant = colors.surfaceSubtle,
            onSurfaceVariant = colors.inkSecondary,
            outline = colors.outlineSubtle,
            error = colors.danger,
            onError = Color.White
        )
    }

    CompositionLocalProvider(LocalNearlaneColors provides colors) {
        MaterialTheme(
            colorScheme = m3Scheme,
            typography = NearlaneTypography,
            content = content
        )
    }
}
