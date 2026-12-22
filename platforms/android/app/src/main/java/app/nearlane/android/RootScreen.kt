@file:OptIn(ExperimentalMaterial3AdaptiveApi::class)

package app.nearlane.android

import android.Manifest.permission.POST_NOTIFICATIONS
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.adaptive.ExperimentalMaterial3AdaptiveApi
import androidx.compose.material3.adaptive.layout.ListDetailPaneScaffoldRole
import androidx.compose.material3.adaptive.navigation.rememberListDetailPaneScaffoldNavigator
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteItem
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffold
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.core.content.edit

@Composable
fun RootScreen(model: AppModel) {
    val navigator = rememberListDetailPaneScaffoldNavigator<Nothing>()
    val pages = rememberSaveableStateHolder()
    NavigationSuiteScaffold(navigationItems = {
        for (screen in Screen.entries) {
            NavigationSuiteItem(
                selected = model.screen == screen,
                onClick = {
                    // Tapping the open page goes back to its start, as in other apps.
                    if (model.screen == screen) model.wantedPane = Pane.List
                    model.screen = screen
                },
                icon = { Icon(painterResource(screen.icon), null) },
                label = { Text(stringResource(screen.title)) },
                badge = badge(model, screen),
            )
        }
    }) {
        pages.SaveableStateProvider(model.screen) {
            when (model.screen) {
                Screen.Devices -> DevicesScreen(model, navigator)
                Screen.Activity -> ActivityScreen(model)
                Screen.Settings -> SettingsScreen(model)
            }
        }
    }
    BackHandler(model.screen != Screen.Devices) { model.screen = Screen.Devices }
    LaunchedEffect(model.wantedPane) {
        when (model.wantedPane) {
            Pane.Device -> navigator.navigateTo(ListDetailPaneScaffoldRole.Detail)
            Pane.List -> while (navigator.canNavigateBack()) navigator.navigateBack()
            null -> {}
        }
        model.wantedPane = null
    }
    if (model.showsPairing) PairingSheet(model)
    FailureDialog(model)
    if (model.devices.any { it.trusted } || model.approvals.isNotEmpty()) NotificationPermission()
}

@get:DrawableRes
private val Screen.icon
    get() = when (this) {
        Screen.Devices -> R.drawable.ic_devices
        Screen.Activity -> R.drawable.ic_sync_alt
        Screen.Settings -> R.drawable.ic_settings
    }

@get:StringRes
private val Screen.title
    get() = when (this) {
        Screen.Devices -> R.string.devices
        Screen.Activity -> R.string.activity
        Screen.Settings -> R.string.settings
    }

private fun badge(model: AppModel, screen: Screen): (@Composable () -> Unit)? {
    val count = when (screen) {
        Screen.Devices -> model.approvals.size
        Screen.Activity -> model.transfers.count { it.isRunning }
        Screen.Settings -> 0
    }
    return if (count == 0) null else ({ Badge { Text(count.toString()) } })
}

/** Something the user asked for did not work. */
@Composable
private fun FailureDialog(model: AppModel) {
    val failure = model.failure ?: return
    AlertDialog(
        onDismissRequest = { model.failure = null },
        confirmButton = { QuietButton(stringResource(R.string.action_close)) { model.failure = null } },
        text = { Text(stringResource(errorWords(failure))) },
    )
}

/** Asked once, and only when there is somebody who could send something. */
@Composable
private fun NotificationPermission() {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
    val context = LocalContext.current
    val request = rememberLauncherForActivityResult(RequestPermission()) {}
    LaunchedEffect(Unit) {
        val asked = context.getSharedPreferences("asked", 0)
        if (context.checkSelfPermission(POST_NOTIFICATIONS) == PERMISSION_GRANTED || asked.getBoolean(POST_NOTIFICATIONS, false)) return@LaunchedEffect
        asked.edit { putBoolean(POST_NOTIFICATIONS, true) }
        request.launch(POST_NOTIFICATIONS)
    }
}
