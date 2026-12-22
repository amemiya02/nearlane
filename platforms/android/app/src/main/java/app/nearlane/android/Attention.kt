@file:OptIn(ExperimentalMaterial3ExpressiveApi::class)

package app.nearlane.android

import android.content.Intent
import android.net.Uri
import android.provider.Settings
import android.text.format.DateUtils
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SplitButtonDefaults
import androidx.compose.material3.SplitButtonLayout
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

/** What the user should look at before anything else. */
fun LazyListScope.attention(model: AppModel) {
    val problem = problem(model)
    if (problem != null) item(key = "problem") { ProblemCard(problem, Modifier.animateItem().padding(bottom = Space.near)) }
    items(model.approvals, key = { "approval ${it.id}" }) { ApprovalCard(model, it, Modifier.animateItem().padding(bottom = Space.near)) }
}

/** Something that keeps devices apart, and the page of the system's settings that helps. */
private class DeviceProblem(
    @StringRes val text: Int, @DrawableRes val icon: Int = R.drawable.ic_warning, val settings: String? = null, val isSerious: Boolean = false,
)

private fun problem(model: AppModel): DeviceProblem? {
    (model.connection as? AppModel.Connection.Failed)?.let {
        val words = if (it.code == "not_running") R.string.problem_engine else errorWords(it.code)
        return DeviceProblem(words, R.drawable.ic_error, isSerious = true)
    }
    val device = model.thisDevice ?: return null
    val error = device.discoveryError
    return when {
        device.addresses.isEmpty() -> DeviceProblem(R.string.problem_network, R.drawable.ic_wifi_off, Settings.ACTION_WIFI_SETTINGS)
        error != null -> DeviceProblem(
            errorWords(error.code),
            settings = Settings.ACTION_APPLICATION_DETAILS_SETTINGS.takeIf { error.code == "not_permitted" },
        )
        // A VPN does no harm as long as devices are found.
        device.vpnActive && model.devices.none { it.online } ->
            DeviceProblem(R.string.problem_vpn, R.drawable.ic_vpn_lock, Settings.ACTION_VPN_SETTINGS)
        else -> null
    }
}

val AppModel.canFindDevices: Boolean
    get() = connection == AppModel.Connection.Running && thisDevice?.run { addresses.isNotEmpty() && discoveryError == null } == true

@Composable
private fun ProblemCard(problem: DeviceProblem, modifier: Modifier) {
    val context = LocalContext.current
    val action = problem.settings?.let { page ->
        MenuEntry(stringResource(R.string.action_settings)) { context.openSettings(page) }
    }
    val color = if (problem.isSerious) MaterialTheme.colorScheme.error else MaterialTheme.signals.warning
    Card(modifier) { Notice(stringResource(problem.text), icon = problem.icon, color = color, action = action) }
}

fun android.content.Context.openSettings(page: String) {
    val intent = Intent(page)
    if (page == Settings.ACTION_APPLICATION_DETAILS_SETTINGS) intent.data = Uri.fromParts("package", packageName, null)
    launch(intent)
}

/** A question that only the user can answer. */
@Composable
private fun ApprovalCard(model: AppModel, approval: Approval, modifier: Modifier) {
    val context = LocalContext.current
    val title = context.title(approval)
    Surface(
        modifier.fillMaxWidth().semantics { contentDescription = title },
        CardShape,
        MaterialTheme.colorScheme.card,
        MaterialTheme.colorScheme.onSurface,
        border = BorderStroke(2.dp, MaterialTheme.colorScheme.primary),
    ) {
        Column(Modifier.padding(Space.inset), Arrangement.spacedBy(Space.inset)) {
            Row(horizontalArrangement = Arrangement.spacedBy(Space.inset)) {
                Icon(painterResource(approval.icon), null)
                Text(title, Modifier.weight(1f).semantics { heading() }, style = MaterialTheme.typography.titleMedium)
                TimeLeft(approval.expiresAtMs)
            }
            Text(
                context.details(approval),
                color = if (approval.kind == Approval.Kind.Text) Color.Unspecified else MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = if (approval.kind == Approval.Kind.Files) 2 else 6,
                overflow = TextOverflow.Ellipsis,
            )
            if (approval.code.isEmpty()) {
                Notice(stringResource(R.string.approval_no_code))
            } else {
                Column {
                    CodeText(approval.code)
                    Text(
                        stringResource(R.string.approval_code_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (approval.hasExecutable) Notice(stringResource(R.string.approval_programs))
            FlowRow(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(Space.near, Alignment.End),
                itemVerticalAlignment = Alignment.CenterVertically,
            ) {
                DeclineButton { block -> model.answer(approval.id, accept = false, block = block) }
                Button({ model.answer(approval.id, accept = true) }) { Text(stringResource(R.string.action_accept)) }
            }
        }
    }
}

@get:DrawableRes
private val Approval.icon
    get() = when (kind) {
        Approval.Kind.Files -> R.drawable.ic_inbox
        Approval.Kind.Text -> R.drawable.ic_chat
        Approval.Kind.Pairing -> R.drawable.ic_link
    }

@Composable
private fun TimeLeft(untilMs: Long) {
    fun left() = ((untilMs - System.currentTimeMillis()) / 1_000).coerceAtLeast(0)
    val seconds by produceState(left(), untilMs) {
        while (value > 0) {
            delay(1_000)
            value = left()
        }
    }
    Text(DateUtils.formatElapsedTime(seconds), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium.steady)
}

@Composable
private fun DeclineButton(onDecline: (block: Boolean) -> Unit) {
    var showsMore by remember { mutableStateOf(false) }
    val more = stringResource(R.string.approval_decline_block)
    SplitButtonLayout(
        leadingButton = { SplitButtonDefaults.TonalLeadingButton({ onDecline(false) }) { Text(stringResource(R.string.action_decline)) } },
        trailingButton = {
            Box {
                SplitButtonDefaults.TonalTrailingButton(showsMore, { showsMore = it }, Modifier.semantics { contentDescription = more }) {
                    Icon(painterResource(R.drawable.ic_keyboard_arrow_down), null)
                }
                DropdownMenu(showsMore, { showsMore = false }) {
                    DropdownMenuItem({ Text(more, color = MaterialTheme.colorScheme.error) }, {
                        showsMore = false
                        onDecline(true)
                    })
                }
            }
        },
    )
}
