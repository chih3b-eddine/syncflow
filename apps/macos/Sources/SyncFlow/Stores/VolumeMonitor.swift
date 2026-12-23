import AppKit
import Foundation

// External volume detection and monitoring (plan §5.2, §12.2).
//
// Mounted volumes come from FileManager.mountedVolumeURLs; mount /
// unmount / rename notifications from NSWorkspace keep the list current
// when the portable SSD is plugged in or removed. Each volume is checked
// for a SyncFlow library (SyncFlow/library.json) so the SSD is
// recognized by its stable library ID, not its volume name (plan §6,
// Scenario B). Safe handling of removal: a volume that disappears simply
// leaves the list; a sync writing to it fails per-file, is recorded in
// history, and resumes from staging when the drive returns.

final class VolumeMonitor {

    private var onChange: ([VolumeInfo]) -> Void
    private var tokens: [NSObjectProtocol] = []

    init(onChange: @escaping ([VolumeInfo]) -> Void) {
        self.onChange = onChange
        let center = NSWorkspace.shared.notificationCenter
        let names: [NSNotification.Name] = [
            NSWorkspace.didMountNotification,
            NSWorkspace.didUnmountNotification,
            NSWorkspace.didRenameVolumeNotification
        ]
        for name in names {
            let token = center.addObserver(forName: name, object: nil,
                                           queue: .main) { [weak self] _ in
                self?.refresh()
            }
            tokens.append(token)
        }
        refresh()
    }

    deinit {
        let center = NSWorkspace.shared.notificationCenter
        for token in tokens {
            center.removeObserver(token)
        }
    }

    func refresh() {
        onChange(Self.currentVolumes())
    }

    /// All currently mounted, non-hidden volumes with capacity and
    /// library recognition. Internal volumes sort after removable ones
    /// so the portable SSD is prominent in the UI.
    static func currentVolumes() -> [VolumeInfo] {
        let fm = FileManager.default
        let keys: [URLResourceKey] = [
            .volumeNameKey, .volumeIsRemovableKey, .volumeIsEjectableKey
        ]
        let urls = fm.mountedVolumeURLs(
            includingResourceValuesForKeys: keys,
            options: [.skipHiddenVolumes]) ?? []
        let volumes = urls.map { url -> VolumeInfo in
            let values = try? url.resourceValues(forKeys: Set(keys))
            var total: Int64 = 0
            var free: Int64 = 0
            if let attributes = try? fm.attributesOfFileSystem(
                forPath: url.path) {
                total = (attributes[.systemSize] as? NSNumber)?.int64Value ?? 0
                free = (attributes[.systemFreeSize] as? NSNumber)?.int64Value ?? 0
            }
            return VolumeInfo(
                name: values?.volumeName ?? url.lastPathComponent,
                path: url.path,
                isRemovable: values?.volumeIsRemovable ?? false,
                isEjectable: values?.volumeIsEjectable ?? false,
                totalBytes: total,
                freeBytes: free,
                library: RustSyncEngine().recognizeLibrary(at: url))
        }
        return volumes.sorted { lhs, rhs in
            if lhs.isLibrary != rhs.isLibrary { return lhs.isLibrary }
            if lhs.isRemovable != rhs.isRemovable { return lhs.isRemovable }
            return lhs.name.localizedCaseInsensitiveCompare(rhs.name)
                == .orderedAscending
        }
    }
}
