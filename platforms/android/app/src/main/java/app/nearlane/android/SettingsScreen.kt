@file:OptIn(ExperimentalMaterial3Api::class)

package app.nearlane.android

import android.os.Environment
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.CreateDocument
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.maxLengthTrim
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import java.io.File
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
fun SettingsScreen(model: AppModel) {
    val context = LocalContext.current
    val device = model.thisDevice
    ListScreen({ TopAppBar({ Text(stringResource(R.string.settings)) }) }) {
        if (device == null) {
            attention(model)
            return@ListScreen
        }
        item { Card { NameField(model, device.name) } }
        gap("receiving")
        item {
            SettingRow(0, 2, stringResource(R.string.settings_folder), shortPath(device.receiveDir), onClick = { context.showReceived(model) })
        }
        item {
            val receives = model.receivesInBackground
            SettingRow(
                1, 2, stringResource(R.string.settings_background), stringResource(R.string.settings_background_hint),
                checked = receives, onClick = { model.receivesInBackground = !receives },
            )
        }
        item { SectionTitle(stringResource(R.string.settings_visibility)) }
        items(Visibility.entries.size) { index ->
            val visibility = Visibility.entries[index]
            val hint = if (visibility == Visibility.Stealth) stringResource(R.string.visibility_stealth_hint) else null
            SettingRow(index, Visibility.entries.size, stringResource(visibility.words), hint, selected = device.visibility == visibility, onClick = {
                model.perform("set_visibility", "visibility" to visibility)
            })
        }
        gap("about")
        val rows = device.addresses.size + 2
        items(device.addresses.size) { index ->
            val address = "${device.addresses[index].ip}:${device.port}"
            SettingRow(index, rows, stringResource(R.string.settings_address), address, onClick = { context.copy(address) })
        }
        item { ReportRow(model, rows - 2, rows) }
        item { SettingRow(rows - 1, rows, stringResource(R.string.settings_version, model.version), null) }
    }
}

private fun LazyListScope.gap(key: String) = item(key) { Spacer(Modifier.height(Space.inset)) }

private val Visibility.words
    get() = when (this) {
        Visibility.Everyone -> R.string.visibility_everyone
        Visibility.FleetOnly -> R.string.visibility_fleet_only
        Visibility.Stealth -> R.string.visibility_stealth
    }

/** As people know it from the app for files. */
private fun shortPath(folder: String) = folder.removePrefix("${Environment.getExternalStorageDirectory()}/")

/** One line of a group of settings: one of several choices, a switch, something to tap, or just words. */
@Composable
private fun SettingRow(
    index: Int, count: Int, title: String, hint: String?,
    selected: Boolean? = null, checked: Boolean? = null, onClick: (() -> Unit)? = null,
) {
    val shapes = ListItemDefaults.segmentedShapes(index, count)
    val card = MaterialTheme.colorScheme.card
    val colors = ListItemDefaults.segmentedColors(
        containerColor = card,
        selectedContainerColor = card,
        selectedSupportingContentColor = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    val supporting = hint?.let<String, @Composable () -> Unit> { { Text(it) } }
    val content = @Composable { Text(title) }
    when {
        onClick == null -> SegmentedListItem(shapes, supportingContent = supporting, colors = colors, content = content)
        selected != null -> SegmentedListItem(
            selected = selected, onClick, shapes, supportingContent = supporting, trailingContent = { RadioButton(selected, null) },
            verticalAlignment = Alignment.CenterVertically, colors = colors, content = content,
        )
        checked != null -> SegmentedListItem(
            checked = checked, { onClick() }, shapes, supportingContent = supporting, trailingContent = { Switch(checked, null) },
            verticalAlignment = Alignment.CenterVertically, colors = colors, content = content,
        )
        else -> SegmentedListItem(onClick, shapes, supportingContent = supporting, colors = colors, content = content)
    }
}

/** Saves the name when editing ends. */
@Composable
private fun NameField(model: AppModel, name: String) {
    val focus = LocalFocusManager.current
    val field = rememberTextFieldState(name)
    LaunchedEffect(name) { field.setTextAndPlaceCursorAtEnd(name) }
    fun save() {
        val new = field.text.trim().toString()
        if (new.isEmpty()) field.setTextAndPlaceCursorAtEnd(name) else if (new != model.thisDevice?.name) model.perform("set_name", "name" to new)
    }
    DisposableEffect(Unit) { onDispose { save() } }
    OutlinedTextField(
        field,
        Modifier.fillMaxWidth().onFocusChanged { if (!it.isFocused) save() },
        label = { Text(stringResource(R.string.settings_name)) },
        supportingText = { Text(stringResource(R.string.settings_name_hint)) },
        inputTransformation = InputTransformation.maxLengthTrim(64),
        lineLimits = TextFieldLineLimits.SingleLine,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
        onKeyboardAction = { focus.clearFocus() },
    )
}

/** The engine writes the report, then the user chooses where it goes. */
@Composable
private fun ReportRow(model: AppModel, index: Int, count: Int) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val report = remember { File(context.cacheDir, "nearlane-report.json") }
    var isSaved by rememberSaveable { mutableStateOf(false) }
    val save = rememberLauncherForActivityResult(CreateDocument("application/json")) { target ->
        if (target == null) return@rememberLauncherForActivityResult
        scope.launch {
            try {
                withContext(Dispatchers.IO) {
                    val output = context.contentResolver.openOutputStream(target) ?: throw IOException("cannot open $target")
                    output.use { report.inputStream().copyTo(it) }
                }
                isSaved = true
            } catch (_: IOException) {
                model.failure = "storage_failed"
            }
        }
    }
    val title = stringResource(if (isSaved) R.string.settings_report_saved else R.string.settings_report)
    SettingRow(index, count, title, stringResource(R.string.settings_report_hint), onClick = {
        scope.launch { if (model.ask("export_diagnostics", "path" to report) != null) save.launch(report.name) }
    })
}
