package app.nearlane.android

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.plus
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.PlainTooltip
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TooltipAnchorPosition
import androidx.compose.material3.TooltipBox
import androidx.compose.material3.TooltipDefaults
import androidx.compose.material3.rememberTooltipState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign

// Small pieces that several screens share.

/** A bar at the top, and a list in a column that is not too wide to read. */
@Composable
fun ListScreen(topBar: @Composable () -> Unit, modifier: Modifier = Modifier, content: LazyListScope.() -> Unit) {
    Scaffold(modifier, topBar = topBar, contentWindowInsets = WindowInsets.safeDrawing) { padding ->
        Box(Modifier.fillMaxSize(), Alignment.TopCenter) {
            LazyColumn(
                Modifier.widthIn(max = Size.column).fillMaxSize(),
                state = rememberLazyListState(),
                contentPadding = padding + PaddingValues(horizontal = Space.inset),
                verticalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap),
            ) {
                // Lists stay at the item that was first. This one keeps new questions at the top in sight.
                item(key = "top") {}
                content()
                item(key = "end") { Spacer(Modifier.height(Space.group)) }
            }
        }
    }
}

@Composable
fun SectionTitle(text: String, modifier: Modifier = Modifier) {
    Text(
        text,
        modifier.padding(start = Space.near, top = Space.inset, bottom = Space.near).semantics { heading() },
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
fun Card(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    Surface(modifier.fillMaxWidth(), CardShape, MaterialTheme.colorScheme.card, MaterialTheme.colorScheme.onSurface) {
        Column(Modifier.padding(Space.inset), Arrangement.spacedBy(Space.inset)) { content() }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun IconAction(
    @DrawableRes icon: Int,
    label: String,
    modifier: Modifier = Modifier,
    tint: Color = LocalContentColor.current,
    role: Role = Role.Button,
    onClick: () -> Unit,
) {
    val position = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above)
    TooltipBox(position, { PlainTooltip { Text(label) } }, rememberTooltipState(), modifier) {
        IconButton(onClick, Modifier.semantics { this.role = role }) { Icon(painterResource(icon), label, tint = tint) }
    }
}

class MenuEntry(val label: String, val action: () -> Unit)

/** Screen readers say in their own words that [label] has a menu. */
@Composable
fun MoreMenu(label: String, entries: List<MenuEntry>, modifier: Modifier = Modifier) {
    var isOpen by remember { mutableStateOf(false) }
    Box(modifier) {
        IconAction(R.drawable.ic_more_vert, label, role = Role.DropdownList) { isOpen = true }
        DropdownMenu(isOpen, { isOpen = false }) {
            for (entry in entries) {
                DropdownMenuItem({ Text(entry.label) }, {
                    isOpen = false
                    entry.action()
                })
            }
        }
    }
}

/** Something that needs attention, with a way to deal with it if there is one. */
@Composable
fun Notice(
    text: String,
    modifier: Modifier = Modifier,
    @DrawableRes icon: Int = R.drawable.ic_warning,
    color: Color = MaterialTheme.signals.warning,
    action: MenuEntry? = null,
) {
    Row(modifier, Arrangement.spacedBy(Space.inset), Alignment.CenterVertically) {
        Icon(painterResource(icon), null, tint = color)
        Text(text, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        if (action != null) QuietButton(action.label, onClick = action.action)
    }
}

/** For everything that is not the main thing to do. */
@Composable
fun QuietButton(label: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) {
    TextButton(onClick, modifier, enabled, colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.onSurface)) { Text(label) }
}

/** A code to compare with the one on another device. */
@Composable
fun CodeText(code: String, modifier: Modifier = Modifier) {
    Text(
        codeWords(code),
        // Read as digits, not as two large numbers.
        modifier.clearAndSetSemantics { contentDescription = code.toList().joinToString(" ") },
        style = MaterialTheme.typography.displaySmall.steady,
        fontFamily = FontFamily.Monospace,
        textAlign = TextAlign.Center,
        maxLines = 1,
    )
}

/** Own devices are in the colour of the brand, and pale while they are away. */
@Composable
fun DeviceBadge(device: Device, modifier: Modifier = Modifier) {
    val colors = MaterialTheme.colorScheme
    Box(
        modifier.size(Size.badge).alpha(if (device.online) 1f else 0.45f)
            .background(if (device.trusted) colors.primary else colors.surfaceVariant, CircleShape),
        Alignment.Center,
    ) {
        Icon(painterResource(symbol(device.name)), null, tint = if (device.trusted) colors.onPrimary else colors.onSurfaceVariant)
    }
}

/** Devices do not say what they are, but their names often do. The first match counts. */
private val symbols = listOf(
    "ipad" to R.drawable.ic_tablet, "tablet" to R.drawable.ic_tablet, "平板" to R.drawable.ic_tablet,
    "phone" to R.drawable.ic_smartphone, "pixel" to R.drawable.ic_smartphone, "galaxy" to R.drawable.ic_smartphone,
    "手机" to R.drawable.ic_smartphone, "macbook" to R.drawable.ic_laptop_mac, "laptop" to R.drawable.ic_laptop_mac,
    "thinkpad" to R.drawable.ic_laptop_mac, "surface" to R.drawable.ic_laptop_mac, "笔记本" to R.drawable.ic_laptop_mac,
    "mac" to R.drawable.ic_desktop_windows, "desktop" to R.drawable.ic_desktop_windows, "电脑" to R.drawable.ic_desktop_windows,
)

@DrawableRes
private fun symbol(name: String): Int = symbols.find { (word, _) -> name.contains(word, ignoreCase = true) }?.second ?: R.drawable.ic_devices

@Composable
fun BrandMark(modifier: Modifier = Modifier) {
    Icon(painterResource(R.drawable.ic_mark), null, modifier, tint = MaterialTheme.colorScheme.primary)
}

/** For pages with nothing on them yet. */
@Composable
fun EmptyHint(@DrawableRes icon: Int, title: String, hint: String, modifier: Modifier = Modifier) {
    Column(modifier.padding(Space.group), Arrangement.spacedBy(Space.near), Alignment.CenterHorizontally) {
        Icon(painterResource(icon), null, Modifier.size(Size.badge), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(title, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
        Text(hint, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
    }
}
