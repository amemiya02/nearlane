package app.nearlane.android

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            MaterialTheme {
                NearlaneAndroidScreen(
                    onToggleAlwaysOnReceive = { enabled ->
                        val intent = Intent(this, NearlaneTransferService::class.java)
                        if (enabled) startForegroundService(intent) else stopService(intent)
                    }
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NearlaneAndroidScreen(onToggleAlwaysOnReceive: (Boolean) -> Unit) {
    var alwaysOn by remember { mutableStateOf(false) }

    Scaffold(
        topBar = {
            TopAppBar(title = { Text(stringResource(R.string.app_name)) })
        }
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp)
        ) {
            Text(
                text = stringResource(R.string.app_tagline),
                style = MaterialTheme.typography.bodyMedium
            )
            Card(modifier = Modifier.fillMaxWidth()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(16.dp),
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = stringResource(R.string.mode_fleet),
                            style = MaterialTheme.typography.titleMedium
                        )
                        Text(
                            text = stringResource(R.string.device_online),
                            style = MaterialTheme.typography.bodySmall
                        )
                    }
                    Switch(
                        checked = alwaysOn,
                        onCheckedChange = {
                            alwaysOn = it
                            onToggleAlwaysOnReceive(it)
                        }
                    )
                }
            }
            Text(
                text = stringResource(R.string.doctor_no_peers),
                style = MaterialTheme.typography.bodySmall
            )
        }
    }
}
