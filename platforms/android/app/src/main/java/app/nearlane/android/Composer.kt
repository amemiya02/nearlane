@file:OptIn(ExperimentalMaterial3Api::class)

package app.nearlane.android

import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContract
import androidx.activity.result.contract.ActivityResultContracts.OpenDocumentTree
import androidx.activity.result.contract.ActivityResultContracts.OpenMultipleDocuments
import androidx.activity.result.contract.ActivityResultContracts.PickMultipleVisualMedia
import androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.InputChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.getSystemService

/** Collects files and a message for one device. */
@Composable
fun Composer(model: AppModel, device: Device, isGone: Boolean, modifier: Modifier = Modifier) {
    val focus = LocalFocusManager.current
    if (!isGone) {
        DisposableEffect(device.id) {
            model.composedFor = device.id
            onDispose { if (model.composedFor == device.id) model.composedFor = null }
        }
    }
    Card(modifier) {
        if (!device.online) {
            Text(
                if (isGone) stringResource(R.string.error_not_found) else stringResource(R.string.device_offline_hint, device.name),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (model.draft.files.isNotEmpty()) DraftFiles(model)
        OutlinedTextField(
            model.draft.message,
            Modifier.fillMaxWidth(),
            placeholder = { Text(stringResource(R.string.compose_message)) },
            lineLimits = TextFieldLineLimits.MultiLine(maxHeightInLines = 8),
        )
        FlowRow(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            itemVerticalAlignment = Alignment.CenterVertically,
        ) {
            AddButtons(model)
            Button(
                onClick = {
                    focus.clearFocus()
                    model.send(device.id)
                },
                enabled = model.draft.isReady && !isGone,
            ) { Text(stringResource(R.string.action_send)) }
        }
    }
}

/** The files about to be sent. The button removes them, and stops those still being copied. */
@Composable
private fun DraftFiles(model: AppModel) {
    LazyRow(horizontalArrangement = Arrangement.spacedBy(Space.near)) {
        items(model.draft.files, key = { it.place }) { file ->
            InputChip(
                selected = false,
                onClick = { model.remove(file) },
                label = { Text(file.name, Modifier.widthIn(max = 180.dp), maxLines = 1, overflow = TextOverflow.MiddleEllipsis) },
                modifier = Modifier.animateItem(),
                leadingIcon = { DraftFileIcon(file) },
                trailingIcon = {
                    Icon(painterResource(R.drawable.ic_close), stringResource(R.string.compose_remove, file.name), Modifier.size(Size.smallIcon))
                },
            )
        }
    }
}

@Composable
private fun DraftFileIcon(file: DraftFile) {
    val size = Modifier.size(Size.smallIcon)
    val progress = file.progress
    when {
        file.copy != null -> Icon(painterResource(if (file.isFolder) R.drawable.ic_folder else R.drawable.ic_draft), null, size)
        progress != null -> CircularProgressIndicator({ progress }, size, strokeWidth = 2.dp)
        else -> CircularProgressIndicator(size, strokeWidth = 2.dp)
    }
}

/** All the ways to add something, each with the system's own dialog. */
@Composable
private fun AddButtons(model: AppModel) {
    val context = LocalContext.current
    @Composable
    fun <I> picker(contract: ActivityResultContract<I, List<Uri>>) = rememberLauncherForActivityResult(contract, model::add)
    val photos = picker(PickMultipleVisualMedia())
    val files = picker(OpenMultipleDocuments())
    val folder = rememberLauncherForActivityResult(OpenDocumentTree()) { model.add(listOfNotNull(it)) }
    Row {
        IconAction(R.drawable.ic_image, stringResource(R.string.compose_add_photos)) {
            photos.launch(PickVisualMediaRequest(PickVisualMedia.ImageAndVideo))
        }
        IconAction(R.drawable.ic_draft, stringResource(R.string.compose_add_files)) { files.launch(arrayOf("*/*")) }
        IconAction(R.drawable.ic_create_new_folder, stringResource(R.string.compose_add_folder)) { folder.launch(null) }
        IconAction(R.drawable.ic_content_paste, stringResource(R.string.compose_paste)) { context.pasteInto(model) }
    }
}

fun Context.pasteInto(model: AppModel) {
    getSystemService<ClipboardManager>()?.primaryClip?.let(model::paste)
}
