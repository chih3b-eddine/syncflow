package com.syncflow.app

import android.Manifest
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

private val TABS = listOf(
    "Home" to Icons.Filled.Home,
    "Files" to Icons.Filled.Menu,
    "Sync" to Icons.Filled.Refresh,
    "Activity" to Icons.Filled.Notifications,
    "Devices" to Icons.Filled.Phone,
)

class MainActivity : ComponentActivity() {
    private val model: AppViewModel by viewModels()

    private val askNotifications =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) {}

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Sync works without it; only the progress notification is hidden.
        if (savedInstanceState == null && Build.VERSION.SDK_INT >= 33) {
            askNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        setContent {
            MaterialTheme(colorScheme = darkColorScheme()) { App() }
        }
    }

    override fun onResume() {
        super.onResume()
        model.refreshDrives()
    }

    private fun requestFileAccess() = startActivity(
        Intent(
            Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
            Uri.parse("package:$packageName"),
        ),
    )

    @Composable
    private fun App() {
        var tab by remember { mutableIntStateOf(0) }
        // Every file action goes through this permission check.
        fun withAccess(action: () -> Unit) {
            if (Environment.isExternalStorageManager()) action() else requestFileAccess()
        }
        Scaffold(
            bottomBar = {
                NavigationBar {
                    TABS.forEachIndexed { index, (label, icon) ->
                        NavigationBarItem(
                            selected = tab == index,
                            onClick = { tab = index },
                            icon = { Icon(icon, contentDescription = null) },
                            label = { Text(label) },
                        )
                    }
                }
            },
        ) { padding ->
            Column(
                Modifier
                    .padding(padding)
                    .padding(16.dp)
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(TABS[tab].first, style = MaterialTheme.typography.headlineMedium)
                if (model.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (model.status.isNotEmpty()) Text(model.status)
                QueuePanel(model)
                when (tab) {
                    0 -> HomeScreen(model, ::withAccess)
                    1 -> FilesScreen(model, ::withAccess)
                    2 -> SyncScreen(model, ::withAccess)
                    3 -> ActivityScreen(model, ::withAccess)
                    else -> DevicesScreen(model)
                }
            }
        }
    }
}
