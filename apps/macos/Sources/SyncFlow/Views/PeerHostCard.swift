import CoreImage.CIFilterBuiltins
import SwiftUI
import SyncFlowEngine

// Lets the phone sync into a folder on this Mac: runs the engine's peer
// server and shows the pairing code as text and QR. The server lives in a
// shared object so it keeps running while other tabs are open.

@MainActor
final class PeerHost: ObservableObject {
    static let shared = PeerHost()

    @Published var folder: URL?
    @Published var certificate: URL?
    @Published var key: URL?
    @Published private(set) var code: String?
    @Published private(set) var link: String?
    @Published private(set) var running = false
    @Published var message = ""

    @Published private(set) var devices: [SyncFlowEngine.Device] = []

    private var server: PeerServerHandle?
    private let engine = SyncFlowEngine.SyncEngine()

    /// Where the server keeps the registry of paired devices.
    private var stateDirectory: URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory,
                                            in: .userDomainMask)[0]
        return base.appendingPathComponent("SyncFlow/peer-server")
    }

    func refreshDevices() {
        do {
            devices = try engine.listDevices(stateDir: stateDirectory.path)
        } catch {
            message = "Could not read the paired devices: \(error)"
        }
    }

    /// Takes effect at once, also for a running server.
    func revoke(_ device: SyncFlowEngine.Device) {
        do {
            _ = try engine.revokeDevice(stateDir: stateDirectory.path,
                                        target: device.id)
            message = "Revoked \(device.name)."
        } catch {
            message = "Could not revoke \(device.name): \(error)"
        }
        refreshDevices()
    }

    func start() {
        guard let folder else { return }
        if (certificate == nil) != (key == nil) {
            message = "Choose both a certificate and a key, or neither."
            return
        }
        do {
            let state = stateDirectory
            try FileManager.default.createDirectory(at: state,
                                                    withIntermediateDirectories: true)
            let pairingCode = try generatePairingCode()
            let tls = certificate.map {
                PeerTlsFiles(certFile: $0.path, keyFile: key?.path,
                             caFile: nil, insecure: false)
            }
            let handle = try startPeerServer(
                root: folder.path, stateDir: state.path, host: "0.0.0.0",
                port: 49320, name: Host.current().localizedName ?? "Mac",
                pairingCode: pairingCode, tls: tls)
            server = handle
            code = pairingCode
            running = true

            let address = Host.current().addresses.first {
                $0.contains(".") && !$0.hasPrefix("127.") && !$0.hasPrefix("169.254.")
            } ?? "127.0.0.1"
            var parts = URLComponents()
            parts.scheme = "syncflow"
            parts.host = "pair"
            parts.queryItems = [
                URLQueryItem(name: "host", value: address),
                URLQueryItem(name: "port", value: String(handle.port())),
                URLQueryItem(name: "code", value: pairingCode),
            ]
            link = parts.string
            message = "Listening on \(address):\(handle.port())."
        } catch {
            message = "Could not start: \(error)"
        }
    }

    /// Stop offering the code; already paired devices keep working.
    func closePairing() {
        server?.setPairingCode(pairingCode: nil)
        code = nil
        link = nil
    }

    func stop() {
        server?.stop()
        server = nil
        code = nil
        link = nil
        running = false
        message = "Stopped."
    }
}

struct PeerHostCard: View {
    @ObservedObject private var host = PeerHost.shared

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            SectionHeader(title: "Receive from Phone", systemImage: "iphone.and.arrow.forward")
            HStack {
                Button(host.folder?.lastPathComponent ?? "Choose folder…") {
                    host.folder = choose(directories: true)
                }
                Button(host.certificate?.lastPathComponent ?? "TLS certificate…") {
                    host.certificate = choose(directories: false)
                }
                Button(host.key?.lastPathComponent ?? "TLS key…") {
                    host.key = choose(directories: false)
                }
            }
            .disabled(host.running)
            if host.certificate == nil {
                Text("Without a certificate the connection is not encrypted.")
                    .font(.caption)
                    .foregroundColor(Theme.warning)
            }
            HStack {
                if host.running {
                    Button("Stop") { host.stop() }
                    if host.code != nil {
                        Button("Close Pairing") { host.closePairing() }
                    }
                } else {
                    Button("Start") { host.start() }.disabled(host.folder == nil)
                }
            }
            if let code = host.code {
                Text("Pairing code: \(code)").font(.title3.monospaced())
            }
            if let link = host.link, let image = qrImage(link) {
                Image(nsImage: image)
                    .interpolation(.none)
                    .resizable()
                    .frame(width: 180, height: 180)
            }
            if !host.message.isEmpty {
                Text(host.message).font(.caption).foregroundColor(Theme.textSecondary)
            }
            Divider().background(Theme.border)
            pairedDevices
        }
        .syncCard()
        .onAppear { host.refreshDevices() }
    }

    @ViewBuilder
    private var pairedDevices: some View {
        HStack {
            Text("Paired Devices").fontWeight(.semibold)
            Spacer()
            Button("Refresh") { host.refreshDevices() }
        }
        if host.devices.isEmpty {
            Text("No device has paired with this Mac yet.")
                .font(.caption)
                .foregroundColor(Theme.textSecondary)
        }
        ForEach(host.devices, id: \.id) { device in
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(device.name)
                    Text("\(device.platform) · \(device.trust) · last seen "
                        + (device.lastSeenAt ?? "never"))
                        .font(.caption)
                        .foregroundColor(Theme.textSecondary)
                }
                Spacer()
                if device.trust != "revoked" {
                    Button("Revoke", role: .destructive) { host.revoke(device) }
                }
            }
        }
    }

    private func choose(directories: Bool) -> URL? {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = directories
        panel.canChooseFiles = !directories
        return panel.runModal() == .OK ? panel.url : nil
    }

    private func qrImage(_ text: String) -> NSImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        guard let output = filter.outputImage?
            .transformed(by: CGAffineTransform(scaleX: 8, y: 8)) else { return nil }
        let representation = NSCIImageRep(ciImage: output)
        let image = NSImage(size: representation.size)
        image.addRepresentation(representation)
        return image
    }
}
