package app.nearlane.android

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.ui.unit.dp

/** The accent belongs to the brand mark, primary actions and the user's own devices. All else is neutral. */
private val Light = lightColorScheme(
    primary = Color(0xFFD93B18),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFFFE2DA),
    onPrimaryContainer = Color(0xFF7A1D07),
    secondary = Color(0xFF55585E),
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFE2E3E8),
    onSecondaryContainer = Color(0xFF1A1B1E),
    background = Color(0xFFF4F4F6),
    onBackground = Color(0xFF1A1B1E),
    surface = Color(0xFFF4F4F6),
    onSurface = Color(0xFF1A1B1E),
    surfaceVariant = Color(0xFFE6E7EA),
    onSurfaceVariant = Color(0xFF55585E),
    inverseSurface = Color(0xFF2F3033),
    inverseOnSurface = Color(0xFFF1F1F4),
    error = Color(0xFFB3152A),
    onError = Color.White,
    errorContainer = Color(0xFFFFDADC),
    onErrorContainer = Color(0xFF6B0A1A),
    outline = Color(0xFF7A7D84),
    outlineVariant = Color(0xFFD0D1D6),
    surfaceBright = Color.White,
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = Color(0xFFF9F9FB),
    surfaceContainer = Color(0xFFEDEDF0),
    surfaceContainerHigh = Color(0xFFE7E7EB),
    surfaceContainerHighest = Color(0xFFE1E1E6),
)

private val Dark = darkColorScheme(
    primary = Color(0xFFF05432),
    onPrimary = Color(0xFF240701),
    primaryContainer = Color(0xFF58200F),
    onPrimaryContainer = Color(0xFFFFDBD1),
    secondary = Color(0xFFC3C6CD),
    onSecondary = Color(0xFF2C2F35),
    secondaryContainer = Color(0xFF3A3D44),
    onSecondaryContainer = Color(0xFFE6E6E9),
    background = Color(0xFF121316),
    onBackground = Color(0xFFE6E6E9),
    surface = Color(0xFF121316),
    onSurface = Color(0xFFE6E6E9),
    surfaceVariant = Color(0xFF3A3D44),
    onSurfaceVariant = Color(0xFFB4B6BC),
    inverseSurface = Color(0xFFE6E6E9),
    inverseOnSurface = Color(0xFF2F3033),
    error = Color(0xFFFF8A93),
    onError = Color(0xFF4A0410),
    errorContainer = Color(0xFF6E1422),
    onErrorContainer = Color(0xFFFFDADC),
    outline = Color(0xFF8E9097),
    outlineVariant = Color(0xFF44474E),
    surfaceBright = Color(0xFF202125),
    surfaceContainerLowest = Color(0xFF0D0E10),
    surfaceContainerLow = Color(0xFF1A1B1F),
    surfaceContainer = Color(0xFF1C1D21),
    surfaceContainerHigh = Color(0xFF26272C),
    surfaceContainerHighest = Color(0xFF313238),
)

/** What Material has no names for. */
@Immutable
class SignalColors(val success: Color, val warning: Color)

private val LocalSignalColors = staticCompositionLocalOf { SignalColors(Color.Unspecified, Color.Unspecified) }
val MaterialTheme.signals @Composable get() = LocalSignalColors.current

/** Cards lie on the background. */
val ColorScheme.card get() = surfaceBright

object Space {
    val tight = 4.dp
    val near = 8.dp
    val inset = 16.dp
    val group = 24.dp
}

object Size {
    val badge = 40.dp
    val icon = 24.dp
    val smallIcon = 18.dp
    /** Lines longer than this are hard to read. */
    val column = 640.dp
    val square = 240.dp
}

val CardShape = RoundedCornerShape(16.dp)

/** For numbers that change, so that nothing moves. */
val TextStyle.steady get() = copy(fontFeatureSettings = "tnum")

@Composable
fun NearlaneTheme(content: @Composable () -> Unit) {
    val isDark = isSystemInDarkTheme()
    val signals = if (isDark) SignalColors(Color(0xFF6FD08C), Color(0xFFF0B95A)) else SignalColors(Color(0xFF1E7B3C), Color(0xFF8A5A00))
    CompositionLocalProvider(LocalSignalColors provides signals) {
        MaterialTheme(colorScheme = if (isDark) Dark else Light, typography = Typography(), content = content)
    }
}
