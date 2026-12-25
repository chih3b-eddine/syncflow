package com.syncflow.app

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalContext
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions

@Composable
fun DevicesScreen(model: AppViewModel) {
    val context = LocalContext.current
    val scan = rememberLauncherForActivityResult(ScanContract()) { result ->
        result.contents?.let(model::applyPairingLink)
    }
    val importCertificate =
        rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri ->
            if (uri != null) {
                runCatching {
                    context.contentResolver.openInputStream(uri)!!.use { input ->
                        model.certificate.outputStream().use { input.copyTo(it) }
                    }
                    model.useTls = true
                }.onFailure { model.status = "Could not import the certificate." }
            }
        }
    Section("Pair a computer") {
        Button(onClick = {
            scan.launch(
                ScanOptions()
                    .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                    .setPrompt("Scan the SyncFlow code on the computer")
                    .setBeepEnabled(false),
            )
        }) { Text("Scan QR code") }
        OutlinedTextField(model.host, { model.host = it }, label = { Text("Address") })
        OutlinedTextField(model.port, { model.port = it }, label = { Text("Port") })
        OutlinedTextField(model.code, { model.code = it }, label = { Text("Pairing code") })
        TextButton(onClick = { model.host = "127.0.0.1" }) { Text("Use USB cable") }
        if (model.host == "127.0.0.1") {
            Text("On the computer run: adb reverse tcp:${model.port} tcp:${model.port}")
        }
        Button(
            enabled = !model.busy && model.host.isNotBlank() && model.code.isNotBlank(),
            onClick = model::pair,
        ) { Text("Pair") }
    }
    Section("Encryption") {
        Text(
            if (model.useTls) "On, using the imported certificate."
            else "Off. Use only a network or cable you trust.",
        )
        TextButton(onClick = { importCertificate.launch("*/*") }) { Text("Import certificate") }
        if (model.useTls) {
            TextButton(onClick = { model.certificate.delete(); model.useTls = false }) {
                Text("Remove certificate")
            }
        }
    }
    Section("Paired computers") {
        if (model.peers.isEmpty()) Text("None yet.")
        model.peers.forEach { peer ->
            Text("${peer.name} (${peer.host}:${peer.port})")
            Row {
                TextButton(onClick = { model.selectPeer(peer) }) { Text("Select") }
                TextButton(onClick = { model.forget(peer) }) { Text("Forget") }
            }
        }
    }
}
