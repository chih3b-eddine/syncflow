import SwiftUI

// Devices (plan §13): this Mac, trusted devices with pairing by short
// code, rename/revoke, and removable volumes. Pairing records trust
// locally; making a paired device reachable over Wi-Fi/USB arrives with
// the connection adapters (plan §8), so devices are never shown as
// "connected" before that transport exists.

struct DevicesView: View {
    @EnvironmentObject private var appState: AppState

    @State private var pairName: String = ""
    @State private var pairKind: DeviceKind = .phone
    @State private var pairCode: String = ""
    @State private var pairError: String?
    @State private var pairSuccess: String?
    @State private var renamingID: UUID?
    @State private var renameText: String = ""

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                thisMacCard
                pairCard
                trustedCard
                if !appState.revokedDevices.isEmpty {
                    revokedCard
                }
                PeerSyncCard()
                PeerHostCard()
                volumesCard
            }
            .padding(20)
        }
        .navigationTitle("Devices")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button {
                    appState.refreshVolumes()
                } label: {
                    Label("Refresh Volumes", systemImage: "arrow.clockwise")
                }
            }
        }
    }

    private var thisMacCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "This Mac", systemImage: "laptopcomputer")
            HStack(spacing: 12) {
                Image(systemName: "laptopcomputer")
                    .font(.title)
                    .foregroundColor(Theme.accentSoft)
                VStack(alignment: .leading, spacing: 2) {
                    Text(appState.macName)
                        .fontWeight(.semibold)
                        .foregroundColor(Theme.textPrimary)
                    Text("macOS · SyncFlow local engine")
                        .font(.caption)
                        .foregroundColor(Theme.textSecondary)
                }
                Spacer()
                if let code = appState.pairingCode {
                    VStack(alignment: .trailing, spacing: 2) {
                        Text(code)
                            .font(.title2)
                            .fontWeight(.bold)
                            .foregroundColor(Theme.accentSoft)
                        if let expires = appState.pairingCodeExpiresAt {
                            Text("Pairing code · expires "
                                + Format.date(expires))
                                .font(.caption)
                                .foregroundColor(Theme.textSecondary)
                        }
                    }
                }
                Button(appState.pairingCode == nil
                    ? "Show Pairing Code" : "New Code") {
                    appState.generatePairingCode()
                }
            }
            Text("Enter this code on the other device to pair it with "
                + "this Mac. Codes expire after five minutes.")
                .font(.caption)
                .foregroundColor(Theme.textSecondary)
        }
        .syncCard()
    }

    private var pairCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Pair a Device", systemImage: "key")
            HStack(spacing: 10) {
                TextField("Device name, e.g. Galaxy S25", text: $pairName)
                    .textFieldStyle(.roundedBorder)
                Picker("Kind", selection: $pairKind) {
                    ForEach(DeviceKind.allCases) { kind in
                        Label(kind.displayName, systemImage: kind.systemImage)
                            .tag(kind)
                    }
                }
                .frame(width: 170)
                TextField("6-digit code", text: $pairCode)
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 130)
                Button("Pair") {
                    pair()
                }
                .disabled(pairName.isEmpty || pairCode.isEmpty)
            }
            if let pairError = pairError {
                Label(pairError, systemImage: "xmark.circle.fill")
                    .font(.subheadline)
                    .foregroundColor(Theme.danger)
            }
            if let pairSuccess = pairSuccess {
                Label(pairSuccess, systemImage: "checkmark.circle.fill")
                    .font(.subheadline)
                    .foregroundColor(Theme.success)
            }
            Text("Pairing records that this Mac trusts the device. "
                + "Syncing with it over Wi-Fi or USB arrives with the "
                + "connection adapters; until then, sync through the "
                + "portable SSD library.")
                .font(.caption)
                .foregroundColor(Theme.textSecondary)
        }
        .syncCard()
    }

    private func pair() {
        if let error = appState.pairDevice(name: pairName, kind: pairKind,
                                           code: pairCode) {
            pairError = error
            pairSuccess = nil
        } else {
            pairSuccess = "Paired “\(pairName)” as a trusted device."
            pairError = nil
            pairName = ""
            pairCode = ""
        }
    }

    private var trustedCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Trusted Devices", systemImage: "shield")
            if appState.trustedDevices.isEmpty {
                EmptyStateView(
                    systemImage: "iphone",
                    title: "No trusted devices yet",
                    message: "Pair your phone above, or keep syncing "
                        + "through the SSD library — both are first-class "
                        + "SyncFlow endpoints.")
            } else {
                ForEach(appState.trustedDevices) { device in
                    deviceRow(device)
                }
            }
        }
        .syncCard()
    }

    private var revokedCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Revoked Devices",
                          systemImage: "shield.slash")
            ForEach(appState.revokedDevices) { device in
                HStack(spacing: 12) {
                    Image(systemName: device.kind.systemImage)
                        .foregroundColor(Theme.textSecondary)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(device.name)
                            .foregroundColor(Theme.textSecondary)
                        if let revokedAt = device.revokedAt {
                            Text("Revoked \(Format.date(revokedAt))")
                                .font(.caption)
                                .foregroundColor(Theme.textSecondary)
                        }
                    }
                    Spacer()
                    Button("Remove Record", role: .destructive) {
                        appState.removeDevice(id: device.id)
                    }
                }
            }
        }
        .syncCard()
    }

    private func deviceRow(_ device: TrustedDevice) -> some View {
        HStack(spacing: 12) {
            Image(systemName: device.kind.systemImage)
                .font(.title3)
                .foregroundColor(Theme.accentSoft)
            if renamingID == device.id {
                TextField("Device name", text: $renameText)
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 220)
                Button("Save") {
                    appState.renameDevice(id: device.id, name: renameText)
                    renamingID = nil
                }
                Button("Cancel", role: .cancel) {
                    renamingID = nil
                }
            } else {
                VStack(alignment: .leading, spacing: 2) {
                    Text(device.name)
                        .fontWeight(.semibold)
                        .foregroundColor(Theme.textPrimary)
                    Text("\(device.kind.displayName) · paired "
                        + "\(Format.date(device.pairedAt)) · "
                        + (device.lastSeenAt.map {
                            "last seen \(Format.relative($0))"
                        } ?? "not connected yet"))
                        .font(.caption)
                        .foregroundColor(Theme.textSecondary)
                }
                Spacer()
                StatusBadge(text: "Trusted", color: Theme.success)
                Button("Rename") {
                    renameText = device.name
                    renamingID = device.id
                }
                Button("Revoke", role: .destructive) {
                    appState.revokeDevice(id: device.id)
                }
            }
        }
    }

    private var volumesCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Removable Volumes",
                          systemImage: "externaldrive")
            if appState.removableVolumes.isEmpty {
                EmptyStateView(
                    systemImage: "externaldrive",
                    title: "No removable volumes mounted",
                    message: "Plug in the portable SSD; SyncFlow "
                        + "recognizes its library by stable ID and "
                        + "updates this list automatically.")
            } else {
                ForEach(appState.removableVolumes) { volume in
                    VolumeRow(volume: volume)
                    if volume.id != appState.removableVolumes.last?.id {
                        Divider().background(Theme.border)
                    }
                }
            }
        }
        .syncCard()
    }
}
