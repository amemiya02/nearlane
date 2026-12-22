package app.nearlane.android

import android.Manifest.permission.CAMERA
import android.content.pm.PackageManager
import android.provider.Settings
import android.util.Size as Pixels
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.camera.compose.CameraXViewfinder
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.core.SurfaceRequest
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.lifecycle.awaitInstance
import androidx.camera.viewfinder.core.ImplementationMode
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.LuminanceSource
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.util.concurrent.Executors
import kotlinx.coroutines.awaitCancellation

/** Looks for the invitation of another device with the camera, if there is one. */
@Composable
fun Scanner(onFound: (String) -> Unit) {
    val context = LocalContext.current
    if (!context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) return
    var isAllowed by remember { mutableStateOf<Boolean?>(null) }
    val request = rememberLauncherForActivityResult(RequestPermission()) { isAllowed = it }
    LifecycleResumeEffect(Unit) {
        // It may have been allowed in the settings meanwhile.
        if (context.checkSelfPermission(CAMERA) == PackageManager.PERMISSION_GRANTED) isAllowed = true
        onPauseOrDispose {}
    }
    LaunchedEffect(Unit) { if (isAllowed != true) request.launch(CAMERA) }
    if (isAllowed == false) {
        val settings = MenuEntry(stringResource(R.string.action_settings)) { context.openSettings(Settings.ACTION_APPLICATION_DETAILS_SETTINGS) }
        Notice(stringResource(R.string.pair_camera_denied), icon = R.drawable.ic_videocam_off, action = settings)
        return
    }
    Text(
        stringResource(R.string.pair_scan_hint),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
    )
    Box(Modifier.size(Size.square).clip(CardShape).background(Color.Black)) {
        if (isAllowed == true) CameraPicture(onFound)
    }
}

@Composable
private fun CameraPicture(onFound: (String) -> Unit) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val found by rememberUpdatedState(onFound)
    var picture by remember { mutableStateOf<SurfaceRequest?>(null) }
    LaunchedEffect(owner) {
        val cameras = ProcessCameraProvider.awaitInstance(context)
        val camera = listOf(CameraSelector.DEFAULT_BACK_CAMERA, CameraSelector.DEFAULT_FRONT_CAMERA).firstOrNull(cameras::hasCamera)
            ?: return@LaunchedEffect
        val preview = Preview.Builder().build().apply { setSurfaceProvider { picture = it } }
        // The usual 640 x 480 are too few for a code that is far away.
        val size = ResolutionStrategy(Pixels(1280, 720), ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER)
        val analysis = ImageAnalysis.Builder()
            .setResolutionSelector(ResolutionSelector.Builder().setResolutionStrategy(size).build())
            .build()
        val worker = Executors.newSingleThreadExecutor()
        // The camera sees the same code many times a second.
        var last: String? = null
        analysis.setAnalyzer(worker) { image ->
            val text = image.use { findCode(it.luminance()) }
            if (text?.startsWith("nearlane:") == true) {
                context.mainExecutor.execute {
                    if (text != last) {
                        last = text
                        found(text)
                    }
                }
            }
        }
        try {
            cameras.bindToLifecycle(owner, camera, preview, analysis)
            awaitCancellation()
        } finally {
            cameras.unbind(preview, analysis)
            worker.shutdown()
        }
    }
    // Drawn like any other view, so that it moves and gets its corners with the sheet.
    picture?.let { CameraXViewfinder(it, Modifier.fillMaxSize(), implementationMode = ImplementationMode.EMBEDDED) }
}

private fun ImageProxy.luminance(): LuminanceSource {
    val plane = planes[0]
    val bytes = ByteArray(plane.buffer.remaining()).also(plane.buffer::get)
    return PlanarYUVLuminanceSource(bytes, plane.rowStride, bytes.size / plane.rowStride, 0, 0, width, bytes.size / plane.rowStride, false)
}

/** The text of a QR code in the picture, if there is one. */
internal fun findCode(picture: LuminanceSource): String? = try {
    val hints = mapOf(DecodeHintType.TRY_HARDER to true, DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE))
    QRCodeReader().decode(BinaryBitmap(HybridBinarizer(picture)), hints).text
} catch (_: ReaderException) {
    null
}
