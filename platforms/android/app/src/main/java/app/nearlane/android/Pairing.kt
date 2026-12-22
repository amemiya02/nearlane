@file:OptIn(ExperimentalMaterial3Api::class)

package app.nearlane.android

import android.graphics.Bitmap
import android.graphics.Color as Pixel
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SheetValue
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import com.google.zxing.qrcode.decoder.ErrorCorrectionLevel
import com.google.zxing.qrcode.encoder.Encoder
import kotlinx.coroutines.delay

/** Makes another device one of the user's own. */
@Composable
fun PairingSheet(model: AppModel) {
    ModalBottomSheet(model::closePairing, sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded))) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = Space.group).padding(bottom = Space.group),
            Arrangement.spacedBy(Space.group),
            Alignment.CenterHorizontally,
        ) {
            Text(stringResource(R.string.pair_title), Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineSmall)
            val attempt = model.pairing.attempt
            if (attempt != null) AttemptView(model, attempt) else key(model.pairingStart) { Ways(model) }
        }
    }
}

/** Phones scan and computers show, so this starts with scanning. */
@Composable
private fun Ways(model: AppModel) {
    var shows by rememberSaveable { mutableStateOf(model.pairing.invitation != null && model.pairingStart.link.isEmpty()) }
    Hint(R.string.pair_intro)
    // Large text needs the room of the tick.
    val hasTick = LocalDensity.current.fontScale < 1.5f
    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
        @Composable
        fun Way(index: Int, isChosen: Boolean, label: Int) = SegmentedButton(
            isChosen, { shows = index == 1 }, SegmentedButtonDefaults.itemShape(index, 2), icon = { if (hasTick) SegmentedButtonDefaults.Icon(isChosen) },
        ) { Text(stringResource(label)) }
        Way(0, !shows, R.string.pair_scan)
        Way(1, shows, R.string.pair_show)
    }
    if (shows) InvitationView(model) else EnterView(model)
}

@Composable
private fun Hint(text: Int) {
    Text(
        stringResource(text),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
    )
}

/** For the code or link of the other device, or the address of one that cannot be found. */
@Composable
private fun EnterView(model: AppModel) {
    val link = rememberTextFieldState(model.pairingStart.link)
    val start = {
        val text = link.text.trim().toString()
        if (text.startsWith("nearlane:")) model.perform("pair_join", "uri" to text) else model.requestPairing(text)
    }
    if (model.pairingStart.link.isEmpty()) Scanner { model.perform("pair_join", "uri" to it) }
    OutlinedTextField(
        link,
        Modifier.fillMaxWidth(),
        label = { Text(stringResource(R.string.pair_enter_field)) },
        supportingText = { Text(stringResource(R.string.pair_enter_hint)) },
        lineLimits = TextFieldLineLimits.SingleLine,
        keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, KeyboardType.Uri, ImeAction.Go),
        onKeyboardAction = { if (link.text.isNotBlank()) start() },
    )
    Button(start, enabled = link.text.isNotBlank()) { Text(stringResource(R.string.pair_start)) }
}

/** The code for another device to scan. */
@Composable
private fun InvitationView(model: AppModel) {
    val current = model.pairing.invitation
    // The engine forgets an invitation that nobody used. It stays here as expired until there is a new one.
    var invitation by remember { mutableStateOf(current) }
    if (current != null) invitation = current
    var isLate by remember(invitation) { mutableStateOf(false) }
    LaunchedEffect(invitation) {
        delay((invitation ?: return@LaunchedEffect).expiresAtMs - System.currentTimeMillis())
        isLate = true
    }
    LaunchedEffect(Unit) { if (current == null && model.ask("pair_open") == null) isLate = true }
    val isExpired = isLate || (current == null && invitation != null)
    Box(Modifier.size(Size.square).background(Color.White, CardShape), Alignment.Center) {
        val shown = invitation
        when {
            isExpired -> Column(Modifier.padding(Space.inset), Arrangement.spacedBy(Space.inset), Alignment.CenterHorizontally) {
                Text(stringResource(R.string.pair_expired), color = Color.Black, textAlign = TextAlign.Center)
                Button({ model.perform("pair_open") }) { Text(stringResource(R.string.pair_renew)) }
            }
            shown == null -> CircularProgressIndicator(color = Color.Black)
            else -> QrCode(shown.uri, Modifier.padding(Space.inset).fillMaxSize())
        }
    }
    Hint(R.string.pair_show_hint)
    CopyButton(invitation?.uri.orEmpty(), stringResource(R.string.pair_copy_link), enabled = invitation != null && !isExpired)
}

@Composable
private fun QrCode(text: String, modifier: Modifier) {
    val image = remember(text) { qrCode(text).asImageBitmap() }
    Image(image, stringResource(R.string.pair_show), modifier, filterQuality = FilterQuality.None)
}

/** One pixel for each square of the code. */
internal fun qrCode(text: String): Bitmap {
    val code = Encoder.encode(text, ErrorCorrectionLevel.M).matrix
    val pixels = IntArray(code.width * code.height) { if (code.get(it % code.width, it / code.width) == 1.toByte()) Pixel.BLACK else Pixel.WHITE }
    return Bitmap.createBitmap(pixels, code.width, code.height, Bitmap.Config.ARGB_8888)
}

/** How pairing is going. */
@Composable
private fun AttemptView(model: AppModel, attempt: Pairing.Attempt) {
    Column(
        Modifier.fillMaxWidth().heightIn(min = Size.square).semantics { liveRegion = LiveRegionMode.Polite },
        Arrangement.spacedBy(Space.group, Alignment.CenterVertically),
        Alignment.CenterHorizontally,
    ) {
        @Composable
        fun Message(text: String) = Text(text, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
        when {
            attempt.status == Pairing.Status.Connecting -> {
                CircularProgressIndicator()
                Message(stringResource(R.string.pair_connecting))
            }
            attempt.status == Pairing.Status.Comparing && attempt.code != null -> {
                Message(stringResource(R.string.pair_compare, attempt.peerName))
                CodeText(attempt.code)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(Space.inset, Alignment.CenterHorizontally)) {
                    QuietButton(stringResource(R.string.pair_compare_differ)) { model.perform("pair_cancel") }
                    Button({ model.perform("pair_confirm") }) { Text(stringResource(R.string.pair_compare_match)) }
                }
            }
            attempt.status == Pairing.Status.Paired -> {
                Icon(painterResource(R.drawable.ic_check_circle), null, Modifier.size(Size.badge), tint = MaterialTheme.signals.success)
                Message(stringResource(R.string.pair_done, attempt.peerName))
                Button(model::closePairing) { Text(stringResource(R.string.action_done)) }
            }
            attempt.status == Pairing.Status.Failed -> {
                Icon(painterResource(R.drawable.ic_error), null, Modifier.size(Size.badge), tint = MaterialTheme.colorScheme.error)
                Message(stringResource(errorWords(attempt.error?.code ?: "internal")))
                Button({ model.perform("pair_cancel") }) { Text(stringResource(R.string.action_retry)) }
            }
            else -> {
                attempt.code?.let { CodeText(it) }
                CircularProgressIndicator()
                Message(stringResource(R.string.pair_waiting, attempt.peerName))
            }
        }
    }
}
