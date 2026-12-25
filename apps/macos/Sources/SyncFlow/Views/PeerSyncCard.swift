import SwiftUI
import SyncFlowEngine

// Wi-Fi peer sync: pair with a device running `syncflow serve`, then sync
// a chosen folder. The pairing token is kept in the Keychain.

struct PeerSyncCard: View {
    @State private var host = ""
    @State private var port = "49320"
    @State private var code = ""
    @State private var certificate: URL?
    @State private var mode = SyncFlowEngine.SyncMode.backup
    @State private var status = ""
    @State private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            SectionHeader(title: "Wi-Fi Peer", systemImage: "wifi")
            HStack {
                TextField("Address", text: $host)
                TextField("Port", text: $port).frame(width: 80)
                TextField("Pairing code", text: $code).frame(width: 120)
            }
            HStack {
                Button(certificate?.lastPathComponent ?? "Choose TLS certificate…") {
                    certificate = choose(directories: false)
                }
                if certificate == nil {
                    Text("Without one the connection is not encrypted.")
                        .font(.caption)
                        .foregroundColor(Theme.warning)
                }
            }
            HStack {
                Picker("Mode", selection: $mode) {
                    Text("Backup").tag(SyncFlowEngine.SyncMode.backup)
                    Text("Two-way").tag(SyncFlowEngine.SyncMode.twoWay)
                    Text("Mirror (deletes on peer)").tag(SyncFlowEngine.SyncMode.mirror)
                }
                .frame(width: 280)
                Button("Pair") { pair() }.disabled(code.isEmpty)
                Button("Sync Folder…") { sync() }
            }
            .disabled(busy || host.isEmpty || UInt16(port) == nil)
            if !status.isEmpty {
                Text(status).font(.caption).foregroundColor(Theme.textSecondary)
            }
        }
        .syncCard()
    }

    private var connection: PeerConnectionConfig {
        PeerConnectionConfig(
            host: host, port: UInt16(port) ?? 49320,
            deviceName: Host.current().localizedName ?? "Mac", platform: "macos",
            tls: certificate.map {
                PeerTlsFiles(certFile: nil, keyFile: nil,
                             caFile: $0.path, insecure: false)
            })
    }

    private func choose(directories: Bool) -> URL? {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = directories
        panel.canChooseFiles = !directories
        return panel.runModal() == .OK ? panel.url : nil
    }

    private func run(_ work: @escaping @Sendable () throws -> String) {
        busy = true
        status = "Working…"
        Task {
            let message = await Task.detached {
                do { return try work() } catch { return "Failed: \(error)" }
            }.value
            status = message
            busy = false
        }
    }

    private func pair() {
        let (connection, code) = (connection, code)
        run {
            let paired = try pairWithPeer(connection: connection, code: code)
            try PeerTokenStore.save(
                PeerToken(deviceID: paired.deviceId, token: paired.token),
                host: connection.host, port: connection.port)
            return "Paired with \(paired.serverName ?? connection.host)."
        }
    }

    private func sync() {
        guard let folder = choose(directories: true) else { return }
        if mode == .mirror {
            let alert = NSAlert()
            alert.messageText = "Mirror removes peer files that are not in this folder."
            alert.informativeText = "Removed files go to the peer's trash."
            alert.addButton(withTitle: "Cancel")
            alert.addButton(withTitle: "Mirror")
            if alert.runModal() != .alertSecondButtonReturn { return }
        }
        let (connection, mode) = (connection, mode)
        run {
            guard let saved = PeerTokenStore.load(
                host: connection.host, port: connection.port)
            else { return "Pair with this device first." }
            let report = try syncWithPeer(
                connection: connection, sourceDir: folder.path, mode: mode,
                deviceId: saved.deviceID, token: saved.token, exclusions: [])
            return "Applied \(report.counts["applied"] ?? 0), "
                + "conflicts \(report.counts["conflict"] ?? 0), "
                + "failed \(report.counts["failed"] ?? 0)."
        }
    }
}
