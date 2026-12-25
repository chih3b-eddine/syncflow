import Foundation
import Security
import SyncFlowEngine

struct PeerToken: Codable {
    var deviceID: String
    var token: String
}

/// Pairing tokens for computers this Mac syncs with, kept in the Keychain.
enum PeerTokenStore {
    private static let service = "com.syncflow.peer"

    static func save(_ value: PeerToken, host: String, port: UInt16) throws {
        let query = baseQuery(host: host, port: port)
        SecItemDelete(query as CFDictionary)
        var item = query
        item[kSecValueData as String] = try JSONEncoder().encode(value)
        let status = SecItemAdd(item as CFDictionary, nil)
        guard status == errSecSuccess else {
            throw NSError(domain: NSOSStatusErrorDomain, code: Int(status))
        }
    }

    /// Nil when this computer was never paired.
    static func load(host: String, port: UInt16) -> PeerToken? {
        var query = baseQuery(host: host, port: port)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        if SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
           let data = result as? Data,
           let value = try? JSONDecoder().decode(PeerToken.self, from: data) {
            return value
        }
        return migrate(host: host, port: port)
    }

    private static func baseQuery(host: String, port: UInt16) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: "\(host):\(port)",
        ]
    }

    /// Earlier builds kept tokens in the engine's plain-text file. Move
    /// this one to the Keychain and blank it there.
    private static func migrate(host: String, port: UInt16) -> PeerToken? {
        let base = FileManager.default.urls(for: .applicationSupportDirectory,
                                            in: .userDomainMask)[0]
        let directory = base.appendingPathComponent("SyncFlow/peer").path
        guard let old = try? loadPeerCredentials(
                stateDir: directory, host: host, port: port),
              !old.token.isEmpty else { return nil }
        let value = PeerToken(deviceID: old.deviceId, token: old.token)
        if (try? save(value, host: host, port: port)) != nil {
            _ = try? savePeerCredentials(
                stateDir: directory, host: host, port: port,
                deviceId: "", token: "", serverName: "")
        }
        return value
    }
}
